//! Protocol Buffers wire format, for adapters whose public format is a `.proto` schema: a
//! message read into a JSON tree by a static schema, and written back. Only what those
//! schemas use: proto3 `optional` and `repeated` fields (never packed), strings, bytes, bools,
//! doubles, floats, 32- and 64-bit integers, enums and nested messages.
//!
//! The tree keeps the `.proto` field names. Bytes are lower-case hex. A float keeps its shortest decimal form, so 0.9
//! stays 0.9 and is written back as the same 32 bits. Writing is canonical: fields in number
//! order, the order every protobuf library writes. A field the schema does not define, a
//! non-repeated field sent twice, an enum number the schema does not name and a non-finite
//! number are refused, each with its source pointer.

use pidgin_core::{Reason, ReasonCode};
use serde_json::{Map, Value};

use crate::bits::{hex, unhex};
use crate::build::reason;

/// What a field holds on the wire and in the tree.
#[derive(Debug)]
pub enum Ty {
    Str,
    /// `bytes`, lower-case hex in the tree.
    Bytes,
    Bool,
    Double,
    Float,
    Int32,
    Int64,
    Uint32,
    /// `sint32`: zigzag, so a small negative number is short.
    Sint32,
    Fixed32,
    Sfixed32,
    Enum(&'static [&'static str]),
    Msg(&'static Msg),
}

#[derive(Debug)]
pub struct Field {
    pub num: u32,
    pub name: &'static str,
    pub ty: Ty,
    pub repeated: bool,
}

/// A message: its fields in number order.
#[derive(Debug)]
pub struct Msg {
    pub fields: &'static [Field],
}

/// Shorthand for a field.
pub const fn f(num: u32, name: &'static str, ty: Ty) -> Field {
    Field { num, name, ty, repeated: false }
}

/// Shorthand for a repeated field.
pub const fn rep(num: u32, name: &'static str, ty: Ty) -> Field {
    Field { num, name, ty, repeated: true }
}

const VARINT: u8 = 0;
const I64: u8 = 1;
const LEN: u8 = 2;
const I32: u8 = 5;

struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
}

/// Messages nested deeper than this are refused before they are read, so a message that
/// nests itself (a sub-class of a sub-class...) cannot exhaust the stack.
const MAX_DEPTH: usize = 32;

/// Read `src` as `msg`. Paths in reasons are source pointers under `path`.
pub fn decode(src: &[u8], msg: &Msg, path: &str) -> Result<Map<String, Value>, Vec<Reason>> {
    decode_at(src, msg, path, 0)
}

