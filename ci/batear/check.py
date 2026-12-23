"""Check the Batear adapters against what Batear's own firmware wrote: every fixture comes from
the firmware's JSON writers, run by ci/batear/oracle.py on known frames, which also write each
frame's true loudness and pitch to truth.json. Every expected report is compared with the
payload as Python's json reads it and with that truth.

    python3 ci/batear/check.py <oracle output dir>

Run from the repository root. Exit 1 on any mismatch. The rules:

- Only an alarm is a detection: a gateway status with `"event": "alarm"`, or a wired status
  with `drone_detected` true. Anything else is quarantined.
- The pitch is the true dominant frequency (bin x 15.625 Hz), unknown at bin 0 or 255.
- The loudness L in dBFS brackets the true level, L <= dBFS < L + 1, since the firmware cuts it
  to a whole decibel; unknown when the firmware wrote 0.
- The wired harmonic score is the class confidence; the gateway's firmware version is the
  classifier's. The detector is the sensor, at the site the context declares for it.
- Every other key is carried in the record's extensions with its value.
"""

import glob
import json
import os
import sys

MAPPED = {"drone_detected", "detector_id", "rms_db", "f0_bin", "confidence", "fw_version", "event"}


def main(oracle_dir):
    with open(f"{oracle_dir}/truth.json") as f:
        truth = json.load(f)
    with open("fixtures/adapters/context.sites.json") as f:
        sites = json.load(f)["sensor_sites"]
    fail, n = [], 0
    for adapter in ("batear", "batear-wired"):
        for path in sorted(glob.glob(f"fixtures/adapters/{adapter}/in/*.json")):
            n += 1
            name = os.path.basename(path)
            with open(path) as f:
                src = json.load(f)
            with open(f"fixtures/adapters/{adapter}/expected/{name}") as f:
                outcomes = json.load(f)["outcomes"]
            t = truth[name]
            alarm = src.get("event") == "alarm" if adapter == "batear" else src["drone_detected"] is True
            got = [o["outcome"] for o in outcomes]
            if got != ["accepted" if alarm else "quarantined"]:
                fail.append(f"{adapter}/{name}: Pidgin {got}, the payload is {'an alarm' if alarm else 'no alarm'}")
                continue
            if not alarm:
                continue
            env = outcomes[0]["envelope"]
            d = env["detection"]
            unit = f"batear:{src['detector_id']}"
            sig = d["signal"]
            level = sig["level"]
            if src["rms_db"] == 0:
                level_ok = level == {"$unknown": True}
            else:
                level_ok = level["reference"] == "dBFS" and level["value_db"] <= t["dbfs"] < level["value_db"] + 1
            if not level_ok:
                fail.append(f"{adapter}/{name}: level {level}, true {t['dbfs']} dBFS")
            want_hz = {"$unknown": True} if src["f0_bin"] in (0, 255) else t["f0_hz"]
            if sig["center_freq_hz"] != want_hz:
                fail.append(f"{adapter}/{name}: pitch {sig['center_freq_hz']}, true {want_hz} Hz")
            cls = d["classes"]
            want_cls = [{"label": "drone_detected", "taxonomy": "Batear",
                         **({"confidence": src["confidence"]} if "confidence" in src else {})}]
            if cls != want_cls:
                fail.append(f"{adapter}/{name}: classes {cls}, from the payload {want_cls}")
            want_classifier = {"name": "Batear", **({"version": src["fw_version"]} if "fw_version" in src else {})}
            if d["classifier"] != want_classifier:
                fail.append(f"{adapter}/{name}: classifier {d['classifier']}, from the payload {want_classifier}")
            sensor = d["sensor"]
            site = sites.get(unit)
            have_site = None if sensor.get("position_source") != "configured" else \
                {**sensor["position"], **({"altitude": sensor["altitude"]} if "altitude" in sensor else {})}
            if env["identity"]["entity_id"] != unit or sensor["id"] != unit or have_site != site:
                fail.append(f"{adapter}/{name}: entity {env['identity']['entity_id']}, sensor {sensor}; "
                            f"the payload names {unit}, declared at {site}")
            ext = env["payload"].get("extensions", {})
            for k, v in src.items():
                if k not in MAPPED and ext.get(f"/{k}") != v:
                    fail.append(f"{adapter}/{name}: /{k} in the extensions {ext.get(f'/{k}')!r}, in the payload {v!r}")
    print(f"batear: {n} payloads written by the firmware, {len(fail)} mismatches")
    for f in fail:
        print("FAIL", f)
    return 1 if fail else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
