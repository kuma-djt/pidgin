#!/usr/bin/env bash
# Fetch Batear (MIT) at the pinned commit into <dir>, and build the firmware's own JSON writers
# into <dir>/oracle with ci/batear/oracle.py. CI only: Batear's code is the outside check on
# Pidgin's Batear records, not a dependency of any crate. The commit is the one
# adapters/src/batear.rs cites.
#
#   ci/batear/fetch.sh <dir>
set -euo pipefail
commit=12fe25b0cd81971a6752101aa8b4ac65e4dd7160
git init -q "$1"
git -C "$1" fetch -q --depth 1 https://github.com/batear-io/batear "$commit"
git -C "$1" checkout -q FETCH_HEAD
test "$(git -C "$1" rev-parse HEAD)" = "$commit"
python3 -I "$(dirname "$0")/oracle.py" "$1" "$1/oracle.cpp"
c++ -std=c++17 -O2 -Wall -Werror "$1/oracle.cpp" -o "$1/oracle"
