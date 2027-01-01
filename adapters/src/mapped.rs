//! A JSON feed read by a saved mapping alone, with no adapter written for it: the mapping is a
//! declaration in the spec format, and this runs it (`spec/v0/declaration.md`, "Running a
//! declaration on JSON").
//!
//! One source unit is one JSON object of the shape the mapping was made from. Any other shape is
//! quarantined, and so is a message that looks like it carries a marking. Every source value that
//! did not become a primitive as it stands rides along in the record. A mapping only reads: there
//! is no encoder.

use std::collections::{BTreeMap, BTreeSet};

use pidgin_core::declaration::{CastTo, Field, MappingId, Status, Transform};
use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Declaration, Envelope, Instant, Reason, ReasonCode, Registry, Tri, sha256_hex};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::tak::Dimension;
use crate::{Adapter, Context, Decoded, FieldRule, PublicSpec, velocity};

/// The `source.format` of a declaration this reader runs.
pub const FORMAT: &str = "JSON";

/// The targets this reader makes.
const TARGETS: &[&str] = &[
    "identity.kind",
    "identity.native_id",
    "time.observed_at",
    "space.position",
    "space.altitude",
    "space.speed",
    "space.course",
];

pub struct Mapped {
    bytes: Vec<u8>,
    decl: Declaration,
    terms: MarkingTerms,
}

impl Mapped {
    /// Check a mapping and load it. Every reason it cannot be run is returned.
    pub fn from_json(bytes: &[u8], reg: &Registry) -> Result<Mapped, Vec<Reason>> {
        let decl = Declaration::from_json(bytes, reg)?;
        let mut reasons = Vec::new();
        let mut refuse = |path: &str, detail: &str| reasons.push(reason(ReasonCode::NotAllowedValue, path, detail));
        if decl.source.format != FORMAT {
            refuse("/source/format", "Pidgin runs a mapping on JSON only");
        }
        if decl.source.tracks.is_none() {
            refuse("/source/tracks", "say what the feed tracks: Pidgin never works it out");
        }
        if crate::by_id(&decl.source.system).is_some() {
            refuse("/source/system", "the name of an adapter Pidgin ships; give the feed a name of its own");
        }
        for (i, f) in decl.fields.iter().enumerate() {
            if !TARGETS.contains(&f.target.as_str()) {
                refuse(&format!("/fields/{i}/target"), "not a target Pidgin runs a mapping to");
            }
            if f.transforms.iter().any(|t| matches!(t, Transform::RangeBearingToPosition)) {
                refuse(&format!("/fields/{i}/transforms"), "range_bearing_to_position needs an adapter");
            }
            if f.declared.get("zone").is_some_and(|z| z != "UTC") {
                refuse(&format!("/fields/{i}/declared/zone"), "Pidgin runs a mapping from UTC only");
            }
        }
        if !reasons.is_empty() {
            return Err(reasons);
        }
        Ok(Mapped { bytes: bytes.to_vec(), decl, terms: MarkingTerms::new(reg) })
    }

    pub fn declaration(&self) -> &Declaration {
        &self.decl
    }

    /// What the feed's tracks are of, for a TAK type.
    pub fn dimension(&self) -> Option<Dimension> {
        self.decl.source.tracks.as_deref().and_then(Dimension::parse)
    }

    /// The values of the field for `target` after its transforms, and the field. `None` when the
    /// mapping has no such field, or only a proposed one.
    fn run(&self, target: &str, msg: &Value) -> Result<Option<(&Field, Vec<Value>)>, Reason> {
        let Some(f) = self.decl.fields.iter().find(|f| f.target == target && f.status != Status::Proposed) else {
            return Ok(None);
        };
        let at = f.source.first().map_or("", String::as_str);
        let values = f
            .source
            .iter()
            .map(|p| {
                let missing = || reason(ReasonCode::MissingRequired, p, format!("{target} is read from here"));
                msg.pointer(p).cloned().ok_or_else(missing)
            })
            .collect::<Result<Vec<_>, _>>()?;
        f.transforms
            .iter()
            .try_fold(values, |v, t| apply(t, v, target))
            .map(|v| Some((f, v)))
            .map_err(|detail| reason(ReasonCode::BadFormat, at, format!("{target}: {detail}")))
    }