fn decode_at(src: &[u8], msg: &Msg, path: &str, depth: usize) -> Result<Map<String, Value>, Vec<Reason>> {
    let bad = |p: &str, detail: String| vec![reason(ReasonCode::BadFormat, p, detail)];
    let mut out = Map::new();
    let mut w = Wire(src);
    while !w.0.is_empty() {
        let key = w.varint().ok_or_else(|| bad(path, "a field key runs past the end".into()))?;
        let (num, wire) = ((key >> 3) as u32, (key & 7) as u8);
        let Some(field) = msg.fields.iter().find(|f| f.num == num) else {
            return Err(vec![reason(
                ReasonCode::UnknownField,
                &format!("{path}/{num}"),
                format!("field number {num} is not defined by the schema"),
            )]);
        };
        let p = format!("{path}/{}", field.name);
        let want = match field.ty {
            Ty::Str | Ty::Bytes | Ty::Msg(_) => LEN,
            Ty::Double => I64,
            Ty::Float | Ty::Fixed32 | Ty::Sfixed32 => I32,
            Ty::Bool | Ty::Int32 | Ty::Int64 | Ty::Uint32 | Ty::Sint32 | Ty::Enum(_) => VARINT,
        };
        if wire != want {
            return Err(bad(&p, format!("wire type {wire}, the schema says {want}")));
        }
        let short = || bad(&p, "the value runs past the end".into());
        let value = match &field.ty {
            Ty::Str | Ty::Bytes | Ty::Msg(_) => {
                let n = w.varint().and_then(|n| usize::try_from(n).ok()).ok_or_else(short)?;
                let bytes = w.take(n).ok_or_else(short)?;
                match &field.ty {
                    Ty::Msg(m) => {
                        let at = if field.repeated {
                            let i = out.get(field.name).and_then(Value::as_array).map_or(0, Vec::len);
                            format!("{p}/{i}")
                        } else {
                            p.clone()
                        };
                        if depth == MAX_DEPTH {
                            return Err(bad(&at, format!("messages nested more than {MAX_DEPTH} deep")));
                        }
                        Value::Object(decode_at(bytes, m, &at, depth + 1)?)
                    }
                    Ty::Bytes => Value::String(hex(bytes)),
                    _ => Value::String(
                        String::from_utf8(bytes.to_vec()).map_err(|_| bad(&p, "a string that is not UTF-8".into()))?,
                    ),
                }
            }
            Ty::Double => {
                let v = f64::from_le_bytes(w.take(8).ok_or_else(short)?.try_into().unwrap_or_default());
                finite(v, &p)?
            }
            Ty::Float => {
                let v = f32::from_le_bytes(w.take(4).ok_or_else(short)?.try_into().unwrap_or_default());
                if !v.is_finite() {
                    return Err(bad(&p, format!("{v} is not a finite number")));
                }
                // The shortest decimal that reads back as these 32 bits.
                finite(v.to_string().parse().unwrap_or_default(), &p)?
            }
            Ty::Fixed32 => Value::from(u32::from_le_bytes(w.take(4).ok_or_else(short)?.try_into().unwrap_or_default())),
            Ty::Sfixed32 => {
                Value::from(i32::from_le_bytes(w.take(4).ok_or_else(short)?.try_into().unwrap_or_default()))
            }
            Ty::Bool => Value::from(w.varint().ok_or_else(short)? != 0),
            Ty::Int32 => Value::from(w.varint().ok_or_else(short)? as i32),
            Ty::Uint32 => Value::from(w.varint().ok_or_else(short)? as u32),
            Ty::Sint32 => {
                let n = w.varint().ok_or_else(short)? as u32;
                Value::from((n >> 1) as i32 ^ -((n & 1) as i32))
            }
            Ty::Int64 => {
                let v = w.varint().ok_or_else(short)? as i64;
                if v.unsigned_abs() > pidgin_core::MAX_SAFE_INTEGER {
                    return Err(vec![reason(ReasonCode::OutOfRange, &p, format!("{v} is above 2^53 - 1"))]);
                }
                Value::from(v)
            }
            Ty::Enum(names) => {
                let n = w.varint().ok_or_else(short)? as i32;
                let name = usize::try_from(n).ok().and_then(|i| names.get(i)).filter(|s| !s.is_empty());
                Value::from(*name.ok_or_else(|| {
                    vec![reason(ReasonCode::NotAllowedValue, &p, format!("enum value {n} is not named by the schema"))]
                })?)
            }
        };
        if field.repeated {
            if let Value::Array(a) = out.entry(field.name).or_insert_with(|| Value::Array(vec![])) {
                a.push(value);
            }
        } else if out.insert(field.name.to_owned(), value).is_some() {
            return Err(vec![reason(ReasonCode::Duplicate, &p, "a field that is not repeated, sent twice")]);
        }
    }
    Ok(out)
}

