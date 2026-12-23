#!/usr/bin/env bash
# Print false when a change can only touch text and the gate's own settings, which no build or
# proof reads, and true otherwise. CI then skips those jobs (ci.yml, `changes`).
#
#   ci/needs_build.sh <base> <head>
#
# A file not listed here means true, so a new kind of file is built until someone lists it. So
# does a deleted or renamed one: a release package needs some of the docs to exist.
set -euo pipefail
skip='^[AM]\t(docs/.+|[A-Z]+\.md|gate\.toml|\.gitignore|ci/(kitchen|mac_retry)\.sh|ci/test_gate\.py|\.github/workflows/(pr-gate|mac-retry)\.yml)$'
changed=$(git diff --name-status --no-renames "$1" "$2")
if [ -n "$changed" ] && ! grep -qvP "$skip" <<< "$changed"; then echo false; else echo true; fi
