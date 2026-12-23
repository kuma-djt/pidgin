# Changelog

Releases of the Pidgin binaries. The spec has its own changelog: [spec/CHANGELOG.md](spec/CHANGELOG.md).

## Unreleased

- **Raw radar into TAK: ASTERIX CAT048.** The new `cat048` adapter reads one radar's own target reports: bearing, range, height, speed, identity and what the radar says the return is. Declare where the radar stands (`sensor_sites` in the context) and each target becomes a marker in TAK at its computed position, with its course and speed. Checked in CI against libasterix and GeographicLib, on written samples and a public capture of seven radars, and read back from the official TAK Server. ZMeta has no radar observation, so it is refused there with that reason. See [docs/known-limits.md](docs/known-limits.md#raw-radar-asterix-cat048).
- **Live ASTERIX datagrams are cut into data blocks**, for `cat048` and `cat062`, so a radar that sends several categories in one datagram is read block by block.
- **Sensor detections: SAPIENT radar, acoustic, RF and camera reports.** Spec 0.3.0 adds an optional `detection` group for what a sensor sensed, which may have no position of its own: the sensor, a bearing, a range, the signal and classes. The new `sapient` adapter reads BSI Flex 335 v2.0 detection reports, checked in CI against Dstl's own schema, validator and test harness samples. A radar's range and true bearing become the target's position on the WGS84 ellipsoid, matched to GeographicLib in CI and named as computed.
- **Detections in TAK.** A located detection is a marker of the battle dimension you declare (`--detection-dimension`), its classes in remarks. Without the target's position, a true bearing is a wedge from the sensor and a range is a circle round it, both read back from the official TAK Server in CI.
- **Detections in ZMeta.** RF, acoustic and camera detections become ZMeta observations, and each class a classification based on it, all passing ZMeta's validator in CI. Radar has no ZMeta observation yet, so it is refused for ZMeta with that reason.
- **Drone Remote ID into TAK, ZMeta and Ditto.** The broadcast most drones must now send (ASTM F3411 / ASD-STAN EN 4709-002, as an Open Drone ID message pack) becomes a CoT event (`a-u-A`, uid `remoteid:<ID type>:<ID>`), a ZMeta observation or a Ditto document: the drone's ID, position, geodetic altitude, course, speed and time, checked against OpenDroneID's own decoder after the official TAK Server relays it. Single Bluetooth 4 messages, and packs with no ID or no position, are quarantined with the reason. See [docs/known-limits.md](docs/known-limits.md#drone-remote-id).

## v0.2.0

Second alpha, still a pre-release. What's new since v0.1.0 (19 December) is below. Not fit for operational use, and not yet run on a physical Raspberry Pi: read [docs/known-limits.md](docs/known-limits.md) first. To try it on a Pi 5, follow [docs/pi-test.md](docs/pi-test.md).

- **Every TAK event says how its position was obtained.** CoT's `how`, which CoT's schema and TAK Server require, is now on every event: `m-f` (fused) for CAT062 and MAVLink, whose formats say their positions are fused tracks, and TAK's own unknown, `h-g-i-g-o`, for feeds that do not say. A CoT source keeps its own. Before, TAK logged an error for each event, and TAK federation would have refused them. Ditto documents carry the same value in `p`.
- **MeshCore radios over USB.** `pidgin-tak --listen serial:<port>` reads a MeshCore radio running the USB companion firmware, plugged into a Pi, Mac or Windows machine: every node advertisement it hears goes to TAK, named by the node's own name as its callsign. Pidgin only reads the radio. See [docs/meshcore-radio.md](docs/meshcore-radio.md).
- **Positions into Ditto meshes.** `pidgin-ditto` writes every feed as Ditto documents in the format of Ditto's own CoT library (`ditto_cot`), built from the same CoT event TAK gets, markings carried unchanged. A Ditto peer inserts them and every peer on the mesh syncs them. Ditto's references disagree on time units, so `--time-units schema|java|rust` names the reader the peers run. See [adapters/README.md](adapters/README.md#sending-to-ditto).
- **MeshCore radio positions into TAK and ZMeta.** A MeshCore node's advertisement (its key, position, name and clock, flooded over LoRa mesh) becomes a CoT event (`a-u-G`) or a ZMeta observation, checked on the official TAK Server and by ZMeta's validator in CI. Its Ed25519 signature is checked as MeshCore's firmware checks it, so a forged or altered position is quarantined, not shown.
- **Pidgin output over Aster.** CoT and ZMeta from every feed, published on one [Aster](https://github.com/defenseunicorns/aster) node while it has no peer, arrive unchanged and signed by that node on another, proven on two real Aster nodes in CI. Aster carries any bytes, so this needs no adapter: [docs/aster.md](docs/aster.md) has the field mapping and a publish recipe with `asterctl`.
- **MAVLink positions carry the drone's own time.** Each GLOBAL_POSITION_INT is dated from the same autopilot's latest SYSTEM_TIME earlier in the feed, from files as live, so ATAK shows when the drone reported the position, not when Pidgin received it. With no SYSTEM_TIME, a time of 0 or a reboot, the time stays unknown and the receive time is used, as before. Every MAVLink record ID changes with the field table.
- **Malformed? No passage.** `pidgin-filter` checks every message on a live UDP feed the way Pidgin's ingest does, forwards the ones that pass unchanged, and blocks the rest before they cross the network, with a line per blocked message and running totals by reason. See [docs/edge-filter.md](docs/edge-filter.md).
- **Step-by-step Pi 5 test.** [docs/pi-test.md](docs/pi-test.md) goes from a blank SD card to a simulated drone on ATAK. Its script, `ci/release/pi_check.sh`, downloads a published release, checks it, and confirms the Pi gives the same output bytes as every CI platform; CI runs it on an ARM64 server for each release.

## v0.1.0

First alpha. Not fit for operational use: read [docs/known-limits.md](docs/known-limits.md) first.

- **A MAVLink drone feed into TAK in one command.** `pidgin-tak --config examples/mavlink-to-tak/mavlink-to-tak.json` listens for MAVLink on UDP, maps each position to a CoT event, and sends it to a TAK Server over TLS with a client certificate, altitude included (EGM96 declared in the example). Start with [docs/quickstart.md](docs/quickstart.md).
- **Binaries for Raspberry Pi and more.** Static Linux binaries for ARM64 (Raspberry Pi 3, 4, 5 and Zero 2 W on a 64-bit OS) and x86-64, plus macOS (Apple silicon) and Windows (x86-64).
- **Six feeds through the official TAK Server in CI.** AIS, ADS-B (readsb JSON), ASTERIX CAT062, CoT, MAVLink and KLV (MISB ST 0601), each checked against outside decoders after a real TAK Server relays it, including a fresh ArduPilot SITL flight on every run.
- **Releasability at egress.** A record not releasable to the partner is held with its reasons, never downgraded.
- **Nothing dropped silently.** Every record ends sent, quarantined, held or refused, each with a reason.
- Spec: envelope 0.2.0; marking registry, mapping declaration and quarantine codes 0.1.0.
