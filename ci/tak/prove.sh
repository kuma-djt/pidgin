#!/usr/bin/env bash
# Prove Pidgin's output on a real TAK Server: every feed through pidgin-tak over TLS, read back
# by a second client, checked by ci/tak_check.py against outside decoders. CI only.
#
#   ci/tak/prove.sh <pidgin-tak binary> <certs dir> <work dir> <MAVLink flight dir> <geoid dir>
#
# The flight dir holds one MAVLink frame per file from a fresh ArduPilot SITL flight
# (ci/mavlink/fly.py). The geoid dir holds GeographicLib's egm96-15.pgm, fetched and checked
# against the committed copy; GeoidEval reads it to check every hae made from an MSL altitude.
# Runs from the repo root. The TAK Server must be listening on 127.0.0.1:8089 (ci/tak/serve.sh).
set -euo pipefail
bin=$(realpath "$1")
certs=$(realpath "$2")
mkdir -p "$3"
work=$(realpath "$3")
flight=$(realpath "$4")
geoid=$(realpath "$5")
reg=spec/v0/examples/registry.fictional.json
ctx=fixtures/adapters/context.json

# The CroatiaControlLtd/asterix CAT062 sample is GPL-2.0: fetched here, pinned by hash, never
# committed. One ASTERIX data block per file, as the adapter reads them (CAT, LEN; Part 1).
gpl="$work/cat062-gpl"
mkdir -p "$gpl"
curl -sSfL -o "$work/cat062cat065.raw" \
  https://raw.githubusercontent.com/CroatiaControlLtd/asterix/2c442a31e52d13c46675db3f9a6218714e6e2440/install/sample_data/cat062cat065.raw
echo "2916c2c01ee66d316d51bf125e28f4133a38abb7b19ee5eef1a0d7f6aaf1a53d  $work/cat062cat065.raw" | sha256sum -c -
python3 - "$work/cat062cat065.raw" "$gpl" <<'PY'
import sys
data, at, n = open(sys.argv[1], "rb").read(), 0, 0
while at < len(data):
    size = int.from_bytes(data[at + 1:at + 3], "big")
    open(f"{sys.argv[2]}/block-{n:02}.ast", "wb").write(data[at:at + size])
    at, n = at + size, n + 1
PY

# The SITL flight's positions again, as the KLV a video drone sends beside its video.
python3 ci/klv/from_mavlink.py "$flight" "$work/klv-flight"

inputs() {
  case $1 in
    ais | cot) echo "fixtures/adapters/$1/in fixtures/public/$1" ;;
    cat062) echo "fixtures/adapters/cat062/in $gpl" ;;
    klv) echo "fixtures/adapters/klv/in fixtures/public/klv $work/klv-flight" ;;
    mavlink) echo "fixtures/adapters/mavlink/in $flight" ;;
    *) echo "fixtures/adapters/$1/in" ;;
  esac
}
tak() {
  "$bin" --adapter "$1" --registry $reg --context "$2" --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
    --key "$certs/sender.nopass.key" $(inputs "$1")
}

python3 ci/tak_check.py listen --out "$work/readback.xml" --seconds 60 --host 127.0.0.1 --port 8089 \
  --server-name takserver --ca "$certs/ca.pem" --cert "$certs/listener.pem" --key "$certs/listener.nopass.key" \
  > "$work/listen.log" 2>&1 &
listener=$!
for _ in $(seq 30); do grep -q listening "$work/listen.log" && break; sleep 1; done

feeds="adsb ais cat062 cot klv mavlink"
for f in $feeds; do
  tak "$f" $ctx > "$work/sent-$f.jsonl"
  # Held toward RUR: the context marks every record releasable to SYL only.
  tak "$f" ci/tak/context.held.json > "$work/held-$f.jsonl"
done

# C4: what was sent is the same as a dry run, byte for byte.
for f in $feeds; do
  "$bin" --adapter "$f" --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 $(inputs "$f") | cmp - "$work/sent-$f.jsonl"
done

wait $listener
python3 ci/tak_check.py check --readback "$work/readback.xml" --context $ctx --geoid-dir "$geoid" \
  --sent $(for f in $feeds; do echo "$f=$work/sent-$f.jsonl"; done) \
  --held $(for f in $feeds; do echo "$f=$work/held-$f.jsonl"; done)
