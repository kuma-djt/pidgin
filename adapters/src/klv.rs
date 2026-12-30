//! KLV metadata from drone video: one MISB ST 0601 UAS Datalink Local Set packet, the metadata
//! most military and many commercial drones put beside their full-motion video.
//!
//! One source unit is one packet: the 16-byte Universal Label key, a BER length, then items, each
//! a BER-OID tag, a BER length and a value, ending with the checksum item (tag 1). The adapter
//! maps the platform's own position: Sensor Latitude (13) and Longitude (14), Sensor Ellipsoid
//! Height (75) or, when that is missing, Sensor True Altitude (15, above mean sea level), the
//! Precision Time Stamp (2) and the Sensor North and East Velocity (79, 80). Every other item is
//! carried as its value bytes.
//!
//! A packet carrying its own Security Local Set (tag 48, MISB ST 0102) goes on only when the
//! operator's ST 0102 table maps it exactly to the marking applied at ingest ([`st0102`]), and is
//! carried as its bytes. The encoder never writes one: the envelope's marking may since have been
//! released under another scheme, and Pidgin does not write markings into source formats.
//! ST 0601 lets a stream send constant items once and leave them out of later packets; this
//! adapter reads one packet at a time, so a packet with no platform identity is quarantined.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::bits::{hex, unhex};
use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec, st0102, velocity};

pub struct Klv;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "MISB ST 0601, UAS Datalink Local Set (item tags, mappings, checksum)",
        url: "https://nsgreg.nga.mil/doc/view?i=5473",
    },
    PublicSpec {
        title: "SMPTE ST 336, Data Encoding Protocol Using Key-Length-Value (BER lengths and tags), as summarized in MISB ST 0601",
        url: "https://nsgreg.nga.mil/doc/view?i=5473",
    },
    PublicSpec {
        title: "MISB ST 0102, Security Metadata Universal and Local Sets (tag 48)",
        url: "https://nsgreg.nga.mil/doc/view?i=5458",
    },
];

