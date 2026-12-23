//! Egress to Ditto (<https://ditto.com>): one Ditto document per released envelope, in the
//! document format of Ditto's own CoT library, `ditto_cot` (MIT,
//! <https://github.com/getditto-shared/ditto_cot>, pinned at [`DITTO_COT_COMMIT`]), schema
//! version 2. A Ditto peer inserts each document into its collection
//! (`INSERT INTO <collection> DOCUMENTS (:doc) ON ID CONFLICT DO MERGE`, as that library's
//! integration guide does), and every peer on the mesh, ATAK through Ditto included, syncs it.
//! Pidgin does not link Ditto's SDK: it writes the documents, a Ditto peer moves them.
//!
//! The document is built from the CoT event the TAK egress writes for the same envelope, so a
//! TAK user and a Ditto peer see the same event: `_id` and `d` the uid, `w` the type, `j` `l`
//! `i` `h` `k` the point's lat, lon, hae, ce and le, `p` `q` `s` `t` the event's how, access,
//! opex and qos, `b` `n` `o` its time, start and stale. `r` holds `<detail>` as that library
//! reads it into a map: an element with child elements becomes a map of its attributes and
//! children, one with only attributes a map of them (its text under `_text`), one with only
//! text that text. That map keeps one element per name and drops text beside child elements,
//! so a detail it cannot hold whole is refused with a reason, never cut. `<__pidgin>` becomes
//! `r.__pidgin`, a JSON object: record ID, source, the record's marking, every field marking
//! (keyed by pointer, so none can collide), the fields withheld at release, what the event
//! cannot tell apart (unknown or absent), how a detection is drawn, and an altitude or
//! course not in the event's reference. Markings are carried as the envelope holds them, never changed.
//!
//! Ditto's references disagree on the unit of `b`, `n` and `o` (see [`TimeUnits`]), so the
//! operator declares which reader the mesh runs; it is never assumed. A time the declared unit
//! cannot hold exactly is also written in full in `r.__pidgin.exact_time`.
//!
//! Collections and document kinds follow that library's Java `CoTConverter`: a map item
//! (friendly, hostile and neutral atoms, `a-u-A`, `a-u-G`, `a-u-S`, location reports) goes to
//! `track` when it is a moving entity or carries `<track>`, else to `map_items`; any other
//! atom is a generic document in `generic`. Types that library stores as chat, file or API
//! documents are refused. Deterministic: no clock, no randomness.

use pidgin_core::{Egress, Envelope, Instant, Reason, ReasonCode, Registry};
use serde_json::{Map, Value, json};

use crate::build::reason;
use crate::cot::{self, Element};
use crate::tak::{self, provenance};
use crate::time::parse_rfc3339_utc;
use crate::{Adapter, Context};

/// The `ditto_cot` commit whose schemas (`schema/*.schema.json`) and converters this egress is
/// written against and checked with in CI.
pub const DITTO_COT_COMMIT: &str = "ca5dbe7414b826b437ac10d24d9c7a3fe183332a";

/// The `_v` the documents carry: `ditto_cot` schema version 2.
const SCHEMA_VERSION: u64 = 2;

/// Largest integer a JSON number holds exactly for every reader (2^53 - 1).
const JS_SAFE: u64 = (1 << 53) - 1;

/// The unit of `b` (time), and of `n` and `o` (start, stale), as each of Ditto's published
/// references reads them. They disagree, so the operator declares which one the peers run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeUnits {
    /// `schema/common.schema.json` and `docs/reference/schema.md`: all milliseconds.
    Schema,
    /// The Java library (`CoTConverter.java`, used on Android and in ATAK): `b` in
    /// milliseconds, `n` and `o` in microseconds.
    Java,
    /// The Rust library (`to_ditto.rs`, `from_ditto.rs`): all microseconds.
    Rust,
}

impl TimeUnits {
    pub fn from_name(name: &str) -> Option<TimeUnits> {
        match name {
            "schema" => Some(TimeUnits::Schema),
            "java" => Some(TimeUnits::Java),
            "rust" => Some(TimeUnits::Rust),
            _ => None,
        }
    }

    /// Units per second of (`b`, `n` and `o`).
    fn per_second(self) -> (u64, u64) {
        match self {
            TimeUnits::Schema => (1_000, 1_000),
            TimeUnits::Java => (1_000, 1_000_000),
            TimeUnits::Rust => (1_000_000, 1_000_000),
        }
    }
}

