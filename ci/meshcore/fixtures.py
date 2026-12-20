"""Write the MeshCore adapter's synthetic fixtures: signed node advertisements.

Not part of any crate and not run by CI: run it by hand to regenerate the fixtures, then
review the diff. The packets are laid out from MeshCore's packet format and payload documents
(docs/packet_format.md, docs/payloads.md at 0ec90837) and signed with the `cryptography`
package's Ed25519, as Mesh::createAdvert signs them: over the public key, the timestamp and the
app data. Keys come from fixed, fictional seeds, so the output is the same on every run.

    python3 ci/meshcore/fixtures.py fixtures/adapters/meshcore/in
"""

import os
import struct
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

ADVERT = 4
CHAT, REPEATER = 1, 2
LOCATION, FEATURE_1, FEATURE_2, NAME = 0x10, 0x20, 0x40, 0x80
# 2026-12-19T00:00:00Z.
T = 1_797_638_400


def key(seed):
    return Ed25519PrivateKey.from_private_bytes(bytes([seed]) * 32)


def app_data(node_type, lat=None, lon=None, feature_1=None, feature_2=None, name=None):
    flags, body = node_type, b""
    if lat is not None:
        flags |= LOCATION
        body += struct.pack("<ii", lat, lon)
    if feature_1 is not None:
        flags |= FEATURE_1
        body += struct.pack("<H", feature_1)
    if feature_2 is not None:
        flags |= FEATURE_2
        body += struct.pack("<H", feature_2)
    if name is not None:
        flags |= NAME
        body += name.encode()
    return bytes([flags]) + body


def advert(seed, timestamp, data, route=1, codes=None, hash_size=1, path=b""):
    sk = key(seed)
    pub = sk.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    ts = struct.pack("<I", timestamp)
    payload = pub + ts + sk.sign(pub + ts + data) + data
    out = bytes([ADVERT << 2 | route])
    if codes is not None:
        out += struct.pack("<HH", *codes)
    out += bytes([(hash_size - 1) << 6 | len(path) // hash_size]) + path
    return out + payload


def main(out):
    os.makedirs(out, exist_ok=True)
    files = {
        # A handheld chat node sharing its position, heard straight from the node (flood, no hops).
        "chat-node-located.bin": advert(1, T, app_data(CHAT, -33_865_143, 151_209_900, name="RUR-PATROL-1")),
        # A repeater three hops away over 2-byte path hashes, with region transport codes and
        # both reserved features: the longest header a packet carries.
        "repeater-transport-path.bin": advert(
            2, T + 60, app_data(REPEATER, 21_315_603, -157_858_093, feature_1=7, feature_2=0xFFFF, name="RUR-RPT-3"),
            route=0, codes=(0x1234, 0), hash_size=2, path=bytes.fromhex("a1b2c3d4e5f6")),
        # Location sharing off: no location in the app data, so the position is unknown.
        "no-location.bin": advert(3, T + 120, app_data(CHAT, name="RUR-QUIET")),
        # The firmware sends its configured location; 0, 0 when none is set.
        "location-not-set.bin": advert(4, T + 180, app_data(CHAT, 0, 0, name="RUR-NEW")),
        # Direct route, no name, south and west of the prime meridian and equator.
        "direct-no-name.bin": advert(5, T + 240, app_data(CHAT, -12_345_678, -98_765_432), route=2),
        # A name with a bell character in it: valid UTF-8, so the node is taken, but XML cannot
        # hold it, so TAK gets no callsign; the name stays in the record.
        "name-with-control-character.bin": advert(8, T + 300, app_data(CHAT, 47_606_209, -122_332_071, name="RUR\x07BELL")),
    }
    good = files["chat-node-located.bin"]
    files["truncated.bin"] = good[:60]
    # Someone moves the patrol 1 degree north and keeps its signature: it no longer verifies.
    forged = bytearray(good)
    lat_at = len(good) - len("RUR-PATROL-1") - 8
    forged[lat_at:lat_at + 4] = struct.pack("<i", -32_865_143)
    files["forged-position.bin"] = bytes(forged)
    files["latitude-out-of-range.bin"] = advert(6, T, app_data(CHAT, 90_000_001, 0))
    # 33 bytes of app data: the firmware signs and reads only 32.
    files["app-data-too-long.bin"] = advert(7, T, app_data(CHAT, 1, 1, name="X" * 24))
    # A group text message: encrypted for a channel, not a position.
    files["group-text-not-mapped.bin"] = bytes([5 << 2 | 1, 0x00, 0x11]) + bytes(range(2, 40))
    for name, data in files.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)


if __name__ == "__main__":
    main(sys.argv[1])
