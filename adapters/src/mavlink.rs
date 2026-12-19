//! MAVLink, the protocol most small drones and their ground stations speak: one
//! GLOBAL_POSITION_INT message (#33, the fused position estimate) in a MAVLink 1 or MAVLink 2
//! frame, as the public MAVLink serialization guide and common message set define them.
//!
//! One source unit is one frame: the magic byte, the header, the payload and the checksum,
//! nothing before or after. Splitting a byte stream into frames is the transport's job. A
//! frame with any other message is quarantined with its message ID named, so a stream fed in
//! frame by frame accounts for every frame. A signed MAVLink 2 frame is quarantined too: the
//! signature can be neither checked nor rebuilt without the link's key.
//!
//! The payload is little-endian, fields in wire order (largest type first). MAVLink 2 drops
//! trailing zero bytes from the payload; they read as zero. The checksum is CRC-16/MCRF4XX over
//! the frame after the magic byte, then the message's CRC_EXTRA byte (104 for #33).

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec, velocity};

pub struct Mavlink;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "MAVLink Developer Guide, Serialization (packet format, CRC, payload truncation)",
        url: "https://mavlink.io/en/guide/serialization.html",
    },
    PublicSpec {
        title: "MAVLink common message set, GLOBAL_POSITION_INT (#33)",
        url: "https://mavlink.io/en/messages/common.html#GLOBAL_POSITION_INT",
    },
    PublicSpec {
        title: "ArduPilot Copter-4.6.3, GCS_MAVLINK::send_global_position_int: sends the last location, all zeros before the first fix",
        url: "https://github.com/ArduPilot/ardupilot/blob/Copter-4.6.3/libraries/GCS_MAVLink/GCS_Common.cpp#L5866-L5889",
    },
];

const STX_V1: u8 = 0xFE;
const STX_V2: u8 = 0xFD;
const GLOBAL_POSITION_INT: u32 = 33;
const CRC_EXTRA: u8 = 104;
/// MAVLink 2 incompat_flags bit 0: the frame is signed.
const SIGNED: u8 = 0x01;
/// degE7: 1e7 per degree.
const PER_DEG: f64 = 1e7;
const LAT_MAX: i64 = 900_000_000;
const LON_MAX: i64 = 1_800_000_000;
/// vx and vy are cm/s.
const VEL_STEP_MPS: f64 = 0.01;
const HDG_UNKNOWN: i64 = 65_535;

