"""Turn a MAVLink flight into a KLV feed: one MISB ST 0601 packet per position the drone sent.

CI only, for the `tak` job: the SITL copter speaks MAVLink, and no drone video stream is at
hand, so its own GLOBAL_POSITION_INT frames become the KLV a video drone would send beside its
video. pymavlink (LGPL-3.0) reads the frames; klvdata (MIT) encodes every item; this script
frames them as ci/klv/fixtures.py does. Neither is Pidgin's code.

    python3 ci/klv/from_mavlink.py <flight dir> <out dir>

Frames that are not GLOBAL_POSITION_INT, or that pymavlink cannot read, positions before the
first fix (0, 0), and values past an ST 0601 item's range are left out. The time stamp is a fictional start, 2026-12-19T00:00:00Z, plus the frame's time_boot_ms.
"""

import os
import sys

from klvdata import misb0601 as m
from pymavlink.dialects.v20 import common as mavlink2

from fixtures import packet

START_US = 1_797_638_400_000_000


def main(flight, out):
    os.makedirs(out, exist_ok=True)
    n = 0
    for name in sorted(os.listdir(flight)):
        with open(os.path.join(flight, name), "rb") as f:
            try:
                msgs = mavlink2.MAVLink(None).parse_buffer(f.read()) or []
            except mavlink2.MAVError:
                continue
        if len(msgs) != 1 or msgs[0].get_type() != "GLOBAL_POSITION_INT" or (msgs[0].lat, msgs[0].lon) == (0, 0):
            continue
        g = msgs[0]
        try:
            data = packet(
                m.PrecisionTimeStamp((START_US + g.time_boot_ms * 1000).to_bytes(8, "big")),
                m.PlatformTailNumber(f"SITL-{g.get_srcSystem()}".encode()),
                m.SensorLatitude(g.lat / 1e7),
                m.SensorLongitude(g.lon / 1e7),
                m.SensorTrueAltitude(g.alt / 1000),
                m.SensorNorthVelocity(g.vx / 100),
                m.SensorEastVelocity(g.vy / 100),
            )
        except ValueError:  # a value past an ST 0601 item's range
            continue
        with open(os.path.join(out, f"{name}.klv"), "wb") as f:
            f.write(data)
        n += 1
    print(f"{n} KLV packets from {flight}")
    if n == 0:
        sys.exit("no positions in the flight")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
