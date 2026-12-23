"""Write the CAT048 adapter's fixtures: ASTERIX data blocks of monoradar target reports.

Every block is built and serialized by libasterix (MIT, github.com/zoranbosnjak/asterix-libs)
from its own copy of the CAT048 edition 1.32 layouts, never by Pidgin's encoder, so the bytes are
an outside reference. The few that no correct encoder would write change named octets of one it
did. All synthetic, with a fictional radar (SAC 250, SIC 48) and fictional aircraft. CI writes
them again and compares (the `tak` job).

    python3 ci/cat048/fixtures.py fixtures/adapters/cat048/in
"""

import os
import sys

import asterix.generated as gen

CAT048 = gen.Cat_048_1_32
RADAR = (250, 48)
NOON = 43_200 * 128


def nm(v):
    return round(v * 256)


def deg(v):
    return round(v * 65536 / 360)


def record(typ, rho=None, theta=None, radar=RADAR, tod=NOON, flags=(0, 0, 0, 0), extensions=(), **items):
    """One target report. `flags` is SIM, RDP, SPI, RAB; `extensions` the further parts of I048/020."""
    r = {"010": radar, "140": tod, "020": ((typ, *flags, None), *extensions)}
    if rho is not None:
        r["040"] = (rho, theta)
    r.update({k.lstrip("i"): v for k, v in items.items()})
    return CAT048.cv_record.create({k: v for k, v in r.items() if v is not None})


def block(*records):
    return CAT048.create(list(records)).unparse().to_bytes()


def swap(data, old, new):
    old, new = bytes.fromhex(old), bytes.fromhex(new)
    assert data.count(old) == 1, (data.hex(), old.hex())
    data = data.replace(old, new)
    return data[:1] + len(data).to_bytes(2, "big") + data[3:]


def ident(s):
    return s.ljust(8)


# TST ERR XPP ME MI FOE/FRI, FX.
def first_extension(tst=0, err=0):
    return (tst, err, 0, 0, 0, 0, None)


