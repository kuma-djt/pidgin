"""Tests for ci/pr_gate.py, on hand-written diffs, comments and check runs.

Run from the repository root: python3 -m unittest ci/test_pr_gate.py
"""

import sys
import unittest

sys.path.insert(0, "ci")
import pr_gate  # noqa: E402


def diff(path, *lines, old=None):
    """A file's diff as git diff --no-renames writes it."""
    name = path or old
    old = "/dev/null" if old is None else f"a/{old}"
    new = "/dev/null" if path is None else f"b/{path}"
    header = [f"diff --git a/{name} b/{name}", f"--- {old}", f"+++ {new}"]
    return "\n".join(header + (["@@ -1 +1 @@", *lines] if lines else [])) + "\n"


def comment(body, login=pr_gate.CODEX, kind="Bot"):
    return {"body": body, "user": {"login": login, "type": kind}}


HEAD = "deec709ec94d5f4e2868a75f2cc6ce671f23846b"


def state(status, sha=HEAD):
    return f'<!-- codex-review-state:v1 {{"code_review":{{"commit_sha":"{sha}","status":"{status}"}}}} -->'


def run(id, name, conclusion, status="completed"):
    return {"id": id, "name": name, "conclusion": conclusion, "status": status}


class HardStops(unittest.TestCase):
    def test_each_hard_stop_is_found(self):
        cases = {
            diff("ci/deps.allow", "+serde"): "a dependency: ci/deps.allow",
            diff("tak/Cargo.toml", "+ring = 1"): "a dependency: tak/Cargo.toml",
            diff("spec/v0/envelope.schema.json", "+{}"): "the spec: spec/v0/envelope.schema.json",
            diff("docs/standing-rules.md", "+24b."): "a standing rule or rule exception: docs/standing-rules.md",
            diff("core/pidgin-core/src/release.rs", "+x"): "markings code: core/pidgin-core/src/release.rs",
            diff("adapters/src/tak.rs", "-let marking = m;"): "markings code: adapters/src/tak.rs",
            diff("core/pidgin-core/src/envelope.rs", '+pub const SPEC_VERSION: &str = "0.3.0";'): (
                "the spec version: core/pidgin-core/src/envelope.rs"
            ),
            diff("adapters/src/ais.rs", "+dbg!(x); // gate: allow debugging"): (
                "a `gate: allow` exception: adapters/src/ais.rs"
            ),
            diff(".github/workflows/ci.yml", "+  pip install foo==1"): "a CI dependency: .github/workflows/ci.yml",
            diff(".github/workflows/pr-gate.yml", "+x"): "the gate itself: .github/workflows/pr-gate.yml",
        }
        for text, stop in cases.items():
            self.assertEqual(pr_gate.hard_stops(text), [stop], text)

    def test_a_deleted_file_is_still_a_hard_stop(self):
        self.assertEqual(pr_gate.hard_stops(diff(None, "-x", old="spec/v0/quarantine.md")), ["the spec: spec/v0/quarantine.md"])

    def test_a_file_with_no_changed_lines_is_still_a_hard_stop(self):
        self.assertEqual(pr_gate.hard_stops(diff("spec/v0/empty.json")), ["the spec: spec/v0/empty.json"])

    def test_an_ordinary_change_has_none(self):
        text = diff("adapters/src/ais.rs", "+let speed = 1;") + diff("docs/pr-gate.md", "+gate: allow, marking")
        self.assertEqual(pr_gate.hard_stops(text), [])

    def test_removing_a_gate_allow_is_not_a_hard_stop(self):
        self.assertEqual(pr_gate.hard_stops(diff("adapters/src/ais.rs", "-x(); // gate: allow old")), [])


class Codex(unittest.TestCase):
    def test_status_comes_from_codex_s_latest_summary(self):
        comments = [comment(state("completed")), comment("thanks"), comment(state("in_progress"))]
        self.assertEqual(pr_gate.codex_status(comments, HEAD), "in_progress")
        self.assertEqual(pr_gate.codex_status(comments[:2], HEAD), "completed")

    def test_no_summary_is_none(self):
        self.assertIsNone(pr_gate.codex_status([comment("hello")], HEAD))

    def test_a_review_of_an_older_commit_does_not_count(self):
        self.assertIsNone(pr_gate.codex_status([comment(state("completed", sha="075f4e8"))], HEAD))

    def test_a_copied_state_block_does_not_count(self):
        self.assertIsNone(pr_gate.codex_status([comment(state("completed"), login="someone", kind="User")], HEAD))
        self.assertIsNone(pr_gate.codex_status([comment(state("completed"), kind="User")], HEAD))


class RedChecks(unittest.TestCase):
    def test_only_the_newest_run_of_each_check_counts(self):
        runs = [run(1, "pr gate", "failure"), run(2, "pr gate", "success"), run(3, "tak", "success")]
        self.assertEqual(pr_gate.red_checks(runs), [])

    def test_a_newer_red_or_running_run_is_reported(self):
        runs = [run(1, "pr gate", "success"), run(2, "pr gate", "failure"), run(3, "tak", None, "in_progress")]
        self.assertEqual(pr_gate.red_checks(runs), ["pr gate: failure", "tak: in_progress"])

    def test_skipped_and_neutral_are_green(self):
        self.assertEqual(pr_gate.red_checks([run(1, "a", "skipped"), run(2, "b", "neutral")]), [])


class Hygiene(unittest.TestCase):
    def test_an_added_shortcut_fails_and_a_removed_one_does_not(self):
        self.assertEqual(len(pr_gate.check_hygiene(diff("core/x.rs", "+dbg!(y);"))), 1)
        self.assertEqual(pr_gate.check_hygiene(diff("core/x.rs", "-dbg!(y);")), [])


if __name__ == "__main__":
    unittest.main()
