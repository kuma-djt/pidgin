"""Read CAT048 data blocks with libasterix, for ci/tak_check.py, ci/zmeta_check.py and, run on its
own, for the adapter's expected reports.

Each unit is one ASTERIX data block of monoradar target reports, parsed by libasterix (MIT,
github.com/zoranbosnjak/asterix-libs) with its own copy of the CAT048 edition 1.32 layouts. A
target position is computed from the declared radar site by GeographicLib's geodesic Direct.
Pidgin's code and output are never used to read a block.

read(raw, sites) returns None for a block libasterix cannot read as CAT048, else one dict per
record. `bad` is why Pidgin must quarantine that record alone, or None: the specification requires
I048/010 and I048/020 in every record, I048/040 with a detection, and a time of day up to 24 h.

    python3 ci/cat048/read.py

compares every CAT048 fixture's expected report with that reading, value by value, from the
repository root. Exit 1 on any mismatch.
"""

import json
import sys

import asterix.generated as gen
from asterix.base import Bits, RawDatablock
from geographiclib.geodesic import Geodesic

CAT048 = gen.Cat_048_1_32
FOOT, NM = 0.3048, 1852.0
DAY_S = 86_400
TAXONOMY = "ASTERIX CAT048"
# The I048/030 codes that say what a return is, or that it is no true target; libasterix's table
# has their words. The rest describe how the plot was processed.
CLASS_CODES = {1, 2, 3, 4, 5, 6, 7, 10, 19, 20, 23, 24}
BAD_ADDRESS = 16


def read(raw, sites):
    blocks = RawDatablock.parse(Bits.from_bytes(raw))
    if isinstance(blocks, ValueError) or len(blocks) != 1 or blocks[0].get_category() != 48:
        return None
    records = CAT048.cv_uap.parse(blocks[0].get_raw_records())
    return None if isinstance(records, ValueError) else [record(r, sites) for r in records]


def record(r, sites):
    item = lambda n: None if r.get_item(n) is None else r.get_item(n).variation

    def sub(n, name):
        part = item(n) and item(n).get_item(name)
        return None if part is None else part.variation

    q = lambda v, unit: v.content.as_quantity(unit)
    radar, typ, polar = item("010"), sub("020", "TYP"), item("040")
    tod = item("140") and q(item("140"), "s")
    detected = typ is not None and typ.as_uint() != 0
    out = {"bad": None, "target": None, "bearing": None, "range": None, "course": None,
           "speed": None, "msl": None, "classes": [], "sensor": None, "modality": "radar", "detected": detected}
    if radar is None or typ is None or (detected and polar is None):
        return {**out, "bad": "a mandatory item is missing"}
    if tod is not None and tod > DAY_S:
        return {**out, "bad": "the time of day is past 24 h"}
    out["radar"] = f"cat048:{radar.get_item('SAC').as_uint()}/{radar.get_item('SIC').as_uint()}"

    codes = item("030").get_list() if item("030") else []
    raw = lambda v: "-" if v is None else v.as_uint()
    part = lambda name: None if polar is None else polar.get_item(name).variation
    address = item("220").as_uint() if item("220") else 0
    if item("161"):
        out["native_id"] = str(item("161").get_item("TRN").variation.as_uint())
    elif address and BAD_ADDRESS not in [c.as_uint() for c in codes]:
        out["native_id"] = f"mode-s/{address:06x}"
    else:
        out["native_id"] = f"plot/{raw(item('140'))}/{raw(part('RHO'))}/{raw(part('THETA'))}"
    out["uid"] = f"{out['radar']}/{out['native_id']}"

    if item("110"):
        out["msl"] = q(sub("110", "3DH"), "ft") * FOOT
    if item("200"):
        out["speed"], out["course"] = q(sub("200", "GSP"), "NM/s") * NM, q(sub("200", "HDG"), "°")
    if not detected:
        return out
    out["bearing"] = q(part("THETA"), "°")
    # ERR: the range is past what I048/040 can hold.
    if sub("020", "ERR") is None or sub("020", "ERR").as_uint() == 0:
        out["range"] = q(part("RHO"), "NM") * NM
    flags = [sub("020", "SIM"), sub("020", "TST"), sub("020", "RAB"), sub("170", "GHO")]
    said = [c for c in codes if c.as_uint() in CLASS_CODES] + [f for f in flags if f is not None and f.as_uint()]
    out["classes"] = [(v.content.table_value(), None) for v in said]
    site = sites.get(out["radar"])
    if site:
        alt = site.get("altitude", {})
        out["sensor"] = (site["lat_deg"], site["lon_deg"], alt.get("value_m"), alt.get("reference"))
        if out["range"] is not None:
            to = Geodesic.WGS84.Direct(site["lat_deg"], site["lon_deg"], out["bearing"], out["range"])
            out["target"] = (to["lat2"], to["lon2"])
    return out


