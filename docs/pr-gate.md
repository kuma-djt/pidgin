# PR gate

Every pull request passes the same gate. Whatever a machine can check lives in CI and blocks the merge. The gate is the kitchen gate (`kitchen/gate.py` in `kuma-djt/agent-skills`), run at the commit `ci/kitchen.sh` pins, with Pidgin's hard stops, shortcuts and Codex wait in `gate.toml`. The rest is a short list of review rules that a person or an agent applies in the same order every time.

When a review misses something, add a row to the ledger below and close it with a check. Prefer a test or a CI step. A review rule is the fallback for what code cannot see.

## What CI checks on every PR

| Check | Where | Fails when |
|---|---|---|
| Claims are anchored | `pr-gate` job, `ci/kitchen.sh` | The PR body has no `## Claims` section, a claim has no `Anchor:`, or an anchor names no test function, CI job or file in the tree. |
| Review threads resolved | `pr-gate` job | Any review thread is unresolved, bot findings included. Neither a review comment nor resolving a thread starts this job, so edit the PR body after resolving to rerun it. The ruleset blocks a merge with an open thread whatever this job last said. |
| Codex has reviewed | `pr-gate` job, `gate.toml` `codex_wait_minutes` | Codex's review of the head commit has not finished within 30 minutes. The job waits for it, reading the state block in Codex's own summary comment. A review of an earlier commit still counts when the PR's own change is the same at both (`same_change`, by `git patch-id`), as after merging main into the branch. Codex reviews only the commit a PR opens with, so after any other push comment `@codex review`. |
| No shortcuts | `pr-gate` job | An added line holds `todo!`, `unimplemented!`, `dbg!`, `#[allow(...)]`, TODO/FIXME/XXX, or a proptest case override. A line can keep one with `gate: allow <reason>` on it. |
| Markings unchanged | `markings` job, `ci/markings_check.py` | Built from main and from the PR, every feed runs through `pidgin-admit`, `pidgin-release`, `pidgin-adapt`, `pidgin-tak`, `pidgin-zmeta` and `pidgin-ditto` under three contexts (releasable, held, ST 0102 table loaded), and a record both builds send or hold differs in result, marking, held reason or withheld fields, while the PR changes no marking-logic file. With a marking-logic file changed, the job passes and lists the differences for the maintainer. |
| Published schemas match | `schemas` job | Any example, fixture, declaration, adapter output or released envelope fails `spec/v0/*.schema.json`. |
| Sweep size pinned | `record_markings_match_the_oracle_exhaustively` | The release sweep stops covering exactly 4,564 cases with 1,184 released. Changing the rules means changing these numbers on purpose. |
| The gate does what it says | `pr-gate` job, `ci/test_gate.py` and the kit's own tests at the pin | Pidgin's hard stops, shortcuts or anchors stop matching hand-written diffs (`ci/test_gate.py`), or the gate's Codex status, newest-run selection or git reads stop matching hand-written comments, check runs and repositories (the kit's tests). |
| The kit is present | `pr-gate` job, the kit's `check.py` | `docs/standing-rules.md`, `docs/intent.md`, `docs/pr-gate.md` or a usable `gate.toml` is missing. |
| Fuzz case count is real | `fuzz_runs_the_case_count_ci_claims` | The fuzz job's proptest runs a different number of cases than it claims. |
| Changed options are in the changelog | `changelog` job, `ci/options_check.py` | A program's option is added, removed, or changes its value or whether it is optional, and no line the PR adds to `CHANGELOG.md` above the newest version names both the program and the option. A new or removed program, or any other change to a usage text, needs the program's name. An option that only the code or only the usage text names fails too. |
| No new crates | `pure-rust` job, `ci/deps.allow` | `core/Cargo.lock` names a crate that `ci/deps.allow` does not. |
| Same bytes on every platform | `same bytes on every platform` job, `ci/release/smoke.sh` | The release binaries for Linux x86-64, Linux ARM64 and Windows x86-64 (and macOS ARM64, on `main` and at a release) give different output bytes over the fixtures, or one cannot send over TLS to `ci/tak/stand_in.py`. |
| TAK reads what was sent | `tak` job, `ci/tak_check.py` | On the official TAK Server, over TLS, a record is missing, duplicated or unaccounted for, an event carries anything the record did not hold, its `how` is not the one its source's format supports (`HOW` in `ci/tak_check.py`) or TAK Server logs an event with no `how`, a position, altitude, course, speed, time or marking differs from what outside decoders (pyais, libasterix, takproto, pymavlink, klvdata, OpenDroneID's C decoder, JSON) read in the source, a hae made from an MSL altitude differs from GeographicLib's `GeoidEval` on the same EGM96 grid, or a held record reaches TAK. The MAVLink feed is a fresh ArduPilot SITL flight, every frame kept, and the same flight goes again as KLV and once replayed live over UDP into `pidgin-tak --listen`. An event's `uid` is not the UUID Python makes of the ID the source broadcasts, that ID is not in `<__pidgin entity_id>`, or its callsign is not the source's name (AIS ship name, ADS-B flight number, MeshCore node name) or, with none, that ID; or a MeshCore companion radio's serial stream, played on a pseudo-terminal (`ci/meshcore/companion.py`) into `pidgin-tak --listen serial:`, loses, splits, joins or reorders a heard packet, or leaves any other byte uncounted. |
| The live record feed matches the flight | `tak` job, `ci/mavlink/live_check.py` | The SITL flight, replayed over UDP into `pidgin-adapt --listen` with its output read from a pipe, does not give one line per frame in order, a position or altitude differs from pymavlink's, another message is not quarantined with its bytes, an envelope fails the published schema, or a `received_at` falls outside the replay or goes back. |
| ZMeta accepts what was sent | `zmeta` job, `ci/zmeta_check.py` | A record is missing or unaccounted for, an event's position, altitude, course, speed or time differs from the outside decoders, an MSL altitude reaches `geo.alt_m`, a marking differs from the record's, a held record becomes an event, two events share an ID, or ZMeta's own `tools/validate.py --strict` or `tools/check_compat.py` at the pinned release rejects any event (and must reject a copy with one value broken). |
| Ditto's schema accepts what was sent | `ditto` job, `ci/ditto_check.py` | Under any of the three time units Ditto's references use, a record is missing or unaccounted for, a document's uid, callsign, how (`p`), position, altitude, course, speed or time differs from the outside decoders, an MSL altitude loses its value or geoid, a marking differs from the record's, a held record becomes a document, `r` holds detail the source did not send or lacks detail it did, or `ditto_cot`'s own `mapitem` or `generic` schema at the pinned commit rejects any document (and must reject a copy with one field broken). |
| The same checks before a push | `prove-local` job, `ci/prove_local.sh` | Over the committed inputs, and with no TAK Server, `ci/tak_check.py`, `ci/zmeta_check.py` or `ci/ditto_check.py` finds any of the above, or AIS sentences sent live over UDP, one to a datagram, do not come out of `pidgin-tak --listen` as the whole messages in order. What only TAK Server or a fresh flight shows is left to the `tak` job. |
| No platform math functions | `test` job, `clippy.toml` | Code calls `sin`, `cos`, `atan2`, `powi` or another function whose last digit differs between platforms. A test that uses one as its outside check, to a tolerance, says so with `gate: allow`. |
| Aster carries it unchanged | `aster` job, `ci/aster_check.py` | On two real Aster nodes, a CoT or ZMeta event published while the publisher had no contact is missing, doubled or extra at the other node, arrives with different bytes, or names a publisher, priority or lifetime other than the one it was published with; or any of that after the receiver restarts alone. |

