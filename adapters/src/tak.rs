//! Egress to a TAK Server: one Cursor-on-Target event per released envelope.
//!
//! An envelope that came from CoT goes back out as the CoT adapter rebuilds it, so a TAK user
//! sees the event as its source wrote it. Any other envelope becomes a new event built from
//! its primitives alone, never from `payload.raw_b64`, so a field held at release cannot leak
//! through the raw bytes; the one extension read is a track's name, as its callsign, from the
//! released envelope ([`name`]). The event's `uid` is a UUID made from the entity ID
//! ([`crate::uid`]), the same in every message about the same ship or aircraft; the entity ID
//! itself (`ais:<mmsi>`) stays readable in `<__pidgin>`, and is the callsign of a track with no
//! name, so a map never labels one with its UUID. Every event carries a `<__pidgin>` element in
//! `<detail>`: the record ID, the entity ID, the source system, the record's marking, every field marking,
//! the fields withheld at release, and what CoT cannot hold (an unknown speed, an altitude that
//! is not HAE). Nothing is dropped without being named there. An MSL altitude becomes `hae` only
//! when the operator declares the geoid the feed's MSL is on; the MSL value stays in
//! `<__pidgin>` with the geoid named.
//!
//! A detection (an `observation` with a `detection` group) becomes one of three events, by what
//! it knows: a marker at the target when it has the target's position, reported or derived (the
//! type's battle dimension from the operator, never inferred, a known course and speed in
//! `<track>`, the classes in `<remarks>`); else
//! a wedge from the sensor along a true bearing (ATAK's sensor marker with `<sensor azimuth fov
//! range>`, as ATAK-CIV's `SensorDetailHandler` reads it, the width twice the bearing error or,
//! with none, the operator's declared width); a bearing from the sensor's front counts as true
//! once the sensor's true heading is added to it ([`true_azimuth`]);
//! else a circle round the sensor at the range (ATAK's drawing circle, `u-d-c-c`, as
//! `DrawingCircleImporter` reads it). A wedge's length and a circle's radius are the measured
//! range or, with none, the operator's declared detection range, and `<__pidgin>` says which.
//!
//! An envelope CoT cannot carry (no known position, no time at all) is refused with a reason:
//! it is counted, never sent half-formed. Deterministic: no clock; `stale` comes from the
//! envelope or from the declared `stale_after_s`.

use pidgin_core::envelope::{Altitude, Detection, Marking, Position, Range, Sensor, Space};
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
    /// The battle dimension of what the feed's sensors detect, for the CoT type of a located
    /// detection. Without it a located detection is refused: a class such as "UAV" is never
    /// read as air.
    pub detection_dimension: Option<Dimension>,
    /// The battle dimension of a feed read by a saved mapping ([`crate::mapped`]), for its tracks'
    /// CoT type. Every other source's is fixed, in its adapter's entry in `TRACK_TYPES`.
    pub track_dimension: Option<Dimension>,
    /// How far the feed's sensors detect, in metres: the length of a wedge or the radius of a
    /// circle when a detection gives no range. For display only; never written as a range.
    pub detection_range_m: Option<u32>,
    /// How wide to draw a wedge, in degrees, when a bearing gives no error. For display only;
    /// never written as an error.
    pub detection_fov_deg: Option<u32>,
}

/// A battle dimension, as the second letter of a CoT atom's type after the affiliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Air,
    Ground,
    SeaSurface,
    Subsurface,
    Space,
}

impl Dimension {
    /// The names `--detection-dimension` takes.
    pub const NAMES: &'static str = "air|ground|sea-surface|subsurface|space";

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "air" => Self::Air,
            "ground" => Self::Ground,
            "sea-surface" => Self::SeaSurface,
            "subsurface" => Self::Subsurface,
            "space" => Self::Space,
            _ => return None,
        })
    }

    /// MIL-STD-2525's letter, as CoT writes it.
    fn code(self) -> char {
        match self {
            Self::Air => 'A',
            Self::Ground => 'G',
            Self::SeaSurface => 'S',
            Self::Subsurface => 'U',
            Self::Space => 'P',
        }
    }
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
/// position source, unnamed; only its accuracy class is sent) do not say, and Meshtastic (either
/// again) says only when a node fills in `location_source`, kept in the record. So they get
/// `h-g-i-g-o`: MITRE's code for a position from a non-CoT source of unvouched quality, and
/// what TAK Server itself writes when a message gives no `how`.
const TRACK_TYPES: &[(&str, &str, &str)] = &[
    ("adsb", "a-u-A", UNKNOWN_HOW),
    ("ais", "a-u-S", UNKNOWN_HOW),
    ("cat062", "a-u-A", "m-f"),
    ("klv", "a-u-A", UNKNOWN_HOW),
    ("mavlink", "a-u-A", "m-f"),
    ("meshcore", "a-u-G", UNKNOWN_HOW),
    ("meshtastic", "a-u-G", UNKNOWN_HOW),
    ("remoteid", "a-u-A", UNKNOWN_HOW),
];

