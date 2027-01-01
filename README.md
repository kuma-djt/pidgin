# Pidgin

Pidgin is an open, government-ownable spec of thin data primitives, plus a conformance harness, that lets any system's feed (CoT, AIS, ADS-B, ASTERIX CAT048 and CAT062, MAVLink, KLV, MeshCore, Meshtastic, Drone Remote ID, Batear and VolAnti acoustic detectors, Lattice) publish into any mesh through one shared envelope. You'd want it because it replaces point-to-point connectors (N(N-1)/2 of them for N systems) with one mapping per feed, and proves before anyone approves a mapping that it keeps every field, every releasability marking and the right units, with no vendor owning the data model.

[![CI](https://github.com/kuma-djt/pidgin/actions/workflows/ci.yml/badge.svg)](https://github.com/kuma-djt/pidgin/actions/workflows/ci.yml)

## Status

Phase 1, round 2: early and not yet fit for operational use.

| Piece | State |
|---|---|
| Spec: envelope 0.3.0; marking registry, mapping declaration, quarantine codes 0.1.0 | Draft, in [spec/](spec/) |
| Core (Rust): envelope type, tri-state values, boundary validation, quarantine with reasons | Working, in [core/](core/) |
| Fuzz test and double-run hash check | In CI |
| Adapters: AIS, ADS-B (readsb JSON), ASTERIX CAT048 (raw radar target reports) and CAT062 (system tracks), CoT, MAVLink (GLOBAL_POSITION_INT), KLV (MISB ST 0601), MeshCore (signed node advertisements), Meshtastic (positions from an MQTT gateway), Drone Remote ID (Open Drone ID message packs), SAPIENT (BSI Flex 335 v2.0 detection reports: radar, acoustic, RF, camera), Batear and VolAnti acoustic drone detector alerts, KrakenSDR (direction-finding bearings, Kraken App rows), with round trip and field-by-field null rules | Working, in [adapters/](adapters/); Lattice not started |
| Releasability rule engine at egress, with an evidence report of every hold | Working, `pidgin-release` ([spec](spec/v0/releasability.md)) |
| A live feed of the full record on stdout, for a program on the same node (`pidgin-adapt --listen`) | Alpha, checked in CI on a fresh ArduPilot SITL flight ([adapters/README.md](adapters/README.md#a-live-feed-for-a-program-on-this-node)) |
| TAK egress: every feed to CoT over TLS, checked on the official TAK Server in CI, including a fresh ArduPilot SITL drone flight on every run, sent as MAVLink and as KLV; MSL altitudes reach ATAK as height above the ellipsoid when the feed's geoid (EGM96) is declared | Working, `pidgin-tak` ([adapters/README.md](adapters/README.md#sending-to-tak)) |
| A JSON feed Pidgin has no adapter for: work out its position, speed and course from a recording, test the answer, save it for a person to start (`pidgin-learn`, `pidgin-tak --mapping`) | Alpha, checked in CI on a fresh ArduPilot SITL flight and copies of it broken on purpose; see [docs/unseen-feed.md](docs/unseen-feed.md) |
| Edge filter: blocks malformed messages before they cross the network and counts what it blocked and why; passed messages go on unchanged (`pidgin-filter`) | Alpha, see [docs/edge-filter.md](docs/edge-filter.md) |
| Live MAVLink over UDP into TAK in one command (`pidgin-tak --config`) | Alpha, see the [quickstart](docs/quickstart.md) and [known limits](docs/known-limits.md) |
| A MeshCore radio on USB serial into TAK, node names as callsigns (`pidgin-tak --listen serial:`) | Alpha, proven in CI on a pseudo-terminal, no real radio yet; see the [MeshCore quickstart](docs/meshcore-radio.md) |
| Release binaries: static Linux x86-64 and ARM64 (Raspberry Pi), macOS ARM64, Windows x86-64, each built, tested and run in CI | Ready to cut, see [docs/releasing.md](docs/releasing.md) |
| ZMeta egress: every feed to ZMeta observation events, accepted by ZMeta's own validator in CI | Working, `pidgin-zmeta` ([adapters/README.md](adapters/README.md#sending-to-zmeta)) |
| Ditto egress: every feed to Ditto documents in the format of Ditto's own CoT library (`ditto_cot`), checked against its schemas and outside decoders in CI, so Ditto peers (ATAK through Ditto included) sync the same positions TAK gets. Pidgin writes the documents; a Ditto peer inserts them. Ditto's closed SDK is not linked | Alpha, `pidgin-ditto` ([adapters/README.md](adapters/README.md#sending-to-ditto)) |
| Carried over Aster (Defense Unicorns' offline-first mesh): CoT and ZMeta published on one Aster node with no peer in reach arrive byte for byte on another, checked in CI; no adapter needed | Working, see [docs/aster.md](docs/aster.md) |
| Semantic checks, harness CLI and full evidence report | Planned |

Phase 2 (a mapping compiler and cache) starts only if Phase 1 finds a taker, apart from `pidgin-learn`, which was opened early.

## How it works

Every record becomes one **envelope**: identity, time, space, uncertainty, provenance, releasability, and the raw source payload carried untouched. Every primitive is **tri-state**: present, unknown (the source said it doesn't know) or absent (the source never sent it). Missing never becomes zero.

A **mapping declaration** says what each source field means: its units, datum, altitude reference, course reference and time base, all declared, never assumed. Each declared reading is a hypothesis listed beside its likely alternatives (feet vs metres, MSL vs HAE, true vs magnetic), with the evidence that tests them.

Anything that fails a check goes to **quarantine** with a machine-readable reason. Nothing is dropped silently, and the original bytes are kept.

The runtime is **deterministic**: same input, same bytes out. No model, no clock, no randomness in the runtime path. A model may propose declarations at design time; code checks them like any other untrusted input.

## Try it

To put a MAVLink drone on a TAK Server, follow the [quickstart](docs/quickstart.md); it starts from a prebuilt binary, a Raspberry Pi included. For a MeshCore LoRa mesh, plug in one radio and follow the [MeshCore quickstart](docs/meshcore-radio.md).

To block malformed messages at the edge before they cross the network, see [docs/edge-filter.md](docs/edge-filter.md).

To read a JSON feed Pidgin has no adapter for, see [docs/unseen-feed.md](docs/unseen-feed.md).

To run the harness from source you need a stable Rust toolchain.

```sh
cd core
cargo test
cargo run --bin pidgin-admit -- --registry ../spec/v0/examples/registry.fictional.json ../fixtures/conformance
cargo run --bin pidgin-release -- --registry ../spec/v0/examples/registry.fictional.json --partner SYL --scheme SYLDAVIA ../fixtures/conformance
```

`pidgin-release` decides what of each record may leave toward one partner in that partner's marking scheme, using the made-up Ruritania and Syldavia schemes. Its report leads with every record and field held, and why.

`pidgin-admit` prints one JSON line per input: `accepted` with the validated envelope, or `quarantined` with every reason found. Run it twice and the output hashes match.

## Layout

```
spec/       versioned spec: envelope, marking registry, declaration, quarantine codes
core/       Rust workspace: pidgin-core library and the pidgin-admit and pidgin-release CLIs
adapters/   one per public format: AIS, ADS-B, ASTERIX CAT048 and CAT062, CoT, MAVLink, KLV, MeshCore, Meshtastic, Remote ID, SAPIENT, KrakenSDR, Batear, VolAnti, and the TAK mapping
tak/        pidgin-tak: sends to a TAK Server over TLS, from files or a live UDP feed
examples/   ready-to-run configs (MAVLink to TAK, edge filter) and a worked-out mapping with its report (unseen feed)
fixtures/   test inputs with expected outcomes and a provenance manifest
docs/       standing rules, PR gate, quickstarts (MAVLink, MeshCore radio), edge filter, unseen feeds, known limits, releasing
```

## Ground rules

Public specs only. No internal papers. No real marking tables: the repo ships fictional schemes (Ruritania, Syldavia), and real tables are configuration a fielding unit loads. Every fixture names its source. Read [docs/standing-rules.md](docs/standing-rules.md) before contributing, then [CONTRIBUTING.md](CONTRIBUTING.md).

Pidgin carries and enforces markings; it does not decide them, and it is not a cross-domain solution.

## License

[Apache 2.0](LICENSE).
