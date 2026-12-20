# meshcore field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [MeshCore packet format (header, transport codes, path length, path, payload)](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/packet_format.md)
- [MeshCore payloads, node advertisement and its app data](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/payloads.md#node-advertisement)
- [MeshCore Mesh::onRecvPacket and Mesh::createAdvert: the signature covers the key, the time and at most 32 bytes of app data](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/src/Mesh.cpp#L252-L292)
- [MeshCore AdvertDataBuilder::encodeTo: field order; CommonCLI::buildAdvertData sends the configured location, 0, 0 when none is set](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/src/helpers/AdvertDataHelpers.cpp#L4-L28)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/route_type` | extensions | Header bits 0-1: 0 transport flood, 1 flood, 2 direct, 3 transport direct | none |
| `/payload_type` | framing (rebuilt) | Header bits 2-5: 4, ADVERT | `other`: quarantined. not mapped by this adapter; the payload type is named |
| `/payload_version` | framing (rebuilt) | Header bits 6-7: 0, payload version 1, the only one defined | `1 to 3`: quarantined. a future payload version, not defined yet |
| `/transport_codes/*` | extensions | Two uint16 transport codes, only with route types 0 and 3: the first from the region scope, the second reserved | `missing`: absent. route types 1 and 2 carry none |
| `/path_length` | framing (rebuilt) | Bits 0-5 the hop count, bits 6-7 the path hash size minus 1: the path is hops times size bytes, at most 64 | `size code 3`: quarantined. reserved<br>`path over 64 bytes`: quarantined. beyond MAX_PATH_SIZE |
| `/path_hash_size` | extensions | Bytes in each path hash, 1 to 3, from path_length bits 6-7 | none |
| `/path` | extensions | The hashes of the repeaters the packet has passed, as lower-case hex | `empty`: value. no hops: heard straight from the node |
| `/public_key` | `identity.native_id` | The node's Ed25519 public key, 32 bytes, as lower-case hex: the node itself. identity.entity_id is meshcore:<key> | none |
| `/timestamp` | `time.observed_at` | uint32, seconds since the Unix epoch on the node's own clock when it made the advertisement. The firmware's clock starts at 2024-05-15T20:52:31Z until something sets it, so a node never set reports a time after that | none |
| `/signature` | extensions | Ed25519 signature, 64 bytes as lower-case hex, by the public key over the key, the timestamp and the app data | `does not verify`: quarantined. not signed by the key's holder, or changed since: the firmware drops it too |
| `/app_data/flags` | extensions | Bits 0-3 the node type (1 chat, 2 repeater, 3 room server, 4 sensor); bit 4 location, bit 5 feature 1, bit 6 feature 2, bit 7 name present | none |
| `/app_data/lat` | `space.position` | int32, latitude in millionths of a degree. MeshCore names no datum; read as WGS 84, as GPS gives it | `missing`: unknown. the location flag is clear: the node does not say where it is. space.position is unknown<br>`0 with lon 0`: unknown. the firmware sends 0, 0 when no location is set; space.position is unknown, never a point at 0, 0<br>`beyond 90000000`: quarantined. not a latitude |
| `/app_data/lon` | `space.position` | int32, longitude in millionths of a degree | `beyond 180000000`: quarantined. not a longitude |
| `/app_data/feature_1` | extensions | uint16, reserved for future use | `missing`: absent. flag bit 5 is clear |
| `/app_data/feature_2` | extensions | uint16, reserved for future use | `missing`: absent. flag bit 6 is clear |
| `/app_data/name` | extensions | The node's name, UTF-8: the rest of the app data | `missing`: absent. flag bit 7 is clear<br>`not UTF-8`: quarantined. the firmware writes only whole UTF-8 characters |
| `/app_data` | framing (rebuilt) | At most 32 bytes (MAX_ADVERT_DATA_SIZE), exactly the fields its flags name | `over 32 bytes`: quarantined. the firmware signs and reads only the first 32<br>`too short or bytes left over`: quarantined. the flags and the bytes disagree |
