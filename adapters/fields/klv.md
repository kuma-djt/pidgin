# klv field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [MISB ST 0601, UAS Datalink Local Set (item tags, mappings, checksum)](https://nsgreg.nga.mil/doc/view?i=5473)
- [SMPTE ST 336, Data Encoding Protocol Using Key-Length-Value (BER lengths and tags), as summarized in MISB ST 0601](https://nsgreg.nga.mil/doc/view?i=5473)
- [MISB ST 0102, Security Metadata Universal and Local Sets (tag 48)](https://nsgreg.nga.mil/doc/view?i=5458)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/key` | framing (rebuilt) | 16-byte Universal Label of the UAS Datalink Local Set: 06 0E 2B 34 02 0B 01 01 0E 01 03 01 01 00 00 00 | `any other`: quarantined. not a UAS Datalink Local Set packet |
| `/length` | framing (rebuilt) | BER length of the items: short form below 128, long form above. Every item has a BER-OID tag and a BER length too | `other`: quarantined. the packet does not end where its lengths say |
| `/2` | `time.observed_at` | Precision Time Stamp: uint64, microseconds since 1970-01-01T00:00:00Z (MISP time) | `missing`: unknown. the packet carries no time, though ST 0601 requires one: the record's time is unknown |
| `/3` | `identity.native_id` | Mission ID, text. identity.entity_id is klv:mission:<mission ID> when the packet has no tail number (4); otherwise carried as its bytes | none |
| `/4` | `identity.native_id` | Platform Tail Number, text. identity.entity_id is klv:tail:<tail number> | `missing with 3`: quarantined. no platform identity: ST 0601 lets a stream send it once, and this adapter reads one packet at a time |
| `/13` | `space.position` | Sensor Latitude: int32, 180 / (2^32 - 2) degree per step, WGS 84. The platform's own position | `-2147483648`: unknown. reserved: the sensor reports an error. With 14 the same, space.position is unknown<br>`missing`: absent. with 14 missing, space.position is absent; one without the other is quarantined |
| `/14` | `space.position` | Sensor Longitude: int32, 360 / (2^32 - 2) degree per step, WGS 84 | `-2147483648`: unknown. reserved: the sensor reports an error |
| `/15` | `space.altitude` | Sensor True Altitude: uint16, -900 to 19000 m above mean sea level in 19900 / 65535 m steps. space.altitude with reference MSL when 75 is missing; otherwise carried as its bytes | none |
| `/48` | extensions | Security Local Set (MISB ST 0102): the packet's own classification and release markings | `present`: quarantined. unless the ingest context's ST 0102 table maps every marking item exactly to the marking applied at ingest; then carried as its bytes, and never encoded |
| `/75` | `space.altitude` | Sensor Ellipsoid Height: uint16, -900 to 19000 m above the WGS 84 ellipsoid in 19900 / 65535 m steps. space.altitude with reference HAE | `missing`: value. space.altitude comes from 15, MSL, if present |
| `/79` | `space.speed` | Sensor North Velocity: int16, 654 / 65534 m/s per step. With 80, the source of truth for space.speed and space.course, derived as for MAVLink's vx and vy | `-32768`: unknown. reserved: with 80 the same, space.speed and space.course are unknown<br>`missing`: absent. with 80 missing, space.speed and space.course are absent; one without the other is quarantined |
| `/80` | `space.course` | Sensor East Velocity: int16, 654 / 65534 m/s per step. Course over ground is the bearing of (east, north) from true north | `-32768`: unknown. reserved: the sensor reports an error<br>`0 with 79 0`: absent. no direction of motion, so course is omitted |
| `/1` | framing (rebuilt) | Checksum: the last item, 2 bytes, the 16-bit running sum of every byte from the key to the checksum's own length, even bytes as the high byte | `mismatch or not last`: quarantined. the packet is corrupt |
| `/*` | extensions | Every other item, by its tag: carried as its value bytes, hex, and written back as it came | `repeated`: quarantined. a tag appears twice |
