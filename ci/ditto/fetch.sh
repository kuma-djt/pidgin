#!/usr/bin/env bash
# Fetch Ditto's CoT library, ditto_cot (MIT), at the pinned commit into <dir>. CI only: its
# published schemas are the outside check on Pidgin's Ditto documents, not a dependency of any
# crate. The commit is pidgin_adapters::ditto::DITTO_COT_COMMIT.
#
#   ci/ditto/fetch.sh <dir>
set -euo pipefail
commit=ca5dbe7414b826b437ac10d24d9c7a3fe183332a
git init -q "$1"
git -C "$1" fetch -q --depth 1 https://github.com/getditto-shared/ditto_cot "$commit"
git -C "$1" checkout -q FETCH_HEAD
test "$(git -C "$1" rev-parse HEAD)" = "$commit"
