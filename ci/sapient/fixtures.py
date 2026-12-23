"""Write the SAPIENT adapter's fixtures: BSI Flex 335 v2.0 messages in the protobuf wire format.

Not run by CI: run it by hand to regenerate the fixtures, then review the diff. Every message
is built and serialized by Google's protobuf library from Dstl's own compiled schema (the
sapient_msg package of Dstl's Apex SAPIENT Middleware, Apache-2.0), never by Pidgin's encoder,
so the bytes are an outside reference. The harness-* files are the samples Dstl's BSI Flex 335
v2 test harness ships (Default.*.json, Apache-2.0), serialized as they are; the rest are
synthetic, written for this repo.

    PYTHONPATH=<Apex-SAPIENT-Middleware checkout> python3 ci/sapient/fixtures.py \
        <BSI-Flex-335-v2-Test-Harness checkout> fixtures/adapters/sapient/in
"""

import copy
import json
import os
import sys

from google.protobuf.json_format import ParseDict
from sapient_msg.bsi_flex_335_v2_0.sapient_message_pb2 import SapientMessage

SAMPLES = "SapientAsmSimulator/SapientAsmSimulator"
NODE = "6f1c2a3e-8b4d-4e5f-9a6b-7c8d9e0f1a2b"
# 2026-12-19T00:00:00.25Z.
TS = "2026-12-19T00:00:00.250Z"


def message(content, node=NODE, ts=TS):
    return {"timestamp": ts, "nodeId": node, **content}


def range_bearing(**over):
    rb = {
        "azimuth": 45.0,
        "range": 1500.0,
        "elevation": 2.0,
        "azimuthError": 1.5,
        "rangeError": 10.0,
        "elevationError": 0.5,
        "coordinateSystem": "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M",
        "datum": "RANGE_BEARING_DATUM_TRUE",
    }
    rb.update(over)
    return {k: v for k, v in rb.items() if v is not None}


def detection(location, **over):
    d = {
        "reportId": "01JFX0000000000000000000R1",
        "objectId": "01JFX0000000000000000000B1",
        "detectionConfidence": 0.9,
        "classification": [{"type": "UAV", "confidence": 0.8}],
        **location,
    }
    d.update(over)
    return {"detectionReport": {k: v for k, v in d.items() if v is not None}}


def write(out, name, msg):
    with open(os.path.join(out, name), "wb") as f:
        f.write(msg if isinstance(msg, bytes) else ParseDict(msg, SapientMessage()).SerializeToString())


