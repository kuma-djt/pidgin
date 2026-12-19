//! Egress to a TAK Server: one Cursor-on-Target event per released envelope.
//!
//! An envelope that came from CoT goes back out as the CoT adapter rebuilds it, so a TAK user
//! sees the event as its source wrote it. Any other envelope becomes a new event built from
//! its primitives alone, never from `payload.raw_b64` or extensions, so a field held at
//! release cannot leak through the raw bytes. Every event carries a `<__pidgin>` element in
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
use pidgin_core::{Egress, Envelope, Instant, Outcome, Reason, ReasonCode, Registry, Release, Tri, release};
use serde::Serialize;
use serde_json::Value;

use crate::build::{self, reason};
use crate::cot::{Cot, UNKNOWN, escape};
use crate::geoid::Geoid;
use crate::time::format_rfc3339_utc;
use crate::{Adapter, Context, run};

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

/// The CoT type for a track from each source that has no CoT type of its own: an atom (`a`)
/// of unknown affiliation (`u`) in the source's battle dimension (`A` air, `S` sea surface),
/// as in the MITRE CoT guide. Affiliation is never guessed.
const TRACK_TYPES: &[(&str, &str)] =
    &[("adsb", "a-u-A"), ("ais", "a-u-S"), ("cat062", "a-u-A"), ("klv", "a-u-A"), ("mavlink", "a-u-A")];

/// What became of one record of a source unit on its way to TAK. Every record ends in exactly
/// one of these, so records in = sent + quarantined + held + refused.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Sent {
    /// Released and written as `event`.
    Sent { record_id: String, event: String },
    /// Rejected at ingest (decode or validation).
    Quarantined { reasons: Vec<Reason> },
    /// Not releasable to this partner.
    Held { record_id: String, reasons: Vec<Reason> },
    /// Released, but CoT cannot carry it.
    Refused { record_id: String, reasons: Vec<Reason> },
}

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
    run(adapter, src, ctx, reg)
        .outcomes
        .into_iter()
        .map(|outcome| match outcome {
            Outcome::Quarantined { reasons, .. } => Sent::Quarantined { reasons },
            Outcome::Accepted { envelope, .. } => {
                let record_id = envelope.record_id.clone();
                match release(&envelope, reg, egress) {
                    Release::Held { reasons } => Sent::Held { record_id, reasons },
                    Release::Released { envelope, .. } => match event(&envelope, target) {
                        Ok(event) => Sent::Sent { record_id, event },
                        Err(reasons) => Sent::Refused { record_id, reasons },
                    },
                }
            }
        })
        .collect()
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
    let cot_type = TRACK_TYPES
        .iter()
        .find(|(s, _)| *s == env.source.system)
        .filter(|_| env.identity.kind == "track")
        .map(|(_, t)| *t)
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
        "<event version='2.0' uid='{}' type='{cot_type}' time='{observed}' start='{observed}' stale='{}'>\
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
    out.push_str(tag);
    out.push_str("</detail></event>");
    Ok(out)
}

/// Fewest fraction digits that show `ns` exactly.
fn fraction_digits(ns: u32) -> u32 {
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

/// Primitives CoT cannot tell apart, as (unknown, absent) pointers. CoT has no unknown or
/// absent observation time, speed or course, and writes hae 9999999 for both an unknown and
/// an absent altitude, so the event names which one it was.
fn unrepresented(env: &Envelope) -> (Vec<&'static str>, Vec<&'static str>) {
    let (mut unknown, mut absent) = (Vec::new(), Vec::new());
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
