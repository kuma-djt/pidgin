"""Tests for Pidgin's gate settings (gate.toml) in the kitchen gate, on hand-written diffs.

The gate's own mechanics (Codex's status, newest-run selection, git reads) are tested in the
kit itself, at the commit ci/kitchen.sh pins. These tests hold what is Pidgin's: its hard stops,
its shortcuts and its anchors.

Run from the repository root, after ci/kitchen.sh fetch: python3 -m unittest ci/test_gate.py
"""

import os
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, ".kitchen", "kitchen"))
sys.path.insert(0, os.path.join(ROOT, "ci"))
import gate  # noqa: E402
import markings_check  # noqa: E402

CONFIG = gate.load(os.path.join(ROOT, "gate.toml"))


def stops(path, *lines):
    """Hard stops for one changed file, its lines given as '+added' or '-removed'."""
    return gate.hard_stops(CONFIG, {path}, [(path, line[0], line[1:]) for line in lines])


class HardStops(unittest.TestCase):
    def test_each_hard_stop_is_found(self):
        cases = {
            ("ci/deps.allow", "+serde"): "a dependency: ci/deps.allow",
            ("ci/requirements.txt", "+pyais==3.3.1"): "a dependency: ci/requirements.txt",
            ("tak/Cargo.toml", "+ring = 1"): "a dependency: tak/Cargo.toml",
            ("spec/v0/envelope.schema.json", "+{}"): "the spec: spec/v0/envelope.schema.json",
            ("docs/standing-rules.md", "+24b."): "a standing rule: docs/standing-rules.md",
            ("docs/intent.md", "+x"): "the intent: docs/intent.md",
            ("gate.toml", "+x"): "the gate settings: gate.toml",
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
            ("ci/kitchen.sh", "+KITCHEN_SHA=abc"): "the gate itself: ci/kitchen.sh",
            ("ci/needs_build.sh", "+x"): "the gate itself: ci/needs_build.sh",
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
        self.assertEqual(gate.hard_stops(CONFIG, {"adapters/src/ais.rs", "docs/pr-gate.md"}, lines), [])

    def test_a_line_next_to_a_marking_is_not_a_hard_stop(self):
        # PR 14 added a field beside `marking` in two struct literals; "markings unchanged" checks that.
        self.assertEqual(stops("adapters/src/tak.rs", "-let marking = m;", "+marking: m, time: t,"), [])

    def test_removing_a_gate_allow_is_not_a_hard_stop(self):
        self.assertEqual(stops("adapters/src/ais.rs", "-x(); // gate: allow old"), [])

    def test_the_markings_check_reads_the_same_marking_files_as_the_hard_stops(self):
        for path in ["core/pidgin-core/src/registry.rs", "ci/markings/x.json", "adapters/tests/st0102.rs"]:
            self.assertTrue(re.search(markings_check.MARKINGS, path), path)
        self.assertFalse(re.search(markings_check.MARKINGS, "adapters/src/tak.rs"))


class NeedsBuild(unittest.TestCase):
    def test_only_text_and_gate_settings_skip_the_builds(self):
        def needs_build(change):
            with tempfile.TemporaryDirectory() as repo:
                def git(*args):
                    subprocess.check_call(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=repo)

                git("init", "-q")
                for path in ["docs/quickstart.md", "gate.toml", "adapters/src/ais.rs"]:
                    os.makedirs(os.path.dirname(os.path.join(repo, path)), exist_ok=True)
                    with open(os.path.join(repo, path), "w") as f:
                        f.write("old")
                git("add", ".")
                git("commit", "-qm", "base")
                for path, text in change.items():
                    if text is None:
                        os.remove(os.path.join(repo, path))
                        continue
                    os.makedirs(os.path.dirname(os.path.join(repo, path)), exist_ok=True)
                    with open(os.path.join(repo, path), "w") as f:
                        f.write(text)
                git("add", ".")
                git("commit", "-qm", "change", "--allow-empty")
                script = os.path.join(ROOT, "ci", "needs_build.sh")
                return subprocess.check_output([script, "HEAD^", "HEAD"], cwd=repo, text=True).strip()

        self.assertEqual(needs_build({"docs/quickstart.md": "new", "gate.toml": "new", "README.md": "new"}), "false")
        for change in [
            {"adapters/src/ais.rs": "new"},
            {"docs/quickstart.md": "new", "adapters/src/ais.rs": "new"},
            {"docs/quickstart.md": None},
            {".github/workflows/ci.yml": "new"},
            {"adapters/fields/ais.md": "new"},
            {"new-kind-of-file": "new"},
            {},
        ]:
            self.assertEqual(needs_build(change), "true", change)


class Hygiene(unittest.TestCase):
    def test_each_shortcut_fails_and_a_removed_one_does_not(self):
        for line in ["dbg!(y);", "todo!()", "#[allow(dead_code)]", "// TODO", "with_cases(10)"]:
            self.assertEqual(len(gate.check_hygiene(CONFIG, [("core/x.rs", "+", line)])), 1, line)
        self.assertEqual(gate.check_hygiene(CONFIG, [("core/x.rs", "-", "dbg!(y);")]), [])


class Anchors(unittest.TestCase):
    def test_a_test_in_any_crate_is_an_anchor(self):
        # pidgin-tak's tests were not anchors while the gate read only core/ and adapters/.
        cwd = os.getcwd()
        os.chdir(ROOT)
        try:
            known = gate.known_anchors()
            files = subprocess.check_output(["git", "ls-files", "*.rs"], text=True).split()
        finally:
            os.chdir(cwd)
        self.assertTrue(any(f.startswith("tak/") for f in files))
        for path in files:
            with open(os.path.join(ROOT, path), encoding="utf-8") as f:
                for name in re.findall(r"\bfn\s+([A-Za-z0-9_]+)", f.read()):
                    self.assertIn(name, known, path)


if __name__ == "__main__":
    unittest.main()
