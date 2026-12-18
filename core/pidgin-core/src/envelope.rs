//! The envelope: one record, seven primitive groups and the raw payload.
//! See `spec/v0/envelope.md`. The only way to build an [`Envelope`] is [`Envelope::from_value`],
//! so every envelope in memory has passed boundary validation.

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use serde_json::Value;

use crate::read::{self, Obj, Slot, join, kind};
use crate::reason::{Reason, ReasonCode, Reasons};
use crate::registry::Registry;
use crate::tri::{Tri, UNKNOWN_KEY};

pub const SPEC_VERSION: &str = "0.2.0";

const ENTITY_KINDS: &[&str] = &["track", "platform", "sensor", "observation", "message"];
const SOURCE_CLOCKS: &[&str] = &["gps", "ntp", "free_running"];
const DATUMS: &[&str] = &["WGS84"];
const ALTITUDE_REFS: &[&str] = &["HAE", "MSL", "AGL"];
const COURSE_REFS: &[&str] = &["true", "magnetic"];
/// Groups a field marking may point into.
const MARKABLE_GROUPS: &[&str] = &["identity", "time", "space", "uncertainty", "provenance"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Envelope {
    pub spec_version: String,
    pub record_id: String,
    pub source: Source,
    pub mapping: MappingRef,
    pub identity: Identity,
    pub time: Time,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub space: Tri<Space>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub uncertainty: Tri<Uncertainty>,
    pub provenance: Provenance,
    pub releasability: Marking,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub field_markings: BTreeMap<String, Marking>,
    /// Pointers to primitives held at egress. A withheld field is not absent: the source sent
    /// it, and it was not released to this consumer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub withheld: Vec<String>,
    pub payload: Payload,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Source {
    pub system: String,
    pub schema_hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MappingRef {
    pub id: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Identity {
    pub entity_id: String,
    pub kind: String,
    pub crosswalk: Vec<SourceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceId {
    pub system: String,
    pub native_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Time {
    pub observed_at: Tri<Instant>,
    pub received_at: Tri<Instant>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub source_clock: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub valid_until: Tri<Instant>,
}

/// The largest integer every JSON consumer reads exactly: 2^53 - 1 (JavaScript's
/// `Number.MAX_SAFE_INTEGER`). Every integer in the envelope stays at or below it.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// An instant: whole seconds since 1970-01-01T00:00:00Z (UTC) plus nanoseconds.
///
/// Encoded as `{"s": <int>, "ns": <int>}`. A single nanosecond count would pass 2^53 and be
/// rounded by any consumer that reads JSON numbers as doubles; both parts here stay exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Instant {
    pub s: u64,
    pub ns: u32,
}

impl Instant {
    pub const NS_PER_S: u32 = 1_000_000_000;

    /// `None` when `s` is above [`MAX_SAFE_INTEGER`] or `ns` is not below one second.
    pub fn new(s: u64, ns: u32) -> Option<Instant> {
        (s <= MAX_SAFE_INTEGER && ns < Self::NS_PER_S).then_some(Instant { s, ns })
    }

    /// Nanoseconds since the epoch.
    pub fn total_ns(self) -> u128 {
        u128::from(self.s) * u128::from(Self::NS_PER_S) + u128::from(self.ns)
    }

    /// The instant `total` nanoseconds after the epoch, if it is in range.
    pub fn from_total_ns(total: u128) -> Option<Instant> {
        let per = u128::from(Self::NS_PER_S);
        let s = u64::try_from(total / per).ok()?;
        Instant::new(s, (total % per) as u32)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Space {
    pub datum: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub position: Tri<Position>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub altitude: Tri<Altitude>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub course: Tri<Course>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub speed_mps: Tri<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Position {
    pub lat_deg: f64,
    pub lon_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Altitude {
    pub value_m: f64,
    pub reference: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Course {
    pub value_deg: f64,
    pub reference: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Uncertainty {
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub cep_m: Tri<f64>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub covariance_enu_m2: Tri<[f64; 6]>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub confidence: Tri<f64>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub stale: Tri<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Provenance {
    pub originator: Tri<String>,
    pub chain: Vec<Hop>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hop {
    pub step: String,
    pub mapping_hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Marking {
    pub scheme: String,
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dissem: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rel_to: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub originator: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Payload {
    pub content_type: String,
    pub raw_b64: String,
    /// Unmapped source fields, keyed by source JSON pointer. Ordered for determinism.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Value>,
}

impl Envelope {
    /// Validate untrusted JSON against the spec and the loaded marking registry.
    /// Every violation found is returned, sorted by path.
    pub fn from_value(v: &Value, reg: &Registry) -> Result<Envelope, Vec<Reason>> {
        let mut r = Reasons::default();
        let built = parse(&mut r, v, reg);
        match built {
            Some(env) if r.is_empty() => Ok(env),
            _ => {
                if r.is_empty() {
                    // Unreachable by construction; kept so a quarantine never has zero reasons.
                    r.push(ReasonCode::BadFormat, "", "record rejected");
                }
                Err(r.into_sorted())
            }
        }
    }
}

fn parse(r: &mut Reasons, v: &Value, reg: &Registry) -> Option<Envelope> {
    let top = Obj::new(
        r,
        v,
        "",
        &[
            "spec_version",
            "record_id",
            "source",
            "mapping",
            "identity",
            "time",
            "space",
            "uncertainty",
            "provenance",
            "releasability",
            "field_markings",
            "withheld",
            "payload",
        ],
    )?;
    let spec_version = top.present_with(r, "spec_version", |r, v, p| {
        let s = read::string(r, v, p)?;
        if s == SPEC_VERSION {
            Some(s)
        } else {
            r.push(
                ReasonCode::UnsupportedVersion,
                p,
                format!("spec version {s:?} is not supported; expected {SPEC_VERSION}"),
            );
            None
        }
    });
    let record_id = top.present_with(r, "record_id", uuid_v7);
    let source = top.present_with(r, "source", |r, v, p| {
        let o = Obj::new(r, v, p, &["system", "schema_hash"])?;
        let system = o.present_with(r, "system", read::string);
        let schema_hash = o.present_with(r, "schema_hash", read::sha256_ref);
        Some(Source { system: system?, schema_hash: schema_hash? })
    });
    let mapping = top.present_with(r, "mapping", |r, v, p| {
        let o = Obj::new(r, v, p, &["id", "version"])?;
        let id = o.present_with(r, "id", read::string);
        let version = o.present_with(r, "version", read::u64_at_least(1));
        Some(MappingRef { id: id?, version: version? })
    });
    let identity = top.present_with(r, "identity", identity);
    let time = top.present_with(r, "time", time);
    let space = top.tri(r, "space", false, space);
    let uncertainty = top.tri(r, "uncertainty", false, uncertainty);
    let provenance = top.present_with(r, "provenance", provenance);
    let releasability = match top.slot(r, "releasability") {
        Some(Slot::Value(m)) => marking(r, m, "/releasability", reg),
        Some(Slot::Absent) => {
            r.push(ReasonCode::MarkingMissing, "/releasability", "a record with no marking does not leave the node");
            None
        }
        Some(Slot::Unknown) => {
            r.push(ReasonCode::MarkingUnknown, "/releasability", "an unknown marking is held, never guessed");
            None
        }
        None => None,
    };
    let field_markings = match top.slot(r, "field_markings") {
        Some(Slot::Absent) => Some(BTreeMap::new()),
        Some(Slot::Value(fm)) => field_markings(r, fm, v, releasability.as_ref(), reg),
        Some(Slot::Unknown) => {
            r.push(ReasonCode::UnknownNotAllowed, "/field_markings", "field markings must be present or omitted");
            None
        }
        None => None,
    };
    let withheld = optional_set(r, &top, "withheld").and_then(|w| withheld(r, w.unwrap_or_default(), v));
    let payload = top.present_with(r, "payload", payload);
    Some(Envelope {
        spec_version: spec_version?,
        record_id: record_id?,
        source: source?,
        mapping: mapping?,
        identity: identity?,
        time: time?,
        space: space?,
        uncertainty: uncertainty?,
        provenance: provenance?,
        releasability: releasability?,
        field_markings: field_markings?,
        withheld: withheld?,
        payload: payload?,
    })
}

/// A UUIDv7 in lowercase canonical form.
fn uuid_v7(r: &mut Reasons, v: &Value, p: &str) -> Option<String> {
    let s = read::string(r, v, p)?;
    let b = s.as_bytes();
    let ok = b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(&c),
        })
        && b[14] == b'7'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b');
    if ok {
        Some(s)
    } else {
        r.push(ReasonCode::BadFormat, p, "expected a lowercase canonical UUIDv7");
        None
    }
}

/// An array of objects, each parsed by `f`; must have at least one entry.
fn non_empty_list<T>(
    r: &mut Reasons,
    v: &Value,
    p: &str,
    f: impl Fn(&mut Reasons, &Value, &str) -> Option<T>,
) -> Option<Vec<T>> {
    let Value::Array(items) = v else {
        r.push(ReasonCode::WrongType, p, format!("expected an array, found {}", kind(v)));
        return None;
    };
    if items.is_empty() {
        r.push(ReasonCode::EmptyValue, p, "must have at least one entry");
        return None;
    }
    let parsed: Vec<Option<T>> =
        items.iter().enumerate().map(|(i, item)| f(r, item, &join(p, &i.to_string()))).collect();
    parsed.into_iter().collect()
}

fn identity(r: &mut Reasons, v: &Value, p: &str) -> Option<Identity> {
    let o = Obj::new(r, v, p, &["entity_id", "kind", "crosswalk"])?;
    let entity_id = o.present_with(r, "entity_id", read::string);
    let kind = o.present_with(r, "kind", read::one_of(ENTITY_KINDS));
    let crosswalk = o.present_with(r, "crosswalk", |r, v, p| {
        let list = non_empty_list(r, v, p, |r, v, p| {
            let o = Obj::new(r, v, p, &["system", "native_id"])?;
            let system = o.present_with(r, "system", read::string);
            let native_id = o.present_with(r, "native_id", read::string);
            Some(SourceId { system: system?, native_id: native_id? })
        })?;
        for (i, id) in list.iter().enumerate() {
            if list[..i].contains(id) {
                r.push(ReasonCode::Duplicate, &join(p, &i.to_string()), "crosswalk entry repeated");
            }
        }
        Some(list)
    });
    Some(Identity { entity_id: entity_id?, kind: kind?, crosswalk: crosswalk? })
}

fn time(r: &mut Reasons, v: &Value, p: &str) -> Option<Time> {
    let o = Obj::new(r, v, p, &["observed_at", "received_at", "source_clock", "valid_until"])?;
    let observed_at = o.tri(r, "observed_at", true, instant);
    let received_at = o.tri(r, "received_at", true, instant);
    let source_clock = o.tri(r, "source_clock", false, read::one_of(SOURCE_CLOCKS));
    let valid_until = o.tri(r, "valid_until", false, instant);
    Some(Time {
        observed_at: observed_at?,
        received_at: received_at?,
        source_clock: source_clock?,
        valid_until: valid_until?,
    })
}

fn instant(r: &mut Reasons, v: &Value, p: &str) -> Option<Instant> {
    let o = Obj::new(r, v, p, &["s", "ns"])?;
    let s = o.present_with(r, "s", read::u64_at_least(0));
    let ns = o.present_with(r, "ns", |r, v, p| {
        let n = read::u64_at_least(0)(r, v, p)?;
        if n < u64::from(Instant::NS_PER_S) {
            Some(n as u32)
        } else {
            r.push(ReasonCode::OutOfRange, p, format!("{n} is not below one second (1000000000 ns)"));
            None
        }
    });
    Instant::new(s?, ns?)
}

fn space(r: &mut Reasons, v: &Value, p: &str) -> Option<Space> {
    let o = Obj::new(r, v, p, &["datum", "position", "altitude", "course", "speed_mps"])?;
    let datum = o.tri(r, "datum", true, read::one_of(DATUMS));
    let position = o.tri(r, "position", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["lat_deg", "lon_deg"])?;
        let lat = o.present_with(r, "lat_deg", read::number_in(-90.0, 90.0, false));
        let lon = o.present_with(r, "lon_deg", read::number_in(-180.0, 180.0, false));
        Some(Position { lat_deg: lat?, lon_deg: lon? })
    });
    let altitude = o.tri(r, "altitude", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["value_m", "reference"])?;
        let value = o.present_with(r, "value_m", read::number_in(f64::MIN, f64::MAX, false));
        let reference = o.tri(r, "reference", true, read::one_of(ALTITUDE_REFS));
        Some(Altitude { value_m: value?, reference: reference? })
    });
    let course = o.tri(r, "course", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["value_deg", "reference"])?;
        let value = o.present_with(r, "value_deg", read::number_in(0.0, 360.0, true));
        let reference = o.tri(r, "reference", true, read::one_of(COURSE_REFS));
        Some(Course { value_deg: value?, reference: reference? })
    });
    let speed_mps = o.tri(r, "speed_mps", false, read::number_in(0.0, f64::MAX, false));
    Some(Space { datum: datum?, position: position?, altitude: altitude?, course: course?, speed_mps: speed_mps? })
}

fn uncertainty(r: &mut Reasons, v: &Value, p: &str) -> Option<Uncertainty> {
    let o = Obj::new(r, v, p, &["cep_m", "covariance_enu_m2", "confidence", "stale"])?;
    let cep_m = o.tri(r, "cep_m", false, read::number_in(0.0, f64::MAX, false));
    let covariance = o.tri(r, "covariance_enu_m2", false, covariance);
    let confidence = o.tri(r, "confidence", false, read::number_in(0.0, 1.0, false));
    let stale = o.tri(r, "stale", false, read::boolean);
    Some(Uncertainty { cep_m: cep_m?, covariance_enu_m2: covariance?, confidence: confidence?, stale: stale? })
}

/// Upper triangle of the ENU covariance: ee, en, eu, nn, nu, uu. Diagonal terms are 0 or more.
fn covariance(r: &mut Reasons, v: &Value, p: &str) -> Option<[f64; 6]> {
    let items = match v {
        Value::Array(items) if items.len() == 6 => items,
        Value::Array(items) => {
            r.push(ReasonCode::BadFormat, p, format!("expected 6 numbers, found {}", items.len()));
            return None;
        }
        other => {
            r.push(ReasonCode::WrongType, p, format!("expected an array, found {}", kind(other)));
            return None;
        }
    };
    let mut out = [0.0; 6];
    let mut ok = true;
    for (i, item) in items.iter().enumerate() {
        let min = if matches!(i, 0 | 3 | 5) { 0.0 } else { f64::MIN };
        match read::number_in(min, f64::MAX, false)(r, item, &join(p, &i.to_string())) {
            Some(n) => out[i] = n,
            None => ok = false,
        }
    }
    ok.then_some(out)
}

fn provenance(r: &mut Reasons, v: &Value, p: &str) -> Option<Provenance> {
    let o = Obj::new(r, v, p, &["originator", "chain"])?;
    let originator = o.tri(r, "originator", true, read::string);
    let chain = o.present_with(r, "chain", |r, v, p| {
        non_empty_list(r, v, p, |r, v, p| {
            let o = Obj::new(r, v, p, &["step", "mapping_hash"])?;
            let step = o.present_with(r, "step", read::string);
            let mapping_hash = o.present_with(r, "mapping_hash", read::sha256_ref);
            Some(Hop { step: step?, mapping_hash: mapping_hash? })
        })
    });
    Some(Provenance { originator: originator?, chain: chain? })
}

/// A marking block, checked against the registry. No default branch: anything not found
/// in the registry is a reason.
pub(crate) fn marking(r: &mut Reasons, v: &Value, p: &str, reg: &Registry) -> Option<Marking> {
    let o = Obj::new(r, v, p, &["scheme", "level", "dissem", "rel_to", "originator"])?;
    let scheme_id = o.present_with(r, "scheme", read::string);
    let level = o.present_with(r, "level", read::string);
    let dissem = optional_set(r, &o, "dissem");
    let rel_to = optional_set(r, &o, "rel_to");
    let originator = o.tri(r, "originator", false, read::string);

    let scheme = scheme_id.as_ref().and_then(|id| {
        let found = reg.scheme(id);
        if found.is_none() {
            r.push(
                ReasonCode::MarkingSchemeUnknown,
                &o.path("scheme"),
                format!("scheme {id:?} is not in the loaded registry"),
            );
        }
        found
    });
    if let Some(scheme) = scheme {
        if let Some(level) = &level
            && scheme.rank(level).is_none()
        {
            r.push(
                ReasonCode::MarkingLevelUnknown,
                &o.path("level"),
                format!("{level:?} is not a level of {}", scheme.id),
            );
        }
        let checks = [
            ("dissem", &dissem, &scheme.dissem_controls, ReasonCode::MarkingControlUnknown),
            ("rel_to", &rel_to, &scheme.rel_to_codes, ReasonCode::MarkingRelToUnknown),
        ];
        for (key, values, known, code) in checks {
            for (i, value) in values.iter().flatten().flatten().enumerate() {
                if !known.contains(value) {
                    r.push(
                        code,
                        &join(&o.path(key), &i.to_string()),
                        format!("{value:?} is not defined by {}", scheme.id),
                    );
                }
            }
        }
    }
    Some(Marking { scheme: scheme_id?, level: level?, dissem: dissem?, rel_to: rel_to?, originator: originator? })
}

/// A string set that may be omitted but not unknown. `Some(None)` means omitted.
fn optional_set(r: &mut Reasons, o: &Obj, key: &str) -> Option<Option<Vec<String>>> {
    match o.tri(r, key, false, read::string_set(false))? {
        Tri::Present(v) => Some(Some(v)),
        Tri::Absent => Some(None),
        Tri::Unknown => {
            r.push(ReasonCode::UnknownNotAllowed, &o.path(key), format!("{key} must be listed or omitted"));
            None
        }
    }
}

fn field_markings(
    r: &mut Reasons,
    v: &Value,
    record: &Value,
    record_marking: Option<&Marking>,
    reg: &Registry,
) -> Option<BTreeMap<String, Marking>> {
    let Value::Object(map) = v else {
        r.push(ReasonCode::NotObject, "/field_markings", format!("expected an object, found {}", kind(v)));
        return None;
    };
    let mut out = BTreeMap::new();
    let mut ok = true;
    for (ptr, m) in map {
        let p = join("/field_markings", ptr);
        let target_ok = is_markable(ptr) && record.pointer(ptr).is_some_and(|t| !is_unknown(t));
        if !target_ok {
            r.push(
                ReasonCode::FieldMarkingTargetMissing,
                &p,
                format!("{ptr:?} does not name a primitive present in this record"),
            );
            ok = false;
        }
        let Some(fm) = marking(r, m, &p, reg) else {
            ok = false;
            continue;
        };
        if let Some(rm) = record_marking {
            if fm.scheme != rm.scheme {
                r.push(
                    ReasonCode::MarkingCrossScheme,
                    &join(&p, "scheme"),
                    format!("field uses {} but the record uses {}", fm.scheme, rm.scheme),
                );
                ok = false;
            } else {
                ok &= high_water(r, &p, &fm, rm, reg);
            }
        }
        out.insert(ptr.clone(), fm);
    }
    ok.then_some(out)
}

/// The record marking is the high-water mark of its fields: no field is above the record's
/// level, releasable to a partner the record is not, or free of a control the record lacks.
/// Otherwise the raw payload, which carries the record marking only, would leak the field.
/// Values the scheme does not define are already reported, so they are not compared here.
fn high_water(r: &mut Reasons, p: &str, field: &Marking, record: &Marking, reg: &Registry) -> bool {
    let Some(scheme) = reg.scheme(&field.scheme) else {
        return true;
    };
    let mut ok = true;
    if let (Some(f), Some(rec)) = (scheme.rank(&field.level), scheme.rank(&record.level))
        && f > rec
    {
        r.push(
            ReasonCode::MarkingAboveRecord,
            &join(p, "level"),
            format!(
                "field level {} is above record level {}; the record must carry the high-water mark",
                field.level, record.level
            ),
        );
        ok = false;
    }
    let field_rel_to = field.rel_to.as_deref().unwrap_or_default();
    let known = |c: &&String| scheme.rel_to_codes.contains(c) && !field_rel_to.contains(c);
    for code in record.rel_to.iter().flatten().filter(known) {
        r.push(
            ReasonCode::MarkingAboveRecord,
            &join(p, "rel_to"),
            format!(
                "the record releases to {code} but this field does not; the record must carry the narrowest REL TO"
            ),
        );
        ok = false;
    }
    let record_dissem = record.dissem.as_deref().unwrap_or_default();
    let known = |c: &&String| scheme.dissem_controls.contains(c) && !record_dissem.contains(c);
    for control in field.dissem.iter().flatten().filter(known) {
        r.push(
            ReasonCode::MarkingAboveRecord,
            &join(p, "dissem"),
            format!("the field carries {control} but the record does not; the record must carry every field control"),
        );
        ok = false;
    }
    ok
}

/// Each withheld pointer names a markable primitive the record does not carry.
fn withheld(r: &mut Reasons, list: Vec<String>, record: &Value) -> Option<Vec<String>> {
    let mut ok = true;
    for (i, ptr) in list.iter().enumerate() {
        let p = join("/withheld", &i.to_string());
        if !is_markable(ptr) {
            r.push(ReasonCode::BadFormat, &p, format!("{ptr:?} is not a pointer into a markable group"));
            ok = false;
        } else if record.pointer(ptr).is_some() {
            r.push(ReasonCode::NotAllowedValue, &p, format!("{ptr:?} is withheld but the record carries it"));
            ok = false;
        }
    }
    ok.then_some(list)
}

/// A JSON pointer into one of the groups a field marking may cover.
pub(crate) fn is_markable(ptr: &str) -> bool {
    let group = ptr.strip_prefix('/').and_then(|rest| rest.split('/').next());
    group.is_some_and(|g| MARKABLE_GROUPS.contains(&g))
}

fn is_unknown(v: &Value) -> bool {
    matches!(v, Value::Object(m) if m.len() == 1 && m.get(UNKNOWN_KEY) == Some(&Value::Bool(true)))
}

fn payload(r: &mut Reasons, v: &Value, p: &str) -> Option<Payload> {
    let o = Obj::new(r, v, p, &["content_type", "raw_b64", "extensions"])?;
    let content_type = o.present_with(r, "content_type", read::string);
    let raw_b64 = o.present_with(r, "raw_b64", |r, v, p| {
        let s = read::string(r, v, p)?;
        if BASE64.decode(s.as_bytes()).is_ok() {
            Some(s)
        } else {
            r.push(ReasonCode::BadFormat, p, "expected standard base64 with padding");
            None
        }
    });
    let extensions = match o.slot(r, "extensions") {
        Some(Slot::Absent) => Some(BTreeMap::new()),
        Some(Slot::Value(Value::Object(map))) => {
            let mut ok = true;
            for key in map.keys().filter(|k| !k.starts_with('/')) {
                r.push(
                    ReasonCode::BadFormat,
                    &join(&o.path("extensions"), key),
                    "extension keys are source JSON pointers starting with /",
                );
                ok = false;
            }
            for (key, v) in map {
                ok &= js_safe_numbers(r, v, &join(&o.path("extensions"), key));
            }
            ok.then(|| map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        Some(Slot::Value(other)) => {
            r.push(ReasonCode::NotObject, &o.path("extensions"), format!("expected an object, found {}", kind(other)));
            None
        }
        Some(Slot::Unknown) => {
            r.push(ReasonCode::UnknownNotAllowed, &o.path("extensions"), "extensions must be present or omitted");
            None
        }
        None => None,
    };
    Some(Payload { content_type: content_type?, raw_b64: raw_b64?, extensions: extensions? })
}

/// Extensions carry source values as they are, but the 2^53 - 1 rule holds everywhere in the
/// envelope: an integer a double reader would round is quarantined, never carried. Walks
/// nested objects and arrays; false when any number breaks the rule.
fn js_safe_numbers(r: &mut Reasons, v: &Value, path: &str) -> bool {
    match v {
        Value::Number(n) => {
            let limit = MAX_SAFE_INTEGER as f64;
            let unsafe_int = match (n.as_u64(), n.as_i64(), n.as_f64()) {
                (Some(u), _, _) => u > MAX_SAFE_INTEGER,
                (None, Some(i), _) => i.unsigned_abs() > MAX_SAFE_INTEGER,
                (None, None, Some(f)) => f.fract() == 0.0 && f.abs() > limit,
                (None, None, None) => true,
            };
            if unsafe_int {
                r.push(
                    ReasonCode::OutOfRange,
                    path,
                    format!("{n} is above 2^53 - 1 in magnitude, the largest integer every reader keeps exact"),
                );
            }
            !unsafe_int
        }
        Value::Array(items) => {
            let mut ok = true;
            for (i, item) in items.iter().enumerate() {
                ok &= js_safe_numbers(r, item, &format!("{path}/{i}"));
            }
            ok
        }
        Value::Object(map) => {
            let mut ok = true;
            for (k, item) in map {
                ok &= js_safe_numbers(r, item, &join(path, k));
            }
            ok
        }
        Value::Null | Value::Bool(_) | Value::String(_) => true,
    }
}
