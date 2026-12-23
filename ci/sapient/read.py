"""Read SAPIENT units with Dstl's code, for ci/tak_check.py and ci/zmeta_check.py.

Each unit is one BSI Flex 335 v2.0 SapientMessage, parsed by Google's protobuf library with
Dstl's compiled schema (the Apex SAPIENT Middleware's sapient_msg package, on PYTHONPATH) and
checked by Apex's validator. Registrations and status reports update the node state that later
detection reports from the same node are read against, as a SAPIENT fusion node keeps it. A
target position Pidgin computes from range and bearing is computed here by GeographicLib's
geodesic Direct, not by Pidgin's code. Pidgin's own output is never read.

read() returns None for a unit Pidgin must quarantine whole (unreadable, faulted by Dstl's
validator, node state, or a form Pidgin does not map), else one detection as a dict.
"""

import math

from geographiclib.geodesic import Geodesic
from sapient_apex_server.validate_proto import ValidationOptions, Validator
from sapient_msg.bsi_flex_335_v2_0.sapient_message_pb2 import SapientMessage

VALIDATOR = Validator(ValidationOptions.from_config_dict({
    "validationTypes": ["mandatory_fields_present", "mandatory_oneof_present", "mandatory_repeated_present",
                        "no_unknown_fields", "no_unknown_enum_values", "id_format_valid"],
    "strictIdFormat": True,
}))
NODE_TYPES = {"NODE_TYPE_RADAR": "radar", "NODE_TYPE_ACOUSTIC": "acoustic", "NODE_TYPE_PASSIVE_RF": "rf",
              "NODE_TYPE_CAMERA": "eo", "NODE_TYPE_SEISMIC": "seismic"}
ALTITUDE = {"LOCATION_DATUM_WGS84_E": "HAE", "LOCATION_DATUM_WGS84_G": "MSL"}
BEARING = {"RANGE_BEARING_DATUM_TRUE": "true", "RANGE_BEARING_DATUM_MAGNETIC": "magnetic",
           "RANGE_BEARING_DATUM_GRID": "grid", "RANGE_BEARING_DATUM_PLATFORM": "sensor"}


def enum(msg, field):
    return msg.DESCRIPTOR.fields_by_name[field].enum_type.values_by_number[getattr(msg, field)].name


def lat_lng(loc):
    """(lat, lon, altitude or None, its reference) of a decimal-degree location, or None."""
    if enum(loc, "coordinate_system") != "LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M":
        return None
    alt = loc.z if loc.HasField("z") else None
    return loc.y, loc.x, alt, ALTITUDE.get(enum(loc, "datum"))


def read(raw, nodes):
    m = SapientMessage.FromString(raw)
    errors = []
    VALIDATOR.validate_sapient_message(m, None, errors)
    if errors:
        return None
    node = nodes.setdefault(m.node_id, {"modality": None, "sensor": None})
    content = m.WhichOneof("content")
    if content == "registration":
        kinds = {NODE_TYPES.get(enum(n, "node_type"), "other") for n in m.registration.node_definition}
        node["modality"] = kinds.pop() if len(kinds) == 1 else None
        return None
    if content == "status_report":
        if m.status_report.HasField("node_location"):
            node["sensor"] = lat_lng(m.status_report.node_location)
        return None
    if content != "detection_report":
        return None
    dr = m.detection_report
    for c in dr.classification:
        if any(len(s.sub_class) and any(len(t.sub_class) for t in s.sub_class) for s in c.sub_class):
            return None  # sub-classes more than two levels deep are not mapped
    det = {
        "uid": f"sapient:{m.node_id}:{dr.object_id}",
        "time_ms": m.timestamp.seconds * 1000 + m.timestamp.nanos // 1_000_000,
        "time_ns": m.timestamp.seconds * 10**9 + m.timestamp.nanos,
        "modality": node["modality"],
        "sensor": node["sensor"],
        "classes": [(c.type, c.confidence if c.HasField("confidence") else None) for c in dr.classification],
        "target": None, "derived": False, "bearing": None, "range": None,
    }
    if dr.HasField("location"):
        det["target"] = lat_lng(dr.location)
        if det["target"] is None:
            return None  # UTM is not mapped, never converted
        return det
    rb = dr.range_bearing
    if enum(rb, "coordinate_system") != "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M":
        return None  # radians and kilometres are not mapped, never converted
    if rb.HasField("azimuth"):
        if not 0 <= rb.azimuth < 360:
            return None
        det["bearing"] = {"az": rb.azimuth, "reference": BEARING.get(enum(rb, "datum")),
                          "el": rb.elevation if rb.HasField("elevation") else None,
                          "error": rb.azimuth_error if rb.HasField("azimuth_error") else None}
    if rb.HasField("range"):
        det["range"] = rb.range
    b, s = det["bearing"], det["sensor"]
    if b and b["reference"] == "true" and det["range"] is not None and s:
        g = Geodesic.WGS84.Direct(s[0], s[1], b["az"], det["range"] * math.cos(math.radians(b["el"] or 0.0)))
        det["target"], det["derived"] = (g["lat2"], g["lon2"], None, None), True
    return det
