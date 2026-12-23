//! Egress to a TAK Server: one Cursor-on-Target event per released envelope.
//!
//! An envelope that came from CoT goes back out as the CoT adapter rebuilds it, so a TAK user
//! sees the event as its source wrote it. Any other envelope becomes a new event built from
//! its primitives alone, never from `payload.raw_b64`, so a field held at release cannot leak
//! through the raw bytes; the one extension read is a track's name, as its callsign, from the
//! released envelope (`CALLSIGNS`). Every event carries a `<__pidgin>` element in
//! `<detail>`: the record ID, the source system, the record's marking, every field marking,
//! the fields withheld at release, and what CoT cannot hold (an unknown speed, an altitude that
//! is not HAE). Nothing is dropped without being named there. An MSL altitude becomes `hae` only
//! when the operator declares the geoid the feed's MSL is on; the MSL value stays in
//! `<__pidgin>` with the geoid named.
//!
//! An envelope CoT cannot carry (no known position, no time at all) is refused with a reason:
//! it is counted, never sent half-formed. Deterministic: no clock; `stale` comes from the
//! envelope or from the declared `stale_after_s`.

use pidgin_core::envelope::Marking;
use pidgin_core::{Egress, Envelope, Instant, Reason, ReasonCode, Registry, Tri};
use serde_json::{Map, Value, json};

use crate::build::{self, reason};
use crate::cot::{Cot, UNKNOWN, escape};
use crate::geoid::Geoid;
use crate::time::format_rfc3339_utc;
use crate::{Adapter, Context};

/// What the operator declares about the TAK target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// Seconds after `observed_at` that an event goes stale, for envelopes with no
    /// `valid_until`. CoT needs a stale time and most sources do not send one, so the operator
    /// states it; it is never assumed.
    pub stale_after_s: u64,
    /// The geoid the sources' MSL altitudes are measured from. With it an MSL altitude is
    /// written as `hae` = MSL + geoid height; without it `hae` is unknown. Never assumed.
    pub msl_geoid: Option<Geoid>,
}

/// The CoT type and `how` for a track from each source that has no CoT event of its own.
///
/// The type is an atom (`a`) of unknown affiliation (`u`) in the source's battle dimension (`A`
/// air, `S` sea surface, `G` ground), as in the MITRE CoT guide. Affiliation is never guessed.
///
/// `how` says how the position was obtained, in MITRE's `CoTtypes.xml` codes. A source claims
/// only what its own format states: a CAT062 system track is the output of the SDPS multi-sensor
/// tracker, and MAVLink's GLOBAL_POSITION_INT is "the filtered global position (e.g. fused GPS
/// and accelerometers)", so both are `m-f` (machine, fused). AIS (from whatever fixing device
/// the ship has, named only in another message), ADS-B and KLV (from the platform's navigation
/// source, unnamed), MeshCore (from a GPS or typed in by hand) and Remote ID (the drone's own
/// position source, unnamed; only its accuracy class is sent) do not say, so they get
/// `h-g-i-g-o`: MITRE's code for a position from a non-CoT source of unvouched quality, and
/// what TAK Server itself writes when a message gives no `how`.
const TRACK_TYPES: &[(&str, &str, &str)] = &[
    ("adsb", "a-u-A", UNKNOWN_HOW),
    ("ais", "a-u-S", UNKNOWN_HOW),
    ("cat062", "a-u-A", "m-f"),
    ("klv", "a-u-A", UNKNOWN_HOW),
    ("mavlink", "a-u-A", "m-f"),
    ("meshcore", "a-u-G", UNKNOWN_HOW),
    ("remoteid", "a-u-A", UNKNOWN_HOW),
];

/// `how` for a position whose source does not say how it was obtained.
const UNKNOWN_HOW: &str = "h-g-i-g-o";

/// The extension that holds the name a source gives its track, shown in TAK as the callsign
/// (`<contact callsign>`): a MeshCore node's own name. Read from the released envelope, so a
/// name held at release is not there to show.
const CALLSIGNS: &[(&str, &str)] = &[("meshcore", "/app_data/name")];

