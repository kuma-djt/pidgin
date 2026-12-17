# Fixtures

Test inputs with known outcomes. [manifest.json](manifest.json) lists every file here with its origin and what admitting it must produce; CI fails if a file is missing from the manifest or a listed file is missing.

**Origin rule:** a fixture is either `synthetic` (written for this repo, with a note on how) or has a `public_source` https link and a `license`. Nothing from controlled specs, internal papers or real marking tables. Ask before adding sample data without a public source link.

- `conformance/valid/`: records the spec accepts.
- `conformance/malformed/`: records the spec quarantines, each with the exact reason codes expected. No input here may make the core panic.

Public sample feeds for the adapters (AIS, ADS-B, CoT, ASTERIX CAT062) arrive with those adapters, each with its source link and license.
