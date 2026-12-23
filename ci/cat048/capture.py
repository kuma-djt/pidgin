"""Cut a recorded radar capture into CAT048 data blocks for ci/tak/prove.sh. CI only.

    python3 ci/cat048/capture.py <capture.pcap> <blocks dir> <context.json> > <context with sites>

The capture is a little-endian pcap of Ethernet frames, each one UDP datagram of ASTERIX data
blocks (CAT, LEN; Part 1). Datagrams were recorded twice, so each distinct block is written once.
The capture does not say where its radars stand, so each gets its own made-up site, and the
positions computed from them are made up too.
"""

import json
import struct
import sys

data = open(sys.argv[1], "rb").read()
at, blocks = 24, {}
while at < len(data):
    size = struct.unpack_from("<I", data, at + 8)[0]
    frame, at = data[at + 16:at + 16 + size], at + 16 + size
    udp = frame[14 + 4 * (frame[14] & 15):]
    rest = udp[8:int.from_bytes(udp[4:6], "big")]
    while rest:
        n = int.from_bytes(rest[1:3], "big")
        if not 3 < n <= len(rest):
            sys.exit(f"a data block of {n} bytes in the {len(rest)} left of its frame")
        if rest[0] == 48:
            blocks[rest[:n]] = None
        rest = rest[n:]

radars = set()
for i, block in enumerate(blocks):
    with open(f"{sys.argv[2]}/block-{i:02}.ast", "wb") as f:
        f.write(block)
    # I048/010 comes first in a record, after the FSPEC, whose octets end at one with a clear low bit.
    end = next(k for k in range(3, len(block)) if not block[k] & 1)
    radars.add((block[end + 1], block[end + 2]))

with open(sys.argv[3], encoding="utf-8") as f:
    context = json.load(f)
for i, (sac, sic) in enumerate(sorted(radars)):
    context["sensor_sites"][f"cat048:{sac}/{sic}"] = {"lat_deg": 30.0 + i, "lon_deg": -30.0 - i}
json.dump(context, sys.stdout)
