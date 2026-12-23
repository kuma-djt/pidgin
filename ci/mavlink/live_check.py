"""A recorded flight, replayed live into pidgin-adapt --listen, its output read from a pipe the
way a viewer on the node reads it: pymavlink and the published envelope schema say what each
line must hold.

CI only; pymavlink (LGPL-3.0) is not a dependency of any crate. The flight dir holds one MAVLink
frame per file, cut by pymavlink (ci/mavlink/fly.py); ci/mavlink/replay.py packs them several to
a datagram. Checked:

- one line per frame, in order, each naming its frame's sha256: nothing lost, split or joined;
- every GLOBAL_POSITION_INT is accepted, with the position and altitude pymavlink reads (0, 0 is
  ArduPilot's "no fix yet": unknown) and a received_at inside the replay, never going back;
- every other message is quarantined with its own bytes;
- every envelope passes spec/v0/envelope.schema.json.

    live_check.py --bin PIDGIN_ADAPT --flight DIR --registry FILE --context FILE
"""

import argparse
import base64
import hashlib
import json
import os
import subprocess
import sys
import threading
import time

from jsonschema import validators
from pymavlink.dialects.v20 import ardupilotmega as mavlink2

LISTEN = "127.0.0.1:14570"
UNKNOWN = {"$unknown": True}


def check(frame, line, schema):
    """What is wrong with one frame's line, or None."""
    if line["input_sha256"] != hashlib.sha256(frame).hexdigest():
        return "not this frame's line"
    [msg] = mavlink2.MAVLink(None).parse_buffer(frame)
    [outcome] = line["outcomes"]
    if msg.get_type() != "GLOBAL_POSITION_INT":
        ok = outcome["outcome"] == "quarantined" and base64.b64decode(outcome["raw_b64"]) == frame
        return None if ok else f"{msg.get_type()} is not quarantined with its bytes"
    if outcome["outcome"] != "accepted":
        return f"a position is {outcome}"
    for e in schema.iter_errors(outcome["envelope"]):
        return f"schema: {e.json_path}: {e.message}"
    space = outcome["envelope"]["space"]
    want = {"lat_deg": msg.lat / 1e7, "lon_deg": msg.lon / 1e7} if msg.lat or msg.lon else UNKNOWN
    if space["position"] != want or space["altitude"] != {"value_m": msg.alt / 1000, "reference": "MSL"}:
        return f"{space} is not pymavlink's {msg}"
    return None


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin", required=True)
    p.add_argument("--flight", required=True)
    p.add_argument("--registry", required=True)
    p.add_argument("--context", required=True)
    a = p.parse_args()
    frames = [open(os.path.join(a.flight, n), "rb").read() for n in sorted(os.listdir(a.flight))]
    with open("spec/v0/envelope.schema.json", encoding="utf-8") as f:
        schema = json.load(f)
    schema = validators.validator_for(schema)(schema)

    adapt = subprocess.Popen(
        [a.bin, "--adapter", "mavlink", "--registry", a.registry, "--context", a.context,
         "--listen", f"udp:{LISTEN}"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    print(adapt.stderr.readline().strip())
    lines = []
    reader = threading.Thread(target=lambda: lines.extend(map(json.loads, adapt.stdout)))
    reader.start()
    start = time.time()
    subprocess.run([sys.executable, "ci/mavlink/replay.py", "--flight", a.flight, "--to", LISTEN], check=True)
    while len(lines) < len(frames) and time.time() < start + 60:
        time.sleep(0.1)
    end = time.time()
    adapt.terminate()
    reader.join()

    if len(lines) != len(frames):
        sys.exit(f"{len(frames)} frames replayed, {len(lines)} lines out")
    wrong = [f"frame {i}: {w}" for i, (f, l) in enumerate(zip(frames, lines)) if (w := check(f, l, schema))]
    times = [o["envelope"]["time"]["received_at"] for l in lines for o in l["outcomes"] if "envelope" in o]
    times = [t["s"] + t["ns"] / 1e9 for t in times]
    # Pidgin stamps to the millisecond, rounding down.
    if not times or times != sorted(times) or times[0] < start - 0.001 or times[-1] > end:
        wrong.append(f"{len(times)} positions, not all stamped in order inside the replay")
    if wrong:
        sys.exit("\n".join(wrong[:20]))
    print(f"{len(lines)} live lines, {len(times)} positions: pidgin-adapt and pymavlink agree")


if __name__ == "__main__":
    main()
