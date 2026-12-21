"""Markings unchanged: the marking on every output record is the same on the PR as on main.

Runs every feed through both builds, on the PR's own inputs: pidgin-admit and pidgin-release
over the conformance fixtures, and each adapter's fixtures through pidgin-adapt, pidgin-tak,
pidgin-zmeta and pidgin-ditto under three contexts (releasable, held, and an ST 0102 table
loaded). For each record that leaves or is held in both builds it compares the result (sent,
released or held), every marking it carries (envelope, CoT `<marking>` and `<field_marking>`,
ZMeta extension, Ditto `__pidgin`),
why it was held, and which fields were withheld (release evidence, CoT and ZMeta metadata).

A difference fails the check unless the PR changes marking logic ("markings code" in gate.toml), which is a
hard stop: the maintainer reads the differences listed here and merges by hand. Records only
one build sends or holds (a new fixture, a packet newly parsed) are counted, not compared.

  python3 ci/markings_check.py --base-bin DIR --head-bin DIR --base REF

Standard library only; CI-only. Exit 1 on an unexplained difference.
"""

import argparse
import glob
import json
import os
import re
import subprocess
import sys
import tomllib
from collections import defaultdict

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The files that hold marking logic: the same list the gate holds as a hard stop.
with open(os.path.join(ROOT, "gate.toml"), "rb") as f:
    MARKINGS = "|".join(tomllib.load(f)["hard_stops"]["markings code"])

REG = "spec/v0/examples/registry.fictional.json"
CONTEXTS = {
    "releasable": "fixtures/adapters/context.json",
    "held": "ci/tak/context.held.json",
    "st0102": "ci/markings/context.st0102.json",
}
TOWARD = ["--partner", "RUR", "--scheme", "RURITANIA"]
MARKING_KEYS = {"marking", "releasability", "field_markings", "withheld"}
# CoT: the record's <marking>, each <field_marking pointer=...>, and <__pidgin withheld='...'>.
COT_MARKING = re.compile(r"<(?:field_)?marking\b[^>]*>|\bwithheld='[^']*'")
NOT_OUT = {"quarantined", "refused"}


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout


def changed_paths(base):
    """Every path the PR touches, by name from git: empty files and any file name count."""
    return set(filter(None, git("diff", "--name-only", "-z", "--no-renames", f"{base}...HEAD").split("\0")))


def runs(adapters):
    """(name, binary, arguments) for every run, inputs taken from this tree."""
    conformance = ["fixtures/conformance", "spec/v0/examples/envelope.valid.json"]
    out = [("admit", "pidgin-admit", ["--registry", REG, *conformance])]
    for partner, scheme in [("SYL", "SYLDAVIA"), ("RUR", "RURITANIA")]:
        out.append((f"release-{partner}", "pidgin-release",
                    ["--registry", REG, "--partner", partner, "--scheme", scheme, *conformance]))
    for adapter in adapters:
        inputs = [f"fixtures/adapters/{adapter}/in", *glob.glob(f"fixtures/public/{adapter}")]
        for ctx, path in CONTEXTS.items():
            common = ["--adapter", adapter, "--registry", REG, "--context", path]
            out += [
                (f"adapt-{adapter}-{ctx}", "pidgin-adapt", [*common, *inputs]),
                (f"tak-{adapter}-{ctx}", "pidgin-tak",
                 [*common, *TOWARD, "--stale-after", "60", "--msl-geoid", "egm96", *inputs]),
                (f"zmeta-{adapter}-{ctx}", "pidgin-zmeta",
                 [*common, *TOWARD, "--producer", "pidgin-ci", "--platform-id", "pidgin-ci", *inputs]),
                (f"ditto-{adapter}-{ctx}", "pidgin-ditto",
                 [*common, *TOWARD, "--stale-after", "60", "--msl-geoid", "egm96", "--peer-key", "pidgin-ci",
                  "--time-units", "schema", *inputs]),
            ]
    return out