/// What became of one record of a source unit on its way to TAK.
pub type Sent = crate::Sent<String>;

/// Every record of one source unit, in source order, through ingest, release and the TAK
/// mapping. Deterministic; never panics.
pub fn unit(
    adapter: &dyn Adapter,
    src: &[u8],
    ctx: &Context,
    reg: &Registry,
    egress: &Egress,
    target: Target,
) -> Vec<Sent> {
    crate::egress(adapter, src, ctx, reg, egress, |env| event(env, target))
}

/// The CoT event for one released envelope.
pub fn event(env: &Envelope, target: Target) -> Result<String, Vec<Reason>> {
    let tag = pidgin_element(env, target);
    if env.source.system == "cot" {
        let detail = build::ext(env, "/event/detail").and_then(Value::as_str);
        // An event Pidgin already sent would carry two provenance records, the old one first.
        if detail
            .is_some_and(|d| d.split("<__pidgin").skip(1).any(|r| r.starts_with([' ', '\t', '\r', '\n', '/', '>'])))
        {
            return Err(vec![reason(
                ReasonCode::NotAllowedValue,
                "/event/detail",
                "<__pidgin> is reserved for this egress and the source already carries one",
            )]);
        }
        let xml = String::from_utf8(Cot.encode(std::slice::from_ref(env))?)
            .map_err(|_| vec![reason(ReasonCode::NotAllowedValue, "", "rebuilt CoT is not UTF-8")])?;
        // CoT's schema and TAK Server require how; a source that sent none gets the unknown one,
        // and <__pidgin> names it absent.
        let xml = match build::ext(env, "/event/@how") {
            Some(_) => xml,
            None => xml.replacen("<event ", &format!("<event how='{UNKNOWN_HOW}' "), 1),
        };
        // The canonical form ends with the carried <detail>, if any, then </event>.
        let body = xml.strip_suffix("</event>").unwrap_or(&xml);
        let unplaced = || vec![reason(ReasonCode::NotAllowedValue, "/event/detail", "rebuilt <detail> not at the end")];
        let out = match detail {
            None => format!("{body}<detail>{tag}</detail></event>"),
            // A self-closed <detail/> opens up to hold the tag.
            Some(d) if d.ends_with("/>") => {
                format!("{}>{tag}</detail></event>", body.strip_suffix("/>").ok_or_else(unplaced)?)
            }
            // The closing tag as written, which may hold white space (`</detail >`).
            Some(_) => {
                let close = body.rfind("</detail").ok_or_else(unplaced)?;
                format!("{}{tag}{}</event>", &body[..close], &body[close..])
            }
        };
        return Ok(out);
    }
    build_event(env, target, &tag).map_err(|r| vec![r])
}

