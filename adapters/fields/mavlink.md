# mavlink field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [MAVLink Developer Guide, Serialization (packet format, CRC, payload truncation)](https://mavlink.io/en/guide/serialization.html)
- [MAVLink common message set, GLOBAL_POSITION_INT (#33)](https://mavlink.io/en/messages/common.html#GLOBAL_POSITION_INT)
- [ArduPilot Copter-4.6.3, GCS_MAVLINK::send_global_position_int: sends the last location, all zeros before the first fix](https://github.com/ArduPilot/ardupilot/blob/Copter-4.6.3/libraries/GCS_MAVLink/GCS_Common.cpp#L5866-L5889)
- [MAVLink common message set, SYSTEM_TIME (#2)](https://mavlink.io/en/messages/common.html#SYSTEM_TIME)
- [ArduPilot Copter-4.6.3, GCS_MAVLINK::send_system_time: UTC from the RTC (0 when it has none) and millis() since boot](https://github.com/ArduPilot/ardupilot/blob/Copter-4.6.3/libraries/GCS_MAVLink/GCS_Common.cpp#L2049-L2063)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/magic` | extensions | Start of frame: 254 (0xFE) for MAVLink 1, 253 (0xFD) for MAVLink 2 | `any other`: quarantined. not a MAVLink frame |
| `/len` | framing (rebuilt) | Payload length in bytes: 28 in MAVLink 1; 1 to 28 in MAVLink 2, which drops trailing zero bytes | `other`: quarantined. the frame cannot be read |
| `/incompat_flags` | framing (rebuilt) | MAVLink 2 only: flags a reader must understand. Bit 0 is MAVLINK_IFLAG_SIGNED | `nonzero`: quarantined. a signed frame's signature can be neither checked nor rebuilt without the link key; other bits are undefined |
| `/compat_flags` | extensions | MAVLink 2 only: flags a reader may ignore | `missing`: absent. MAVLink 1 frame |
| `/seq` | extensions | Packet sequence number, 0 to 255, per sender | none |
| `/sysid` | `identity.native_id` | System ID of the sender: one vehicle. identity.entity_id is mavlink:<sysid> | none |
| `/compid` | extensions | Component ID of the sender within the vehicle (1 is the autopilot) | none |
| `/msgid` | framing (rebuilt) | Message ID: 33, GLOBAL_POSITION_INT | `2`: quarantined. SYSTEM_TIME: read as the sender's clock before decoding (Clocks), never a record<br>`other`: quarantined. not mapped by this adapter; the message ID is named |
| `/payload/time_boot_ms` | extensions | Milliseconds since the sender booted: the time of the position on the sender's boot clock. ArduPilot sends the time it sends the message | none |
| `/payload/derived_observed_at` | `time.observed_at` | Not a source field: time_boot_ms as a UTC time, from the latest SYSTEM_TIME (#2) earlier in the feed from the same system and component: its time_unix_usec plus (time_boot_ms - its time_boot_ms) ms, to the microsecond | `no SYSTEM_TIME yet`: unknown. nothing ties the boot clock to a time of day<br>`time_unix_usec 0`: unknown. the sender has no clock yet (ArduPilot sends 0 before GPS or a ground station sets it); an earlier pairing is dropped<br>`before the SYSTEM_TIME`: unknown. time_boot_ms is less than the SYSTEM_TIME's: the sender rebooted, or frames arrived out of order. Never dated backwards |
| `/payload/lat` | `space.position` | Latitude, degE7 (1e-7 degree), WGS 84 | `0 with lon 0`: unknown. MAVLink defines no unknown value; ArduPilot sends its last location, all zeros, before its first fix. space.position is unknown, never a point at 0, 0<br>`beyond 900000000`: quarantined. not a latitude |
| `/payload/lon` | `space.position` | Longitude, degE7 (1e-7 degree), WGS 84 | `beyond 1800000000`: quarantined. not a longitude |
| `/payload/alt` | `space.altitude` | Altitude above mean sea level, mm. The reference is MSL, never assumed to be HAE | none |
| `/payload/relative_alt` | extensions | Altitude above the vehicle's home position, mm | none |
| `/payload/vx` | extensions | Ground speed towards north, cm/s. With vy, the source of truth for space.speed and space.course, which are derived from them | none |
| `/payload/vy` | extensions | Ground speed towards east, cm/s | none |
| `/payload/derived_speed` | `space.speed` | Not a source field: speed derived from vx and vy as 0.01 * sqrt(vx^2 + vy^2) m/s. Not exactly invertible: the encoder keeps the source's vx and vy when speed and course agree with them, and otherwise rebuilds each from speed and course to the nearest cm/s | none |
| `/payload/derived_course` | `space.course` | Not a source field: course over ground derived as the bearing of (vy east, vx north), degrees from true north | `0,0`: absent. vx and vy both zero: no direction of motion, so course is omitted |
| `/payload/vz` | extensions | Ground speed downwards, cm/s | none |
| `/payload/hdg` | extensions | Vehicle heading (yaw), cdeg, 0 to 35999. Where the nose points, not the course over ground | `65535`: value. UINT16_MAX: heading unknown. Carried as is, never read as a heading<br>`36000 to 65534`: quarantined. not a heading |
| `/crc` | framing (rebuilt) | CRC-16/MCRF4XX of the frame after the magic byte, then CRC_EXTRA (104 for #33, 137 for #2) | `mismatch`: quarantined. the frame is corrupt |
