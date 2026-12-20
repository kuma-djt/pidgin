"""PR gate: the checks every pull request must pass before it can merge.

Each check here exists because a review once missed what it catches. docs/pr-gate.md lists
the misses and the check that now holds each one.

  claims   Every bullet under "## Claims" in the PR body names an anchor (a test function,
           a CI job or a committed file) that exists in this tree.
  threads  No review thread on the PR is unresolved, bot findings included.
  codex    Codex's review of the PR has finished. The job waits for it.
  hygiene  Lines the PR adds hold no shortcut the reviewer would have to catch by eye.

It also lists the PR's hard stops: changes that always wait for a maintainer to merge by
hand, however green the checks are. Hard stops never fail the gate.

Usage (from the repository root):
  python3 ci/pr_gate.py                     # in CI: reads the PR from GITHUB_EVENT_PATH
  python3 ci/pr_gate.py --body FILE --base REF   # locally: skips threads and codex
  python3 ci/pr_gate.py --ready N           # is PR N ready to merge, as GitHub shows it now?
  python3 ci/pr_gate.py --ready N --update  # the same, first merging main into PR N if it is behind
--ready exits 0 when PR N can merge with no hard stop, 2 when it can merge but has hard
stops (a maintainer merges it), 1 when it cannot merge yet.
Standard library and the gh CLI only; CI-only, like ci/check_schemas.py. Exit 1 on any failure.
"""

import argparse
import glob
import json
import os
import re
import subprocess
import sys
import time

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
GATE_FILES = {"ci/pr_gate.py", "ci/test_pr_gate.py", "docs/pr-gate.md"}

# Files that hold marking logic: admit's marking checks, the registry, the release engine, the
# ST 0102 table reader, and the tests and fixtures that pin them. Every other change is held to
# "markings unchanged" (ci/markings_check.py): the same marking on every output record as main.
MARKINGS = (
    r"^core/pidgin-core/src/(envelope|registry|release)\.rs$|^adapters/src/st0102\.rs$"
    r"|^core/pidgin-core/tests/release\.rs$|^adapters/tests/st0102\.rs$"
    r"|^fixtures/conformance/.*marking|^ci/markings/"
)
# Hard stops: a PR touching any of these waits for a maintainer, never for auto-merge.
HARD_STOP_PATHS = {
    r"^ci/deps\.allow$|(^|/)Cargo\.toml$": "a dependency",
    r"^spec/": "the spec",
    r"^docs/standing-rules\.md$": "a standing rule or rule exception",
    MARKINGS: "markings code",
    r"^ci/(pr_gate|markings_check)\.py$|^\.github/workflows/pr-gate\.yml$": "the gate itself",
}
# (pattern in a changed line, paths it applies to, added "+" or also removed "-", what it means)
HARD_STOP_LINES = [
    (r"gate: allow", r"", "+", "a `gate: allow` exception"),
    (r"\bSPEC_VERSION\b", r"", "+-", "the spec version"),
    # A package can join an install on a continuation line, so a pinned package spec counts too.
    (r"pip install|apt-get install|\"[\w.\[\]-]+ ?(==|@ )", r"^\.github/workflows/", "+", "a CI dependency"),
]

CODEX = "chatgpt-codex-connector[bot]"
CODEX_STATE = re.compile(r"<!-- codex-review-state:v1 (\{.*?\}) -->")
CODEX_WAIT_SECONDS = 30 * 60
GREEN = {"success", "skipped", "neutral"}


