# Releasing

A release is a version tag. Pushing it runs [.github/workflows/release.yml](../.github/workflows/release.yml), which builds every platform with the same workflow CI runs on each pull request ([build.yml](../.github/workflows/build.yml)) and opens a **draft** GitHub release. Nothing is public until a maintainer publishes the draft.

## What CI has already checked on main

Every pull request runs `build.yml` without macOS, and every commit on `main` runs it with macOS, so a commit that is green on `main` has:

- Static Linux binaries for x86-64 and ARM64 (musl), and macOS ARM64 and Windows x86-64 binaries, built and packaged.
- The full test suite run on ARM64 Linux and macOS, as well as on x86-64 Linux and Windows (`test` job).
- Every packaged binary run over the fixtures, with the same output bytes on all four platforms (`same bytes on every platform`).
- Every packaged `pidgin-tak` sending over TLS with a client certificate, from files and live over UDP, to a stand-in that answers TAK's ping.
- On Linux x86-64, every feed and a live replay of a fresh ArduPilot SITL flight through the official TAK Server (`tak` job).

## Cutting a release

1. Pick a commit on `main` with every check green, `release-build / build (macos-arm64)` included: a pull request does not build on macOS, so a Mac-only fault first shows there. The tag builds macOS again, and no draft is made unless that passes.
2. Make sure `version` in `core/Cargo.toml` is the version you are releasing and `CHANGELOG.md` has a `## v<version>` section. Both land by pull request like any change.
3. Run steps 1 to 4 of the [quickstart](quickstart.md) on a real Raspberry Pi with that commit's `linux-arm64` archive (from the commit's CI run, under the `release-build` job's artifacts).
4. Tag and push:

   ```sh
   git tag -a v0.1.0 -m "Pidgin v0.1.0 (alpha)" <commit>
   git push origin v0.1.0
   ```

5. The release workflow fails unless the tag matches the crate version and the changelog has its section. When it passes, open the draft on the releases page, read the notes, check the four archives and `SHA256SUMS` are attached, and publish it. It is marked pre-release.

6. Once it is published, add `ci/release/expected/v<version>.sha256` by pull request: the hashes the `same bytes on every platform` job printed for the tag. The `pi-check` job then runs [ci/release/pi_check.sh](../ci/release/pi_check.sh) on the published release on every PR, and anyone can run the [Pi test](pi-test.md) on it.

To undo before publishing, delete the draft and the tag (`git push origin :refs/tags/v0.1.0`).