/// The UAS Datalink Local Set Universal Label.
const KEY: [u8; 16] = [0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00];
const CHECKSUM: u64 = 1;
const TIME: u64 = 2;
const MISSION: u64 = 3;
const TAIL: u64 = 4;
const LAT: u64 = 13;
const LON: u64 = 14;
const MSL: u64 = 15;
const SECURITY: u64 = 48;
const HAE: u64 = 75;
const NORTH: u64 = 79;
const EAST: u64 = 80;
/// Items with one length in ST 0601.
const FIXED: &[(u64, usize)] = &[(TIME, 8), (LAT, 4), (LON, 4), (MSL, 2), (HAE, 2), (NORTH, 2), (EAST, 2)];
/// Latitude: int32 over ±(2^31 - 1) maps to ±90 degrees; longitude to ±180. -2^31 is "reserved".
const LAT_STEP: f64 = 180.0 / 4_294_967_294.0;
const LON_STEP: f64 = 360.0 / 4_294_967_294.0;
/// Altitudes: uint16 over 0..65535 maps to -900..19000 m.
const ALT_STEP: f64 = 19_900.0 / 65_535.0;
const ALT_MIN: f64 = -900.0;
/// Velocities: int16 over ±32767 maps to ±327 m/s. -32768 is "reserved".
const VEL_STEP: f64 = 654.0 / 65_534.0;

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/key",
        target: Target::Framing,
        meaning: "16-byte Universal Label of the UAS Datalink Local Set: 06 0E 2B 34 02 0B 01 01 0E 01 03 01 01 00 00 00",
        specials: &[special("any other", Means::Rejected, "not a UAS Datalink Local Set packet")],
    },
    FieldRule {
        pointer: "/length",
        target: Target::Framing,
        meaning: "BER length of the items: short form below 128, long form above. Every item has a BER-OID tag and a BER length too",
        specials: &[special("other", Means::Rejected, "the packet does not end where its lengths say")],
    },
    FieldRule {
        pointer: "/2",
        target: Target::Primitive("time.observed_at"),
        meaning: "Precision Time Stamp: uint64, microseconds since 1970-01-01T00:00:00Z (MISP time)",
        specials: &[special(
            "missing",
            Means::Unknown,
            "the packet carries no time, though ST 0601 requires one: the record's time is unknown",
        )],
    },
    FieldRule {
        pointer: "/3",
        target: Target::Primitive("identity.native_id"),
        meaning: "Mission ID, text. identity.entity_id is klv:mission:<mission ID> when the packet has no tail number (4); otherwise carried as its bytes",
        specials: &[],
    },
    FieldRule {
        pointer: "/4",
        target: Target::Primitive("identity.native_id"),
        meaning: "Platform Tail Number, text. identity.entity_id is klv:tail:<tail number>",
        specials: &[special(
            "missing with 3",
            Means::Rejected,
            "no platform identity: ST 0601 lets a stream send it once, and this adapter reads one packet at a time",
        )],
    },
    FieldRule {
        pointer: "/13",
        target: Target::Primitive("space.position"),
        meaning: "Sensor Latitude: int32, 180 / (2^32 - 2) degree per step, WGS 84. The platform's own position",
        specials: &[
            special(
                "-2147483648",
                Means::Unknown,
                "reserved: the sensor reports an error. With 14 the same, space.position is unknown",
            ),
            special(
                "missing",
                Means::Absent,
                "with 14 missing, space.position is absent; one without the other is quarantined",
            ),
        ],
    },
    FieldRule {
        pointer: "/14",
        target: Target::Primitive("space.position"),
        meaning: "Sensor Longitude: int32, 360 / (2^32 - 2) degree per step, WGS 84",
        specials: &[special("-2147483648", Means::Unknown, "reserved: the sensor reports an error")],
    },
    FieldRule {
        pointer: "/15",
        target: Target::Primitive("space.altitude"),
        meaning: "Sensor True Altitude: uint16, -900 to 19000 m above mean sea level in 19900 / 65535 m steps. space.altitude with reference MSL when 75 is missing; otherwise carried as its bytes",
        specials: &[],
    },
    FieldRule {
        pointer: "/48",
        target: Target::Passthrough,
        meaning: "Security Local Set (MISB ST 0102): the packet's own classification and release markings",
        specials: &[special(
            "present",
            Means::Rejected,
            "unless the ingest context's ST 0102 table maps every marking item exactly to the marking applied at ingest; then carried as its bytes, and never encoded",
        )],
    },
    FieldRule {
        pointer: "/75",
        target: Target::Primitive("space.altitude"),
        meaning: "Sensor Ellipsoid Height: uint16, -900 to 19000 m above the WGS 84 ellipsoid in 19900 / 65535 m steps. space.altitude with reference HAE",
        specials: &[special("missing", Means::Value, "space.altitude comes from 15, MSL, if present")],
    },
    FieldRule {
        pointer: "/79",
        target: Target::Primitive("space.speed"),
        meaning: "Sensor North Velocity: int16, 654 / 65534 m/s per step. With 80, the source of truth for space.speed and space.course, derived as for MAVLink's vx and vy",
        specials: &[
            special("-32768", Means::Unknown, "reserved: with 80 the same, space.speed and space.course are unknown"),
            special(
                "missing",
                Means::Absent,
                "with 80 missing, space.speed and space.course are absent; one without the other is quarantined",
            ),
        ],
    },
    FieldRule {
        pointer: "/80",
        target: Target::Primitive("space.course"),
        meaning: "Sensor East Velocity: int16, 654 / 65534 m/s per step. Course over ground is the bearing of (east, north) from true north",
        specials: &[
            special("-32768", Means::Unknown, "reserved: the sensor reports an error"),
            special("0 with 79 0", Means::Absent, "no direction of motion, so course is omitted"),
        ],
    },
    FieldRule {
        pointer: "/1",
        target: Target::Framing,
        meaning: "Checksum: the last item, 2 bytes, the 16-bit running sum of every byte from the key to the checksum's own length, even bytes as the high byte",
        specials: &[special("mismatch or not last", Means::Rejected, "the packet is corrupt")],
    },
    FieldRule {
        pointer: "/*",
        target: Target::Passthrough,
        meaning: "Every other item, by its tag: carried as its value bytes, hex, and written back as it came",
        specials: &[special("repeated", Means::Rejected, "a tag appears twice")],
    },
];

