"""Tests for ci/pr_gate.py, on hand-written diffs, comments and check runs.

Run from the repository root: python3 -m unittest ci/test_pr_gate.py
"""

import os
import re
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pr_gate  # noqa: E402


def stops(path, *lines):
    """Hard stops for one changed file, its lines given as '+added' or '-removed'."""
    return pr_gate.hard_stops({path}, [(path, line[0], line[1:]) for line in lines])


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
            ("ci/deps.allow", "+serde"): "a dependency: ci/deps.allow",
            ("tak/Cargo.toml", "+ring = 1"): "a dependency: tak/Cargo.toml",
            ("spec/v0/envelope.schema.json", "+{}"): "the spec: spec/v0/envelope.schema.json",
            ("docs/standing-rules.md", "+24b."): "a standing rule or rule exception: docs/standing-rules.md",
            ("core/pidgin-core/src/release.rs", "+x"): "markings code: core/pidgin-core/src/release.rs",
            ("adapters/src/st0102.rs", "+x"): "markings code: adapters/src/st0102.rs",
            ("fixtures/conformance/malformed/marking-unknown.json", "+x"): (
                "markings code: fixtures/conformance/malformed/marking-unknown.json"
            ),
            ("ci/markings/context.st0102.json", "+x"): "markings code: ci/markings/context.st0102.json",
            ("core/pidgin-core/src/lib.rs", "+pub use envelope::SPEC_VERSION;"): (
                "the spec version: core/pidgin-core/src/lib.rs"
            ),
            ("adapters/src/ais.rs", "+dbg!(x); // gate: allow debugging"): (
                "a `gate: allow` exception: adapters/src/ais.rs"
            ),
            (".github/workflows/ci.yml", "+  pip install foo==1"): "a CI dependency: .github/workflows/ci.yml",
            (".github/workflows/pr-gate.yml", "+x"): "the gate itself: .github/workflows/pr-gate.yml",
            ("ci/markings_check.py", "+x"): "the gate itself: ci/markings_check.py",
        }
        for (path, line), stop in cases.items():
            self.assertEqual(stops(path, line), [stop], path)

    def test_a_ci_package_on_a_continuation_line_is_a_hard_stop(self):
        for line in ['+    "klvdata @ git+https://github.com/paretech/klvdata@79028b4a"', '+    "pyais==3.3.1" \\',
                     "+  run: sudo apt-get install -y geographiclib-tools"]:
            self.assertEqual(stops(".github/workflows/ci.yml", line), ["a CI dependency: .github/workflows/ci.yml"], line)
        self.assertEqual(stops(".github/workflows/ci.yml", '+  python-version: "3.13"'), [])

    def test_a_deleted_file_is_still_a_hard_stop(self):
        self.assertEqual(stops("spec/v0/quarantine.md", "-x"), ["the spec: spec/v0/quarantine.md"])

    def test_a_file_with_no_changed_lines_is_still_a_hard_stop(self):
        self.assertEqual(stops("spec/v0/empty.json"), ["the spec: spec/v0/empty.json"])

    def test_an_ordinary_change_has_none(self):
        lines = [("adapters/src/ais.rs", "+", "let speed = 1;"), ("docs/pr-gate.md", "+", "gate: allow, marking")]
        self.assertEqual(pr_gate.hard_stops({"adapters/src/ais.rs", "docs/pr-gate.md"}, lines), [])

    def test_a_line_next_to_a_marking_is_not_a_hard_stop(self):
        # PR 14 added a field beside `marking` in two struct literals; "markings unchanged" checks that.
        self.assertEqual(stops("adapters/src/tak.rs", "-let marking = m;", "+marking: m, time: t,"), [])

    def test_removing_a_gate_allow_is_not_a_hard_stop(self):
        self.assertEqual(stops("adapters/src/ais.rs", "-x(); // gate: allow old"), [])


class Codex(unittest.TestCase):
    def test_status_comes_from_codex_s_latest_summary(self):
        comments = [comment(state("completed")), comment("thanks"), comment(state("in_progress"))]
        self.assertEqual(pr_gate.codex_status(comments, HEAD, "main"), "in_progress")
        self.assertEqual(pr_gate.codex_status(comments[:2], HEAD, "main"), "completed")

    def test_no_summary_is_none(self):
        self.assertIsNone(pr_gate.codex_status([comment("hello")], HEAD, "main"))

    def test_a_review_of_an_older_commit_does_not_count(self):
        self.assertIsNone(pr_gate.codex_status([comment(state("completed", sha="075f4e8"))], HEAD, "main"))

    def test_a_copied_state_block_does_not_count(self):
        self.assertIsNone(pr_gate.codex_status([comment(state("completed"), login="someone", kind="User")], HEAD, "main"))
        self.assertIsNone(pr_gate.codex_status([comment(state("completed"), kind="User")], HEAD, "main"))


