# Adapters

`pidgin-adapters` turns public formats into the Pidgin envelope and back. One adapter per format, each built from public documentation only.

| Adapter | Source unit | Public documentation | Field table |
|---|---|---|---|
| `adsb` | One readsb/tar1090 `aircraft.json` document; one envelope per aircraft | [readsb README-json.md](https://github.com/wiedehopf/readsb/blob/dev/README-json.md) | [fields/adsb.md](fields/adsb.md) |
| `ais` | One AIVDM/AIVDO message (one or more NMEA sentences), ITU-R M.1371 types 1, 2, 3, 5, 18; a position takes the ship's name from the latest type 5 or type 24 part A message of the same MMSI earlier in the feed (`ais::Names`) | [ITU-R M.1371](https://www.itu.int/rec/R-REC-M.1371), [gpsd AIVDM/AIVDO](https://gpsd.gitlab.io/gpsd/AIVDM.html) | [fields/ais.md](fields/ais.md) |
| `cat048` | One ASTERIX data block of Category 048 (target reports from one radar, its plots or its own tracks). Each record that reports a detection becomes an `observation` with a `detection` group: the radar (`cat048:<sac>/<sic>`), the bearing from true north, the slant range, and what the radar says the return is (birds, a wind turbine, a test target). With the radar's site declared in the context's `sensor_sites`, the target's position is computed on the WGS84 ellipsoid and named derived. Every item of edition 1.32 is read; RE and SP are carried as bytes | [EUROCONTROL ASTERIX Part 4, CAT048](https://www.eurocontrol.int/publication/cat048-eurocontrol-specification-surveillance-data-exchange-asterix-part4), edition 1.32; [ASTERIX Part 1](https://www.eurocontrol.int/publication/eurocontrol-specification-surveillance-data-exchange-part-i) | [fields/cat048.md](fields/cat048.md) |
| `cat062` | One ASTERIX data block of Category 062 (system track data); one envelope per record | [EUROCONTROL ASTERIX Part 9, CAT062](https://www.eurocontrol.int/publication/cat062-eurocontrol-specification-surveillance-data-exchange-asterix-part-9-category-062), [ASTERIX Part 1](https://www.eurocontrol.int/publication/eurocontrol-specification-surveillance-data-exchange-part-i) | [fields/cat062.md](fields/cat062.md) |
| `cot` | One Cursor-on-Target `<event>` document | [MITRE CoT guide](https://www.mitre.org/sites/default/files/pdf/09_4937.pdf), CoT base-event and track schemas as published in [ATAK-CIV](https://github.com/deptofdefense/AndroidTacticalAssaultKit-CIV) | [fields/cot.md](fields/cot.md) |
| `klv` | One MISB ST 0601 UAS Datalink Local Set packet (the KLV metadata beside drone video): the platform's position, altitude, velocity and time; any other item carried as its bytes. A packet with its own Security Local Set (ST 0102) goes on only when the context's ST 0102 table maps it exactly to the ingest marking; one with no tail number or mission ID is quarantined | [MISB ST 0601](https://nsgreg.nga.mil/doc/view?i=5473), [MISB ST 0102](https://nsgreg.nga.mil/doc/view?i=5458) | [fields/klv.md](fields/klv.md) |
| `mavlink` | One MAVLink 1 or MAVLink 2 frame carrying GLOBAL_POSITION_INT (#33), dated by the sender's latest SYSTEM_TIME (#2) earlier in the feed (`mavlink::Clocks`, read by `pidgin-tak` and `pidgin-zmeta`); any other message, or a signed frame, is quarantined with its reason | [MAVLink serialization](https://mavlink.io/en/guide/serialization.html), [GLOBAL_POSITION_INT](https://mavlink.io/en/messages/common.html#GLOBAL_POSITION_INT), [SYSTEM_TIME](https://mavlink.io/en/messages/common.html#SYSTEM_TIME) | [fields/mavlink.md](fields/mavlink.md) |
| `meshcore` | One MeshCore packet as sent over the air (what MeshCore's KISS modem firmware hands its host) carrying a node advertisement: the node's key, clock, position and name. The Ed25519 signature is checked as the firmware checks it; a packet whose signature fails, or any other payload type, is quarantined with its reason | [MeshCore packet format](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/packet_format.md), [payloads](https://github.com/meshcore-dev/MeshCore/blob/0ec908371c9e3e6c9244edff323990cfcf794a88/docs/payloads.md#node-advertisement) | [fields/meshcore.md](fields/meshcore.md) |
| `meshtastic` | One MQTT payload from a Meshtastic gateway node (topics `msh/.../2/e/<channel>/<gateway>`): a protobuf `ServiceEnvelope` carrying a position. The node, its position, altitude (above mean sea level, or above the ellipsoid when the node sends that), speed and course; the time of the GPS fix when the node sends it, and unknown when it does not. Encrypted packets, every other kind of message and the JSON topics firmware 2.8 dropped are quarantined with their reason | [Meshtastic mqtt.proto](https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mqtt.proto#L17), [mesh.proto](https://github.com/meshtastic/protobufs/blob/cd06f0c6657edfa0cf3167a52f573312f7852f45/meshtastic/mesh.proto#L23) (GPL-3.0; read for the format, no code used) | [fields/meshtastic.md](fields/meshtastic.md) |
| `sapient` | One BSI Flex 335 v2.0 `SapientMessage` in protobuf wire form, without a length prefix. A detection report becomes an `observation` with a `detection` group: the target's location, or the range and bearing from the sensor, its errors, the classes as BSI Flex 335 names them, and the node's modality and position, read from the same node's registration and status reports earlier in the feed (`Context::read`). With a range, a true bearing and the sensor's position, the target's position is computed on the WGS84 ellipsoid and named derived. Only decimal degrees and metres are mapped (radians, kilometres and UTM are quarantined, never converted); registrations, status reports and other messages are quarantined as node state or not mapped | [SAPIENT-Proto-Files](https://github.com/dstl/SAPIENT-Proto-Files/tree/244a741c13bcee628f84944aef91e4a66854bd7d/bsi_flex_335_v2_0) (Dstl, Apache-2.0) | [fields/sapient.md](fields/sapient.md) |
| `krakensdr` | A document of KrakenSDR DOA rows as the Kraken App writes them (`text/csv`, one row per line, one row per VFO channel): each row becomes an `observation` with a `detection` group: the array-relative bearing, the frequency, the relative power, the station ID, position and heading. A station position of 0, 0 is no fix, and a heading of 0 is unknown. Only a circular array's (`UCA`) heading is mapped, since a linear array's bearing does not say which side it is on; the egresses turn a bearing to true with that heading. Confidence, latency and the DOA spectrum are carried as they are. A row that is not one, out of range or with a comma in its station ID, is quarantined alone with its reason | [Kraken App row writer](https://github.com/krakenrf/krakensdr_doa/blob/2e1c4e6a918f649f62c1b7a5c4c98a8b1bdc7e59/_sdr/_signal_processing/kraken_sdr_signal_processor.py#L752-L784) | [fields/krakensdr.md](fields/krakensdr.md) |
| `remoteid` | One Open Drone ID message pack (Drone Remote ID, ASTM F3411 / ASD-STAN EN 4709-002), as Bluetooth 5 Long Range and Wi-Fi Beacon or NAN carry it: the drone's ID, position, geodetic altitude, course, speed and time. A pack needs one Location and a Basic ID that names the drone; a single message (Bluetooth 4), or a pack OpenDroneID itself would refuse, is quarantined with its reason. Authentication, Self ID, System and Operator ID messages are carried as their bytes | [OpenDroneID opendroneid.h](https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.h), [opendroneid.c](https://github.com/opendroneid/opendroneid-core-c/blob/9af94af4f55e90636ddf6499ee20db629622e6f3/libopendroneid/opendroneid.c) | [fields/remoteid.md](fields/remoteid.md) |
| `volanti` | One VolAnti peer alert beacon, the 18-byte LoRa packet an acoustic sentry broadcasts when it raises an alert. It becomes an `observation` with a `detection` group: modality acoustic, the unit (`volanti:N-<ID>`, as its screen names it) as the sensor, at the site the operator declares in `sensor_sites` (`configured`; no site, no position), and the tier that raised it (V1, T2, T3, T4) as the class. The score and threshold are carried, never read as a confidence. Drills (TEST), link tests, relayed packets and bad CRCs are quarantined with their reason. The packet has no time, frequency or level | [VolAnti lora_proto.h](https://github.com/agamrossen/volanti/blob/70f59bea2e2dd080e441d55092b13d50f7c6311c/firmware/sentry_node/main/lora_proto.h) (firmware Apache-2.0) | [fields/volanti.md](fields/volanti.md) |
| `batear` | One Batear detector status as its LoRa gateway publishes it over MQTT (`batear/det/<id>/status`, JSON). Only an `alarm` is a detection: an `observation` with a `detection` group, modality acoustic, the detector (`batear:<id>`) as the sensor at its declared `sensor_sites` entry, the dominant pitch in Hz (FFT bin × 15.625) and the loudness in dBFS (the gateway's `rms_db` less 96, whole dB). Heartbeats and clears are quarantined with their reason; `rms_db` 0 and `f0_bin` 0 or 255 are unknown. `timestamp` is the gateway's uptime, carried, never read as a time | [Batear mqtt_task.cpp](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/mqtt_task.cpp#L583-L650) (MIT) | [fields/batear.md](fields/batear.md) |
| `batear-wired` | One status from a wired Batear detector (Ethernet MQTT `batear/nodes/<id>/status`, or the HTTP `/api/status` body). Same detection as `batear`, with the loudness `rms_db` less 120, and the detector's harmonic score (0 to 1) as the class confidence. A status with no drone is quarantined | [Batear eth_mqtt_task.cpp](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/eth_mqtt_task.cpp#L495-L642), [http_api.cpp](https://github.com/batear-io/batear/blob/12fe25b0cd81971a6752101aa8b4ac65e4dd7160/main/http_api.cpp#L140-L168) (MIT) | [fields/batear-wired.md](fields/batear-wired.md) |

The Lattice SDK adapter is not built yet.

## How an adapter works

1. **Decode** one source unit into envelope JSON. Every value then goes through the core's boundary validation (`pidgin_core::admit`), the same as any other input. Bad input is quarantined with reasons; nothing panics. When a unit holds several records (aircraft in an `aircraft.json` document, records in an ASTERIX data block), a record that is bad on its own is quarantined alone, with its own bytes and reasons under its own pointer, and the other records go on. The whole unit is quarantined only when no record can be read safely. Each quarantine is a triage entry: its bytes occur exactly once in the document the report names (`input_sha256`), so it can be fixed in place and the document run again (`a_quarantined_unit_goes_through_triage_on_its_own`). A unit with any record quarantined is not round-tripped. A record's `record_id` comes from its own content and its place in the unit, so a rerun after a fix keeps the IDs of the records already delivered, and an ID never names two different records (`a_record_id_never_names_two_different_records`).
2. **Encode** the source unit again from the validated envelopes alone, never from `payload.raw_b64`.
3. **Compare** the two, field by field ([src/roundtrip.rs](src/roundtrip.rs)). Every difference is named by its source pointer. A difference in bytes that no field explains is named too.

The report for each input carries the outcomes and a `round_trip` block: whether the bytes came back exactly, how many data fields were recovered out of how many, and every difference. The **lossless rate** is recovered data fields over all data fields. Framing fields (checksums, padding, whitespace, attribute order) are rebuilt by the encoder, so they are left out of the rate, but a framing difference is still named.

## Field rules: nothing defaults silently

Each adapter has a field table ([src/fields.rs](src/fields.rs)) with one rule per source field: where it goes (an envelope primitive, an extension kept as is, or framing), and what each missing, null, empty or sentinel value means:

- **unknown**: the source says the value exists but is not known (AIS latitude 91, for example);
- **absent**: the source does not carry the value;
- **value**: an ordinary value with a note on how to read it;
- **rejected**: the record is quarantined.

The table renders to `fields/<id>.md`. A test fails if the committed file differs, and the declaration's `schema_hash` is the hash of that rendering, so a change to a rule shows up in review.

Fixed-point scaling and unit codes are codec work in the adapter. The declarations in [declarations/](declarations/) describe the decoded units, in the spec format ([../spec/v0/declaration.md](../spec/v0/declaration.md)).

## Running it

```
pidgin-adapt --adapter <id> --registry <registry.json> --context <context.json> <file-or-dir>...
```

One JSON line per input on stdout; a summary with the lossless count on stderr. The context file gives what the transport knows and the source unit does not: when this node received it, and the marking to apply ([../fixtures/adapters/context.json](../fixtures/adapters/context.json)). It may also carry `st0102`, the operator's reviewed table of how their registry scheme writes MISB ST 0102 values (`scheme`, `coding_method`, `classifying_countries`, and maps `levels`, `sci_shi`, `caveats`, `releasing`). A KLV packet that carries its own markings is released only when every marking item maps through the table and the result equals the marking applied at ingest: the table changes how a marking is spelled, never its level, and anything it cannot spell exactly is quarantined. Real tables are never committed; [tests/st0102.rs](tests/st0102.rs) uses the fictional scheme.

The context may also carry `sensor_sites`: where each fixed sensor stands, for feeds that never say. It maps a record's `detection.sensor.id` to `{"lat_deg", "lon_deg", "altitude": {"value_m", "reference"}}`, WGS 84 decimal degrees, `altitude` optional and its `reference` one of `HAE`, `MSL`, `AGL`. The record says the position was `configured`. A sensor with no entry has no position; its records still go on.

### A JSON feed with no adapter

`pidgin_adapters::mapped` reads a JSON feed by a declaration alone: the declaration's transforms are run, not described. `pidgin_adapters::learn` writes such a declaration from a recording, and `pidgin-learn` is its program ([../docs/unseen-feed.md](../docs/unseen-feed.md)). A mapping cannot be run backwards, so it has no round trip; what the recording proved is in its evidence and its report.

### A live feed for a program on this node

With `--listen` in place of the files, `pidgin-adapt` reads a live feed until stopped and prints the full record of each source unit as it arrives:

```
pidgin-adapt --adapter mavlink --registry <registry.json> --context <context.json> --listen udp:0.0.0.0:14550 | <reader>
```

- **The lines are the ones files give.** `{"input", "adapter", "input_sha256", "outcomes", "round_trip"}`, one line per unit. `input` is the sender (`udp:<host:port>` or `serial:<port>`), and each record's `time.received_at` is when its unit arrived, in place of the context's. A reader built on recorded output reads the live feed unchanged.
- **Two more kinds of line can appear, neither with `outcomes`:** `{"input", "dropped": n, "reason"}` when the reader fell more than 1024 datagrams behind, and `{"input", "skipped_bytes": n, "reason"}` for serial bytes that were no heard packet.
- **It listens as `pidgin-tak --listen` does.** A MAVLink datagram is cut into frames and an ASTERIX one into data blocks, any other datagram is one unit, and `serial:<port>` reads a MeshCore companion radio. `--config <file>` works too.
- **The output is a pipe and nothing else.** Pidgin opens no port for readers. To let several programs read, or to keep a record, send stdout to a file they tail; the file grows until you rotate it. When the reader closes the pipe, `pidgin-adapt` stops with an error at the next line.
- **Nothing is held back.** These are whole records with their markings, before any release decision. Keep them on the node; `pidgin-tak`, `pidgin-zmeta` and `pidgin-ditto` are the ways out to a partner.

## Sending to TAK

`pidgin_adapters::tak` takes every record of a source unit through ingest, the release engine (`pidgin_core::release`) and a CoT mapping, and ends each record in exactly one result: sent, quarantined, held (not releasable to the partner) or refused (CoT cannot carry it). `pidgin-tak` (in [../tak](../tak)) prints those results and, with `--send`, writes the events to a TAK Server over TLS with a client certificate, then waits for TAK's reply to a ping so nothing sent is lost on close. With `--listen udp:<host:port>` it reads a live feed instead of files: each MAVLink datagram is cut into frames, and each ASTERIX datagram into data blocks, by their length fields, AIS sentences are joined into messages, each unit is stamped with the time it arrived, and its line carries that time and its bytes. `--config <file>` reads the flags from a JSON file ([../examples/mavlink-to-tak](../examples/mavlink-to-tak); walk-through in [../docs/quickstart.md](../docs/quickstart.md)).

| Envelope | CoT event |
|---|---|
| `identity.entity_id`, the ID the source broadcasts (`ais:<MMSI>`, `adsb:<ICAO address>`, `mavlink:<system ID>`) | `uid`, as a UUID made from it (below), and in full in `<__pidgin entity_id>` |
| the source's name for the track: AIS ship name, ADS-B flight number, MeshCore node name | `<contact callsign>`; with no name, the broadcast ID |
| source `adsb`, `cat062`, `klv`, `mavlink`, `remoteid` / `ais` / `meshcore`, `meshtastic` | `type` `a-u-A` / `a-u-S` / `a-u-G` (unknown affiliation; never guessed) |
| source `cat062`, `mavlink` / `adsb`, `ais`, `klv`, `meshcore`, `meshtastic`, `remoteid` | `how` `m-f` (fused: a CAT062 system track and MAVLink's GLOBAL_POSITION_INT say so) / `h-g-i-g-o` (the source does not say how its position was fixed; TAK Server's own default). A CoT source keeps its own `how`; one with none gets `h-g-i-g-o`, named in `<__pidgin absent='/event/@how'>` |
| `time.observed_at`, else `time.received_at` | `time`, `start` (observed_at named unknown in `<__pidgin>` when the second is used) |
| `time.valid_until`, else observed + `--stale-after` | `stale` |
| `space.position` | `point` `lat`, `lon`; no known position: refused |
| `space.altitude` with reference HAE | `point` `hae` |
| `space.altitude` with reference MSL, and the target declares the feed's geoid (`--msl-geoid egm96`) | `point` `hae` = MSL + EGM96 geoid height ([src/geoid.rs](src/geoid.rs)); the MSL value and the geoid stay in `<__pidgin><altitude reference='MSL' geoid='EGM96'>` |
| `space.altitude` with any other reference, or MSL with no geoid declared | `<__pidgin><altitude>`; hae is 9999999 |
| `space.course` (true), `space.speed_mps` | `<track course speed>` |
| `record_id`, `source.system`, `withheld`, releasability, field markings, unknown and absent primitives | `<__pidgin>` in `<detail>` |
| an `observation` with a `detection` group | below |
| any other `kind` than `track` | refused |

A detection is drawn from what it knows, and from what the operator declares about the feed, since a detection report does not say:

| The record knows | CoT event |
|---|---|
| the target's position (reported, or computed from range and true bearing) | `type` `a-u-<dimension>` at the target, the dimension from `--detection-dimension air\|ground\|sea-surface\|subsurface\|space` (never inferred from a class; without it, refused); a known true course and speed in `<track course speed>`; the classes in `<remarks>` as `label (taxonomy) confidence`; a computed position named in `<__pidgin><position derived='range_bearing_to_position'>` |
| the sensor's position and a true bearing, or a bearing from the sensor with the sensor's true heading | ATAK's sensor marker `b-m-p-s-p-loc` at the sensor with `<sensor azimuth fov range>`: `azimuth` the true bearing, or the bearing plus the heading (named `<__pidgin><display azimuth='bearing+heading'>`); `fov` twice the bearing error, or else `--detection-fov <degrees>` (named `fov='declared'`); `range` the measured range or else `--detection-range <metres>`. A bearing with no error and no declared width is refused |
| the sensor's position, no bearing that can be turned to true | ATAK's drawing circle `u-d-c-c` at the sensor, `<shape><ellipse>` at the measured range or else `--detection-range`; a bearing it cannot show is named in `<__pidgin><display not_shown='/detection/bearing'>` |
| no position for the target or the sensor, or nothing to size the wedge or circle | refused |

A wedge's length and width and a circle's radius are for display. `<__pidgin><display shape length_m length='measured\|declared' at='sensor'>` says where each came from. `pidgin-ditto` declares neither, so it refuses located detections and draws only what a measured range sizes.

A CoT source goes back out as the same event it came in as (the `cot` encoder), with `<__pidgin>` added to its `<detail>`; a CoT source that already carries a `<__pidgin>` (an event Pidgin sent before) is refused, so an event never holds two provenance records. `ce` and `le` are 9999999 (unknown) for the other sources, which carry no error estimate. The `tak` CI job sends every adapter's fixtures and public examples to the official TAK Server and checks what a second client reads back against outside decoders ([../ci/tak_check.py](../ci/tak_check.py)). For MAVLink it first flies ArduPilot's SITL copter ([../ci/mavlink/fly.py](../ci/mavlink/fly.py)) and sends every frame of that flight: the GLOBAL_POSITION_INT frames reach TAK, the rest are quarantined, each with its message ID named. The same flight's positions go again as KLV, the metadata a video drone sends ([../ci/klv/from_mavlink.py](../ci/klv/from_mavlink.py)), checked against klvdata's decode. A MAVLink altitude is above mean sea level. Pidgin converts MSL to HAE only when the operator declares which geoid the feed's MSL is on: with `--msl-geoid egm96`, `hae` is the MSL altitude plus the EGM96 geoid height, read from GeographicLib's 15-minute grid ([geoid/README.md](geoid/README.md)), and the MSL value stays in `<__pidgin>`. Without it, `hae` is unknown. CI sends the flight with the geoid declared and checks every `hae` against GeographicLib's own `GeoidEval` reading the same grid, which it fetches from GeographicLib and compares with the committed file.

The `uid` is a version 5 UUID (RFC 9562) of the entity ID in Pidgin's namespace, `fa27cf83-77bc-5aac-b7ce-0efdf4e006b2`, so the same ship or aircraft has the same `uid` from every Pidgin node, in every run, with nothing shared between them. Any language's UUID library makes it from the broadcast ID ([src/uid.rs](src/uid.rs)). In Python:

```python
uuid.uuid5(uuid.UUID("fa27cf83-77bc-5aac-b7ce-0efdf4e006b2"), "ais:999000001")
# 52632077-4907-50ef-b320-42238ca86e4a
```

A CoT source keeps its own `uid` and callsign.

## Sending to ZMeta

`pidgin_adapters::zmeta` runs the same pipeline into [ZMeta](https://github.com/JTC-byte/zmeta-spec) events, written against release v1.1.27. `pidgin-zmeta` prints one JSON line per input with every record's result and, for each one sent, its ZMeta event. Every feed reports its own position under its own identity, so each record becomes an `OBSERVATION_EVENT` of modality `NETWORK`, the form ZMeta's own ADS-B and AIS adapters use. A first-hop observation has no ZMeta parent, so it carries no `lineage` and no `confidence`; ZMeta's track projector turns observations into the `STATE_EVENT` a map draws.

| Envelope | ZMeta event |
|---|---|
| `record_id` (a UUIDv7) | `event.event_id`: one record, one event, on every run |
| `time.observed_at`, else `time.received_at` | `event.ts` (observed_at named unknown in the record extension when the second is used) |
| `time.received_at` | `event.t_receive` |
| `space.position` | `payload.geo` `lat`, `lon`; no known position: refused |
| `space.altitude` with reference HAE | `payload.geo.alt_m`, lane `1.0` |
| any other altitude, or none | `geo.dimensionality` `2D`, `quality.geo_status` `VERTICAL_UNAVAILABLE`, lane `1.1.0`; the altitude stays in `features.altitude_m` beside `features.altitude_reference` |
| `source.system`, `identity.entity_id`, `identity.kind` | `features.protocol`, `features.entity_id`, `features.entity_kind` |
| `space.course`, `space.speed_mps` | `features.course_deg` with `features.course_reference`, `features.ground_speed_mps` |
| `record_id`, `source.system`, releasability, field markings, `withheld`, unknown and absent primitives | `payload.extensions["vendor.pidgin.record"]`, the markings exactly as the envelope holds them |
| (the operator's `--producer`, `--platform-id`) | `source.producer`, `source.platform_id`; `node_role` `EDGE`, `profile` `H` |

A detection (an `observation` with a `detection` group) becomes an `OBSERVATION_EVENT` of its own modality:

| Envelope | ZMeta event |
|---|---|
| `detection.modality` `rf` / `acoustic` / `eo` | `RF` / `ACOUSTIC` / `EO`. ZMeta v1.1.27 has no radar, seismic or other observation, and its IR needs a band the record does not carry: those are refused, named |
| `space.position`, else `detection.sensor.position` | `payload.geo`, with `features.geo_of` `target` or `sensor`; a configured sensor position gives `quality.geo_status` `CONFIGURED`; neither: refused |
| `detection.bearing` from true north | `payload.bearing` `az_deg`, `el_deg`, frame `TRUE_NORTH`; any other reference stays in `features.bearing_deg` beside `features.bearing_reference` |
| `detection.bearing` from the sensor, with `detection.sensor.heading` from true north | `payload.bearing` `az_deg` the bearing plus the heading, with `quality.bearing_frame` `TRUE_NORTH` and `quality.heading_source` `SENSOR_REPORTED`; the bearing as sent stays in `features.bearing_deg` and `bearing_reference` |
| `detection.bearing.error`, `detection.range` | `features.bearing_error_deg`, `features.range_m` |
| RF: `signal.center_freq_hz`, `bandwidth_hz`, `level` in dBm, dBFS or relative dB | `features.center_freq_hz`, `bandwidth_hz`, `power_dbm` with `power_reference`; no bandwidth is written 0, ZMeta's "not measured", and named unknown or absent in the record extension; no frequency or power: refused |
| acoustic: `signal.center_freq_hz`, `level` against a stated reference | `features.center_freq_hz`, `spl_db` with `level_reference`; no frequency or level: refused |
| each class with a confidence | an `INFERENCE_EVENT` `CLASSIFICATION`: `claim.class` and `source_taxonomy`, `confidence`, `model` from the record's classifier (else the sensor, version `unspecified`), `based_on` and `lineage` the observation. Its event ID is the record ID with the random part replaced from a hash of the record ID and the class's place, so a rerun gives the same IDs. A class with no confidence is not sent as one, and the observation names its confidence absent |

ZMeta's reference policy lets an `EDGE` node and an analyser producer emit observations only, so classifications go as node role `GATEWAY` from producer `detector-pidgin`, which the policy lets classify. `pidgin-zmeta` prints a classified detection's events as an array: the observation, then each classification. The `zmeta` job also runs ZMeta's validator on [../fixtures/zmeta/detections.jsonl](../fixtures/zmeta/detections.jsonl), the RF, acoustic and EO forms written from the spec's example, since no feed makes acoustic detections yet. KrakenSDR rows are RF observations; CI checks each one against ZMeta's own KrakenSDR adapter reading the same row (bearing, frequency, power and time).

Pidgin does not know the source's clock, so `timing_quality` is ZMeta's own degraded fallback (`UNKNOWN`, `UNSYNCED`, 60,000 ms). ZMeta has no field for security markings yet (its release labels are reserved, not defined), so they ride in the namespaced extension. `source.producer` must be one ZMeta's producer-authority policy allows for observations; the reference policy allows `packet-analyzer-*`. The `zmeta` CI job runs every adapter's fixtures and public examples through `pidgin-zmeta`, checks each event against outside decoders and the record's marking, and runs ZMeta's own `tools/validate.py --strict` and `tools/check_compat.py` at the pinned release ([../ci/zmeta_check.py](../ci/zmeta_check.py)); the `tak` job does the same for the SITL flight.

## Sending to Ditto

`pidgin_adapters::ditto` runs the same pipeline into [Ditto](https://ditto.com) documents, the peer-to-peer sync store some TAK and edge setups use. Each document is in the format of Ditto's own MIT-licensed CoT library, [`ditto_cot`](https://github.com/getditto-shared/ditto_cot) (schema version 2, pinned commit `ca5dbe7`), and is built from the CoT event the TAK egress writes for the same record, so a TAK user and a Ditto peer see the same event. `pidgin-ditto` prints one JSON line per input with every record's result and, for each one sent, `{"collection": .., "document": ..}`. A Ditto peer inserts it (`INSERT INTO <collection> DOCUMENTS (:doc) ON ID CONFLICT DO MERGE`, as `ditto_cot`'s integration guide does); the uid is the document ID, so each update replaces the entity's last position. Pidgin does not link Ditto's SDK, which is a closed binary under Ditto's own licence and needs a Ditto app ID and token.

| CoT event (from the TAK egress) | Ditto document |
|---|---|
| `uid` | `_id` and `d` |
| `type`, `how`, `version`, `access`, `opex`, `qos` | `w`, `p`, `g`, `q`, `s`, `t` (empty when the event has none) |
| `time`, `start`, `stale` | `b`, `n`, `o`, in the declared `--time-units` (below); a time the unit cannot hold exactly is also kept in full in `r.__pidgin.exact_time` |
| `point` `lat`, `lon`, `hae`, `ce`, `le` | `j`, `l`, `i`, `h`, `k` (9999999 stays unknown, as in CoT) |
| `<detail>` children | `r`, read as `ditto_cot` reads them: attributes become a map of strings, text a string (or `_text` beside attributes), child elements nested maps |
| `contact@callsign` | `e`, and `c` for a map item (the uid when a CoT source has none) |
| `<__pidgin>` | `r.__pidgin`: record ID, source, the record's marking, field markings keyed by pointer, withheld fields, unknown and absent primitives, an altitude or course not in the event's reference, the markings exactly as the envelope holds them |
| (the operator's `--peer-key`) | `a`; `_v` 2, `_c` 1, `_r` false, `source` `pidgin`, `f` true for a map item |

The collection follows `ditto_cot`'s Java converter: map items (friendly, hostile and neutral atoms, `a-u-A`, `a-u-G`, `a-u-S`, location reports) go to `track` when they move or carry `<track>`, else to `map_items`; other atoms are generic documents in `generic`. Types that library stores as chat, file or API documents are refused with a reason. Ditto's detail map keeps one element per name and trims or drops some text, so a `<detail>` it cannot hold whole (a repeated element such as two `<link>`s, padded text, text beside child elements) is refused with a reason naming the element, never cut.

Ditto's own references disagree on the unit of `b`, `n` and `o`: `ditto_cot`'s schema and docs say milliseconds for all three; its Java library (the one Android and ATAK use) writes `b` in milliseconds and `n`, `o` in microseconds; its Rust library uses microseconds for all three. `--time-units schema|java|rust` names which reader the mesh's peers run. It is required, never assumed.

The `ditto` CI job runs every adapter's fixtures and public examples through `pidgin-ditto` under each of the three time units, checks each document against outside decoders (position, altitude, course, speed, the times read in the declared unit) and the record's marking, checks that a held record makes no document, and validates every document against `ditto_cot`'s own `mapitem` or `generic` schema with `common.schema.json` at the pinned commit ([../ci/ditto_check.py](../ci/ditto_check.py)). No Ditto peer runs in CI: proving a live sync needs Ditto's SDK and an account.

## Fixtures

Each adapter's fixtures are in `fixtures/adapters/<id>/in/`, with the expected report for each in `fixtures/adapters/<id>/expected/`. They are synthetic, made by a generator written separately from the adapter (for MAVLink, pymavlink's own encoder: [../ci/mavlink/fixtures.py](../ci/mavlink/fixtures.py); for KLV, klvdata's item encoders: [../ci/klv/fixtures.py](../ci/klv/fixtures.py); for MeshCore, advertisements laid out from MeshCore's documents and signed with the `cryptography` package's Ed25519: [../ci/meshcore/fixtures.py](../ci/meshcore/fixtures.py); for Meshtastic, Meshtastic's own compiled schema: [../ci/meshtastic/fixtures.py](../ci/meshtastic/fixtures.py); for Remote ID, OpenDroneID's own C encoder: [../ci/remoteid/fixtures.c](../ci/remoteid/fixtures.c); for VolAnti, the firmware's own `lora_pkt_build`: [../ci/volanti/oracle.c](../ci/volanti/oracle.c); for Batear, the firmware's own `snprintf` writers, cut from its source and compiled: [../ci/batear/oracle.py](../ci/batear/oracle.py)). Tests check every expected report, a lossless rate of 100% on every fixture that round-trips, and that every fixture has a manifest entry. CI runs `pidgin-adapt` twice over each adapter's fixtures and compares the output hashes. The TAK, ZMeta, Ditto, Aster and release checks take every folder here as a feed ([../ci/feeds.sh](../ci/feeds.sh)), so a new adapter joins them with its first fixture; what is left to write is its outside decoder in [../ci/tak_check.py](../ci/tak_check.py).

To regenerate expected reports, field docs and declaration hashes after a deliberate change, run the adapter tests with `PIDGIN_BLESS=1`, then read the diff.
