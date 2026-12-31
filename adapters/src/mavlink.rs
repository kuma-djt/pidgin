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
//! The checksum of every message in MAVLink's `all` set is checked, mapped or not, so
//! [`is_unmapped_message`] can tell a sound frame Pidgin does not translate from a corrupt one.
//!
//! GLOBAL_POSITION_INT stamps its position with the sender's boot clock (`time_boot_ms`), not
//! a time of day. SYSTEM_TIME (#2) pairs the two: a UTC time and the boot clock's reading at
//! that moment. The transport reads each frame into [`Clocks`] before decoding it, so a
//! position's observation time is that pairing carried forward along the same sender's boot
//! clock. A SYSTEM_TIME frame is still quarantined as unmapped: it is a clock, not a record.
//!
//! The payload is little-endian, fields in wire order (largest type first). MAVLink 2 drops
//! trailing zero bytes from the payload; they read as zero. The checksum is CRC-16/MCRF4XX over
//! the frame after the magic byte, then the message's CRC_EXTRA byte (104 for #33).

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::mavlink_messages::MESSAGES;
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
    PublicSpec {
        title: "MAVLink common message set, SYSTEM_TIME (#2)",
        url: "https://mavlink.io/en/messages/common.html#SYSTEM_TIME",
    },
    PublicSpec {
        title: "ArduPilot Copter-4.6.3, GCS_MAVLINK::send_system_time: UTC from the RTC (0 when it has none) and millis() since boot",
        url: "https://github.com/ArduPilot/ardupilot/blob/Copter-4.6.3/libraries/GCS_MAVLink/GCS_Common.cpp#L2049-L2063",
    },
];

const STX_V1: u8 = 0xFE;
const STX_V2: u8 = 0xFD;
/// MAVLink 2 incompat_flags bit 0: the frame is signed.
const SIGNED: u8 = 0x01;
/// degE7: 1e7 per degree.
const PER_DEG: f64 = 1e7;
const LAT_MAX: i64 = 900_000_000;
const LON_MAX: i64 = 1_800_000_000;
/// vx and vy are cm/s.
const VEL_STEP_MPS: f64 = 0.01;
const HDG_UNKNOWN: i64 = 65_535;

/// One message this adapter reads: its ID, and its payload in wire order as (name, bytes, signed).
struct Message {
    id: u32,
    payload: &'static [(&'static str, usize, bool)],
}

impl Message {
    fn len(&self) -> usize {
        self.payload.iter().map(|&(_, size, _)| size).sum()
    }
}

const GLOBAL_POSITION_INT: Message = Message {
    id: 33,
    payload: &[
        ("time_boot_ms", 4, false),
        ("lat", 4, true),
        ("lon", 4, true),
        ("alt", 4, true),
        ("relative_alt", 4, true),
        ("vx", 2, true),
        ("vy", 2, true),
        ("vz", 2, true),
        ("hdg", 2, false),
    ],
};
const GLOBAL_POSITION_INT_CRC_EXTRA: u8 = 104;
/// The largest payload read here: GLOBAL_POSITION_INT's.
const PAYLOAD_LEN: usize = 28;

