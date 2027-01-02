# Intent

The north star and the decisions the owner has locked. Only the owner's own words lock a line here; an agent's restatement does not. The `intent-check` skill writes this file. Changing it is always a hard stop.

## North star

Pidgin is an open spec of thin data primitives plus a conformance harness. Any feed maps into one envelope, and the harness proves the mapping is right before anyone approves it. (From `docs/standing-rules.md`, "What Pidgin is".)

## How we get there

Phase 1 is the spec and the harness. The mapping compiler and cache are Phase 2, out of scope until Phase 1 is done.

## Locked decisions

| Date | Decision | Owner's words |
|---|---|---|
| 2027-01-01 | The unseen-feed loop (work out a JSON feed's mapping, test it, save it for a person to start) is built before the rest of Phase 2, with no model. | "Build it, no model yet" |
| 2026-12-19 | `pidgin-tak` may use rustls with `ring` for TLS; every other crate stays pure Rust. | Standing rule 24a |

## Taste

Pidgin has no user interface. Its look is its output formats, held by the spec and the published schemas.

## Rejected

| Date | What was rejected | Why |
|---|---|---|
