//! Small helpers for walking untrusted JSON and recording every violation with its path.
//!
//! Every helper returns `None` after recording a reason, so callers can keep going and
//! collect all failures in one pass.

use serde_json::{Map, Value};

use crate::envelope::MAX_SAFE_INTEGER;
use crate::reason::{ReasonCode, Reasons};
use crate::tri::{Tri, UNKNOWN_KEY};

/// A JSON object being read, with its pointer path.
pub(crate) struct Obj<'a> {
    map: &'a Map<String, Value>,
    path: String,
}

/// What a key holds once null and the unknown sentinel are recognized.
pub(crate) enum Slot<'a> {
    Absent,
    Unknown,
    Value(&'a Value),
}

/// Escape one JSON pointer segment (RFC 6901).
pub(crate) fn join(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// Short description of a JSON value's type, for reason details.
pub(crate) fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

impl<'a> Obj<'a> {
    /// Read `v` as an object whose keys must all be in `allowed`.
    pub(crate) fn new(r: &mut Reasons, v: &'a Value, path: &str, allowed: &[&str]) -> Option<Self> {
        let Value::Object(map) = v else {
            r.push(ReasonCode::NotObject, path, format!("expected an object, found {}", kind(v)));
            return None;
        };
        for key in map.keys() {
            if !allowed.contains(&key.as_str()) {
                r.push(ReasonCode::UnknownField, &join(path, key), format!("key {key:?} is not defined here"));
            }
        }
        Some(Obj { map, path: path.to_owned() })
    }

    pub(crate) fn path(&self, key: &str) -> String {
        join(&self.path, key)
    }

    /// Classify a key. Null and a malformed sentinel are recorded and return `None`.
    pub(crate) fn slot(&self, r: &mut Reasons, key: &str) -> Option<Slot<'a>> {
        let Some(v) = self.map.get(key) else {
            return Some(Slot::Absent);
        };
        let path = self.path(key);
        match v {
            Value::Null => {
                r.push(
                    ReasonCode::NullNotAllowed,
                    &path,
                    "null is not a value; omit the key or use {\"$unknown\": true}",
                );
                None
            }
            Value::Object(m) if m.contains_key(UNKNOWN_KEY) => {
                if m.len() == 1 && m.get(UNKNOWN_KEY) == Some(&Value::Bool(true)) {
                    Some(Slot::Unknown)
                } else {
                    r.push(ReasonCode::BadFormat, &path, "the unknown sentinel must be exactly {\"$unknown\": true}");
                    None
                }
            }
            v => Some(Slot::Value(v)),
        }
    }

    /// A value that must be present: absent and unknown are both errors.
    pub(crate) fn present(&self, r: &mut Reasons, key: &str) -> Option<&'a Value> {
        match self.slot(r, key)? {
            Slot::Value(v) => Some(v),
            Slot::Absent => {
                r.push(ReasonCode::MissingRequired, &self.path(key), format!("{key} is required"));
                None
            }
            Slot::Unknown => {
                r.push(ReasonCode::UnknownNotAllowed, &self.path(key), format!("{key} must be present, not unknown"));
                None
            }
        }
    }

    /// A present value parsed by `f`.
    pub(crate) fn present_with<T>(
        &self,
        r: &mut Reasons,
        key: &str,
        f: impl FnOnce(&mut Reasons, &'a Value, &str) -> Option<T>,
    ) -> Option<T> {
        let v = self.present(r, key)?;
        f(r, v, &self.path(key))
    }

    /// A tri-state value parsed by `f`. With `required`, absent is an error.
    pub(crate) fn tri<T>(
        &self,
        r: &mut Reasons,
        key: &str,
        required: bool,
        f: impl FnOnce(&mut Reasons, &'a Value, &str) -> Option<T>,
    ) -> Option<Tri<T>> {
        match self.slot(r, key)? {
            Slot::Value(v) => f(r, v, &self.path(key)).map(Tri::Present),
            Slot::Unknown => Some(Tri::Unknown),
            Slot::Absent if required => {
                r.push(ReasonCode::MissingRequired, &self.path(key), format!("{key} is required (it may be unknown)"));
                None
            }
            Slot::Absent => Some(Tri::Absent),
        }
    }
}

pub(crate) fn string(r: &mut Reasons, v: &Value, path: &str) -> Option<String> {
    match v {
        Value::String(s) if s.is_empty() => {
            r.push(ReasonCode::EmptyValue, path, "must not be empty");
            None
        }
        Value::String(s) => Some(s.clone()),
        other => {
            r.push(ReasonCode::WrongType, path, format!("expected a string, found {}", kind(other)));
            None
        }
    }
}

/// A non-empty string that must be one of `allowed`.
pub(crate) fn one_of(allowed: &'static [&'static str]) -> impl Fn(&mut Reasons, &Value, &str) -> Option<String> {
    move |r, v, path| {
        let s = string(r, v, path)?;
        if allowed.contains(&s.as_str()) {
            Some(s)
        } else {
            r.push(ReasonCode::NotAllowedValue, path, format!("{s:?} is not one of {allowed:?}"));
            None
        }
    }
}

