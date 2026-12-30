#!/usr/bin/env bash
# Fetch Meshtastic's compiled protobuf schema (GPL-3.0) from its own Python library, at a pinned
# commit, into <dir>/py: the outside check on the Meshtastic adapter. CI only: it is never
# committed, and no crate uses it. Only the schema is taken, without the library's package file,
# which imports Bluetooth and serial drivers.
#
#   ci/meshtastic/fetch.sh <dir>     # then PYTHONPATH=<dir>/py
set -euo pipefail
commit=3ad7c992c820376af6a74342337924f704e51393
git init -q "$1/python"
git -C "$1/python" fetch -q --depth 1 https://github.com/meshtastic/python "$commit"
git -C "$1/python" checkout -q FETCH_HEAD
test "$(git -C "$1/python" rev-parse HEAD)" = "$commit"
mkdir -p "$1/py/meshtastic"
cp -R "$1/python/meshtastic/protobuf" "$1/py/meshtastic/"
