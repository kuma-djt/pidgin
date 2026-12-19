#!/usr/bin/env bash
# Fetch ZMeta (Apache-2.0) at the pinned release into <dir>, checked by commit. CI only: ZMeta's
# validator is the outside check on Pidgin's ZMeta output, not a dependency of any crate.
#
#   ci/zmeta/fetch.sh <dir>
set -euo pipefail
tag=v1.1.27
commit=3e692ff05c94e6382b6a70a0e947e3642fc3cd89
git clone -q --depth 1 --branch "$tag" https://github.com/JTC-byte/zmeta-spec "$1"
test "$(git -C "$1" rev-parse HEAD)" = "$commit"
