//! Drone Remote ID, the broadcast many drones must send (ASTM F3411, ASD-STAN EN 4709-002): one
//! Open Drone ID message pack, the unit Bluetooth 5 Long Range, Wi-Fi Beacon and Wi-Fi NAN carry,
//! as OpenDroneID's reference library defines it.
//!
//! A pack is a header byte (type 0xF, protocol version), the message size (25), the number of
//! messages (1 to 9) and the messages, 25 bytes each, little-endian. The drone's identity is in a
//! Basic ID message, its position in a Location message, so one pack with both is one record:
//! the drone at that moment. Splitting a Wi-Fi or Bluetooth frame down to the pack is the
//! transport's job. A single message on its own (Bluetooth 4 sends them one at a time, so no ID
//! travels with its location) is quarantined, as is a pack with no Location or no usable ID.
//!
//! Authentication, Self ID, System and Operator ID messages ride along as their bytes, so the
//! pack comes back whole; the operator's position in the System message is not read yet.
//!
//! The Location message stamps its position in tenths of a second after the full hour, not a
//! full time. When the transport knows when the pack arrived, the observation time is the one
//! nearest that arrival with that minute and second, so a pack heard up to half an hour after it
//! was sent is dated right; with no arrival time it is unknown.

use std::collections::BTreeMap;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::Value;

use crate::bits::{hex, unhex};
use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Remoteid;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "OpenDroneID core C library, opendroneid.h: message layouts, field units and invalid values (ASTM F3411-22a, ASD-STAN EN 4709-002)",
        url: "https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.h",
    },
    PublicSpec {
        title: "OpenDroneID core C library, opendroneid.c: encoders, decoders and checkPackContent (at most 2 Basic ID, 1 Location, 16 Authentication pages, 1 of each other message)",
        url: "https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.c",
    },
];

const PACK: u8 = 0xF;
const MESSAGE: usize = 25;
const MAX_MESSAGES: usize = 9;
/// 1e7 per degree.
const PER_DEG: f64 = 1e7;
const LAT_MAX: i64 = 900_000_000;
const LON_MAX: i64 = 1_800_000_000;
/// Direction 361: invalid, no value or unknown.
const DIRECTION_UNKNOWN: u32 = 361;
/// Speed 255 m/s (multiplier 1, 255): invalid, no value or unknown.
const SPEED_UNKNOWN: (u8, u8) = (1, 255);
/// Speed steps below and above 63.75 m/s.
const SPEED_LOW: f64 = 0.25;
const SPEED_HIGH: f64 = 0.75;
const SPEED_KNEE: f64 = 255.0 * SPEED_LOW;
/// Timestamp 0xFFFF: unknown; otherwise tenths of a second after the hour, at most 36000.
const TS_UNKNOWN: u16 = 0xFFFF;
const TS_MAX: u16 = 36_000;
const NS_PER_HOUR: u128 = 3_600_000_000_000;

/// Message types in byte 0 bits 4 to 7, and the most of each a pack may hold.
const KINDS: [(&str, usize); 6] =
    [("basic_id", 2), ("location", 1), ("auth", 16), ("self_id", 1), ("system", 1), ("operator_id", 1)];