fn build_event(env: &Envelope, target: Target, tag: &str) -> Result<String, Reason> {
    let (cot_type, how) = TRACK_TYPES
        .iter()
        .find(|(s, ..)| *s == env.source.system)
        .filter(|_| env.identity.kind == "track")
        .map(|(_, t, h)| (*t, *h))
        .ok_or_else(|| reason(ReasonCode::NotAllowedValue, "/identity/kind", "TAK egress carries tracks only"))?;
    // CoT's time is when the event was generated. When the source gave no full observation
    // time (AIS sends only the second, CAT062 only the time of day), the event was generated
    // when this node received the record, and <__pidgin> names observed_at as unknown.
    let observed = match (&env.time.observed_at, &env.time.received_at) {
        (Tri::Present(t), _) | (Tri::Unknown | Tri::Absent, Tri::Present(t)) => *t,
        (Tri::Unknown | Tri::Absent, Tri::Unknown | Tri::Absent) => {
            return Err(reason(ReasonCode::MissingRequired, "/time", "a CoT event needs a time"));
        }
    };
    let stale = match env.time.valid_until {
        Tri::Present(t) => t,
        Tri::Unknown | Tri::Absent => observed
            .s
            .checked_add(target.stale_after_s)
            .and_then(|s| Instant::new(s, observed.ns))
            .ok_or_else(|| reason(ReasonCode::OutOfRange, "/time/observed_at", "stale time is out of range"))?,
    };
    let Tri::Present(space) = &env.space else {
        return Err(reason(ReasonCode::MissingRequired, "/space", "a CoT event needs a point"));
    };
    let Tri::Present(pos) = &space.position else {
        return Err(reason(ReasonCode::MissingRequired, "/space/position", "a CoT event needs a known position"));
    };
    let hae = match (&space.altitude, target.msl_geoid) {
        (Tri::Present(a), _) if a.reference == Tri::Present("HAE".into()) => Some(a.value_m),
        (Tri::Present(a), Some(g)) if a.reference == Tri::Present("MSL".into()) => {
            Some(a.value_m + g.height(pos.lat_deg, pos.lon_deg))
        }
        // Any other reference, or none: hae is unknown and the altitude is named in <__pidgin>.
        _ => None,
    };
    if hae == Some(UNKNOWN) {
        return Err(reason(ReasonCode::OutOfRange, "/space/altitude/value_m", "CoT reads this hae as unknown"));
    }
    let hae = hae.unwrap_or(UNKNOWN);
    let course = match &space.course {
        Tri::Present(c) if c.reference == Tri::Present("true".into()) => Some(c.value_deg),
        Tri::Present(_) | Tri::Unknown | Tri::Absent => None,
    };
    let speed = match space.speed_mps {
        Tri::Present(v) => Some(v),
        Tri::Unknown | Tri::Absent => None,
    };
    let time = |t: Instant| {
        format_rfc3339_utc(t, fraction_digits(t.ns))
            .ok_or_else(|| reason(ReasonCode::OutOfRange, "/time", "time is past 9999"))
    };
    let observed = time(observed)?;
    let mut out = format!(
        "<event version='2.0' uid='{}' type='{cot_type}' how='{how}' time='{observed}' start='{observed}' stale='{}'>\
         <point lat='{}' lon='{}' hae='{hae}' ce='{UNKNOWN}' le='{UNKNOWN}' /><detail>",
        escape(&env.identity.entity_id),
        time(stale)?,
        pos.lat_deg,
        pos.lon_deg,
    );
    if course.is_some() || speed.is_some() {
        out.push_str("<track");
        for (name, v) in [("course", course), ("speed", speed)] {
            if let Some(v) = v {
                out.push_str(&format!(" {name}='{v}'"));
            }
        }
        out.push_str("/>");
    }
    let callsign = CALLSIGNS
        .iter()
        .find(|(s, _)| *s == env.source.system)
        .and_then(|(_, p)| build::ext(env, p))
        .and_then(Value::as_str)
        // XML 1.0 cannot hold a control character, even escaped; such a name stays in the record.
        .filter(|n| !n.is_empty() && !n.chars().any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}')));
    if let Some(name) = callsign {
        out.push_str(&format!("<contact callsign='{}'/>", escape(name)));
    }
    out.push_str(tag);
    out.push_str("</detail></event>");
    Ok(out)
}

/// Fewest fraction digits that show `ns` exactly.
pub(crate) fn fraction_digits(ns: u32) -> u32 {
    (0..=9).find(|d| ns % 10u32.pow(9 - d) == 0).unwrap_or(9)
}

/// `<__pidgin>`: what a TAK reader needs to check provenance and releasability, and every
/// primitive the event above could not hold.
fn pidgin_element(env: &Envelope, target: Target) -> String {
    let mut out = format!("<__pidgin record_id='{}' source='{}'", escape(&env.record_id), escape(&env.source.system));
    if !env.withheld.is_empty() {
        out.push_str(&format!(" withheld='{}'", escape(&env.withheld.join(" "))));
    }
    let (unknown, absent) = unrepresented(env);
    for (attr, list) in [("unknown", unknown), ("absent", absent)] {
        if !list.is_empty() {
            out.push_str(&format!(" {attr}='{}'", list.join(" ")));
        }
    }
    out.push('>');
    out.push_str(&marking("marking", None, &env.releasability));
    for (pointer, m) in &env.field_markings {
        out.push_str(&marking("field_marking", Some(pointer), m));
    }
    if let Tri::Present(space) = &env.space {
        if let Tri::Present(a) = &space.altitude {
            if a.reference != Tri::Present("HAE".into()) {
                out.push_str(&format!("<altitude value_m='{}' reference='{}'", a.value_m, tri_text(&a.reference)));
                // The geoid the event's hae was computed with.
                if let Some(g) = target.msl_geoid.filter(|_| a.reference == Tri::Present("MSL".into())) {
                    out.push_str(&format!(" geoid='{}'", g.name()));
                }
                out.push_str("/>");
            }
        }
        if let Tri::Present(c) = &space.course {
            if c.reference != Tri::Present("true".into()) {
                out.push_str(&format!("<course value_deg='{}' reference='{}'/>", c.value_deg, tri_text(&c.reference)));
            }
        }
    }
    out.push_str("</__pidgin>");
    out
}

