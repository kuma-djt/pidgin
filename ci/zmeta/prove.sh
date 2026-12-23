#!/usr/bin/env bash
# Prove Pidgin's ZMeta output: every feed through pidgin-zmeta, checked by ci/zmeta_check.py
# against outside decoders and ZMeta's own validator at the pinned release. CI only.
#
#   ci/zmeta/prove.sh <pidgin-zmeta binary> <ZMeta checkout> <work dir> [<MAVLink flight dir>]
#
# The ZMeta checkout comes from ci/zmeta/fetch.sh. The flight dir, when given, holds one
# MAVLink frame per file from a fresh ArduPilot SITL flight (ci/mavlink/fly.py). Runs from the
# repo root.
set -euo pipefail
bin=$(realpath "$1")
zmeta=$(realpath "$2")
mkdir -p "$3"
work=$(realpath "$3")
flight=${4:+$(realpath "$4")}
reg=spec/v0/examples/registry.fictional.json
ctx=fixtures/adapters/context.sites.json

inputs() {
  case $1 in
    ais | cot | meshcore) echo "fixtures/adapters/$1/in fixtures/public/$1" ;;
    mavlink) echo "fixtures/adapters/mavlink/in $flight" ;;
    *) echo "fixtures/adapters/$1/in" ;;
  esac
}
zm() {
  "$bin" --adapter "$1" --registry $reg --context "$2" --partner RUR --scheme RURITANIA \
    --producer packet-analyzer-pidgin --platform-id pidgin-ci $(inputs "$1")
}

# OpenDroneID's own decoder reads every Remote ID pack (ci/tak_check.py decode_remoteid).
ci/remoteid/fetch.sh "$work/opendroneid"
export PIDGIN_ODID_READ="$work/opendroneid/read"
# VolAnti's own parser reads every VolAnti packet (ci/tak_check.py decode_volanti).
ci/volanti/fetch.sh "$work/volanti"
export PIDGIN_VOLANTI_READ="$work/volanti/oracle"

feeds="adsb ais cat048 cat062 cot mavlink meshcore sapient krakensdr remoteid batear batear-wired volanti"
for f in $feeds; do
  zm "$f" $ctx > "$work/sent-$f.jsonl"
  # Same output on a second run, byte for byte.
  zm "$f" $ctx | cmp - "$work/sent-$f.jsonl"
  # Held toward RUR: the context marks every record releasable to SYL only.
  zm "$f" ci/tak/context.held.json > "$work/held-$f.jsonl"
done

python3 ci/zmeta_check.py --zmeta "$zmeta" --context $ctx \
  --sent $(for f in $feeds; do echo "$f=$work/sent-$f.jsonl"; done) \
  --held $(for f in $feeds; do echo "$f=$work/held-$f.jsonl"; done) \
  --detections fixtures/zmeta/detections.jsonl
