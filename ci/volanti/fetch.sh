#!/usr/bin/env bash
# Fetch VolAnti (firmware Apache-2.0) at the pinned commit into <dir>, and build
# ci/volanti/oracle.c against the firmware's own packet code (lora_proto.c, which has no ESP-IDF
# in it) as <dir>/oracle. CI only: VolAnti's code is the outside check on Pidgin's VolAnti
# records, not a dependency of any crate. The commit is the one adapters/src/volanti.rs cites.
#
#   ci/volanti/fetch.sh <dir>
set -euo pipefail
commit=70f59bea2e2dd080e441d55092b13d50f7c6311c
git init -q "$1"
git -C "$1" fetch -q --depth 1 https://github.com/agamrossen/volanti "$commit"
git -C "$1" checkout -q FETCH_HEAD
test "$(git -C "$1" rev-parse HEAD)" = "$commit"
src="$1/firmware/sentry_node/main"
cc -std=c11 -O2 -Wall -Werror -I"$src" "$(dirname "$0")/oracle.c" "$src/lora_proto.c" -o "$1/oracle"
