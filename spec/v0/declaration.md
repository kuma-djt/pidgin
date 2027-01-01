# Mapping declaration, spec 0.1.0

A declaration says what a source is and what the target is. Pidgin builds the transform steps between them. The saved declaration is the start point: when the source drifts, Pidgin re-verifies from it instead of patching.

A declaration can be valid and still wrong about meaning (an `alt` declared MSL that is really HAE). So every field's declared reading is a **hypothesis**, listed beside the likely alternatives, with room for the **evidence** that tests them. The semantic check suite (build-plan step 5) fills in evidence without changing this format.

A model may propose a declaration at design time. That proposal is untrusted input and passes the same validation as one written by a person.

## Format

```json
{
  "declaration_version": "0.1.0",
  "mapping": {"id": "...", "version": 1},
  "source": {
    "system": "ais",
    "format": "AIVDM position report",
    "public_spec": {"title": "...", "url": "https://..."},
    "tracks": "air",
    "schema_hash": "sha256:<64 hex>"
  },
  "target": {"spec_version": "0.2.0" or "0.3.0"},
  "default_marking": { marking block },
  "fields": [ Field, ... ],
  "passthrough": ["/source/pointer", ...]
}
```

Every object is closed: an unknown key fails validation. `public_spec.url` must start with `https://`.

Two keys of `source` may be left out:

- `public_spec`, when nobody knows of public documentation for the source. Its readings then rest on evidence and on what the operator says, never on a link.
- `tracks`, what the source's tracks are of, in the operator's word: `air`, `ground`, `sea-surface`, `subsurface` or `space`. Pidgin never works it out from the data.

## Field

| Key | Type | Rule |
|---|---|---|
| `target` | string | One of the targets below. Each target appears at most once. |
| `source` | array of strings | At least one JSON pointer into the source record (each starts with `/`). Several pointers feed a `join` or a composite target such as `space.position`. |
| `declared` | object | The current reading. Must hold every required reading for the target, each with an allowed value. |
| `transforms` | array | Steps from the closed set below, applied in order. May be empty. |
| `hypotheses` | array | Alternate readings to test. Each `{"id", "reading", "basis", "proposed_by"}`. |
| `evidence` | array | Test results. Each `{"check", "hypothesis", "records_tested", "records_fit", "verdict", "detail"}`. |
| `status` | string | `proposed`, `declared`, `tested` or `approved`. |

### Targets and required readings

A declaration missing a required reading fails to parse. Units, datum and references are declared, never assumed.

| Target | Required readings and allowed values |
|---|---|
| `identity.entity_id`, `identity.native_id`, `identity.kind` | none |
| `time.observed_at`, `time.received_at`, `time.valid_until` | `epoch_unit`: `s`, `ms`, `us`, `ns`; `zone`: `UTC` or a fixed offset `+HH:MM` / `-HH:MM` |
| `time.source_clock` | none |
| `space.position` | `datum`: `WGS84`; `axis_order`: `lat_lon`, `lon_lat`; `angle_unit`: `deg`, `rad` |
| `space.altitude` | `unit`: `m`, `ft`; `reference`: `HAE`, `MSL`, `AGL`, `unknown` |
| `space.course` | `angle_unit`: `deg`, `rad`; `reference`: `true`, `magnetic`, `unknown` |
| `space.speed` | `unit`: `m/s`, `kn`, `km/h`, `mph` |
| `uncertainty.cep` | `unit`: `m`, `ft`, `nmi` |
| `uncertainty.confidence` | `scale`: `unit_interval`, `percent` |
| `uncertainty.stale`, `provenance.originator` | none |
| `detection.modality`, `detection.sensor.id`, `detection.classes`, `detection.classifier` | none (spec 0.3.0) |
| `detection.sensor.position` | as `space.position` |
| `detection.sensor.altitude` | as `space.altitude` |
| `detection.sensor.heading` | as `space.course` |
| `detection.bearing` | `angle_unit`: `deg`, `rad`; `reference`: `true`, `magnetic`, `grid`, `sensor`, `unknown` |
| `detection.elevation`, `detection.bearing_error` | `angle_unit`: `deg`, `rad` |
| `detection.range`, `detection.range_error` | `unit`: `m`, `km`, `ft`, `nmi` |
| `detection.signal.frequency` | `unit`: `Hz` |
| `detection.signal.level` | `reference`: `dBm`, `dBFS`, `dB_SPL_20uPa`, `dB_re_1uPa`, `relative`, `unknown` |

