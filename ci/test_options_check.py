"""Tests for ci/options_check.py, on hand-written programs and changelogs.

Run from the repository root: python3 -m unittest ci/test_options_check.py
"""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import options_check  # noqa: E402

RELEASED = "# Changelog\n\n## v0.1.0\n\n- `pidgin-x --old --listen`, long out.\n"
OLD = 'const USAGE: &str = "usage: pidgin-x --in <file> [--geoid egm96] <file>...";\nlet n = ["--in", "--geoid"];'


def program(usage, *named):
    return f'const USAGE: &str = "usage: pidgin-x {usage}";\nlet n = {list(named)};'.replace("'", '"')


def notes(*lines):
    return RELEASED.replace("## v0.1.0", "\n".join(["## Unreleased", "", *lines, "", "## v0.1.0"]))


def missing(source, changelog, base=OLD, base_changelog=RELEASED):
    found = options_check.missing({"pidgin-x": base}, {"pidgin-x": source}, base_changelog, changelog)
    return [m.split(",")[0] for m in found]


class OptionsCheck(unittest.TestCase):
    def test_a_new_option_needs_a_line_naming_the_program_and_the_option(self):
        new = program("--in <file> [--geoid egm96] [--listen udp:<host:port>] <file>...")
        problem = ["pidgin-x --listen is new or changed"]
        self.assertEqual(missing(new, notes("- `pidgin-x --listen` reads a live feed.")), [])
        for lines in [[], ["- `--listen` reads a live feed."], ["- `pidgin-x` reads a live feed."],
                      ["- `pidgin-x-2 --listen`."], ["- `pidgin-x --listen-all`."],
                      ["- `pidgin-x` is faster.", "- `pidgin-y --listen`."]]:
            self.assertEqual(missing(new, notes(*lines)), problem, lines)

    def test_a_line_under_a_released_version_or_already_there_does_not_count(self):
        new = program("--in <file> [--geoid egm96] [--listen (udp:<port> | serial:<port>)] <file>...")
        line = "- `pidgin-x --listen` reads a live feed."
        self.assertEqual(missing(new, RELEASED + line), ["pidgin-x --listen is new or changed"])
        self.assertEqual(missing(new, notes(line), base_changelog=notes(line)), ["pidgin-x --listen is new or changed"])
        self.assertEqual(missing(new, notes(line + " Serial too."), base_changelog=notes(line)), [])

    def test_a_release_pr_that_names_the_version_still_counts_its_new_lines(self):
        new = program("--in <file> [--geoid egm96] [--listen <port>] <file>...")
        self.assertEqual(missing(new, notes("- `pidgin-x --listen`.").replace("Unreleased", "v0.2.0")), [])

    def test_a_removed_option_and_a_changed_value_or_need_are_changes(self):
        for usage, problem in [
            ("--in <file> <file>...", "pidgin-x --geoid is gone"),
            ("--in <file> [--geoid egm96|egm2008] <file>...", "pidgin-x --geoid is new or changed"),
            ("--in <file> --geoid egm96 <file>...", "pidgin-x --geoid is new or changed"),
        ]:
            self.assertEqual(missing(program(usage), RELEASED), [problem], usage)

    def test_every_option_in_a_group_is_optional(self):
        group = program("[--send <host:port> --key <pem>] <file>...")
        out = program("[--send <host:port>] --key <pem> <file>...")
        self.assertEqual(missing(out, RELEASED, base=group), ["pidgin-x --key is new or changed"])

        either = program("(<file>... | --listen (udp:<port> | serial:<port>))")
        only = program("<file>... --listen (udp:<port> | serial:<port>)")
        self.assertEqual(missing(only, RELEASED, base=either), ["pidgin-x --listen is new or changed"])

    def test_a_usage_change_no_single_option_shows_needs_the_program_named(self):
        for usage in ["--in <file> [--geoid egm96]", "--in <file> (--geoid egm96) <file>..."]:
            self.assertEqual(missing(program(usage), RELEASED), ["pidgin-x is new or changed"], usage)
        self.assertEqual(missing(program("--in <file> [--geoid egm96]"), notes("- `pidgin-x` takes no files.")), [])

    def test_removing_an_option_by_deleting_its_line_still_needs_a_line(self):
        self.assertEqual(missing(program("--in <file> <file>..."), RELEASED, base_changelog=notes("- `pidgin-x --geoid`.")),
                         ["pidgin-x --geoid is gone"])

    def test_the_same_options_need_no_line(self):
        moved = "// moved\n" + OLD.replace("--in <file> ", "--in <file>\n    ") + '\n#[cfg(test)]\nlet t = "--bogus";'
        self.assertEqual(missing(moved, RELEASED), [])

    def test_a_program_added_or_removed_needs_only_its_name(self):
        for base, head, what in [({}, {"pidgin-x": OLD}, "is new or changed"), ({"pidgin-x": OLD}, {}, "is gone")]:
            self.assertEqual(len(options_check.missing(base, head, RELEASED, RELEASED)), 1, what)
            self.assertEqual(options_check.missing(base, head, RELEASED, notes("- `pidgin-x`.")), [], what)

    def test_an_option_only_the_code_or_only_the_usage_text_names_is_found(self):
        hidden = program("--in <file>", "--in", "--fov")
        self.assertEqual(options_check.mismatched({"pidgin-x": hidden}),
                         ["pidgin-x takes --fov, but its usage text does not list it"])
        stale = program("--in <file> [--fov <degrees>]", "--in")
        self.assertEqual(options_check.mismatched({"pidgin-x": stale}),
                         ["pidgin-x's usage text lists --fov, but its code does not take it"])
        self.assertIn("pidgin-x --fov is new or changed", missing(hidden, RELEASED))

    def test_every_program_here_has_a_usage_text_that_is_read(self):
        found = options_check.programs("HEAD")
        self.assertIn("pidgin-tak", found)
        for name, source in found.items():
            self.assertIn("--registry", options_check.options(source)[0], name)


if __name__ == "__main__":
    unittest.main()