class RedChecks(unittest.TestCase):
    def test_only_the_newest_run_of_each_check_counts(self):
        runs = [run(1, "pr gate", "failure"), run(2, "pr gate", "success"), run(3, "tak", "success")]
        self.assertEqual(pr_gate.red_checks(runs), [])

    def test_a_newer_red_or_running_run_is_reported(self):
        runs = [run(1, "pr gate", "success"), run(2, "pr gate", "failure"), run(3, "tak", None, "in_progress")]
        self.assertEqual(pr_gate.red_checks(runs), ["pr gate: failure", "tak: in_progress"])

    def test_skipped_and_neutral_are_green(self):
        self.assertEqual(pr_gate.red_checks([run(1, "a", "skipped"), run(2, "b", "neutral")]), [])


class ReadsGit(unittest.TestCase):
    """The gate's git reads on a real repository."""

    def in_repo(self, work):
        cwd = os.getcwd()
        with tempfile.TemporaryDirectory() as repo:
            os.chdir(repo)
            try:
                pr_gate.git("init", "-q", "-b", "main")
                return work()
            finally:
                os.chdir(cwd)

    def test_a_review_carries_over_a_merge_of_main_but_not_a_new_change(self):
        def commit(path, text, mode="a"):
            with open(path, mode, encoding="utf-8") as f:
                f.write(text)
            pr_gate.git("add", path)
            pr_gate.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", path)
            return pr_gate.git("rev-parse", "HEAD").strip()

        def work():
            commit("main.txt", "1\n")
            pr_gate.git("checkout", "-q", "-b", "pr")
            reviewed = commit("pr.txt", 'x = "a b"\n')
            pr_gate.git("checkout", "-q", "main")
            main = commit("main.txt", "2\n")
            pr_gate.git("checkout", "-q", "pr")
            pr_gate.git("-c", "user.name=t", "-c", "user.email=t@t", "merge", "-q", "--no-edit", "main")
            updated = pr_gate.git("rev-parse", "HEAD").strip()
            spaced = commit("pr.txt", 'x = "ab"\n', "w")
            pushed = commit("pr.txt", "b\n")
            review = [comment(state("completed", sha=reviewed))]
            return [pr_gate.codex_status(review, c, main) for c in (updated, spaced, pushed)]

        # White space counts: inside a string it changes what the program holds (Codex on PR 16).
        self.assertEqual(self.in_repo(work), ["completed", None, None])

    def test_unusual_file_names_keep_their_hard_stops(self):
        def work():
            commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]
            pr_gate.git(*commit)
            os.makedirs(".github/workflows")
            os.makedirs("spec")
            with open(".github/workflows/vérification.yml", "w", encoding="utf-8") as f:
                f.write("run: pip install requests\n")
            open("spec/new schema.json", "w").close()
            pr_gate.git("add", ".")
            pr_gate.git(*commit)
            paths = pr_gate.changed_paths("HEAD~1")
            return pr_gate.hard_stops(paths, pr_gate.changed_lines(paths, "HEAD~1"))

        self.assertEqual(self.in_repo(work), ["a CI dependency: .github/workflows/vérification.yml", "the spec: spec/new schema.json"])


class Hygiene(unittest.TestCase):
    def test_an_added_shortcut_fails_and_a_removed_one_does_not(self):
        self.assertEqual(len(pr_gate.check_hygiene([("core/x.rs", "+", "dbg!(y);")])), 1)
        self.assertEqual(pr_gate.check_hygiene([("core/x.rs", "-", "dbg!(y);")]), [])


if __name__ == "__main__":
    unittest.main()


class Anchors(unittest.TestCase):
    def test_a_test_in_any_crate_is_an_anchor(self):
        # pidgin-tak's tests were not anchors while the gate read only core/ and adapters/.
        known = pr_gate.known_anchors()
        files = subprocess.check_output(["git", "ls-files", "*.rs"], text=True).split()
        self.assertTrue(any(f.startswith("tak/") for f in files))
        for path in files:
            with open(path, encoding="utf-8") as f:
                for name in re.findall(r"\bfn\s+([A-Za-z0-9_]+)", f.read()):
                    self.assertIn(name, known, path)
