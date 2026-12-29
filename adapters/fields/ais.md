# ais field rules

Generated from the adapter's field table by `cargo test`; do not edit by hand.

Every source field, where it goes, and what its missing, null, empty and sentinel values mean. `unknown` becomes `{"$unknown": true}`, `absent` omits the primitive, `value` is carried as a real value, `quarantined` rejects the unit with a reason.

Public sources:

- [ITU-R M.1371-5, Technical characteristics for an automatic identification system (Annex 8: message formats)](https://www.itu.int/rec/R-REC-M.1371)
- [gpsd, AIVDM/AIVDO protocol decoding](https://gpsd.gitlab.io/gpsd/AIVDM.html)

| Source field | Goes to | Meaning | Special values |
|---|---|---|---|
| `/sentences/*/talker` | extensions | Talker and sentence: AIVDM (other ships) or AIVDO (own ship), with any two-letter talker | `other`: quarantined. Only *VDM and *VDO sentences carry AIS messages |
| `/sentences/*/total` | framing (rebuilt) | Number of fragments in this message, 1 to 9 | `mismatch`: quarantined. Fragments out of order, missing or with different totals |
| `/sentences/*/number` | framing (rebuilt) | Fragment number, 1 to total | none |
| `/sentences/*/seq_id` | extensions | Sequential message ID tying fragments together, 0 to 9 | `empty`: absent. Usual for one-fragment messages; the extension is omitted |
| `/sentences/*/channel` | extensions | Radio channel: A, B, 1 or 2 | `empty`: absent. Channel not reported; the extension is omitted |
| `/sentences/*/payload_chars` | extensions | Armored payload characters in this fragment: where the sender split the message | none |
| `/sentences/*/fill` | framing (rebuilt) | Fill bits after the payload, 0 to 5; rebuilt from the message length | `other`: quarantined. Fill on a non-final fragment, or a payload length that does not match the message type |
| `/sentences/*/checksum` | framing (rebuilt) | XOR of the characters between ! and *, two hex digits | `mismatch`: quarantined. A checksum that does not match quarantines the message |
| `/sentences/*/end` | extensions | Line terminator after the sentence: CR LF or LF | `missing`: absent. Last line with no terminator; the extension is omitted |
| `/padding` | framing (rebuilt) | Value of the fill bits after the message; senders should send zeros and the encoder writes zeros | `non-zero`: value. Carries no data; the round trip names it as a difference |
| `/msg/type` | extensions | Message type: 1, 2, 3 (class A position), 5 (static and voyage), 18 (class B position) | `24`: quarantined. Class B static data: part A is read for the ship's name before decoding (Names), never a record<br>`other`: quarantined. Other message types are not supported by this adapter |
| `/msg/repeat` | extensions | Repeat indicator, 0 to 3 | none |
| `/msg/mmsi` | `identity.native_id` | MMSI, 30 bits, written as a decimal string; entity ID is ais:<mmsi> | none |
| `/msg/status` | extensions | Navigational status, 0 to 15 (types 1-3) | `15`: unknown. Not defined (default) |
| `/msg/turn` | extensions | Rate of turn indicator, signed (types 1-3) | `-128`: unknown. No turn information available (default)<br>`127`: value. Turning right at more than 5 degrees per 30 s, no rate sensor<br>`-127`: value. Turning left at more than 5 degrees per 30 s, no rate sensor |
| `/msg/speed` | `space.speed` | Speed over ground, 1/10 knot, converted to m/s | `1023`: unknown. Not available<br>`1022`: unknown. 102.2 knots or more: a lower bound, not a value, so speed is unknown and the raw 1022 rides in extensions |
| `/msg/accuracy` | extensions | Position accuracy flag: 1 better than 10 m, 0 worse than 10 m (a bound, not a CEP) | none |
| `/msg/lon` | `space.position` | Longitude, 1/10000 minute, WGS84 | `108600000`: unknown. 181 degrees: not available. Position is unknown<br>`one side`: unknown. If only one of lat and lon is not available, position is unknown and both raw values ride in extensions<br>`other`: quarantined. Beyond +-180 degrees and not 181 |
| `/msg/lat` | `space.position` | Latitude, 1/10000 minute, WGS84 | `54600000`: unknown. 91 degrees: not available. Position is unknown<br>`other`: quarantined. Beyond +-90 degrees and not 91 |
| `/msg/course` | `space.course` | Course over ground, 1/10 degree, true north | `3600`: unknown. Not available<br>`other`: quarantined. 3601 to 4095 are not used |
| `/msg/heading` | extensions | True heading, degrees, 0 to 359 (no envelope primitive for heading) | `511`: unknown. Not available |
| `/msg/second` | extensions | UTC second when the report was made. Only the second, so time.observed_at is unknown: a full time is never inferred | `60`: unknown. Time stamp not available<br>`61`: value. Positioning system in manual input mode<br>`62`: value. Electronic position fixing system in estimated (dead reckoning) mode<br>`63`: value. Positioning system inoperative |
| `/msg/maneuver` | extensions | Special manoeuvre indicator (types 1-3) | `0`: unknown. Not available |
| `/msg/spare` | extensions | Spare bits, carried as sent | none |
| `/msg/raim` | extensions | RAIM flag | none |
| `/msg/radio` | extensions | Communication state (types 1-3: 19 bits, type 18: 20 bits) | none |
| `/msg/reserved` | extensions | Regional reserved bits (type 18) | none |
| `/msg/regional` | extensions | Regional reserved bits (type 18) | none |
| `/msg/cs` | extensions | Class B unit flag (type 18) | none |
| `/msg/display` | extensions | Display flag (type 18) | none |
| `/msg/dsc` | extensions | DSC flag (type 18) | none |
| `/msg/band` | extensions | Band flag (type 18) | none |
| `/msg/msg22` | extensions | Message 22 flag (type 18) | none |
| `/msg/assigned` | extensions | Assigned mode flag (type 18) | none |
| `/msg/ais_version` | extensions | AIS version indicator (type 5) | none |
| `/msg/imo` | extensions | IMO number (type 5) | `0`: unknown. Not available |
| `/msg/callsign` | extensions | Call sign, 7 six-bit characters, carried with its @ padding (type 5) | `@@@@@@@`: unknown. Not available |
| `/msg/shipname` | extensions | Vessel name, 20 six-bit characters, carried with its @ padding (type 5) | `@@@@@@@@@@@@@@@@@@@@`: unknown. Not available |
| `/msg/shiptype` | extensions | Type of ship and cargo (type 5) | `0`: unknown. Not available or no ship |
| `/msg/to_bow` | extensions | Metres from reference point to bow (type 5) | `0`: unknown. Not available<br>`511`: value. 511 m or more |
| `/msg/to_stern` | extensions | Metres from reference point to stern (type 5) | `0`: unknown. Not available<br>`511`: value. 511 m or more |
| `/msg/to_port` | extensions | Metres from reference point to port (type 5) | `0`: unknown. Not available<br>`63`: value. 63 m or more |
| `/msg/to_starboard` | extensions | Metres from reference point to starboard (type 5) | `0`: unknown. Not available<br>`63`: value. 63 m or more |
| `/msg/epfd` | extensions | Type of position fixing device (type 5) | `0`: unknown. Undefined (default) |
| `/msg/month` | extensions | ETA month, UTC (type 5) | `0`: unknown. Not available |
| `/msg/day` | extensions | ETA day, UTC (type 5) | `0`: unknown. Not available |
| `/msg/hour` | extensions | ETA hour, UTC (type 5) | `24`: unknown. Not available |
| `/msg/minute` | extensions | ETA minute, UTC (type 5) | `60`: unknown. Not available |
| `/msg/draught` | extensions | Maximum present static draught, 1/10 m (type 5) | `0`: unknown. Not available<br>`255`: value. 25.5 m or more |
| `/msg/destination` | extensions | Destination, 20 six-bit characters, carried with its @ padding (type 5) | `@@@@@@@@@@@@@@@@@@@@`: unknown. Not available |
| `/msg/dte` | extensions | Data terminal equipment ready: 0 ready, 1 not ready (type 5) | `1`: value. Not ready (default) |
| `/ship/name` | extensions | Not in this message: the name in the latest type 5 or type 24 part A message from the same MMSI earlier in the feed, without its padding (types 1-3 and 18). TAK shows it as the callsign | `missing`: absent. No name heard from this MMSI yet, or its latest was not available |
