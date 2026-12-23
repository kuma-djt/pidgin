"""Check the VolAnti adapter against VolAnti's own packet code: every fixture parsed by the
firmware's `lora_pkt_parse` (ci/volanti/oracle.c, built by ci/volanti/fetch.sh), and every
expected report compared with what it reads from the same bytes.

    python3 ci/volanti/check.py <oracle binary>

Run from the repository root. Exit 1 on any mismatch. The rules:

- A packet the firmware refuses (length, magic, version, CRC, relayed) is quarantined.
- A packet it parses is quarantined when it is a drill (TEST) or a link test, or its tier is not
  1 to 4; any other is accepted.
- An accepted record names the unit as the firmware's screen does (N-%04X), at the site the
  context declares for it, with its tier as the class, and carries seq, epoch, score, threshold
  and the reserved bytes as the firmware reads them.
"""

import glob
import json
import os
import subprocess
import sys

TEST, LINK = 0x01, 0x06
TIERS = ["V1", "T2", "T3", "T4"]


def main(oracle):
    with open("fixtures/adapters/context.sites.json") as f:
        sites = json.load(f)["sensor_sites"]
    paths = sorted(glob.glob("fixtures/adapters/volanti/in/*"))
    hexes = "".join(open(p, "rb").read().hex() + "\n" for p in paths)
    read = [json.loads(l) for l in subprocess.run([oracle, "read"], input=hexes, capture_output=True, text=True,
                                                   check=True).stdout.splitlines()]
    fail = []
    for path, pkt in zip(paths, read, strict=True):
        name = os.path.basename(path).rsplit(".", 1)[0]
        with open(f"fixtures/adapters/volanti/expected/{name}.json") as f:
            outcomes = json.load(f)["outcomes"]
        accept = pkt["verdict"] == 0 and not pkt["flags"] & (TEST | LINK) and 1 <= pkt["tier"] <= 4
        got = [o["outcome"] for o in outcomes]
        if got != ["accepted" if accept else "quarantined"]:
            fail.append(f"{name}: Pidgin {got}, the firmware reads {pkt}")
            continue
        if not accept:
            continue
        env = outcomes[0]["envelope"]
        unit = f"volanti:N-{pkt['device_id']:04X}"
        d = env["detection"]
        want = {
            "entity_id": unit,
            "sensor": unit,
            "position": sites.get(unit),
            "class": TIERS[pkt["tier"] - 1],
            "extensions": {f"/{k}": pkt[k] for k in ("seq", "epoch", "score_x100", "thr1_milli", "reserved")},
        }
        sensor = d["sensor"]
        have = {
            "entity_id": env["identity"]["entity_id"],
            "sensor": sensor["id"],
            # A declared site is the sensor's position, named as configured.
            "position": {**sensor["position"], **({"altitude": sensor["altitude"]} if "altitude" in sensor else {})}
            if sensor.get("position_source") == "configured" else sensor.get("position"),
            "class": d["classes"][0]["label"],
            "extensions": env["payload"]["extensions"],
        }
        for k in want:
            if have[k] != want[k]:
                fail.append(f"{name}: {k} in the record {have[k]!r}, from the firmware {want[k]!r}")
    print(f"volanti: {len(paths)} packets read by the firmware, {len(fail)} mismatches")
    for f in fail:
        print("FAIL", f)
    return 1 if fail else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