/// What the operator declares about the Ditto target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The CoT event each document is built from: stale time and MSL geoid, as for TAK.
    pub tak: tak::Target,
    /// `a`: the key of the Ditto peer that inserts the documents.
    pub peer_key: String,
    pub time_units: TimeUnits,
}

pub type Sent = crate::Sent<Value>;

/// Every record of one source unit, in source order, through ingest, release and the Ditto
/// mapping, each written as `{"collection": .., "document": ..}`. Deterministic; never panics.
pub fn unit(
    adapter: &dyn Adapter,
    src: &[u8],
    ctx: &Context,
    reg: &Registry,
    egress: &Egress,
    target: &Target,
) -> Vec<Sent> {
    crate::egress(adapter, src, ctx, reg, egress, |env| document(env, target))
}

/// The collection and Ditto document for one released envelope.
pub fn document(env: &Envelope, target: &Target) -> Result<Value, Vec<Reason>> {
    let xml = tak::event(env, target.tak)?;
    from_event(env, &xml, target).map_err(|r| vec![r])
}

fn from_event(env: &Envelope, xml: &str, target: &Target) -> Result<Value, Reason> {
    let event = cot::tree(xml.as_bytes())?;
    let attr = |name: &str| event.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    if let Some((k, _)) = event.attrs.iter().find(|(k, _)| !EVENT_FIELDS.iter().any(|(a, _)| a == k)) {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            &format!("/event/@{k}"),
            "a Ditto CoT document has no field for it",
        ));
    }
    if !event.text.trim().is_empty() {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            "/event",
            "a Ditto CoT document has no field for text in <event>",
        ));
    }
    let (mut point, mut detail) = (None, None);
    for child in &event.children {
        let slot = match child.name.as_str() {
            "point" => &mut point,
            "detail" => &mut detail,
            other => {
                return Err(reason(
                    ReasonCode::NotAllowedValue,
                    &format!("/event/{other}"),
                    "a Ditto CoT document holds <point> and <detail> only",
                ));
            }
        };
        if slot.replace(child).is_some() {
            return Err(reason(ReasonCode::Duplicate, &format!("/event/{}", child.name), "given twice"));
        }
    }
    let point = point.ok_or_else(|| reason(ReasonCode::MissingRequired, "/event/point", "no <point>"))?;

    let uid = attr("uid").ok_or_else(|| reason(ReasonCode::MissingRequired, "/event/@uid", "no uid"))?;
    let cot_type = attr("type").ok_or_else(|| reason(ReasonCode::MissingRequired, "/event/@type", "no type"))?;
    let kind = Kind::of(cot_type).map_err(|other| {
        reason(
            ReasonCode::NotAllowedValue,
            "/event/@type",
            format!("Ditto's CoT library stores {cot_type} as a {other} document, which this egress does not write"),
        )
    })?;

    let mut doc = Map::new();
    doc.insert("_id".into(), json!(uid));
    doc.insert("_c".into(), json!(1));
    doc.insert("_v".into(), json!(SCHEMA_VERSION));
    doc.insert("_r".into(), json!(false));
    doc.insert("a".into(), json!(target.peer_key));
    doc.insert("d".into(), json!(uid));
    for (name, key) in EVENT_FIELDS.iter().filter(|(_, k)| !k.is_empty()) {
        doc.insert((*key).into(), json!(attr(name).unwrap_or_default()));
    }

    // tak::event cuts times to the microsecond and gives them whole in <__pidgin><time>;
    // start is the observed time.
    let whole = detail
        .and_then(|d| d.children.iter().find(|c| c.name == "__pidgin"))
        .and_then(|p| p.children.iter().find(|c| c.name == "time"));
    let whole = |name: &str| whole?.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let (b_per_s, no_per_s) = target.time_units.per_second();
    let mut exact = Map::new();
    for (name, full, key, per_s) in
        [("time", "time", "b", b_per_s), ("start", "time", "n", no_per_s), ("stale", "stale", "o", no_per_s)]
    {
        let path = format!("/event/@{name}");
        let text = whole(full).or(attr(name)).ok_or_else(|| reason(ReasonCode::MissingRequired, &path, "no time"))?;
        let t = parse_rfc3339_utc(text)
            .ok_or_else(|| reason(ReasonCode::NotAllowedValue, &path, "not an RFC 3339 time"))?;
        let (count, whole) = count(t, per_s).ok_or_else(|| {
            reason(ReasonCode::OutOfRange, &path, "past what a JSON number holds exactly in this unit")
        })?;
        doc.insert(key.into(), json!(count));
        if !whole {
            exact.insert(name.into(), json!(text));
        }
    }

    for (name, key) in [("lat", "j"), ("lon", "l"), ("hae", "i"), ("ce", "h"), ("le", "k")] {
        let path = format!("/event/point/@{name}");
        let v = point.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let v = v.ok_or_else(|| reason(ReasonCode::MissingRequired, &path, "no value"))?;
        let v: f64 = v.parse().map_err(|_| reason(ReasonCode::NotAllowedValue, &path, "not a number"))?;
        doc.insert(key.into(), json!(v));
    }
    if let Some((k, _)) = point.attrs.iter().find(|(k, _)| !["lat", "lon", "hae", "ce", "le"].contains(&k.as_str())) {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            &format!("/event/point/@{k}"),
            "a Ditto CoT document has no field for it",
        ));
    }

    // r is a map of <detail>'s children: nothing holds attributes or text on <detail> itself.
    if detail.is_some_and(|d| !d.attrs.is_empty() || !d.text.trim().is_empty()) {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            "/event/detail",
            "a Ditto CoT document has no field for attributes or text on <detail> itself",
        ));
    }
    let mut r = Map::new();
    let mut record = provenance(env);
    for child in detail.map_or(&[][..], |d| &d.children[..]) {
        let path = format!("/event/detail/{}", child.name);
        if child.name == "__pidgin" {
            // Every note the event could not hold (an altitude or course in another reference,
            // how a detection is drawn), beside the provenance and markings already written
            // and the whole times read above.
            for note in &child.children {
                if !matches!(note.name.as_str(), "marking" | "field_marking" | "time") {
                    record.insert(note.name.clone(), Value::Object(attributes(note)));
                }
            }
            continue;
        }
        if r.insert(child.name.clone(), value(child, &path)?).is_some() {
            return Err(one_per_name(&path));
        }
    }
    if !exact.is_empty() {
        record.insert("exact_time".into(), Value::Object(exact));
    }
    r.insert("__pidgin".into(), Value::Object(record));

    let callsign = r.get("contact").and_then(|c| c.get("callsign")).and_then(Value::as_str).unwrap_or_default();
    doc.insert("e".into(), json!(callsign));
    let collection = match kind {
        Kind::MapItem => {
            doc.insert("c".into(), json!(if callsign.is_empty() { uid } else { callsign }));
            doc.insert("f".into(), json!(true));
            if r.contains_key("track") || TRACK_TYPES.iter().any(|t| cot_type.contains(t)) {
                "track"
            } else {
                "map_items"
            }
        }
        Kind::Generic => "generic",
    };
    doc.insert("source".into(), json!("pidgin"));
    doc.insert("r".into(), Value::Object(r));
    Ok(json!({"collection": collection, "document": doc}))
}

