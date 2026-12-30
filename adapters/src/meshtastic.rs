//! Meshtastic, the LoRa mesh radio firmware: one node's position, from the message a gateway
//! node publishes over MQTT.
//!
//! One source unit is one MQTT payload from a topic `msh/<region>/2/e/<channel>/<gateway>`: a
//! `ServiceEnvelope`, protobuf, holding the `MeshPacket` as the gateway heard it, whose `Data`
//! holds a `Position`. The JSON topics (`/2/json/`) are not read: firmware 2.8 took them out, and
//! 2.7 publishes this message beside them.
//!
//! The gateway must publish packets decrypted (its MQTT "encryption enabled" setting off, the
//! channel's uplink on). A packet it publishes still encrypted, or one that is not a position,
//! is quarantined with that said.
//!
//! `ground_track` is in 1e-5 degree, the scale the firmware and the Android and Apple apps write;
//! the schema's comment says 1/100 degree. Written from the public schema's field numbers and
//! names; no Meshtastic code is used.

use std::collections::BTreeMap;
use std::mem::discriminant;

use pidgin_core::envelope::{Altitude, Course, Position, Space};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::{Map, Value, json};

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::proto::{self, Msg, Raw, Ty, f};
use crate::{Adapter, Context, Decoded, PublicSpec};

pub struct Meshtastic;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "Meshtastic mqtt.proto: ServiceEnvelope",
        url: "https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mqtt.proto#L17",
    },
    PublicSpec {
        title: "Meshtastic mesh.proto: Position (L23), Data (L1290), MeshPacket (L1715)",
        url: "https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mesh.proto#L23",
    },
    PublicSpec {
        title: "Meshtastic GPS::lookForLocation: ground_track in 1e-5 degree, ground_speed in km/h",
        url: "https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/gps/GPS.cpp#L2561-L2572",
    },
    PublicSpec {
        title: "Meshtastic PositionModule::allocPositionPacket: what each field holds, and which are sent",
        url: "https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/modules/PositionModule.cpp#L183",
    },
    PublicSpec {
        title: "Meshtastic truncateCoordinate: how a position is blurred to precision_bits",
        url: "https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/mesh/PositionPrecision.cpp#L46",
    },
];

const POSITION_APP: u32 = 3;
/// The ports a gateway publishes most, named in the reason when one is refused.
const PORTS: &[(u32, &str)] = &[
    (1, "TEXT_MESSAGE_APP"),
    (4, "NODEINFO_APP"),
    (5, "ROUTING_APP"),
    (8, "WAYPOINT_APP"),
    (67, "TELEMETRY_APP"),
    (70, "TRACEROUTE_APP"),
    (71, "NEIGHBORINFO_APP"),
    (72, "ATAK_PLUGIN"),
    (73, "MAP_REPORT_APP"),
    (78, "ATAK_PLUGIN_V2"),
];
const BROADCAST: u32 = u32::MAX;
/// 1e7 per degree.
const PER_DEG: f64 = 1e7;
const LAT_MAX: i64 = 900_000_000;
const LON_MAX: i64 = 1_800_000_000;
/// 1e5 per degree of course.
const PER_DEG_TRACK: f64 = 1e5;
const TRACK_FULL: i64 = 36_000_000;
/// km/h in one m/s.
const KMH: f64 = 3.6;