/// `how` for a position whose source does not say how it was obtained.
const UNKNOWN_HOW: &str = "h-g-i-g-o";

/// The name a track's source gives it, shown in TAK as the callsign (`<contact callsign>`): a
/// MeshCore node's own name, a ship's AIS name, an aircraft's flight number or registration. Read
/// from the released envelope, so a name held at release is not there to show. A name XML cannot
/// hold stays in the record.
fn name(env: &Envelope) -> Option<&str> {
    let is_name: fn(&str) -> bool = match env.source.system.as_str() {
        "meshcore" => |p| p == "/app_data/name",
        "ais" => |p| p == "/ship/name",
        // The one aircraft of the record; its index in the document is in the pointer.
        "adsb" => |p| p.starts_with("/aircraft/") && p.ends_with("/flight"),
        _ => return None,
    };
    let (_, name) = env.payload.extensions.iter().find(|(p, _)| is_name(p))?;
    // readsb pads a flight number with spaces.
    let name = name.as_str()?;
    let name = if env.source.system == "adsb" { name.trim_end() } else { name };
    Some(name).filter(|n| !n.is_empty() && xml_safe(n))
}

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
    if env.source.system == "cot" {
        let tag = pidgin_element(env, target, "");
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
    build_event(env, target).map_err(|r| vec![r])
}

/// The event's point: where it is drawn, its CoT type and how, and the detail it carries.
struct Point<'a> {
    cot_type: &'a str,
    how: &'a str,
    position: &'a Position,
    altitude: &'a Tri<Altitude>,
    detail: String,
    /// Children for `<__pidgin>`: what the event shows that the record does not hold as such.
    pidgin: String,
}

fn build_event(env: &Envelope, target: Target) -> Result<String, Reason> {
    if let (Tri::Present(d), "observation") = (&env.detection, env.identity.kind.as_str()) {
        return detection_event(env, d, target);
    }
    let declared = target.track_dimension.map(|d| (format!("a-u-{}", d.code()), UNKNOWN_HOW));
    let (cot_type, how) = TRACK_TYPES
        .iter()
        .find(|(s, ..)| *s == env.source.system)
        .map(|(_, t, h)| ((*t).to_owned(), *h))
        .or(declared)
        .filter(|_| env.identity.kind == "track")
        .ok_or_else(|| {
            reason(ReasonCode::NotAllowedValue, "/identity/kind", "TAK egress carries tracks and detections only")
        })?;
    let (space, position) = target_point(env)?;
    let altitude = &space.altitude;
    let detail = track(space);
    point_event(env, target, Point { cot_type: &cot_type, how, position, altitude, detail, pidgin: String::new() })
}

/// `<track course speed>`: a known course from true north and a known speed, or nothing.
fn track(space: &Space) -> String {
    let course = match &space.course {
        Tri::Present(c) if c.reference == Tri::Present("true".into()) => Some(c.value_deg),
        Tri::Present(_) | Tri::Unknown | Tri::Absent => None,
    };
    let speed = match space.speed_mps {
        Tri::Present(v) => Some(v),
        Tri::Unknown | Tri::Absent => None,
    };
    let attrs: String = [("course", course), ("speed", speed)]
        .into_iter()
        .filter_map(|(name, v)| v.map(|v| format!(" {name}='{v}'")))
        .collect();
    if attrs.is_empty() { attrs } else { format!("<track{attrs}/>") }
}

/// The record's own position and altitude, or why CoT cannot place it.
fn target_point(env: &Envelope) -> Result<(&Space, &Position), Reason> {
    let Tri::Present(space) = &env.space else {
        return Err(reason(ReasonCode::MissingRequired, "/space", "a CoT event needs a point"));
    };
    let Tri::Present(pos) = &space.position else {
        return Err(reason(ReasonCode::MissingRequired, "/space/position", "a CoT event needs a known position"));
    };
    Ok((space, pos))
}