/// A whole number is kept as an integer, as a reader that holds every JSON number as a double
/// writes it back (1.0 is 1); -0.0 stays a float so its sign survives.
fn finite(v: f64, p: &str) -> Result<Value, Vec<Reason>> {
    if v.fract() == 0.0 && v.abs() <= pidgin_core::MAX_SAFE_INTEGER as f64 && !(v == 0.0 && v.is_sign_negative()) {
        return Ok(Value::from(v as i64));
    }
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .ok_or_else(|| vec![reason(ReasonCode::BadFormat, p, format!("{v} is not a finite number"))])
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Write `tree` as `msg`, canonically. A key the schema does not define, or a value of the
/// wrong type, is refused with its pointer.
pub fn encode(tree: &Map<String, Value>, msg: &Msg, path: &str) -> Result<Vec<u8>, Vec<Reason>> {
    if let Some(k) = tree.keys().find(|k| !msg.fields.iter().any(|f| f.name == k.as_str())) {
        return Err(vec![reason(ReasonCode::UnknownField, &format!("{path}/{k}"), "not a field of this message")]);
    }
    let mut out = Vec::new();
    for field in msg.fields {
        let Some(v) = tree.get(field.name) else { continue };
        let p = format!("{path}/{}", field.name);
        let items: Vec<(String, &Value)> = match (field.repeated, v) {
            (true, Value::Array(a)) => a.iter().enumerate().map(|(i, v)| (format!("{p}/{i}"), v)).collect(),
            (false, v) => vec![(p.clone(), v)],
            (true, _) => return Err(vec![reason(ReasonCode::WrongType, &p, "a repeated field is an array")]),
        };
        for (p, v) in items {
            let wrong = || vec![reason(ReasonCode::WrongType, &p, "does not fit the field's type")];
            let varint = |n: u64| {
                let mut b = vec![];
                put_varint(&mut b, n);
                (VARINT, b)
            };
            let int32 = || v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(wrong);
            let uint32 = || v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(wrong);
            let (wire, body): (u8, Vec<u8>) = match &field.ty {
                Ty::Str => (LEN, v.as_str().ok_or_else(wrong)?.as_bytes().to_vec()),
                Ty::Bytes => (LEN, v.as_str().and_then(unhex).ok_or_else(wrong)?),
                Ty::Msg(m) => (LEN, encode(v.as_object().ok_or_else(wrong)?, m, &p)?),
                Ty::Double => (I64, v.as_f64().ok_or_else(wrong)?.to_le_bytes().to_vec()),
                Ty::Float => (I32, (v.as_f64().ok_or_else(wrong)? as f32).to_le_bytes().to_vec()),
                Ty::Fixed32 => (I32, uint32()?.to_le_bytes().to_vec()),
                Ty::Sfixed32 => (I32, int32()?.to_le_bytes().to_vec()),
                Ty::Bool => varint(u64::from(v.as_bool().ok_or_else(wrong)?)),
                Ty::Int32 => varint(i64::from(int32()?) as u64),
                Ty::Int64 => varint(v.as_i64().ok_or_else(wrong)? as u64),
                Ty::Uint32 => varint(u64::from(uint32()?)),
                Ty::Sint32 => {
                    let n = int32()?;
                    varint(u64::from((n << 1 ^ n >> 31) as u32))
                }
                Ty::Enum(names) => {
                    let s = v.as_str().ok_or_else(wrong)?;
                    let n = names.iter().position(|n| !n.is_empty() && *n == s).ok_or_else(wrong)?;
                    varint(n as u64)
                }
            };
            put_varint(&mut out, u64::from(field.num) << 3 | u64::from(wire));
            if wire == LEN {
                put_varint(&mut out, body.len() as u64);
            }
            out.extend(body);
        }
    }
    Ok(out)
}

/// Every leaf of `tree` as `(source pointer, value)`, in field-number order. An empty
/// message is a leaf, `{}`, so its presence survives a rebuild with [`insert`].
pub fn leaves(tree: &Map<String, Value>, msg: &Msg, path: &str, out: &mut Vec<(String, Value)>) {
    for field in msg.fields {
        let Some(v) = tree.get(field.name) else { continue };
        let p = format!("{path}/{}", field.name);
        let items: Vec<(String, &Value)> = match v {
            Value::Array(a) if field.repeated => a.iter().enumerate().map(|(i, v)| (format!("{p}/{i}"), v)).collect(),
            v => vec![(p, v)],
        };
        for (p, v) in items {
            match (&field.ty, v) {
                (Ty::Msg(m), Value::Object(o)) if !o.is_empty() => leaves(o, m, &p, out),
                (_, v) => out.push((p, v.clone())),
            }
        }
    }
}

/// Put `value` at `pointer` (`/a/0/b`) in `tree`, making the objects and arrays on the way.
/// A numeric segment is an array index; an array grows to fit it.
pub fn insert(tree: &mut Map<String, Value>, pointer: &str, value: Value) {
    let segs: Vec<&str> = pointer.trim_start_matches('/').split('/').collect();
    let Some((first, rest)) = segs.split_first() else { return };
    let next_is_index = |i: usize| segs.get(i).is_some_and(|s| s.parse::<usize>().is_ok());
    let fresh = |i: usize| if next_is_index(i) { Value::Array(vec![]) } else { Value::Object(Map::new()) };
    let mut at = if rest.is_empty() {
        tree.insert((*first).to_owned(), value);
        return;
    } else {
        tree.entry(*first).or_insert_with(|| fresh(1))
    };
    for (i, seg) in rest.iter().enumerate() {
        let last = i + 1 == rest.len();
        let slot = match at {
            Value::Array(a) => {
                let n = seg.parse::<usize>().unwrap_or(0);
                if a.len() <= n {
                    a.resize(n + 1, Value::Null);
                }
                &mut a[n]
            }
            Value::Object(o) => o.entry(*seg).or_insert(Value::Null),
            _ => return,
        };
        if last {
            *slot = value;
            return;
        }
        if slot.is_null() {
            *slot = fresh(i + 2);
        }
        at = slot;
    }
}

/// One top-level field as it is on the wire.
#[derive(Debug, Clone, Copy)]
pub enum Raw<'a> {
    Varint(u64),
    Len(&'a [u8]),
    Fixed(u64),
}

/// The top-level fields of `src` in wire order, without a schema: for reading a few fields of
/// a message no adapter maps. `None` when the bytes are not a protobuf message.
pub fn scan(src: &[u8]) -> Option<Vec<(u32, Raw<'_>)>> {
    let mut w = Wire(src);
    let mut out = vec![];
    while !w.0.is_empty() {
        let key = w.varint()?;
        let num = u32::try_from(key >> 3).ok()?;
        let raw = match (key & 7) as u8 {
            VARINT => Raw::Varint(w.varint()?),
            LEN => {
                let n = usize::try_from(w.varint()?).ok()?;
                Raw::Len(w.take(n)?)
            }
            I64 => Raw::Fixed(u64::from_le_bytes(w.take(8)?.try_into().ok()?)),
            I32 => Raw::Fixed(u64::from(u32::from_le_bytes(w.take(4)?.try_into().ok()?))),
            _ => return None,
        };
        out.push((num, raw));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    static INNER: Msg = Msg { fields: &[f(1, "x", Ty::Double), f(2, "c", Ty::Float)] };
    static OUTER: Msg = Msg {
        fields: &[
            f(1, "s", Ty::Str),
            f(2, "n", Ty::Int32),
            rep(3, "inner", Ty::Msg(&INNER)),
            f(4, "e", Ty::Enum(&["UNSPECIFIED", "ONE"])),
            f(5, "big", Ty::Int64),
        ],
    };

    #[test]
    fn a_message_reads_and_writes_back_byte_for_byte() {
        let tree = serde_json::json!({
            "s": "node", "n": -5, "e": "ONE", "big": 1_700_000_000,
            "inner": [{"x": 51.25, "c": 0.9}, {}, {"x": 788, "c": 0.1}]
        });
        let bytes = encode(tree.as_object().unwrap(), &OUTER, "").unwrap();
        let back = decode(&bytes, &OUTER, "").unwrap();
        assert_eq!(Value::Object(back.clone()), tree);
        assert_eq!(encode(&back, &OUTER, "").unwrap(), bytes);
        let mut flat = vec![];
        leaves(&back, &OUTER, "", &mut flat);
        let mut rebuilt = Map::new();
        for (p, v) in flat.into_iter().rev() {
            insert(&mut rebuilt, &p, v);
        }
        assert_eq!(rebuilt, back, "leaves put back in any order rebuild the tree");
    }

    /// The values protobuf's encoding guide works by hand (150 is 96 01; zigzag -2 is 3), and the
    /// ends of each type's range.
    #[test]
    fn each_integer_type_has_its_own_wire_form() {
        static M: Msg = Msg {
            fields: &[
                f(1, "u", Ty::Uint32),
                f(2, "s", Ty::Sint32),
                f(3, "x", Ty::Fixed32),
                f(4, "y", Ty::Sfixed32),
                f(5, "b", Ty::Bool),
                f(6, "raw", Ty::Bytes),
            ],
        };
        for (tree, wire) in [
            (serde_json::json!({"u": 150}), "089601"),
            (serde_json::json!({"u": u32::MAX}), "08ffffffff0f"),
            (serde_json::json!({"s": -2}), "1003"),
            (serde_json::json!({"s": i32::MAX}), "10feffffff0f"),
            (serde_json::json!({"s": i32::MIN}), "10ffffffff0f"),
            (serde_json::json!({"x": 0xdead_beef_u32}), "1defbeadde"),
            (serde_json::json!({"y": -2}), "25feffffff"),
            (serde_json::json!({"b": true}), "2801"),
            (serde_json::json!({"b": false, "raw": "00ff"}), "2800320200ff"),
        ] {
            assert_eq!(hex(&encode(tree.as_object().unwrap(), &M, "").unwrap()), wire);
            assert_eq!(Value::Object(decode(&unhex(wire).unwrap(), &M, "").unwrap()), tree);
        }
        for tree in [
            serde_json::json!({"u": -1}),
            serde_json::json!({"x": 1_u64 << 32}),
            serde_json::json!({"y": 1_u64 << 31}),
            serde_json::json!({"b": 1}),
            serde_json::json!({"raw": "0"}),
        ] {
            assert!(encode(tree.as_object().unwrap(), &M, "").is_err(), "{tree}");
        }
    }

    #[test]
    fn what_the_schema_does_not_define_is_refused_with_its_place() {
        // Field 9, a varint.
        let err = decode(&[0x48, 0x01], &OUTER, "").unwrap_err();
        assert_eq!((err[0].code, err[0].path.as_str()), (ReasonCode::UnknownField, "/9"));
        // Enum number 7.
        let err = decode(&[0x20, 0x07], &OUTER, "").unwrap_err();
        assert_eq!((err[0].code, err[0].path.as_str()), (ReasonCode::NotAllowedValue, "/e"));
        // Field 1 twice.
        let err = decode(&[0x0a, 0x01, b'a', 0x0a, 0x01, b'b'], &OUTER, "").unwrap_err();
        assert_eq!(err[0].code, ReasonCode::Duplicate);
        // A length past the end.
        assert!(decode(&[0x0a, 0x05, b'a'], &OUTER, "").is_err());
    }
}
