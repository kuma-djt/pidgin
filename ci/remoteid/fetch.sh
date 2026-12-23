#!/usr/bin/env bash
# Fetch OpenDroneID's reference library, opendroneid-core-c (Apache-2.0), at the pinned commit into
# <dir>, and build ci/remoteid/read.c against it as <dir>/read. CI only: OpenDroneID's decoder is
# the outside check on Pidgin's Remote ID records, not a dependency of any crate. The commit is
# the one adapters/src/remoteid.rs cites.
#
#   ci/remoteid/fetch.sh <dir>
set -euo pipefail
commit=9af94af4f55e90636ddf6499ee20db629622e6f3
git init -q "$1"
git -C "$1" fetch -q --depth 1 https://github.com/opendroneid/opendroneid-core-c "$commit"
git -C "$1" checkout -q FETCH_HEAD
test "$(git -C "$1" rev-parse HEAD)" = "$commit"
lib="$1/libopendroneid"
cc -std=gnu11 -O2 -I"$lib" "$(dirname "$0")/read.c" "$lib/opendroneid.c" "$lib/wifi.c" -lm -o "$1/read"
