#!/usr/bin/env bash
# Fetch Dstl's SAPIENT code (Apache-2.0) at pinned commits into <dir>: the Apex SAPIENT
# Middleware, whose compiled BSI Flex 335 v2.0 schema and validator are the outside check on the
# SAPIENT adapter, and the BSI Flex 335 v2.0 Test Harness, whose sample messages are fixtures.
# CI only: neither is a dependency of any crate.
#
#   ci/sapient/fetch.sh <dir>     # makes <dir>/apex and <dir>/harness
set -euo pipefail
fetch() { # <repo> <commit> <dir>
  git init -q "$3"
  git -C "$3" fetch -q --depth 1 "https://github.com/dstl/$1" "$2"
  git -C "$3" checkout -q FETCH_HEAD
  test "$(git -C "$3" rev-parse HEAD)" = "$2"
}
fetch Apex-SAPIENT-Middleware 8d6649192743d0e41bd8d149bdfdd4e988c25f0d "$1/apex"
fetch BSI-Flex-335-v2-Test-Harness f0592f612e02534ffd353dc820cae3fc8849d196 "$1/harness"