/// A detection's event: a marker at the target, a wedge from the sensor, or a circle round it.
fn detection_event(env: &Envelope, d: &Detection, target: Target) -> Result<String, Reason> {
    if let Ok((space, position)) = target_point(env) {
        let altitude = &space.altitude;
        let dimension = target.detection_dimension.ok_or_else(|| {
            reason(
                ReasonCode::MissingRequired,
                "/detection",
                "a located detection needs the operator's detection dimension; Pidgin never infers air, ground or sea",
            )
        })?;
        let cot_type = format!("a-u-{}", dimension.code());
        // A position Pidgin computed says so, by the transform that made it.
        let pidgin = env
            .provenance
            .chain
            .iter()
            .find_map(|h| h.step.strip_prefix("derive:space.position:"))
            .map(|t| format!("<position derived='{}'/>", escape(t)))
            .unwrap_or_default();
        let detail = track(space) + &remarks(d)?;
        let point = Point { cot_type: &cot_type, how: UNKNOWN_HOW, position, altitude, detail, pidgin };
        return point_event(env, target, point);
    }
    let sensor = match &d.sensor {
        Tri::Present(s) => Some(s),
        Tri::Unknown | Tri::Absent => None,
    };
    let Some((sensor, Tri::Present(position))) = sensor.map(|s| (s, &s.position)) else {
        return Err(reason(
            ReasonCode::MissingRequired,
            "/detection/sensor/position",
            "a detection with no target position is drawn from its sensor, and the sensor's position is not known",
        ));
    };
    let mut detail = remarks(d)?;
    let error = match &d.bearing {
        Tri::Present(b) => &b.error,
        Tri::Unknown | Tri::Absent => &Tri::Absent,
    };
    let azimuth = true_azimuth(d);
    let (cot_type, shape, length) = match azimuth {
        Some((azimuth, _)) => {
            let fov = match (error, target.detection_fov_deg) {
                (Tri::Present(e), _) => 2.0 * e.value_deg,
                (Tri::Unknown | Tri::Absent, Some(fov)) => f64::from(fov),
                (Tri::Unknown | Tri::Absent, None) => {
                    return Err(reason(
                        ReasonCode::MissingRequired,
                        "/detection/bearing/error",
                        "a wedge is as wide as the bearing error, and there is none measured or declared",
                    ));
                }
            };
            let length = display_length(&d.range, target, "wedge")?;
            detail.push_str(&format!("<sensor azimuth='{azimuth}' fov='{fov}' range='{}'/>", length.0));
            ("b-m-p-s-p-loc", "wedge", length)
        }
        // No true bearing: the range, or the declared one, round the sensor.
        None => {
            let length = display_length(&d.range, target, "circle")?;
            detail.push_str(&format!("<shape><ellipse major='{0}' minor='{0}' angle='0'/></shape>", length.0));
            ("u-d-c-c", "circle", length)
        }
    };
    let mut pidgin = format!("<display shape='{shape}' length_m='{}' length='{}' at='sensor'", length.0, length.1);
    // A bearing the circle cannot show (not from true north) is named, never dropped unsaid.
    if shape == "circle" && !d.bearing.is_absent() {
        pidgin.push_str(" not_shown='/detection/bearing'");
    }
    if let Some((_, turned)) = azimuth {
        // Said so a reader knows the wedge's direction and width are not the source's alone.
        if turned {
            pidgin.push_str(" azimuth='bearing+heading'");
        }
        if !matches!(error, Tri::Present(_)) {
            pidgin.push_str(" fov='declared'");
        }
    }
    if let Tri::Present(a) = &sensor.altitude {
        if a.reference != Tri::Present("HAE".into()) {
            pidgin.push_str(&format!(
                " sensor_altitude_m='{}' sensor_altitude_reference='{}'",
                a.value_m,
                tri_text(&a.reference)
            ));
        }
    }
    pidgin.push_str("/>");
    point_event(env, target, Point { cot_type, how: UNKNOWN_HOW, position, altitude: &sensor.altitude, detail, pidgin })
}

/// A detection's bearing in degrees from true north, and whether it was turned there: as the
/// source gave it, or a bearing from the sensor's front plus the sensor's true heading, modulo
/// 360, as the spec lets an egress turn it. `None` for any other north, or a sensor bearing with
/// no true heading.
pub fn true_azimuth(d: &Detection) -> Option<(f64, bool)> {
    let Tri::Present(b) = &d.bearing else { return None };
    let Tri::Present(reference) = &b.reference else { return None };
    match (reference.as_str(), &d.sensor) {
        ("true", _) => Some((b.azimuth_deg, false)),
        ("sensor", Tri::Present(Sensor { heading: Tri::Present(h), .. }))
            if h.reference == Tri::Present("true".into()) =>
        {
            Some(((b.azimuth_deg + h.value_deg).rem_euclid(360.0), true))
        }
        _ => None,
    }
}