/// The payload in wire order: (name, bytes, signed).
const PAYLOAD: &[(&str, usize, bool)] = &[
    ("time_boot_ms", 4, false),
    ("lat", 4, true),
    ("lon", 4, true),
    ("alt", 4, true),
    ("relative_alt", 4, true),
    ("vx", 2, true),
    ("vy", 2, true),
    ("vz", 2, true),
    ("hdg", 2, false),
];
const PAYLOAD_LEN: usize = 28;

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/magic",
        target: Target::Passthrough,
        meaning: "Start of frame: 254 (0xFE) for MAVLink 1, 253 (0xFD) for MAVLink 2",
        specials: &[special("any other", Means::Rejected, "not a MAVLink frame")],
    },
    FieldRule {
        pointer: "/len",
        target: Target::Framing,
        meaning: "Payload length in bytes: 28 in MAVLink 1; 1 to 28 in MAVLink 2, which drops trailing zero bytes",
        specials: &[special("other", Means::Rejected, "the frame cannot be read")],
    },
    FieldRule {
        pointer: "/incompat_flags",
        target: Target::Framing,
        meaning: "MAVLink 2 only: flags a reader must understand. Bit 0 is MAVLINK_IFLAG_SIGNED",
        specials: &[special(
            "nonzero",
            Means::Rejected,
            "a signed frame's signature can be neither checked nor rebuilt without the link key; other bits are undefined",
        )],
    },
    FieldRule {
        pointer: "/compat_flags",
        target: Target::Passthrough,
        meaning: "MAVLink 2 only: flags a reader may ignore",
        specials: &[special("missing", Means::Absent, "MAVLink 1 frame")],
    },
    FieldRule {
        pointer: "/seq",
        target: Target::Passthrough,
        meaning: "Packet sequence number, 0 to 255, per sender",
        specials: &[],
    },
    FieldRule {
        pointer: "/sysid",
        target: Target::Primitive("identity.native_id"),
        meaning: "System ID of the sender: one vehicle. identity.entity_id is mavlink:<sysid>",
        specials: &[],
    },
    FieldRule {
        pointer: "/compid",
        target: Target::Passthrough,
        meaning: "Component ID of the sender within the vehicle (1 is the autopilot)",
        specials: &[],
    },
    FieldRule {
        pointer: "/msgid",
        target: Target::Framing,
        meaning: "Message ID: 33, GLOBAL_POSITION_INT",
        specials: &[special("other", Means::Rejected, "not mapped by this adapter; the message ID is named")],
    },
    FieldRule {
        pointer: "/payload/time_boot_ms",
        target: Target::Passthrough,
        meaning: "Milliseconds since the sender booted. Not a time of day, so time.observed_at is unknown",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/lat",
        target: Target::Primitive("space.position"),
        meaning: "Latitude, degE7 (1e-7 degree), WGS 84",
        specials: &[
            special(
                "0 with lon 0",
                Means::Unknown,
                "MAVLink defines no unknown value; ArduPilot sends its last location, all zeros, before its first fix. space.position is unknown, never a point at 0, 0",
            ),
            special("beyond 900000000", Means::Rejected, "not a latitude"),
        ],
    },
    FieldRule {
        pointer: "/payload/lon",
        target: Target::Primitive("space.position"),
        meaning: "Longitude, degE7 (1e-7 degree), WGS 84",
        specials: &[special("beyond 1800000000", Means::Rejected, "not a longitude")],
    },
    FieldRule {
        pointer: "/payload/alt",
        target: Target::Primitive("space.altitude"),
        meaning: "Altitude above mean sea level, mm. The reference is MSL, never assumed to be HAE",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/relative_alt",
        target: Target::Passthrough,
        meaning: "Altitude above the vehicle's home position, mm",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/vx",
        target: Target::Passthrough,
        meaning: "Ground speed towards north, cm/s. With vy, the source of truth for space.speed and space.course, which are derived from them",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/vy",
        target: Target::Passthrough,
        meaning: "Ground speed towards east, cm/s",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/derived_speed",
        target: Target::Primitive("space.speed"),
        meaning: "Not a source field: speed derived from vx and vy as 0.01 * sqrt(vx^2 + vy^2) m/s. Not exactly invertible: the encoder keeps the source's vx and vy when speed and course agree with them, and otherwise rebuilds each from speed and course to the nearest cm/s",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/derived_course",
        target: Target::Primitive("space.course"),
        meaning: "Not a source field: course over ground derived as the bearing of (vy east, vx north), degrees from true north",
        specials: &[special("0,0", Means::Absent, "vx and vy both zero: no direction of motion, so course is omitted")],
    },
    FieldRule {
        pointer: "/payload/vz",
        target: Target::Passthrough,
        meaning: "Ground speed downwards, cm/s",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/hdg",
        target: Target::Passthrough,
        meaning: "Vehicle heading (yaw), cdeg, 0 to 35999. Where the nose points, not the course over ground",
        specials: &[
            special("65535", Means::Value, "UINT16_MAX: heading unknown. Carried as is, never read as a heading"),
            special("36000 to 65534", Means::Rejected, "not a heading"),
        ],
    },
    FieldRule {
        pointer: "/crc",
        target: Target::Framing,
        meaning: "CRC-16/MCRF4XX of the frame after the magic byte, then CRC_EXTRA 104",
        specials: &[special("mismatch", Means::Rejected, "the frame is corrupt")],
    },
];

/// One frame, payload zero-extended to its full length.
struct Frame {
    magic: u8,
    len: usize,
    /// MAVLink 2 only: (incompat_flags, compat_flags).
    flags: Option<(u8, u8)>,
    seq: u8,
    sysid: u8,
    compid: u8,
    msgid: u32,
    payload: [u8; PAYLOAD_LEN],
    crc: u16,
}