/// An integer in `[min, 2^53 - 1]`: larger integers are not exact for consumers that read
/// JSON numbers as doubles, so the spec never uses them.
pub(crate) fn u64_at_least(min: u64) -> impl Fn(&mut Reasons, &Value, &str) -> Option<u64> {
    move |r, v, path| match v.as_u64() {
        Some(n) if n > MAX_SAFE_INTEGER => {
            r.push(
                ReasonCode::OutOfRange,
                path,
                format!("{n} is above 2^53 - 1, the largest integer every reader keeps exact"),
            );
            None
        }
        Some(n) if n >= min => Some(n),
        Some(n) => {
            r.push(ReasonCode::OutOfRange, path, format!("{n} is below the minimum {min}"));
            None
        }
        None if v.is_number() => {
            r.push(ReasonCode::OutOfRange, path, format!("{v} is not a non-negative integer"));
            None
        }
        None => {
            r.push(ReasonCode::WrongType, path, format!("expected an integer, found {}", kind(v)));
            None
        }
    }
}

/// A number in `[min, max]`, or `[min, max)` when `max_exclusive`.
pub(crate) fn number_in(min: f64, max: f64, max_exclusive: bool) -> impl Fn(&mut Reasons, &Value, &str) -> Option<f64> {
    move |r, v, path| {
        let Some(n) = v.as_f64() else {
            r.push(ReasonCode::WrongType, path, format!("expected a number, found {}", kind(v)));
            return None;
        };
        let above = if max_exclusive { n >= max } else { n > max };
        if n < min || above || !n.is_finite() {
            let close = if max_exclusive { ")" } else { "]" };
            r.push(ReasonCode::OutOfRange, path, format!("{n} is outside [{min}, {max}{close}"));
            return None;
        }
        Some(n)
    }
}

pub(crate) fn boolean(r: &mut Reasons, v: &Value, path: &str) -> Option<bool> {
    v.as_bool().or_else(|| {
        r.push(ReasonCode::WrongType, path, format!("expected a boolean, found {}", kind(v)));
        None
    })
}

/// An array of non-empty, unique strings, optionally required to be non-empty.
pub(crate) fn string_set(non_empty: bool) -> impl Fn(&mut Reasons, &Value, &str) -> Option<Vec<String>> {
    move |r, v, path| {
        let Value::Array(items) = v else {
            r.push(ReasonCode::WrongType, path, format!("expected an array, found {}", kind(v)));
            return None;
        };
        if non_empty && items.is_empty() {
            r.push(ReasonCode::EmptyValue, path, "must have at least one entry");
            return None;
        }
        let mut out: Vec<String> = Vec::with_capacity(items.len());
        let mut ok = true;
        for (i, item) in items.iter().enumerate() {
            let p = join(path, &i.to_string());
            match string(r, item, &p) {
                Some(s) if out.contains(&s) => {
                    r.push(ReasonCode::Duplicate, &p, format!("{s:?} appears more than once"));
                    ok = false;
                }
                Some(s) => out.push(s),
                None => ok = false,
            }
        }
        ok.then_some(out)
    }
}

/// `sha256:` followed by 64 lowercase hex digits.
pub(crate) fn sha256_ref(r: &mut Reasons, v: &Value, path: &str) -> Option<String> {
    let s = string(r, v, path)?;
    let ok = s
        .strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    if ok {
        Some(s)
    } else {
        r.push(ReasonCode::BadFormat, path, "expected sha256: followed by 64 lowercase hex digits");
        None
    }
}
