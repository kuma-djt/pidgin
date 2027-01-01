# Standing rules

Every contributor, human or agent, reads this file before changing anything in this repo. If a change would break a rule here, stop and ask before making it. Changing a rule takes its own reviewed commit that says why.

## What Pidgin is

Pidgin is an open spec of thin data primitives plus a conformance harness. Any feed (CoT, AIS, ADS-B, ASTERIX CAT062, Lattice SDK and others) maps into one envelope, and the harness proves the mapping is right before anyone approves it. Phase 1 is the spec and the harness. The mapping compiler and cache are Phase 2 and are out of scope until Phase 1 is done, with one part opened early: the unseen-feed loop, which works out a mapping for a JSON feed Pidgin has no adapter for, tests it, and saves it for a person to start. Dugan opened it on 2027-01-01, with no model in it. Sharing mappings between nodes, a model, and every other part of Phase 2 stay out of scope.

## Sources and content

1. **Public specs only.** A format goes in only if its documentation is public. Each adapter and each fixture names its public source.
2. **No internal papers.** Nothing from controlled specs, internal briefings, unpublished papers or non-public program documents, not even paraphrased. If you only know something from a non-public source, leave it out.
3. **No real marking tables.** The repo ships the marking registry format, the rule engine and fictional test schemes such as Ruritania. Real scheme tables and real cross-scheme equivalences are configuration a fielding unit loads. They are never committed here.
4. **Every fixture has a manifest entry.** `fixtures/manifest.json` lists every fixture file with its origin: either `synthetic` (written by hand in this repo) or a public source link. A fixture without an entry fails CI. Stop and ask before adding sample data that has no public source link.
5. **No invented claims.** No made-up metrics, quotes, logos, partners or endorsements in docs or the README.

## Design principles

6. **Thin primitives, not an ontology.** The envelope carries only what every consumer needs. Everything else rides along untouched in the payload.
7. **Lossless envelope.** Fields Pidgin does not understand pass through raw. Translation never destroys data. Quarantined input keeps its original bytes.
8. **Declare both ends.** A mapping states what the source is and what the target is. Units, datum, altitude reference, course reference and time base are declared, never assumed. A declaration missing one of them is rejected.
9. **Tri-state values.** Every primitive is present, unknown (the source said it does not know) or absent (the source never sent it). Missing never becomes zero, empty or a default. Code must handle all three states; the type system enforces it.
10. **Evidence before approval.** No mapping is approved without a dry run on sample data, pass and fail counts, and a list of every quarantined field. Reports lead with what was quarantined.
11. **Rebuild from the start point, don't patch.** When a source drifts, re-verify from the saved declaration and quarantine the new fields. The pipeline never breaks silently.
12. **Agnostic everywhere.** Transport, mesh, node vendor and consumer language do not matter to the spec.
13. **Fail closed on releasability.** If a marking cannot be carried faithfully, the field is held, never downgraded. No entry in an equivalence table means no translation. Pidgin carries and enforces markings; it does not decide them, and it is not a cross-domain solution.

## Determinism

14. **Determinism is required.** The same input gives the same output bytes, on every run and every machine. The runtime path never reads wall-clock time, random numbers, environment-dependent locale, or hash-map iteration order. Output maps are ordered (`BTreeMap`). Record IDs come from the input; the runtime never generates them.
15. **Double-run hash check.** CI runs the runtime twice over the same input and fails if the output hashes differ. Every evidence report carries the same check.
16. **Closed transform set.** Transforms are a closed set of pure operations: rename, cast, unit convert, split, join, lookup, and those `spec/v0/declaration.md` adds. No arbitrary code, no scripting hooks.

## The AI boundary

17. **No AI in the runtime path.** A model may read sample feeds and propose a declaration at design time, on a separate optional binary. The runtime and the harness are plain deterministic code. A proposal from a model is untrusted input and goes through the same validation as anything else.
18. **The model proposes, code decides.** Declarations carry per-field hypotheses (likely alternate readings such as ft vs m, MSL vs HAE, true vs magnetic) and the evidence for or against each. Deterministic checks against physics and other feeds pick the winner. A close call fails closed to a person, who approves evidence, not a guess.

## Semantic checks

19. A declaration can parse and still be wrong about meaning. Each declared reading is a hypothesis tested by:
    - **Confusion classes:** apply each known alternate reading and score which fits (ft/m, kn/m/s/km/h, nm/km, HAE/MSL, true/magnetic, lat/lon swap, deg/rad, epoch s/ms, local/UTC).
    - **Kinematics:** speed and course derived from positions must match the reported fields; the ratio names the error.
    - **Plausibility envelopes:** limits by entity kind.
    - **Cross-source corroboration:** the same entity in two feeds; a constant offset names the error.
    - **Post-deployment watch:** a per-field distribution shift with no schema change routes to re-verify.
20. Fields with no physical signal still need public docs or a person. The model points to the evidence; a person confirms.

## Errors and quarantine

21. **Quarantine with a reason instead of silent drops.** Every rejected record or field goes to quarantine with a machine-readable reason code, the path that failed, and a plain-words detail. Nothing is dropped without a record of why.
22. **Nothing panics on bad input.** Malformed, truncated, oversized or hostile input yields a quarantine outcome, never a crash. A fuzz test in CI holds this.

## Code and dependencies

23. **Rust for the core.** One static binary, no garbage collector, memory safe.
24. **Pure Rust dependencies only.** Stop and ask before adding any dependency that is not pure Rust (C, C++ or system-library bindings, build scripts that compile native code). Prefer no new dependency over a convenient one.
    - **24a. One written exception: TLS in `pidgin-tak`.** Real TAK setups take CoT over TLS with client certificates, and no pure-Rust TLS backend exists: rustls needs `ring` or `aws-lc-rs`, and both compile C and assembly. `pidgin-tak` uses rustls with `ring` (no cmake; `aws-lc-rs` needs cmake and a full C toolchain). Dugan approved this on 2026-12-19 for the TAK proving phase. Every other crate stays pure Rust, and the `pure-rust` job checks both: no native crate outside `pidgin-tak`, and nothing native in `pidgin-tak` but `ring` and `cc`.
25. **Apache 2.0** for everything in the repo.

## Working in this repo

26. **Later rounds work on branches.** Round 1 committed straight to `main`. Every round after that works on its own branch and lands by pull request with green CI.
27. **Never force-push** to `main` or any shared branch without asking first.
28. **Stage named paths only.** Never `git add -A` or `git add .`; build output must not reach the public repo.
29. **Commit in steps.** One logical change per commit, each one building and passing tests.
30. **Running out of room:** commit and push what is green, write `docs/handoff.md` with what is done, what is left and what is broken, then stop.
