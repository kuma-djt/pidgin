# Contributing

Read [docs/standing-rules.md](docs/standing-rules.md) first. It is short, and every rule in it is enforced in review or in CI.

## Before you open a pull request

Work on a branch and land by pull request with green CI. Run the same checks CI runs:

```sh
cd core
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
PROPTEST_CASES=20000 cargo test --release --test fuzz
cd ..
ci/prove_local.sh
```

`ci/prove_local.sh` runs every feed's committed inputs through `pidgin-tak`, `pidgin-zmeta` and `pidgin-ditto` and checks the output with the same outside decoders and validators as CI, in under a minute and with no TAK Server. It needs GeographicLib's `GeoidEval` (`geographiclib-tools` on Debian and Ubuntu), a C compiler, and the network to fetch its pinned tools into `.prove/`.

## What CI checks

| Job | Fails when |
|---|---|
| test (Linux, Windows) | Formatting, a clippy warning, or any test fails. `clippy.toml` refuses the platform's math functions (`sin`, `atan2`, `powi` and the rest), whose last digit differs between platforms. Tests include every fixture's expected outcome and every spec example. |
| fuzz | Any input makes the core or an adapter panic, or a quarantine has no reason. |
| double-run hash | Two runs of `pidgin-admit`, or of `pidgin-adapt` over an adapter's fixtures, produce different output hashes. |
| pure Rust | A dependency compiles or links native code (outside the one TLS exception, rule 24a), or `core/Cargo.lock` names a crate missing from `ci/deps.allow`. |
| TAK | Pidgin's output for any feed, sent over TLS to the official TAK Server and read back by a second client, loses, adds or changes anything outside decoders read in the source; or a CAT048 fixture differs from what libasterix writes, or a value in its expected report from what libasterix and GeographicLib read. Builds TAK and ArduPilot's SITL copter from source (cached) and flies the copter for the MAVLink and KLV feeds; an MSL altitude sent as hae must match GeographicLib's `GeoidEval` on the EGM96 grid; the GPL code and the GPL CAT048 and CAT062 samples are fetched, never committed. A MeshCore companion radio's serial stream, played on a pseudo-terminal, goes through `pidgin-tak --listen serial:` the same way. |
| release binaries | A release binary (static Linux x86-64 and ARM64, Windows x86-64, and macOS ARM64 on `main` and at a release) fails to build or package, the test suite fails on ARM64 Linux or macOS, or a packaged `pidgin-tak` cannot send over TLS, from files or live over UDP, to a stand-in that answers TAK's ping, or (Linux and macOS) cannot read every packet off a MeshCore companion radio played on a pseudo-terminal (`ci/release/smoke.sh`). |
| same bytes on every platform | The packaged binaries' outputs over the fixtures hash differently on any platform built. On a pull request that is Linux x86-64, Linux ARM64 and Windows; `main` and every release add macOS, since GitHub often has no Mac free. |
| ZMeta | Pidgin's ZMeta output for any feed loses, adds or changes anything outside decoders read in the source, changes a marking, or fails ZMeta's own validator (`tools/validate.py --strict`, `tools/check_compat.py`) at the pinned release. ZMeta (Apache-2.0) is fetched, never committed. |
| markings unchanged | On a PR, a record that main and the PR both send or hold carries a different marking, is held for a different reason, or has different fields withheld, over every feed through `pidgin-admit`, `pidgin-release`, `pidgin-adapt`, `pidgin-tak`, `pidgin-zmeta` and `pidgin-ditto`, and the PR changes no marking-logic file. When it does change one, the job passes, lists every difference, and the PR waits for a maintainer (`ci/markings_check.py`). |
| Ditto | Pidgin's Ditto documents for any feed, under each of the three time units Ditto's references use, lose, add or change anything outside decoders read in the source, change a marking, or fail the schemas of Ditto's own CoT library (`ditto_cot`, MIT) at the pinned commit. `ditto_cot` is fetched, never committed. |
| outside checks pass without a TAK Server | `ci/prove_local.sh` fails: the TAK, ZMeta and Ditto checks over the committed inputs, with what `pidgin-tak` would send taken as read back. |
| schemas | A committed document or a released envelope fails its published `spec/v0/*.schema.json`. |
| PR gate | A claim in the PR body names no existing check, a review thread is unresolved, Codex's review hasn't finished, or the diff adds a shortcut. It also lists hard stops, which a maintainer merges by hand. See [docs/pr-gate.md](docs/pr-gate.md). |
| changelog | `CHANGELOG.md` has no section for the version in `core/Cargo.toml`; or a PR adds, removes or changes a program's option, or a program, and adds no line above the newest version naming both (`ci/options_check.py`); or a program's code and its usage text name different options. |
| conformance tests | A file under `fixtures/` has no manifest entry, an entry has no file, or an origin is neither `synthetic` nor a public https source with a license. A registry file holds a scheme not marked `fictional`. |

## Content rules

- **Public sources only.** Adapters and fixtures cite public documentation. Nothing from controlled specs or internal papers, not even paraphrased.
- **Fixtures need a manifest entry** in `fixtures/manifest.json` with their origin and expected outcome. Sample data from outside the repo needs a `public_source` https link and a `license`. Maintainers are asked before any such data is added.
- **No real marking tables.** Registries in the repo use fictional schemes only.
- **No AI in the runtime path.** Design-time tools that propose declarations live outside `pidgin-core` and their output goes through `Declaration::from_json` like anything else.

## Changing the spec

The prose in `spec/v0/*.md` is normative. A spec change updates the prose, the JSON Schema beside it, the reference implementation in `core/`, the examples, and `spec/CHANGELOG.md`, in the same pull request. A new quarantine reason gets a row in `spec/v0/quarantine.md` and a fixture that triggers it.

## Dependencies

Pure Rust only, and as few as possible. Ask in an issue before adding any dependency; never add one that builds C or C++ code.
