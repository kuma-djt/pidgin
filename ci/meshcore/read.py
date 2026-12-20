"""Read one MeshCore packet the way the firmware does, for CI's outside checks.

CI only, like the other decoders in ci/: written from MeshCore's own documents and source at
0ec90837 (docs/packet_format.md, docs/payloads.md, Mesh::onRecvPacket, AdvertDataParser), not
from Pidgin's adapter, and the signature is checked with the `cryptography` package's Ed25519 as
the firmware checks it. Returns the advertisement's fields, or None for anything a MeshCore
node would not take as a valid advertisement or that is not one.
"""

import struct

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey


def advert(raw):
    if not raw:
        return None
    header, at = raw[0], 1
    if (header >> 2) & 0x0F != 4 or header >> 6 != 0:  # ADVERT, payload version 1
        return None
    if header & 0x03 in (0, 3):  # transport codes
        at += 4
    if len(raw) <= at:
        return None
    path_length = raw[at]
    if path_length >> 6 == 3:
        return None
    path = (path_length & 0x3F) * ((path_length >> 6) + 1)
    payload = raw[at + 1 + path:]
    if len(raw) < at + 1 + path or len(payload) > 184 or len(payload) < 101:
        return None
    key, ts, sig, app = payload[:32], payload[32:36], payload[36:100], payload[100:]
    if len(app) > 32:
        return None
    try:
        Ed25519PublicKey.from_public_bytes(key).verify(sig, key + ts + app)
    except InvalidSignature:
        return None
    flags, i = app[0], 1
    lat = lon = name = None
    if flags & 0x10:
        lat, lon = struct.unpack_from("<ii", app, i)  # raises past the end: not an advertisement
        i += 8
    i += 2 * bool(flags & 0x20) + 2 * bool(flags & 0x40)
    if i > len(app):
        return None
    if flags & 0x80:
        name = app[i:].decode("utf-8")  # raises when not UTF-8
    elif i != len(app):
        return None
    if lat is not None and (abs(lat) > 90_000_000 or abs(lon) > 180_000_000):
        return None
    return {"public_key": key.hex(), "timestamp": struct.unpack("<I", ts)[0], "lat": lat, "lon": lon, "name": name}
