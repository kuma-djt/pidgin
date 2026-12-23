# remoteid field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [OpenDroneID core C library, opendroneid.h: message layouts, field units and invalid values (ASTM F3411-22a, ASD-STAN EN 4709-002)](https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.h)
- [OpenDroneID core C library, opendroneid.c: encoders, decoders and checkPackContent (at most 2 Basic ID, 1 Location, 16 Authentication pages, 1 of each other message)](https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.c)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/message_type` | framing (rebuilt) | Byte 0 bits 4-7: 15 (0xF), a message pack | `0 to 5`: quarantined. a single message, as Bluetooth 4 sends them: no ID travels with its location<br>`6 to 14`: quarantined. not a message type |
| `/version` | extensions | Byte 0 bits 0-3: protocol version of the pack (0 ASTM F3411-19, 1 ASD-STAN EN 4709-002, 2 ASTM F3411-22a); a later version is read the same, as OpenDroneID reads it | none |
| `/single_message_size` | framing (rebuilt) | Bytes per message: 25 | `other`: quarantined. the messages cannot be read |
| `/count` | framing (rebuilt) | Messages in the pack, 1 to 9; the pack is exactly 3 + 25 x count bytes | `0, over 9, or not the length`: quarantined. the pack cannot be read |
| `/messages/*/type` | framing (rebuilt) | Byte 0 bits 4-7 of the message: 0 Basic ID, 1 Location, 2 Authentication, 3 Self ID, 4 System, 5 Operator ID | `6 to 15`: quarantined. not a message type, or a pack inside a pack<br>`more than allowed`: quarantined. over 2 Basic ID, 1 Location, 16 Authentication or 1 of any other message, as OpenDroneID refuses |
| `/messages/*/version` | extensions | Byte 0 bits 0-3 of the message: its protocol version | none |
| `/messages/*/basic_id/id_type` | extensions | Byte 1 bits 4-7: 0 none, 1 serial number (ANSI/CTA-2063-A), 2 CAA registration ID, 3 UTM-assigned UUID, 4 specific session ID | `0, or 5 to 15`: value. carried, never the drone's identity: none, or reserved |
| `/messages/*/basic_id/ua_type` | extensions | Byte 1 bits 0-3: aircraft type (0 none, 1 aeroplane, 2 helicopter or multirotor, 3 gyroplane, 4 hybrid lift, ... 15 other) | none |
| `/messages/*/basic_id/uas_id` | `identity.native_id` | Bytes 2-21: the ID. ID types 1 and 2 are printable ASCII padded with NUL, as text; the others are 20 bytes, as lower-case hex. The first Basic ID of type 1 to 4 with an ID is the drone: identity.entity_id is remoteid:<serial|caa|utm|session>:<ID>. Every Basic ID's ID is carried as it is | `empty`: value. all NUL: carried, never the drone's identity<br>`not NUL-padded printable ASCII`: quarantined. ID types 1 and 2 only: not a serial number or registration ID<br>`no Basic ID names the drone`: quarantined. the pack has no identity |
| `/messages/*/basic_id/reserved` | extensions | Bytes 22-24, reserved, as hex | `missing`: absent. all zero, as the standard sets them |
| `/messages/*/location/status` | extensions | Byte 1 bits 4-7: 0 undeclared, 1 ground, 2 airborne, 3 emergency, 4 Remote ID system failure | none |
| `/messages/*/location/reserved` | extensions | Byte 1 bit 3, reserved | `missing`: absent. zero |
| `/messages/*/location/height_type` | extensions | Byte 1 bit 2: height is 0 above the takeoff point, 1 above the ground | none |
| `/messages/*/location/ew_direction` | extensions | Byte 1 bit 1: direction adds 180 degrees | none |
| `/messages/*/location/speed_multiplier` | extensions | Byte 1 bit 0: horizontal speed in steps of 0.25 m/s (0) or 0.75 m/s above 63.75 m/s (1) | none |
| `/messages/*/location/direction` | extensions | Byte 2: course over ground in whole degrees from true north, plus 180 when ew_direction is set. With ew_direction, the source of truth for space.course | `361`: value. 181 with ew_direction: invalid, no value or unknown; space.course is unknown<br>`360 to 435 but 361`: quarantined. not a direction |
| `/messages/*/location/speed_horizontal` | extensions | Byte 3: ground speed, byte x 0.25 m/s, or 63.75 + byte x 0.75 m/s with speed_multiplier. With speed_multiplier, the source of truth for space.speed | `255 with speed_multiplier`: value. 255 m/s: invalid, no value or unknown; space.speed is unknown<br>`254 with speed_multiplier`: value. 254.25 m/s: that speed or more |
| `/messages/*/location/speed_vertical` | extensions | Byte 4, int8: vertical speed in steps of 0.5 m/s, up positive | `126`: value. 63 m/s: invalid, no value or unknown. Carried as is |
| `/messages/*/location/lat` | `space.position` | Bytes 5-8, int32: latitude in 1e-7 degree, WGS 84 | `0 with lon 0`: unknown. invalid, no value or unknown; space.position is unknown, never a point at 0, 0<br>`beyond 900000000`: quarantined. not a latitude |
| `/messages/*/location/lon` | `space.position` | Bytes 9-12, int32: longitude in 1e-7 degree, WGS 84 | `beyond 1800000000`: quarantined. not a longitude |
| `/messages/*/location/altitude_baro` | extensions | Bytes 13-14, uint16: pressure altitude (29.92 inHg), byte value x 0.5 - 1000 m | `0`: value. -1000 m: invalid, no value or unknown. Carried as is |
| `/messages/*/location/altitude_geo` | `space.altitude` | Bytes 15-16, uint16: geodetic altitude above the WGS 84 ellipsoid, value x 0.5 - 1000 m. The reference is HAE | `0`: unknown. -1000 m: invalid, no value or unknown |
| `/messages/*/location/height` | extensions | Bytes 17-18, uint16: height above the reference height_type names, value x 0.5 - 1000 m | `0`: value. -1000 m: invalid, no value or unknown. Carried as is |
| `/messages/*/location/horizontal_accuracy` | extensions | Byte 19 bits 0-3: horizontal accuracy class (0 unknown, 1 < 18.52 km ... 12 < 1 m) | none |
| `/messages/*/location/vertical_accuracy` | extensions | Byte 19 bits 4-7: geodetic vertical accuracy class (0 unknown, 1 < 150 m ... 6 < 1 m) | none |
| `/messages/*/location/speed_accuracy` | extensions | Byte 20 bits 0-3: speed accuracy class (0 unknown, 1 < 10 m/s ... 4 < 0.3 m/s) | none |
| `/messages/*/location/baro_accuracy` | extensions | Byte 20 bits 4-7: pressure altitude accuracy class, as vertical_accuracy | none |
| `/messages/*/location/timestamp` | extensions | Bytes 21-22, uint16: tenths of a second after the full hour (UTC) when the position was measured, 0 to 36000 | `65535`: value. invalid, no value or unknown; time.observed_at is unknown<br>`36001 to 65534`: quarantined. not a time after the hour |
| `/messages/*/location/timestamp_accuracy` | extensions | Byte 23 bits 0-3: timestamp accuracy in tenths of a second (0 unknown) | none |
| `/messages/*/location/reserved_2` | extensions | Byte 23 bits 4-7, reserved | `missing`: absent. zero |
| `/messages/*/location/reserved_3` | extensions | Byte 24, reserved | `missing`: absent. zero |
| `/derived_course` | `space.course` | Not a source field: the Location message's direction, degrees from true north | `361`: unknown. the drone does not say |
| `/derived_speed` | `space.speed` | Not a source field: the Location message's horizontal speed, m/s. The encoder keeps the source's byte and multiplier when they give the same speed, else writes the nearest step | `255`: unknown. the drone does not say |
| `/derived_observed_at` | `time.observed_at` | Not a source field: the timestamp as a UTC time, in the hour that puts it nearest the time the pack was received (time.received_at), to the tenth of a second | `timestamp 65535`: unknown. the drone does not say<br>`no received time`: unknown. nothing gives the hour |
| `/messages/*/auth` | extensions | Authentication message, bytes 1-24, as hex: one page of a signature or other proof, not checked | none |
| `/messages/*/self_id` | extensions | Self ID message, bytes 1-24, as hex: description type and text | none |
| `/messages/*/system` | extensions | System message, bytes 1-24, as hex: the operator's position, area and class. Not read yet | none |
| `/messages/*/operator_id` | extensions | Operator ID message, bytes 1-24, as hex: the operator's registration | none |