def markings(value):
    """Every marking and withheld-field list inside a record, as sorted canonical JSON or CoT text."""
    found = []
    if isinstance(value, dict):
        for k, v in value.items():
            found += [json.dumps(v, sort_keys=True)] if k in MARKING_KEYS else markings(v)
    elif isinstance(value, list):
        for v in value:
            found += markings(v)
    elif isinstance(value, str):
        found += COT_MARKING.findall(value)
    return sorted(found)


def facts(output):
    """{(input, n): fact} for the n-th record of each input in one tool's output.

    A fact is the record's result, its markings, why it was held, and the fields withheld
    from it, so two builds compare without record IDs or times, which a PR may change.
    """
    try:
        docs = [json.loads(output)]
    except ValueError:
        docs = [json.loads(line) for line in output.splitlines() if line.strip()]
    out, count = {}, defaultdict(int)
    for doc in docs:
        withheld = defaultdict(list)
        for h in doc.get("evidence", {}).get("held", []):
            withheld[h["input"]].append([h["scope"], h["path"], h["code"]])
        for rec in doc.get("records") or doc.get("outcomes") or [doc]:
            name = rec.get("input", doc.get("input"))
            status = rec.get("result") or rec.get("outcome")
            held = sorted(r["code"] for r in rec.get("reasons", [])) if status == "held" else []
            out[(name, count[name])] = {"result": status, "markings": markings(rec), "held for": held,
                                        "withheld": sorted(withheld[name])}
            count[name] += 1
    return out


def compare(base, head):
    """(differences, counts of records only one build sends or holds)."""
    diffs, only = [], defaultdict(int)
    for key in sorted(base.keys() | head.keys(), key=str):
        b, h = base.get(key), head.get(key)
        b_out = b is not None and b["result"] not in NOT_OUT
        h_out = h is not None and h["result"] not in NOT_OUT
        if b_out and h_out:
            if b != h:
                diffs.append((key, b, h))
        elif b_out or h_out:
            only["only on main" if b_out else "only on this PR"] += 1
    return diffs, only


def adapters(base=None):
    """Adapters with fixtures in this tree, or in commit `base`: main's build knows only those."""
    if base is None:
        return sorted(os.path.basename(os.path.dirname(d)) for d in glob.glob("fixtures/adapters/*/in"))
    tree = git("ls-tree", "-d", "--name-only", f"{base}:fixtures/adapters").split()
    return [a for a in adapters() if a in tree]


def run_all(bindir, adapters):
    out = {}
    for name, binary, args in runs(adapters):
        p = subprocess.run([os.path.join(bindir, binary), *args], capture_output=True, text=True)
        if p.returncode != 0:
            sys.exit(f"{name}: {binary} exited {p.returncode}: {p.stderr.strip()}")
        out[name] = facts(p.stdout)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base-bin", required=True, help="binaries built from the PR's base")
    ap.add_argument("--head-bin", required=True, help="binaries built from the PR")
    ap.add_argument("--base", required=True, help="base commit, to see which files the PR changes")
    args = ap.parse_args()

    base, head = run_all(args.base_bin, adapters(args.base)), run_all(args.head_bin, adapters())
    lines, total, compared = [], 0, 0
    for name in head:
        diffs, only = compare(base.get(name, {}), head[name])
        compared += sum(1 for f in head[name].values() if f["result"] not in NOT_OUT)
        total += len(diffs)
        for (inp, n), b, h in diffs:
            lines.append(f"- `{name}` {inp} record {n}:\n  - main: `{json.dumps(b)}`\n  - PR: `{json.dumps(h)}`")
        for what, k in only.items():
            lines.append(f"- `{name}`: {k} record(s) sent or held {what}, not compared")
    logic = sorted(p for p in changed_paths(args.base) if re.search(MARKINGS, p))

    report = [f"## Markings unchanged\n\n{len(head)} runs, {compared} records sent or held, {total} differ from main."]
    report += lines
    if total and logic:
        report.append("\nThe PR changes marking logic, a hard stop: read the differences above before merging.\n")
        report += [f"- {p}" for p in logic]
    elif total:
        report.append("\nNo marking-logic file changed, so these differences are unexplained: fix the code.")
    text = "\n".join(report)
    print(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text + "\n")
    sys.exit(1 if total and not logic else 0)


if __name__ == "__main__":
    main()