FIXTURES = {
    # A primary radar's plot: a range and a bearing, no identity of any kind.
    "plot-primary.ast": block(record(1, nm(12.5), deg(45), i130={"PRL": 40, "PAM": -62})),
    # A combined Mode S plot, not tracked: the aircraft address names it.
    "plot-mode-s.ast": block(record(
        7, nm(60.25), deg(300.5), i070=(0, 0, 0, 0, 0o2345), i090=(0, 0, 350 * 4),
        i130={"SRL": 60, "SRR": 12, "SAM": -58, "PRL": 41, "PAM": -65, "RPD": -3, "APD": 5},
        i220=0x4B1A2C, i240=ident("RUR482"), i250=[(0x20304050607080, 4, 0)], i230=(1, 0, 0, 0, 1, 1, 1, 0, 5))),
    # The radar's own track: number, velocity, status, quality and its Cartesian position.
    "track-moving.ast": block(record(
        5, nm(33), deg(123.75), i070=(0, 0, 0, 0, 0o4501), i090=(0, 0, 120 * 4), i220=0x4B1A2D, i161=(0, 77),
        i042=(3512, -2347), i200=(round(0.12 * 16384), deg(271.4)), i170=((0, 2, 0, 0, 1, None),), i210=(4, 5, 9, 11))),
    # A 3D radar's height, above mean sea level; the second target is below it.
    "track-3d-height.ast": block(
        record(1, nm(18), deg(10), i161=(0, 5), i170=((0, 1, 0, 0, 0, None),), i110=(0, 1240)),
        record(1, nm(4), deg(190), i161=(0, 6), i170=((1, 1, 1, 0, 3, None),), i110=(0, -4))),
    # Every item of the edition, every part of the extended ones.
    "every-item.ast": block(record(
        3, nm(100), deg(200), flags=(0, 1, 1, 0), tod=NOON + 65,
        extensions=((0, 0, 1, 1, 1, 2, None), (3, 2, 3, 0, None), (0b10001, 0b11, None), (0b10, 0b11, 0b10, 0, None),
                    (0b11, 0b10, 0, None)),
        i070=(1, 1, 1, 0, 0o7700), i090=(1, 1, -8),
        i130={"SRL": 1, "SRR": 2, "SAM": -3, "PRL": 4, "PAM": 5, "RPD": 127, "APD": -128},
        i220=0x4B1A2E, i240=ident("RUR 1"), i250=[(0x01020304050607, 1, 0), (0xFFEEDDCCBBAA99, 1, 7)], i161=(0, 4095),
        i042=(-32768, 32767), i200=(65535, 65535), i170=((1, 3, 1, 1, 2, None), (0, 0, 1, 1, 0, None)),
        i210=(255, 0, 1, 2), i030=[8, 13, 100], i080=0o1234, i100=0x8AAA003F, i110=(0, 8191),
        i120={"CAL": (1, 0, -512), "RDS": [(1, 2, 2800), (65535, 4, 2900)]}, i230=(4, 7, 1, 0, 0, 0, 0, 1, 15),
        i260=0x30000000000001, i055=(0, 1, 0, 21), i050=(1, 0, 1, 0, 0o0017), i065=17, i060=0o7070,
        SP=b"\x01\x02", RE=b"")),
    # What the radar says the return is, and that it is not a real target.
    "classes.ast": block(
        record(1, nm(7), deg(80), i030=[19, 13], i120={"CAL": (0, 0, 11)}),
        record(1, nm(8), deg(81), i030=[24]),
        record(1, nm(9), deg(82), i030=[23, 7]),
        record(2, nm(10), deg(83), flags=(1, 0, 0, 1), extensions=(first_extension(tst=1),), i161=(0, 9),
               i170=((0, 2, 0, 0, 0, None), (0, 1, 0, 0, 0, None)))),
    # Last report for a track: no detection and no position.
    "track-end.ast": block(record(0, i161=(0, 77), i170=((0, 0, 0, 0, 0, None), (1, 0, 0, 0, 0, None)))),
    # No detection this scan: the position is the tracker's extrapolation.
    "extrapolated.ast": block(record(
        0, nm(34), deg(124), i161=(0, 77), i200=(round(0.12 * 16384), deg(271.4)), i170=((0, 2, 0, 0, 0, None),))),
    # Past 256 NM: RHO is all ones, and the range is in the RE field (300 NM, 1/256 NM).
    "extended-range.ast": block(record(
        1, 65535, deg(15), extensions=(first_extension(err=1),), RE=bytes.fromhex("20") + (300 * 256).to_bytes(3, "big"))),
    # A radar the operator declared no site for.
    "radar-without-a-site.ast": block(record(3, nm(20), deg(90), radar=(250, 49), i070=(0, 0, 0, 0, 0o1200), i161=(0, 3),
                                             i170=((0, 0, 0, 0, 0, None),))),
    # The radar says this Mode S address is duplicated or illegal, so it names no one aircraft.
    "duplicated-address.ast": block(record(5, nm(41), deg(222), i220=0x4B1A2F, i030=[16])),
    # Every time source of the radar failed; and the last instant the specification allows, 24 h.
    "time-missing-and-24h.ast": block(record(1, nm(5), deg(5), tod=None), record(1, nm(6), deg(6), tod=86_400 * 128)),
    # Bad: the second record's time is past 24 h, between two good ones.
    "one-bad-record.ast": block(
        record(1, nm(21), deg(31), i161=(0, 21)), record(1, nm(22), deg(32), tod=86_400 * 128 + 1, i161=(0, 22)),
        record(1, nm(23), deg(33), i161=(0, 23))),
    # Bad: a detection with no position.
    "detection-without-position.ast": block(record(1, i161=(0, 8))),
    # Bad: no target report descriptor.
    "descriptor-missing.ast": block(CAT048.cv_record.create({"010": RADAR, "140": NOON, "040": (nm(5), deg(5))})),
    # Bad: another category, a radar's north marker (CAT034).
    "north-marker-cat034.ast": gen.Cat_034_1_29.create(
        [gen.Cat_034_1_29.cv_record.create({"010": RADAR, "000": 1, "030": NOON})]).unparse().to_bytes(),
    # Spare bits set: they carry no data, so they come back as zero.
    "nonzero-spare-bits.ast": swap(block(record(1, nm(3), deg(3), i161=(0, 0x123))), "0123", "f123"),
    # A repetition factor of 0: an item with nothing in it.
    "no-repetitions.ast": swap(block(record(5, nm(3.5), deg(3), i250=[(0x01020304050607, 1, 0)])),
                               "010102030405060710", "00"),
    # Bad: I048/120 flags a subfield the edition does not define.
    "undefined-subfield.ast": swap(block(record(1, nm(3), deg(4), i120={"CAL": (0, 0, 11)})), "80000b", "a0000b"),
}


def main(out):
    os.makedirs(out, exist_ok=True)
    for name, data in FIXTURES.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)


if __name__ == "__main__":
    main(sys.argv[1])
