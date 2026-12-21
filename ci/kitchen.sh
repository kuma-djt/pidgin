#!/bin/sh
# Runs the kitchen gate (kitchen/gate.py in kuma-djt/agent-skills) at the commit pinned here.
# The pin means a change to the kit never changes Pidgin's gate without a reviewed PR here,
# and a change to this file is a hard stop ("the gate itself").
#
#   ci/kitchen.sh --body body.md --base origin/main   # the gate, locally
#   ci/kitchen.sh --ready N --repo kuma-djt/pidgin     # can PR N merge, as GitHub shows it now?
#   ci/kitchen.sh fetch                                # only fetch the kit (for ci/test_gate.py)
set -eu
KITCHEN_SHA=6444812cbebe54605126308664d18002c58c9bb4
dir=.kitchen
if [ "$(git -C "$dir" rev-parse HEAD 2>/dev/null || true)" != "$KITCHEN_SHA" ]; then
  rm -rf "$dir"
  git init -q "$dir"
  git -C "$dir" fetch -q --depth 1 https://github.com/kuma-djt/agent-skills "$KITCHEN_SHA"
  git -C "$dir" checkout -q FETCH_HEAD
fi
[ "${1:-}" = fetch ] && exit 0
exec python3 "$dir/kitchen/gate.py" "$@"
