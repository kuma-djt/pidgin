"""Check Pidgin's ZMeta output against the sources and against ZMeta's own validator.

CI only, like ci/tak_check.py, whose outside decoders this reuses: pyais, libasterix, takproto,
pymavlink, ci/meshcore/read.py and the JSON parser read each source unit, and Pidgin's output
is only used to look up which source record an event claims to be (its event ID is the record ID).

    zmeta_check.py --zmeta DIR --context FILE --sent ADAPTER=JSONL... --held ADAPTER=JSONL...

The check fails (exit 1) unless, for every feed:
  Z1 nothing disappears: records in (by the outside decoder) = sent + quarantined + held +
     refused, every refusal has a reason, and the event ID is the record ID;
  Z2 the event says what the source said: identity, position, altitude, course, speed and time
     match the outside decode within the field's resolution. Only an altitude above the
     ellipsoid reaches geo.alt_m; an MSL altitude makes the position 2-D and is kept beside its
     reference; what the source did not know or did not send is named, never shown as a value;
  Z3 markings hold: every event carries the record's marking unchanged, and no held record
     becomes an event;
  Z4 ZMeta accepts it: every event passes ZMeta's tools/validate.py --strict and
     tools/check_compat.py for the pinned release, two events with one ID are the same event,
     and the validator rejects a copy with one value broken (so a pass means something).
"""

import argparse
import copy
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tak_check import ms, outside  # noqa: E402

RELEASE = "v1.1.27"
EXTENSION = "vendor.pidgin.record"


def ts_ms(text):
    """Milliseconds of an RFC 3339 UTC time with up to nine fraction digits."""
    whole, _, frac = text.rstrip("Z").partition(".")
    s = datetime.strptime(whole, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc).timestamp()
    return int(s) * 1000 + int((frac + "000")[:3])


def check(a):
    fail = []
    with open(a.context) as f:
        ctx = json.load(f)
    events = {}
    counts = {}
    for kind, specs in (("sent", a.sent), ("held", a.held)):
        for spec in specs:
            adapter, path = spec.split("=", 1)
            c = counts.setdefault(f"{kind} {adapter}", {"in": 0, "sent": 0, "quarantined": 0, "held": 0, "refused": 0})
            clocks = {}
            with open(path) as f:
                for line in f:
                    unit = json.loads(line)
                    recs = unit["records"]
                    expected = outside(adapter, unit, clocks, unit.get("received_at", ctx["received_at"]))
                    n = len(expected) if expected is not None else 1
                    c["in"] += n
                    whole = len(recs) == 1 and recs[0]["result"] == "quarantined"
                    if not whole and len(recs) != n:
                        fail.append(f"Z1 {unit['input']}: outside decoder reads {n} records, Pidgin accounts for {len(recs)}")
                        continue
                    for i, r in enumerate(recs):
                        where = f"{unit['input']}#{i}"
                        c[r["result"]] += n if whole else 1
                        if r["result"] != "quarantined" and not whole and expected is None:
                            fail.append(f"Z1 {where}: Pidgin {r['result']} a record the outside decoder cannot read")
                        if r["result"] in ("quarantined", "held", "refused") and not r.get("reasons"):
                            fail.append(f"Z1 {where}: {r['result']} with no reason")
                        if r["result"] != "sent":
                            continue
                        if kind == "held":
                            fail.append(f"Z3 {where}: the held run made an event")
                        ev = r["event"]
                        if ev["event"]["event_id"] != r["record_id"]:
                            fail.append(f"Z1 {where}: event ID {ev['event']['event_id']} is not record ID {r['record_id']}")
                        fail += compare(where, adapter, expected[i], ev, ctx)
                        prior = events.setdefault(ev["event"]["event_id"], ev)
                        if prior != ev:
                            fail.append(f"Z4 {where}: two different events carry ID {ev['event']['event_id']}")
    fail += zmeta_accepts(a.zmeta, list(events.values()))
    print(json.dumps({"counts": counts, "events": len(events), "failures": len(fail)}, indent=2))
    for f in fail:
        print("FAIL", f)
    return 1 if fail else 0


