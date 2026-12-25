"""Changed options are in the changelog: a PR that changes what a program takes says so.

A program is a file directly in a `src/bin/` folder. Its options are those its "usage: ..." text
lists, each with the value it takes and whether it is optional, and any other the code names as
a whole string ("--listen"). For each option the PR adds, removes or changes, a line the PR adds
to the unreleased part of CHANGELOG.md must name both the program and the option; a program added
or removed needs only its own name, and so does any other change to the usage text. The usage text and the code must also
name the same options.

  python3 ci/options_check.py BASE HEAD

Standard library only; CI-only. Exit 1 when a line is missing.
"""

import re
import subprocess
import sys

PROGRAM = re.compile(r"(?:^|/)src/bin/([^/]+)\.rs$")
USAGE = re.compile(r'"usage: ([^"]*)"')
# An option, then its value: one word, or alternatives in parentheses.
OPTION = re.compile(r"(--[a-z][a-z0-9-]*)(?: (\([^()]*\)|[<\w][^\s\])]*))?")
LITERAL = re.compile(r'"(--[a-z][a-z0-9-]*)"')


def usage(source):
    found = USAGE.search(source)
    return " ".join(found[1].split()) if found else ""


def options(source):
    """({option: (optional, value)} from the usage text, the options the code names)."""
    source = source.split("#[cfg(test)]")[0]
    listed = {}
    for m in OPTION.finditer(usage(source)):
        before = m.string[:m.start()]
        # Optional inside any bracket: "[--send <host:port> --key <pem>]", "(<file>... | --listen <port>)".
        listed[m[1]] = (len(re.findall(r"[\[(]", before)) > len(re.findall(r"[\])]", before)), m[2])
    return listed, set(LITERAL.findall(source))


def mismatched(programs):
    """Options only one of a program's code and its usage text names."""
    out = []
    for program, source in sorted(programs.items()):
        listed, named = options(source)
        out += [f"{program} takes {name}, but its usage text does not list it" for name in sorted(named - set(listed))]
        out += [f"{program}'s usage text lists {name}, but its code does not take it" for name in sorted(set(listed) - named)]
    return out


def changes(base, head):
    """[(program, option or None, whether it is gone)] for everything that differs."""
    out = [(p, None, p in base) for p in sorted(base.keys() ^ head.keys())]
    for program in sorted(base.keys() & head.keys()):
        (old, old_named), (new, new_named) = options(base[program]), options(head[program])
        count = len(out)
        for name in sorted(old.keys() | old_named | new.keys() | new_named):
            now = name in new or name in new_named
            if old.get(name) != new.get(name) or (name in old or name in old_named) != now:
                out.append((program, name, not now))
        if len(out) == count and usage(base[program]) != usage(head[program]):
            out.append((program, None, False))
    return out


def unreleased(changelog, base_changelog):
    """The entries above the newest version section that the base already has."""
    released = set(re.findall(r"^## v.*$", base_changelog, re.M))
    entries = set()
    for entry in re.split(r"\n(?=- |#)", changelog):
        if entry.split("\n")[0] in released:
            break
        entries.add(entry.strip())
    return entries


def missing(base, head, base_changelog, changelog):
    """What changed with no changelog line, as messages."""
    lines = unreleased(changelog, base_changelog) - unreleased(base_changelog, base_changelog)
    out = []
    for program, option, gone in changes(base, head):
        words = [w for w in (program, option) if w]
        if not any(all(re.search(rf"(?<![\w-]){re.escape(w)}(?![\w-])", line) for w in words) for line in lines):
            what = "is gone" if gone else "is new or changed"
            out.append(f"{' '.join(words)} {what}, and no new changelog line names {' and '.join(words)}")
    return out


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, encoding="utf-8", check=True).stdout


def programs(commit):
    paths = git("ls-tree", "-r", "--name-only", commit).splitlines()
    return {m[1]: git("show", f"{commit}:{p}") for p in paths if (m := PROGRAM.search(p))}


def main(base, head):
    before, after = programs(base), programs(head)
    problems = missing(before, after, git("show", f"{base}:CHANGELOG.md"), git("show", f"{head}:CHANGELOG.md"))
    if problems:
        problems.append("Add the line to CHANGELOG.md under '## Unreleased', above the newest version.")
    problems += mismatched(after)
    print("\n".join(problems) or f"{len(after)} programs, {len(changes(before, after))} option changes, all in the changelog")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main(*sys.argv[1:])