static POSITION: Msg = Msg {
    fields: &[
        f(1, "latitude_i", Ty::Sfixed32),
        f(2, "longitude_i", Ty::Sfixed32),
        f(3, "altitude", Ty::Int32),
        f(4, "time", Ty::Fixed32),
        f(5, "location_source", Ty::Enum(&["LOC_UNSET", "LOC_MANUAL", "LOC_INTERNAL", "LOC_EXTERNAL"])),
        f(
            6,
            "altitude_source",
            Ty::Enum(&["ALT_UNSET", "ALT_MANUAL", "ALT_INTERNAL", "ALT_EXTERNAL", "ALT_BAROMETRIC"]),
        ),
        f(7, "timestamp", Ty::Fixed32),
        f(8, "timestamp_millis_adjust", Ty::Int32),
        f(9, "altitude_hae", Ty::Sint32),
        f(10, "altitude_geoidal_separation", Ty::Sint32),
        f(11, "PDOP", Ty::Uint32),
        f(12, "HDOP", Ty::Uint32),
        f(13, "VDOP", Ty::Uint32),
        f(14, "gps_accuracy", Ty::Uint32),
        f(15, "ground_speed", Ty::Uint32),
        f(16, "ground_track", Ty::Uint32),
        f(17, "fix_quality", Ty::Uint32),
        f(18, "fix_type", Ty::Uint32),
        f(19, "sats_in_view", Ty::Uint32),
        f(20, "sensor_id", Ty::Uint32),
        f(21, "next_update", Ty::Uint32),
        f(22, "seq_number", Ty::Uint32),
        f(23, "precision_bits", Ty::Uint32),
    ],
};

/// `payload` is `bytes` in the schema, a message of its own kind for each port. Only port 3 gets
/// here, so it is read as the Position it holds; the wire form is the same.
static DATA: Msg = Msg {
    fields: &[
        f(1, "portnum", Ty::Uint32),
        f(2, "payload", Ty::Msg(&POSITION)),
        f(3, "want_response", Ty::Bool),
        f(4, "dest", Ty::Fixed32),
        f(5, "source", Ty::Fixed32),
        f(6, "request_id", Ty::Fixed32),
        f(7, "reply_id", Ty::Fixed32),
        f(8, "emoji", Ty::Fixed32),
        f(9, "bitfield", Ty::Uint32),
        f(10, "xeddsa_signature", Ty::Bytes),
    ],
};

/// The enums carried but not mapped are kept as their numbers, so a value added later passes.
static PACKET: Msg = Msg {
    fields: &[
        f(1, "from", Ty::Fixed32),
        f(2, "to", Ty::Fixed32),
        f(3, "channel", Ty::Uint32),
        f(4, "decoded", Ty::Msg(&DATA)),
        f(5, "encrypted", Ty::Bytes),
        f(6, "id", Ty::Fixed32),
        f(7, "rx_time", Ty::Fixed32),
        f(8, "rx_snr", Ty::Float),
        f(9, "hop_limit", Ty::Uint32),
        f(10, "want_ack", Ty::Bool),
        f(11, "priority", Ty::Uint32),
        f(12, "rx_rssi", Ty::Int32),
        f(13, "delayed", Ty::Uint32),
        f(14, "via_mqtt", Ty::Bool),
        f(15, "hop_start", Ty::Uint32),
        f(16, "public_key", Ty::Bytes),
        f(17, "pki_encrypted", Ty::Bool),
        f(18, "next_hop", Ty::Uint32),
        f(19, "relay_node", Ty::Uint32),
        f(20, "tx_after", Ty::Uint32),
        f(21, "transport_mechanism", Ty::Uint32),
        f(22, "xeddsa_signed", Ty::Bool),
        f(23, "ack_proof_status", Ty::Uint32),
        f(24, "slot_parity", Ty::Uint32),
    ],
};

