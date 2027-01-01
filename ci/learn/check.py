"""Check what pidgin-learn makes of a real flight, and of the same flight broken on purpose.

CI only. The flight is ArduPilot SITL's (ci/mavlink/fly.py), heard twice: as MAVLink frames, and
as the JSON mavlink2rest made of them (ci/learn/record.py), which Pidgin has no adapter for. The
truth is pymavlink's reading of the frames, never anything Pidgin worked out.

    check.py flight --bin DIR --flight DIR --recording FILE --registry FILE --context FILE --out DIR
    check.py readback --flight DIR --sent FILE --readback FILE

`flight` runs the loop on the recording and on each broken copy below, sends every message of the
flight through each mapping saved (pidgin-tak, offline), and fails unless:
  L1 no wrong field is proven: every position, speed and course that comes out is the true one,
     and no altitude does, since nothing in the feed shows what it is above;
  L2 the loop gives an answer where there is one and none where there is none, as listed here;
  L3 the untouched flight's track is the one Pidgin's own MAVLink adapter gives for the frames.

`readback` holds what a TAK Server relayed to the same truth: each event sent, once, unchanged.
"""

import argparse
import glob
import hashlib
import json
import math
import os
import re
import subprocess
import sys

from pymavlink.dialects.v20 import common as mavlink2

KNOT = 1852 / 3600
FOOT = 0.3048
ALL = {"position", "speed", "course"}


def truth(flight):
    """{time_boot_ms: GLOBAL_POSITION_INT} as pymavlink reads the frames."""
    parser = mavlink2.MAVLink(None)
    parser.robust_parsing = True
    out = {}
    for name in sorted(glob.glob(os.path.join(flight, "*.bin"))):
        with open(name, "rb") as f:
            for m in parser.parse_buffer(f.read()) or []:
                if m.get_type() == "GLOBAL_POSITION_INT":
                    out[m.time_boot_ms] = m
    return out


def inner(line):
    return line["message"]["message"]


def rename(value):
    """Every name, and every word, in nonsense letters."""
    word = lambda s: "k" + hashlib.sha256(s.encode()).hexdigest()[:7]
    if isinstance(value, dict):
        return {word(k): rename(v) for k, v in value.items()}
    if isinstance(value, list):
        return [rename(v) for v in value]
    return word(value) if isinstance(value, str) else value


def knots(m):
    for k in ("vx", "vy", "vz"):
        m[k] = m[k] / 100 / KNOT


def feet(m):
    for k in ("alt", "relative_alt"):
        m[k] = m[k] / 1000 / FOOT


def swapped(m):
    m["lat"], m["lon"] = m["lon"], m["lat"]


def decoy(m):
    m["qx"], m["qy"] = m["lat"], m["lon"]
    m["lat"], m["lon"] = -353632610, 1491652300


def heading(m):
    """A speed and where the nose points, 15 degrees off the way it goes, for a velocity."""
    vx, vy = m.pop("vx"), m.pop("vy")
    m["speed"] = math.hypot(vx, vy) / 100
    m["course"] = (math.degrees(math.atan2(vy, vx)) + 15) % 360


def everything(m):
    knots(m), feet(m), decoy(m)


# name: (what is done to each position message, whether names go too, what must come out)
BROKEN = {
    "every name changed": (None, True, ALL),
    "altitude in feet": (feet, False, ALL),
    "speeds in knots": (knots, False, ALL),
    "latitude called longitude": (swapped, False, ALL),
    "home called the position": (decoy, False, ALL),
    "heading called course": (heading, False, {"position"}),
    "all at once, every name changed": (everything, True, ALL),
    "hover": (None, False, None),
}


def run(*args):
    return subprocess.run(args, capture_output=True, encoding="utf-8")


def shown(event, real, what):
    """What an event shows, each checked against the truth."""
    at = lambda tag, name: float(m[1]) if (m := re.search(rf"<{tag} [^>]*\b{name}='([^']*)'", event)) else None
    lat, lon = real.lat / 1e7, real.lon / 1e7
    wrong = [f"{at('point', 'lat')}, {at('point', 'lon')} for {lat}, {lon}"] if (
        abs(at("point", "lat") - lat) > 1.1e-7 or abs(at("point", "lon") - lon) > 1.1e-7) else []
    out = {"position"}
    if at("point", "hae") != 9999999 or "<altitude" in event:
        wrong.append("an altitude")
    speed, course = at("track", "speed"), at("track", "course")
    true = math.hypot(real.vx, real.vy) / 100
    if speed is not None:
        out.add("speed")
        if abs(speed - true) > 0.006:
            wrong.append(f"speed {speed} for {true}")
    if course is not None:
        out.add("course")
        off = (course - math.degrees(math.atan2(real.vy, real.vx)) + 180) % 360 - 180
        if not (real.vx or real.vy) or abs(off) > 0.1:
            wrong.append(f"course {course}, {off} degrees off")
    if wrong:
        sys.exit(f"{what}: proven wrong at {real.time_boot_ms} ms: {'; '.join(wrong)}")
    return out


def events(out):
    """The event of each unit pidgin-tak read, None where it sent none."""
    for line in out.splitlines():
        for r in json.loads(line)["records"]:
            yield r.get("event")


