"""Check Pidgin's Ditto documents against the sources and against Ditto's own CoT schemas.

CI only, like ci/zmeta_check.py, whose outside decoders (from ci/tak_check.py) this reuses:
pyais, libasterix, takproto, pymavlink, klvdata, ci/meshcore/read.py, ci/meshtastic/read.py and the JSON parser read each source unit, and
Pidgin's output is only used to look up which source record a document claims to be (its
r.__pidgin.record_id). Field meanings are those of ditto_cot's schema/common.schema.json at the
pinned commit: _id and d the uid, j l i the point's lat, lon and hae, b n o the time, start and
stale, w the type, p how the position was obtained, r the detail.

    ditto_check.py --ditto-cot DIR --context FILE --time-units schema|java|rust
                   --sent ADAPTER=JSONL... --held ADAPTER=JSONL...

The check fails (exit 1) unless, for every feed:
  D1 nothing disappears: records in (by the outside decoder) = sent + quarantined + held +
     refused, every refusal has a reason, and the document names its record;
  D2 the document says what the source said: uid, how (tak_check.HOW), position, altitude, course, speed and time
     match the outside decode within the field's resolution, the times read in the declared
     unit. An MSL altitude keeps its value and reference in r.__pidgin.altitude with the geoid
     named (hae = MSL + EGM96 is checked against GeographicLib in the TAK job, which writes the
     same event); what the source did not know or did not send is named, never shown as a value;
  D3 markings hold: every document carries the record's marking unchanged, no held record
     becomes a document, and r holds no detail element the source did not send;
  D4 Ditto's schema accepts it: every document passes ditto_cot's mapitem or generic schema
     (with common.schema.json) under JSON Schema draft 7, and the schema rejects a copy with
     one field broken (so a pass means something).
"""

import argparse
import copy
import json
import os
import sys
import xml.etree.ElementTree as ET
from types import SimpleNamespace

from jsonschema import Draft7Validator
from referencing import Registry, Resource

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tak_check import HOW, TAXONOMY, UNKNOWN, UNKNOWN_HOW, compare_detection, ms, outside, shown_as  # noqa: E402

# Units per second of (b, n and o), as each Ditto reference reads them.
UNITS = {"schema": (1_000, 1_000), "java": (1_000, 1_000_000), "rust": (1_000_000, 1_000_000)}
COLLECTIONS = {"track": "mapitem", "map_items": "mapitem", "generic": "generic"}


def check(a):
    fail = []
    with open(a.context) as f:
        ctx = json.load(f)
    docs = []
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
                        fail.append(f"D1 {unit['input']}: outside decoder reads {n} records, Pidgin accounts for {len(recs)}")
                        continue
                    for i, r in enumerate(recs):
                        where = f"{unit['input']}#{i}"
                        c[r["result"]] += n if whole else 1
                        if r["result"] != "quarantined" and not whole and expected is None:
                            fail.append(f"D1 {where}: Pidgin {r['result']} a record the outside decoder cannot read")
                        if r["result"] in ("quarantined", "held", "refused") and not r.get("reasons"):
                            fail.append(f"D1 {where}: {r['result']} with no reason")
                        if r["result"] != "sent":
                            continue
                        if kind == "held":
                            fail.append(f"D3 {where}: the held run made a document")
                        out = r["event"]
                        doc = out["document"]
                        rid = doc.get("r", {}).get("__pidgin", {}).get("record_id")
                        if rid != r["record_id"]:
                            fail.append(f"D1 {where}: document names record {rid}, not {r['record_id']}")
                        fail += compare(where, adapter, expected[i], doc, ctx, UNITS[a.time_units])
                        docs.append((where, out["collection"], doc))
    fail += schema_accepts(a.ditto_cot, docs)
    print(json.dumps({"time_units": a.time_units, "counts": counts, "documents": len(docs), "failures": len(fail)}, indent=2))
    for f in fail:
        print("FAIL", f)
    return 1 if fail else 0


def element(name, value):
    """One detail element of a document back as the CoT it came from: strings are attributes."""
    e = ET.Element(name)
    if isinstance(value, str):
        e.text = value
    for k, v in value.items() if isinstance(value, dict) else ():
        if isinstance(v, str):
            e.set(k, v)
        else:
            e.append(element(k, v))
    return e


