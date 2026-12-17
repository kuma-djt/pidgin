# Adapters

One adapter per public format: CoT, AIS, ADS-B, ASTERIX CAT062, and the Lattice SDK. Each turns its format into the Pidgin envelope through a declaration (see [../spec/v0/declaration.md](../spec/v0/declaration.md)) and must round-trip: source to envelope and back reproduces the source bytes, or names every difference.

None ship yet. They arrive in build-plan step 3, each with:

- a declaration in the spec format, citing the format's public documentation;
- public sample data with a source link and license in `fixtures/manifest.json`;
- a round-trip test with a lossless rate of 100%.

Only formats with public documentation go in. See [../docs/standing-rules.md](../docs/standing-rules.md).
