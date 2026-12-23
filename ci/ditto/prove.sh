#!/usr/bin/env bash
# Prove Pidgin's Ditto documents: every feed through pidgin-ditto, under each of the three time
# units Ditto's references use, checked by ci/ditto_check.py against outside decoders and the
# schemas of Ditto's own CoT library at the pinned commit. CI only.
#
#   ci/ditto/prove.sh <pidgin-ditto binary> <ditto_cot checkout> <work dir>
#
# The ditto_cot checkout comes from ci/ditto/fetch.sh. Runs from the repo root.
set -euo pipefail
bin=$(realpath "$1")
ditto=$(realpath "$2")
mkdir -p "$3"
work=$(realpath "$3")
. ci/feeds.sh

dd() {
  "$bin" --adapter "$1" --registry $reg --context "$2" --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 --peer-key pidgin-ci --time-units "$3" $(feed_inputs "$1")
}

outside_readers "$work"
for units in schema java rust; do
  for f in $feeds; do
    dd "$f" $ctx $units > "$work/sent-$units-$f.jsonl"
    # Same output on a second run, byte for byte.
    dd "$f" $ctx $units | cmp - "$work/sent-$units-$f.jsonl"
    # Held toward RUR: the context marks every record releasable to SYL only.
    dd "$f" ci/tak/context.held.json $units > "$work/held-$units-$f.jsonl"
  done
  python3 ci/ditto_check.py --ditto-cot "$ditto" --context $ctx --time-units $units \
    --sent $(for f in $feeds; do echo "$f=$work/sent-$units-$f.jsonl"; done) \
    --held $(for f in $feeds; do echo "$f=$work/held-$units-$f.jsonl"; done)
done
