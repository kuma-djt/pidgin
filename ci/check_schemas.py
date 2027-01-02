"""Check every committed JSON document against the published schema it claims to follow.

The Rust validator and spec/v0/*.schema.json are two implementations of one spec. This keeps
them from drifting: every example, every valid conformance fixture, every adapter
declaration, every example mapping, every envelope in an adapter's expected report and every envelope pidgin-release
lets out must pass the published schema.

Usage: python3 ci/check_schemas.py [release-report.json ...]
Exit 1 on any mismatch. Run from the repository root.
"""

import glob
import json
import sys

from jsonschema import validators
from referencing import Registry, Resource


SCHEMA_MUST_REJECT = [
    "fixtures/conformance/malformed/detection-bearing-360.json",
    "fixtures/conformance/malformed/detection-classes-empty.json",
    "fixtures/conformance/malformed/detection-level-reference-not-allowed.json",
    "fixtures/conformance/malformed/detection-modality-missing.json",
    "fixtures/conformance/malformed/detection-unknown-key.json",
    "fixtures/conformance/malformed/extension-integer-above-2-53.json",
    "fixtures/conformance/malformed/extension-key-not-pointer.json",
    "fixtures/conformance/malformed/spec-version-0.1.0.json",
    "fixtures/conformance/malformed/spec-version-wrong.json",
]


def load(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def validator(schema_path, registry):
    schema = load(schema_path)
    return validators.validator_for(schema)(schema, registry=registry)


def envelopes_in(doc):
    """Every envelope object nested anywhere in an adapter report."""
    if isinstance(doc, dict):
        if "spec_version" in doc and "record_id" in doc:
            yield doc
            return
        for v in doc.values():
            yield from envelopes_in(v)
    elif isinstance(doc, list):
        for v in doc:
            yield from envelopes_in(v)


def main(release_reports):
    resources = []
    for path in sorted(glob.glob("spec/v0/*.schema.json")):
        schema = load(path)
        resource = Resource.from_contents(schema)
        resources.append((path.split("/")[-1], resource))
        resources.append((schema["$id"], resource))
    registry = Registry().with_resources(resources)
    envelope = validator("spec/v0/envelope.schema.json", registry)
    declaration = validator("spec/v0/declaration.schema.json", registry)
    marking_registry = validator("spec/v0/marking-registry.schema.json", registry)

    checks = []
    for path in sorted(glob.glob("spec/v0/examples/declaration.*.json") + glob.glob("examples/*/mapping.json") + glob.glob("adapters/declarations/*.json")):
        checks.append((declaration, path, load(path)))
    for path in sorted(glob.glob("spec/v0/examples/registry.*.json")):
        checks.append((marking_registry, path, load(path)))
    for path in ["spec/v0/examples/envelope.valid.json"] + sorted(glob.glob("fixtures/conformance/valid/**/*.json", recursive=True)):
        checks.append((envelope, path, load(path)))
    for path in sorted(glob.glob("fixtures/adapters/*/expected/*.json")):
        for i, env in enumerate(envelopes_in(load(path))):
            checks.append((envelope, f"{path} envelope {i}", env))
    for path in release_reports:
        report = load(path)
        for rec in report["records"]:
            if rec.get("outcome") == "released":
                checks.append((envelope, f"{path} {rec['input']}", rec["envelope"]))

    # Malformed fixtures the schema alone must also reject: the two implementations agree on them.
    must_reject = [(envelope, path, load(path)) for path in SCHEMA_MUST_REJECT]

    failed = 0
    for v, name, doc in must_reject:
        if v.is_valid(doc):
            print(f"FAIL {name}: the schema accepts a document the spec quarantines")
            failed += 1
    for v, name, doc in checks:
        errors = sorted(v.iter_errors(doc), key=lambda e: list(e.absolute_path))
        for e in errors:
            pointer = "/" + "/".join(str(p) for p in e.absolute_path)
            print(f"FAIL {name}: {pointer}: {e.message}")
        failed += bool(errors)
    print(f"{len(checks)} documents checked against the published schemas, {len(must_reject)} malformed ones checked to fail; {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
