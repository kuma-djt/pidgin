//! SAPIENT (BSI Flex 335 v2.0): one detection report, the message a SAPIENT sensor node (an
//! ASM) sends a fusion node for each object it detects, as Dstl's published `.proto` files
//! define it.
//!
//! One source unit is one `SapientMessage` in the protobuf wire format, without the length
//! prefix its TCP framing adds. A detection report becomes one observation with a detection
//! group; a registration or a status report is read as the node's state ([`Nodes`]) before it
//! is decoded and is never a record; every other message is quarantined with its kind named.
//!
//! A registration names the node's type (radar, acoustic, passive RF, camera), which becomes
//! the modality of the node's later detections; a status report gives the node's location,
//! which becomes the sensor position. A detection with a range and a bearing from true north,
//! from a node whose location is known, gets the target position the two imply
//! ([`crate::derive`]), marked as derived. Locations and bearings are mapped only in decimal
//! degrees and metres; radians, kilometres and UTM are quarantined with a reason rather than
//! converted, so no value changes on its way through.

use std::collections::BTreeMap;

use pidgin_core::envelope::Altitude;
use pidgin_core::envelope::{
    AngleError, Bearing, Class, Detection, Hop, LengthError, Position, Range, Sensor, Space, Uncertainty,
};
use pidgin_core::{Envelope, Instant, Reason, ReasonCode, Tri};
use serde_json::{Map, Value, json};

use crate::build::{self, Record, reason};
use crate::fields::{FieldRule, Means, Target, special};
use crate::proto::{self, Msg, Raw, Ty, f, rep};
use crate::{Adapter, Context, Decoded, PublicSpec, derive};

pub struct Sapient;

const SPECS: &[PublicSpec] = &[
    PublicSpec {
        title: "BSI Flex 335 v2.0 SapientMessage (sapient_message.proto), Dstl SAPIENT-Proto-Files",
        url: "https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/sapient_message.proto",
    },
    PublicSpec {
        title: "BSI Flex 335 v2.0 DetectionReport, RangeBearing and Location (detection_report.proto, range_bearing.proto, location.proto)",
        url: "https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/detection_report.proto",
    },
    PublicSpec {
        title: "BSI Flex 335 v2.0 Registration (node types) and StatusReport (node location)",
        url: "https://github.com/dstl/SAPIENT-Proto-Files/blob/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0/registration.proto",
    },
];

/// The bearing's north, as `RangeBearingDatum` names it.
const RB_DATUMS: &[&str] = &[
    "RANGE_BEARING_DATUM_UNSPECIFIED",
    "RANGE_BEARING_DATUM_TRUE",
    "RANGE_BEARING_DATUM_MAGNETIC",
    "RANGE_BEARING_DATUM_GRID",
    "RANGE_BEARING_DATUM_PLATFORM",
];
/// `detection.bearing.reference` for each datum; unspecified is unknown.
const BEARING_REFS: [Option<&str>; 5] = [None, Some("true"), Some("magnetic"), Some("grid"), Some("sensor")];
const RB_SYSTEMS: &[&str] = &[
    "RANGE_BEARING_COORDINATE_SYSTEM_UNSPECIFIED",
    "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M",
    "RANGE_BEARING_COORDINATE_SYSTEM_RADIANS_M",
    "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_KM",
    "RANGE_BEARING_COORDINATE_SYSTEM_RADIANS_KM",
];
const DEGREES_M: &str = "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M";
const LOC_SYSTEMS: &[&str] = &[
    "LOCATION_COORDINATE_SYSTEM_UNSPECIFIED",
    "LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M",
    "LOCATION_COORDINATE_SYSTEM_LAT_LNG_RAD_M",
    "",
    "",
    "LOCATION_COORDINATE_SYSTEM_UTM_M",
];
const LAT_LNG_DEG_M: &str = "LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M";
const LOC_DATUMS: &[&str] = &["LOCATION_DATUM_UNSPECIFIED", "LOCATION_DATUM_WGS84_E", "LOCATION_DATUM_WGS84_G"];
const ASSOCIATIONS: &[&str] = &[
    "ASSOCIATION_RELATION_UNSPECIFIED",
    "ASSOCIATION_RELATION_NO_RELATION",
    "ASSOCIATION_RELATION_PARENT",
    "ASSOCIATION_RELATION_CHILD",
    "ASSOCIATION_RELATION_SIBLING",
];
/// The labels are BSI Flex 335's own, carried as it writes them.
const TAXONOMY: &str = "BSI Flex 335 v2.0";

static TIMESTAMP: Msg = Msg { fields: &[f(1, "seconds", Ty::Int64), f(2, "nanos", Ty::Int32)] };
static RANGE_BEARING: Msg = Msg {
    fields: &[
        f(1, "elevation", Ty::Double),
        f(2, "azimuth", Ty::Double),
        f(3, "range", Ty::Double),
        f(4, "elevation_error", Ty::Double),
        f(5, "azimuth_error", Ty::Double),
        f(6, "range_error", Ty::Double),
        f(7, "coordinate_system", Ty::Enum(RB_SYSTEMS)),
        f(8, "datum", Ty::Enum(RB_DATUMS)),
    ],
};
static LOCATION: Msg = Msg {
    fields: &[
        f(1, "x", Ty::Double),
        f(2, "y", Ty::Double),
        f(3, "z", Ty::Double),
        f(4, "x_error", Ty::Double),
        f(5, "y_error", Ty::Double),
        f(6, "z_error", Ty::Double),
        f(7, "coordinate_system", Ty::Enum(LOC_SYSTEMS)),
        f(8, "datum", Ty::Enum(LOC_DATUMS)),
        f(9, "utm_zone", Ty::Str),
    ],
};
static OBJECT_INFO: Msg = Msg { fields: &[f(1, "type", Ty::Str), f(2, "value", Ty::Str), f(3, "error", Ty::Float)] };
static PREDICTED: Msg = Msg {
    fields: &[
        f(1, "range_bearing", Ty::Msg(&RANGE_BEARING)),
        f(2, "location", Ty::Msg(&LOCATION)),
        f(3, "predicted_timestamp", Ty::Msg(&TIMESTAMP)),
    ],
};
static SUB_CLASS: Msg = Msg {
    fields: &[
        f(1, "type", Ty::Str),
        f(2, "confidence", Ty::Float),
        f(3, "level", Ty::Int32),
        rep(4, "sub_class", Ty::Msg(&SUB_CLASS)),
    ],
};
static CLASSIFICATION: Msg =
    Msg { fields: &[f(1, "type", Ty::Str), f(2, "confidence", Ty::Float), rep(3, "sub_class", Ty::Msg(&SUB_CLASS))] };