/// Event attributes and the document field each fills; uid and the times are handled apart.
const EVENT_FIELDS: &[(&str, &str)] = &[
    ("version", "g"),
    ("uid", ""),
    ("type", "w"),
    ("time", ""),
    ("start", ""),
    ("stale", ""),
    ("how", "p"),
    ("access", "q"),
    ("opex", "s"),
    ("qos", "t"),
];

/// Types `ditto_cot`'s Java `CoTConverter.isTrackDocument` routes to `track`.
const TRACK_TYPES: &[&str] =
    &["a-f-S", "a-f-A", "a-f-G", "a-u-S", "a-u-A", "a-u-G", "a-h-S", "a-h-A", "a-h-G", "a-n-", "a-u-r-loc"];

/// The document kinds this egress writes.
enum Kind {
    MapItem,
    Generic,
}

impl Kind {
    /// As `CoTConverter.convertCoTEventToDocument` sorts types, in its order; the name of
    /// the kind when it is one this egress does not write.
    fn of(t: &str) -> Result<Kind, &'static str> {
        if t == "t-x-c-t" || t == "b-m-p-s-p-i" || t.contains("api") || t.contains("data") {
            Err("API")
        } else if t == "b-t-f" || t.contains("chat") || t.contains("message") {
            Err("chat")
        } else if t == "b-f-t-f" || t == "b-f-t-a" || t.contains("file") || t.contains("attachment") {
            Err("file")
        } else if ["a-f-", "a-h-", "a-n-"].iter().any(|p| t.starts_with(p))
            || ["a-u-G", "a-u-S", "a-u-A"].contains(&t)
            || t.contains("a-u-r-loc")
        {
            Ok(Kind::MapItem)
        } else {
            Ok(Kind::Generic)
        }
    }
}