static ENVELOPE: Msg =
    Msg { fields: &[f(1, "packet", Ty::Msg(&PACKET)), f(2, "channel_id", Ty::Str), f(3, "gateway_id", Ty::Str)] };

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/packet/from",
        target: Target::Primitive("identity.native_id"),
        meaning: "fixed32, the number of the node the position is about, written `!` and eight hex digits as Meshtastic writes a node ID. identity.entity_id is meshtastic:<node ID>",
        specials: &[
            special("missing or 0", Means::Rejected, "no node"),
            special("4294967295", Means::Rejected, "the broadcast address, not a node"),
        ],
    },
    FieldRule {
        pointer: "/packet/to",
        target: Target::Passthrough,
        meaning: "fixed32, the node it was sent to; 4294967295 is every node",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/channel",
        target: Target::Passthrough,
        meaning: "uint32, the channel's index on the gateway",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/encrypted",
        target: Target::Framing,
        meaning: "bytes, a packet the gateway publishes as it was sent over the air",
        specials: &[special(
            "present",
            Means::Rejected,
            "only a holder of the channel key can read it; turn MQTT encryption off on the gateway",
        )],
    },
    FieldRule {
        pointer: "/packet/id",
        target: Target::Passthrough,
        meaning: "fixed32, the packet's ID, unique per sender for a while",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/rx_time",
        target: Target::Passthrough,
        meaning: "fixed32, seconds since the Unix epoch on the gateway's clock when it heard the packet",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/rx_snr",
        target: Target::Passthrough,
        meaning: "float, signal-to-noise ratio at the gateway, dB",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/hop_limit",
        target: Target::Passthrough,
        meaning: "uint32, hops the packet had left",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/want_ack",
        target: Target::Passthrough,
        meaning: "bool, the sender asked for an acknowledgement",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/priority",
        target: Target::Passthrough,
        meaning: "The sending priority, as its number: 10 background, 64 default, 70 reliable, 120 acknowledgement",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/rx_rssi",
        target: Target::Passthrough,
        meaning: "int32, signal strength at the gateway, dBm",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/delayed",
        target: Target::Passthrough,
        meaning: "Why the packet was delayed, as its number; no longer used",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/via_mqtt",
        target: Target::Passthrough,
        meaning: "bool, the packet reached this mesh over MQTT",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/hop_start",
        target: Target::Passthrough,
        meaning: "uint32, the hop limit the packet began with",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/public_key",
        target: Target::Passthrough,
        meaning: "bytes as lower-case hex, the sender's public key for a direct encrypted packet",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/pki_encrypted",
        target: Target::Passthrough,
        meaning: "bool, the packet was encrypted with the receiver's public key",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/next_hop",
        target: Target::Passthrough,
        meaning: "uint32, last byte of the node meant to relay it",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/relay_node",
        target: Target::Passthrough,
        meaning: "uint32, last byte of the node that relayed it",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/tx_after",
        target: Target::Passthrough,
        meaning: "uint32, internal to the firmware",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/transport_mechanism",
        target: Target::Passthrough,
        meaning: "How the packet reached the gateway, as its number: 0 its own, 1 LoRa, 5 MQTT, 6 multicast UDP",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/xeddsa_signed",
        target: Target::Passthrough,
        meaning: "bool, the gateway says it verified the sender's signature. Its word: Pidgin does not check the signature",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/ack_proof_status",
        target: Target::Passthrough,
        meaning: "The gateway's check of an acknowledgement, as its number",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/slot_parity",
        target: Target::Passthrough,
        meaning: "Which transmit slots the packet may use, as its number",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/portnum",
        target: Target::Framing,
        meaning: "What the payload is: 3, POSITION_APP",
        specials: &[special("other", Means::Rejected, "not a position; the port number is named")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload",
        target: Target::Framing,
        meaning: "bytes, a Position message, its fields below",
        specials: &[special("missing or empty", Means::Rejected, "no position: a bare request for one")],
    },
    FieldRule {
        pointer: "/packet/decoded/want_response",
        target: Target::Passthrough,
        meaning: "bool, the sender asks for the receiver's position back",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/dest",
        target: Target::Passthrough,
        meaning: "fixed32, set only on routed messages",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/source",
        target: Target::Passthrough,
        meaning: "fixed32, set only on routed messages",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/request_id",
        target: Target::Passthrough,
        meaning: "fixed32, the packet this one answers",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/reply_id",
        target: Target::Passthrough,
        meaning: "fixed32, the message this one replies to",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/emoji",
        target: Target::Passthrough,
        meaning: "fixed32, not used by a position",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/bitfield",
        target: Target::Passthrough,
        meaning: "uint32 of flags; bit 0 is the sender's consent to be published over MQTT",
        specials: &[special("missing", Means::Absent, "an older node, or 0")],
    },
    FieldRule {
        pointer: "/packet/decoded/xeddsa_signature",
        target: Target::Passthrough,
        meaning: "bytes as lower-case hex, the sender's signature. Carried, not checked: the sender's key is not in the message",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/latitude_i",
        target: Target::Primitive("space.position"),
        meaning: "sfixed32, WGS 84 latitude in units of 1e-7 degree. Where precision_bits is under 32 the sender has blurred it",
        specials: &[
            special("0 with longitude_i 0", Means::Unknown, "no position set; never a point at 0, 0"),
            special(
                "missing",
                Means::Unknown,
                "either coordinate missing: space.position is unknown, and one sent alone is kept as an extension",
            ),
            special("beyond 900000000", Means::Rejected, "not a latitude"),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/longitude_i",
        target: Target::Primitive("space.position"),
        meaning: "sfixed32, WGS 84 longitude in units of 1e-7 degree",
        specials: &[
            special("missing", Means::Unknown, "as for latitude_i"),
            special("beyond 1800000000", Means::Rejected, "not a longitude"),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/altitude",
        target: Target::Primitive("space.altitude"),
        meaning: "int32, metres above mean sea level. The reference is MSL, never assumed to be HAE",
        specials: &[
            special("missing", Means::Absent, "the node sends no altitude, or altitude_hae in its place"),
            special("sent with altitude_hae", Means::Value, "altitude_hae is mapped, this one is kept as an extension"),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/time",
        target: Target::Passthrough,
        meaning: "fixed32, seconds since the Unix epoch on the node's clock when it sent the message, not when it was at the position: a node resends its last fix, or a position typed in",
        specials: &[special("missing", Means::Absent, "the node has no trusted clock")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/location_source",
        target: Target::Passthrough,
        meaning: "LOC_MANUAL typed in, LOC_INTERNAL the node's own GPS, LOC_EXTERNAL the phone's",
        specials: &[special("missing", Means::Absent, "LOC_UNSET, not said")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/altitude_source",
        target: Target::Passthrough,
        meaning: "ALT_MANUAL, ALT_INTERNAL, ALT_EXTERNAL or ALT_BAROMETRIC",
        specials: &[special("missing", Means::Absent, "ALT_UNSET, not said")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/timestamp",
        target: Target::Primitive("time.observed_at"),
        meaning: "fixed32, seconds since the Unix epoch: the time of the GPS fix",
        specials: &[special(
            "missing or 0",
            Means::Unknown,
            "sent only when the node's Timestamp position flag is on, which it is not by default. time.observed_at is unknown; /time is not put in its place",
        )],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/timestamp_millis_adjust",
        target: Target::Primitive("time.observed_at"),
        meaning: "int32, milliseconds to add to timestamp. Also kept as an extension, as the sum does not say how it was split",
        specials: &[
            special("missing", Means::Value, "nothing to add"),
            special("without timestamp", Means::Value, "no time to add it to"),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/altitude_hae",
        target: Target::Primitive("space.altitude"),
        meaning: "sint32, metres above the WGS 84 ellipsoid (HAE)",
        specials: &[special("missing", Means::Absent, "the node sends altitude, or none")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/altitude_geoidal_separation",
        target: Target::Passthrough,
        meaning: "sint32, metres, the geoid's height above the ellipsoid as the GPS gives it",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/PDOP",
        target: Target::Passthrough,
        meaning: "uint32, position dilution of precision times 100",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/HDOP",
        target: Target::Passthrough,
        meaning: "uint32, horizontal dilution of precision times 100",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/VDOP",
        target: Target::Passthrough,
        meaning: "uint32, vertical dilution of precision times 100",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/gps_accuracy",
        target: Target::Passthrough,
        meaning: "uint32, mm: a constant of the GPS receiver, to be multiplied by a DOP. Not an error of this position, so not space uncertainty",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/ground_speed",
        target: Target::Primitive("space.speed"),
        meaning: "uint32, whole km/h",
        specials: &[
            special("missing", Means::Absent, "the node's Speed position flag is off"),
            special(
                "0",
                Means::Unknown,
                "the firmware sends 0 with no measurement as well as at rest and under 1 km/h",
            ),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/ground_track",
        target: Target::Primitive("space.course"),
        meaning: "uint32, units of 1e-5 degree clockwise from true north, as the firmware and the phone apps write it. The schema's comment says 1/100 degree, which none of them writes",
        specials: &[
            special("missing", Means::Absent, "the node's Heading position flag is off"),
            special("0", Means::Unknown, "the firmware sends 0 with no measurement as well as for north"),
            special("36000000 and over", Means::Rejected, "not a course"),
        ],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/fix_quality",
        target: Target::Passthrough,
        meaning: "uint32, GPS fix quality from the NMEA GGA sentence",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/fix_type",
        target: Target::Passthrough,
        meaning: "uint32, GPS fix type from the NMEA GSA sentence: 2 2D, 3 3D",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/sats_in_view",
        target: Target::Passthrough,
        meaning: "uint32, satellites in view",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/sensor_id",
        target: Target::Passthrough,
        meaning: "uint32, which position sensor, where a node has several",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/next_update",
        target: Target::Passthrough,
        meaning: "uint32, seconds until the next update",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/seq_number",
        target: Target::Passthrough,
        meaning: "uint32, counts the position messages since the node started",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/packet/decoded/payload/precision_bits",
        target: Target::Passthrough,
        meaning: "uint32, how many leading bits of latitude_i and longitude_i are real. Under 32 the sender has moved the position to the middle of a cell 2^(32 - bits) units wide, so the node is anywhere in it",
        specials: &[special("missing", Means::Absent, "how precise the position is, is not said")],
    },
    FieldRule {
        pointer: "/channel_id",
        target: Target::Passthrough,
        meaning: "The channel's name on the gateway",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
    FieldRule {
        pointer: "/gateway_id",
        target: Target::Passthrough,
        meaning: "The node ID of the gateway that published the message",
        specials: &[special("missing", Means::Absent, "0 is not sent")],
    },
];

const POS: &str = "/packet/decoded/payload";

/// Why this envelope's packet is not a position to read, if it is not: judged before the schema
/// is applied, as another port's payload is another message.
fn not_a_position(src: &[u8]) -> Option<Reason> {
    let inner = |b, num| match proto::scan(b)?.into_iter().find(|(n, _)| *n == num)?.1 {
        Raw::Len(b) => Some(b),
        _ => None,
    };
    let packet = inner(src, 1)?;
    if inner(packet, 5).is_some() {
        return Some(reason(
            ReasonCode::NotAllowedValue,
            "/packet/encrypted",
            "the packet is still encrypted: turn MQTT encryption off on the gateway node",
        ));
    }
    let port = proto::scan(inner(packet, 4)?)?.into_iter().find_map(|(n, raw)| match (n, raw) {
        (1, Raw::Varint(v)) => u32::try_from(v).ok(),
        _ => None,
    });
    let port = port.unwrap_or(0);
    let name = PORTS.iter().find(|(n, _)| *n == port).map_or("not a position", |(_, name)| name);
    (port != POSITION_APP).then(|| {
        reason(
            ReasonCode::NotAllowedValue,
            "/packet/decoded/portnum",
            format!("port {port} ({name}) is not mapped; this adapter reads POSITION_APP (3)"),
        )
    })
}

/// The envelope as a tree, checked to hold a node and a position message with its values in range.
fn parse(src: &[u8]) -> Result<Map<String, Value>, Vec<Reason>> {
    if src.first() == Some(&b'{') {
        return Err(vec![reason(
            ReasonCode::BadFormat,
            "",
            "JSON: this adapter reads the protobuf topics, msh/.../2/e/, not /2/json/",
        )]);
    }
    if let Some(r) = not_a_position(src) {
        return Err(vec![r]);
    }
    let tree = proto::decode(src, &ENVELOPE, "")?;
    let packet = tree.get("packet");
    match packet.and_then(|p| p.get("from")).and_then(Value::as_u64) {
        None | Some(0) => return Err(vec![reason(ReasonCode::MissingRequired, "/packet/from", "no sending node")]),
        Some(n) if n == u64::from(BROADCAST) => {
            return Err(vec![reason(ReasonCode::NotAllowedValue, "/packet/from", "the broadcast address, not a node")]);
        }
        _ => {}
    }
    let position = packet.and_then(|p| p.pointer("/decoded/payload")).and_then(Value::as_object);
    let Some(position) = position.filter(|p| !p.is_empty()) else {
        return Err(vec![reason(ReasonCode::MissingRequired, POS, "no position in the message")]);
    };
    let reasons: Vec<Reason> = [("latitude_i", LAT_MAX), ("longitude_i", LON_MAX), ("ground_track", TRACK_FULL - 1)]
        .into_iter()
        .filter_map(|(name, max)| {
            let v = position.get(name)?.as_i64().filter(|v| v.abs() > max)?;
            Some(reason(ReasonCode::OutOfRange, &format!("{POS}/{name}"), format!("{v} is beyond {max}")))
        })
        .collect();
    if reasons.is_empty() { Ok(tree) } else { Err(reasons) }
}

fn leaves(tree: &Map<String, Value>) -> Vec<(String, Value)> {
    let mut out = vec![];
    proto::leaves(tree, &ENVELOPE, "", &mut out);
    out
}

fn at(name: &str) -> String {
    format!("{POS}/{name}")
}

fn int(ext: &BTreeMap<String, Value>, name: &str) -> Option<i64> {
    ext.get(&at(name))?.as_i64()
}

/// Metres, degrees and m/s out of the leaves, taking each one a primitive holds.
fn space(ext: &mut BTreeMap<String, Value>) -> Space {
    let position = match (int(ext, "latitude_i"), int(ext, "longitude_i")) {
        (Some(0), Some(0)) | (None, _) | (_, None) => Tri::Unknown,
        (Some(lat), Some(lon)) => {
            ext.remove(&at("latitude_i"));
            ext.remove(&at("longitude_i"));
            Tri::Present(Position { lat_deg: lat as f64 / PER_DEG, lon_deg: lon as f64 / PER_DEG })
        }
    };
    let altitude = [("altitude_hae", "HAE"), ("altitude", "MSL")]
        .into_iter()
        .find_map(|(name, reference)| Some((ext.remove(&at(name))?.as_f64()?, reference)))
        .map_or(Tri::Absent, |(value_m, reference)| {
            Tri::Present(Altitude { value_m, reference: Tri::Present(reference.into()) })
        });
    // 0 is also what the firmware sends with no measurement: unknown, and kept to be rebuilt.
    let mut measured = |name: &str| match int(ext, name) {
        None => Tri::Absent,
        Some(0) => Tri::Unknown,
        Some(v) => {
            ext.remove(&at(name));
            Tri::Present(v as f64)
        }
    };
    let speed_mps = match measured("ground_speed") {
        Tri::Present(v) => Tri::Present(v / KMH),
        none => none,
    };
    let course = match measured("ground_track") {
        Tri::Present(v) => {
            Tri::Present(Course { value_deg: v / PER_DEG_TRACK, reference: Tri::Present("true".into()) })
        }
        Tri::Unknown => Tri::Unknown,
        Tri::Absent => Tri::Absent,
    };
    Space { datum: Tri::Present("WGS84".into()), position, altitude, course, speed_mps }
}

impl Adapter for Meshtastic {
    fn id(&self) -> &'static str {
        "meshtastic"
    }
    fn content_type(&self) -> &'static str {
        "application/x-protobuf"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/meshtastic.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        // Each field a primitive takes leaves this map; the rest are the extensions.
        let mut ext: BTreeMap<String, Value> = leaves(&parse(src)?).into_iter().collect();
        ext.remove("/packet/decoded/portnum");
        let from = ext.remove("/packet/from").and_then(|v| v.as_u64()).unwrap_or_default();
        let node = format!("!{from:08x}");
        let space = space(&mut ext);
        let observed_at = match int(&ext, "timestamp") {
            None | Some(0) => Tri::Unknown,
            Some(s) => {
                let ms = s * 1000 + int(&ext, "timestamp_millis_adjust").unwrap_or(0);
                ext.remove(&at("timestamp"));
                // timestamp_millis_adjust stays an extension: the sum does not say how it was split.
                u64::try_from(ms)
                    .ok()
                    .and_then(|ms| Instant::new(ms / 1000, (ms % 1000) as u32 * 1_000_000))
                    .map(Tri::Present)
                    .ok_or_else(|| vec![reason(ReasonCode::OutOfRange, &at("timestamp"), "a time before 1970")])?
            }
        };
        let rec = Record {
            entity_id: format!("meshtastic:{node}"),
            kind: "track",
            native_id: node.clone(),
            observed_at,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space: Tri::Present(space),
            uncertainty: Tri::Absent,
            detection: Tri::Absent,
            derived: vec![],
            originator: Tri::Present(format!("meshtastic:{node}")),
            extensions: ext,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a Meshtastic message is one envelope")]);
        };
        let err = |p: &str, detail: &str| vec![reason(ReasonCode::OutOfRange, p, detail)];
        let mut tree = Map::new();
        for (p, v) in &env.payload.extensions {
            proto::insert(&mut tree, p, v.clone());
        }
        let node = build::native_id(env, self.id()).map_err(|r| vec![r])?;
        let from = node
            .strip_prefix('!')
            .filter(|h| h.len() == 8)
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .ok_or_else(|| err("/identity/crosswalk", "a node ID is ! and eight hex digits"))?;
        proto::insert(&mut tree, "/packet/from", json!(from));
        proto::insert(&mut tree, "/packet/decoded/portnum", json!(POSITION_APP));
        let mut put = |name: &str, v: Value| proto::insert(&mut tree, &format!("{POS}/{name}"), v);

        if let Tri::Present(t) = env.time.observed_at {
            let adjust = build::ext(env, &format!("{POS}/timestamp_millis_adjust")).and_then(Value::as_i64);
            let ms = i64::try_from(t.total_ns() / 1_000_000).unwrap_or(i64::MAX).saturating_sub(adjust.unwrap_or(0));
            let s = u32::try_from(ms / 1000).ok().filter(|s| *s != 0 && ms % 1000 == 0 && t.ns % 1_000_000 == 0);
            let s = s.ok_or_else(|| err("/time/observed_at", "a whole second after 1970 that fits uint32"))?;
            put("timestamp", json!(s));
        }
        let Tri::Present(s) = &env.space else {
            return Err(err("/space", "a position message has a space"));
        };
        if let Tri::Present(p) = &s.position {
            let (lat, lon) = ((p.lat_deg * PER_DEG).round() as i64, (p.lon_deg * PER_DEG).round() as i64);
            put("latitude_i", json!(lat));
            put("longitude_i", json!(lon));
        }
        if let Tri::Present(a) = &s.altitude {
            let name = match &a.reference {
                Tri::Present(r) if r == "MSL" => "altitude",
                Tri::Present(r) if r == "HAE" => "altitude_hae",
                _ => return Err(err("/space/altitude/reference", "Meshtastic altitudes are MSL or HAE")),
            };
            put(name, json!(a.value_m.round() as i64));
        }
        if let Tri::Present(v) = s.speed_mps {
            put("ground_speed", json!((v * KMH).round() as i64));
        }
        if let Tri::Present(c) = &s.course {
            if c.reference != Tri::Present("true".into()) {
                return Err(err("/space/course/reference", "Meshtastic courses are from true north"));
            }
            put("ground_track", json!((c.value_deg * PER_DEG_TRACK).round() as i64 % TRACK_FULL));
        }
        let out = proto::encode(&tree, &ENVELOPE, "")?;
        let back = space(&mut leaves(&parse(&out)?).into_iter().collect());
        // Not every state has a form: a 0 speed reads as unknown, and with the HAE altitude
        // gone the carried MSL one would take its place.
        for (path, same) in [
            ("/space/position", discriminant(&s.position) == discriminant(&back.position)),
            ("/space/altitude", discriminant(&s.altitude) == discriminant(&back.altitude)),
            ("/space/course", discriminant(&s.course) == discriminant(&back.course)),
            ("/space/speed_mps", discriminant(&s.speed_mps) == discriminant(&back.speed_mps)),
        ] {
            if !same {
                return Err(err(path, "present, unknown or absent would read back as another of the three"));
            }
        }
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let text = |v| match v {
            Value::String(s) => s,
            v => v.to_string(),
        };
        Ok(leaves(&parse(src)?).into_iter().map(|(p, v)| (p, text(v))).collect())
    }
}
