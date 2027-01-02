# Spec changelog

## Mapping declarations, unreleased

The envelope does not change, and every declaration valid before still is.

- `source.public_spec` may be left out, for a source with no public documentation anyone knows of.
- Optional `source.tracks`: what the source's tracks are of (`air`, `ground`, `sea-surface`, `subsurface`, `space`), said by the operator.
- Transform `north_east_to_speed_course`: speeds towards north and east to a speed over ground, or a course from true north.
- [Running a declaration on JSON](v0/declaration.md#running-a-declaration-on-json): what Pidgin does with a declaration it runs itself.

## 0.3.0 (2026-12-23)

Additive: every 0.2.0 envelope is still valid, and readers accept both versions.

- Optional `detection` group on an `observation`: what a sensor reported about something it sensed, which may have no position of its own. It carries the modality (rf, acoustic, radar, eo, ir, seismic, other), the sensor (id, position and whether it was measured or configured, altitude, heading), a bearing (azimuth, its reference, elevation, error), a range, the signal (centre frequency, bandwidth, level with its reference) and classes (label, taxonomy, confidence) with the classifier that made them. Each error names its unit and metric. See [v0/envelope.md](v0/envelope.md#detection-tri-group-optional-030).
- A record is written in the oldest version that defines every group it carries: 0.2.0 unless it has `detection`. So no existing record changes. `detection` in a 0.2.0 envelope is `unsupported_version`; on a kind other than `observation`, `not_allowed_value`.
- `detection` is a markable group.
- Mapping declarations may target 0.2.0 or 0.3.0, with targets for every detection field.
- Transform `range_bearing_to_position`: the target position from the sensor position, a true bearing and a range, on the WGS84 ellipsoid (the direct geodesic problem; the ground distance is the range times the cosine of the elevation). It is only for `space.position`, and the record names it in its provenance as a `derive` step, so a computed position is never read as a reported one.
- Transform `linear` (`scale`, `offset`): `value * scale + offset`, for a quantity a source writes on its own linear scale, such as an acoustic detector's FFT bin number (a frequency) or its level shifted by a constant (dBFS). `scale` may not be 0.

## 0.2.0 (2026-12-16)

Breaking: envelopes written for 0.1.0 are rejected (`unsupported_version`).

- Instants are `{"s": <seconds>, "ns": <nanoseconds>}` instead of one integer of nanoseconds. The time keys are renamed to match: `observed_at_ns` is now `observed_at`, `received_at_ns` is `received_at`, `valid_until_ns` is `valid_until`. Why: a nanosecond count for any date after 1970-04-15 is above 2^53, and readers that hold JSON numbers as doubles (JavaScript and many others) rounded it without warning.
- Every integer in the envelope is at most 2^53 - 1 in magnitude, inside `payload.extensions` too, at any depth. A larger one is quarantined as `out_of_range`.
- Mapping declarations target `spec_version` 0.2.0; `declaration.schema.json` says so.
- The record marking is the high-water mark on REL TO and dissemination controls as well as level. A field narrower than its record is quarantined (`marking_above_record`).
- Releasability rule engine at egress ([releasability.md](v0/releasability.md)): cross-scheme translation only through a signed equivalence, unrepresentable markings held with a reason, REL TO enforced per field, and an evidence report of every hold.
- Optional `withheld` list on the envelope, naming fields held at egress so they are never read as absent.
- Reason codes `equivalence_missing`, `marking_not_representable`, `rel_to_excludes_partner`, `release_invalid`.
- Equivalences may map dissemination controls (`dissem`). A registry holds at most one equivalence per pair of schemes.

## 0.1.0 (2026-12-16)

First draft.

- Envelope with seven primitive groups (identity, time, space, uncertainty, provenance, releasability, payload) plus envelope header fields.
- Tri-state values: present, unknown (`{"$unknown": true}`), absent (key omitted).
- Marking registry format with ordered levels, dissemination controls, REL TO codes and signed cross-scheme equivalence tables.
- Mapping declaration format with required readings per target, a closed transform set, per-field hypotheses and evidence.
- Quarantine outcome with machine-readable reason codes.
