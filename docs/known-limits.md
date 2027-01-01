# Known limits

Pidgin is alpha. It is not fit for operational use: do not rely on what it shows for safety, targeting or any decision that matters. These are the limits we know of today.

## The MAVLink-to-TAK feed

- **Altitude assumes the EGM96 geoid.** MAVLink gives altitude above mean sea level; CoT's `hae` is height above the ellipsoid. The example configs declare `"msl-geoid": "egm96"`, so Pidgin adds the EGM96 geoid height (GeographicLib's 15-minute grid, within 1.2 m of EGM96 itself) and ATAK shows the altitude. If your autopilot's GPS measures MSL against another geoid, altitude can be off by metres: remove that line, and `hae` is sent as unknown with the MSL altitude in `<__pidgin>`, where ATAK does not show it.
- **Time comes from the drone's SYSTEM_TIME.** A MAVLink position carries only time since boot. Pidgin dates it from the same autopilot's latest SYSTEM_TIME message earlier in the feed (ArduPilot sends it in its EXTRA3 stream, set from GPS). Until one arrives, while it reports no time (0), or after a reboot, the event time is when Pidgin received the frame and the event says the observation time is unknown. ArduPilot stamps a position with when it sent it, not when the GPS measured it, and the boot clock is read to the millisecond.
- **Positions only.** GLOBAL_POSITION_INT is the only message mapped. Every other message (heartbeat, attitude, battery, GPS status) is quarantined with its message ID named, not sent.
- **Unknown affiliation.** Every track is `a-u-A` (unknown air). Pidgin never guesses friend or hostile.
- **Signed MAVLink frames are quarantined**, not verified.
- **UDP in only.** No serial, TCP or file input in live mode; forward with mavlink-router or MAVProxy ([quickstart](quickstart.md#getting-mavlink-onto-udp)).
- **No reconnect.** If TAK closes the connection, `pidgin-tak` stops with an error. Run it under systemd or another supervisor to restart it.
- **Events in flight when it stops may be lost.** It confirms with TAK about once a second; events sent after the last confirmation are lost if the process is killed.
- **Datagrams are dropped, and counted, when output falls behind.** If TAK or stdout cannot keep up with the feed, up to 1024 datagrams wait; past that each new one is dropped, and a `{"dropped": n}` line on stdout and a message on stderr say how many. Memory stays bounded on a Pi.
- **The live record grows.** One JSON line per frame goes to stdout. Send it to a file you rotate, or to `/dev/null`.

## The live record feed (`pidgin-adapt --listen`)

- **It takes the UDP port.** Two Pidgin programs cannot listen on one port. To run it beside `pidgin-tak`, have the source send to two ports, for example `mavlink-routerd -e 127.0.0.1:14550 -e 127.0.0.1:14551 ...`.
- **One reader per pipe, and no replay.** A reader sees what arrives after it starts. Datagrams are dropped, and counted, when the reader falls behind, as in `pidgin-tak --listen` (above).
- **Whole records, before release.** It prints every record whatever its marking, for use on this node only.

## Feeds with no adapter (`pidgin-learn`)

- **JSON only, recorded first.** One JSON object to a message. No binary formats, CSV or XML, and it does not listen to a live feed while it works: `pidgin-tak --mapping` does that once the mapping is saved.
- **The vehicle has to move, and turn.** Position is proven by how it moves against a speed in the same message. A hover, a straight line, or a feed with a position and no speed gives no mapping.
- **Speed and course come from north and east speeds only.** A single speed field may be airspeed, and a single angle may be where the nose points, so neither is ever marked proven, however well it fits.
- **Altitude and most times stay unknown.** The feed does not show what an altitude is above, or that a clock counting from start-up is the time of day.
- **It proves the fields, not the feed.** A vehicle reporting a false track, or every position off by the same amount, fits just as well.
- **One track unless you say otherwise.** Without `--id`, a feed of several vehicles is not split.
- **A new shape is set aside.** A message with a field added, gone or of another type, or with a word it never saw in a field that never changed, is quarantined until you run it again.
- **TAK only.** `pidgin-zmeta`, `pidgin-ditto`, `pidgin-adapt` and `pidgin-filter` do not take a mapping.
- **Slow when dozens of fields all drift like positions.** The simulator flight takes about two seconds and 60 ordinary fields about three, but every added field that could be a position is tried against every other.

## Ship names and flight numbers

- **A ship is named once its name is heard.** AIS sends the name apart from the position, about every six minutes, so a ship shows as `ais:<MMSI>` until then. Names are kept in memory only, so a restart starts again.
- **Names are what was broadcast.** Nothing checks a ship's name, a flight number or the MMSI and ICAO address they come with. Two ships can share a name; the `uid` tells them apart.
- **`pidgin-filter` blocks class B names.** A class B ship sends its name in message 24, which is not a record, so the filter blocks it. A `pidgin-tak` behind the filter names class A ships only.
- **One track per broadcast ID, in Pidgin only.** Another program that reads the same ship or aircraft into TAK makes its own `uid`, so both tracks show.
- **Uids changed in v0.3.1.** Before, they were the broadcast ID itself. A track v0.3.0 sent and the same track from v0.3.1 are two tracks in TAK until the old one goes stale.

## Drone Remote ID

- **Message packs only.** Pidgin reads an Open Drone ID message pack, which Bluetooth 5 Long Range and Wi-Fi Beacon or NAN broadcasts carry, already cut out of its radio frame. Bluetooth 4 sends one message at a time, so no ID travels with a position; those single messages are quarantined until Pidgin pairs messages from the same sender. Pidgin does not read Wi-Fi or Bluetooth frames itself.
- **The time is dated from when the pack arrived.** Remote ID stamps a position in tenths of a second after the hour, not a full time. Pidgin takes the hour that puts it nearest the time the pack was received, so a pack heard more than half an hour after it was sent is dated an hour off. With no received time, the observation time is unknown.
- **The operator's position is not read.** The System message (where the pilot stands, the operating area) and the Authentication, Self ID and Operator ID messages are carried as their bytes, not mapped, and the authentication is not checked: nothing proves a broadcast came from the drone it names.
- **No real capture yet.** The fixtures come from OpenDroneID's own encoder, and CI checks Pidgin against OpenDroneID's own decoder; no pack heard from a real drone has been read.
- **Unknown affiliation.** Every drone is `a-u-A` (unknown air), named `remoteid:<serial|caa|utm|session>:<ID>`; a drone that broadcasts a fresh session ID each flight shows as a new track each flight.

## MeshCore

- **Node advertisements only.** A MeshCore node shares its position in its advertisement, which it floods on its own schedule or when its owner sends one. Messages, channel traffic and telemetry are encrypted or carry no position, and are quarantined as not mapped.
- **The position is what the node was told.** A repeater's position is typed in by its owner; a handheld's comes from its GPS only when location sharing is on. 0, 0 (no location set) and no location are sent as unknown, so TAK refuses them.
- **The time is the node's own clock.** MeshCore's clock starts at 2024-05-15T10:52:31Z until a phone or GPS sets it, so a node never set reports a time in 2024; ATAK shows that event as stale.
- **The name is the node's own.** The TAK callsign is whatever name the node's owner gave it, and two nodes can share a name; the event's `uid` tells them apart, and `<__pidgin entity_id>` holds the node's public key. A name holding a control character is not sent as a callsign (XML cannot hold it) but stays in the record.
- **A signature proves the key, not the person.** A position signed by a node's key came from whoever holds that key. Pidgin does not yet know which keys belong to whom; an allow list of keys is not built.
- **One radio on USB serial, or packets over UDP.** `--listen serial:<port>` reads a radio running MeshCore's USB companion firmware ([docs/meshcore-radio.md](meshcore-radio.md)); `--listen udp:` takes one packet per datagram. No KISS modem, Bluetooth or Wi-Fi companion input.
- **Only what the companion radio passes on.** The firmware hands the host a heard packet only when it fits its 176-byte serial frame with three bytes of signal data, so an advertisement over 173 bytes (one that has crossed many repeaters on wide path hashes) never reaches Pidgin.
- **Tested on a pseudo-terminal, not a radio.** CI plays the companion's serial stream from MeshCore's source; no real radio has been read yet. The Windows serial path (`mode`, `\\.\COM3`) is not run in CI at all.

## Meshtastic

- **Off the broker, by another program.** Pidgin has no MQTT client: subscribe to `msh/+/2/e/#` (or your gateway's own root) and hand each payload over as a file or a UDP datagram, unchanged. No USB serial or Bluetooth input.
- **Decrypted packets only.** The gateway node needs its MQTT "encryption enabled" setting off and the channel's uplink on. A packet published still encrypted is quarantined with that reason. Think about who can read that broker: the positions on it are in the clear.
- **Positions only.** Text, telemetry, node names, map reports and Meshtastic's own TAK messages (ports 72 and 78, what a node in the TAK Tracker role sends instead of a position) are quarantined with their port named. So a node has no name in TAK: its callsign is its ID, `meshtastic:!<8 hex digits>`.
- **The time is usually unknown.** A node sends the time of its GPS fix only with its Timestamp position flag on, which it is not by default. Without it TAK shows the time Pidgin received the message, and `<__pidgin>` names the time unknown. The time the node sent the message is kept, never used as the time of the position: a node repeats its last fix.
- **A blurred position looks like any other in TAK.** A channel can make its nodes send only the middle of a cell, `2^(32 - precision_bits)` ten-millionths of a degree wide: at 14 bits about 2.9 km north to south. `precision_bits` stays in Pidgin's record, but the TAK event does not show it.
- **A speed or course of 0 is unknown.** The firmware sends 0 both for no measurement and for at rest, under 1 km/h, or due north, so none of them is shown.
- **A node's word is not checked.** Pidgin carries the sender's signature, which newer firmware sends, and whether the gateway says it verified it, and checks neither. Anyone who can publish to the broker can place any node anywhere.
- **A newer schema stops a message.** A field added to Meshtastic's schema after the pinned version is quarantined with its number, never dropped in silence, so a firmware upgrade can need a Pidgin update.
- **No radio yet.** Checked against Meshtastic's own schema on messages made for the purpose; no real gateway's traffic has been read.

## SAPIENT and other detections

- **Decimal degrees and metres only.** A SAPIENT detection in radians, kilometres or UTM is quarantined, never converted. Dstl's own sample detection report is in UTM, so it is quarantined.
- **x is longitude.** SAPIENT's `location.proto` defines x as longitude and y as latitude. Dstl's test harness sample puts a latitude in x; a feed that does the same would land in the wrong place. The declaration records this as a hypothesis.
- **The time is when the node sent the message.** A SAPIENT message's timestamp is its send time, not when the sensor detected the object.
- **No signal values.** SAPIENT names no units for its signal fields, so they are carried but not mapped. ZMeta's RF and acoustic observations need a frequency and a level, so SAPIENT RF and acoustic detections are refused for ZMeta; only camera detections reach it. ZMeta has no radar observation, so radar goes to TAK only.
- **Sensor state comes from earlier messages.** A node's modality and position come from its registration and status reports earlier in the same feed. A detection from a node not yet heard from has an unknown modality and no sensor position, so TAK can draw it only if it carries the target's own location.
- **What you declare.** A located detection reaches TAK only with `--detection-dimension`, since Pidgin never reads "UAV" as air. A wedge or circle with no measured range needs `--detection-range`, and a wedge with no bearing error needs `--detection-fov`; both are for display only.
- **CoT times stop at the microsecond.** TAK's Python readers (takproto, PyTAK) parse no finer, so a finer time (SAPIENT's are to the 100 ns) is cut toward the past in the event, and `<__pidgin><time>` gives it in full.
- **Computed positions are flat.** A radar target's position computed from range and bearing has no altitude.
- **Not yet seen on a device.** CI checks that TAK Server relays the sensor wedges and range circles unchanged, as ATAK-CIV's source reads them. Nobody has looked at how ATAK draws them yet. ATAK rounds a wedge's azimuth, width and length to whole numbers.
- **Classifications in ZMeta go as a gateway.** ZMeta's reference policy lets only certain producers classify, so classifications are sent as node role `GATEWAY` from producer `detector-pidgin` until ZMeta's policy names Pidgin.

## Raw radar (ASTERIX CAT048)

- **You declare where the radar stands.** A CAT048 radar never sends its own position. Put it in the context's `sensor_sites`, under `cat048:<sac>/<sic>`. Without it the range and bearing are still in the record, but TAK gets nothing from that radar, and each refusal says why. A wrong site moves every target by the same amount, and nothing in the feed can reveal it.
- **High, close targets are drawn too far out.** The radar measures the slant range, straight up to the aircraft, and sends no elevation, so Pidgin uses it as the distance along the ground. An aircraft 12 km above the radar at a slant range of 20 km is drawn 4 km too far out; the same aircraft at 200 km, about 0.4 km. The record keeps the range as sent, and TAK's `<__pidgin>` says the position was computed.
- **No date.** CAT048 sends the time of day only. The observation time is unknown, the time of day is carried as sent, and TAK shows the time the report arrived.
- **A plot has no lasting identity.** A report with no track number and no Mode S address gets an ID from its own time, range and bearing, so each turn of the radar makes a new marker in TAK, until each goes stale. A radar that sends its own tracks does not have this.
- **Flight levels are not altitudes.** The Mode C flight level is a pressure height, so it is carried as sent and never shown as an altitude. Only a 3D radar's measured height is.
- **A track with no detection is not drawn.** When the radar did not see the target this turn, any position it sends is its own prediction. Pidgin carries it and refuses it for TAK.
- **Test and simulated targets are sent, and say so.** They reach TAK as markers with "Simulated target report" or "Test target report" in the remarks.
- **CAT048 only.** A radar's service messages (CAT034) in the same datagram are quarantined one block at a time. Pidgin listens for UDP sent to it; it does not join a multicast group.
- **To TAK only.** ZMeta has no radar observation, and `pidgin-ditto` takes no `--detection-dimension`, so both refuse every radar target with the reason.
- **Recorded data, but never a live radar.** CI runs a public capture of seven radars (64 reports) through to the TAK Server. The capture does not say where the radars stand, so their sites are made up: it proves the reports are read right, not that a target lands where the aircraft was.

## KrakenSDR

- **No real capture yet.** The fixtures are written from the Kraken App's row writer (krakensdr_doa at 2e1c4e6), not recorded from a KrakenSDR. The Kraken Pro app's JSON, which uses another angle convention, is not read.
- **A heading of 0 is unknown.** KrakenSDR writes 0 both before it has a GPS heading and when the station points due north, so a station truly facing north draws a circle, not a wedge.
- **The heading is read as true.** KrakenSDR uses it as true north on its own map; a compass heading (magnetic) would put every wedge off by the local declination. The declaration records magnetic as a hypothesis.
- **Only circular arrays are turned to true.** A linear array's bearing could be on either side of the array, and a custom array's frame is the user's own, so those stay relative to the array: a circle in TAK, `bearing_reference` `sensor` in ZMeta.
- **No bearing error.** KrakenSDR's confidence is the peak-to-average ratio of its DOA spectrum, not an angle, so Pidgin does not turn it into one (ZMeta's own adapter does). A wedge's width is what `--detection-fov` declares.
- **Power is relative.** The row's power is the strongest bin of the channel's spectrum in dB, not calibrated dBm; ZMeta gets it as `power_dbm` with `power_reference` `DB_RELATIVE`. Its bandwidth is not sent, so ZMeta gets 0, named absent.
- **The station's position is not said to be measured.** The row does not say whether its position came from GPS or was typed in, so it is unknown; no altitude is sent.

## Acoustic drone detectors (Batear, VolAnti)

- **Where the sensor stands is what you declare.** Neither feed sends a position, so a detector or unit is drawn at the site you give it in the context's `sensor_sites` (`batear:<id>`, `volanti:N-<ID>`). With no site, TAK and ZMeta refuse the detection with that reason. Neither hears a bearing or range, so TAK shows a circle of the declared `--detection-range` round the site.
- **No time from the device.** Batear's `timestamp` is the gateway's or detector's uptime in seconds and VolAnti's packet has none, so the observation time is unknown and the received time is used. The uptime is carried, never read as a time.
- **Batear's loudness is cut to a whole decibel.** The firmware writes `rms_db` as a whole number, dBFS plus 96 from the LoRa gateway and plus 120 from a wired detector, so the dBFS in the record is up to 1 dB below the true level. A frame quieter than the byte holds is written 0, which Pidgin reads as unknown. It is a level relative to the microphone's full scale, not a sound pressure.
- **Only Batear's status JSON, already off the broker.** Pidgin has no MQTT client: subscribe to `batear/det/+/status` (gateway) or `batear/nodes/+/status` (wired) and hand each payload over as a file or a UDP datagram. The `state` topics and other keys are quarantined with their reason. A status from a bridge is the same alarm again, and Pidgin does not merge it.
- **VolAnti's score is not a confidence.** The score and its threshold are carried as they arrive, and the tier (V1, T2, T3, T4) is the class. A unit sends each alert three times; Pidgin does not drop the repeats, so each is its own record. Drills and link tests are quarantined, never shown.
- **VolAnti does not reach ZMeta.** ZMeta's acoustic observation needs a frequency and a level, and a VolAnti alert has neither, so it is refused for ZMeta with that reason. It does reach TAK.
- **Fixtures from the firmware's own code, no real capture yet.** CI builds every fixture with Batear's and VolAnti's own source at pinned commits; no payload from a deployed unit has been read.

## The edge filter

- **On every feed but MAVLink, only what Pidgin maps passes.** `pidgin-filter` checks a message by translating it, so a message Pidgin has no mapping for is blocked as not mapped, however well formed.
- **On MAVLink, any message type in MAVLink's `all` set passes on its frame alone.** Length and checksum are checked; the values inside are checked only for GLOBAL_POSITION_INT. A message type outside the set (a vendor's private one, or one added to MAVLink after this build) is blocked, because its checksum cannot be checked, and so is a signed frame. Do not put the filter on a control link that uses either.
- **Paparazzi's five own messages (180 to 184) are blocked.** Their IDs are ArduPilot's in MAVLink's `all` set, so their checksums do not match.
- **A message passes whole or not at all.** An ADS-B `aircraft.json` document with one bad aircraft is blocked entirely, not trimmed.
- **It checks form and range, not truth.** A well-formed, in-range position that is wrong still passes. Checks against physics and other feeds are planned, not built.
- **Source authentication on MeshCore only.** A MeshCore advertisement passes only if its Ed25519 signature verifies. Nothing else checks who sent a message; signed MAVLink frames are blocked, not verified.
- **UDP in, UDP out.** Live mode reads UDP datagrams, or a MeshCore radio on USB serial, and forwards UDP datagrams only.
- **Datagrams are dropped, and counted, when it falls behind**, as in `pidgin-tak --listen` (above). Far past its limit the operating system can also drop a few before Pidgin reads them, and those are not counted.
- **Its speed on a Raspberry Pi is not measured yet.** [edge-filter.md](edge-filter.md#how-much-traffic-it-can-handle) has a cloud server's numbers and the command that measures yours.

## Markings

- **The example config uses a made-up scheme.** The registry in the repo is fictional (Ruritania and Syldavia; standing rule 3). Every event carries the `RURITANIA OPEN` marking from `examples/mavlink-to-tak/context.json` in its `<__pidgin>` element. A unit loads its own marking registry and context to carry real markings.

## The release

- **Built and tested in CI, not yet on a Pi.** The ARM64 binary is tested on an ARM64 server. The steps for a real Pi are in [pi-test.md](https://github.com/kuma-djt/pidgin/blob/main/docs/pi-test.md).
- **64-bit only.** No build for 32-bit Raspberry Pi OS, Intel Macs or ARM Windows; build from source there.
- **A busy TAK client can miss events.** In CI, one TAK client reading back about 1,660 events in under a minute now and then never got an event that TAK had confirmed receiving from Pidgin. TAK Server flushes instantly to a client only up to about 250 events a minute per core; past that, a reader can miss some. Pidgin's side lost nothing, and CI now uses one reader per run under that rate. Expect the same with a very busy feed into one ATAK device.
- **The official TAK Server proof runs on Linux x86-64.** The other platforms send over TLS to a stand-in that answers TAK's ping ([ci/tak/stand_in.py](../ci/tak/stand_in.py)), not to TAK itself.

## Pidgin as a whole

- **No model yet.** Mappings are written by hand for each public format (AIS, ADS-B, ASTERIX CAT048 and CAT062, CoT, MAVLink, KLV, MeshCore, Meshtastic, Remote ID, SAPIENT, KrakenSDR, Batear, VolAnti). Pointing Pidgin at a feed it has no adapter for does not work yet.
- **No Lattice or Maven output yet.** TAK (CoT) is the only target that sends.
- **Semantic checks are planned, not built.** Units, datum and references are declared per adapter; the checks that test a declaration against physics are not in the runtime yet.
- **The spec is a draft** (envelope 0.3.0) and may change before 1.0.