A reading key not listed for the target is an error.

### Transforms (closed set)

| `op` | Parameters | Rule |
|---|---|---|
| `rename` | none | |
| `cast` | `to`: `f64`, `i64`, `string`, `bool` | |
| `unit_convert` | `from`, `to` | Both units of the same dimension: length (`m`, `ft`, `nmi`, `km`), speed (`m/s`, `kn`, `km/h`, `mph`), angle (`deg`, `rad`), time (`s`, `ms`, `us`, `ns`). |
| `split` | `separator` (non-empty), `index` (0 or more) | |
| `join` | `separator` | Needs two or more `source` pointers. |
| `lookup` | `table`: object of string to string, non-empty | Keys not in the table quarantine the field; there is no default. |
| `linear` | `scale` (a number, not 0), `offset` (a number) | `value * scale + offset`, for a source that writes a quantity on its own linear scale: an FFT bin number for a frequency (`scale` the bin width in Hz), a level shifted by a constant (`offset` the shift). The declared reading names what the result is in (spec 0.3.0). |
| `range_bearing_to_position` | none | Target `space.position` only (spec 0.3.0). The target's position from the sensor's position, a bearing from true north and a range: the direct geodesic on the WGS 84 ellipsoid, with the ground distance `range * cos(elevation)` when an elevation is given and the range itself when not. The record keeps the sensor position, bearing and range it came from, and its provenance chain gains a hop `derive:space.position:range_bearing_to_position`. A bearing from any other north, or a sensor with no position, leaves `space.position` out. |
| `north_east_to_speed_course` | none | Target `space.speed` or `space.course` only. Needs exactly two `source` pointers: the speed towards north, then the speed towards east, both in the declared unit. Gives `sqrt(north^2 + east^2)` for `space.speed`, and the bearing of (east, north) from true north for `space.course`. Two zeros are a speed of 0 and no course. |

Steps before a transform that takes several values apply to each of them.

No other operation exists. There is no way to run arbitrary code.

### Hypothesis

| Key | Rule |
|---|---|
| `id` | Unique within the field, non-empty, not `declared`. |
| `reading` | Same shape and rules as `declared`, and different from it. |
| `basis` | Non-empty. Why this reading is plausible (field name, docs, a confusion class). |
| `proposed_by` | `person`, `model` or `rule`. |

### Evidence

| Key | Rule |
|---|---|
| `check` | `confusion_class`, `kinematics`, `envelope`, `corroboration` or `distribution`. |
| `hypothesis` | `declared` or the `id` of a hypothesis in this field. |
| `records_tested` | Integer, 1 or more. |
| `records_fit` | Integer, 0 to `records_tested`. |
| `verdict` | `supports`, `refutes` or `inconclusive`. |
| `detail` | Plain words, for example "MSL fits 97% of records, HAE 3%". |

### Status rules

- `tested` needs at least one evidence entry.
- `approved` needs at least one evidence entry for `declared` with verdict `supports`, and no evidence entry for `declared` with verdict `refutes`. No evidence, no approval.

## Running a declaration on JSON

Pidgin can run a declaration itself on a source whose units are JSON objects (`format` is `JSON`), with no adapter written for it.

- **Shape.** `schema_hash` is the shape of the messages the declaration was made from: the SHA-256 of `pidgin-json-shape 1`, then one line for each leaf, `<JSON pointer> <number|string|bool|null|empty>`, in byte order of the pointers, each line ending in a newline. An empty object or array is a leaf, `empty`. A message with any other shape is quarantined.
- **Fields.** A field whose status is `proposed` is not run: its primitive is left out of the record. Every other field is. A value a field cannot turn into its primitive quarantines the message.
- **Position.** Two source values that are both exactly 0 are an unknown position, never a point at 0, 0.
- **Identity.** With no `identity.native_id`, every message is about one thing, named for `source.system`. `identity.kind` must come out as `track`.
- **Marking.** Every record carries `default_marking`. A message in which a key or a value looks like a marking is quarantined: Pidgin does not guess what it means.

## Passthrough

`passthrough` lists source pointers carried raw into `payload.extensions`. Together, `fields[].source` and `passthrough` must account for every source field: the lossless rule. (The harness checks this against sample data in a later round.)

## Example

[examples/declaration.ais.json](examples/declaration.ais.json).
