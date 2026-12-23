# Pidgin spec

The spec is versioned with semantic versioning. The envelope is version **0.3.0** (readers also accept 0.2.0); the marking registry and declaration formats are **0.1.0**. Until 1.0.0, a minor bump may break compatibility; every change is listed in [CHANGELOG.md](CHANGELOG.md).

| Document | Version | What it defines |
|---|---|---|
| [v0/envelope.md](v0/envelope.md) | 0.3.0 | The envelope: one record, seven primitive groups, an optional detection group, a raw payload, tri-state values |
| [v0/marking-registry.md](v0/marking-registry.md) | 0.1.0 | How marking schemes, ordered levels, controls and cross-scheme equivalences are written down |
| [v0/declaration.md](v0/declaration.md) | 0.1.0 | How a mapping declares what its source is, with per-field hypotheses and evidence |
| [v0/quarantine.md](v0/quarantine.md) | 0.1.0 | The quarantine outcome and its reason codes |

The envelope, registry and declaration each have a JSON Schema beside them (`*.schema.json`, draft 2020-12). Worked examples are in `v0/examples/`.

## Which one is normative

The prose documents are normative. The JSON Schemas describe shape only; several rules (tri-state handling, marking order, required readings per target) are checked by the reference implementation in `core/` and cannot be written in JSON Schema. The tests in `core/pidgin-core/tests/` run every example in `v0/examples/` and every fixture in `fixtures/` and fail if the implementation and the spec disagree.

## Encoding

JSON is the encoding for people and tests. Wire encodings (CBOR, protobuf) come later and must round-trip to the same JSON. The spec is the schema, not the encoding.
