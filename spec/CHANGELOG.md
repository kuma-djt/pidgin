# Spec changelog

## 0.2.0 (2026-12-16)

Breaking: envelopes written for 0.1.0 are rejected (`unsupported_version`).

- Instants are `{"s": <seconds>, "ns": <nanoseconds>}` instead of one integer of nanoseconds. The time keys are renamed to match: `observed_at_ns` is now `observed_at`, `received_at_ns` is `received_at`, `valid_until_ns` is `valid_until`. Why: a nanosecond count for any date after 1970-04-15 is above 2^53, and readers that hold JSON numbers as doubles (JavaScript and many others) rounded it without warning.
- Every integer in the envelope is at most 2^53 - 1 in magnitude, inside `payload.extensions` too, at any depth. A larger one is quarantined as `out_of_range`.
- Mapping declarations target `spec_version` 0.2.0; `declaration.schema.json` says so.

## 0.1.0 (2026-12-16)

First draft.

- Envelope with seven primitive groups (identity, time, space, uncertainty, provenance, releasability, payload) plus envelope header fields.
- Tri-state values: present, unknown (`{"$unknown": true}`), absent (key omitted).
- Marking registry format with ordered levels, dissemination controls, REL TO codes and signed cross-scheme equivalence tables.
- Mapping declaration format with required readings per target, a closed transform set, per-field hypotheses and evidence.
- Quarantine outcome with machine-readable reason codes.