static BEHAVIOUR: Msg = Msg { fields: &[f(1, "type", Ty::Str), f(2, "confidence", Ty::Float)] };
static FILE: Msg = Msg { fields: &[f(1, "type", Ty::Str), f(2, "url", Ty::Str)] };
static SIGNAL: Msg = Msg {
    fields: &[
        f(1, "amplitude", Ty::Float),
        f(2, "start_frequency", Ty::Float),
        f(3, "centre_frequency", Ty::Float),
        f(4, "stop_frequency", Ty::Float),
        f(5, "pulse_duration", Ty::Float),
    ],
};
static ASSOCIATED: Msg = Msg {
    fields: &[
        f(1, "timestamp", Ty::Msg(&TIMESTAMP)),
        f(2, "node_id", Ty::Str),
        f(3, "object_id", Ty::Str),
        f(4, "association_type", Ty::Enum(ASSOCIATIONS)),
    ],
};
static DERIVED: Msg =
    Msg { fields: &[f(1, "timestamp", Ty::Msg(&TIMESTAMP)), f(2, "node_id", Ty::Str), f(3, "object_id", Ty::Str)] };
static VELOCITY: Msg = Msg {
    fields: &[
        f(1, "east_rate", Ty::Double),
        f(2, "north_rate", Ty::Double),
        f(3, "up_rate", Ty::Double),
        f(4, "east_rate_error", Ty::Double),
        f(5, "north_rate_error", Ty::Double),
        f(6, "up_rate_error", Ty::Double),
    ],
};
static DETECTION_REPORT: Msg = Msg {
    fields: &[
        f(1, "report_id", Ty::Str),
        f(2, "object_id", Ty::Str),
        f(3, "task_id", Ty::Str),
        f(4, "state", Ty::Str),
        f(5, "range_bearing", Ty::Msg(&RANGE_BEARING)),
        f(6, "location", Ty::Msg(&LOCATION)),
        f(7, "detection_confidence", Ty::Float),
        rep(8, "track_info", Ty::Msg(&OBJECT_INFO)),
        f(9, "prediction_location", Ty::Msg(&PREDICTED)),
        rep(10, "object_info", Ty::Msg(&OBJECT_INFO)),
        rep(11, "classification", Ty::Msg(&CLASSIFICATION)),
        rep(12, "behaviour", Ty::Msg(&BEHAVIOUR)),
        rep(13, "associated_file", Ty::Msg(&FILE)),
        rep(14, "signal", Ty::Msg(&SIGNAL)),
        rep(15, "associated_detection", Ty::Msg(&ASSOCIATED)),
        rep(16, "derived_detection", Ty::Msg(&DERIVED)),
        f(19, "enu_velocity", Ty::Msg(&VELOCITY)),
        f(22, "colour", Ty::Str),
        f(23, "id", Ty::Str),
    ],
};
/// A `SapientMessage` carrying a detection report: the only content this adapter maps.
static MESSAGE: Msg = Msg {
    fields: &[
        f(1, "timestamp", Ty::Msg(&TIMESTAMP)),
        f(2, "node_id", Ty::Str),
        f(3, "destination_id", Ty::Str),
        f(7, "detection_report", Ty::Msg(&DETECTION_REPORT)),
        f(13, "additional_information", Ty::Str),
    ],
};
/// `SapientMessage` content field numbers, for naming what is not mapped.
const CONTENT: &[(u32, &str)] = &[
    (4, "registration"),
    (5, "registration_ack"),
    (6, "status_report"),
    (7, "detection_report"),
    (8, "task"),
    (9, "task_ack"),
    (10, "alert"),
    (11, "alert_ack"),
    (12, "error"),
];
/// `Registration.NodeType` numbers and the modality each is. The rest are `other`.
const NODE_TYPES: &[(u64, &str)] = &[(2, "radar"), (5, "seismic"), (6, "acoustic"), (8, "rf"), (4, "eo")];

const DR: &str = "/detection_report";

const fn pass(pointer: &'static str, meaning: &'static str) -> FieldRule {
    FieldRule { pointer, target: Target::Passthrough, meaning, specials: &[] }
}

