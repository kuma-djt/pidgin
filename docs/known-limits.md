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

## MeshCore

- **Node advertisements only.** A MeshCore node shares its position in its advertisement, which it floods on its own schedule or when its owner sends one. Messages, channel traffic and telemetry are encrypted or carry no position, and are quarantined as not mapped.
- **The position is what the node was told.** A repeater's position is typed in by its owner; a handheld's comes from its GPS only when location sharing is on. 0, 0 (no location set) and no location are sent as unknown, so TAK refuses them.
- **The time is the node's own clock.** MeshCore's clock starts at 2024-05-15T10:52:31Z until a phone or GPS sets it, so a node never set reports a time in 2024; ATAK shows that event as stale.
- **No name on the map yet.** The node's name is carried in the record, but the TAK event's `uid` is `meshcore:<public key>` and no callsign is sent.
- **A signature proves the key, not the person.** A position signed by a node's key came from whoever holds that key. Pidgin does not yet know which keys belong to whom; an allow list of keys is not built.
- **Packets in, one per UDP datagram.** Bridge the KISS modem's serial frames to UDP yourself; there is no serial or KISS input yet.

## The edge filter

- **Only what Pidgin maps passes.** `pidgin-filter` checks a message by translating it, so a message Pidgin has no mapping for is blocked as not mapped, however well formed. On MAVLink only GLOBAL_POSITION_INT passes; heartbeats, attitude and commands are blocked. Do not put it on a control link.
- **A message passes whole or not at all.** An ADS-B `aircraft.json` document with one bad aircraft is blocked entirely, not trimmed.
- **It checks form and range, not truth.** A well-formed, in-range position that is wrong still passes. Checks against physics and other feeds are planned, not built.
- **Source authentication on MeshCore only.** A MeshCore advertisement passes only if its Ed25519 signature verifies. Nothing else checks who sent a message; signed MAVLink frames are blocked, not verified.
- **UDP in, UDP out.** Live mode reads and forwards UDP datagrams only.
- **Datagrams are dropped, and counted, when it falls behind**, as in `pidgin-tak --listen` (above).

## Markings

- **The example config uses a made-up scheme.** The registry in the repo is fictional (Ruritania and Syldavia; standing rule 3). Every event carries the `RURITANIA OPEN` marking from `examples/mavlink-to-tak/context.json` in its `<__pidgin>` element. A unit loads its own marking registry and context to carry real markings.

## The release

- **Built and tested in CI, not yet on a Pi.** The ARM64 binary is tested on an ARM64 server. The steps for a real Pi are in [pi-test.md](https://github.com/kuma-djt/pidgin/blob/main/docs/pi-test.md).
- **64-bit only.** No build for 32-bit Raspberry Pi OS, Intel Macs or ARM Windows; build from source there.
- **A rare gap in the TAK proof, cause not yet known.** On two CI runs, 1 or 2 of about 400 live MAVLink events that Pidgin sent to TAK never reached the client reading them back from TAK. File feeds have shown no gap. The check now names any missing event so the cause can be traced.
- **The official TAK Server proof runs on Linux x86-64.** The other platforms send over TLS to a stand-in that answers TAK's ping ([ci/tak/stand_in.py](../ci/tak/stand_in.py)), not to TAK itself.

## Pidgin as a whole

- **No model yet.** Mappings are written by hand for each public format (AIS, ADS-B, ASTERIX CAT062, CoT, MAVLink, KLV, MeshCore). Pointing Pidgin at a feed it has no adapter for does not work yet.
- **No Lattice or Maven output yet.** TAK (CoT) is the only target that sends.
- **Semantic checks are planned, not built.** Units, datum and references are declared per adapter; the checks that test a declaration against physics are not in the runtime yet.
- **The spec is a draft** (envelope 0.2.0) and may change before 1.0.
