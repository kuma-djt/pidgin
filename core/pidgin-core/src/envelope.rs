//! The envelope: one record, its primitive groups and the raw payload.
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

/// The newest spec version this build reads and writes.
pub const SPEC_VERSION: &str = "0.3.0";
/// Every spec version this build reads. 0.3.0 only adds the optional `detection` group, so a
/// record without one is written as 0.2.0 and every 0.2.0 reader still takes it.
pub const SPEC_VERSIONS: &[&str] = &["0.2.0", SPEC_VERSION];

/// The oldest spec version that defines every group a record carries: the version it is
/// written in.
pub fn spec_version_for(has_detection: bool) -> &'static str {
    if has_detection { SPEC_VERSION } else { SPEC_VERSIONS[0] }
}

const ENTITY_KINDS: &[&str] = &["track", "platform", "sensor", "observation", "message"];
const SOURCE_CLOCKS: &[&str] = &["gps", "ntp", "free_running"];
const DATUMS: &[&str] = &["WGS84"];
const ALTITUDE_REFS: &[&str] = &["HAE", "MSL", "AGL"];
const COURSE_REFS: &[&str] = &["true", "magnetic"];
const MODALITIES: &[&str] = &["rf", "acoustic", "radar", "eo", "ir", "seismic", "other"];
const POSITION_SOURCES: &[&str] = &["measured", "configured"];
/// `sensor`: measured from the sensor's own front, as an antenna array or a radar face reads it.
const BEARING_REFS: &[&str] = &["true", "magnetic", "grid", "sensor"];
const ERROR_METRICS: &[&str] = &["1_sigma", "95_percent"];
const LEVEL_REFS: &[&str] = &["dBm", "dBFS", "dB_SPL_20uPa", "dB_re_1uPa", "relative"];
/// Groups a field marking may point into.
const MARKABLE_GROUPS: &[&str] = &["identity", "time", "space", "uncertainty", "provenance", "detection"];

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
    /// What a sensor detected and from where (0.3.0). Only on an observation.
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub detection: Tri<Detection>,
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

