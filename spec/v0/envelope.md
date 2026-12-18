# Envelope, spec 0.2.0

Every record is one JSON object: the envelope. It holds a header, seven primitive groups and the raw source payload. The envelope is **closed**: a key not listed here is an error. The open place is `payload.extensions`.

## Tri-state values

Every primitive marked *tri* below is in one of three states:

| State | JSON | Meaning |
|---|---|---|
| present | the value | The source sent a value |
| unknown | `{"$unknown": true}` | The source said it does not know |
| absent | key omitted | The source never sent it |

`null` is not a legal value anywhere. Missing never becomes zero, empty or a default.

"Required" below means the key must not be absent; a required *tri* primitive may be unknown. "Present required" means the value must be present: unknown is rejected too.

## Header

| Key | Type | Rule |
|---|---|---|
| `spec_version` | string | Present required. Must be `"0.2.0"`. |
| `record_id` | string | Present required. A UUIDv7 in lowercase canonical form. Assigned upstream; the runtime never generates it. |
| `source.system` | string | Present required, non-empty. The system the record came from (`ais`, `cot`, ...). |
| `source.schema_hash` | string | Present required. `sha256:` plus 64 lowercase hex digits: the hash of the source schema the mapping was built against. A mismatch at runtime is drift. |
| `mapping.id` | string | Present required, non-empty. |
| `mapping.version` | integer | Present required, 1 or more. |

**Integers.** Every integer in the envelope is at most 2^53 - 1 (9007199254740991), the largest integer a reader that holds JSON numbers as IEEE doubles (JavaScript and many others) keeps exact. A larger integer is quarantined (`out_of_range`).

## Identity (required)

| Key | Type | Rule |
|---|---|---|
| `entity_id` | string | Present required, non-empty. |
| `kind` | string | Present required. One of `track`, `platform`, `sensor`, `observation`, `message`. |
| `crosswalk` | array | Present required, at least one entry. Each entry is `{"system": string, "native_id": string}`, both non-empty. Lets one entity carry several systems' IDs at once. |

## Time (required)

An **instant** is an object `{"s": integer, "ns": integer}`: whole seconds since 1970-01-01T00:00:00Z (UTC), and nanoseconds into that second. `s` is 0 to 2^53 - 1; `ns` is 0 to 999999999. Both keys are required. Two parts, not one nanosecond count, because a nanosecond count passes 2^53 and a double-based reader would round it silently.

| Key | Type | Rule |
|---|---|---|
| `observed_at` | tri instant | Required. |
| `received_at` | tri instant | Required. Data age is `received_at - observed_at`. |
| `source_clock` | tri string | Optional. One of `gps`, `ntp`, `free_running`. |
| `valid_until` | tri instant | Optional. |

## Space (tri group, optional)

Present when the entity has a location. Units are fixed in the envelope; the declaration says how to convert from the source.

| Key | Type | Rule |
|---|---|---|
| `datum` | tri string | Required when `space` is present. Only `WGS84` in 0.2.0. Never assumed. |
| `position` | tri object | Optional. `{"lat_deg": number, "lon_deg": number}`, lat in [-90, 90], lon in [-180, 180]. |
| `altitude` | tri object | Optional. `{"value_m": number, "reference": tri string}`. `reference` is required: `HAE`, `MSL` or `AGL`, or unknown. |
| `course` | tri object | Optional. `{"value_deg": number, "reference": tri string}`. Value in [0, 360). `reference` is required: `true` or `magnetic`, or unknown. |
| `speed_mps` | tri number | Optional. Metres per second, 0 or more. |

## Uncertainty (tri group, optional)

Absent is legal; a guess is not.

| Key | Type | Rule |
|---|---|---|
| `cep_m` | tri number | Optional. 0 or more. |
| `covariance_enu_m2` | tri array | Optional. Six numbers: the upper triangle of the east-north-up position covariance (ee, en, eu, nn, nu, uu). Diagonal terms 0 or more. |
| `confidence` | tri number | Optional. In [0, 1]. |
| `stale` | tri boolean | Optional. |

## Provenance (required)

| Key | Type | Rule |
|---|---|---|
| `originator` | tri string | Required. |
| `chain` | array | Present required, at least one hop. Each hop is `{"step": string, "mapping_hash": "sha256:<64 hex>"}`. Every hop appends; nothing rewrites history. |

## Releasability (required)

`releasability` is a marking block (see [marking-registry.md](marking-registry.md)). Present required: an absent marking and an unknown marking are both quarantined. A record with no marking does not leave the node.

A marking block:

| Key | Type | Rule |
|---|---|---|
| `scheme` | string | Present required. Must name a scheme in the loaded registry. |
| `level` | string | Present required. Must be a level of that scheme. |
| `dissem` | array of strings | Optional. Each must be a control of that scheme. |
| `rel_to` | array of strings | Optional. Each must be a REL TO code of that scheme. |
| `originator` | tri string | Optional. |

`field_markings` (optional) maps a JSON pointer into this envelope (for example `/space/position`) to a marking block for that field. The pointer must name a primitive present in the record. A field marking must use the record's scheme, and the record's marking is the high-water mark of its fields: no field level is higher than the record's, every REL TO code on the record is also on each field, and every control on a field is also on the record. The raw payload carries only the record marking, so a field more restrictive than its record would leak through it.

`withheld` (optional) lists JSON pointers to primitives held at egress (see [releasability.md](releasability.md)). Each must point into a markable group (identity, time, space, uncertainty, provenance), appear once, and name a primitive this record does not carry. A withheld field is not absent: the source sent it, and it was not released to this consumer. Consumers must not read a withheld field as absent.

## Payload (required)

| Key | Type | Rule |
|---|---|---|
| `content_type` | string | Present required, non-empty. A media type such as `application/json` or `text/plain` (NMEA lines). |
| `raw_b64` | string | Present required, non-empty. The original source bytes, standard base64 with padding. |
| `extensions` | object | Optional. Source fields not mapped to a primitive, carried as-is. Keys are source JSON pointers. The integer rule holds here too, at any depth: an integer above 2^53 - 1 in magnitude is quarantined (`out_of_range`), never carried. |

## Limits

A record larger than 1 MiB is quarantined (`too_large`) without being parsed. JSON nesting deeper than 128 is quarantined (`not_json`).

## Example

See [examples/envelope.valid.json](examples/envelope.valid.json).
