# Spec changelog

## Unreleased

- The record marking is the high-water mark on REL TO and dissemination controls as well as level. A field narrower than its record is quarantined (`marking_above_record`).
- Equivalences may map dissemination controls (`dissem`). A registry holds at most one equivalence per pair of schemes.

## 0.1.0 (2026-12-16)

First draft.

- Envelope with seven primitive groups (identity, time, space, uncertainty, provenance, releasability, payload) plus envelope header fields.
- Tri-state values: present, unknown (`{"$unknown": true}`), absent (key omitted).
- Marking registry format with ordered levels, dissemination controls, REL TO codes and signed cross-scheme equivalence tables.
- Mapping declaration format with required readings per target, a closed transform set, per-field hypotheses and evidence.
- Quarantine outcome with machine-readable reason codes.