    /// The one number of the field for `target`, in metres, metres a second or degrees.
    fn number(&self, target: &str, unit: &str, msg: &Value) -> Result<Option<(&Field, f64)>, Reason> {
        let Some((f, values)) = self.run(target, msg)? else { return Ok(None) };
        match &values[..] {
            [] => Ok(None),
            [v] => Ok(Some((f, number(v).map_err(|e| bad(f, e))? * read_unit(f, unit)))),
            _ => Err(bad(f, "more than one value")),
        }
    }

    fn record(&self, msg: &Value) -> Result<Record, Reason> {
        let text = |target| -> Result<Option<String>, Reason> {
            match self.run(target, msg)? {
                None => Ok(None),
                Some((f, v)) => match &v[..] {
                    [Value::String(s)] if !s.is_empty() => Ok(Some(s.clone())),
                    _ => Err(bad(f, "not one non-empty string")),
                },
            }
        };
        if let Some(kind) = text("identity.kind")?.filter(|k| k != "track") {
            return Err(reason(ReasonCode::NotAllowedValue, "/identity/kind", format!("{kind:?} is not a track")));
        }
        let system = &self.decl.source.system;
        let (entity_id, native_id) = match text("identity.native_id")? {
            Some(id) => (format!("{system}:{id}"), id),
            None => (system.clone(), system.clone()),
        };
        let position = match self.run("space.position", msg)? {
            None => Tri::Absent,
            Some((f, v)) => {
                let [a, b] = &v[..] else { return Err(bad(f, "not two values")) };
                let scale = read_unit(f, "angle_unit");
                let (a, b) = (number(a).map_err(|e| bad(f, e))? * scale, number(b).map_err(|e| bad(f, e))? * scale);
                let lat_first = f.declared.get("axis_order").is_some_and(|o| o == "lat_lon");
                let (lat_deg, lon_deg) = if lat_first { (a, b) } else { (b, a) };
                if (a, b) == (0.0, 0.0) { Tri::Unknown } else { Tri::Present(Position { lat_deg, lon_deg }) }
            }
        };
        let altitude = self
            .number("space.altitude", "unit", msg)?
            .map_or(Tri::Absent, |(f, value_m)| Tri::Present(Altitude { value_m, reference: reference(f) }));
        let course = match self.number("space.course", "angle_unit", msg)? {
            None => Tri::Absent,
            // Past a full turn is a source's way to say it has none (65535), not a direction.
            Some((f, deg)) if !(-360.0..=360.0).contains(&deg) => return Err(bad(f, "not a direction")),
            Some((f, deg)) => {
                let deg = deg.rem_euclid(360.0);
                Tri::Present(Course { value_deg: if deg >= 360.0 { 0.0 } else { deg }, reference: reference(f) })
            }
        };
        let speed_mps = self.number("space.speed", "unit", msg)?.map_or(Tri::Absent, |(_, v)| Tri::Present(v));
        let observed_at = match self.run("time.observed_at", msg)? {
            None => Tri::Unknown,
            Some((f, v)) => {
                let unit = f.declared.get("epoch_unit").map_or("", String::as_str);
                let at = v.first().and_then(|v| instant(v, unit)).ok_or_else(|| bad(f, "not a time since 1970"))?;
                Tri::Present(at)
            }
        };
        let extensions: BTreeMap<String, Value> =
            self.decl.passthrough.iter().filter_map(|p| msg.pointer(p).map(|v| (p.clone(), v.clone()))).collect();
        Ok(Record {
            entity_id,
            kind: "track",
            native_id,
            observed_at,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(Space { datum: Tri::Present("WGS84".into()), position, altitude, course, speed_mps }),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(system.clone()),
            extensions,
        })
    }
}

fn bad(f: &Field, detail: &str) -> Reason {
    let at = f.source.first().map_or("", String::as_str);
    reason(ReasonCode::BadFormat, at, format!("{}: {detail}", f.target))
}

fn reference(f: &Field) -> Tri<String> {
    match f.declared.get("reference").map(String::as_str) {
        Some("unknown") | None => Tri::Unknown,
        Some(r) => Tri::Present(r.to_owned()),
    }
}

/// What to multiply a field's result by to bring it from its declared unit to the envelope's.
fn read_unit(f: &Field, key: &str) -> f64 {
    f.declared.get(key).map_or(1.0, |u| unit(u))
}

