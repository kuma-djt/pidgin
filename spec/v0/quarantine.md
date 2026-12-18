# Quarantine, spec 0.1.0

Nothing is dropped silently. When a record, a field or a declaration fails a check, the outcome is a quarantine entry with a reason for every failure found. Validation collects all violations it can rather than stopping at the first.

## Outcome

Admitting one input gives exactly one outcome:

```json
{"outcome": "accepted", "input_sha256": "<64 hex>", "envelope": { ... }}
```

```json
{
  "outcome": "quarantined",
  "input_sha256": "<64 hex>",
  "raw_b64": "<the original input bytes>",
  "reasons": [
    {"code": "out_of_range", "path": "/space/position/lat_deg", "detail": "latitude 91 is outside [-90, 90]"}
  ]
}
```

A quarantine entry keeps the original bytes so nothing is lost and the record can be re-admitted after a fix. `reasons` is never empty. Reasons are sorted by path, then code, so output is deterministic.

## Reason codes

| Code | Meaning |
|---|---|
| `too_large` | Input is over the size limit; not parsed. |
| `not_json` | Input is not valid UTF-8 JSON, or nests too deep. |
| `not_object` | A value that must be an object is not. |
| `unknown_field` | A key the spec does not define. Often a sign of drift. |
| `missing_required` | A required key is absent. |
| `unknown_not_allowed` | A present-required value is `{"$unknown": true}`. |
| `null_not_allowed` | A value is JSON `null`; use the unknown sentinel or omit the key. |
| `wrong_type` | A value has the wrong JSON type. |
| `bad_format` | A string has the wrong form (UUIDv7, hash, base64, pointer, zone). |
| `out_of_range` | A number is outside its allowed range. |
| `not_allowed_value` | A string is not one of the allowed values. |
| `empty_value` | A string or array that must be non-empty is empty. |
| `duplicate` | A value that must be unique is repeated. |
| `unsupported_version` | A spec, registry or declaration version this implementation does not support. |
| `marking_missing` | No marking. |
| `marking_unknown` | The marking is `{"$unknown": true}`. |
| `marking_scheme_unknown` | The scheme is not in the loaded registry. |
| `marking_level_unknown` | The level is not in the scheme. |
| `marking_control_unknown` | A dissemination control is not in the scheme. |
| `marking_rel_to_unknown` | A REL TO code is not in the scheme. |
| `marking_cross_scheme` | A field marking uses a different scheme from the record. |
| `marking_above_record` | A field marking is above the record marking: a higher level, a REL TO code the record has and the field lacks, or a control the field has and the record lacks. |
| `field_marking_target_missing` | A field marking points at a primitive the record does not carry. |
| `reading_missing` | A declaration field lacks a required reading. |
| `reading_unexpected` | A declaration field has a reading its target does not take. |
| `unit_mismatch` | A unit conversion mixes dimensions. |
| `evidence_dangling` | Evidence names a hypothesis that does not exist. |
| `approval_without_evidence` | A field is `tested` or `approved` without the evidence that requires. |
| `not_fictional` | A registry file in this repo holds a scheme not marked fictional. |
| `equivalence_missing` | Egress: no signed equivalence from the record's scheme to the partner's. The record is held. |
| `marking_not_representable` | Egress: the partner's scheme cannot represent a level, control or REL TO code. A field inside a held field carries its parent's code. |
| `rel_to_excludes_partner` | Egress: the partner is not on the REL TO list, or there is no list. |
| `release_invalid` | Egress: after holds and translation the record would fail validation (for example a held field the envelope requires). The record is held. |

New codes may be added in a minor version. Consumers must treat an unrecognized code as a failure.
