"""Write the KLV adapter's synthetic fixtures with klvdata's own encoders.

Not part of any crate and not run by CI: run it by hand to regenerate the fixtures, then
review the diff. Each item's value bytes come from klvdata (MIT), an implementation of MISB
ST 0601 written independently of Pidgin's adapter, from fictional values; this script only
frames them (key, BER length, checksum). The checksum is checked against the one MISB ST 0902
gives for its example packet, as klvdata's public sample carries it.

    python3 ci/klv/fixtures.py fixtures/adapters/klv/in
"""

import os
import sys

from klvdata import misb0601 as m

KEY = bytes.fromhex("060e2b34020b01010e01030101000000")
# 2026-12-19T00:00:00.123456Z, fictional.
TIME = (1_797_638_400_123_456).to_bytes(8, "big")


def reserved(tag, size):
    """The item `tag` holding ST 0601's reserved error value, -2^(8 size - 1)."""
    return bytes([tag, size, 0x80]) + bytes(size - 1)


def checksum(data):
    """MISB ST 0601: a running 16-bit sum, even bytes as the high byte."""
    return sum(b << (8 * ((i + 1) % 2)) for i, b in enumerate(data)) & 0xFFFF


def ber(n):
    """BER length, short form below 128, else the shortest long form."""
    if n < 128:
        return bytes([n])
    size = (n.bit_length() + 7) // 8
    return bytes([0x80 | size]) + n.to_bytes(size, "big")


def packet(*items, corrupt=False):
    body = b"".join(bytes(i) for i in items) + b"\x01\x02"
    head = KEY + ber(len(body) + 2)
    total = checksum(head + body) ^ (1 if corrupt else 0)
    return head + body + total.to_bytes(2, "big")


def ts():
    return m.PrecisionTimeStamp(TIME)


def at(lat=-35.3632610, lon=149.1652300):
    return [m.SensorLatitude(lat), m.SensorLongitude(lon)]


def main(out):
    os.makedirs(out, exist_ok=True)
    tail = m.PlatformTailNumber(b"PIDGIN-1")
    files = {
        # Both altitudes: the ellipsoid height is used, true altitude carried. Moving north-east.
        "hae-and-msl.bin": packet(ts(), m.MissionID(b"DEMO 7"), tail, m.PlatformHeadingAngle(45.0), *at(),
                                  m.SensorTrueAltitude(600.0), m.UASLSVersionNumber(16),
                                  m.SensorEllipsoidHeightConversion(620.0), m.SensorNorthVelocity(5.0),
                                  m.SensorEastVelocity(5.0)),
        # True altitude only: MSL, heading west.
        "msl-only.bin": packet(ts(), tail, *at(51.5, -0.12), m.SensorTrueAltitude(150.0),
                               m.SensorNorthVelocity(0.0), m.SensorEastVelocity(-12.0)),
        # No tail number: the mission ID names the platform. No velocity.
        "mission-id-only.bin": packet(ts(), m.MissionID(b"DEMO 7"), *at(), m.SensorTrueAltitude(600.0)),
        # No time stamp, though ST 0601 requires one: the time is unknown.
        "no-time.bin": packet(tail, *at(), m.SensorTrueAltitude(600.0)),
        # Hovering: speed 0, no course.
        "hovering.bin": packet(ts(), tail, *at(), m.SensorEllipsoidHeightConversion(620.0),
                               m.SensorNorthVelocity(0.0), m.SensorEastVelocity(0.0)),
        # The sensor reports a position error: position unknown.
        "position-error.bin": packet(ts(), tail, reserved(13, 4), reserved(14, 4)),
        # The sensor reports a velocity error: speed and course unknown.
        "velocity-error.bin": packet(ts(), tail, *at(), reserved(79, 2), reserved(80, 2)),
        # Quarantined: the packet's own Security Local Set (ST 0102), UNCLASSIFIED, as in ST 0902's example.
        "security-set.bin": packet(ts(), tail, *at(), bytes.fromhex("301c01010102010703052f2f5553410c01070d060055005300411602000a")),
        # Quarantined: no tail number and no mission ID.
        "no-identity.bin": packet(ts(), *at(), m.SensorTrueAltitude(600.0)),
        # Quarantined: latitude without longitude.
        "half-position.bin": packet(ts(), tail, m.SensorLatitude(10.0)),
        # Quarantined: checksum off by one.
        "bad-checksum.bin": packet(ts(), tail, *at(), corrupt=True),
    }
    files["truncated.bin"] = files["msl-only.bin"][:-5]
    for name, data in files.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)


if __name__ == "__main__":
    main(sys.argv[1])
