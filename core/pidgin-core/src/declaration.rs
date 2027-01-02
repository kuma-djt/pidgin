//! Mapping declarations: what a source is, field by field, with the hypotheses and evidence
//! that test each reading. See `spec/v0/declaration.md`.
//!
//! A declaration proposed by a model is untrusted input and passes through exactly this
//! validation, like one written by a person.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::envelope::{SPEC_VERSIONS, marking};
use crate::read::join;
use crate::reason::{Reason, ReasonCode, Reasons};
use crate::registry::{Registry, serde_reason};

pub const DECLARATION_VERSION: &str = "0.1.0";

/// What a source may say its tracks are of.
pub const TRACKS: &[&str] = &["air", "ground", "sea-surface", "subsurface", "space"];

/// Readings as key to value, ordered for determinism.
pub type Reading = BTreeMap<String, String>;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    pub declaration_version: String,
    pub mapping: MappingId,
    pub source: SourceSpec,
    pub target: TargetSpec,
    pub default_marking: Value,
    pub fields: Vec<Field>,
    pub passthrough: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MappingId {
    pub id: String,
    pub version: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpec {
    pub system: String,
    pub format: String,
    /// Left out when the source has no public documentation anyone knows of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_spec: Option<PublicSpec>,
    /// What the source's tracks are of, in the operator's own word: one of [`TRACKS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracks: Option<String>,
    pub schema_hash: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PublicSpec {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub spec_version: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub target: String,
    pub source: Vec<String>,
    pub declared: Reading,
    pub transforms: Vec<Transform>,
    pub hypotheses: Vec<Hypothesis>,
    pub evidence: Vec<Evidence>,
    pub status: Status,
}

/// The closed transform set. There is no way to run arbitrary code.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transform {
    Rename,
    Cast {
        to: CastTo,
    },
    UnitConvert {
        from: String,
        to: String,
    },
    Split {
        separator: String,
        index: u32,
    },
    Join {
        separator: String,
    },
    Lookup {
        table: BTreeMap<String, String>,
    },
    /// `value * scale + offset`: a reading the source writes on its own linear scale, such as
    /// an FFT bin number for a frequency or a level shifted by a constant. `scale` is never 0.
    Linear {
        scale: f64,
        offset: f64,
    },
    /// A target position from a sensor's position, a true bearing and a range: the WGS 84
    /// direct geodesic. Marked in the record's provenance as derived.
    RangeBearingToPosition,
    /// Two speeds, towards north then towards east, to the speed over ground or the course from
    /// true north, whichever the target is.
    NorthEastToSpeedCourse,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CastTo {
    F64,
    I64,
    String,
    Bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hypothesis {
    pub id: String,
    pub reading: Reading,
    pub basis: String,
    pub proposed_by: ProposedBy,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposedBy {
    Person,
    Model,
    Rule,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub check: Check,
    /// `declared` or the id of a hypothesis in the same field.
    pub hypothesis: String,
    pub records_tested: u64,
    pub records_fit: u64,
    pub verdict: Verdict,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    ConfusionClass,
    Kinematics,
    Envelope,
    Corroboration,
    Distribution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Supports,
    Refutes,
    Inconclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Proposed,
    Declared,
    Tested,
    Approved,
}

/// The allowed values for one required reading.
enum Allowed {
    OneOf(&'static [&'static str]),
    /// `UTC` or a fixed offset `+HH:MM` / `-HH:MM`.
    Zone,
}

const POSITION: &[(&str, Allowed)] = &[
    ("datum", Allowed::OneOf(&["WGS84"])),
    ("axis_order", Allowed::OneOf(&["lat_lon", "lon_lat"])),
    ("angle_unit", Allowed::OneOf(&["deg", "rad"])),
];
const ALTITUDE: &[(&str, Allowed)] =
    &[("unit", Allowed::OneOf(&["m", "ft"])), ("reference", Allowed::OneOf(&["HAE", "MSL", "AGL", "unknown"]))];
const COURSE: &[(&str, Allowed)] =
    &[("angle_unit", Allowed::OneOf(&["deg", "rad"])), ("reference", Allowed::OneOf(&["true", "magnetic", "unknown"]))];
const TIME: &[(&str, Allowed)] = &[("epoch_unit", Allowed::OneOf(&["s", "ms", "us", "ns"])), ("zone", Allowed::Zone)];

/// Required readings per target. `None` means the target does not exist.
fn required_readings(target: &str) -> Option<&'static [(&'static str, Allowed)]> {
    use Allowed::OneOf;
    Some(match target {
        "identity.entity_id"
        | "identity.native_id"
        | "identity.kind"
        | "time.source_clock"
        | "uncertainty.stale"
        | "provenance.originator" => &[],
        "time.observed_at" | "time.received_at" | "time.valid_until" => TIME,
        "space.position" => POSITION,
        "space.altitude" => ALTITUDE,
        "space.course" => COURSE,
        "space.speed" => &[("unit", OneOf(&["m/s", "kn", "km/h", "mph"]))],
        "uncertainty.cep" => &[("unit", OneOf(&["m", "ft", "nmi"]))],
        "uncertainty.confidence" => &[("scale", OneOf(&["unit_interval", "percent"]))],
        "detection.modality" | "detection.sensor.id" | "detection.classes" | "detection.classifier" => &[],
        "detection.sensor.position" => POSITION,
        "detection.sensor.altitude" => ALTITUDE,
        "detection.sensor.heading" => COURSE,
        "detection.bearing" => &[
            ("angle_unit", OneOf(&["deg", "rad"])),
            ("reference", OneOf(&["true", "magnetic", "grid", "sensor", "unknown"])),
        ],
        "detection.elevation" | "detection.bearing_error" => &[("angle_unit", OneOf(&["deg", "rad"]))],
        "detection.range" | "detection.range_error" => &[("unit", OneOf(&["m", "km", "ft", "nmi"]))],
        "detection.signal.frequency" => &[("unit", OneOf(&["Hz"]))],
        "detection.signal.level" => {
            &[("reference", OneOf(&["dBm", "dBFS", "dB_SPL_20uPa", "dB_re_1uPa", "relative", "unknown"]))]
        }
        _ => return None,
    })
}

fn zone_ok(z: &str) -> bool {
    if z == "UTC" {
        return true;
    }
    let b = z.as_bytes();
    b.len() == 6
        && matches!(b[0], b'+' | b'-')
        && b[3] == b':'
        && b[1..3].iter().chain(&b[4..6]).all(u8::is_ascii_digit)
        && (b[1] - b'0') * 10 + (b[2] - b'0') <= 14
        && (b[4] - b'0') * 10 + (b[5] - b'0') < 60
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Length,
    Speed,
    Angle,
    Time,
}

fn dimension(unit: &str) -> Option<Dimension> {
    Some(match unit {
        "m" | "ft" | "nmi" | "km" => Dimension::Length,
        "m/s" | "kn" | "km/h" | "mph" => Dimension::Speed,
        "deg" | "rad" => Dimension::Angle,
        "s" | "ms" | "us" | "ns" => Dimension::Time,
        _ => return None,
    })
}

impl Declaration {
    /// Parse and check a declaration. Every problem found is returned, sorted by path.
    pub fn from_json(bytes: &[u8], reg: &Registry) -> Result<Declaration, Vec<Reason>> {
        let decl: Declaration = serde_json::from_slice(bytes).map_err(|e| vec![serde_reason(&e)])?;
        let mut r = Reasons::default();
        decl.check(&mut r, reg);
        if r.is_empty() { Ok(decl) } else { Err(r.into_sorted()) }
    }

    fn check(&self, r: &mut Reasons, reg: &Registry) {
        for (path, found, expected) in [
            ("/declaration_version", &self.declaration_version, &[DECLARATION_VERSION][..]),
            ("/target/spec_version", &self.target.spec_version, SPEC_VERSIONS),
        ] {
            if !expected.contains(&found.as_str()) {
                r.push(
                    ReasonCode::UnsupportedVersion,
                    path,
                    format!("{found:?} is not supported; expected one of {}", expected.join(", ")),
                );
            }
        }
        for (path, s) in [
            ("/mapping/id", &self.mapping.id),
            ("/source/system", &self.source.system),
            ("/source/format", &self.source.format),
        ] {
            if s.is_empty() {
                r.push(ReasonCode::EmptyValue, path, "must not be empty");
            }
        }
        if self.mapping.version == 0 {
            r.push(ReasonCode::OutOfRange, "/mapping/version", "version starts at 1");
        }
        if let Some(spec) = &self.source.public_spec {
            if spec.title.is_empty() {
                r.push(ReasonCode::EmptyValue, "/source/public_spec/title", "must not be empty");
            }
            if !spec.url.starts_with("https://") {
                r.push(ReasonCode::BadFormat, "/source/public_spec/url", "a public spec link must start with https://");
            }
        }
        if let Some(t) = self.source.tracks.as_deref().filter(|t| !TRACKS.contains(t)) {
            let detail = format!("{t:?} is not one of {}", TRACKS.join(", "));
            r.push(ReasonCode::NotAllowedValue, "/source/tracks", detail);
        }
        crate::read::sha256_ref(r, &Value::String(self.source.schema_hash.clone()), "/source/schema_hash");
        marking(r, &self.default_marking, "/default_marking", reg);

        let mut targets = BTreeSet::new();
        for (i, f) in self.fields.iter().enumerate() {
            let p = format!("/fields/{i}");
            if !targets.insert(f.target.as_str()) {
                r.push(
                    ReasonCode::Duplicate,
                    &format!("{p}/target"),
                    format!("target {:?} is declared more than once", f.target),
                );
            }
            f.check(r, &p);
        }
        for (i, ptr) in self.passthrough.iter().enumerate() {
            pointer(r, &format!("/passthrough/{i}"), ptr);
        }
    }
}

fn pointer(r: &mut Reasons, path: &str, ptr: &str) {
    if !ptr.starts_with('/') {
        r.push(ReasonCode::BadFormat, path, format!("{ptr:?} is not a JSON pointer (must start with /)"));
    }
}

/// Check a reading against the target's required readings.
fn check_reading(r: &mut Reasons, path: &str, required: &[(&str, Allowed)], reading: &Reading) {
    for (key, allowed) in required {
        let p = join(path, key);
        match reading.get(*key) {
            None => r.push(ReasonCode::ReadingMissing, &p, format!("{key} must be declared, never assumed")),
            Some(v) => {
                let ok = match allowed {
                    Allowed::OneOf(values) => values.contains(&v.as_str()),
                    Allowed::Zone => zone_ok(v),
                };
                if !ok {
                    r.push(ReasonCode::NotAllowedValue, &p, format!("{v:?} is not an allowed value for {key}"));
                }
            }
        }
    }
    for key in reading.keys().filter(|k| !required.iter().any(|(rk, _)| rk == k)) {
        r.push(ReasonCode::ReadingUnexpected, &join(path, key), format!("{key} is not a reading for this target"));
    }
}

impl Field {
    fn check(&self, r: &mut Reasons, p: &str) {
        let Some(required) = required_readings(&self.target) else {
            r.push(ReasonCode::NotAllowedValue, &format!("{p}/target"), format!("{:?} is not a target", self.target));
            return;
        };
        if self.source.is_empty() {
            r.push(ReasonCode::EmptyValue, &format!("{p}/source"), "at least one source pointer is required");
        }
        for (i, ptr) in self.source.iter().enumerate() {
            pointer(r, &format!("{p}/source/{i}"), ptr);
        }
        check_reading(r, &format!("{p}/declared"), required, &self.declared);
        self.check_transforms(r, p);

        let mut ids = BTreeSet::new();
        for (i, h) in self.hypotheses.iter().enumerate() {
            let hp = format!("{p}/hypotheses/{i}");
            if h.id.is_empty() || h.id == "declared" {
                r.push(
                    ReasonCode::NotAllowedValue,
                    &format!("{hp}/id"),
                    "a hypothesis id must be non-empty and not \"declared\"",
                );
            } else if !ids.insert(h.id.as_str()) {
                r.push(ReasonCode::Duplicate, &format!("{hp}/id"), format!("hypothesis {:?} is listed twice", h.id));
            }
            if h.basis.is_empty() {
                r.push(ReasonCode::EmptyValue, &format!("{hp}/basis"), "say why this reading is plausible");
            }
            if h.reading == self.declared {
                r.push(
                    ReasonCode::Duplicate,
                    &format!("{hp}/reading"),
                    "an alternative must differ from the declared reading",
                );
            }
            check_reading(r, &format!("{hp}/reading"), required, &h.reading);
        }

        for (i, e) in self.evidence.iter().enumerate() {
            let ep = format!("{p}/evidence/{i}");
            if e.hypothesis != "declared" && !ids.contains(e.hypothesis.as_str()) {
                r.push(
                    ReasonCode::EvidenceDangling,
                    &format!("{ep}/hypothesis"),
                    format!("no hypothesis {:?} in this field", e.hypothesis),
                );
            }
            if e.records_tested == 0 {
                r.push(ReasonCode::OutOfRange, &format!("{ep}/records_tested"), "evidence needs at least one record");
            }
            if e.records_fit > e.records_tested {
                r.push(ReasonCode::OutOfRange, &format!("{ep}/records_fit"), "more records fit than were tested");
            }
        }

        let on_declared = |v: Verdict| self.evidence.iter().any(|e| e.hypothesis == "declared" && e.verdict == v);
        let status_path = format!("{p}/status");
        match self.status {
            Status::Tested if self.evidence.is_empty() => {
                r.push(ReasonCode::ApprovalWithoutEvidence, &status_path, "tested needs at least one evidence entry");
            }
            Status::Approved if !on_declared(Verdict::Supports) || on_declared(Verdict::Refutes) => {
                r.push(
                    ReasonCode::ApprovalWithoutEvidence,
                    &status_path,
                    "approved needs evidence that supports the declared reading and none that refutes it",
                );
            }
            _ => {}
        }
    }

    fn check_transforms(&self, r: &mut Reasons, p: &str) {
        for (i, t) in self.transforms.iter().enumerate() {
            let tp = format!("{p}/transforms/{i}");
            match t {
                Transform::UnitConvert { from, to } => match (dimension(from), dimension(to)) {
                    (Some(a), Some(b)) if a == b => {}
                    (None, _) => r.push(
                        ReasonCode::NotAllowedValue,
                        &format!("{tp}/from"),
                        format!("{from:?} is not a known unit"),
                    ),
                    (_, None) => {
                        r.push(ReasonCode::NotAllowedValue, &format!("{tp}/to"), format!("{to:?} is not a known unit"))
                    }
                    _ => r.push(
                        ReasonCode::UnitMismatch,
                        &tp,
                        format!("cannot convert {from} to {to}: different dimensions"),
                    ),
                },
                Transform::Split { separator, .. } if separator.is_empty() => {
                    r.push(ReasonCode::EmptyValue, &format!("{tp}/separator"), "split needs a separator");
                }
                Transform::Join { .. } if self.source.len() < 2 => {
                    r.push(ReasonCode::BadFormat, &tp, "join needs two or more source pointers");
                }
                Transform::Lookup { table } if table.is_empty() => {
                    r.push(ReasonCode::EmptyValue, &format!("{tp}/table"), "a lookup table needs at least one entry");
                }
                Transform::Linear { scale, .. } if *scale == 0.0 => {
                    r.push(ReasonCode::NotAllowedValue, &format!("{tp}/scale"), "a scale of 0 maps every value to one");
                }
                Transform::RangeBearingToPosition if self.target != "space.position" => {
                    r.push(ReasonCode::NotAllowedValue, &tp, "range_bearing_to_position computes space.position only");
                }
                Transform::NorthEastToSpeedCourse
                    if !matches!(self.target.as_str(), "space.speed" | "space.course") || self.source.len() != 2 =>
                {
                    let detail = "north_east_to_speed_course makes space.speed or space.course from two pointers, \
                                  the speed towards north, then towards east";
                    r.push(ReasonCode::NotAllowedValue, &tp, detail);
                }
                _ => {}
            }
        }
    }
}
