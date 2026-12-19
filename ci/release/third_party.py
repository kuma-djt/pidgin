"""Write the license texts of every crate compiled into the release binaries for one target.

CI only. Follows normal (not build or dev) dependencies from the workspace crates, as Cargo
resolves them for the target, and copies each crate's LICENSE, COPYING and NOTICE files. A crate
that ships none fails the run, so nothing is distributed without its terms.

    third_party.py --target TRIPLE --out FILE      (run from core/)
"""

import argparse
import json
import os
import subprocess
import sys


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--target", required=True)
    p.add_argument("--out", required=True)
    a = p.parse_args()
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", a.target]))
    pkgs = {pk["id"]: pk for pk in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo, seen = list(meta["workspace_members"]), set()
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for d in nodes[pid]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]):
                todo.append(d["pkg"])
    missing = []
    with open(a.out, "w", encoding="utf-8", newline="\n") as out:
        out.write("Third-party crates compiled into these binaries, and their license texts.\n")
        for pid in sorted(seen - set(meta["workspace_members"]), key=lambda i: (pkgs[i]["name"], pkgs[i]["version"])):
            pk = pkgs[pid]
            root = os.path.dirname(pk["manifest_path"])
            files = sorted(f for f in os.listdir(root) if f.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")))
            if not files:
                missing.append(pk["name"])
                continue
            out.write(f"\n{'=' * 78}\n{pk['name']} {pk['version']} ({pk['license']})\n{'=' * 78}\n")
            for f in files:
                with open(os.path.join(root, f), encoding="utf-8", errors="replace") as lic:
                    out.write(f"\n--- {f}\n\n{lic.read()}")
    if missing:
        sys.exit(f"no license file shipped with: {', '.join(missing)}")
    print(f"{len(seen) - len(meta['workspace_members'])} crates in {a.out}")


if __name__ == "__main__":
    main()
