#!/usr/bin/env bash
# The outside checks before a push, with no TAK Server: every feed's committed inputs through
# pidgin-tak (as a dry run), pidgin-zmeta and pidgin-ditto, checked against the same outside
# decoders and validators as CI's tak, zmeta and ditto jobs. Those jobs still run in CI: only the
# tak job shows what a real TAK Server and a fresh drone flight do.
#
#   ci/prove_local.sh        # from the repo root; needs GeoidEval (Debian: geographiclib-tools)
#
# The decoders and checkouts are kept in .prove/, fetched again when a pin changes.
set -euo pipefail
command -v GeoidEval > /dev/null || { echo "GeoidEval is missing: install geographiclib-tools" >&2; exit 1; }

tools=.prove/$(cat ci/requirements.txt ci/{zmeta,sapient,ditto}/fetch.sh | sha256sum | cut -c1-12)
if [ ! -f "$tools/ready" ]; then
  rm -rf .prove
  mkdir -p "$tools"
  python3 -m venv "$tools/venv"
  "$tools/venv/bin/pip" install -q -r ci/requirements.txt
  for f in zmeta sapient ditto; do "ci/$f/fetch.sh" "$tools/$f"; done
  touch "$tools/ready"
fi
export PATH="$PWD/$tools/venv/bin:$PATH" PYTHONPATH="$PWD/$tools/sapient/apex"

cargo build --manifest-path core/Cargo.toml --locked --bin pidgin-tak --bin pidgin-zmeta --bin pidgin-ditto
bin=core/target/debug
run=.prove/run
rm -rf $run
mkdir $run
ci/tak/prove.sh --dry $bin/pidgin-tak $run/tak > $run/tak.log 2>&1 & tak=$!
ci/zmeta/prove.sh $bin/pidgin-zmeta "$tools/zmeta" $run/zmeta > $run/zmeta.log 2>&1 & zmeta=$!
ci/ditto/prove.sh $bin/pidgin-ditto "$tools/ditto" $run/ditto > $run/ditto.log 2>&1 & ditto=$!
failed=
for check in tak zmeta ditto; do
  wait "${!check}" || failed+=" $check"
  echo "== $check"
  cat "$run/$check.log"
done
[ -z "$failed" ] || { echo "failed:$failed" >&2; exit 1; }