## Ready to merge means GitHub says so

A PR is ready only when GitHub shows it, never on local results:

```sh
ci/kitchen.sh --ready N --repo kuma-djt/pidgin
```

It reads PR N from GitHub and passes only when `mergeable_state` is `clean`, the newest run of every check on the head commit is green (an older red run doesn't count, a newer one does), and Codex's review of the head commit has finished. Exit 0: ready, no hard stops. Exit 2: ready, and a maintainer merges it. Exit 1: not ready, with the reasons.

`--ready N --update` first merges main into a PR that is behind it (the ruleset requires an up-to-date branch), then reports not ready while the checks rerun. Run it again when they finish: Codex's review carries over, because the PR's own change is the same.

A pull request that changes only text or the gate's own settings skips the builds and proofs, which GitHub counts as passed (`ci/needs_build.sh`, the `changes` job). A file that script does not list, or a deleted one, runs everything, and so does `main`.

Pull requests do not build on macOS, because GitHub often has no Mac free; `main` and every release do (`.github/workflows/build.yml`). So a Mac-only fault can reach `main`, where the run goes red, but not a release. A macOS job that GitHub cancels because it has no free machine is run again by itself, up to four times, ten minutes apart (`.github/workflows/mac-retry.yml`, `ci/mac_retry.sh`). A real failure is never rerun.

## Hard stops

However green the checks, these always wait for a maintainer to merge by hand. The gate lists them on every run and `--ready` exits 2 for them. They never fail the gate.

| Hard stop | Found by |
|---|---|
| A dependency | A change to `ci/deps.allow`, `ci/requirements.txt` (the outside decoders) or any `Cargo.toml`, or an added `pip install` in a workflow. |
| A `gate: allow` exception | An added line holding `gate: allow`. |
| A standing rule or rule exception | A change to `docs/standing-rules.md`. |
| The intent | A change to `docs/intent.md`. |
| The spec or its version | A change under `spec/`, or a changed line naming `SPEC_VERSION`. |
| Markings code | A change to a file that holds marking logic (`markings code` in `gate.toml`): `envelope.rs`, `registry.rs` or `release.rs` in `pidgin-core`, the ST 0102 reader `adapters/src/st0102.rs`, their marking tests, the marking fixtures, or `ci/markings/`. Every other change that moves a marking fails the `markings` job instead. |
| The gate itself | A change to `gate.toml`, `ci/kitchen.sh` (which pins the kit), `ci/needs_build.sh` (which decides what may skip the builds), `ci/markings_check.py` or `.github/workflows/pr-gate.yml`. |

## Writing the PR body

```markdown
## Claims
- One bad ADS-B aircraft is quarantined alone. Anchor: `a_quarantined_unit_goes_through_triage_on_its_own`
- Declarations pass the published schema. Anchor: `schemas`

## Not anchored yet
- Adapter goldens come from the adapters themselves (G10).
```

Write the claims section again on each push. A claim with no check goes under `## Not anchored yet`, never under `## Claims`.

## Review rules (what CI cannot see)

1. Read every PR comment and review, bot findings first, before reading the diff.
2. An anchor counts only if it checks against something outside the code: the published schemas, a spec's own test vectors, or values worked out by hand. A golden the code wrote for itself proves stability, not correctness.
3. Code is written simple from the start. Fail the PR on a helper that duplicates one already in the tree, a path nothing reaches, or a layer with one caller. There is no separate cleanup pass.
4. When a change was promised for review, post the diff and wait for a go before pushing.

## Ledger of misses

Rows before 2026-12-21 name gate tests that now live in the kit (`kitchen/test_gate.py`) or in `ci/test_gate.py`, under the same names.

| Date | Miss | Now held by |
|---|---|---|
| 2026-12-17 | Pushed before the promised diff was shown. | Review rule 4 |
| 2026-12-17 | A status message promised a test that did not exist. | Claims are anchored |
| 2026-12-17 | Two false claims passed green CI: tests compared the code with itself, never with the published schemas. | `schemas` job, review rule 2 |
| 2026-12-17 | Codex's two findings on PR 2 went unread; one was a real AIS truncation bug. | Review threads resolved, review rule 1 |
| 2026-12-17 | PR descriptions kept numbers from before the fixes. | Claims are anchored, rewritten on each push |
| 2026-12-18 | Sweep size, fuzz case count and "no new dependencies" were stated but not checked. | Sweep size pinned, fuzz case count, no new crates |
| 2026-12-18 | The gate itself accepted any path on disk as an anchor and read only the first 100 review threads (Codex on PR 3). | Anchors must be tracked files; threads are read page by page |
| 2026-12-18 | PR 3 merged before its CI finished. | Ruleset on `main`: required checks, resolved conversations, up-to-date branch |
| 2026-12-18 | The CoT encoder wrote a known hae of 9,999,999 m as CoT's unknown marker, the same class as the AIS truncation. No review had checked the other encoders. | `cot_encode_never_writes_a_known_hae_as_unknown`, `adsb_encode_never_truncates_a_large_value` |
| 2026-12-18 | Admit's JSON parse moved some decoded numbers by one place in the last digit, and the expected outputs, written by the code itself, recorded the moved value. | `an_off_grid_value_rounds_to_within_half_a_step`, serde_json `float_roundtrip` |
| 2026-12-18 | Encoders rounded off-grid values with nothing reporting it, and CAT062 refused any velocity not from its own source. | `encode_reporting`, `an_off_grid_value_rounds_to_within_half_a_step` |
| 2026-12-19 | A CoT source with a self-closed `<detail/>` came out of the TAK egress with two `<detail>` elements; found by the live check, not a test. | `every_record_ends_in_exactly_one_result_and_every_event_is_one_well_formed_event` |
| 2026-12-19 | TAK Server dropped most events when the sender closed right after writing; a flush and TLS close did not help. | `pidgin-tak` waits for TAK's pong to its ping before closing; `tak` job counts every record |
| 2026-12-19 | TAK egress put a second `<detail>` after a CoT detail closed with white space (`</detail >`), and appended a second `<__pidgin>` to a source that already had one (Codex on PR 6). | `the_tag_goes_inside_a_detail_closed_with_white_space`, `a_source_already_carrying_pidgin_metadata_is_refused` |
| 2026-12-19 | ArduPilot sends GLOBAL_POSITION_INT as 0, 0 before its first fix, and MAVLink defines no unknown value; read as a point, it would have put the drone at 0, 0 in ATAK. Found by the first local SITL flight, not a fixture. | `/payload/lat` field rule (0 with lon 0 is unknown), fixture `v2-no-position-yet.bin`, `tak` job flies SITL on every run |
| 2026-12-19 | The MAVLink encoder refused alt = -2147483648 mm, a value decode accepts, by checking it as symmetric (Codex on PR 7). | `mavlink_encode_keeps_the_full_altitude_range` |
| 2026-12-19 | PR 6 was called ready while GitHub showed it unable to merge: a stale red `pr gate` run, checked locally, not on GitHub. | `--ready`: `mergeable_state` clean and the newest run of every check green |
| 2026-12-19 | Codex found real bugs on PR 6 and PR 7, and nothing made a merge wait for its review. | Codex has reviewed |
| 2026-12-19 | The first cut of this gate took any finished Codex review, even of an older commit, and missed hard-stop paths in a pure rename or a file name git quotes (Codex on PR 8). | `test_a_review_of_an_older_commit_does_not_count`, `test_a_file_with_no_changed_lines_is_still_a_hard_stop`, `test_unusual_file_names_keep_their_hard_stops` |
| 2026-12-19 | The gate read test names only under `core/` and `adapters/`, so `pidgin-tak`'s own tests could not anchor a claim. | `test_a_test_in_any_crate_is_an_anchor` |
| 2026-12-19 | `pidgin-tak --listen` read the feed on the same thread that waited for TAK's pong, so a slow TAK stalled the feed and stamped frames late; and the live TAK proof did not check that every replayed frame came out (Codex on PR 10). | Smoke `largest gap between arrivals` with `stand_in.py --pong-delay 2` (fails at 2.0 s on the old code); `ci/tak/prove.sh` compares every live unit's bytes with the flight in order |
| 2026-12-19 | The release smoke stopped a background `pidgin-tak` by killing its shell function, which left it running. | `ci/release/smoke.sh` starts it directly |
| 2026-12-19 | Live mode stamped arrival to the nanosecond, and takproto (a real CoT reader) refused the nine-digit times; the file fixtures' times had one digit, so only the live TAK run found it. | `pidgin-tak --listen` stamps to the millisecond; `tak` job reads every live event with takproto |
| 2026-12-19 | `pidgin-tak --listen` queued datagrams without bound, so output slower than the feed would grow memory until a Pi ran out (Codex on PR 10). | `a_full_backlog_drops_and_counts_instead_of_growing` |
| 2026-12-19 | The v0.1.0 draft release's notes linked `docs/...` relative to the repo root, which breaks on a release page; nothing ran the notes step before a tag. | `release.yml` rewrites relative links to the tag's blob URLs |
| 2026-12-19 | A KLV packet with no time stamp panicked the decoder: the field rule read it as absent, and the envelope has no absent time. Every fixture carried one, so no test sent a packet without it. Found while writing the ST 0102 tests, after PR 11 opened. | `no_rule_leaves_a_required_time_absent`, fixture `klv/in/no-time.bin` (time unknown), checked on the TAK Server by the `tak` job |
| 2026-12-19 | The gate missed a new CI package: klvdata joined an existing `pip install` on a continuation line, and the apt `geographiclib-tools` install matched nothing. Found by running the gate on PR 11 after merging main. | `test_a_ci_package_on_a_continuation_line_is_a_hard_stop` |
| 2026-12-19 | The edge filter's CI check parsed the SITL flight with MAVLink's common dialect, so an ArduPilot-only message (AHRS2) in a fresh flight would abort the check; the local test flight had only common messages (Codex on PR 15). | `ci/mavlink/filter_check.py` reads with ArduPilot's dialect and accepts a frame no dialect knows, as long as its bytes are not bad; the `tak` job runs it on a real SITL flight |
| 2026-12-19 | One live MAVLink event was confirmed by TAK's pong but missing from the second client's readback (PR 15, first run); the job kept none of its files, so the record could not be traced. | `tak` job uploads the prove folder (sent lines, readback) as an artifact when it fails |
| 2026-12-20 | The Ditto egress read only `<detail>`'s children, so attributes or text on `<detail>` itself were silently dropped while the record showed as sent (Codex on PR 18). | `detail_the_ditto_map_cannot_hold_whole_is_refused_never_cut` (`<detail label=...>` and text on `<detail>` are refused) |
| 2026-12-19 | PR 14 waited for a hand merge only because it added a field next to `marking` in two struct literals: the gate matched the word, not a change in what is marked. | `markings` job, `MARKINGS`, `test_a_line_next_to_a_marking_is_not_a_hard_stop` |
| 2026-12-19 | A green, reviewed PR could not merge once main moved: the ruleset wants an up-to-date branch, and the merge commit lost Codex's review. | `--ready N --update`, `test_a_review_carries_over_a_merge_of_main_but_not_a_new_change` |
| 2026-12-20 | The first cut of `same_change` matched two empty patches, so a review of any commit already in main carried over to any other; and the markings check skipped CoT `<field_marking>` and the withheld-field lists in CoT and ZMeta (Codex on PR 16). | `test_a_review_of_an_older_commit_does_not_count` on full history, `test_cot_field_markings_and_withheld_fields_are_read`, `test_zmeta_withheld_fields_are_read` |
| 2026-12-20 | `same_change` ignored white space, so a later push that changed a string literal's spaces kept the old review; and a PR adding an adapter would stop the markings check, since main's build refuses an adapter it does not know (Codex on PR 16). | `git patch-id --verbatim`, `test_a_review_carries_over_a_merge_of_main_but_not_a_new_change`, `test_an_adapter_new_on_the_pr_is_not_run_on_main` |
| 2026-12-21 | `docs/aster.md` said Aster's lifetime keeps stale positions off the mesh, but Aster counts it from publication and never reads the CoT's `stale` (Codex on PR 20). | `docs/aster.md` states the limit; review rule 2 (a claim about another system is checked against its own docs) |
| 2026-12-23 | Moving `pidgin-adapt` onto the shared file reading made it load every input before the first line, so a large recording could exhaust a small node (Codex on PR 27). | `inputs::read_each` reads each file when asked; `pidgin_adapt_reads_one_file_at_a_time` |
| 2026-12-23 | The Remote ID encoder took the first crosswalk entry as the drone's ID whatever its system, and rewrote a source timestamp of 36000 (the full hour) as 0, the same instant (Codex on PR 28). | `every_encoder_writes_its_own_systems_id`, `remoteid_keeps_its_own_id_and_an_hour_end_timestamp` (and, from later reviews, an all-zero ID the pack would read as none, and a pack left with no Location) |
| 2026-12-23 | The radar position Pidgin derives used libm's `sin`, `cos` and `atan2`, which differ in the last place on macOS, so the same SAPIENT report got a different record ID there; and the markings check built main and the PR in one target directory, so cargo reused main's `pidgin-core` for the PR (release-build and markings jobs on PR 29). | `derive.rs` uses `velocity`'s IEEE-only trigonometry; the release builds run the CLI goldens on every platform; the markings job builds main in its own target directory |
| 2026-12-23 | The SAPIENT decoder recursed into self-nesting sub-classes with no depth limit; a node's site outlived a later status report in units not mapped; a class label with a control character made malformed CoT (Codex on PR 29). | `sub_classes_nested_past_the_limit_are_refused_before_they_are_read`, `a_location_in_units_not_mapped_clears_the_nodes_site`, `a_detection_is_drawn_only_from_what_the_record_and_the_operator_say` |
| 2026-12-23 | The geodesic iteration had no step limit, so a range of many times round the Earth hung the feed; and a class confidence marked unknown went to ZMeta's extension as absent (Codex on PR 29). | `a_range_that_never_converges_derives_nothing`; the unknown-confidence case in `detections_become_zmeta_observations_and_classifications` |
| 2026-12-23 | ZMeta dropped the elevation of a bearing not from true north; and a SAPIENT node or object ID with a control character became a CoT uid XML cannot hold (Codex on PR 29). | `features.bearing_elevation_deg` in `fixtures/zmeta/detections.jsonl`; `tak::point_event` refuses an XML-unsafe `/identity/entity_id`, asserted in `a_detection_is_drawn_only_from_what_the_record_and_the_operator_say` |
| 2026-12-23 | A SAPIENT registration or status report with no timestamp still set its node's state, and a detection at the Unix epoch dropped its mandatory timestamp on encode (Codex on PR 29). | `a_status_report_with_no_timestamp_sets_no_site`, `a_detection_at_the_epoch_round_trips` |
| 2026-12-23 | A SAPIENT node site with its datum unspecified was cached, so a target derived from it was marked WGS 84 (Codex on PR 29). | `a_site_with_its_datum_unspecified_is_not_derived_from` |
| 2026-12-23 | ZMeta output kept a detection's range but dropped its error, and kept a bearing error without its metric (Codex on PR 29). | `features.range_error_m`, `range_error_metric` and `bearing_error_metric` in `fixtures/zmeta/detections.jsonl` |
| 2026-12-23 | An empty nested protobuf message (an epoch timestamp inside an associated detection) left no leaf, so SAPIENT encode dropped it (Codex on PR 29). | `a_message_reads_and_writes_back_byte_for_byte` (empty `inner` element) |
| 2026-12-23 | Cutting CoT times to the microsecond also cut Ditto's `exact_time`, which is read from that CoT (Codex on PR 29). | `a_time_finer_than_tak_holds_is_kept_to_the_nanosecond` |
| 2026-12-23 | Ditto copied only named `<__pidgin>` notes, so a detection's `<display>` (and an MSL sensor altitude in it) was dropped (Codex on PR 29). Ditto now carries every note but those it writes another way. | `how_a_detection_is_drawn_is_carried` |
| 2026-12-23 | A blank line in a KrakenSDR document quarantined the whole document, so its good rows never reached TAK or ZMeta (Codex on PR 31). A blank line is now a row of its own, quarantined alone. | `a_quarantined_unit_goes_through_triage_on_its_own` (`krakensdr/in/blank-line.csv`) |
| 2026-12-23 | One KrakenSDR row that was not UTF-8 quarantined the whole document (Codex on PR 31). Rows are now cut at newline bytes and each checked alone. | `a_quarantined_unit_goes_through_triage_on_its_own` (`krakensdr/in/not-utf8-row.csv`) |
| 2026-12-23 | The kitchen gate crashed (UnicodeDecodeError) reading the diff of a fixture that is not UTF-8 on purpose, so the pr gate check failed with no finding (PR 31). The gate now reads any bytes (agent-skills PR 4), and prints a line that is not UTF-8 with those bytes escaped. | `test_a_file_that_is_not_utf8_is_read_and_its_bytes_still_count` in the kit, run by the `pr gate` job |
| 2026-12-23 | Each review comment restarted the PR gate and cancelled the run a push had started: 78 of the day's 110 gate runs came from review events and 84 were cancelled. The gate now runs on pull request events only. | `.github/workflows/pr-gate.yml` |
| 2026-12-23 | PR 29's first push used the platform's `sin`, `cos` and `atan2`, whose last digit differs on Windows and macOS. It showed only in the slowest jobs. | `clippy.toml` in the `test` job |
| 2026-12-23 | A seven-digit time on PR 29, and a radar range on PR 31 after PR 30 merged, were refused only in the `tak` job, though neither needs a TAK Server to find. | `prove-local` |
| 2026-12-23 | GitHub had no Mac free for 11 of the day's 22 Mac jobs that waited, which left main and ready PRs red until someone reran the job by hand. | `ci/mac_retry.sh` |
| 2026-12-23 | The Batear and VolAnti encoders took the first crosswalk entry as the device ID, the same miss as Remote ID on PR 28, and Batear let a kept unknown-level byte overwrite a level the record now knew, and wrote a known pitch as bin 255, which reads back as unknown, and wrote a level in any reference as dBFS (Codex on PR 32). The other seven that read the first entry (AIS, MAVLink, KLV, MeshCore, SAPIENT, CAT062, CAT048) followed: all now share `build::native_id`, which also refuses two entries of the same system. | `every_encoder_writes_its_own_systems_id`, `batear_encode_keeps_known_values_off_the_unknown_bytes` |
| 2026-12-23 | Each outside check kept its own hand-written list of feeds, so PRs 31 and 32 conflicted in them, and lists fell behind with nothing to say so: five feeds were missing from the check that every platform writes the same bytes, six from Ditto's and Aster's, KLV from ZMeta's. Every check now takes each folder of fixtures as a feed. | `ci/feeds.sh`, `every_adapter_fixture_is_listed_with_its_expected_output` |
| 2026-12-23 | SAPIENT joined Ditto's feeds and passed in `ci/prove_local.sh`, which set up Dstl's validator itself, but Ditto's own CI job did not have it (Codex on PR 37). The checks now fetch every outside decoder themselves, so they run the same in both places. | `outside_readers` in `ci/feeds.sh`, `ditto` job |
| 2026-12-24 | `pidgin-adapt --listen` (PR 27) merged with no changelog line, found only when v0.3.0 was prepared. `pidgin-filter --listen serial:` (PR 22) had none either, and `pidgin-tak`'s usage text never listed its three detection options (PRs 29 and 31). | `changelog` job, `ci/options_check.py` |
| 2026-12-25 | The first cut of the options check read only the first option in a bracketed group as optional, so making `pidgin-tak --key` mandatory would have passed with no changelog line (Codex on PR 42). | `test_every_option_in_a_group_is_optional` |
| 2026-12-25 | The options check let a PR remove an option with no new line if it deleted any unreleased line naming it, even an option already released (Codex on PR 42). The exemption is gone: every removal needs a line. | `test_removing_an_option_by_deleting_its_line_still_needs_a_line` |
| 2026-12-25 | An option taken out of a program's code but left in its usage text passed the options check with no changelog line (Codex on PR 42). | `test_an_option_only_the_code_or_only_the_usage_text_names_is_found` |
| 2026-12-25 | The options check read an option offered as an alternative, as `--listen` is to files, as required, so making it mandatory passed (Codex on PR 42). Now any change to the usage text needs at least a line naming the program, so a change the option-by-option reading misses still fails. | `test_every_option_in_a_group_is_optional`, `test_a_usage_change_no_single_option_shows_needs_the_program_named` |
| 2026-12-28 | The AIS sentence joiner held whatever sentence count, length and number of messages a sender claimed, so one sender could fill a small node's memory; and it gave up on a message by the clock before reading its sentences already waiting, so a slow TAK broke ship names (Codex on PR 43). | `ais_sentences_held_are_bounded`, `ais_sentences_in_separate_datagrams_make_one_message` |
| 2026-12-29 | Main went red after PR 43 because GitHub answered one 503 to the CAT048 sample download, before any check ran; a session cannot rerun a job. | `ci/tak/prove.sh` retries both sample downloads up to 5 times |
| 2026-12-30 | Encoding a Meshtastic envelope with its HAE altitude taken out wrote the MSL one it carried as an extension, so an altitude came back (Codex on PR 46). The encoder now reads its own message back and refuses when a value would come back in another state. | `meshtastic_encodes_the_envelope_or_refuses` |
| 2026-12-30 | The Meshtastic miss above was also in three older encoders: KLV wrote back a carried MSL altitude, CAT062 the carried Vx and Vy, and CAT048 the carried class codes and a position its range and bearing give. The fix for one adapter did not check the others. | `a_value_taken_out_does_not_come_back` takes every value out of every fixture of every adapter |
| 2026-12-31 | The filter's speed script reported a rate held for only one second when the sender, not the filter, ran out first, so the filter's queue could hide that it was falling behind (Codex on PR 49). | `ci/mavlink/filter_speed.py` reports no rate that did not hold for 5 seconds |