def main(harness, out):
    os.makedirs(out, exist_ok=True)
    samples = os.path.join(harness, SAMPLES)

    def sample(name):
        with open(os.path.join(samples, f"Default.{name}.json"), encoding="utf-8") as f:
            return json.load(f)

    # Dstl's samples as they are: a UTM detection (with lat/lon numbers in x and y), a
    # registration, a status report, an alert.
    write(out, "harness-detection-report-utm.bin", sample("DetectionReport"))
    write(out, "harness-registration.bin", sample("Registration"))
    write(out, "harness-status-report.bin", sample("StatusReport"))
    write(out, "harness-alert.bin", sample("Alert"))

    # Dstl's sample detection with its location in decimal degrees, x the longitude as
    # location.proto says: every field of a detection report, mapped or carried.
    full = sample("DetectionReport")
    loc = full["detectionReport"]["location"]
    loc.update({"x": -1.82237671048, "y": 51.1739726374, "coordinateSystem": "LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M"})
    del loc["utmZone"]
    write(out, "every-field-lat-lng.bin", full)
    geoid = copy.deepcopy(full)
    geoid["detectionReport"]["location"]["datum"] = "LOCATION_DATUM_WGS84_G"
    write(out, "location-geoid-altitude.bin", geoid)

    # A radar node: its registration and status report come first in the feed (names sort
    # before radar-*), so its detections carry the radar modality and the node's location.
    seconds = {"units": "TIME_UNITS_SECONDS", "value": 10}
    true_m = {"rangeBearingUnits": "RANGE_BEARING_COORDINATE_SYSTEM_DEGREES_M", "rangeBearingDatum": "RANGE_BEARING_DATUM_TRUE"}
    reg = {"registration": {
        "nodeDefinition": [{"nodeType": "NODE_TYPE_RADAR"}],
        "icdVersion": "BSI Flex 335 v2.0",
        "name": "Synthetic radar",
        "shortName": "radar",
        "capabilities": [{"category": "Detection", "type": "Range", "value": "5000", "units": "m"}],
        "statusDefinition": {"statusInterval": seconds},
        "modeDefinition": [{
            "modeName": "Default",
            "modeType": "MODE_TYPE_PERMANENT",
            "settleTime": seconds,
            "detectionDefinition": [{"locationType": true_m}],
            "task": {"regionDefinition": {"regionType": ["REGION_TYPE_AREA_OF_INTEREST"], "regionArea": [true_m]}},
        }],
        "configData": [{"manufacturer": "Synthetic", "model": "Radar"}],
    }}
    write(out, "node-radar-registration.bin", message(reg))
    status = {"statusReport": {"reportId": "01JFX0000000000000000000S1", "system": "SYSTEM_OK", "info": "INFO_NEW",
                               "mode": "Default",
                               "nodeLocation": {"x": -157.9, "y": 21.3, "z": 12.0,
                                                "coordinateSystem": "LOCATION_COORDINATE_SYSTEM_LAT_LNG_DEG_M",
                                                "datum": "LOCATION_DATUM_WGS84_E"}}}
    write(out, "node-radar-status.bin", message(status))

    write(out, "radar-range-bearing-true.bin", message(detection({"rangeBearing": range_bearing()})))
    write(out, "radar-range-bearing-platform.bin",
          message(detection({"rangeBearing": range_bearing(datum="RANGE_BEARING_DATUM_PLATFORM")})))
    write(out, "radar-bearing-datum-unspecified.bin",
          message(detection({"rangeBearing": range_bearing(datum="RANGE_BEARING_DATUM_UNSPECIFIED")})))
    write(out, "radar-range-only.bin",
          message(detection({"rangeBearing": range_bearing(azimuth=None, azimuthError=None, elevation=None,
                                                           elevationError=None)})))
    write(out, "radar-bearing-only-true.bin",
          message(detection({"rangeBearing": range_bearing(range=None, rangeError=None)})))
    write(out, "radar-bearing-only-no-error.bin",
          message(detection({"rangeBearing": range_bearing(range=None, rangeError=None, azimuthError=None)})))
    write(out, "radar-no-classification.bin",
          message(detection({"rangeBearing": range_bearing()}, classification=None, detectionConfidence=None)))

    # A node never registered: its detections' modality is unknown.
    write(out, "unregistered-node.bin",
          message(detection({"rangeBearing": range_bearing()}), node="0b6e3d1f-2a4c-4d8e-9f10-1a2b3c4d5e6f"))

    # Quarantined.
    write(out, "range-bearing-radians.bin",
          message(detection({"rangeBearing": range_bearing(coordinateSystem="RANGE_BEARING_COORDINATE_SYSTEM_RADIANS_M",
                                                           azimuth=0.785)})))
    write(out, "azimuth-negative.bin", message(detection({"rangeBearing": range_bearing(azimuth=-10.0)})))
    write(out, "object-id-missing.bin", message(detection({"rangeBearing": range_bearing()}, objectId=None)))
    write(out, "datum-missing.bin", message(detection({"rangeBearing": range_bearing(datum=None)})))
    write(out, "sub-class-three-deep.bin", message(detection({"rangeBearing": range_bearing()}, classification=[
        {"type": "Vehicle", "subClass": [{"type": "Land", "level": 1, "subClass": [
            {"type": "Tracked", "level": 2, "subClass": [{"type": "Tank", "level": 3}]}]}]}])))
    ok = ParseDict(message(detection({"rangeBearing": range_bearing()})), SapientMessage()).SerializeToString()
    # Field 99, a varint, that BSI Flex 335 v2.0 does not define.
    write(out, "undefined-field.bin", ok + bytes([0x98, 0x06, 0x01]))
    write(out, "truncated.bin", ok[:-3])


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