/// SYSTEM_TIME: microseconds since the Unix epoch (0 when the sender has no clock), and the
/// sender's boot clock at the same moment.
const SYSTEM_TIME: Message = Message { id: 2, payload: &[("time_unix_usec", 8, false), ("time_boot_ms", 4, false)] };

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
        specials: &[
            special(
                "2",
                Means::Rejected,
                "SYSTEM_TIME: read as the sender's clock before decoding (Clocks), never a record",
            ),
            special("other", Means::Rejected, "not mapped by this adapter; the message ID is named"),
        ],
    },
    FieldRule {
        pointer: "/payload/time_boot_ms",
        target: Target::Passthrough,
        meaning: "Milliseconds since the sender booted: the time of the position on the sender's boot clock. ArduPilot sends the time it sends the message",
        specials: &[],
    },
    FieldRule {
        pointer: "/payload/derived_observed_at",
        target: Target::Primitive("time.observed_at"),
        meaning: "Not a source field: time_boot_ms as a UTC time, from the latest SYSTEM_TIME (#2) earlier in the feed from the same system and component: its time_unix_usec plus (time_boot_ms - its time_boot_ms) ms, to the microsecond",
        specials: &[
            special("no SYSTEM_TIME yet", Means::Unknown, "nothing ties the boot clock to a time of day"),
            special(
                "time_unix_usec 0",
                Means::Unknown,
                "the sender has no clock yet (ArduPilot sends 0 before GPS or a ground station sets it); an earlier pairing is dropped",
            ),
            special(
                "before the SYSTEM_TIME",
                Means::Unknown,
                "time_boot_ms is less than the SYSTEM_TIME's: the sender rebooted, or frames arrived out of order. Never dated backwards",
            ),
        ],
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
        meaning: "CRC-16/MCRF4XX of the frame after the magic byte, then CRC_EXTRA (104 for #33, 137 for #2)",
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
    msg: &'static Message,
    payload: [u8; PAYLOAD_LEN],
    crc: u16,
}