/// A BER length at `at`: (length, next offset).
pub(crate) fn ber_len(src: &[u8], at: usize) -> Option<(usize, usize)> {
    let first = *src.get(at)?;
    if first < 0x80 {
        return Some((usize::from(first), at + 1));
    }
    let n = usize::from(first & 0x7F);
    if n == 0 || n > 4 {
        return None;
    }
    let bytes = src.get(at + 1..at + 1 + n)?;
    Some((bytes.iter().fold(0, |v, &b| v << 8 | usize::from(b)), at + 1 + n))
}

/// A BER-OID tag at `at`: (tag, next offset). Seven bits per byte, high bit set on all but the last.
pub(crate) fn ber_oid(src: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut tag = 0u64;
    for (i, &b) in src.get(at..)?.iter().enumerate().take(4) {
        tag = tag << 7 | u64::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Some((tag, at + i + 1));
        }
    }
    None
}

fn put_len(out: &mut Vec<u8>, n: usize) {
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let bytes: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
}

/// A BER-OID tag below 2^28, the most [`ber_oid`] reads.
fn put_oid(out: &mut Vec<u8>, tag: u64) {
    let n = (1..4).find(|&n| tag >> (7 * n) == 0).unwrap_or(4);
    for i in (0..n).rev() {
        out.push(((tag >> (7 * i)) & 0x7F) as u8 | if i > 0 { 0x80 } else { 0 });
    }
}

/// ST 0601's checksum: a running 16-bit sum, even bytes as the high byte.
fn checksum(bytes: &[u8]) -> u16 {
    bytes.iter().enumerate().fold(0u16, |s, (i, &b)| s.wrapping_add(u16::from(b) << (8 * ((i + 1) % 2))))
}

/// One packet: its items in order, the checksum item taken off.
struct Packet<'a> {
    length: usize,
    items: Vec<(u64, &'a [u8])>,
    checksum: u16,
}

impl Packet<'_> {
    fn get(&self, tag: u64) -> Option<&[u8]> {
        self.items.iter().find(|(t, _)| *t == tag).map(|(_, v)| *v)
    }
}

fn parse(src: &[u8]) -> Result<Packet<'_>, Vec<Reason>> {
    let one = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
    if !src.starts_with(&KEY) {
        return one(ReasonCode::BadFormat, "/key", "not a UAS Datalink Local Set packet".into());
    }
    let Some((length, mut at)) = ber_len(src, KEY.len()) else {
        return one(ReasonCode::BadFormat, "/length", "the packet length cannot be read".into());
    };
    if at + length != src.len() {
        return one(
            ReasonCode::BadFormat,
            "/length",
            format!("the packet is {} bytes, the unit {}", at + length, src.len()),
        );
    }
    let mut items: Vec<(u64, &[u8])> = Vec::new();
    while at < src.len() {
        let item = ber_oid(src, at).and_then(|(tag, at)| {
            let (len, at) = ber_len(src, at)?;
            Some((tag, src.get(at..at + len)?, at + len))
        });
        let Some((tag, value, next)) = item else {
            return one(ReasonCode::BadFormat, "/length", format!("the item at byte {at} runs past the packet"));
        };
        if items.iter().any(|(t, _)| *t == tag) {
            return one(ReasonCode::Duplicate, &format!("/{tag}"), "the tag appears twice".into());
        }
        items.push((tag, value));
        at = next;
    }
    let Some((CHECKSUM, &[hi, lo])) = items.pop() else {
        return one(ReasonCode::BadFormat, "/1", "the last item is not a 2-byte checksum".into());
    };
    let sent = u16::from_be_bytes([hi, lo]);
    let want = checksum(&src[..src.len() - 2]);
    if sent != want {
        return one(ReasonCode::BadFormat, "/1", format!("checksum {sent:#06x}, the packet gives {want:#06x}"));
    }
    if items.iter().any(|(t, _)| *t == CHECKSUM) {
        return one(ReasonCode::BadFormat, "/1", "a checksum before the last item".into());
    }
    Ok(Packet { length, items, checksum: sent })
}

/// A big-endian integer of 1 to 8 bytes.
fn int(v: &[u8], signed: bool) -> i64 {
    let u = v.iter().fold(0u64, |a, &b| a << 8 | u64::from(b));
    let shift = 64 - 8 * v.len() as u32;
    if signed { ((u << shift) as i64) >> shift } else { u as i64 }
}