/// One `name` in metres, metres a second, degrees or seconds. The declaration's check has
/// already refused any other name.
pub(crate) fn unit(name: &str) -> f64 {
    match name {
        "ft" => 0.3048,
        "nmi" => 1852.0,
        "km" => 1000.0,
        "kn" => 1852.0 / 3600.0,
        "km/h" => 1.0 / 3.6,
        "mph" => 1609.344 / 3600.0,
        "rad" => 180.0 / std::f64::consts::PI,
        "ms" => 1e-3,
        "us" => 1e-6,
        "ns" => 1e-9,
        _ => 1.0,
    }
}

fn number(v: &Value) -> Result<f64, &'static str> {
    v.as_f64().filter(|n| n.is_finite()).ok_or("not a number")
}

fn string(v: &Value) -> Result<String, &'static str> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(_) | Value::Bool(_) => Ok(v.to_string()),
        _ => Err("not a string, a number or a bool"),
    }
}

/// A count of `unit` since 1970: exact for a whole number, to the microsecond for any other.
fn instant(v: &Value, unit: &str) -> Option<Instant> {
    let per_s: u64 = match unit {
        "ms" => 1_000,
        "us" => 1_000_000,
        "ns" => 1_000_000_000,
        _ => 1,
    };
    if let Some(n) = v.as_u64() {
        return Instant::new(n / per_s, (n % per_s * (1_000_000_000 / per_s)) as u32);
    }
    let us = (v.as_f64()? * (1e6 / per_s as f64)).round();
    // Past 2^53 a float no longer holds every whole microsecond.
    (0.0..9e15)
        .contains(&us)
        .then_some(us as u64)
        .and_then(|us| Instant::new(us / 1_000_000, (us % 1_000_000) as u32 * 1000))
}

/// One step of the closed transform set.
fn apply(t: &Transform, values: Vec<Value>, target: &str) -> Result<Vec<Value>, String> {
    let each = |f: &dyn Fn(&Value) -> Result<Value, String>| values.iter().map(f).collect::<Result<Vec<_>, _>>();
    match t {
        Transform::Rename => Ok(values),
        Transform::Cast { to } => each(&|v| cast(v, *to).ok_or_else(|| format!("{v} does not cast"))),
        Transform::UnitConvert { from, to } => each(&|v| Ok((number(v)? * unit(from) / unit(to)).into())),
        Transform::Linear { scale, offset } => each(&|v| Ok((number(v)? * scale + offset).into())),
        Transform::Split { separator, index } => each(&|v| {
            let part = v.as_str().and_then(|s| s.split(separator.as_str()).nth(*index as usize));
            part.map(Value::from).ok_or_else(|| format!("{v} has no part {index}"))
        }),
        Transform::Join { separator } => {
            let parts = values.iter().map(string).collect::<Result<Vec<_>, _>>()?;
            Ok(vec![parts.join(separator).into()])
        }
        Transform::Lookup { table } => each(&|v| {
            let to = table.get(&string(v)?).ok_or_else(|| format!("{v} is not one the mapping was made for"))?;
            Ok(to.as_str().into())
        }),
        Transform::NorthEastToSpeedCourse => {
            let [north, east] = &values[..] else { return Err("not two speeds".into()) };
            let (north, east) = (number(north)?, number(east)?);
            Ok(if target == "space.course" {
                velocity::course(east, north).map(Value::from).into_iter().collect()
            } else {
                vec![(north * north + east * east).sqrt().into()]
            })
        }
        Transform::RangeBearingToPosition => Err("range_bearing_to_position needs an adapter".into()),
    }
}

fn cast(v: &Value, to: CastTo) -> Option<Value> {
    match (to, v) {
        (CastTo::String, _) => string(v).ok().map(Value::from),
        (CastTo::F64, Value::String(s)) => s.parse::<f64>().ok().filter(|n| n.is_finite()).map(Value::from),
        (CastTo::F64, _) => v.as_f64().map(Value::from),
        (CastTo::I64, Value::String(s)) => s.parse::<i64>().ok().map(Value::from),
        (CastTo::I64, _) => v.as_i64().map(Value::from),
        (CastTo::Bool, Value::String(s)) => s.parse::<bool>().ok().map(Value::from),
        (CastTo::Bool, _) => v.as_bool().map(Value::from),
    }
}