impl Frame {
    /// Payload fields in wire order.
    fn values(&self) -> Vec<(&'static str, i64)> {
        let mut at = 0;
        PAYLOAD
            .iter()
            .map(|&(name, size, signed)| {
                let mut b = [0u8; 8];
                b[..size].copy_from_slice(&self.payload[at..at + size]);
                at += size;
                let u = u64::from_le_bytes(b);
                let shift = 64 - 8 * size as u32;
                let v = if signed { ((u << shift) as i64) >> shift } else { u as i64 };
                (name, v)
            })
            .collect()
    }

    fn get(&self, name: &str) -> i64 {
        self.values().into_iter().find(|(n, _)| *n == name).map_or(0, |(_, v)| v)
    }
}

/// CRC-16/MCRF4XX, seeded 0xFFFF: MAVLink's `crc_accumulate`.
fn mcrf4xx<'a>(bytes: impl IntoIterator<Item = &'a u8>) -> u16 {
    bytes.into_iter().fold(0xFFFF, |crc: u16, &b| {
        let t = b ^ crc as u8;
        let t = t ^ (t << 4);
        (crc >> 8) ^ (u16::from(t) << 8) ^ (u16::from(t) << 3) ^ (u16::from(t) >> 4)
    })
}

/// The frame checksum: the bytes after the magic byte, then CRC_EXTRA.
fn crc(bytes: &[u8]) -> u16 {
    mcrf4xx(bytes.iter().chain([&CRC_EXTRA]))
}

fn parse(src: &[u8]) -> Result<Frame, Vec<Reason>> {
    let one = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
    let header = match src.first() {
        Some(&STX_V1) => 6,
        Some(&STX_V2) => 10,
        _ => return one(ReasonCode::BadFormat, "/magic", "not a MAVLink 1 or MAVLink 2 frame".into()),
    };
    if src.len() < header + 2 {
        return one(ReasonCode::BadFormat, "/len", format!("{} bytes is shorter than a frame header", src.len()));
    }
    let v2 = header == 10;
    let len = usize::from(src[1]);
    let flags = v2.then(|| (src[2], src[3]));
    if let Some((incompat, _)) = flags
        && incompat != 0
    {
        let detail = if incompat & SIGNED != 0 {
            "a signed frame: its signature can be neither checked nor rebuilt without the link key"
        } else {
            "an incompat flag this adapter does not know"
        };
        return one(ReasonCode::NotAllowedValue, "/incompat_flags", detail.into());
    }
    if src.len() != header + len + 2 {
        return one(
            ReasonCode::BadFormat,
            "/len",
            format!("the frame is {} bytes, the unit {}", header + len + 2, src.len()),
        );
    }
    // MAVLink 1: magic, len, seq, sysid, compid, msgid. MAVLink 2: magic, len, incompat_flags,
    // compat_flags, seq, sysid, compid, msgid in three bytes.
    let at = if v2 { 4 } else { 2 };
    let (seq, sysid, compid) = (src[at], src[at + 1], src[at + 2]);
    let msgid = if v2 { u32::from_le_bytes([src[7], src[8], src[9], 0]) } else { u32::from(src[5]) };
    if msgid != GLOBAL_POSITION_INT {
        return one(
            ReasonCode::NotAllowedValue,
            "/msgid",
            format!("message {msgid} is not mapped; this adapter reads GLOBAL_POSITION_INT (33)"),
        );
    }
    let short_ok = v2 && len >= 1;
    if len > PAYLOAD_LEN || (len < PAYLOAD_LEN && !short_ok) {
        return one(ReasonCode::BadFormat, "/len", format!("GLOBAL_POSITION_INT does not fit {len} payload bytes"));
    }
    let sent = u16::from_le_bytes([src[header + len], src[header + len + 1]]);
    let want = crc(&src[1..header + len]);
    if sent != want {
        return one(ReasonCode::BadFormat, "/crc", format!("checksum {sent:#06x}, the frame gives {want:#06x}"));
    }
    let mut payload = [0u8; PAYLOAD_LEN];
    payload[..len].copy_from_slice(&src[header..header + len]);
    Ok(Frame { magic: src[0], len, flags, seq, sysid, compid, msgid, payload, crc: sent })
}

