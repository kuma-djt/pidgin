"""Write the MAVLink adapter's synthetic fixtures with pymavlink's own encoder.

Not part of any crate and not run by CI: run it by hand to regenerate the fixtures, then
review the diff. The frames come from pymavlink (LGPL-3.0), an implementation written
independently of Pidgin's adapter, from fictional values.

    python3 ci/mavlink/fixtures.py fixtures/adapters/mavlink/in
"""

import os
import sys

from pymavlink.dialects.v10 import common as v1
from pymavlink.dialects.v20 import common as v2


class Sink:
    def write(self, _):
        pass


def frame(dialect, seq=0, sysid=1, compid=1, **fields):
    mav = dialect.MAVLink(Sink(), srcSystem=sysid, srcComponent=compid)
    mav.seq = seq
    return mav.global_position_int_encode(**fields).pack(mav)


def pos(time_boot_ms=120_000, lat=-353_632_610, lon=1_491_652_300, alt=600_000, relative_alt=20_000,
        vx=0, vy=0, vz=0, hdg=0):
    return dict(time_boot_ms=time_boot_ms, lat=lat, lon=lon, alt=alt, relative_alt=relative_alt,
                vx=vx, vy=vy, vz=vz, hdg=hdg)


def main(out):
    os.makedirs(out, exist_ok=True)
    files = {
        # Climbing north-east at about 7 m/s, nose at 45 degrees.
        "v2-climbing-north-east.bin": frame(v2, seq=17, **pos(vx=500, vy=500, vz=-150, hdg=4500)),
        # MAVLink 1 frame: never truncated.
        "v1-heading-west.bin": frame(v1, seq=3, sysid=2, **pos(vx=0, vy=-1200, hdg=27000)),
        # Hovering: no direction of motion, so no course; heading 0 and vz 0 at the end of the
        # payload, which MAVLink 2 drops.
        "v2-hover-truncated.bin": frame(v2, seq=255, **pos()),
        # Heading unknown (UINT16_MAX), southern and western hemisphere, below sea level.
        "v2-heading-unknown.bin": frame(v2, seq=9, sysid=42, compid=191,
                                        **pos(lat=-123_456_789, lon=-987_654_321, alt=-12_345, vx=-300, vy=400,
                                              hdg=65535)),
        # Before its first fix ArduPilot sends its last location: all zeros.
        "v2-no-position-yet.bin": frame(v2, seq=1, **pos(time_boot_ms=1500, lat=0, lon=0, alt=0, relative_alt=0)),
    }
    good = files["v2-climbing-north-east.bin"]
    bad_crc = bytearray(good)
    bad_crc[-1] ^= 0xFF
    files["bad-checksum.bin"] = bytes(bad_crc)
    files["truncated-frame.bin"] = good[:-5]
    mav = v2.MAVLink(Sink(), srcSystem=1, srcComponent=1)
    files["heartbeat-not-mapped.bin"] = mav.heartbeat_encode(2, 3, 81, 0, 4).pack(mav)
    # The autopilot's clock: 2026-12-19T00:00:00.123456Z when its boot clock read 119 s, so a
    # position at 120 s was observed at 00:00:01.123456Z.
    files["system-time.bin"] = mav.system_time_encode(1_797_638_400_123_456, 119_000).pack(mav)
    # A sender with no clock yet sends 0, as ArduPilot does before GPS time.
    mav2 = v2.MAVLink(Sink(), srcSystem=2, srcComponent=1)
    files["system-time-no-clock.bin"] = mav2.system_time_encode(0, 5_000).pack(mav2)
    files["latitude-out-of-range.bin"] = frame(v2, **pos(lat=900_000_001))
    signer = v2.MAVLink(Sink(), srcSystem=1, srcComponent=1)
    signer.signing.secret_key = bytes(range(32))
    signer.signing.sign_outgoing = True
    signer.signing.timestamp = 1
    signer.signing.link_id = 0
    files["signed.bin"] = signer.global_position_int_encode(**pos()).pack(signer)
    for name, data in files.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)


if __name__ == "__main__":
    main(sys.argv[1])