/// Every leaf of a JSON value with its pointer, in byte order of the pointers. An empty object or
/// array is a leaf.
pub fn leaves(v: &Value) -> BTreeMap<String, &Value> {
    fn walk<'a>(v: &'a Value, at: String, out: &mut BTreeMap<String, &'a Value>) {
        match v {
            Value::Object(o) if !o.is_empty() => {
                for (k, v) in o {
                    walk(v, format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")), out);
                }
            }
            Value::Array(a) if !a.is_empty() => {
                for (i, v) in a.iter().enumerate() {
                    walk(v, format!("{at}/{i}"), out);
                }
            }
            _ => {
                out.insert(at, v);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(v, String::new(), &mut out);
    out
}

/// The shape of a message: `sha256:<hex>` of its leaves' pointers and types, whatever their values.
pub fn shape(leaves: &BTreeMap<String, &Value>) -> String {
    let mut text = String::from("pidgin-json-shape 1\n");
    for (pointer, v) in leaves {
        let kind = match v {
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Bool(_) => "bool",
            Value::Null => "null",
            Value::Object(_) | Value::Array(_) => "empty",
        };
        text.push_str(&format!("{pointer} {kind}\n"));
    }
    format!("sha256:{}", sha256_hex(text.as_bytes()))
}

/// What a marking in a feed would look like: a key that names one, or a value holding a level or
/// control of a scheme in the operator's registry. Pidgin never guesses what one means, so a feed
/// that seems to carry markings is not mapped.
pub struct MarkingTerms(BTreeSet<String>);

impl MarkingTerms {
    const KEYS: &[&str] = &["classification", "marking", "releasab", "caveat", "dissem"];

    pub fn new(reg: &Registry) -> MarkingTerms {
        let terms = reg.schemes.iter().flat_map(|s| s.levels.iter().chain(&s.dissem_controls));
        MarkingTerms(terms.map(|t| Self::words(t)).collect())
    }

    /// The words of `s` in lower case, each with a space on both sides, whatever was between them.
    fn words(s: &str) -> String {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .fold(" ".into(), |a, w| a + w + " ")
    }

    /// The first leaf that looks like a marking.
    pub fn find<'a>(&self, leaves: &'a BTreeMap<String, &Value>) -> Option<&'a str> {
        let named = |p: &str| Self::KEYS.iter().any(|k| p.to_ascii_lowercase().contains(k));
        let holds = |v: &Value| {
            let words = Self::words(v.as_str().unwrap_or_default());
            self.0.iter().any(|t| words.contains(t))
        };
        leaves.iter().find(|(p, v)| named(p) || holds(v)).map(|(p, _)| p.as_str())
    }
}

impl Adapter for Mapped {
    fn id(&self) -> &str {
        &self.decl.source.system
    }
    fn content_type(&self) -> &str {
        "application/json"
    }
    fn public_specs(&self) -> &[PublicSpec] {
        &[]
    }
    fn declaration(&self) -> &[u8] {
        &self.bytes
    }
    fn fields(&self) -> &[FieldRule] {
        &[]
    }
    fn schema_hash(&self) -> String {
        self.decl.source.schema_hash.clone()
    }
    fn mapping(&self) -> MappingId {
        self.decl.mapping.clone()
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let one = |code, path: &str, detail: &str| vec![reason(code, path, detail)];
        let msg: Value = serde_json::from_slice(src).map_err(|e| one(ReasonCode::BadFormat, "", &e.to_string()))?;
        let leaves = leaves(&msg);
        if let Some(p) = self.terms.find(&leaves) {
            return Err(one(ReasonCode::NotAllowedValue, p, "looks like a marking, which Pidgin never guesses at"));
        }
        if shape(&leaves) != self.decl.source.schema_hash {
            let detail = "not the shape this mapping was made from; to map it, run pidgin-learn on the feed again";
            return Err(one(ReasonCode::BadFormat, "", detail));
        }
        let rec = self.record(&msg).map_err(|r| vec![r])?;
        let ctx = Context { marking: self.decl.default_marking.clone(), ..ctx.clone() };
        Ok(vec![Decoded::Envelope(build::envelope(self, &ctx, src, 0, rec))])
    }

    fn encode(&self, _: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        Err(vec![reason(ReasonCode::NotAllowedValue, "", "a mapping reads a feed; it does not write one")])
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let msg: Value =
            serde_json::from_slice(src).map_err(|e| vec![reason(ReasonCode::BadFormat, "", e.to_string())])?;
        Ok(leaves(&msg).into_iter().map(|(p, v)| (p, v.to_string())).collect())
    }
}