const FIELDS: &[FieldRule] = &[
    FieldRule {
        pointer: "/timestamp/seconds",
        target: Target::Primitive("time.observed_at"),
        meaning: "int64, seconds since the Unix epoch (UTC) when the node sent the message. BSI Flex 335 gives a detection no time of its own; the time it was reported stands for it",
        specials: &[
            special("missing", Means::Rejected, "the timestamp is mandatory"),
            special("below 0", Means::Rejected, "before 1970"),
        ],
    },
    FieldRule {
        pointer: "/timestamp/nanos",
        target: Target::Primitive("time.observed_at"),
        meaning: "int32, nanoseconds into the second, 0 to 999999999",
        specials: &[special("missing", Means::Value, "0: protobuf does not write a zero")],
    },
    FieldRule {
        pointer: "/node_id",
        target: Target::Primitive("provenance.originator"),
        meaning: "The sending node's UUID. provenance.originator is sapient:<node_id>; also detection.sensor.id, and the node whose registration and status give the modality and sensor position",
        specials: &[special("missing", Means::Rejected, "the node ID is mandatory")],
    },
    pass("/destination_id", "The UUID of the node the message is for"),
    pass("/additional_information", "Free text"),
    pass("/detection_report/report_id", "The report's ULID (mandatory)"),
    FieldRule {
        pointer: "/detection_report/object_id",
        target: Target::Primitive("identity.native_id"),
        meaning: "The detected object's ULID: the same object across reports. identity.entity_id is sapient:<node_id>:<object_id>",
        specials: &[special("missing", Means::Rejected, "the object ID is mandatory")],
    },
    pass("/detection_report/task_id", "The ULID of the task the node is running"),
    pass("/detection_report/state", "A special case in effect, such as the object lost"),
    FieldRule {
        pointer: "/detection_report/range_bearing/elevation",
        target: Target::Primitive("detection.elevation"),
        meaning: "double, degrees above the node's horizon",
        specials: &[special("missing", Means::Absent, "not reported")],
    },
    FieldRule {
        pointer: "/detection_report/range_bearing/azimuth",
        target: Target::Primitive("detection.bearing"),
        meaning: "double, degrees clockwise from the north its datum names, 0 up to 360",
        specials: &[
            special("missing", Means::Absent, "no bearing: detection.bearing is absent"),
            special("below 0 or 360 and above", Means::Rejected, "outside [0, 360)"),
        ],
    },
    FieldRule {
        pointer: "/detection_report/range_bearing/range",
        target: Target::Primitive("detection.range"),
        meaning: "double, metres from the node to the object",
        specials: &[special("missing", Means::Absent, "no range")],
    },
    pass("/detection_report/range_bearing/elevation_error", "double, degrees; the error measure is not named"),
    FieldRule {
        pointer: "/detection_report/range_bearing/azimuth_error",
        target: Target::Primitive("detection.bearing_error"),
        meaning: "double, degrees. BSI Flex 335 does not say what measure of error, so detection.bearing.error.metric is unknown",
        specials: &[special("missing", Means::Absent, "not reported")],
    },
    FieldRule {
        pointer: "/detection_report/range_bearing/range_error",
        target: Target::Primitive("detection.range_error"),
        meaning: "double, metres; the error measure is not named, so the metric is unknown",
        specials: &[special("missing", Means::Absent, "not reported")],
    },
    FieldRule {
        pointer: "/detection_report/range_bearing/coordinate_system",
        target: Target::Framing,
        meaning: "The units: RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M, decimal degrees and metres",
        specials: &[
            special("missing", Means::Rejected, "mandatory: the units are never assumed"),
            special(
                "any other",
                Means::Rejected,
                "radians and kilometres are not mapped yet; quarantined, never converted",
            ),
        ],
    },
    FieldRule {
        pointer: "/detection_report/range_bearing/datum",
        target: Target::Primitive("detection.bearing"),
        meaning: "The north the azimuth is from: TRUE true, MAGNETIC magnetic, GRID grid, PLATFORM the heading of the node's platform (detection.bearing.reference sensor)",
        specials: &[
            special(
                "RANGE_BEARING_DATUM_UNSPECIFIED",
                Means::Unknown,
                "the north is not named: the reference is unknown",
            ),
            special("missing", Means::Rejected, "mandatory"),
        ],
    },
    FieldRule {
        pointer: "/detection_report/location/x",
        target: Target::Primitive("space.position"),
        meaning: "double, longitude in decimal degrees (location.proto: x is normally longitude)",
        specials: &[special("missing", Means::Rejected, "mandatory")],
    },
    FieldRule {
        pointer: "/detection_report/location/y",
        target: Target::Primitive("space.position"),
        meaning: "double, latitude in decimal degrees",
        specials: &[special("missing", Means::Rejected, "mandatory")],
    },
    FieldRule {
        pointer: "/detection_report/location/z",
        target: Target::Primitive("space.altitude"),
        meaning: "double, metres above the WGS 84 ellipsoid (datum WGS84_E, HAE) or the geoid (WGS84_G, MSL)",
        specials: &[
            special("missing", Means::Absent, "not reported"),
            special("datum unspecified", Means::Unknown, "the altitude's reference is unknown"),
        ],
    },
    pass("/detection_report/location/x_error", "double, degrees; the error measure is not named"),
    pass("/detection_report/location/y_error", "double, degrees; the error measure is not named"),
    pass("/detection_report/location/z_error", "double, metres; the error measure is not named"),
    FieldRule {
        pointer: "/detection_report/location/coordinate_system",
        target: Target::Framing,
        meaning: "The units: LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M, decimal degrees and metres",
        specials: &[
            special("missing", Means::Rejected, "mandatory"),
            special("any other", Means::Rejected, "radians and UTM are not mapped yet; quarantined, never converted"),
        ],
    },
    FieldRule {
        pointer: "/detection_report/location/datum",
        target: Target::Passthrough,
        meaning: "LOCATION_DATUM_WGS84_E or WGS84_G: both WGS 84 for the position; it names the altitude's reference",
        specials: &[special("missing", Means::Rejected, "mandatory")],
    },
    pass("/detection_report/location/utm_zone", "The UTM zone, for a UTM location"),
    FieldRule {
        pointer: "/detection_report/detection_confidence",
        target: Target::Primitive("uncertainty.confidence"),
        meaning: "float, 0 to 1: that the detection is real",
        specials: &[special("missing", Means::Absent, "not reported")],
    },
    pass("/detection_report/track_info/*/type", "What the track information is, as the node's registration defines it"),
    pass("/detection_report/track_info/*/value", "Its value"),
    pass("/detection_report/track_info/*/error", "float, its error"),
    pass("/detection_report/prediction_location/range_bearing/elevation", "Where the object will be: as range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/azimuth", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/range", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/elevation_error", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/azimuth_error", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/range_error", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/coordinate_system", "As range_bearing"),
    pass("/detection_report/prediction_location/range_bearing/datum", "As range_bearing"),
    pass("/detection_report/prediction_location/location/x", "Where the object will be: as location"),
    pass("/detection_report/prediction_location/location/y", "As location"),
    pass("/detection_report/prediction_location/location/z", "As location"),
    pass("/detection_report/prediction_location/location/x_error", "As location"),
    pass("/detection_report/prediction_location/location/y_error", "As location"),
    pass("/detection_report/prediction_location/location/z_error", "As location"),
    pass("/detection_report/prediction_location/location/coordinate_system", "As location"),
    pass("/detection_report/prediction_location/location/datum", "As location"),
    pass("/detection_report/prediction_location/location/utm_zone", "As location"),
    pass("/detection_report/prediction_location/predicted_timestamp/seconds", "When it will be there, as timestamp"),
    pass("/detection_report/prediction_location/predicted_timestamp/nanos", "As timestamp"),
    pass("/detection_report/object_info/*/type", "What the object information is"),
    pass("/detection_report/object_info/*/value", "Its value"),
    pass("/detection_report/object_info/*/error", "float, its error"),
    FieldRule {
        pointer: "/detection_report/classification/*/type",
        target: Target::Primitive("detection.classes"),
        meaning: "A class of the object, as BSI Flex 335 names it (Human, Vehicle, ...): detection.classes label, carried as written, with taxonomy BSI Flex 335 v2.0",
        specials: &[special("missing", Means::Rejected, "mandatory")],
    },
    FieldRule {
        pointer: "/detection_report/classification/*/confidence",
        target: Target::Primitive("detection.classes"),
        meaning: "float, 0 to 1: that the object is of this class",
        specials: &[special("missing", Means::Absent, "not reported")],
    },
    pass("/detection_report/classification/*/sub_class/*/type", "A sub-class of the class"),
    pass("/detection_report/classification/*/sub_class/*/confidence", "float, 0 to 1"),
    pass("/detection_report/classification/*/sub_class/*/level", "int32, 1 for a sub-class"),
    pass("/detection_report/classification/*/sub_class/*/sub_class/*/type", "A sub-class of the sub-class"),
    pass("/detection_report/classification/*/sub_class/*/sub_class/*/confidence", "float, 0 to 1"),
    pass("/detection_report/classification/*/sub_class/*/sub_class/*/level", "int32, 2"),
    pass("/detection_report/behaviour/*/type", "A behaviour of the object (loitering, ...)"),
    pass("/detection_report/behaviour/*/confidence", "float, 0 to 1"),
    pass("/detection_report/associated_file/*/type", "The kind of a file about the object"),
    pass("/detection_report/associated_file/*/url", "Where the file is"),
    pass("/detection_report/signal/*/amplitude", "float, the signal's peak amplitude; the unit is not named"),
    pass("/detection_report/signal/*/start_frequency", "float, the band's lowest frequency; the unit is not named"),
    pass("/detection_report/signal/*/centre_frequency", "float, the band's centre frequency; the unit is not named"),
    pass("/detection_report/signal/*/stop_frequency", "float, the band's highest frequency; the unit is not named"),
    pass("/detection_report/signal/*/pulse_duration", "float, the pulse duration; the unit is not named"),
    pass(
        "/detection_report/associated_detection/*/timestamp/seconds",
        "Another detection of this object: as timestamp",
    ),
    pass("/detection_report/associated_detection/*/timestamp/nanos", "As timestamp"),
    pass("/detection_report/associated_detection/*/node_id", "Its node's UUID"),
    pass("/detection_report/associated_detection/*/object_id", "Its object's ULID"),
    pass("/detection_report/associated_detection/*/association_type", "How it relates to this one"),
    pass("/detection_report/derived_detection/*/timestamp/seconds", "A detection derived from this one: as timestamp"),
    pass("/detection_report/derived_detection/*/timestamp/nanos", "As timestamp"),
    pass("/detection_report/derived_detection/*/node_id", "Its node's UUID"),
    pass("/detection_report/derived_detection/*/object_id", "Its object's ULID"),
    pass("/detection_report/enu_velocity/east_rate", "double, east velocity; units in the node's registration"),
    pass("/detection_report/enu_velocity/north_rate", "double, north velocity"),
    pass("/detection_report/enu_velocity/up_rate", "double, up velocity"),
    pass("/detection_report/enu_velocity/east_rate_error", "double, its error"),
    pass("/detection_report/enu_velocity/north_rate_error", "double, its error"),
    pass("/detection_report/enu_velocity/up_rate_error", "double, its error"),
    pass("/detection_report/colour", "The object's colour"),
    pass("/detection_report/id", "The object's own ID, such as an aircraft's tail number"),
    FieldRule {
        pointer: "/registration",
        target: Target::Framing,
        meaning: "Not a record: read before decoding as the node's type, which is the modality of its detections (RADAR radar, ACOUSTIC acoustic, PASSIVE_RF rf, CAMERA eo, SEISMIC seismic, the rest other)",
        specials: &[
            special("no registration yet", Means::Unknown, "detection.modality is unknown"),
            special("node types of two modalities", Means::Unknown, "detection.modality is unknown"),
        ],
    },
    FieldRule {
        pointer: "/status_report",
        target: Target::Framing,
        meaning: "Not a record: read before decoding for node_location, in decimal degrees, which is detection.sensor.position, its source unknown (the node may have measured or been told it)",
        specials: &[special(
            "no status report yet, or one with no location in decimal degrees",
            Means::Absent,
            "no sensor position: detection.sensor has only its id",
        )],
    },
];

/// What each node has said about itself, in feed order: the modality from its registration and
/// the location from its latest status report. The transport reads every unit into it before
/// decoding the unit; never configured.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nodes(BTreeMap<String, Node>);

#[derive(Debug, Clone, PartialEq)]
struct Node {
    modality: Tri<String>,
    site: Option<(Position, Tri<Altitude>)>,
}

impl Default for Node {
    /// A node not registered yet: its modality is unknown, its site not given.
    fn default() -> Node {
        Node { modality: Tri::Unknown, site: None }
    }
}

impl Nodes {
    /// Read one source unit. A registration sets its node's modality; a status report with a
    /// location in decimal degrees sets its node's site. Anything else leaves the nodes alone.
    pub fn read(&mut self, unit: &[u8]) {
        let Some(top) = proto::scan(unit) else { return };
        let Some(node_id) = top.iter().find_map(|(n, raw)| match (n, raw) {
            (2, Raw::Len(b)) => std::str::from_utf8(b).ok().filter(|s| !s.is_empty()),
            _ => None,
        }) else {
            return;
        };
        // Mandatory in BSI Flex 335 v2.0, as for a detection: a message without a timestamp sets
        // nothing, so a message quarantined for it cannot change what later records say.
        if !top.iter().any(|(n, raw)| matches!((n, raw), (1, Raw::Len(b)) if proto::decode(b, &TIMESTAMP, "").is_ok()))
        {
            return;
        }
        for (n, raw) in &top {
            match (n, raw) {
                (4, Raw::Len(reg)) => {
                    let Some(fields) = proto::scan(reg) else { return };
                    let mut kinds = fields.iter().filter_map(|(n, raw)| match (n, raw) {
                        (1, Raw::Len(def)) => proto::scan(def)?.iter().find_map(|(n, raw)| match (n, raw) {
                            (1, Raw::Varint(t)) => Some(*t),
                            _ => None,
                        }),
                        _ => None,
                    });
                    let modality = |t: u64| NODE_TYPES.iter().find(|(n, _)| *n == t).map_or("other", |(_, m)| m);
                    let first = kinds.next().map(modality);
                    let same = first.filter(|m| kinds.all(|t| modality(t) == *m));
                    self.0.entry(node_id.to_owned()).or_default().modality =
                        same.map_or(Tri::Unknown, |m| Tri::Present(m.to_owned()));
                }
                (6, Raw::Len(status)) => {
                    let Some(fields) = proto::scan(status) else { return };
                    let Some(loc) = fields.iter().find_map(|(n, raw)| match (n, raw) {
                        (7, Raw::Len(b)) => proto::decode(b, &LOCATION, "").ok(),
                        _ => None,
                    }) else {
                        return;
                    };
                    // The latest location, even one in units not mapped: never an older site.
                    self.0.entry(node_id.to_owned()).or_default().site = lat_lng(&loc);
                }
                _ => {}
            }
        }
    }
}

/// A location in decimal degrees as a position and its altitude; `None` in any other units or
/// without both coordinates.
fn lat_lng(loc: &Map<String, Value>) -> Option<(Position, Tri<Altitude>)> {
    // A site is used as WGS 84 when a detection is derived from it, so its datum must say so.
    let wgs84 =
        matches!(loc.get("datum").and_then(Value::as_str), Some("LOCATION_DATUM_WGS84_E" | "LOCATION_DATUM_WGS84_G"));
    if loc.get("coordinate_system").and_then(Value::as_str) != Some(LAT_LNG_DEG_M) || !wgs84 {
        return None;
    }
    let (lon, lat) = (loc.get("x")?.as_f64()?, loc.get("y")?.as_f64()?);
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    Some((Position { lat_deg: lat, lon_deg: lon }, altitude(loc)))
}

fn altitude(loc: &Map<String, Value>) -> Tri<Altitude> {
    let Some(z) = loc.get("z").and_then(Value::as_f64) else { return Tri::Absent };
    let reference = match loc.get("datum").and_then(Value::as_str) {
        Some("LOCATION_DATUM_WGS84_E") => Tri::Present("HAE".to_owned()),
        Some("LOCATION_DATUM_WGS84_G") => Tri::Present("MSL".to_owned()),
        _ => Tri::Unknown,
    };
    Tri::Present(Altitude { value_m: z, reference })
}

/// Pointers whose values a primitive carries, so they are not also extensions.
const MAPPED: &[&str] = &[
    "/timestamp",
    "/timestamp/seconds",
    "/timestamp/nanos",
    "/node_id",
    "/detection_report/object_id",
    "/detection_report/range_bearing/elevation",
    "/detection_report/range_bearing/azimuth",
    "/detection_report/range_bearing/range",
    "/detection_report/range_bearing/azimuth_error",
    "/detection_report/range_bearing/range_error",
    "/detection_report/range_bearing/coordinate_system",
    "/detection_report/range_bearing/datum",
    "/detection_report/location/x",
    "/detection_report/location/y",
    "/detection_report/location/z",
    "/detection_report/location/coordinate_system",
    "/detection_report/detection_confidence",
];

fn is_mapped(p: &str) -> bool {
    MAPPED.contains(&p) || (p.starts_with("/detection_report/classification/") && is_class_leaf(p))
}

/// `/detection_report/classification/<i>/type` or `.../confidence`.
fn is_class_leaf(p: &str) -> bool {
    let rest: Vec<&str> = p.trim_start_matches("/detection_report/classification/").split('/').collect();
    matches!(rest.as_slice(), [i, "type" | "confidence"] if i.parse::<usize>().is_ok())
}

fn parse(src: &[u8]) -> Result<Map<String, Value>, Vec<Reason>> {
    let not_mapped = |n: u32| {
        let name = CONTENT.iter().find(|(c, _)| *c == n).map_or("unknown", |(_, s)| s);
        let detail = match name {
            "registration" | "status_report" => {
                format!("a {name} is read as node state before decoding, never a record")
            }
            _ => format!("{name} is not mapped; this adapter reads detection reports"),
        };
        vec![reason(ReasonCode::NotAllowedValue, &format!("/{name}"), detail)]
    };
    if let Some(top) = proto::scan(src)
        && let Some((n, _)) = top.iter().find(|(n, _)| CONTENT.iter().any(|(c, _)| c == n) && *n != 7)
    {
        return Err(not_mapped(*n));
    }
    let msg = proto::decode(src, &MESSAGE, "")?;
    let mandatory = |p: &str| vec![reason(ReasonCode::MissingRequired, p, "mandatory in BSI Flex 335 v2.0")];
    let Some(Value::Object(dr)) = msg.get("detection_report") else { return Err(mandatory("/detection_report")) };
    for (key, at) in [("timestamp", &msg), ("node_id", &msg), ("report_id", dr), ("object_id", dr)] {
        if !at.contains_key(key) {
            let p = if std::ptr::eq(at, &msg) { format!("/{key}") } else { format!("{DR}/{key}") };
            return Err(mandatory(&p));
        }
    }
    if !(dr.contains_key("range_bearing") ^ dr.contains_key("location")) {
        return Err(mandatory("/detection_report/location"));
    }
    if let Some(Value::Object(rb)) = dr.get("range_bearing") {
        for key in ["coordinate_system", "datum"] {
            if !rb.contains_key(key) {
                return Err(mandatory(&format!("{DR}/range_bearing/{key}")));
            }
        }
        if rb["coordinate_system"] != DEGREES_M {
            return Err(vec![reason(
                ReasonCode::NotAllowedValue,
                "/detection_report/range_bearing/coordinate_system",
                format!(
                    "{} is not mapped yet; only decimal degrees and metres are, never converted",
                    rb["coordinate_system"]
                ),
            )]);
        }
    }
    if let Some(Value::Object(loc)) = dr.get("location") {
        for key in ["x", "y", "coordinate_system", "datum"] {
            if !loc.contains_key(key) {
                return Err(mandatory(&format!("{DR}/location/{key}")));
            }
        }
        if loc["coordinate_system"] != LAT_LNG_DEG_M {
            return Err(vec![reason(
                ReasonCode::NotAllowedValue,
                "/detection_report/location/coordinate_system",
                format!("{} is not mapped yet; only decimal degrees are, never converted", loc["coordinate_system"]),
            )]);
        }
    }
    for (i, c) in dr.get("classification").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if c.get("type").is_none() {
            return Err(mandatory(&format!("{DR}/classification/{i}/type")));
        }
        let deep = c["sub_class"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s["sub_class"].as_array().into_iter().flatten().any(|t| t.get("sub_class").is_some()));
        if deep {
            return Err(vec![reason(
                ReasonCode::NotAllowedValue,
                &format!("{DR}/classification/{i}/sub_class"),
                "sub-classes nested more than two levels deep are not mapped",
            )]);
        }
    }
    Ok(msg)
}

