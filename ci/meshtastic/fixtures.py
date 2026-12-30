"""Write the Meshtastic adapter's synthetic fixtures with Meshtastic's own compiled schema.

Each file is one MQTT payload as a gateway publishes it (MQTT::onSend in the firmware at
37db8538): a ServiceEnvelope around the packet, serialized by Google's protobuf library, which
writes fields in number order as the firmware's nanopb does. Nodes, places and values are
fictional. CI writes them again and compares them with the committed ones.

    PYTHONPATH=<fetch.sh dir>/py python3 -P ci/meshtastic/fixtures.py fixtures/adapters/meshtastic/in
"""

import os
import sys

from meshtastic.protobuf import mesh_pb2, mqtt_pb2, portnums_pb2

# 2026-12-19T00:00:00Z.
T = 1_797_638_400
GATEWAY = "!52555201"


def blurred(coordinate, bits):
    """The middle of the cell of 2^(32 - bits) units the coordinate is in (truncateCoordinate)."""
    cell = 1 << (32 - bits)
    return coordinate // cell * cell + cell // 2


def message(node, position=None, port=portnums_pb2.POSITION_APP, payload=None, data={}, **packet):
    if position is not None:
        payload = mesh_pb2.Position(**position).SerializeToString()
    fields = {"from": node, "to": 0xFFFFFFFF, "id": 0x1A2B3C00 + (node & 0xFF), "rx_time": T + 2, "rx_snr": 6.25,
              "hop_limit": 3, "priority": 10, "rx_rssi": -87, "hop_start": 3, "relay_node": node & 0xFF,
              "transport_mechanism": 1, **packet}
    if "encrypted" not in fields:
        fields["decoded"] = mesh_pb2.Data(portnum=port, payload=payload or b"", **{"bitfield": 1, **data})
    return mqtt_pb2.ServiceEnvelope(packet=mesh_pb2.MeshPacket(**fields), channel_id="RUR-NET",
                                    gateway_id=GATEWAY).SerializeToString()


def main(out):
    os.makedirs(out, exist_ok=True)
    # The position flags a node has by default: altitude above MSL, speed, heading, PDOP, satellites.
    vehicle = dict(latitude_i=-338651430, longitude_i=1512099000, altitude=58, time=T, location_source="LOC_INTERNAL",
                   PDOP=142, ground_speed=54, ground_track=27_350_000, sats_in_view=11, precision_bits=32)
    files = {
        "vehicle-moving.bin": message(0x52555210, vehicle),
        # Firmware 2.8 with the timestamp, HAE, geoid and sequence flags on, and a signature the gateway checked.
        "fix-time-hae-signed.bin": message(
            0x52555211, dict(latitude_i=213156030, longitude_i=-1578580930, time=T + 60, location_source="LOC_INTERNAL",
                             timestamp=T + 55, timestamp_millis_adjust=250, altitude_hae=-3,
                             altitude_geoidal_separation=18, HDOP=90, VDOP=120, ground_speed=7, ground_track=100_000,
                             fix_quality=1, fix_type=3, sats_in_view=9, seq_number=41, precision_bits=32),
            data={"xeddsa_signature": bytes(range(64))}, xeddsa_signed=True),
        # A relay on a roof, its position typed in, blurred to 14 bits by its channel: at rest, no course.
        "fixed-node-blurred.bin": message(
            0x52555212, dict(latitude_i=blurred(476062090, 14), longitude_i=blurred(-1223320710, 14), altitude=0,
                             time=T + 120, location_source="LOC_MANUAL", ground_speed=0, ground_track=0,
                             precision_bits=14)),
        # Both altitudes: the one above the ellipsoid is the one mapped.
        "both-altitudes.bin": message(0x52555213, {**vehicle, "altitude_hae": 80}),
        # A node that sends only where it is, on a gateway that names nothing else.
        "bare-position.bin": mqtt_pb2.ServiceEnvelope(packet=mesh_pb2.MeshPacket(**{
            "from": 0x52555214, "decoded": mesh_pb2.Data(portnum=portnums_pb2.POSITION_APP, payload=mesh_pb2.Position(
                latitude_i=900000000, longitude_i=-1800000000).SerializeToString())})).SerializeToString(),
        # Every field a position message can carry.
        "every-field.bin": message(
            0x00000010, dict(latitude_i=-1, longitude_i=1, altitude=-413, time=T, location_source="LOC_EXTERNAL",
                             altitude_source="ALT_BAROMETRIC", timestamp=T, timestamp_millis_adjust=-125,
                             altitude_hae=-400, altitude_geoidal_separation=-13, PDOP=1, HDOP=2, VDOP=3,
                             gps_accuracy=3000, ground_speed=1, ground_track=35_999_999, fix_quality=2, fix_type=2,
                             sats_in_view=4, sensor_id=1, next_update=900, seq_number=0xFFFFFFFF, precision_bits=32),
            data=dict(want_response=True, dest=1, source=2, request_id=3, reply_id=4, emoji=5, bitfield=3,
                      xeddsa_signature=b"\xff" * 64),
            channel=2, want_ack=True, delayed=1, via_mqtt=True, public_key=b"\x01" * 32, pki_encrypted=True, next_hop=7,
            tx_after=9, xeddsa_signed=True, ack_proof_status=1, slot_parity=2),
        "position-zero.bin": message(0x52555215, dict(latitude_i=0, longitude_i=0, time=T, precision_bits=32)),
        "longitude-only.bin": message(0x52555216, dict(longitude_i=1512099000, time=T)),
        "encrypted.bin": message(0x52555217, encrypted=bytes(range(40)), channel=8),
        "text-message.bin": message(0x52555218, port=portnums_pb2.TEXT_MESSAGE_APP, payload=b"RUR radio check"),
        "position-request.bin": message(0x52555219, data={"want_response": True}),
        "no-sender.bin": message(0, vehicle),
        "sender-broadcast.bin": message(0xFFFFFFFF, vehicle),
        "latitude-out-of-range.bin": message(0x5255521A, {**vehicle, "latitude_i": 900000001}),
        "track-out-of-range.bin": message(0x5255521B, {**vehicle, "ground_track": 36_000_000}),
        # What firmware before 2.8 publishes on its JSON topics.
        "json-topic.bin": b'{"channel":0,"from":1381323280,"payload":{"latitude_i":-338651430},"type":"position"}',
    }
    files["truncated.bin"] = files["vehicle-moving.bin"][:40]
    # Field 99, a varint: from a schema newer than this one.
    files["field-not-in-the-schema.bin"] = files["vehicle-moving.bin"] + b"\x98\x06\x01"
    for name, data in files.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)


if __name__ == "__main__":
    main(sys.argv[1])
