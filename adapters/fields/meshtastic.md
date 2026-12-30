# meshtastic field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [Meshtastic mqtt.proto: ServiceEnvelope](https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mqtt.proto#L17)
- [Meshtastic mesh.proto: Position (L23), Data (L1290), MeshPacket (L1715)](https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mesh.proto#L23)
- [Meshtastic GPS::lookForLocation: ground_track in 1e-5 degree, ground_speed in km/h](https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/gps/GPS.cpp#L2561-L2572)
- [Meshtastic PositionModule::allocPositionPacket: what each field holds, and which are sent](https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/modules/PositionModule.cpp#L183)
- [Meshtastic truncateCoordinate: how a position is blurred to precision_bits](https://github.com/meshtastic/firmware/blob/37db8538649a0e33b8b0dcf8c9407b5fbb568a52/src/mesh/PositionPrecision.cpp#L46)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/packet/from` | `identity.native_id` | fixed32, the number of the node the position is about, written `!` and eight hex digits as Meshtastic writes a node ID. identity.entity_id is meshtastic:<node ID> | `missing or 0`: quarantined. no node<br>`4294967295`: quarantined. the broadcast address, not a node |
| `/packet/to` | extensions | fixed32, the node it was sent to; 4294967295 is every node | `missing`: absent. 0 is not sent |
| `/packet/channel` | extensions | uint32, the channel's index on the gateway | `missing`: absent. 0 is not sent |
| `/packet/encrypted` | framing (rebuilt) | bytes, a packet the gateway publishes as it was sent over the air | `present`: quarantined. only a holder of the channel key can read it; turn MQTT encryption off on the gateway |
| `/packet/id` | extensions | fixed32, the packet's ID, unique per sender for a while | `missing`: absent. 0 is not sent |
| `/packet/rx_time` | extensions | fixed32, seconds since the Unix epoch on the gateway's clock when it heard the packet | `missing`: absent. 0 is not sent |
| `/packet/rx_snr` | extensions | float, signal-to-noise ratio at the gateway, dB | `missing`: absent. 0 is not sent |
| `/packet/hop_limit` | extensions | uint32, hops the packet had left | `missing`: absent. 0 is not sent |
| `/packet/want_ack` | extensions | bool, the sender asked for an acknowledgement | `missing`: absent. 0 is not sent |
| `/packet/priority` | extensions | The sending priority, as its number: 10 background, 64 default, 70 reliable, 120 acknowledgement | `missing`: absent. 0 is not sent |
| `/packet/rx_rssi` | extensions | int32, signal strength at the gateway, dBm | `missing`: absent. 0 is not sent |
| `/packet/delayed` | extensions | Why the packet was delayed, as its number; no longer used | `missing`: absent. 0 is not sent |
| `/packet/via_mqtt` | extensions | bool, the packet reached this mesh over MQTT | `missing`: absent. 0 is not sent |
| `/packet/hop_start` | extensions | uint32, the hop limit the packet began with | `missing`: absent. 0 is not sent |
| `/packet/public_key` | extensions | bytes as lower-case hex, the sender's public key for a direct encrypted packet | `missing`: absent. 0 is not sent |
| `/packet/pki_encrypted` | extensions | bool, the packet was encrypted with the receiver's public key | `missing`: absent. 0 is not sent |
| `/packet/next_hop` | extensions | uint32, last byte of the node meant to relay it | `missing`: absent. 0 is not sent |
| `/packet/relay_node` | extensions | uint32, last byte of the node that relayed it | `missing`: absent. 0 is not sent |
| `/packet/tx_after` | extensions | uint32, internal to the firmware | `missing`: absent. 0 is not sent |
| `/packet/transport_mechanism` | extensions | How the packet reached the gateway, as its number: 0 its own, 1 LoRa, 5 MQTT, 6 multicast UDP | `missing`: absent. 0 is not sent |
| `/packet/xeddsa_signed` | extensions | bool, the gateway says it verified the sender's signature. Its word: Pidgin does not check the signature | `missing`: absent. 0 is not sent |
| `/packet/ack_proof_status` | extensions | The gateway's check of an acknowledgement, as its number | `missing`: absent. 0 is not sent |
| `/packet/slot_parity` | extensions | Which transmit slots the packet may use, as its number | `missing`: absent. 0 is not sent |
| `/packet/decoded/portnum` | framing (rebuilt) | What the payload is: 3, POSITION_APP | `other`: quarantined. not a position; the port number is named |
| `/packet/decoded/payload` | framing (rebuilt) | bytes, a Position message, its fields below | `missing or empty`: quarantined. no position: a bare request for one |
| `/packet/decoded/want_response` | extensions | bool, the sender asks for the receiver's position back | `missing`: absent. 0 is not sent |
| `/packet/decoded/dest` | extensions | fixed32, set only on routed messages | `missing`: absent. 0 is not sent |
| `/packet/decoded/source` | extensions | fixed32, set only on routed messages | `missing`: absent. 0 is not sent |
| `/packet/decoded/request_id` | extensions | fixed32, the packet this one answers | `missing`: absent. 0 is not sent |
| `/packet/decoded/reply_id` | extensions | fixed32, the message this one replies to | `missing`: absent. 0 is not sent |
| `/packet/decoded/emoji` | extensions | fixed32, not used by a position | `missing`: absent. 0 is not sent |
| `/packet/decoded/bitfield` | extensions | uint32 of flags; bit 0 is the sender's consent to be published over MQTT | `missing`: absent. an older node, or 0 |
| `/packet/decoded/xeddsa_signature` | extensions | bytes as lower-case hex, the sender's signature. Carried, not checked: the sender's key is not in the message | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/latitude_i` | `space.position` | sfixed32, WGS 84 latitude in units of 1e-7 degree. Where precision_bits is under 32 the sender has blurred it | `0 with longitude_i 0`: unknown. no position set; never a point at 0, 0<br>`missing`: unknown. either coordinate missing: space.position is unknown, and one sent alone is kept as an extension<br>`beyond 900000000`: quarantined. not a latitude |
| `/packet/decoded/payload/longitude_i` | `space.position` | sfixed32, WGS 84 longitude in units of 1e-7 degree | `missing`: unknown. as for latitude_i<br>`beyond 1800000000`: quarantined. not a longitude |
| `/packet/decoded/payload/altitude` | `space.altitude` | int32, metres above mean sea level. The reference is MSL, never assumed to be HAE | `missing`: absent. the node sends no altitude, or altitude_hae in its place<br>`sent with altitude_hae`: value. altitude_hae is mapped, this one is kept as an extension |
| `/packet/decoded/payload/time` | extensions | fixed32, seconds since the Unix epoch on the node's clock when it sent the message, not when it was at the position: a node resends its last fix, or a position typed in | `missing`: absent. the node has no trusted clock |
| `/packet/decoded/payload/location_source` | extensions | LOC_MANUAL typed in, LOC_INTERNAL the node's own GPS, LOC_EXTERNAL the phone's | `missing`: absent. LOC_UNSET, not said |
| `/packet/decoded/payload/altitude_source` | extensions | ALT_MANUAL, ALT_INTERNAL, ALT_EXTERNAL or ALT_BAROMETRIC | `missing`: absent. ALT_UNSET, not said |
| `/packet/decoded/payload/timestamp` | `time.observed_at` | fixed32, seconds since the Unix epoch: the time of the GPS fix | `missing or 0`: unknown. sent only when the node's Timestamp position flag is on, which it is not by default. time.observed_at is unknown; /time is not put in its place |
| `/packet/decoded/payload/timestamp_millis_adjust` | `time.observed_at` | int32, milliseconds to add to timestamp. Also kept as an extension, as the sum does not say how it was split | `missing`: value. nothing to add<br>`without timestamp`: value. no time to add it to |
| `/packet/decoded/payload/altitude_hae` | `space.altitude` | sint32, metres above the WGS 84 ellipsoid (HAE) | `missing`: absent. the node sends altitude, or none |
| `/packet/decoded/payload/altitude_geoidal_separation` | extensions | sint32, metres, the geoid's height above the ellipsoid as the GPS gives it | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/PDOP` | extensions | uint32, position dilution of precision times 100 | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/HDOP` | extensions | uint32, horizontal dilution of precision times 100 | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/VDOP` | extensions | uint32, vertical dilution of precision times 100 | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/gps_accuracy` | extensions | uint32, mm: a constant of the GPS receiver, to be multiplied by a DOP. Not an error of this position, so not space uncertainty | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/ground_speed` | `space.speed` | uint32, whole km/h | `missing`: absent. the node's Speed position flag is off<br>`0`: unknown. the firmware sends 0 with no measurement as well as at rest and under 1 km/h |
| `/packet/decoded/payload/ground_track` | `space.course` | uint32, units of 1e-5 degree clockwise from true north, as the firmware and the phone apps write it. The schema's comment says 1/100 degree, which none of them writes | `missing`: absent. the node's Heading position flag is off<br>`0`: unknown. the firmware sends 0 with no measurement as well as for north<br>`36000000 and over`: quarantined. not a course |
| `/packet/decoded/payload/fix_quality` | extensions | uint32, GPS fix quality from the NMEA GGA sentence | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/fix_type` | extensions | uint32, GPS fix type from the NMEA GSA sentence: 2 2D, 3 3D | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/sats_in_view` | extensions | uint32, satellites in view | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/sensor_id` | extensions | uint32, which position sensor, where a node has several | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/next_update` | extensions | uint32, seconds until the next update | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/seq_number` | extensions | uint32, counts the position messages since the node started | `missing`: absent. 0 is not sent |
| `/packet/decoded/payload/precision_bits` | extensions | uint32, how many leading bits of latitude_i and longitude_i are real. Under 32 the sender has moved the position to the middle of a cell 2^(32 - bits) units wide, so the node is anywhere in it | `missing`: absent. how precise the position is, is not said |
| `/channel_id` | extensions | The channel's name on the gateway | `missing`: absent. 0 is not sent |
| `/gateway_id` | extensions | The node ID of the gateway that published the message | `missing`: absent. 0 is not sent |
