"""Check Pidgin's ZMeta output against the sources and against ZMeta's own validator.

CI only, like ci/tak_check.py, whose outside decoders this reuses: pyais, libasterix, takproto,
pymavlink, ci/meshcore/read.py, ci/meshtastic/read.py, ci/sapient/read.py, ci/krakensdr/read.py, VolAnti's own parser and the JSON parser read each source
unit, and Pidgin's output is only used to look up which source record an event claims to be (its event ID is
the record ID). ZMeta's own KrakenSDR adapter reads every KrakenSDR row again.

    zmeta_check.py --zmeta DIR --context FILE --sent ADAPTER=JSONL... --held ADAPTER=JSONL... [--detections JSONL...]

The check fails (exit 1) unless, for every feed:
  Z1 nothing disappears: records in (by the outside decoder) = sent + quarantined + held +
     refused, every refusal has a reason, and the event ID is the record ID;
  Z2 the event says what the source said: identity, position, altitude, course, speed, bearing,
     signal and time match the outside decode within the field's resolution. Only an altitude above the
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
import struct
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tak_check import TAXONOMY, ms, outside  # noqa: E402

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
                    expected = outside(adapter, unit, clocks, unit.get("received_at", ctx["received_at"]),
                                       ctx.get("sensor_sites", {}))
                    n = len(expected) if expected is not None else 1
                    c["in"] += n
                    whole = len(recs) == 1 and recs[0]["result"] == "quarantined"
                    if not whole and len(recs) != n:
                        fail.append(f"Z1 {unit['input']}: outside decoder reads {n} records, Pidgin accounts for {len(recs)}")
                        continue
                    for i, r in enumerate(recs):
                        where = f"{unit['input']}#{i}"
                        c[r["result"]] += n if whole else 1
                        if r["result"] != "quarantined" and not whole and (expected is None or expected[i] is None):
                            fail.append(f"Z1 {where}: Pidgin {r['result']} a record the outside decoder cannot read")
                            continue
                        if r["result"] in ("quarantined", "held", "refused") and not r.get("reasons"):
                            fail.append(f"Z1 {where}: {r['result']} with no reason")
                        if expected and expected[i] and "detection" in expected[i] and r["result"] in ("sent", "refused"):
                            d = expected[i]["detection"]
                            if adapter == "krakensdr":
                                # An observation needs a position, and a row's only one is its station's.
                                want = "refused" if d["sensor"] is None else "sent"
                            elif d["modality"] == "acoustic" and adapter != "sapient":
                                # A ZMeta acoustic observation needs a position, a pitch and a level.
                                fits = d["sensor"] and d["hz"] is not None and d["dbfs"] is not None
                                want = "sent" if fits else "refused"
                            else:
                                # SAPIENT names no signal and ZMeta has no radar observation, so only
                                # camera detections fit one.
                                want = "sent" if d["modality"] == "eo" and (d["target"] or d["sensor"]) else "refused"
                            if r["result"] != want:
                                fail.append(f"Z1 {where}: Pidgin {r['result']} it; the source reading says {want}")
                        if r["result"] != "sent":
                            continue
                        if kind == "held":
                            fail.append(f"Z3 {where}: the held run made an event")
                        # A classified detection is its observation, then one classification per class.
                        evs = r["event"] if isinstance(r["event"], list) else [r["event"]]
                        ev = evs[0]
                        if ev["event"]["event_id"] != r["record_id"]:
                            fail.append(f"Z1 {where}: event ID {ev['event']['event_id']} is not record ID {r['record_id']}")
                        if adapter == "sapient":
                            fail += compare_detection(where, expected[i]["detection"], evs, ctx)
                        elif adapter == "krakensdr":
                            fail += compare_bearing(where, expected[i]["detection"], ev, ctx, a.zmeta)
                        elif adapter in ("batear", "batear-wired"):
                            fail += compare_acoustic(where, expected[i], evs, ctx, TAXONOMY[adapter])
                        else:
                            fail += compare(where, adapter, expected[i], ev, ctx)
                        for e in evs:
                            prior = events.setdefault(e["event"]["event_id"], e)
                            if prior != e:
                                fail.append(f"Z4 {where}: two different events carry ID {e['event']['event_id']}")
    # Detections of every form ZMeta holds, written by the zmeta egress test from the spec's
    # example: no feed makes an RF detection yet, so ZMeta's validator reads these too.
    for path in a.detections:
        with open(path) as f:
            for line in f:
                for e in json.loads(line).get("events", []):
                    if events.setdefault(e["event"]["event_id"], e) != e:
                        fail.append(f"Z4 {path}: two different events carry ID {e['event']['event_id']}")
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


def compare_detection(where, d, evs, ctx):
    """A SAPIENT detection read by ci/sapient/read.py: its observation and its classifications."""
    out = []
    obs, inferences = evs[0], evs[1:]
    payload = obs["payload"]
    geo, features = payload["geo"], payload["features"]
    lat, lon, alt, ref = d["target"] or d["sensor"]
    if (obs["event"]["event_subtype"], payload["modality"]) != ("EO", "EO"):
        out.append(f"Z2 {where}: a camera's detection, ZMeta {obs['event']['event_subtype']} {payload['modality']}")
    if features.get("geo_of") != ("target" if d["target"] else "sensor"):
        out.append(f"Z2 {where}: geo_of {features.get('geo_of')!r}, the source gives the {'target' if d['target'] else 'sensor'}")
    if (geo.get("lat"), geo.get("lon")) != (lat, lon) and not d["derived"]:
        out.append(f"Z2 {where}: geo {geo}, source {lat}, {lon}")
    if ref == "HAE" and geo.get("alt_m") != alt:
        out.append(f"Z2 {where}: HAE altitude {alt} at the source, ZMeta geo {geo}")
    if ref != "HAE" and ("alt_m" in geo or (alt is not None and (features.get("altitude_m"), features.get("altitude_reference")) != (alt, ref or "unknown"))):
        out.append(f"Z2 {where}: altitude {alt} {ref} at the source, ZMeta geo {geo} features {features}")
    if abs(ts_ms(obs["event"]["ts"]) - d["time_ms"]) > 1:
        out.append(f"Z2 {where}: ts in ZMeta {obs['event']['ts']}, source {d['time_ms']} ms")
    if payload["extensions"][EXTENSION].get("marking") != ctx["marking"]:
        out.append(f"Z3 {where}: marking in ZMeta {payload['extensions'][EXTENSION].get('marking')}, record marking {ctx['marking']}")
    return out + classifications(where, obs, inferences, d["classes"], "BSI Flex 335 v2.0")

def compare_acoustic(where, exp, evs, ctx, taxonomy):
    """A Batear detection: an ACOUSTIC observation at the detector's declared site, with the
    pitch and loudness the source gives, and its classifications."""
    out = []
    obs, inferences = evs[0], evs[1:]
    payload = obs["payload"]
    geo, features = payload["geo"], payload["features"]
    if (obs["event"]["event_subtype"], payload["modality"]) != ("ACOUSTIC", "ACOUSTIC"):
        out.append(f"Z2 {where}: an acoustic detection, ZMeta {obs['event']['event_subtype']} {payload['modality']}")
    if features.get("entity_id") != exp["uid"] or features.get("geo_of") != "sensor":
        out.append(f"Z2 {where}: entity {features.get('entity_id')!r} geo_of {features.get('geo_of')!r}; "
                   f"the source names {exp['uid']!r}, drawn at the sensor")
    if (geo.get("lat"), geo.get("lon")) != (exp["lat"], exp["lon"]):
        out.append(f"Z2 {where}: geo {geo}, declared site {exp['lat']}, {exp['lon']}")
    alt = {"present": ("alt_m", exp.get("hae")), "sensor_msl": ("altitude_m", exp.get("msl"))}.get(exp["alt_state"])
    if alt is None and ("alt_m" in geo or geo.get("dimensionality") != "2D"):
        out.append(f"Z2 {where}: no altitude declared, ZMeta geo {geo}")
    if alt and (geo if alt[0] == "alt_m" else features).get(alt[0]) != alt[1]:
        out.append(f"Z2 {where}: declared altitude {exp['alt_state']} {alt[1]}, ZMeta geo {geo} features {features}")
    d = exp["detection"]
    if (features.get("center_freq_hz"), features.get("spl_db"), features.get("level_reference")) != (d["hz"], d["dbfs"], "DBFS"):
        out.append(f"Z2 {where}: pitch and level in ZMeta {features}, source {d['hz']} Hz {d['dbfs']} dBFS")
    record = payload["extensions"][EXTENSION]
    if ts_ms(obs["event"]["ts"]) != ms(ctx["received_at"]) or "/time/observed_at" not in record.get("unknown", []):
        out.append(f"Z2 {where}: the source sends no time; ZMeta ts {obs['event']['ts']}, record {record}")
    if record.get("marking") != ctx["marking"]:
        out.append(f"Z3 {where}: marking in ZMeta {record.get('marking')}, record marking {ctx['marking']}")
    return out + classifications(where, obs, inferences, exp["classes"], taxonomy)


def classifications(where, obs, inferences, classes, taxonomy):
    """One ZMeta classification per class with a confidence, from the GATEWAY classifier."""
    out = []
    f32 = lambda x: struct.unpack("<f", struct.pack("<f", x))[0]
    want = [(label, c) for label, c in classes if c is not None]
    got = [(e["payload"]["claim"]["class"], e.get("confidence")) for e in inferences]
    if len(got) != len(want) or any(g[0] != w[0] or f32(g[1]) != f32(w[1]) for g, w in zip(got, want)):
        out.append(f"Z2 {where}: classifications in ZMeta {got}, classes with a confidence at the source {want}")
    for e in inferences:
        src, oid = e["source"], obs["event"]["event_id"]
        if (src["node_role"], src["producer"]) != ("GATEWAY", "detector-pidgin") or e["lineage"]["based_on"] != [oid] \
                or e["payload"]["based_on"] != [oid] or e["payload"]["claim"].get("source_taxonomy") != taxonomy:
            out.append(f"Z2 {where}: classification {e['event']['event_id']} source {src}, lineage {e['lineage']}, claim {e['payload']['claim']}")
    return out


def compare_bearing(where, d, ev, ctx, zmeta):
    """A KrakenSDR row read by ci/krakensdr/read.py, and again by ZMeta's own Kraken adapter."""
    out = []
    payload = ev["payload"]
    geo, features, quality = payload["geo"], payload["features"], payload.get("quality", {})
    record = payload["extensions"][EXTENSION]
    want = {"subtype": "RF", "modality": "RF", "entity_id": d["uid"], "geo_of": "sensor", "geo": d["sensor"],
            "center_freq_hz": d["freq"], "power_dbm": d["power"], "power_reference": "DB_RELATIVE",
            # ZMeta needs a bandwidth; the row has none, so it is 0 and named absent.
            "bandwidth_hz": 0.0, "bandwidth absent": True, "bearing_deg": d["bearing_sensor"],
            "bearing_reference": "sensor",
            "bearing": None if d["az_true"] is None else {"az_deg": d["az_true"], "frame": "TRUE_NORTH"},
            "bearing_frame": None if d["az_true"] is None else "TRUE_NORTH",
            "heading_source": None if d["az_true"] is None else "SENSOR_REPORTED", "alt_m": None}
    got = {"subtype": ev["event"]["event_subtype"], "modality": payload["modality"], "geo": (geo.get("lat"), geo.get("lon")),
           "bandwidth absent": "/detection/signal/bandwidth_hz" in record.get("absent", []),
           "bearing": payload.get("bearing"), "bearing_frame": quality.get("bearing_frame"),
           "heading_source": quality.get("heading_source"), "alt_m": geo.get("alt_m"),
           **{k: features.get(k) for k in ("entity_id", "geo_of", "center_freq_hz", "power_dbm", "power_reference",
                                           "bandwidth_hz", "bearing_deg", "bearing_reference")}}
    out += [f"Z2 {where}: {k} in ZMeta {got[k]!r}, source {v!r}" for k, v in want.items() if got[k] != v]
    t = d["time_ms"] or ms(ctx["received_at"])
    if ts_ms(ev["event"]["ts"]) != t or (d["time_ms"] is None) != ("/time/observed_at" in record.get("unknown", [])):
        out.append(f"Z2 {where}: ts in ZMeta {ev['event']['ts']}, unknown {record.get('unknown')}; source {d['time_ms']} ms")
    if record.get("marking") != ctx["marking"]:
        out.append(f"Z3 {where}: marking in ZMeta {record.get('marking')}, record marking {ctx['marking']}")
    # ZMeta's adapter turns the row's angle by the heading it is given; it is given the heading
    # only where the row's array points one way round the station.
    if zmeta not in sys.path:
        sys.path.insert(0, zmeta)
    from adapters.ingress.kraken.kraken_to_zmeta import translate_csv_row
    # It refuses a row with time 0, where Pidgin keeps the row and names its time unknown.
    z = translate_csv_row(d["cols"], platform_id="pidgin-ci", platform_heading_deg=d["heading_true"])
    if z is None:
        return out + ([] if d["time_ms"] is None else [f"Z2 {where}: ZMeta's own Kraken adapter refuses the row"])
    zf = z["payload"]["features"]
    theirs = {"bearing": z["payload"].get("bearing", {}).get("az_deg"), "bearing_deg": zf["doa_array_relative_deg"],
              "center_freq_hz": zf["center_freq_hz"], "power_dbm": zf["power_dbm"], "ts": ts_ms(z["event"]["ts"])}
    ours = {"bearing": (payload.get("bearing") or {}).get("az_deg"), "bearing_deg": features.get("bearing_deg"),
            "center_freq_hz": features.get("center_freq_hz"), "power_dbm": features.get("power_dbm"),
            "ts": ts_ms(ev["event"]["ts"])}
    out += [f"Z2 {where}: {k} in Pidgin's ZMeta {ours[k]!r}, ZMeta's own Kraken adapter {v!r}"
            for k, v in theirs.items() if ours[k] != v]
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
    p.add_argument("--detections", nargs="*", default=[])
    return check(p.parse_args())


if __name__ == "__main__":
    sys.exit(main())