def gh(*args):
    out = subprocess.run(["gh", "api", *args], capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def gh_pages(path, key=None):
    """Every item of a paginated REST list (gh's --paginate can stop after one page)."""
    items, page = [], 1
    while True:
        data = gh(f"{path}{'&' if '?' in path else '?'}per_page=100&page={page}")
        batch = data[key] if key else data
        items += batch
        if len(batch) < 100:
            return items
        page += 1


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout


def changed_paths(base, head="HEAD"):
    """Every path the change touches, by name from git: empty files and any file name count."""
    return set(filter(None, git("diff", "--name-only", "-z", "--no-renames", f"{base}...{head}").split("\0")))


def changed_lines(paths, base, head="HEAD"):
    """(path, '+' or '-', text) for every added or removed line.

    Each file is diffed on its own, so the path never comes from a diff header, which git
    quotes for unusual names.
    """
    lines = []
    for path in sorted(paths):
        in_hunk = False
        for line in git("diff", "-U0", "--no-renames", f"{base}...{head}", "--", path).splitlines():
            if line.startswith("@@"):
                in_hunk = True
            elif in_hunk and line[:1] in "+-":
                lines.append((path, line[0], line[1:]))
    return lines


def claims_section(body):
    m = re.search(r"^##\s+Claims\s*$(.*?)(?=^##\s|\Z)", body, re.M | re.S)
    if not m:
        return None
    return [line.strip()[2:] for line in m.group(1).splitlines() if line.strip().startswith(("- ", "* "))]


def known_anchors():
    """Test and function names in Rust and gate code, CI job ids and job names, and tracked files."""
    names = set(git("ls-files").splitlines())
    code = [n for n in names if n.endswith(".rs")]
    for path in code + glob.glob("ci/*.py"):
        with open(path, encoding="utf-8") as f:
            names.update(re.findall(r"\b(?:fn|def)\s+([A-Za-z0-9_]+)", f.read()))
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


def check_threads(repo, number):
    owner, name = repo.split("/")
    query = """query($o:String!,$n:String!,$p:Int!,$after:String){repository(owner:$o,name:$n){
      pullRequest(number:$p){reviewThreads(first:100,after:$after){pageInfo{hasNextPage endCursor}
      nodes{isResolved path comments(first:1){nodes{author{login} body}}}}}}}"""
    threads, after = [], None
    while True:
        args = ["graphql", "-f", f"query={query}", "-f", f"o={owner}", "-f", f"n={name}", "-F", f"p={number}"]
        if after:
            args += ["-f", f"after={after}"]
        page = gh(*args)["data"]["repository"]["pullRequest"]["reviewThreads"]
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


def same_change(a, b, base):
    """Whether commits a and b make the same change to `base`'s history: true for a branch only
    brought up to date with main since a, false when either commit is missing or changes nothing
    (a commit already in main makes no change, so it cannot vouch for one that does). White space
    counts: it can change what a string holds."""
    def patch_id(commit):
        diff = git("diff", git("merge-base", base, commit).strip(), commit)
        out = subprocess.run(["git", "patch-id", "--verbatim"], input=diff, capture_output=True, text=True).stdout
        return out.split()[:1]

    try:
        change = patch_id(a)
        return bool(change) and change == patch_id(b)
    except subprocess.CalledProcessError:
        return False


def codex_status(comments, head, base):
    """Status of Codex's review of commit `head`, from the state block in its summary comment.

    A review of an earlier commit counts when the PR makes the same change at both, as after
    merging main into the branch; otherwise None, as when Codex has posted no summary. Codex
    reviews the commit a PR opens with, and a later push needs "@codex review". Only Codex's
    own comment counts, so a pasted copy of the block cannot pass for it.
    """
    for c in reversed(comments):
        m = CODEX_STATE.search(c["body"] or "")
        if c["user"]["login"] == CODEX and c["user"]["type"] == "Bot" and m:
            review = json.loads(m.group(1))["code_review"]
            reviewed = review["commit_sha"]
            return review["status"] if reviewed == head or same_change(reviewed, head, base) else None
    return None


def check_codex(repo, number, head, base, wait):
    deadline = time.monotonic() + wait
    while True:
        status = codex_status(gh_pages(f"repos/{repo}/issues/{number}/comments"), head, base)
        if status == "completed":
            return []
        if time.monotonic() >= deadline:
            if status is None:
                return [f'Codex has not reviewed {head[:7]}. Comment "@codex review" on the PR.']
            return [f"Codex's review of {head[:7]} has not finished (status {status!r})."]
        time.sleep(30)


def check_hygiene(lines):
    errors = []
    for path, sign, text in lines:
        if sign == "+" and path not in GATE_FILES and "gate: allow" not in text:
            for pattern, what in SHORTCUTS.items():
                if re.search(pattern, text):
                    errors.append(f"{path} adds {what}: {text.strip()}")
    return errors


def hard_stops(paths, lines):
    """What in this change needs a maintainer's merge, as sorted 'what: path' lines."""
    stops = set()
    for path in paths:
        for pattern, what in HARD_STOP_PATHS.items():
            if re.search(pattern, path):
                stops.add(f"{what}: {path}")
    for path, sign, text in lines:
        if path in GATE_FILES:
            continue
        for pattern, where, signs, what in HARD_STOP_LINES:
            if sign in signs and re.search(where, path) and re.search(pattern, text):
                stops.add(f"{what}: {path}")
    return sorted(stops)


def red_checks(check_runs):
    """Checks whose newest run is not green. An older red run of a check doesn't count."""
    newest = {}
    for run in check_runs:
        if run["name"] not in newest or run["id"] > newest[run["name"]]["id"]:
            newest[run["name"]] = run
    return sorted(
        f"{name}: {run['conclusion'] or run['status']}"
        for name, run in newest.items()
        if run["conclusion"] not in GREEN
    )


def ready(repo, number, update):
    """Whether PR `number` can merge now, read from GitHub, not from local results.

    With `update`, a PR behind main is brought up to date by merging main into it, and the
    checks rerun on the result. Codex's review carries over when the PR's change is the same.
    """
    pr = gh(f"repos/{repo}/pulls/{number}")
    head, base = pr["head"]["sha"], pr["base"]["sha"]
    git("fetch", "-q", "origin", base, f"pull/{number}/head")
    errors = []
    if pr["state"] != "open":
        errors.append(f"PR is {pr['state']}.")
    if pr["mergeable_state"] == "behind" and update:
        gh("-X", "PUT", f"repos/{repo}/pulls/{number}/update-branch", "-f", f"expected_head_sha={head}")
        errors.append("PR was behind main; merged main into it. Run again once its checks finish.")
    elif pr["mergeable_state"] != "clean":
        errors.append(f"GitHub shows mergeable_state {pr['mergeable_state']!r}, not 'clean'.")
    runs = gh_pages(f"repos/{repo}/commits/{head}/check-runs", "check_runs")
    if not runs:
        errors.append(f"no checks have run on {head[:7]}.")
    errors += [f"check not green on {head[:7]}: {r}" for r in red_checks(runs)]
    if codex_status(gh_pages(f"repos/{repo}/issues/{number}/comments"), head, base) != "completed":
        errors.append(f"Codex's review of {head[:7]} has not finished.")

    paths = changed_paths(base, head)
    stops = hard_stops(paths, changed_lines(paths, base, head))
    for e in errors:
        print(f"  - {e}")
    for s in stops:
        print(f"  hard stop: {s}")
    if errors:
        print(f"PR {number}: not ready.")
        return 1
    if stops:
        print(f"PR {number}: ready, and waits for a maintainer to merge it (hard stops above).")
        return 2
    print(f"PR {number}: ready, no hard stops.")
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--body", help="file holding the PR body (local runs)")
    ap.add_argument("--base", help="base ref to diff against (local runs)")
    ap.add_argument("--ready", type=int, metavar="N", help="is PR N ready to merge on GitHub now?")
    ap.add_argument("--update", action="store_true", help="with --ready: merge main into PR N if it is behind")
    ap.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "kuma-djt/pidgin"))
    args = ap.parse_args()
    if args.ready:
        sys.exit(ready(args.repo, args.ready, args.update))

    failures = {}
    if args.body:
        with open(args.body, encoding="utf-8") as f:
            body = f.read()
        base = args.base or "origin/main"
        print("threads, codex: skipped (local run)")
    else:
        with open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8") as f:
            pr = json.load(f)["pull_request"]
        body = pr["body"] or ""
        base = pr["base"]["sha"]
        # Codex first: the wait can be long, and threads are read after it, when they are current.
        failures["codex"] = check_codex(args.repo, pr["number"], pr["head"]["sha"], base, CODEX_WAIT_SECONDS)
        failures["threads"] = check_threads(args.repo, pr["number"])
    paths = changed_paths(base)
    lines = changed_lines(paths, base)
    failures["claims"] = check_claims(body)
    failures["hygiene"] = check_hygiene(lines)

    for check, errors in failures.items():
        print(f"{check}: {'ok' if not errors else f'{len(errors)} failing'}")
        for e in errors:
            print(f"  - {e}")
    stops = hard_stops(paths, lines)
    print(f"hard stops: {len(stops) or 'none'} (never fail the gate; a maintainer merges)")
    for s in stops:
        print(f"  - {s}")
    sys.exit(1 if any(failures.values()) else 0)


if __name__ == "__main__":
    main()