/// The record's provenance and markings as JSON, for targets that carry JSON beside the
/// event (ZMeta's extensions, Ditto's detail map): record ID, source system, the record's
/// marking, what the target cannot tell apart (unknown or absent), every field marking and
/// the fields withheld at release, as they are in the envelope.
pub(crate) fn provenance(env: &Envelope) -> Map<String, Value> {
    let (unknown, absent) = unrepresented(env);
    let mut record = Map::new();
    record.insert("record_id".into(), json!(env.record_id));
    record.insert("source".into(), json!(env.source.system));
    record.insert("marking".into(), json!(env.releasability));
    for (key, list) in [("unknown", unknown), ("absent", absent)] {
        if !list.is_empty() {
            record.insert(key.into(), json!(list));
        }
    }
    if !env.field_markings.is_empty() {
        record.insert("field_markings".into(), json!(env.field_markings));
    }
    if !env.withheld.is_empty() {
        record.insert("withheld".into(), json!(env.withheld));
    }
    record
}

/// Primitives CoT cannot tell apart, as (unknown, absent) pointers. CoT has no unknown or
/// absent observation time, speed or course, and writes hae 9999999 for both an unknown and
/// an absent altitude, so the event names which one it was. A CoT source's missing how is
/// named too, since the event fills it.
pub(crate) fn unrepresented(env: &Envelope) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut unknown, mut absent) = (Vec::new(), Vec::new());
    // A CoT source with no how: the event carries the unknown one in its place.
    if env.source.system == "cot" && build::ext(env, "/event/@how").is_none() {
        absent.push("/event/@how");
    }
    match env.time.observed_at {
        Tri::Unknown => unknown.push("/time/observed_at"),
        Tri::Absent => absent.push("/time/observed_at"),
        Tri::Present(_) => {}
    }
    let Tri::Present(space) = &env.space else { return (unknown, absent) };
    let states = [
        ("/space/altitude", matches!(space.altitude, Tri::Unknown), space.altitude.is_absent()),
        ("/space/course", matches!(space.course, Tri::Unknown), false),
        ("/space/speed_mps", matches!(space.speed_mps, Tri::Unknown), false),
    ];
    for (pointer, is_unknown, is_absent) in states {
        if is_unknown {
            unknown.push(pointer);
        }
        if is_absent {
            absent.push(pointer);
        }
    }
    (unknown, absent)
}

fn tri_text(t: &Tri<String>) -> String {
    match t {
        Tri::Present(s) => escape(s),
        Tri::Unknown | Tri::Absent => "unknown".into(),
    }
}

fn marking(name: &str, pointer: Option<&String>, m: &Marking) -> String {
    let mut out = format!("<{name}");
    if let Some(p) = pointer {
        out.push_str(&format!(" pointer='{}'", escape(p)));
    }
    out.push_str(&format!(" scheme='{}' level='{}'", escape(&m.scheme), escape(&m.level)));
    for (attr, list) in [("dissem", &m.dissem), ("rel_to", &m.rel_to)] {
        if let Some(list) = list {
            out.push_str(&format!(" {attr}='{}'", escape(&list.join(" "))));
        }
    }
    if !m.originator.is_absent() {
        out.push_str(&format!(" originator='{}'", tri_text(&m.originator)));
    }
    out.push_str("/>");
    out
}