impl Adapter for Mavlink {
    fn id(&self) -> &'static str {
        "mavlink"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/mavlink.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let f = parse(src)?;
        let mut reasons = Vec::new();
        let (lat, lon, hdg) = (f.get("lat"), f.get("lon"), f.get("hdg"));
        if lat.abs() > LAT_MAX {
            reasons.push(reason(ReasonCode::OutOfRange, "/payload/lat", format!("{lat} is beyond 90 degrees")));
        }
        if lon.abs() > LON_MAX {
            reasons.push(reason(ReasonCode::OutOfRange, "/payload/lon", format!("{lon} is beyond 180 degrees")));
        }
        if hdg >= 36_000 && hdg != HDG_UNKNOWN {
            reasons.push(reason(ReasonCode::OutOfRange, "/payload/hdg", format!("{hdg} is not a heading")));
        }
        if !reasons.is_empty() {
            return Err(reasons);
        }
        let mapped = ["lat", "lon", "alt"];
        let mut ext: BTreeMap<String, Value> = f
            .values()
            .into_iter()
            .filter(|(n, _)| !mapped.contains(n))
            .map(|(n, v)| (format!("/payload/{n}"), Value::from(v)))
            .collect();
        ext.insert("/magic".into(), Value::from(f.magic));
        ext.insert("/seq".into(), Value::from(f.seq));
        ext.insert("/compid".into(), Value::from(f.compid));
        if let Some((_, compat)) = f.flags {
            ext.insert("/compat_flags".into(), Value::from(compat));
        }
        let (speed, course) = velocity::speed_course(f.get("vy"), f.get("vx"), VEL_STEP_MPS);
        let space = Space {
            datum: Tri::Present("WGS84".into()),
            position: if (lat, lon) == (0, 0) {
                Tri::Unknown
            } else {
                Tri::Present(Position { lat_deg: lat as f64 / PER_DEG, lon_deg: lon as f64 / PER_DEG })
            },
            altitude: Tri::Present(Altitude {
                value_m: f.get("alt") as f64 / 1000.0,
                reference: Tri::Present("MSL".into()),
            }),
            course: course
                .map_or(Tri::Absent, |c| Tri::Present(Course { value_deg: c, reference: Tri::Present("true".into()) })),
            speed_mps: Tri::Present(speed),
        };
        let rec = Record {
            entity_id: format!("mavlink:{}", f.sysid),
            kind: "track",
            native_id: f.sysid.to_string(),
            observed_at: Tri::Unknown,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(space),
            uncertainty: Tri::Absent,
            originator: Tri::Present(format!("mavlink:{}", f.sysid)),
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a MAVLink frame is one envelope")]);
        };
        let err = |code, p: &str, detail: &str| vec![reason(code, p, detail)];
        let ext = |p: &str| {
            build::ext(env, p)
                .and_then(Value::as_i64)
                .ok_or_else(|| err(ReasonCode::MissingRequired, p, "extension needed to rebuild"))
        };
        let byte = |p: &str| u8::try_from(ext(p)?).map_err(|_| err(ReasonCode::OutOfRange, p, "does not fit one byte"));
        let sysid: u8 = env.identity.crosswalk[0]
            .native_id
            .parse()
            .map_err(|_| err(ReasonCode::BadFormat, "/identity/crosswalk/0/native_id", "a system ID is 0 to 255"))?;
        let Tri::Present(space) = &env.space else {
            return Err(err(ReasonCode::MissingRequired, "/space", "GLOBAL_POSITION_INT carries a position"));
        };
        // An unknown position is written as ArduPilot writes it: 0, 0.
        let (lat, lon) = match &space.position {
            Tri::Present(p) => (p.lat_deg, p.lon_deg),
            Tri::Unknown => (0.0, 0.0),
            Tri::Absent => {
                return Err(err(
                    ReasonCode::MissingRequired,
                    "/space/position",
                    "GLOBAL_POSITION_INT carries a position",
                ));
            }
        };
        let alt = match &space.altitude {
            Tri::Present(a) if a.reference == Tri::Present("MSL".into()) => a.value_m,
            _ => {
                return Err(err(
                    ReasonCode::NotAllowedValue,
                    "/space/altitude",
                    "GLOBAL_POSITION_INT alt is a known MSL altitude",
                ));
            }
        };
        let speed = match space.speed_mps {
            Tri::Present(s) => Some(s),
            Tri::Unknown | Tri::Absent => None,
        };
        let course = match &space.course {
            Tri::Present(c) if c.reference == Tri::Present("true".into()) => Some(c.value_deg),
            Tri::Absent => None,
            _ => return Err(err(ReasonCode::NotAllowedValue, "/space/course", "vx and vy give a true course")),
        };
        let source = (ext("/payload/vy").ok()).zip(ext("/payload/vx").ok());
        let (vy, vx) = velocity::components(source, speed, course, VEL_STEP_MPS).ok().flatten().ok_or_else(|| {
            err(ReasonCode::MissingRequired, "/space", "vx and vy need a speed and a true course, or a speed of 0")
        })?;
        let fit = |v: f64, range: std::ops::RangeInclusive<i64>, p: &str| {
            let raw = v.round() as i64;
            if range.contains(&raw) { Ok(raw) } else { Err(err(ReasonCode::OutOfRange, p, "does not fit its field")) }
        };
        let value = |name: &str| -> Result<i64, Vec<Reason>> {
            match name {
                "lat" => fit(lat * PER_DEG, -LAT_MAX..=LAT_MAX, "/space/position/lat_deg"),
                "lon" => fit(lon * PER_DEG, -LON_MAX..=LON_MAX, "/space/position/lon_deg"),
                "alt" => fit(alt * 1000.0, i32::MIN.into()..=i32::MAX.into(), "/space/altitude/value_m"),
                "vx" => Ok(vx),
                "vy" => Ok(vy),
                other => ext(&format!("/payload/{other}")),
            }
        };
        let mut payload = Vec::with_capacity(PAYLOAD_LEN);
        for &(name, size, signed) in PAYLOAD {
            let v = value(name)?;
            let bits = 8 * size as u32;
            let fits = if signed {
                (-(1i64 << (bits - 1))..1i64 << (bits - 1)).contains(&v)
            } else {
                (0..1i64 << bits).contains(&v)
            };
            if !fits {
                return Err(err(ReasonCode::OutOfRange, &format!("/payload/{name}"), "does not fit its field"));
            }
            payload.extend_from_slice(&v.to_le_bytes()[..size]);
        }
        let mut out = match byte("/magic")? {
            STX_V1 => {
                vec![STX_V1, PAYLOAD_LEN as u8, byte("/seq")?, sysid, byte("/compid")?, GLOBAL_POSITION_INT as u8]
            }
            STX_V2 => {
                // MAVLink 2 drops trailing zero bytes, keeping at least one.
                let keep = payload.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
                payload.truncate(keep);
                let [m0, m1, m2, _] = GLOBAL_POSITION_INT.to_le_bytes();
                vec![STX_V2, keep as u8, 0, byte("/compat_flags")?, byte("/seq")?, sysid, byte("/compid")?, m0, m1, m2]
            }
            _ => return Err(err(ReasonCode::NotAllowedValue, "/magic", "254 for MAVLink 1 or 253 for MAVLink 2")),
        };
        out.extend(payload);
        out.extend(crc(&out[1..]).to_le_bytes());
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let f = parse(src)?;
        let mut out = vec![("/magic".to_owned(), f.magic.to_string()), ("/len".to_owned(), f.len.to_string())];
        if let Some((incompat, compat)) = f.flags {
            out.push(("/incompat_flags".to_owned(), incompat.to_string()));
            out.push(("/compat_flags".to_owned(), compat.to_string()));
        }
        for (p, v) in [("/seq", f.seq), ("/sysid", f.sysid), ("/compid", f.compid)] {
            out.push((p.to_owned(), v.to_string()));
        }
        out.push(("/msgid".to_owned(), f.msgid.to_string()));
        out.extend(f.values().into_iter().map(|(n, v)| (format!("/payload/{n}"), v.to_string())));
        out.push(("/crc".to_owned(), f.crc.to_string()));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check value for CRC-16/MCRF4XX in the CRC catalogue: "123456789" gives 0x6F91.
    #[test]
    fn crc_is_mcrf4xx() {
        assert_eq!(mcrf4xx(b"123456789"), 0x6F91);
    }
}