def compare(where, adapter, exp, ev, ctx):
    out = []
    payload = ev["payload"]
    geo, features = payload["geo"], payload["features"]
    record = payload.get("extensions", {}).get(EXTENSION, {})
    named = lambda state: record.get(state, [])

    def near(name, got, want, tol):
        if want is None or got is None or abs(got - want) > tol:
            out.append(f"Z2 {where}: {name} in ZMeta {got}, source {want} (tolerance {tol})")

    # Pidgin names a CoT entity by its uid under the cot: prefix; every other feed's uid has one.
    uid = f"cot:{exp['uid']}" if adapter == "cot" else exp["uid"]
    if features.get("entity_id") != uid:
        out.append(f"Z2 {where}: entity_id in ZMeta {features.get('entity_id')!r}, source {uid!r}")
    near("lat", geo.get("lat"), exp["lat"], exp["pos_tol"])
    near("lon", geo.get("lon"), exp["lon"], exp["pos_tol"])
    flat = geo.get("dimensionality") == "2D" and "alt_m" not in geo
    if exp["alt_state"] == "present":
        if ev["zmeta_version"] != "1.0" or flat:
            out.append(f"Z2 {where}: HAE altitude at the source, ZMeta geo {geo}")
        near("alt_m", geo.get("alt_m"), exp["hae"], exp["alt_tol"])
    elif not flat or payload.get("quality", {}).get("geo_status") != "VERTICAL_UNAVAILABLE":
        out.append(f"Z2 {where}: no HAE altitude at the source, ZMeta geo {geo} quality {payload.get('quality')}")
    elif exp["alt_state"] == "msl":
        if features.get("altitude_reference") != "MSL":
            out.append(f"Z2 {where}: MSL altitude at the source, ZMeta says reference {features.get('altitude_reference')!r}")
        near("MSL altitude", features.get("altitude_m"), exp["msl"], exp["alt_tol"])
    elif "altitude_m" in features or "/space/altitude" not in named(exp["alt_state"]):
        out.append(f"Z2 {where}: altitude {exp['alt_state']} at the source, ZMeta features {features} record {record}")
    for name, key in (("course", "course_deg"), ("speed", "ground_speed_mps")):
        if exp[name] is None:
            if key in features:
                out.append(f"Z2 {where}: ZMeta shows {name} {features[key]}; the source sent none")
        else:
            near(name, features.get(key), exp[name], exp["tol"])
    if exp["course"] is not None and features.get("course_reference") != "true":
        out.append(f"Z2 {where}: course reference in ZMeta {features.get('course_reference')!r}, source true north")
    if exp["observed"] == "unknown":
        want = ms(ctx["received_at"])
        if "/time/observed_at" not in named("unknown"):
            out.append(f"Z2 {where}: source time is unknown but the record does not say so")
    else:
        # A CoT event's time is when it was generated, and start when it became valid; ts is the
        # observation, so it is CoT's time.
        want = exp["send_ms"] if adapter == "cot" else exp["time_ms"]
    if want is not None and abs(ts_ms(ev["event"]["ts"]) - want) > 1:
        out.append(f"Z2 {where}: ts in ZMeta {ev['event']['ts']}, source {want} ms")
    if ts_ms(ev["event"].get("t_receive", "1970-01-01T00:00:00Z")) != ms(ctx["received_at"]):
        out.append(f"Z2 {where}: t_receive in ZMeta {ev['event'].get('t_receive')}, received {ctx['received_at']}")
    if record.get("marking") != ctx["marking"]:
        out.append(f"Z3 {where}: marking in ZMeta {record.get('marking')}, record marking {ctx['marking']}")
    return out


def zmeta_accepts(zmeta, events):
    if not events:
        return ["Z4 no event to validate"]
    out = []
    with tempfile.TemporaryDirectory() as tmp:
        good, broken = os.path.join(tmp, "events.jsonl"), os.path.join(tmp, "broken.jsonl")
        with open(good, "w") as f:
            f.writelines(json.dumps(e) + "\n" for e in events)
        bad = copy.deepcopy(events[0])
        bad["payload"]["geo"]["lat"] = 91.0
        with open(broken, "w") as f:
            f.write(json.dumps(bad) + "\n")
        runs = [
            ("validate", ["tools/validate.py", "--file", good, "--profile", "H", "--strict"], 0),
            ("check_compat", ["tools/check_compat.py", good, "--target", RELEASE], 0),
            ("validate (one value broken)", ["tools/validate.py", "--file", broken, "--profile", "H", "--strict"], None),
        ]
        for name, args, want in runs:
            p = subprocess.run([sys.executable, *args], cwd=zmeta, capture_output=True, text=True)
            print(f"--- ZMeta {name}: exit {p.returncode}\n{p.stdout[-4000:]}{p.stderr[-2000:]}")
            if (want is not None and p.returncode != want) or (want is None and p.returncode == 0):
                out.append(f"Z4 ZMeta {name} exited {p.returncode}")
    return out


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--zmeta", required=True)
    p.add_argument("--context", required=True)
    p.add_argument("--sent", nargs="+", required=True)
    p.add_argument("--held", nargs="+", default=[])
    return check(p.parse_args())


if __name__ == "__main__":
    sys.exit(main())