/// The pair of items at `a` and `b`, read as integers: both or neither, as ST 0601 sends them.
fn pair(p: &Packet, a: u64, b: u64, signed: bool) -> Result<Option<(i64, i64)>, Reason> {
    match (p.get(a), p.get(b)) {
        (Some(x), Some(y)) => Ok(Some((int(x, signed), int(y, signed)))),
        (None, None) => Ok(None),
        _ => Err(reason(ReasonCode::MissingRequired, &format!("/{a}"), format!("tags {a} and {b} come together"))),
    }
}

impl Adapter for Klv {
    fn id(&self) -> &'static str {
        "klv"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/klv.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let p = parse(src)?;
        let mut reasons = Vec::new();
        if let Some(set) = p.get(SECURITY) {
            st0102::check(set, ctx.st0102.as_ref(), &ctx.marking)?;
        }
        for &(tag, len) in FIXED {
            if let Some(v) = p.get(tag).filter(|v| v.len() != len) {
                reasons.push(reason(
                    ReasonCode::BadFormat,
                    &format!("/{tag}"),
                    format!("{} bytes, ST 0601 gives {len}", v.len()),
                ));
            }
        }
        if !reasons.is_empty() {
            return Err(reasons);
        }
        let text = |tag| {
            p.get(tag).map(|v| {
                String::from_utf8(v.to_vec())
                    .map_err(|_| reason(ReasonCode::BadFormat, &format!("/{tag}"), "not UTF-8 text"))
            })
        };
        let (id_tag, entity_id, native_id) = match (text(TAIL), text(MISSION)) {
            (Some(Err(r)), _) | (None, Some(Err(r))) => return Err(vec![r]),
            (Some(Ok(t)), _) => (TAIL, format!("klv:tail:{t}"), t),
            (None, Some(Ok(m))) => (MISSION, format!("klv:mission:{m}"), m),
            (None, None) => {
                return Err(vec![reason(
                    ReasonCode::MissingRequired,
                    "/4",
                    "no platform tail number (4) or mission ID (3): this adapter reads one packet at a time",
                )]);
            }
        };
        let position = match pair(&p, LAT, LON, true).map_err(|r| vec![r])? {
            None => Tri::Absent,
            Some((lat, lon)) if lat == i64::from(i32::MIN) && lon == i64::from(i32::MIN) => Tri::Unknown,
            Some((lat, lon)) if lat == i64::from(i32::MIN) || lon == i64::from(i32::MIN) => {
                return Err(vec![reason(
                    ReasonCode::NotAllowedValue,
                    "/13",
                    "one of latitude and longitude is an error",
                )]);
            }
            Some((lat, lon)) => {
                Tri::Present(Position { lat_deg: lat as f64 * LAT_STEP, lon_deg: lon as f64 * LON_STEP })
            }
        };
        let alt_tag = if p.get(HAE).is_some() { HAE } else { MSL };
        let altitude = p.get(alt_tag).map_or(Tri::Absent, |v| {
            Tri::Present(Altitude {
                value_m: int(v, false) as f64 * ALT_STEP + ALT_MIN,
                reference: Tri::Present(if alt_tag == HAE { "HAE" } else { "MSL" }.into()),
            })
        });
        let reserved = i64::from(i16::MIN);
        let (speed, course) = match pair(&p, NORTH, EAST, true).map_err(|r| vec![r])? {
            None => (Tri::Absent, Tri::Absent),
            Some((n, e)) if n == reserved && e == reserved => (Tri::Unknown, Tri::Unknown),
            Some((n, e)) if n == reserved || e == reserved => {
                return Err(vec![reason(ReasonCode::NotAllowedValue, "/79", "one of the velocities is an error")]);
            }
            Some((n, e)) => {
                let (s, c) = velocity::speed_course(e, n, VEL_STEP);
                let course = c.map_or(Tri::Absent, |c| {
                    Tri::Present(Course { value_deg: c, reference: Tri::Present("true".into()) })
                });
                (Tri::Present(s), course)
            }
        };
        let observed_at = match p.get(TIME) {
            None => Tri::Unknown,
            Some(v) => {
                let us = int(v, false) as u64;
                Tri::Present(
                    Instant::new(us / 1_000_000, (us % 1_000_000) as u32 * 1000)
                        .ok_or_else(|| vec![reason(ReasonCode::OutOfRange, "/2", "the time stamp is out of range")])?,
                )
            }
        };
        let mapped = [TIME, id_tag, LAT, LON, alt_tag, NORTH, EAST];
        let extensions: BTreeMap<String, Value> = p
            .items
            .iter()
            .filter(|(t, _)| !mapped.contains(t))
            .map(|&(t, v)| (format!("/{t}"), Value::from(hex(v))))
            .collect();
        let rec = Record {
            entity_id: entity_id.clone(),
            kind: "track",
            native_id,
            observed_at,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(Space {
                datum: Tri::Present("WGS84".into()),
                position,
                altitude,
                course,
                speed_mps: speed,
            }),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(entity_id),
            extensions,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a KLV packet is one envelope")]);
        };
        let err = |code, p: &str, detail: &str| vec![reason(code, p, detail)];
        let fit = |v: f64, range: std::ops::RangeInclusive<i64>, p: &str| {
            let raw = v.round() as i64;
            if range.contains(&raw) { Ok(raw) } else { Err(err(ReasonCode::OutOfRange, p, "does not fit its item")) }
        };
        let mut items: Vec<(u64, Vec<u8>)> = Vec::new();
        for (pointer, v) in &env.payload.extensions {
            let tag = pointer.strip_prefix('/').and_then(|t| t.parse::<u64>().ok()).filter(|&t| t < 1 << 28);
            let bytes = v.as_str().and_then(unhex);
            let (Some(tag), Some(bytes)) = (tag, bytes) else {
                return Err(err(ReasonCode::BadFormat, pointer, "an item is /<tag> with hex bytes"));
            };
            if tag == SECURITY {
                return Err(err(
                    ReasonCode::NotAllowedValue,
                    pointer,
                    "Pidgin does not write markings into a KLV packet",
                ));
            }
            items.push((tag, bytes));
        }
        let native_id = build::native_id(env, self.id()).map_err(|r| vec![r])?.as_bytes().to_vec();
        match env.identity.entity_id.split(':').nth(1) {
            Some("tail") => items.push((TAIL, native_id)),
            Some("mission") => items.push((MISSION, native_id)),
            _ => return Err(err(ReasonCode::BadFormat, "/identity/entity_id", "klv:tail:<id> or klv:mission:<id>")),
        }
        match env.time.observed_at {
            Tri::Present(t) => {
                let us = (t.total_ns() + 500) / 1000;
                let us =
                    u64::try_from(us).map_err(|_| err(ReasonCode::OutOfRange, "/time/observed_at", "past 2^64 us"))?;
                items.push((TIME, us.to_be_bytes().to_vec()));
            }
            Tri::Unknown | Tri::Absent => {}
        }
        let Tri::Present(space) = &env.space else {
            return Err(err(ReasonCode::MissingRequired, "/space", "the platform's space is present"));
        };
        let i32_range = -i64::from(i32::MAX)..=i64::from(i32::MAX);
        let latlon = match &space.position {
            Tri::Present(pos) => Some((
                fit(pos.lat_deg / LAT_STEP, i32_range.clone(), "/space/position/lat_deg")?,
                fit(pos.lon_deg / LON_STEP, i32_range, "/space/position/lon_deg")?,
            )),
            Tri::Unknown => Some((i64::from(i32::MIN), i64::from(i32::MIN))),
            Tri::Absent => None,
        };
        if let Some((lat, lon)) = latlon {
            items.push((LAT, (lat as i32).to_be_bytes().to_vec()));
            items.push((LON, (lon as i32).to_be_bytes().to_vec()));
        }
        match &space.altitude {
            Tri::Present(a) => {
                let tag = match &a.reference {
                    Tri::Present(r) if r == "HAE" => HAE,
                    Tri::Present(r) if r == "MSL" => MSL,
                    _ => return Err(err(ReasonCode::NotAllowedValue, "/space/altitude", "ST 0601 carries HAE or MSL")),
                };
                let raw = fit((a.value_m - ALT_MIN) / ALT_STEP, 0..=65_535, "/space/altitude/value_m")?;
                items.push((tag, (raw as u16).to_be_bytes().to_vec()));
            }
            // Carried beside an HAE altitude: with that one taken out, a reader would take this one.
            Tri::Absent if items.iter().any(|&(t, _)| t == MSL) => {
                return Err(err(
                    ReasonCode::NotAllowedValue,
                    "/space/altitude",
                    "absent, but the MSL altitude carried in /15 would be read in its place",
                ));
            }
            Tri::Absent => {}
            Tri::Unknown => {
                return Err(err(ReasonCode::NotAllowedValue, "/space/altitude", "ST 0601 has no unknown altitude"));
            }
        }
        let velocity = match (&space.speed_mps, &space.course) {
            (Tri::Unknown, Tri::Unknown) => Some((i64::from(i16::MIN), i64::from(i16::MIN))),
            (Tri::Absent, Tri::Absent) => None,
            (speed, course) => {
                let speed = match speed {
                    Tri::Present(s) => Some(*s),
                    _ => None,
                };
                let course = match course {
                    Tri::Present(c) if c.reference == Tri::Present("true".into()) => Some(c.value_deg),
                    Tri::Absent => None,
                    _ => {
                        return Err(err(
                            ReasonCode::NotAllowedValue,
                            "/space/course",
                            "the velocities give a true course",
                        ));
                    }
                };
                // Rebuilt from speed and course: the steps are fine enough that a decoded pair
                // comes back exactly.
                let (e, n) = velocity::components(None, speed, course, VEL_STEP).ok().flatten().ok_or_else(|| {
                    err(
                        ReasonCode::MissingRequired,
                        "/space",
                        "the velocities need a speed and a true course, or a speed of 0",
                    )
                })?;
                let range = -i64::from(i16::MAX)..=i64::from(i16::MAX);
                for (v, p) in [(e, "/space/speed_mps"), (n, "/space/speed_mps")] {
                    if !range.contains(&v) {
                        return Err(err(ReasonCode::OutOfRange, p, "past 327 m/s"));
                    }
                }
                Some((n, e))
            }
        };
        if let Some((n, e)) = velocity {
            items.push((NORTH, (n as i16).to_be_bytes().to_vec()));
            items.push((EAST, (e as i16).to_be_bytes().to_vec()));
        }
        // ST 0601 puts the time stamp first and the checksum last; the rest go in tag order.
        items.sort_by_key(|&(t, _)| (t != TIME, t));
        if let Some(w) = items.windows(2).find(|w| w[0].0 == w[1].0) {
            return Err(err(ReasonCode::Duplicate, &format!("/{}", w[0].0), "one item per tag"));
        }
        if items.iter().any(|&(t, _)| t == CHECKSUM) {
            return Err(err(ReasonCode::NotAllowedValue, "/1", "the checksum is rebuilt, never carried"));
        }
        let mut body = Vec::new();
        for (tag, v) in &items {
            put_oid(&mut body, *tag);
            put_len(&mut body, v.len());
            body.extend(v);
        }
        let mut out = KEY.to_vec();
        put_len(&mut out, body.len() + 4);
        out.extend(body);
        out.extend([CHECKSUM as u8, 2]);
        out.extend(checksum(&out).to_be_bytes());
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let p = parse(src)?;
        let mut out = vec![("/key".to_owned(), hex(&KEY)), ("/length".to_owned(), p.length.to_string())];
        for &(tag, v) in &p.items {
            let fixed = FIXED.contains(&(tag, v.len()));
            let text = match tag {
                MISSION | TAIL => String::from_utf8_lossy(v).into_owned(),
                TIME | MSL | HAE if fixed => int(v, false).to_string(),
                LAT | LON | NORTH | EAST if fixed => int(v, true).to_string(),
                _ => hex(v),
            };
            out.push((format!("/{tag}"), text));
        }
        out.push(("/1".to_owned(), p.checksum.to_string()));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ber_tags_and_lengths_round_trip() {
        for tag in [1, 127, 128, 143, 16_383, 16_384] {
            let mut out = Vec::new();
            put_oid(&mut out, tag);
            assert_eq!(ber_oid(&out, 0), Some((tag, out.len())), "{tag}");
        }
        for n in [0, 127, 128, 210, 255, 256, 70_000] {
            let mut out = Vec::new();
            put_len(&mut out, n);
            assert_eq!(ber_len(&out, 0), Some((n, out.len())), "{n}");
        }
        let mut out = Vec::new();
        put_oid(&mut out, 143);
        assert_eq!(out, [0x81, 0x0F]);
    }
}