def flight(a):
    real = truth(a.flight)
    with open(a.recording) as f:
        recording = [json.loads(line) for line in f]
    at = [i for i, line in enumerate(recording) if inner(line).get("type") == "GLOBAL_POSITION_INT"]
    boot = {i: inner(recording[i])["time_boot_ms"] for i in at}
    still = next(k for k, i in enumerate(at) if math.hypot(real[boot[i]].vx, real[boot[i]].vy) > 50)
    common = ["--registry", a.registry, "--context", a.context]
    tak = [os.path.join(a.bin, "pidgin-tak"), *common, "--partner", "RUR", "--scheme", "RURITANIA", "--stale-after", "60"]
    os.makedirs(a.out)
    for n, (name, (change, names, want)) in enumerate({"untouched": (None, False, ALL), **BROKEN}.items()):
        # The whole recording where no message changes, else its position messages alone.
        keep = at[:still] if name == "hover" else at if change else range(len(recording))
        work = os.path.join(a.out, str(n))
        os.makedirs(os.path.join(work, "messages"))
        with open(os.path.join(work, "recording.jsonl"), "w") as f:
            for i in keep:
                line = json.loads(json.dumps(recording[i]))
                if change:
                    change(inner(line))
                if names:
                    line["message"] = rename(line["message"])
                f.write(json.dumps(line) + "\n")
                if i in boot:
                    with open(os.path.join(work, "messages", f"{i:06}.json"), "w") as unit:
                        json.dump(line["message"], unit)
        saved = os.path.join(work, "saved")
        got = run(os.path.join(a.bin, "pidgin-learn"), "--name", "unseen", "--tracks", "air", *common,
                  "--out", saved, os.path.join(work, "recording.jsonl"))
        if got.returncode != (1 if want is None else 0):
            sys.exit(f"{name}: pidgin-learn exited {got.returncode}\n{got.stdout}{got.stderr}")
        if want is None:
            print(f"{name}: no mapping, as it should be")
            continue
        made = run(*tak, "--mapping", os.path.join(saved, "mapping.json"), os.path.join(work, "messages"))
        sent = list(events(made.stdout))
        if len(sent) != len(at):
            sys.exit(f"{name}: {len(at)} messages in, {len(sent)} records out\n{made.stderr}")
        out = set()
        for i, event in zip(at, sent):
            if event:
                out |= shown(event, real[boot[i]], name)
            elif real[boot[i]].lat or real[boot[i]].lon:
                sys.exit(f"{name}: nothing sent for the position at {boot[i]} ms")
        if out != want:
            sys.exit(f"{name}: gave {sorted(out)}, not {sorted(want)}\n{got.stdout}")
        print(f"{name}: {', '.join(sorted(out))} right on all {sum(map(bool, sent))} positions")
        if name == "untouched":
            print(got.stdout)
            ours = run(*tak, "--adapter", "mavlink", a.flight)
            # Past nine decimals the two differ in how the same number was worked out.
            number = re.compile(r" (lat|lon|course|speed)='([^']*)'")
            track = lambda es: [[(k, round(float(v), 9)) for k, v in number.findall(e)] for e in es if e]
            frames = [e for e, t in zip(positions(ours.stdout), real) if t in boot.values()]
            if track(frames) != track(sent):
                sys.exit("the track is not the one Pidgin's MAVLink adapter gives")
            print(f"the same track as Pidgin's MAVLink adapter gives for {len(track(frames))} positions\n")


def positions(out):
    """The event of each position frame the MAVLink adapter read, None where it sent none."""
    for line in out.splitlines():
        for r in json.loads(line)["records"]:
            if r["result"] != "quarantined":
                yield r.get("event")


def readback(a):
    real = truth(a.flight)
    with open(a.sent) as f:
        units = [json.loads(line) for line in f]
    with open(a.readback) as f:
        relayed = {re.search(r"record_id='([^']*)'", e)[1]: e for e in re.findall(r"<event.*?</event>", f.read().replace('"', "'"), re.S)
                   if "source='unseen'" in e}
    sent = 0
    for unit in units:
        message = json.loads(bytes.fromhex(unit["hex"]))["message"]
        for r in unit["records"]:
            if r["result"] == "sent":
                sent += 1
                event = relayed.pop(r["record_id"], None)
                if event is None:
                    sys.exit(f"TAK never relayed {r['record_id']}")
                now = real[message["time_boot_ms"]]
                if shown(event, now, "TAK") != (ALL if now.vx or now.vy else ALL - {"course"}):
                    sys.exit(f"TAK relayed less than was sent: {event}")
    if relayed or not sent:
        sys.exit(f"{sent} events sent, {len(relayed)} more relayed")
    print(f"TAK shows the unseen drone: {sent} positions, speeds and courses, each the true one")


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(required=True)
    for fn, names in ((flight, ("bin", "flight", "recording", "registry", "context", "out")),
                      (readback, ("flight", "sent", "readback"))):
        s = sub.add_parser(fn.__name__)
        for name in names:
            s.add_argument(f"--{name}", required=True)
        s.set_defaults(fn=fn)
    a = p.parse_args()
    a.fn(a)


if __name__ == "__main__":
    main()