fn instant(t: &Value) -> Tri<Instant> {
    let s = t.get("seconds").and_then(Value::as_i64).unwrap_or(0);
    let ns = t.get("nanos").and_then(Value::as_i64).unwrap_or(0);
    match (u64::try_from(s), u32::try_from(ns)) {
        (Ok(s), Ok(ns)) => Instant::new(s, ns).map_or(Tri::Unknown, Tri::Present),
        _ => Tri::Unknown,
    }
}

impl Adapter for Sapient {
    fn id(&self) -> &'static str {
        "sapient"
    }
    fn content_type(&self) -> &'static str {
        "application/x-protobuf; proto=sapient_msg.bsi_flex_335_v2_0.SapientMessage"
    }
    fn public_specs(&self) -> &'static [PublicSpec] {
        SPECS
    }
    fn declaration(&self) -> &'static [u8] {
        include_bytes!("../declarations/sapient.json")
    }
    fn fields(&self) -> &'static [FieldRule] {
        FIELDS
    }

    fn decode(&self, src: &[u8], ctx: &Context) -> Result<Vec<Decoded>, Vec<Reason>> {
        let msg = parse(src)?;
        let dr = msg["detection_report"].as_object().cloned().unwrap_or_default();
        let observed_at = instant(&msg["timestamp"]);
        if !matches!(observed_at, Tri::Present(_)) {
            return Err(vec![reason(ReasonCode::OutOfRange, "/timestamp/seconds", "before 1970 or out of range")]);
        }
        let node_id = msg["node_id"].as_str().unwrap_or_default().to_owned();
        let object_id = dr["object_id"].as_str().unwrap_or_default().to_owned();
        let node = ctx.sapient_nodes.0.get(&node_id).cloned().unwrap_or_default();
        let num = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);

        let (mut bearing, mut range) = (Tri::Absent, Tri::Absent);
        if let Some(Value::Object(rb)) = dr.get("range_bearing") {
            let datum = rb["datum"].as_str().unwrap_or_default();
            let reference = RB_DATUMS.iter().position(|d| *d == datum).and_then(|i| BEARING_REFS[i]);
            if let Some(az) = num(rb, "azimuth") {
                bearing = Tri::Present(Bearing {
                    azimuth_deg: az,
                    reference: reference.map_or(Tri::Unknown, |r| Tri::Present(r.to_owned())),
                    elevation_deg: num(rb, "elevation").map_or(Tri::Absent, Tri::Present),
                    error: num(rb, "azimuth_error")
                        .map_or(Tri::Absent, |v| Tri::Present(AngleError { value_deg: v, metric: Tri::Unknown })),
                });
            }
            if let Some(r) = num(rb, "range") {
                range = Tri::Present(Range {
                    value_m: r,
                    error: num(rb, "range_error")
                        .map_or(Tri::Absent, |v| Tri::Present(LengthError { value_m: v, metric: Tri::Unknown })),
                });
            }
        }
        let classes: Vec<Class> = dr
            .get("classification")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|c| Class {
                label: c["type"].as_str().unwrap_or_default().to_owned(),
                taxonomy: Tri::Present(TAXONOMY.to_owned()),
                confidence: c.get("confidence").and_then(Value::as_f64).map_or(Tri::Absent, Tri::Present),
            })
            .collect();
        let (position, site_altitude) = match &node.site {
            Some((p, a)) => (Tri::Present(p.clone()), a.clone()),
            None => (Tri::Absent, Tri::Absent),
        };
        let located = matches!(position, Tri::Present(_));
        let detection = Detection {
            modality: node.modality.clone(),
            sensor: Tri::Present(Sensor {
                id: Tri::Present(node_id.clone()),
                position,
                position_source: if located { Tri::Unknown } else { Tri::Absent },
                altitude: site_altitude,
                heading: Tri::Absent,
            }),
            bearing,
            range,
            signal: Tri::Absent,
            classes: if classes.is_empty() { Tri::Absent } else { Tri::Present(classes) },
            classifier: Tri::Absent,
        };

        let mut derived: Vec<Hop> = vec![];
        let space = match dr.get("location") {
            Some(Value::Object(loc)) => {
                // Both are mandatory, checked by parse.
                let (lon, lat) = (num(loc, "x").unwrap_or_default(), num(loc, "y").unwrap_or_default());
                let datum = match loc["datum"].as_str() {
                    Some("LOCATION_DATUM_UNSPECIFIED") => Tri::Unknown,
                    _ => Tri::Present("WGS84".into()),
                };
                Tri::Present(Space {
                    datum,
                    position: Tri::Present(Position { lat_deg: lat, lon_deg: lon }),
                    altitude: altitude(loc),
                    course: Tri::Absent,
                    speed_mps: Tri::Absent,
                })
            }
            _ => match derive::range_bearing_to_position(self, &detection) {
                Some((position, hop)) => {
                    derived.push(hop);
                    Tri::Present(Space {
                        datum: Tri::Present("WGS84".into()),
                        position: Tri::Present(position),
                        altitude: Tri::Absent,
                        course: Tri::Absent,
                        speed_mps: Tri::Absent,
                    })
                }
                None => Tri::Absent,
            },
        };
        let uncertainty = match dr.get("detection_confidence").and_then(Value::as_f64) {
            Some(c) => Tri::Present(Uncertainty {
                cep_m: Tri::Absent,
                covariance_enu_m2: Tri::Absent,
                confidence: Tri::Present(c),
                stale: Tri::Absent,
            }),
            None => Tri::Absent,
        };
        // The datum, elevation and errors ride on the bearing or the range; without it they
        // are carried as extensions.
        let rb = "/detection_report/range_bearing";
        let unmapped: Vec<String> = match (&detection.bearing, &detection.range) {
            (Tri::Absent, Tri::Absent) => vec!["datum", "elevation", "azimuth_error", "range_error"],
            (Tri::Absent, _) => vec!["datum", "elevation", "azimuth_error"],
            (_, Tri::Absent) => vec!["range_error"],
            _ => vec![],
        }
        .into_iter()
        .map(|k| format!("{rb}/{k}"))
        .collect();
        let mut leaves = vec![];
        proto::leaves(&msg, &MESSAGE, "", &mut leaves);
        let extensions = leaves.into_iter().filter(|(p, _)| !is_mapped(p) || unmapped.contains(p)).collect();
        let rec = Record {
            entity_id: format!("sapient:{node_id}:{object_id}"),
            kind: "observation",
            native_id: object_id,
            observed_at,
            source_clock: Tri::Absent,
            valid_until: Tri::Absent,
            space,
            uncertainty,
            detection: Tri::Present(detection),
            derived,
            originator: Tri::Present(format!("sapient:{node_id}")),
            extensions,
        };
        Ok(vec![Decoded::Envelope(build::envelope(self, ctx, src, 0, rec))])
    }

    fn encode(&self, envelopes: &[Envelope]) -> Result<Vec<u8>, Vec<Reason>> {
        let [env] = envelopes else {
            return Err(vec![reason(ReasonCode::BadFormat, "", "a SAPIENT message is one envelope")]);
        };
        let err = |p: &str, detail: &str| vec![reason(ReasonCode::MissingRequired, p, detail)];
        let mut tree = Map::new();
        for (p, v) in &env.payload.extensions {
            proto::insert(&mut tree, p, v.clone());
        }
        let Tri::Present(t) = env.time.observed_at else { return Err(err("/time/observed_at", "the timestamp")) };
        // The timestamp is mandatory even at the epoch, where both its fields are zero.
        tree.insert("timestamp".into(), json!({}));
        if t.s != 0 {
            proto::insert(&mut tree, "/timestamp/seconds", json!(t.s));
        }
        if t.ns != 0 {
            proto::insert(&mut tree, "/timestamp/nanos", json!(t.ns));
        }
        let Tri::Present(originator) = &env.provenance.originator else {
            return Err(err("/provenance/originator", "the node"));
        };
        let node_id =
            originator.strip_prefix("sapient:").ok_or_else(|| err("/provenance/originator", "sapient:<node>"))?;
        proto::insert(&mut tree, "/node_id", json!(node_id));
        let object_id = build::native_id(env, self.id()).map_err(|r| vec![r])?;
        proto::insert(&mut tree, "/detection_report/object_id", json!(object_id));
        if let Tri::Present(u) = &env.uncertainty
            && let Tri::Present(c) = u.confidence
        {
            proto::insert(&mut tree, "/detection_report/detection_confidence", json!(c));
        }
        let Tri::Present(d) = &env.detection else { return Err(err("/detection", "a detection report")) };
        let derived = env.provenance.chain.iter().any(|h| h.step == derive::RANGE_BEARING_STEP);
        match (&env.space, derived) {
            (Tri::Present(s), false) => {
                let Tri::Present(p) = &s.position else { return Err(err("/space/position", "the location")) };
                proto::insert(&mut tree, "/detection_report/location/x", json!(p.lon_deg));
                proto::insert(&mut tree, "/detection_report/location/y", json!(p.lat_deg));
                if let Tri::Present(a) = &s.altitude {
                    proto::insert(&mut tree, "/detection_report/location/z", json!(a.value_m));
                }
                proto::insert(&mut tree, "/detection_report/location/coordinate_system", json!(LAT_LNG_DEG_M));
            }
            _ => {
                let rb = "/detection_report/range_bearing";
                proto::insert(&mut tree, &format!("{rb}/coordinate_system"), json!(DEGREES_M));
                if let Tri::Present(b) = &d.bearing {
                    let mut datum = RB_DATUMS[0];
                    proto::insert(&mut tree, &format!("{rb}/azimuth"), json!(b.azimuth_deg));
                    if let Tri::Present(e) = b.elevation_deg {
                        proto::insert(&mut tree, &format!("{rb}/elevation"), json!(e));
                    }
                    if let Tri::Present(e) = &b.error {
                        proto::insert(&mut tree, &format!("{rb}/azimuth_error"), json!(e.value_deg));
                    }
                    if let Tri::Present(r) = &b.reference {
                        let i = BEARING_REFS.iter().position(|x| *x == Some(r.as_str()));
                        datum = RB_DATUMS[i.ok_or_else(|| err("/detection/bearing/reference", "a SAPIENT datum"))?];
                    }
                    proto::insert(&mut tree, &format!("{rb}/datum"), json!(datum));
                }
                if let Tri::Present(r) = &d.range {
                    proto::insert(&mut tree, &format!("{rb}/range"), json!(r.value_m));
                    if let Tri::Present(e) = &r.error {
                        proto::insert(&mut tree, &format!("{rb}/range_error"), json!(e.value_m));
                    }
                }
            }
        }
        if let Tri::Present(classes) = &d.classes {
            for (i, c) in classes.iter().enumerate() {
                proto::insert(&mut tree, &format!("{DR}/classification/{i}/type"), json!(c.label));
                if let Tri::Present(conf) = c.confidence {
                    proto::insert(&mut tree, &format!("{DR}/classification/{i}/confidence"), json!(conf));
                }
            }
        }
        let out = proto::encode(&tree, &MESSAGE, "")?;
        parse(&out)?;
        Ok(out)
    }

    fn source_fields(&self, src: &[u8]) -> Result<Vec<(String, String)>, Vec<Reason>> {
        let msg = parse(src)?;
        let mut leaves = vec![];
        proto::leaves(&msg, &MESSAGE, "", &mut leaves);
        Ok(leaves
            .into_iter()
            .map(|(p, v)| {
                let text = match v {
                    Value::String(s) => s,
                    v => v.to_string(),
                };
                (p, text)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A length-delimited protobuf field: key, length, bytes.
    fn len(field: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![field << 3 | 2];
        let mut n = body.len();
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(body);
        out
    }

    /// A status report from node `n1` at 1, 2 (degrees, `x` the longitude) in `system` and `datum`.
    fn status(system: u8, datum: u8) -> Vec<u8> {
        let mut loc = vec![1 << 3 | 1];
        loc.extend(1.0f64.to_le_bytes());
        loc.push(2 << 3 | 1);
        loc.extend(2.0f64.to_le_bytes());
        loc.extend([7 << 3, system, 8 << 3, datum]);
        let mut unit = len(1, &[1 << 3, 1]);
        unit.extend(len(2, b"n1"));
        unit.extend(len(6, &len(7, &loc)));
        unit
    }

    #[test]
    fn a_location_in_units_not_mapped_clears_the_nodes_site() {
        let mut nodes = Nodes::default();
        nodes.read(&status(1, 1));
        let site = nodes.0["n1"].site.clone().expect("decimal degrees are read");
        assert_eq!(site.0, Position { lat_deg: 2.0, lon_deg: 1.0 });
        nodes.read(&status(5, 1));
        assert_eq!(nodes.0["n1"].site, None, "a UTM location leaves no older site to derive from");
    }

    #[test]
    fn a_site_with_its_datum_unspecified_is_not_derived_from() {
        let mut nodes = Nodes::default();
        nodes.read(&status(1, 0));
        assert_eq!(nodes.0["n1"].site, None, "an unknown datum is not taken as WGS 84");
    }

    #[test]
    fn a_status_report_with_no_timestamp_sets_no_site() {
        let mut nodes = Nodes::default();
        nodes.read(&status(1, 1)[4..]);
        assert_eq!(nodes.0.get("n1"), None, "the message is refused, so it says nothing of the node");
    }

    #[test]
    fn a_detection_at_the_epoch_round_trips() {
        let ctx = Context::from_json(include_bytes!("../../fixtures/adapters/context.json")).expect("context");
        let src = include_bytes!("../../fixtures/adapters/sapient/in/radar-range-bearing-true.bin");
        let reg = pidgin_core::Registry::from_json(include_bytes!("../../spec/v0/examples/registry.fictional.json"))
            .expect("registry");
        let [Decoded::Envelope(v)] = &Sapient.decode(src, &ctx).expect("accepted")[..] else { panic!("an envelope") };
        let mut env = Envelope::from_value(v, &reg).expect("valid");
        env.time.observed_at = Tri::Present(Instant { s: 0, ns: 0 });
        let out = Sapient.encode(&[env]).expect("the mandatory timestamp is written, empty");
        assert!(parse(&out).expect("valid").contains_key("timestamp"));
    }

    #[test]
    fn sub_classes_nested_past_the_limit_are_refused_before_they_are_read() {
        let mut msg = vec![];
        for _ in 0..1000 {
            msg = len(4, &msg);
        }
        let r = proto::decode(&msg, &SUB_CLASS, "").expect_err("refused");
        assert_eq!(r[0].code, ReasonCode::BadFormat);
        assert!(r[0].detail.contains("nested more than"), "{r:?}");
    }
}