impl Frame {
    /// Payload fields in wire order. An unsigned 8-byte field past i64::MAX reads negative.
    fn values(&self) -> Vec<(&'static str, i64)> {
        let mut at = 0;
        self.msg
            .payload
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

/// The frame checksum: the bytes after the magic byte, then the message's CRC_EXTRA.
fn crc(bytes: &[u8], crc_extra: u8) -> u16 {
    mcrf4xx(bytes.iter().chain([&crc_extra]))
}

/// The message ID of one unsigned frame, whole, its checksum right: any message in [`MESSAGES`].
/// The checksum of any other cannot be computed, so it is refused.
fn frame_msgid(src: &[u8]) -> Result<u32, Vec<Reason>> {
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
    if v2 && src[2] != 0 {
        let detail = if src[2] & SIGNED != 0 {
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
    let msgid = if v2 { u32::from_le_bytes([src[7], src[8], src[9], 0]) } else { u32::from(src[5]) };
    let Ok(at) = MESSAGES.binary_search_by_key(&msgid, |m| m.0) else {
        let detail =
            format!("message {msgid} is not in the MAVLink set this build knows: its checksum cannot be checked");
        return one(ReasonCode::NotAllowedValue, "/msgid", detail);
    };
    let (_, crc_extra, base_len) = MESSAGES[at];
    // MAVLink 2 drops trailing zeros, and a sender with a newer definition of the message adds
    // extension fields at the end, which CRC_EXTRA leaves out. MAVLink 1 does neither.
    if len == 0 || (!v2 && len != usize::from(base_len)) {
        return one(ReasonCode::BadFormat, "/len", format!("message {msgid} does not fit {len} payload bytes"));
    }
    let sent = u16::from_le_bytes([src[header + len], src[header + len + 1]]);
    let want = crc(&src[1..header + len], crc_extra);
    if sent != want {
        return one(ReasonCode::BadFormat, "/crc", format!("checksum {sent:#06x}, the frame gives {want:#06x}"));
    }
    Ok(msgid)
}

/// Whether `src` is one whole, unsigned frame with its checksum right, of a message this adapter
/// does not map: sound, but no record. Its field values are not checked.
pub fn is_unmapped_message(src: &[u8]) -> bool {
    frame_msgid(src).is_ok_and(|id| id != GLOBAL_POSITION_INT.id)
}

/// One sound frame of `msg`.
fn parse(src: &[u8], msg: &'static Message) -> Result<Frame, Vec<Reason>> {
    let msgid = frame_msgid(src)?;
    if msgid != msg.id {
        let clock = if msgid == SYSTEM_TIME.id { " (SYSTEM_TIME is read as the sender's clock)" } else { "" };
        let detail = format!("message {msgid} is not mapped{clock}; this adapter reads GLOBAL_POSITION_INT (33)");
        return Err(vec![reason(ReasonCode::NotAllowedValue, "/msgid", detail)]);
    }
    // MAVLink 1: magic, len, seq, sysid, compid, msgid. MAVLink 2: magic, len, incompat_flags,
    // compat_flags, seq, sysid, compid, msgid in three bytes.
    let v2 = src[0] == STX_V2;
    let (header, at) = if v2 { (10, 4) } else { (6, 2) };
    let len = usize::from(src[1]);
    if len > msg.len() {
        let detail = format!("message {msgid} does not fit {len} payload bytes");
        return Err(vec![reason(ReasonCode::BadFormat, "/len", detail)]);
    }
    let mut payload = [0u8; PAYLOAD_LEN];
    payload[..len].copy_from_slice(&src[header..header + len]);
    Ok(Frame {
        magic: src[0],
        len,
        flags: v2.then(|| (src[2], src[3])),
        seq: src[at],
        sysid: src[at + 1],
        compid: src[at + 2],
        msg,
        payload,
        crc: u16::from_le_bytes([src[header + len], src[header + len + 1]]),
    })
}

/// Each sender's latest SYSTEM_TIME, by (system ID, component ID): its boot clock in ms and the
/// UTC time it gave for that reading, in µs since the epoch. Every component has a boot clock of
/// its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clocks(BTreeMap<(u8, u8), (i64, u64)>);

impl Clocks {
    /// Read one source unit, in feed order. A whole, unsigned SYSTEM_TIME frame becomes its
    /// sender's clock, or drops it when its time is 0; anything else leaves the clocks alone.
    pub fn read(&mut self, unit: &[u8]) {
        let Ok(f) = parse(unit, &SYSTEM_TIME) else { return };
        let key = (f.sysid, f.compid);
        match u64::try_from(f.get("time_unix_usec")) {
            Ok(us) if us != 0 => self.0.insert(key, (f.get("time_boot_ms"), us)),
            _ => self.0.remove(&key),
        };
    }

    /// `boot_ms` on the sender's boot clock as a UTC time: unknown with no clock, or before it.
    fn utc(&self, sysid: u8, compid: u8, boot_ms: i64) -> Tri<Instant> {
        let us = self.0.get(&(sysid, compid)).and_then(|&(at_ms, at_us)| {
            let ms = u64::try_from(boot_ms - at_ms).ok()?;
            at_us.checked_add(ms * 1000)
        });
        us.and_then(|us| Instant::new(us / 1_000_000, (us % 1_000_000) as u32 * 1000))
            .map_or(Tri::Unknown, Tri::Present)
    }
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
        let f = parse(src, &GLOBAL_POSITION_INT)?;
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
            observed_at: ctx.mavlink_clocks.utc(f.sysid, f.compid, f.get("time_boot_ms")),
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(space),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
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
        let sysid: u8 = build::native_id(env, self.id())
            .map_err(|r| vec![r])?
            .parse()
            .map_err(|_| err(ReasonCode::BadFormat, "/identity/crosswalk", "a system ID is 0 to 255"))?;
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
        for &(name, size, signed) in GLOBAL_POSITION_INT.payload {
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
                vec![STX_V1, PAYLOAD_LEN as u8, byte("/seq")?, sysid, byte("/compid")?, GLOBAL_POSITION_INT.id as u8]
            }
            STX_V2 => {
                // MAVLink 2 drops trailing zero bytes, keeping at least one.
                let keep = payload.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
                payload.truncate(keep);
                let [m0, m1, m2, _] = GLOBAL_POSITION_INT.id.to_le_bytes();
                vec![STX_V2, keep as u8, 0, byte("/compat_flags")?, byte("/seq")?, sysid, byte("/compid")?, m0, m1, m2]
            }
            _ => return Err(err(ReasonCode::NotAllowedValue, "/magic", "254 for MAVLink 1 or 253 for MAVLink 2")),
        };
        out.extend(payload);
        out.extend(crc(&out[1..], GLOBAL_POSITION_INT_CRC_EXTRA).to_le_bytes());
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let f = parse(src, &GLOBAL_POSITION_INT)?;
        let mut out = vec![("/magic".to_owned(), f.magic.to_string()), ("/len".to_owned(), f.len.to_string())];
        if let Some((incompat, compat)) = f.flags {
            out.push(("/incompat_flags".to_owned(), incompat.to_string()));
            out.push(("/compat_flags".to_owned(), compat.to_string()));
        }
        for (p, v) in [("/seq", f.seq), ("/sysid", f.sysid), ("/compid", f.compid)] {
            out.push((p.to_owned(), v.to_string()));
        }
        out.push(("/msgid".to_owned(), f.msg.id.to_string()));
        out.extend(f.values().into_iter().map(|(n, v)| (format!("/payload/{n}"), v.to_string())));
        out.push(("/crc".to_owned(), f.crc.to_string()));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed_at(name: &str, clocks: &Clocks) -> Value {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/adapters");
        let mut ctx = Context::from_json(&std::fs::read(format!("{dir}/context.json")).unwrap()).unwrap();
        ctx.mavlink_clocks = clocks.clone();
        let src = std::fs::read(format!("{dir}/mavlink/in/{name}.bin")).unwrap();
        let [Decoded::Envelope(v)] = &Mavlink.decode(&src, &ctx).unwrap()[..] else { panic!("one envelope") };
        v["time"]["observed_at"].clone()
    }

    fn read(clocks: &mut Clocks, name: &str) {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixtures/adapters/mavlink/in");
        clocks.read(&std::fs::read(format!("{dir}/{name}.bin")).unwrap());
    }

    /// pymavlink's SYSTEM_TIME (ci/mavlink/fixtures.py): 2026-12-19T00:00:00.123456Z, which is
    /// 1797638400 s after the epoch (20806 days), when the boot clock read 119000 ms. A position
    /// from the same system and component at 120000 ms was observed 1 s later, worked by hand.
    #[test]
    fn a_position_is_dated_by_its_senders_latest_system_time() {
        let unknown = serde_json::json!({"$unknown": true});
        let mut clocks = Clocks::default();
        assert_eq!(observed_at("v2-climbing-north-east", &clocks), unknown, "no SYSTEM_TIME yet");
        for other in ["heartbeat-not-mapped", "bad-checksum", "signed", "v2-climbing-north-east"] {
            read(&mut clocks, other);
        }
        assert_eq!(clocks, Clocks::default(), "only a whole SYSTEM_TIME frame sets a clock");
        read(&mut clocks, "system-time");
        let at = serde_json::json!({"s": 1_797_638_401_u64, "ns": 123_456_000});
        assert_eq!(observed_at("v2-climbing-north-east", &clocks), at);
        assert_eq!(observed_at("v2-hover-truncated", &clocks), at, "MAVLink 2 with its trailing zeros dropped");
        assert_eq!(observed_at("v2-heading-unknown", &clocks), unknown, "system 42, component 191: another clock");
        assert_eq!(observed_at("v1-heading-west", &clocks), unknown, "system 2 has sent no SYSTEM_TIME");
        assert_eq!(observed_at("v2-no-position-yet", &clocks), unknown, "1500 ms is before the SYSTEM_TIME: a reboot");
    }

    /// A time of 0 (ArduPilot before GPS time) drops the sender's clock instead of dating its
    /// positions to 1970.
    #[test]
    fn a_system_time_of_zero_drops_the_senders_clock() {
        let mut clocks = Clocks::default();
        clocks.0.insert((2, 1), (0, 1_797_638_400_000_000));
        assert_ne!(observed_at("v1-heading-west", &clocks), serde_json::json!({"$unknown": true}));
        read(&mut clocks, "system-time-no-clock");
        assert_eq!(clocks, Clocks::default());
        assert_eq!(observed_at("v1-heading-west", &clocks), serde_json::json!({"$unknown": true}));
    }

    /// The check value for CRC-16/MCRF4XX in the CRC catalogue: "123456789" gives 0x6F91.
    #[test]
    fn crc_is_mcrf4xx() {
        assert_eq!(mcrf4xx(b"123456789"), 0x6F91);
    }
}