/// A wedge's length or a circle's radius: the measured range, else the operator's declared one.
fn display_length(range: &Tri<Range>, target: Target, shape: &str) -> Result<(f64, &'static str), Reason> {
    match (range, target.detection_range_m) {
        (Tri::Present(r), _) => Ok((r.value_m, "measured")),
        (Tri::Unknown | Tri::Absent, Some(m)) => Ok((f64::from(m), "declared")),
        (Tri::Unknown | Tri::Absent, None) => Err(reason(
            ReasonCode::MissingRequired,
            "/detection/range",
            format!("a {shape} needs a range, and there is none measured or declared"),
        )),
    }
}

/// The classes, as the source wrote them, for ATAK's remarks: `label (taxonomy) confidence`.
/// A class that XML cannot hold is refused, never sent as a malformed event.
fn remarks(d: &Detection) -> Result<String, Reason> {
    let Tri::Present(classes) = &d.classes else { return Ok(String::new()) };
    let mut text = Vec::with_capacity(classes.len());
    for (i, c) in classes.iter().enumerate() {
        let mut t = c.label.clone();
        if let Tri::Present(tax) = &c.taxonomy {
            t.push_str(&format!(" ({tax})"));
        }
        if !xml_safe(&t) {
            return Err(reason(
                ReasonCode::NotAllowedValue,
                &format!("/detection/classes/{i}"),
                "XML 1.0 cannot hold a control character, even escaped",
            ));
        }
        if let Tri::Present(p) = c.confidence {
            t.push_str(&format!(" {p}"));
        }
        text.push(t);
    }
    Ok(format!("<remarks>{}</remarks>", escape(&text.join("; "))))
}

/// Whether XML 1.0 can hold `s`: no control character, even escaped, and no U+FFFE or U+FFFF.
fn xml_safe(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}'))
}

fn point_event(env: &Envelope, target: Target, p: Point) -> Result<String, Reason> {
    let Point { cot_type, how, position: pos, altitude, detail, pidgin } = p;
    if !xml_safe(&env.identity.entity_id) {
        return Err(reason(
            ReasonCode::NotAllowedValue,
            "/identity/entity_id",
            "named in the CoT event; XML 1.0 cannot hold a control character, even escaped",
        ));
    }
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
    let hae = match (altitude, target.msl_geoid) {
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
    let full = |t: Instant| {
        format_rfc3339_utc(t, fraction_digits(t.ns))
            .ok_or_else(|| reason(ReasonCode::OutOfRange, "/time", "time is past 9999"))
    };
    // To the microsecond at most: TAK's Python readers (takproto, PyTAK) parse no finer. A
    // finer time is cut toward the past, and <__pidgin><time> gives both to the nanosecond.
    let time = |t: Instant| full(Instant { ns: t.ns - t.ns % 1000, ..t });
    let mut pidgin = pidgin;
    if observed.ns % 1000 != 0 || stale.ns % 1000 != 0 {
        pidgin.push_str(&format!("<time time='{}' stale='{}'/>", full(observed)?, full(stale)?));
    }
    let observed = time(observed)?;
    let id = &env.identity.entity_id;
    Ok(format!(
        "<event version='2.0' uid='{}' type='{cot_type}' how='{how}' time='{observed}' start='{observed}' stale='{}'>\
         <point lat='{}' lon='{}' hae='{hae}' ce='{UNKNOWN}' le='{UNKNOWN}' /><detail>{detail}\
         <contact callsign='{}'/>{}</detail></event>",
        crate::uid::uuid(id),
        time(stale)?,
        pos.lat_deg,
        pos.lon_deg,
        escape(name(env).unwrap_or(id)),
        pidgin_element(env, target, &pidgin),
    ))
}

/// Fewest fraction digits that show `ns` exactly.
pub(crate) fn fraction_digits(ns: u32) -> u32 {
    (0..=9).find(|d| ns % 10u32.pow(9 - d) == 0).unwrap_or(9)
}

/// `<__pidgin>`: what a TAK reader needs to check provenance and releasability, and every
/// primitive the event above could not hold.
fn pidgin_element(env: &Envelope, target: Target, extra: &str) -> String {
    let mut out = format!(
        "<__pidgin record_id='{}' entity_id='{}' source='{}'",
        escape(&env.record_id),
        escape(&env.identity.entity_id),
        escape(&env.source.system)
    );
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
    out.push_str(extra);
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