def compare(where, adapter, exp, doc, ctx, units):
    out = []
    r = doc.get("r", {})
    record = r.get("__pidgin", {})
    named = lambda state: record.get(state, [])

    def near(name, got, want, tol):
        if want is None or got is None or abs(got - want) > tol:
            out.append(f"D2 {where}: {name} in Ditto {got}, source {want} (tolerance {tol})")

    uid, callsign = shown_as(adapter, exp)
    if doc.get("_id") != uid or doc.get("d") != uid:
        out.append(f"D2 {where}: _id {doc.get('_id')!r} and d {doc.get('d')!r} in Ditto, source uid {uid!r}")
    how, how_absent = exp.get("how", HOW.get(adapter, UNKNOWN_HOW)), exp.get("how_absent", False)
    if doc.get("p") != how or how_absent != ("/event/@how" in named("absent")):
        out.append(f"D2 {where}: how (p) in Ditto {doc.get('p')!r}, r.__pidgin absent {named('absent')}; "
                   f"source {how!r}, absent at the source: {how_absent}")
    near("lat (j)", doc.get("j"), exp["lat"], exp["pos_tol"])
    near("lon (l)", doc.get("l"), exp["lon"], exp["pos_tol"])
    if exp["alt_state"] == "present":
        near("hae (i)", doc.get("i"), exp["hae"], exp["alt_tol"])
    elif exp["alt_state"] == "msl":
        alt = record.get("altitude", {})
        if alt.get("reference") != "MSL" or alt.get("geoid") != "EGM96":
            out.append(f"D2 {where}: MSL altitude at the source, r.__pidgin.altitude {alt}")
        else:
            near("MSL altitude", float(alt["value_m"]), exp["msl"], exp["alt_tol"])
    elif doc.get("i") != UNKNOWN or (adapter != "cot" and "/space/altitude" not in named(exp["alt_state"])):
        out.append(f"D2 {where}: altitude {exp['alt_state']} at the source, Ditto shows i {doc.get('i')} "
                   f"and r.__pidgin {exp['alt_state']}={named(exp['alt_state'])}")
    track = r.get("track", {})
    for name in ("course", "speed"):
        got = track.get(name)
        if exp[name] is None:
            if got is not None:
                out.append(f"D2 {where}: Ditto shows {name} {got}; the source sent none")
        else:
            near(name, float(got) if got is not None else None, exp[name], exp["tol"])

    b_per, no_per = units
    to_ms = lambda v, per: None if v is None else v * 1000 // per
    if exp["observed"] == "unknown":
        start = ms(ctx["received_at"])
        if "/time/observed_at" not in named("unknown"):
            out.append(f"D2 {where}: source time is unknown but r.__pidgin does not say so")
    else:
        start = exp["time_ms"]
    # A CoT event's time is when it was generated; start is when it became valid.
    time = exp["send_ms"] if adapter == "cot" else start
    if time is not None and abs((to_ms(doc.get("b"), b_per) or 0) - time) > 1:
        out.append(f"D2 {where}: time (b) in Ditto {doc.get('b')} per {b_per}/s, source {time} ms")
    if start is not None and abs((to_ms(doc.get("n"), no_per) or 0) - start) > 1:
        out.append(f"D2 {where}: start (n) in Ditto {doc.get('n')} per {no_per}/s, source {start} ms")
    if not doc.get("o", 0) > doc.get("n", 0):
        out.append(f"D2 {where}: stale (o) {doc.get('o')} is not after start (n) {doc.get('n')}")

    if record.get("marking") != ctx["marking"]:
        out.append(f"D3 {where}: marking in Ditto {record.get('marking')}, record marking {ctx['marking']}")
    sent = set(exp["detail"]) if adapter == "cot" else set()
    allowed = sent | {"__pidgin", "track", "contact"} if adapter != "cot" else sent | {"__pidgin"}
    if adapter != "cot":
        got = (r.get("contact") or {}).get("callsign")
        if got != callsign or doc.get("e") != callsign:
            out.append(f"D2 {where}: callsign in Ditto {got!r} (e {doc.get('e')!r}), source name {callsign!r}")
    if "detection" in exp:
        # A detection is drawn as in the CoT the document came from, so it is held to the same check.
        allowed |= {"remarks", "sensor", "shape"}
        event, detail = ET.Element("event"), ET.Element("detail")
        event.append(detail)
        detail.extend(element(k, v) for k, v in r.items())
        # A time finer than CoT's microsecond is <__pidgin><time> in CoT, exact_time in Ditto.
        if (exp.get("time_ns") or 0) % 1000 and "exact_time" in record:
            detail.find("__pidgin").append(element("time", record["exact_time"]))
        out += [f"D2, the document as CoT: {f}" for f in compare_detection(
            where, TAXONOMY[adapter], exp, SimpleNamespace(type=doc.get("w")), detail.find("__pidgin"), event)]
    if set(r) - allowed:
        out.append(f"D3 {where}: detail in Ditto the source did not send: {sorted(set(r) - allowed)}")
    if sent - set(r):
        out.append(f"D2 {where}: detail the source sent is missing in Ditto: {sorted(sent - set(r))}")
    return out


def schema_accepts(ditto_cot, docs):
    if not docs:
        return ["D4 no document to validate"]
    out = []
    folder = os.path.join(ditto_cot, "schema")

    def load(name):
        with open(os.path.join(folder, f"{name}.schema.json")) as f:
            return json.load(f)

    registry = Registry().with_resource("common.schema.json", Resource.from_contents(load("common")))
    validators = {k: Draft7Validator(load(k), registry=registry) for k in set(COLLECTIONS.values())}
    for where, collection, doc in docs:
        kind = COLLECTIONS.get(collection)
        if kind is None:
            out.append(f"D4 {where}: collection {collection!r} is not one ditto_cot writes map items or generic documents to")
            continue
        for e in validators[kind].iter_errors(doc):
            out.append(f"D4 {where}: ditto_cot {kind} schema: {e.message} at {list(e.absolute_path)}")
    where, collection, doc = docs[0]
    for broken_field, value in (("_v", 3), ("j", "45.0")):
        bad = copy.deepcopy(doc)
        bad[broken_field] = value
        if validators[COLLECTIONS[collection]].is_valid(bad):
            out.append(f"D4 the schema accepts {where} with {broken_field} = {value!r}")
    bad = copy.deepcopy(doc)
    del bad["_id"]
    if validators[COLLECTIONS[collection]].is_valid(bad):
        out.append(f"D4 the schema accepts {where} with no _id")
    return out


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--ditto-cot", required=True)
    p.add_argument("--context", required=True)
    p.add_argument("--time-units", required=True, choices=sorted(UNITS))
    p.add_argument("--sent", nargs="+", required=True)
    p.add_argument("--held", nargs="+", default=[])
    return check(p.parse_args())


if __name__ == "__main__":
    sys.exit(main())