/// `t` as a whole count of `per_s` units, and whether that count is exact. `None` past 2^53.
fn count(t: Instant, per_s: u64) -> Option<(u64, bool)> {
    let ns_per = 1_000_000_000 / per_s;
    let n = t.s.checked_mul(per_s)?.checked_add(u64::from(t.ns) / ns_per)?;
    (n <= JS_SAFE).then_some((n, u64::from(t.ns) % ns_per == 0))
}

fn attributes(el: &Element) -> Map<String, Value> {
    el.attrs.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
}

fn one_per_name(path: &str) -> Reason {
    reason(ReasonCode::Duplicate, path, "Ditto's detail map keeps one element per name; this one is repeated")
}

/// An element as `ditto_cot`'s `DetailConverter.extractElementValue` reads it, or a reason
/// when that reading would lose part of it.
fn value(el: &Element, path: &str) -> Result<Value, Reason> {
    let text = el.text.trim();
    if !text.is_empty() && text != el.text {
        return Err(reason(ReasonCode::NotAllowedValue, path, "Ditto trims the white space around this text"));
    }
    if el.children.is_empty() && el.attrs.is_empty() {
        return Ok(json!(text));
    }
    let mut map = attributes(el);
    if el.children.is_empty() {
        if !text.is_empty() && map.insert("_text".into(), json!(text)).is_some() {
            return Err(reason(ReasonCode::Duplicate, path, "an attribute named _text, where Ditto puts the text"));
        }
        return Ok(Value::Object(map));
    }
    if !text.is_empty() {
        return Err(reason(ReasonCode::NotAllowedValue, path, "Ditto drops text beside child elements"));
    }
    for child in &el.children {
        let p = format!("{path}/{}", child.name);
        if map.insert(child.name.clone(), value(child, &p)?).is_some() {
            return Err(one_per_name(&p));
        }
    }
    Ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: u64, ns: u32) -> Instant {
        Instant { s, ns }
    }

    #[test]
    fn times_count_in_the_declared_unit_and_say_when_cut() {
        assert_eq!(count(t(1_797_379_201, 500_000_000), 1_000), Some((1_797_379_201_500, true)));
        assert_eq!(count(t(1_797_379_201, 500_000_001), 1_000), Some((1_797_379_201_500, false)));
        assert_eq!(count(t(1_797_379_201, 500_001_000), 1_000_000), Some((1_797_379_201_500_001, true)));
        // Microseconds pass 2^53 in the year 2255: refused, never rounded.
        assert_eq!(count(t(9_007_199_255, 0), 1_000_000), None);
    }

    #[test]
    fn kinds_follow_the_java_converter() {
        assert!(matches!(Kind::of("a-u-A"), Ok(Kind::MapItem)));
        assert!(matches!(Kind::of("a-f-G-U-C"), Ok(Kind::MapItem)));
        assert!(matches!(Kind::of("a-u-A-M-F"), Ok(Kind::Generic)));
        assert!(matches!(Kind::of("b-t-f"), Err("chat")));
        assert!(matches!(Kind::of("b-f-t-f"), Err("file")));
        assert!(matches!(Kind::of("t-x-c-t"), Err("API")));
    }

    fn el(xml: &str) -> Element {
        cot::tree(xml.as_bytes()).unwrap()
    }

    #[test]
    fn detail_reads_as_the_ditto_library_reads_it() {
        let v = value(&el("<contact callsign='A-1' endpoint='x'/>"), "/p").unwrap();
        assert_eq!(v, json!({"callsign": "A-1", "endpoint": "x"}));
        let v = value(&el("<remarks>hi &amp; bye</remarks>"), "/p").unwrap();
        assert_eq!(v, json!("hi & bye"));
        let v = value(&el("<link uid='u'>t</link>"), "/p").unwrap();
        assert_eq!(v, json!({"uid": "u", "_text": "t"}));
        let v = value(&el("<a x='1'>\n  <b y='2'/>\n</a>"), "/p").unwrap();
        assert_eq!(v, json!({"x": "1", "b": {"y": "2"}}));
    }

    #[test]
    fn detail_ditto_cannot_hold_whole_is_refused() {
        for xml in ["<a><b/><b/></a>", "<a b='1'><b/></a>", "<a>text<b/></a>", "<a> padded </a>", "<a _text='x'>y</a>"]
        {
            assert!(value(&el(xml), "/p").is_err(), "{xml}");
        }
    }
}
