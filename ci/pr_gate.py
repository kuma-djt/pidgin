"""PR gate: the checks every pull request must pass before it can merge.

Each check here exists because a review once missed what it catches. docs/pr-gate.md lists
the misses and the check that now holds each one.

  claims   Every bullet under "## Claims" in the PR body names an anchor (a test function,
           a CI job or a committed file) that exists in this tree.
  threads  No review thread on the PR is unresolved, bot findings included.
  hygiene  Lines the PR adds hold no shortcut the reviewer would have to catch by eye.

Usage (from the repository root):
  python3 ci/pr_gate.py                     # in CI: reads the PR from GITHUB_EVENT_PATH
  python3 ci/pr_gate.py --body FILE --base REF   # locally: skips threads, needs no token
Standard library only; CI-only, like ci/check_schemas.py. Exit 1 on any failure.
"""

import argparse
import glob
import json
import os
import re
import subprocess
import sys
import urllib.request

ANCHOR = re.compile(r"[Aa]nchors?:\s*((?:`[^`]+`[\s,]*(?:and\s+)?)+)")
NAME = re.compile(r"`([^`]+)`")

# Shortcuts a reviewer would otherwise have to spot by eye. A line may keep one only with
# "gate: allow <reason>" on it, so the exception is in the diff for review.
SHORTCUTS = {
    r"\btodo!\(|\bunimplemented!\(": "unfinished code",
    r"\bdbg!\(": "debug output",
    r"#!?\[allow\(": "a silenced lint",
    r"\b(TODO|FIXME|XXX)\b": "a deferred fix",
    r"proptest_config|with_cases": "a fuzz case count that overrides CI's",
}
HYGIENE_SKIPS = {"ci/pr_gate.py", "docs/pr-gate.md"}


def claims_section(body):
    m = re.search(r"^##\s+Claims\s*$(.*?)(?=^##\s|\Z)", body, re.M | re.S)
    if not m:
        return None
    return [line.strip()[2:] for line in m.group(1).splitlines() if line.strip().startswith(("- ", "* "))]


def known_anchors():
    """Test and function names in Rust code, CI job ids and job names, and tracked files."""
    tracked = subprocess.run(["git", "ls-files"], capture_output=True, text=True, check=True).stdout
    names = set(tracked.splitlines())
    for path in glob.glob("core/**/*.rs", recursive=True) + glob.glob("adapters/**/*.rs", recursive=True):
        with open(path, encoding="utf-8") as f:
            names.update(re.findall(r"\bfn\s+([A-Za-z0-9_]+)", f.read()))
    for path in glob.glob(".github/workflows/*.yml"):
        with open(path, encoding="utf-8") as f:
            text = f.read()
        names.update(re.findall(r"^  ([A-Za-z0-9_-]+):\s*$", text, re.M))
        names.update(n.strip().strip("\"'") for n in re.findall(r"^    name:\s*(.+)$", text, re.M))
    return names


def check_claims(body):
    bullets = claims_section(body)
    if bullets is None:
        return ['PR body has no "## Claims" section. List each claim with "Anchor: `check`".']
    if not bullets:
        return ['"## Claims" has no bullets.']
    known = known_anchors()
    errors = []
    for claim in bullets:
        m = ANCHOR.search(claim)
        if not m:
            errors.append(f"claim names no anchor: {claim}")
            continue
        for name in NAME.findall(m.group(1)):
            if name not in known:
                errors.append(f"anchor `{name}` is not a test, CI job or file in this tree: {claim}")
    return errors


def check_threads(repo, number, token):
    owner, name = repo.split("/")
    query = """query($o:String!,$n:String!,$p:Int!,$after:String){repository(owner:$o,name:$n){
      pullRequest(number:$p){reviewThreads(first:100,after:$after){pageInfo{hasNextPage endCursor}
      nodes{isResolved path comments(first:1){nodes{author{login} body}}}}}}}"""
    threads, after = [], None
    while True:
        variables = {"o": owner, "n": name, "p": number, "after": after}
        req = urllib.request.Request(
            "https://api.github.com/graphql",
            data=json.dumps({"query": query, "variables": variables}).encode(),
            headers={"Authorization": f"bearer {token}", "Content-Type": "application/json"},
        )
        with urllib.request.urlopen(req) as resp:
            data = json.load(resp)
        if "errors" in data:
            return [f"could not read review threads: {data['errors']}"]
        page = data["data"]["repository"]["pullRequest"]["reviewThreads"]
        threads += page["nodes"]
        if not page["pageInfo"]["hasNextPage"]:
            break
        after = page["pageInfo"]["endCursor"]
    errors = []
    for t in threads:
        if not t["isResolved"]:
            first = t["comments"]["nodes"][0]
            who = (first["author"] or {}).get("login", "?")
            summary = first["body"].strip().splitlines()[0][:100]
            errors.append(f"unresolved review thread by {who} on {t['path']}: {summary}")
    return errors


def check_hygiene(base):
    diff = subprocess.run(
        ["git", "diff", "-U0", f"{base}...HEAD"], capture_output=True, text=True, check=True
    ).stdout
    errors, path = [], None
    for line in diff.splitlines():
        if line.startswith("+++ "):
            path = line[6:] if line.startswith("+++ b/") else None
        elif line.startswith("+") and path and path not in HYGIENE_SKIPS and "gate: allow" not in line:
            for pattern, what in SHORTCUTS.items():
                if re.search(pattern, line):
                    errors.append(f"{path} adds {what}: {line[1:].strip()}")
    return errors


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--body", help="file holding the PR body (local runs)")
    ap.add_argument("--base", help="base ref to diff against (local runs)")
    args = ap.parse_args()

    failures = {}
    if args.body:
        with open(args.body, encoding="utf-8") as f:
            body = f.read()
        base = args.base or "origin/main"
        print("threads: skipped (local run)")
    else:
        with open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8") as f:
            pr = json.load(f)["pull_request"]
        body = pr["body"] or ""
        base = pr["base"]["sha"]
        failures["threads"] = check_threads(
            os.environ["GITHUB_REPOSITORY"], pr["number"], os.environ["GITHUB_TOKEN"]
        )
    failures["claims"] = check_claims(body)
    failures["hygiene"] = check_hygiene(base)

    for check, errors in failures.items():
        print(f"{check}: {'ok' if not errors else f'{len(errors)} failing'}")
        for e in errors:
            print(f"  - {e}")
    sys.exit(1 if any(failures.values()) else 0)


if __name__ == "__main__":
    main()