/// One sensor detection: the sensor, where it looked, what it heard or saw. `space` stays the
/// target's own position, there only when the source located the target; the detection
/// confidence is `uncertainty.confidence`. Every angle, level and position names its reference.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Detection {
    pub modality: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub sensor: Tri<Sensor>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub bearing: Tri<Bearing>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub range: Tri<Range>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub signal: Tri<Signal>,
    /// Classes as the source wrote them, never mapped onto another taxonomy.
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub classes: Tri<Vec<Class>>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub classifier: Tri<Classifier>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sensor {
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub id: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub position: Tri<Position>,
    /// `measured` (the sensor's own fix) or `configured` (an operator's survey); required with a
    /// position.
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub position_source: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub altitude: Tri<Altitude>,
    /// Which way the sensor's front faces, so a `sensor` bearing can be turned to true.
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub heading: Tri<Course>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Bearing {
    pub azimuth_deg: f64,
    pub reference: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub elevation_deg: Tri<f64>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub error: Tri<AngleError>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AngleError {
    pub value_deg: f64,
    pub metric: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Range {
    pub value_m: f64,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub error: Tri<LengthError>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LengthError {
    pub value_m: f64,
    pub metric: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Signal {
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub center_freq_hz: Tri<f64>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub bandwidth_hz: Tri<f64>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub level: Tri<Level>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Level {
    pub value_db: f64,
    pub reference: Tri<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Class {
    pub label: String,
    pub taxonomy: Tri<String>,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub confidence: Tri<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Classifier {
    pub name: String,
    #[serde(skip_serializing_if = "Tri::is_absent")]
    pub version: Tri<String>,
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
            "detection",
            "provenance",
            "releasability",
            "field_markings",
            "withheld",
            "payload",
        ],
    )?;
    let spec_version = top.present_with(r, "spec_version", |r, v, p| {
        let s = read::string(r, v, p)?;
        if SPEC_VERSIONS.contains(&s.as_str()) {
            Some(s)
        } else {
            r.push(
                ReasonCode::UnsupportedVersion,
                p,
                format!("spec version {s:?} is not supported; expected one of {}", SPEC_VERSIONS.join(", ")),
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
    let detection = top.tri(r, "detection", false, detection);
    if let Some(d) = &detection
        && !d.is_absent()
    {
        if spec_version.as_deref().is_some_and(|s| s != SPEC_VERSION) {
            r.push(ReasonCode::UnsupportedVersion, "/spec_version", format!("detection needs spec {SPEC_VERSION}"));
        }
        if identity.as_ref().is_some_and(|i| i.kind != "observation") {
            r.push(ReasonCode::NotAllowedValue, "/identity/kind", "a record with a detection is an observation");
        }
    }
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
        detection: detection?,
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
    let position = o.tri(r, "position", false, position);
    let altitude = o.tri(r, "altitude", false, altitude);
    let course = o.tri(r, "course", false, course);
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

fn position(r: &mut Reasons, v: &Value, p: &str) -> Option<Position> {
    let o = Obj::new(r, v, p, &["lat_deg", "lon_deg"])?;
    let lat = o.present_with(r, "lat_deg", read::number_in(-90.0, 90.0, false));
    let lon = o.present_with(r, "lon_deg", read::number_in(-180.0, 180.0, false));
    Some(Position { lat_deg: lat?, lon_deg: lon? })
}

fn altitude(r: &mut Reasons, v: &Value, p: &str) -> Option<Altitude> {
    let o = Obj::new(r, v, p, &["value_m", "reference"])?;
    let value = o.present_with(r, "value_m", read::number_in(f64::MIN, f64::MAX, false));
    let reference = o.tri(r, "reference", true, read::one_of(ALTITUDE_REFS));
    Some(Altitude { value_m: value?, reference: reference? })
}

/// An angle from 0 up to 360 degrees and the north it is measured from.
fn course(r: &mut Reasons, v: &Value, p: &str) -> Option<Course> {
    let o = Obj::new(r, v, p, &["value_deg", "reference"])?;
    let value = o.present_with(r, "value_deg", read::number_in(0.0, 360.0, true));
    let reference = o.tri(r, "reference", true, read::one_of(COURSE_REFS));
    Some(Course { value_deg: value?, reference: reference? })
}

fn detection(r: &mut Reasons, v: &Value, p: &str) -> Option<Detection> {
    let o = Obj::new(r, v, p, &["modality", "sensor", "bearing", "range", "signal", "classes", "classifier"])?;
    let modality = o.tri(r, "modality", true, read::one_of(MODALITIES));
    let sensor = o.tri(r, "sensor", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["id", "position", "position_source", "altitude", "heading"])?;
        let id = o.tri(r, "id", false, read::string);
        let position = o.tri(r, "position", false, position);
        let located = matches!(position, Some(Tri::Present(_)));
        let position_source = o.tri(r, "position_source", located, read::one_of(POSITION_SOURCES));
        let altitude = o.tri(r, "altitude", false, altitude);
        let heading = o.tri(r, "heading", false, course);
        Some(Sensor {
            id: id?,
            position: position?,
            position_source: position_source?,
            altitude: altitude?,
            heading: heading?,
        })
    });
    let bearing = o.tri(r, "bearing", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["azimuth_deg", "reference", "elevation_deg", "error"])?;
        let azimuth = o.present_with(r, "azimuth_deg", read::number_in(0.0, 360.0, true));
        let reference = o.tri(r, "reference", true, read::one_of(BEARING_REFS));
        let elevation = o.tri(r, "elevation_deg", false, read::number_in(-90.0, 90.0, false));
        let error = o.tri(r, "error", false, |r, v, p| {
            let o = Obj::new(r, v, p, &["value_deg", "metric"])?;
            let value = o.present_with(r, "value_deg", read::number_in(0.0, 180.0, false));
            let metric = o.tri(r, "metric", true, read::one_of(ERROR_METRICS));
            Some(AngleError { value_deg: value?, metric: metric? })
        });
        Some(Bearing { azimuth_deg: azimuth?, reference: reference?, elevation_deg: elevation?, error: error? })
    });
    let range = o.tri(r, "range", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["value_m", "error"])?;
        let value = o.present_with(r, "value_m", read::number_in(0.0, f64::MAX, false));
        let error = o.tri(r, "error", false, |r, v, p| {
            let o = Obj::new(r, v, p, &["value_m", "metric"])?;
            let value = o.present_with(r, "value_m", read::number_in(0.0, f64::MAX, false));
            let metric = o.tri(r, "metric", true, read::one_of(ERROR_METRICS));
            Some(LengthError { value_m: value?, metric: metric? })
        });
        Some(Range { value_m: value?, error: error? })
    });
    let signal = o.tri(r, "signal", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["center_freq_hz", "bandwidth_hz", "level"])?;
        let center = o.tri(r, "center_freq_hz", false, read::number_in(0.0, f64::MAX, false));
        let bandwidth = o.tri(r, "bandwidth_hz", false, read::number_in(0.0, f64::MAX, false));
        let level = o.tri(r, "level", false, |r, v, p| {
            let o = Obj::new(r, v, p, &["value_db", "reference"])?;
            let value = o.present_with(r, "value_db", read::number_in(f64::MIN, f64::MAX, false));
            let reference = o.tri(r, "reference", true, read::one_of(LEVEL_REFS));
            Some(Level { value_db: value?, reference: reference? })
        });
        Some(Signal { center_freq_hz: center?, bandwidth_hz: bandwidth?, level: level? })
    });
    let classes = o.tri(r, "classes", false, |r, v, p| {
        non_empty_list(r, v, p, |r, v, p| {
            let o = Obj::new(r, v, p, &["label", "taxonomy", "confidence"])?;
            let label = o.present_with(r, "label", read::string);
            let taxonomy = o.tri(r, "taxonomy", true, read::string);
            let confidence = o.tri(r, "confidence", false, read::number_in(0.0, 1.0, false));
            Some(Class { label: label?, taxonomy: taxonomy?, confidence: confidence? })
        })
    });
    let classifier = o.tri(r, "classifier", false, |r, v, p| {
        let o = Obj::new(r, v, p, &["name", "version"])?;
        let name = o.present_with(r, "name", read::string);
        let version = o.tri(r, "version", false, read::string);
        Some(Classifier { name: name?, version: version? })
    });
    Some(Detection {
        modality: modality?,
        sensor: sensor?,
        bearing: bearing?,
        range: range?,
        signal: signal?,
        classes: classes?,
        classifier: classifier?,
    })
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
