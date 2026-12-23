"""Check the SAPIENT adapter against Dstl's own code: every fixture read by Google's protobuf
library with Dstl's compiled BSI Flex 335 v2.0 schema and checked by the Apex SAPIENT
Middleware's validator, and every accepted record's mapped values compared with what those
libraries read from the same bytes.

    PYTHONPATH=<Apex-SAPIENT-Middleware checkout> python3 ci/sapient/check.py

Run from the repository root. Exit 1 on any mismatch. The rules:

- A message Dstl's validator finds fault with is quarantined by Pidgin.
- A message Pidgin accepts passes Dstl's validator, and each mapped value in its record is the
  value protobuf reads: time, node, object, location (x the longitude), bearing, range, errors,
  datum, confidence and classes.
- A message Pidgin quarantines that Dstl's validator passes is listed, with Pidgin's reason, so
  every refusal of valid SAPIENT is in the log for review.
"""

import json
import math
import struct
import sys

from google.protobuf.message import DecodeError
from sapient_apex_server.validate_proto import ValidationOptions, Validator
from sapient_msg.bsi_flex_335_v2_0.sapient_message_pb2 import SapientMessage

VALIDATOR = Validator(ValidationOptions.from_config_dict({
    "validationTypes": [
        "mandatory_fields_present",
        "mandatory_oneof_present",
        "mandatory_repeated_present",
        "no_unknown_fields",
        "no_unknown_enum_values",
        "id_format_valid",
    ],
    "strictIdFormat": True,
}))
REFERENCE = {
    "RANGE_BEARING_DATUM_TRUE": "true",
    "RANGE_BEARING_DATUM_MAGNETIC": "magnetic",
    "RANGE_BEARING_DATUM_GRID": "grid",
    "RANGE_BEARING_DATUM_PLATFORM": "sensor",
    "RANGE_BEARING_DATUM_UNSPECIFIED": {"$unknown": True},
}
ALTITUDE_REFERENCE = {"LOCATION_DATUM_WGS84_E": "HAE", "LOCATION_DATUM_WGS84_G": "MSL"}


def f32(x):
    """A float field's value as the 32 bits on the wire hold it."""
    return struct.unpack("<f", struct.pack("<f", x))[0]


def same32(a, b):
    return f32(a) == f32(b)


def enum_name(msg, field):
    return msg.DESCRIPTOR.fields_by_name[field].enum_type.values_by_number[getattr(msg, field)].name


def compare(env, m):
    """Each mapped value in the record against what protobuf read. Returns the mismatches."""
    bad = []

    def want(name, got, expected):
        if got != expected:
            bad.append(f"{name}: record has {got!r}, protobuf reads {expected!r}")

    dr = m.detection_report
    want("time.observed_at", env["time"]["observed_at"], {"s": m.timestamp.seconds, "ns": m.timestamp.nanos})
    want("provenance.originator", env["provenance"]["originator"], f"sapient:{m.node_id}")
    want("identity.native_id", env["identity"]["crosswalk"][0]["native_id"], dr.object_id)
    want("identity.kind", env["identity"]["kind"], "observation")
    det = env["detection"]
    want("detection.sensor.id", det["sensor"]["id"], m.node_id)
    if dr.HasField("detection_confidence"):
        c = env["uncertainty"]["confidence"]
        if not same32(c, dr.detection_confidence):
            bad.append(f"uncertainty.confidence: {c} is not the float {dr.detection_confidence}")
    else:
        want("uncertainty", env.get("uncertainty"), None)
    classes = det.get("classes", [])
    want("detection.classes count", len(classes), len(dr.classification))
    for i, (got, c) in enumerate(zip(classes, dr.classification)):
        want(f"detection.classes/{i}/label", got["label"], c.type)
        if c.HasField("confidence"):
            if not same32(got["confidence"], c.confidence):
                bad.append(f"detection.classes/{i}/confidence: {got['confidence']} is not {c.confidence}")
        else:
            want(f"detection.classes/{i}/confidence", got.get("confidence"), None)
    if dr.HasField("location"):
        loc = dr.location
        pos = env["space"]["position"]
        want("space.position.lon_deg (x)", pos["lon_deg"], loc.x)
        want("space.position.lat_deg (y)", pos["lat_deg"], loc.y)
        if loc.HasField("z"):
            alt = env["space"]["altitude"]
            want("space.altitude.value_m (z)", alt["value_m"], loc.z)
            want("space.altitude.reference", alt["reference"],
                 ALTITUDE_REFERENCE.get(enum_name(loc, "datum"), {"$unknown": True}))
        want("detection.bearing", det.get("bearing"), None)
    else:
        rb = dr.range_bearing
        b = det.get("bearing")
        if rb.HasField("azimuth"):
            want("detection.bearing.azimuth_deg", b["azimuth_deg"], rb.azimuth)
            want("detection.bearing.reference", b["reference"], REFERENCE[enum_name(rb, "datum")])
            want("detection.bearing.elevation_deg", b.get("elevation_deg"), rb.elevation if rb.HasField("elevation") else None)
            err = b.get("error", {}).get("value_deg")
            want("detection.bearing.error", err, rb.azimuth_error if rb.HasField("azimuth_error") else None)
        else:
            want("detection.bearing", b, None)
        r = det.get("range")
        if rb.HasField("range"):
            want("detection.range.value_m", r["value_m"], rb.range)
            want("detection.range.error", r.get("error", {}).get("value_m"),
                 rb.range_error if rb.HasField("range_error") else None)
        else:
            want("detection.range", r, None)
    return bad


def main():
    manifest = json.load(open("fixtures/manifest.json", encoding="utf-8"))
    failed = checked = refused_valid = 0
    for e in manifest["fixtures"]:
        if e.get("adapter") != "sapient":
            continue
        path = e["path"]
        src = open(f"fixtures/{path}", "rb").read()
        report = json.load(open(f"fixtures/{e['expect']['output']}", encoding="utf-8"))
        outcome = report["outcomes"][0]
        try:
            m = SapientMessage.FromString(src)
            errors = []
            VALIDATOR.validate_sapient_message(m, None, errors)
            faults = [err.full_str() for err in errors]
        except DecodeError as err:
            m, faults = None, [f"protobuf cannot read it: {err}"]
        checked += 1
        if faults and outcome["outcome"] == "accepted":
            print(f"FAIL {path}: Pidgin accepted a message Dstl's validator rejects: {faults}")
            failed += 1
        elif outcome["outcome"] == "accepted":
            bad = compare(outcome["envelope"], m)
            for b in bad:
                print(f"FAIL {path}: {b}")
            failed += bool(bad)
        elif not faults:
            reasons = "; ".join(f"{r['path']}: {r['detail']}" for r in outcome["reasons"])
            print(f"note {path}: valid SAPIENT, quarantined by Pidgin: {reasons}")
            refused_valid += 1
        else:
            print(f"ok   {path}: both reject ({faults[0]})")
    print(f"{checked} SAPIENT fixtures checked against Dstl's protobuf schema and validator; "
          f"{refused_valid} valid ones quarantined by Pidgin and listed; {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
