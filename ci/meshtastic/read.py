"""Read Meshtastic units with Meshtastic's own compiled schema, for ci/tak_check.py.

CI only: each unit is one MQTT payload, parsed by Google's protobuf library with the schema
ci/meshtastic/fetch.sh fetches (on PYTHONPATH). The scale of each value is taken from the pinned
firmware (37db8538): ground_speed is km/h and ground_track 1e-5 degree (GPS.cpp), altitude is
above mean sea level and altitude_hae above the ellipsoid, and a speed or track of 0 is also what
it sends with no measurement (PositionModule.cpp). Pidgin's own output is never read.

position() returns None for a unit Pidgin must quarantine, else the position as a dict, with None
for what the node did not say.
"""

from google.protobuf.unknown_fields import UnknownFieldSet
from meshtastic.protobuf import mesh_pb2, mqtt_pb2, portnums_pb2


def position(raw):
    env = mqtt_pb2.ServiceEnvelope.FromString(raw)  # raises when it is not one
    packet = env.packet
    node = getattr(packet, "from")
    if packet.WhichOneof("payload_variant") != "decoded" or node in (0, 0xFFFFFFFF):
        return None
    if packet.decoded.portnum != portnums_pb2.POSITION_APP or not packet.decoded.payload:
        return None
    p = mesh_pb2.Position.FromString(packet.decoded.payload)
    if any(len(UnknownFieldSet(m)) for m in (env, packet, packet.decoded, p)):
        return None
    if abs(p.latitude_i) > 900000000 or abs(p.longitude_i) > 1800000000 or p.ground_track >= 36000000:
        return None
    located = p.HasField("latitude_i") and p.HasField("longitude_i") and (p.latitude_i, p.longitude_i) != (0, 0)
    return {
        "node": f"!{node:08x}",
        "lat": p.latitude_i / 1e7 if located else None,
        "lon": p.longitude_i / 1e7 if located else None,
        "msl": p.altitude if p.HasField("altitude") else None,
        "hae": p.altitude_hae if p.HasField("altitude_hae") else None,
        "speed": p.ground_speed / 3.6 or None,
        "course": p.ground_track / 1e5 or None,
        "fix_ms": p.timestamp * 1000 + p.timestamp_millis_adjust if p.timestamp else None,
    }
