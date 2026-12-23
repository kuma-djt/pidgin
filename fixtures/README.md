# Fixtures

Test inputs with known outcomes. [manifest.json](manifest.json) lists every file here with its origin and what admitting it must produce; CI fails if a file is missing from the manifest or a listed file is missing.

**Origin rule:** a fixture is either `synthetic` (written for this repo, with a note on how) or has a `public_source` https link and a `license`. Nothing from controlled specs, internal papers or real marking tables. Ask before adding sample data without a public source link.

- `conformance/valid/`: records the spec accepts.
- `conformance/malformed/`: records the spec quarantines, each with the exact reason codes expected. No input here may make the core panic.

- `adapters/<id>/in/`: source units for one adapter; `adapters/<id>/expected/` holds the report each must produce, including its round trip. All synthetic. `adapters/context.json` is the ingest context they run with, and `adapters/context.sites.json` the same one with `sensor_sites`, where the fictional fixed sensors stand; the adapter tests use the second.

The adapter fixtures carry `adapter` and `expect` in their manifest entries; expected reports and the context carry a `role`.

Fixture bytes are checked in as written (`.gitattributes` turns off line-ending conversion under `fixtures/`), so a CRLF in a source sentence stays a CRLF.