def compare(env, want):
    """The record's mapped values against the outside reading. Returns the mismatches."""
    bad = []

    def same(name, got, expected, tol=0.0):
        close = isinstance(got, float) and isinstance(expected, float) and abs(got - expected) <= tol
        if got != expected and not close:
            bad.append(f"{name}: record has {got!r}, libasterix reads {expected!r}")

    det, space = env.get("detection") or {}, env.get("space") or {}
    pos, alt, course = space.get("position") or {}, space.get("altitude") or {}, space.get("course") or {}
    target = want["target"] or (None, None)
    same("kind", env["identity"]["kind"], "observation")
    same("entity_id", env["identity"]["entity_id"], want["uid"])
    same("native_id", env["identity"]["crosswalk"][0]["native_id"], want["native_id"])
    same("originator", env["provenance"]["originator"], want["radar"])
    same("observed_at", env["time"]["observed_at"], {"$unknown": True})
    same("detection", bool(det), want["detected"])
    same("position.lat_deg", pos.get("lat_deg"), target[0], 1e-9)
    same("position.lon_deg", pos.get("lon_deg"), target[1], 1e-9)
    derived = any(h["step"].startswith("derive:space.position:") for h in env["provenance"]["chain"])
    same("position named as derived", derived, want["target"] is not None)
    same("altitude.value_m", alt.get("value_m"), want["msl"], 1e-6)
    same("altitude.reference", alt.get("reference"), None if want["msl"] is None else "MSL")
    same("course.value_deg", course.get("value_deg"), want["course"], 1e-9)
    same("course.reference", course.get("reference"), None if want["course"] is None else "true")
    same("speed_mps", space.get("speed_mps"), want["speed"], 1e-9)
    if det:
        sensor, bearing = det["sensor"], det["bearing"]
        site, sent = sensor.get("position") or {}, sensor.get("altitude") or {}
        same("modality", det["modality"], "radar")
        same("sensor.id", sensor["id"], want["radar"])
        same("sensor site", (site.get("lat_deg"), site.get("lon_deg"), sent.get("value_m"), sent.get("reference")),
             want["sensor"] or (None,) * 4)
        same("bearing.azimuth_deg", bearing["azimuth_deg"], want["bearing"], 1e-9)
        same("bearing.reference", bearing["reference"], "true")
        same("range.value_m", (det.get("range") or {}).get("value_m"), want["range"], 1e-6)
        same("classes", [(c["label"], c["taxonomy"], c.get("confidence")) for c in det.get("classes", [])],
             [(label, TAXONOMY, c) for label, c in want["classes"]])
    return bad


def main():
    with open("fixtures/manifest.json", encoding="utf-8") as f:
        fixtures = [e for e in json.load(f)["fixtures"] if e.get("adapter") == "cat048"]
    with open("fixtures/adapters/context.sites.json", encoding="utf-8") as f:
        sites = json.load(f)["sensor_sites"]
    failed = values = 0
    for e in fixtures:
        with open(f"fixtures/{e['path']}", "rb") as f:
            want = read(f.read(), sites)
        with open(f"fixtures/{e['expect']['output']}", encoding="utf-8") as f:
            outcomes = json.load(f)["outcomes"]
        accepted = [o["outcome"] == "accepted" for o in outcomes]
        expected = [False] if want is None else [w["bad"] is None for w in want]
        bad = []
        if accepted != expected:
            bad.append(f"records accepted {accepted}, by the outside reading {expected}")
        else:
            for i, (o, w) in enumerate(zip(outcomes, want or [])):
                if w["bad"] is None:
                    values += 1
                    bad += [f"record {i}: {b}" for b in compare(o["envelope"], w)]
        for b in bad:
            print(f"FAIL {e['path']}: {b}")
        failed += bool(bad)
    print(f"{len(fixtures)} CAT048 fixtures, {values} accepted records checked against libasterix and GeographicLib; "
          f"{failed} failed")
    return 1 if failed or not values else 0


if __name__ == "__main__":
    sys.exit(main())