/// The messages carried as their bytes.
const CARRIED: [&str; 4] = ["auth", "self_id", "system", "operator_id"];
/// Basic ID types that name the drone, and their name in the entity ID.
const ID_TYPES: [(u8, &str); 4] = [(1, "serial"), (2, "caa"), (3, "utm"), (4, "session")];

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/message_type",
        target: Target::Framing,
        meaning: "Byte 0 bits 4-7: 15 (0xF), a message pack",
        specials: &[
            special(
                "0 to 5",
                Means::Rejected,
                "a single message, as Bluetooth 4 sends them: no ID travels with its location",
            ),
            special("6 to 14", Means::Rejected, "not a message type"),
        ],
    },
    FieldRule {
        pointer: "/version",
        target: Target::Passthrough,
        meaning: "Byte 0 bits 0-3: protocol version of the pack (0 ASTM F3411-19, 1 ASD-STAN EN 4709-002, 2 ASTM F3411-22a); a later version is read the same, as OpenDroneID reads it",
        specials: &[],
    },
    FieldRule {
        pointer: "/single_message_size",
        target: Target::Framing,
        meaning: "Bytes per message: 25",
        specials: &[special("other", Means::Rejected, "the messages cannot be read")],
    },
    FieldRule {
        pointer: "/count",
        target: Target::Framing,
        meaning: "Messages in the pack, 1 to 9; the pack is exactly 3 + 25 x count bytes",
        specials: &[special("0, over 9, or not the length", Means::Rejected, "the pack cannot be read")],
    },
    FieldRule {
        pointer: "/messages/*/type",
        target: Target::Framing,
        meaning: "Byte 0 bits 4-7 of the message: 0 Basic ID, 1 Location, 2 Authentication, 3 Self ID, 4 System, 5 Operator ID",
        specials: &[
            special("6 to 15", Means::Rejected, "not a message type, or a pack inside a pack"),
            special(
                "more than allowed",
                Means::Rejected,
                "over 2 Basic ID, 1 Location, 16 Authentication or 1 of any other message, as OpenDroneID refuses",
            ),
        ],
    },
    FieldRule {
        pointer: "/messages/*/version",
        target: Target::Passthrough,
        meaning: "Byte 0 bits 0-3 of the message: its protocol version",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/basic_id/id_type",
        target: Target::Passthrough,
        meaning: "Byte 1 bits 4-7: 0 none, 1 serial number (ANSI/CTA-2063-A), 2 CAA registration ID, 3 UTM-assigned UUID, 4 specific session ID",
        specials: &[special("0, or 5 to 15", Means::Value, "carried, never the drone's identity: none, or reserved")],
    },
    FieldRule {
        pointer: "/messages/*/basic_id/ua_type",
        target: Target::Passthrough,
        meaning: "Byte 1 bits 0-3: aircraft type (0 none, 1 aeroplane, 2 helicopter or multirotor, 3 gyroplane, 4 hybrid lift, ... 15 other)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/basic_id/uas_id",
        target: Target::Primitive("identity.native_id"),
        meaning: "Bytes 2-21: the ID. ID types 1 and 2 are printable ASCII padded with NUL, as text; the others are 20 bytes, as lower-case hex. The first Basic ID of type 1 to 4 with an ID is the drone: identity.entity_id is remoteid:<serial|caa|utm|session>:<ID>. Every Basic ID's ID is carried as it is",
        specials: &[
            special("empty", Means::Value, "all NUL: carried, never the drone's identity"),
            special(
                "not NUL-padded printable ASCII",
                Means::Rejected,
                "ID types 1 and 2 only: not a serial number or registration ID",
            ),
            special("no Basic ID names the drone", Means::Rejected, "the pack has no identity"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/basic_id/reserved",
        target: Target::Passthrough,
        meaning: "Bytes 22-24, reserved, as hex",
        specials: &[special("missing", Means::Absent, "all zero, as the standard sets them")],
    },
    FieldRule {
        pointer: "/messages/*/location/status",
        target: Target::Passthrough,
        meaning: "Byte 1 bits 4-7: 0 undeclared, 1 ground, 2 airborne, 3 emergency, 4 Remote ID system failure",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/reserved",
        target: Target::Passthrough,
        meaning: "Byte 1 bit 3, reserved",
        specials: &[special("missing", Means::Absent, "zero")],
    },
    FieldRule {
        pointer: "/messages/*/location/height_type",
        target: Target::Passthrough,
        meaning: "Byte 1 bit 2: height is 0 above the takeoff point, 1 above the ground",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/ew_direction",
        target: Target::Passthrough,
        meaning: "Byte 1 bit 1: direction adds 180 degrees",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/speed_multiplier",
        target: Target::Passthrough,
        meaning: "Byte 1 bit 0: horizontal speed in steps of 0.25 m/s (0) or 0.75 m/s above 63.75 m/s (1)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/direction",
        target: Target::Passthrough,
        meaning: "Byte 2: course over ground in whole degrees from true north, plus 180 when ew_direction is set. With ew_direction, the source of truth for space.course",
        specials: &[
            special(
                "361",
                Means::Value,
                "181 with ew_direction: invalid, no value or unknown; space.course is unknown",
            ),
            special("360 to 435 but 361", Means::Rejected, "not a direction"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/location/speed_horizontal",
        target: Target::Passthrough,
        meaning: "Byte 3: ground speed, byte x 0.25 m/s, or 63.75 + byte x 0.75 m/s with speed_multiplier. With speed_multiplier, the source of truth for space.speed",
        specials: &[
            special(
                "255 with speed_multiplier",
                Means::Value,
                "255 m/s: invalid, no value or unknown; space.speed is unknown",
            ),
            special("254 with speed_multiplier", Means::Value, "254.25 m/s: that speed or more"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/location/speed_vertical",
        target: Target::Passthrough,
        meaning: "Byte 4, int8: vertical speed in steps of 0.5 m/s, up positive",
        specials: &[special("126", Means::Value, "63 m/s: invalid, no value or unknown. Carried as is")],
    },
    FieldRule {
        pointer: "/messages/*/location/lat",
        target: Target::Primitive("space.position"),
        meaning: "Bytes 5-8, int32: latitude in 1e-7 degree, WGS 84",
        specials: &[
            special(
                "0 with lon 0",
                Means::Unknown,
                "invalid, no value or unknown; space.position is unknown, never a point at 0, 0",
            ),
            special("beyond 900000000", Means::Rejected, "not a latitude"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/location/lon",
        target: Target::Primitive("space.position"),
        meaning: "Bytes 9-12, int32: longitude in 1e-7 degree, WGS 84",
        specials: &[special("beyond 1800000000", Means::Rejected, "not a longitude")],
    },
    FieldRule {
        pointer: "/messages/*/location/altitude_baro",
        target: Target::Passthrough,
        meaning: "Bytes 13-14, uint16: pressure altitude (29.92 inHg), byte value x 0.5 - 1000 m",
        specials: &[special("0", Means::Value, "-1000 m: invalid, no value or unknown. Carried as is")],
    },
    FieldRule {
        pointer: "/messages/*/location/altitude_geo",
        target: Target::Primitive("space.altitude"),
        meaning: "Bytes 15-16, uint16: geodetic altitude above the WGS 84 ellipsoid, value x 0.5 - 1000 m. The reference is HAE",
        specials: &[special("0", Means::Unknown, "-1000 m: invalid, no value or unknown")],
    },
    FieldRule {
        pointer: "/messages/*/location/height",
        target: Target::Passthrough,
        meaning: "Bytes 17-18, uint16: height above the reference height_type names, value x 0.5 - 1000 m",
        specials: &[special("0", Means::Value, "-1000 m: invalid, no value or unknown. Carried as is")],
    },
    FieldRule {
        pointer: "/messages/*/location/horizontal_accuracy",
        target: Target::Passthrough,
        meaning: "Byte 19 bits 0-3: horizontal accuracy class (0 unknown, 1 < 18.52 km ... 12 < 1 m)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/vertical_accuracy",
        target: Target::Passthrough,
        meaning: "Byte 19 bits 4-7: geodetic vertical accuracy class (0 unknown, 1 < 150 m ... 6 < 1 m)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/speed_accuracy",
        target: Target::Passthrough,
        meaning: "Byte 20 bits 0-3: speed accuracy class (0 unknown, 1 < 10 m/s ... 4 < 0.3 m/s)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/baro_accuracy",
        target: Target::Passthrough,
        meaning: "Byte 20 bits 4-7: pressure altitude accuracy class, as vertical_accuracy",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/timestamp",
        target: Target::Passthrough,
        meaning: "Bytes 21-22, uint16: tenths of a second after the full hour (UTC) when the position was measured, 0 to 36000",
        specials: &[
            special("65535", Means::Value, "invalid, no value or unknown; time.observed_at is unknown"),
            special("36001 to 65534", Means::Rejected, "not a time after the hour"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/location/timestamp_accuracy",
        target: Target::Passthrough,
        meaning: "Byte 23 bits 0-3: timestamp accuracy in tenths of a second (0 unknown)",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/location/reserved_2",
        target: Target::Passthrough,
        meaning: "Byte 23 bits 4-7, reserved",
        specials: &[special("missing", Means::Absent, "zero")],
    },
    FieldRule {
        pointer: "/messages/*/location/reserved_3",
        target: Target::Passthrough,
        meaning: "Byte 24, reserved",
        specials: &[special("missing", Means::Absent, "zero")],
    },
    FieldRule {
        pointer: "/derived_course",
        target: Target::Primitive("space.course"),
        meaning: "Not a source field: the Location message's direction, degrees from true north",
        specials: &[special("361", Means::Unknown, "the drone does not say")],
    },
    FieldRule {
        pointer: "/derived_speed",
        target: Target::Primitive("space.speed"),
        meaning: "Not a source field: the Location message's horizontal speed, m/s. The encoder keeps the source's byte and multiplier when they give the same speed, else writes the nearest step",
        specials: &[special("255", Means::Unknown, "the drone does not say")],
    },
    FieldRule {
        pointer: "/derived_observed_at",
        target: Target::Primitive("time.observed_at"),
        meaning: "Not a source field: the timestamp as a UTC time, in the hour that puts it nearest the time the pack was received (time.received_at), to the tenth of a second",
        specials: &[
            special("timestamp 65535", Means::Unknown, "the drone does not say"),
            special("no received time", Means::Unknown, "nothing gives the hour"),
        ],
    },
    FieldRule {
        pointer: "/messages/*/auth",
        target: Target::Passthrough,
        meaning: "Authentication message, bytes 1-24, as hex: one page of a signature or other proof, not checked",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/self_id",
        target: Target::Passthrough,
        meaning: "Self ID message, bytes 1-24, as hex: description type and text",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/system",
        target: Target::Passthrough,
        meaning: "System message, bytes 1-24, as hex: the operator's position, area and class. Not read yet",
        specials: &[],
    },
    FieldRule {
        pointer: "/messages/*/operator_id",
        target: Target::Passthrough,
        meaning: "Operator ID message, bytes 1-24, as hex: the operator's registration",
        specials: &[],
    },
];

/// One Basic ID message.
struct BasicId {
    id_type: u8,
    ua_type: u8,
    uas_id: [u8; 20],
    reserved: [u8; 3],
}

impl BasicId {
    /// The ID as carried: text for ID types 1 and 2, hex for the rest.
    fn id(&self) -> Result<String, Vec<Reason>> {
        if !matches!(self.id_type, 1 | 2) {
            return Ok(hex(&self.uas_id));
        }
        let end = self.uas_id.iter().position(|&b| b == 0).unwrap_or(20);
        let (text, pad) = self.uas_id.split_at(end);
        if pad.iter().any(|&b| b != 0) || !text.iter().all(|b| (0x20..0x7F).contains(b)) {
            return Err(vec![reason(ReasonCode::BadFormat, "basic_id/uas_id", "not NUL-padded printable ASCII")]);
        }
        Ok(String::from_utf8_lossy(text).into_owned())
    }

    /// The ID type's name, if this Basic ID can name the drone: types 1 to 4 with a non-zero ID.
    fn names(&self) -> Option<&'static str> {
        let named = ID_TYPES.iter().find(|(t, _)| *t == self.id_type).filter(|_| self.uas_id != [0; 20]);
        named.map(|(_, name)| *name)
    }
}

/// One Location message, as sent.
struct Location {
    status: u8,
    reserved: u8,
    height_type: u8,
    ew: u8,
    mult: u8,
    direction: u8,
    speed: u8,
    speed_vertical: i8,
    lat: i32,
    lon: i32,
    altitude_baro: u16,
    altitude_geo: u16,
    height: u16,
    accuracy: [u8; 2],
    timestamp: u16,
    ts_byte: u8,
    reserved_3: u8,
}

impl Location {
    /// Every field as sent, in byte order, by its name under `/messages/*/location/`. Reserved
    /// fields are left out at zero, as the standard sets them.
    fn fields(&self) -> Vec<(&'static str, i64)> {
        let all = [
            ("status", i64::from(self.status)),
            ("reserved", self.reserved.into()),
            ("height_type", self.height_type.into()),
            ("ew_direction", self.ew.into()),
            ("speed_multiplier", self.mult.into()),
            ("direction", self.direction.into()),
            ("speed_horizontal", self.speed.into()),
            ("speed_vertical", self.speed_vertical.into()),
            ("lat", self.lat.into()),
            ("lon", self.lon.into()),
            ("altitude_baro", self.altitude_baro.into()),
            ("altitude_geo", self.altitude_geo.into()),
            ("height", self.height.into()),
            ("horizontal_accuracy", (self.accuracy[0] & 0x0F).into()),
            ("vertical_accuracy", (self.accuracy[0] >> 4).into()),
            ("speed_accuracy", (self.accuracy[1] & 0x0F).into()),
            ("baro_accuracy", (self.accuracy[1] >> 4).into()),
            ("timestamp", self.timestamp.into()),
            ("timestamp_accuracy", (self.ts_byte & 0x0F).into()),
            ("reserved_2", (self.ts_byte >> 4).into()),
            ("reserved_3", self.reserved_3.into()),
        ];
        all.into_iter().filter(|(name, v)| !(name.starts_with("reserved") && *v == 0)).collect()
    }
}

enum Body {
    BasicId(BasicId),
    Location(Location),
    /// Any other message: its kind and bytes 1 to 24.
    Carried(&'static str, [u8; 24]),
}

struct Message {
    /// Byte 0 bits 4-7: the message type, an index into `KINDS`.
    kind: usize,
    version: u8,
    body: Body,
}

struct Pack {
    version: u8,
    messages: Vec<Message>,
}

fn u16_at(m: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([m[at], m[at + 1]])
}

fn i32_at(m: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([m[at], m[at + 1], m[at + 2], m[at + 3]])
}

fn parse(src: &[u8]) -> Result<Pack, Vec<Reason>> {
    let fail = |code, path: &str, detail: String| Err(vec![reason(code, path, detail)]);
    let Some(&header) = src.first() else { return fail(ReasonCode::BadFormat, "/message_type", "empty".into()) };
    match header >> 4 {
        PACK => {}
        t @ 0..=5 => {
            return fail(
                ReasonCode::NotAllowedValue,
                "/message_type",
                format!("a single {} message, not a pack: no ID travels with its location", KINDS[usize::from(t)].0),
            );
        }
        t => return fail(ReasonCode::NotAllowedValue, "/message_type", format!("{t} is not a message type")),
    }
    let (Some(&size), Some(&count)) = (src.get(1), src.get(2)) else {
        return fail(ReasonCode::BadFormat, "/count", "the pack ends in its header".into());
    };
    if usize::from(size) != MESSAGE {
        return fail(ReasonCode::BadFormat, "/single_message_size", format!("{size}, not 25"));
    }
    let count = usize::from(count);
    if !(1..=MAX_MESSAGES).contains(&count) || src.len() != 3 + MESSAGE * count {
        return fail(
            ReasonCode::BadFormat,
            "/count",
            format!("{count} messages, {} bytes: a pack is 1 to 9 messages, 3 + 25 bytes each", src.len()),
        );
    }
    let mut seen = [0usize; 6];
    let mut messages = Vec::with_capacity(count);
    for (i, m) in src[3..].chunks_exact(MESSAGE).enumerate() {
        let kind = usize::from(m[0] >> 4);
        let path = format!("/messages/{i}/type");
        let Some(&(name, most)) = KINDS.get(kind) else {
            return fail(ReasonCode::NotAllowedValue, &path, format!("{kind} is not a message type in a pack"));
        };
        seen[kind] += 1;
        if seen[kind] > most {
            return fail(ReasonCode::Duplicate, &path, format!("more than {most} {name} message(s) in one pack"));
        }
        let body = match kind {
            0 => Body::BasicId(BasicId {
                id_type: m[1] >> 4,
                ua_type: m[1] & 0x0F,
                uas_id: m[2..22].try_into().unwrap_or([0; 20]),
                reserved: [m[22], m[23], m[24]],
            }),
            1 => Body::Location(Location {
                status: m[1] >> 4,
                reserved: (m[1] >> 3) & 1,
                height_type: (m[1] >> 2) & 1,
                ew: (m[1] >> 1) & 1,
                mult: m[1] & 1,
                direction: m[2],
                speed: m[3],
                speed_vertical: m[4] as i8,
                lat: i32_at(m, 5),
                lon: i32_at(m, 9),
                altitude_baro: u16_at(m, 13),
                altitude_geo: u16_at(m, 15),
                height: u16_at(m, 17),
                accuracy: [m[19], m[20]],
                timestamp: u16_at(m, 21),
                ts_byte: m[23],
                reserved_3: m[24],
            }),
            _ => Body::Carried(name, m[1..].try_into().unwrap_or([0; 24])),
        };
        messages.push(Message { kind, version: m[0] & 0x0F, body });
    }
    Ok(Pack { version: header & 0x0F, messages })
}

/// Degrees for a direction byte and its east/west flag; `None` when unknown.
fn course(direction: u8, ew: u8) -> Result<Option<f64>, String> {
    match u32::from(direction) + 180 * u32::from(ew) {
        DIRECTION_UNKNOWN => Ok(None),
        d if d >= 360 => Err(format!("{d} is not a direction")),
        d => Ok(Some(f64::from(d))),
    }
}

/// m/s for a speed byte and its multiplier; `None` when unknown.
fn speed(byte: u8, mult: u8) -> Option<f64> {
    match (mult, byte) {
        SPEED_UNKNOWN => None,
        (0, b) => Some(f64::from(b) * SPEED_LOW),
        (_, b) => Some(SPEED_KNEE + f64::from(b) * SPEED_HIGH),
    }
}

/// Metres for an altitude field; `None` at -1000 m (0), unknown.
fn altitude(raw: u16) -> Option<f64> {
    (raw != 0).then(|| f64::from(raw) * 0.5 - 1000.0)
}

/// The time `tenths` after an hour, in the hour that puts it nearest `received`.
fn observed(tenths: u16, received: &Tri<Instant>) -> Tri<Instant> {
    let Tri::Present(r) = received else { return Tri::Unknown };
    if tenths == TS_UNKNOWN {
        return Tri::Unknown;
    }
    let r = r.total_ns();
    let at = r - r % NS_PER_HOUR + u128::from(tenths) * 100_000_000;
    let nearest = [at.checked_sub(NS_PER_HOUR), Some(at), Some(at + NS_PER_HOUR)]
        .into_iter()
        .flatten()
        .min_by_key(|t| t.abs_diff(r))
        .unwrap_or(at);
    Instant::from_total_ns(nearest).map_or(Tri::Unknown, Tri::Present)
}

impl Adapter for Remoteid {
    fn id(&self) -> &'static str {
        "remoteid"
    }
    fn content_type(&self) -> &'static str {
        "application/octet-stream"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/remoteid.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let pack = parse(src)?;
        let mut ext = BTreeMap::from([("/version".to_owned(), Value::from(pack.version))]);
        let mut identity = None;
        let mut location = None;
        for (i, m) in pack.messages.iter().enumerate() {
            let at = |p: &str| format!("/messages/{i}/{p}");
            ext.insert(at("version"), Value::from(m.version));
            match &m.body {
                Body::BasicId(b) => {
                    let id = b.id().map_err(|mut r| {
                        r[0].path = at(&r[0].path);
                        r
                    })?;
                    ext.insert(at("basic_id/id_type"), Value::from(b.id_type));
                    ext.insert(at("basic_id/ua_type"), Value::from(b.ua_type));
                    if b.reserved != [0; 3] {
                        ext.insert(at("basic_id/reserved"), Value::from(hex(&b.reserved)));
                    }
                    if let Some(name) = b.names() {
                        identity.get_or_insert((name, id.clone()));
                    }
                    ext.insert(at("basic_id/uas_id"), Value::from(id));
                }
                Body::Location(l) => {
                    // Position and geodetic altitude are primitives; everything else is carried.
                    for (name, v) in l.fields() {
                        if !matches!(name, "lat" | "lon" | "altitude_geo") {
                            ext.insert(at(&format!("location/{name}")), Value::from(v));
                        }
                    }
                    location = Some((i, l));
                }
                Body::Carried(kind, bytes) => {
                    ext.insert(at(kind), Value::from(hex(bytes)));
                }
            }
        }
        let Some((i, l)) = location else {
            return Err(vec![reason(
                ReasonCode::MissingRequired,
                "/messages",
                "no Location message: nothing to place",
            )]);
        };
        let Some((kind, id)) = identity else {
            return Err(vec![reason(
                ReasonCode::MissingRequired,
                "/messages",
                "no Basic ID of type 1 to 4 with an ID: the drone has no identity",
            )]);
        };
        let at = |p: &str| format!("/messages/{i}/location/{p}");
        let mut reasons = Vec::new();
        if i64::from(l.lat).abs() > LAT_MAX {
            reasons.push(reason(ReasonCode::OutOfRange, &at("lat"), format!("{} is beyond 90 degrees", l.lat)));
        }
        if i64::from(l.lon).abs() > LON_MAX {
            reasons.push(reason(ReasonCode::OutOfRange, &at("lon"), format!("{} is beyond 180 degrees", l.lon)));
        }
        let heading = course(l.direction, l.ew).map_err(|d| reason(ReasonCode::OutOfRange, &at("direction"), d));
        if l.timestamp > TS_MAX && l.timestamp != TS_UNKNOWN {
            reasons.push(reason(
                ReasonCode::OutOfRange,
                &at("timestamp"),
                format!("{} tenths is past the hour", l.timestamp),
            ));
        }
        let heading = match heading {
            Ok(h) => h,
            Err(r) => {
                reasons.push(r);
                None
            }
        };
        if !reasons.is_empty() {
            return Err(reasons);
        }
        let space = Space {
            datum: Tri::Present("WGS84".into()),
            position: if (l.lat, l.lon) == (0, 0) {
                Tri::Unknown
            } else {
                Tri::Present(Position { lat_deg: f64::from(l.lat) / PER_DEG, lon_deg: f64::from(l.lon) / PER_DEG })
            },
            altitude: altitude(l.altitude_geo).map_or(Tri::Unknown, |value_m| {
                Tri::Present(Altitude { value_m, reference: Tri::Present("HAE".into()) })
            }),
            course: heading.map_or(Tri::Unknown, |value_deg| {
                Tri::Present(Course { value_deg, reference: Tri::Present("true".into()) })
            }),
            speed_mps: speed(l.speed, l.mult).map_or(Tri::Unknown, Tri::Present),
        };
        let entity = format!("remoteid:{kind}:{id}");
        let rec = Record {
            entity_id: entity.clone(),
            kind: "track",
            native_id: id,
            observed_at: observed(l.timestamp, &ctx.received_at),
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(space),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(entity),
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a Remote ID message pack is one envelope")]);
        };
        let err = |code, p: &str, detail: &str| vec![reason(code, p, detail)];
        let missing = |p: &str| err(ReasonCode::MissingRequired, p, "extension needed to rebuild");
        let int = |p: &str, max: i64| {
            let v = build::ext(env, p).and_then(Value::as_i64).ok_or_else(|| missing(p))?;
            if (0..=max).contains(&v) { Ok(v) } else { Err(err(ReasonCode::OutOfRange, p, "does not fit its field")) }
        };
        let opt = |p: &str, max: i64| if build::ext(env, p).is_some() { int(p, max) } else { Ok(0) };
        let text = |p: &str| build::ext(env, p).and_then(Value::as_str).ok_or_else(|| missing(p));
        let fixed = |p: &str, len: usize| {
            unhex(text(p)?).filter(|b| b.len() == len).ok_or_else(|| err(ReasonCode::BadFormat, p, "hex of its bytes"))
        };
        let Tri::Present(space) = &env.space else { return Err(missing("/space")) };

        let mut out = vec![PACK << 4 | int("/version", 15)? as u8, MESSAGE as u8, 0];
        // The first Basic ID that names the drone takes its ID from identity.native_id.
        let native = env.identity.crosswalk.iter().find(|c| c.system == self.id());
        let native = native.ok_or_else(|| missing("/identity/crosswalk"))?;
        let mut identity = Some(native.native_id.as_str());
        for i in 0..MAX_MESSAGES {
            let at = |p: &str| format!("/messages/{i}/{p}");
            if build::ext(env, &at("version")).is_none() {
                break;
            }
            let version = int(&at("version"), 15)? as u8;
            let start = out.len();
            if build::ext(env, &at("basic_id/id_type")).is_some() {
                let id_type = int(&at("basic_id/id_type"), 15)? as u8;
                out.push(version);
                out.push(id_type << 4 | int(&at("basic_id/ua_type"), 15)? as u8);
                let mut id = text(&at("basic_id/uas_id"))?;
                let empty = id.is_empty() || (!matches!(id_type, 1 | 2) && id.bytes().all(|c| c == b'0'));
                if ID_TYPES.iter().any(|(t, _)| *t == id_type) && !empty {
                    id = identity.take().unwrap_or(id);
                }
                let bytes = if matches!(id_type, 1 | 2) {
                    Some(id.as_bytes().to_vec()).filter(|b| b.len() <= 20 && b.iter().all(|c| (0x20..0x7F).contains(c)))
                } else {
                    unhex(id).filter(|b| b.len() == 20)
                };
                let mut bytes =
                    bytes.ok_or_else(|| err(ReasonCode::BadFormat, &at("basic_id/uas_id"), "not a UAS ID"))?;
                bytes.resize(20, 0);
                out.extend(bytes);
                match build::ext(env, &at("basic_id/reserved")) {
                    Some(_) => out.extend(fixed(&at("basic_id/reserved"), 3)?),
                    None => out.extend([0; 3]),
                }
            } else if build::ext(env, &at("location/status")).is_some() {
                let l = |p: &str, max| int(&at(&format!("location/{p}")), max);
                out.push(1 << 4 | version);
                let source = (l("direction", 255)? as u8, l("ew_direction", 1)? as u8);
                let (direction, ew) = match &space.course {
                    Tri::Unknown => (181, 1),
                    Tri::Present(c) if c.reference == Tri::Present("true".into()) => {
                        if course(source.0, source.1) == Ok(Some(c.value_deg)) {
                            source
                        } else {
                            let d = (c.value_deg.round() as i64).rem_euclid(360);
                            if !(0.0..360.0).contains(&c.value_deg) {
                                return Err(err(ReasonCode::OutOfRange, "/space/course/value_deg", "not 0 to 360"));
                            }
                            if d < 180 { (d as u8, 0) } else { ((d - 180) as u8, 1) }
                        }
                    }
                    _ => return Err(err(ReasonCode::NotAllowedValue, "/space/course", "a true course, or unknown")),
                };
                let source = (l("speed_horizontal", 255)? as u8, l("speed_multiplier", 1)? as u8);
                let (byte, mult) = match space.speed_mps {
                    Tri::Unknown => (SPEED_UNKNOWN.1, SPEED_UNKNOWN.0),
                    Tri::Present(s) if speed(source.0, source.1) == Some(s) => source,
                    Tri::Present(s) => {
                        let (mult, steps) =
                            if s <= SPEED_KNEE { (0, s / SPEED_LOW) } else { (1, (s - SPEED_KNEE) / SPEED_HIGH) };
                        let steps = steps.round();
                        if !(0.0..=255.0).contains(&steps) || (mult, steps as u8) == SPEED_UNKNOWN {
                            return Err(err(ReasonCode::OutOfRange, "/space/speed_mps", "not 0 to 254.25 m/s"));
                        }
                        (steps as u8, mult)
                    }
                    Tri::Absent => return Err(missing("/space/speed_mps")),
                };
                out.push(
                    (l("status", 15)? as u8) << 4
                        | (opt(&at("location/reserved"), 1)? as u8) << 3
                        | (l("height_type", 1)? as u8) << 2
                        | ew << 1
                        | mult,
                );
                let vertical = build::ext(env, &at("location/speed_vertical"))
                    .and_then(Value::as_i64)
                    .and_then(|v| i8::try_from(v).ok())
                    .ok_or_else(|| missing(&at("location/speed_vertical")))?;
                out.extend([direction, byte, vertical as u8]);
                let (lat, lon) = match &space.position {
                    Tri::Present(p) => ((p.lat_deg * PER_DEG).round() as i64, (p.lon_deg * PER_DEG).round() as i64),
                    Tri::Unknown => (0, 0),
                    Tri::Absent => return Err(missing("/space/position")),
                };
                if lat.abs() > LAT_MAX || lon.abs() > LON_MAX {
                    return Err(err(ReasonCode::OutOfRange, "/space/position", "does not fit its field"));
                }
                if (lat, lon) == (0, 0) && matches!(space.position, Tri::Present(_)) {
                    return Err(err(ReasonCode::OutOfRange, "/space/position", "0, 0 reads as unknown"));
                }
                out.extend((lat as i32).to_le_bytes());
                out.extend((lon as i32).to_le_bytes());
                let geo = match &space.altitude {
                    Tri::Present(a) if a.reference == Tri::Present("HAE".into()) => {
                        let raw = ((a.value_m + 1000.0) / 0.5).round();
                        if !(1.0..=65535.0).contains(&raw) {
                            return Err(err(
                                ReasonCode::OutOfRange,
                                "/space/altitude/value_m",
                                "not -999.5 to 31767.5 m",
                            ));
                        }
                        raw as u16
                    }
                    Tri::Unknown => 0,
                    _ => {
                        return Err(err(ReasonCode::NotAllowedValue, "/space/altitude", "an HAE altitude, or unknown"));
                    }
                };
                out.extend((l("altitude_baro", 0xFFFF)? as u16).to_le_bytes());
                out.extend(geo.to_le_bytes());
                out.extend((l("height", 0xFFFF)? as u16).to_le_bytes());
                out.push((l("vertical_accuracy", 15)? as u8) << 4 | l("horizontal_accuracy", 15)? as u8);
                out.push((l("baro_accuracy", 15)? as u8) << 4 | l("speed_accuracy", 15)? as u8);
                let source = l("timestamp", 0xFFFF)? as u16;
                let timestamp = match &env.time.observed_at {
                    // 36000 and 0 can name the same instant; keep the one the source sent.
                    Tri::Present(t) if observed(source, &env.time.received_at) == Tri::Present(*t) => source,
                    Tri::Present(t) => {
                        let tenths = u16::try_from(t.total_ns() % NS_PER_HOUR / 100_000_000).unwrap_or(TS_UNKNOWN);
                        if observed(tenths, &env.time.received_at) != Tri::Present(*t) {
                            return Err(err(
                                ReasonCode::OutOfRange,
                                "/time/observed_at",
                                "a whole tenth of a second, within half an hour of time.received_at",
                            ));
                        }
                        tenths
                    }
                    // With no received time the hour is unknown, but the source's timestamp still holds.
                    Tri::Unknown if matches!(env.time.received_at, Tri::Present(_)) => TS_UNKNOWN,
                    _ => source,
                };
                out.extend(timestamp.to_le_bytes());
                out.push((opt(&at("location/reserved_2"), 15)? as u8) << 4 | l("timestamp_accuracy", 15)? as u8);
                out.push(opt(&at("location/reserved_3"), 255)? as u8);
            } else {
                let (kind, name) = CARRIED
                    .iter()
                    .find_map(|name| {
                        let kind = KINDS.iter().position(|(k, _)| k == name)?;
                        build::ext(env, &at(name)).map(|_| (kind as u8, *name))
                    })
                    .ok_or_else(|| missing(&at("type")))?;
                out.push(kind << 4 | version);
                out.extend(fixed(&at(name), 24)?);
            }
            debug_assert_eq!(out.len() - start, MESSAGE);
            out[2] += 1;
        }
        // The pack must read back as decode needs it: a count, a kind or a message limit the edits
        // broke is refused, and so is a pack with no Location, or one that names no drone or another.
        let pack = parse(&out)?;
        if !pack.messages.iter().any(|m| matches!(m.body, Body::Location(_))) {
            return Err(err(ReasonCode::MissingRequired, "/messages", "the pack would have no Location message"));
        }
        let named = pack.messages.iter().find_map(|m| match &m.body {
            Body::BasicId(b) => b.names().and_then(|_| b.id().ok()),
            _ => None,
        });
        if named.as_deref() != Some(native.native_id.as_str()) {
            return Err(err(ReasonCode::NotAllowedValue, "/identity/crosswalk", "the pack would not name this drone"));
        }
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let pack = parse(src)?;
        let mut out = vec![
            ("/message_type".to_owned(), PACK.to_string()),
            ("/version".to_owned(), pack.version.to_string()),
            ("/single_message_size".to_owned(), MESSAGE.to_string()),
            ("/count".to_owned(), pack.messages.len().to_string()),
        ];
        for (i, m) in pack.messages.iter().enumerate() {
            let mut field = |p: &str, v: String| out.push((format!("/messages/{i}/{p}"), v));
            field("type", m.kind.to_string());
            field("version", m.version.to_string());
            match &m.body {
                Body::BasicId(b) => {
                    field("basic_id/id_type", b.id_type.to_string());
                    field("basic_id/ua_type", b.ua_type.to_string());
                    field("basic_id/uas_id", b.id().unwrap_or_else(|_| hex(&b.uas_id)));
                    if b.reserved != [0; 3] {
                        field("basic_id/reserved", hex(&b.reserved));
                    }
                }
                Body::Location(l) => {
                    for (name, v) in l.fields() {
                        field(&format!("location/{name}"), v.to_string());
                    }
                }
                Body::Carried(name, bytes) => field(name, hex(bytes)),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: u64, ns: u32) -> Tri<Instant> {
        Tri::Present(Instant::new(s, ns).unwrap())
    }

    /// Received 2.5 s past an hour: 59:59.0 was 2.5 s before it, in the hour before; 00:01.0
    /// was 1.5 s before it, in the same hour. Worked by hand.
    #[test]
    fn the_hour_is_the_one_nearest_the_received_time() {
        let received = at(1_797_379_202, 500_000_000);
        assert_eq!(observed(35_990, &received), at(1_797_379_199, 0));
        assert_eq!(observed(10, &received), at(1_797_379_201, 0));
        assert_eq!(observed(TS_UNKNOWN, &received), Tri::Unknown);
        assert_eq!(observed(10, &Tri::Unknown), Tri::Unknown);
    }

    #[test]
    fn speed_and_direction_read_as_opendroneid_reads_them() {
        assert_eq!(speed(22, 0), Some(5.5));
        assert_eq!(speed(0, 1), Some(63.75));
        assert_eq!(speed(254, 1), Some(254.25));
        assert_eq!(speed(255, 1), None);
        assert_eq!(course(35, 1), Ok(Some(215.0)));
        assert_eq!(course(181, 1), Ok(None));
        assert!(course(180, 1).is_err());
    }
}
