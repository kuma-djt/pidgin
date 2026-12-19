#!/usr/bin/env bash
# Prove Pidgin's output on a real TAK Server: every feed through pidgin-tak over TLS, read back
# by a second client, checked by ci/tak_check.py against outside decoders. CI only.
#
#   ci/tak/prove.sh <pidgin-tak binary> <certs dir> <work dir> <MAVLink flight dir>
#
# The flight dir holds one MAVLink frame per file from a fresh ArduPilot SITL flight
# (ci/mavlink/fly.py). Runs from the repo root. The TAK Server must be listening on
# 127.0.0.1:8089 (ci/tak/serve.sh).
set -euo pipefail
bin=$(realpath "$1")
certs=$(realpath "$2")
mkdir -p "$3"
work=$(realpath "$3")
flight=$(realpath "$4")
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

inputs() {
  case $1 in
    ais | cot) echo "fixtures/adapters/$1/in fixtures/public/$1" ;;
    cat062) echo "fixtures/adapters/cat062/in $gpl" ;;
    mavlink) echo "fixtures/adapters/mavlink/in $flight" ;;
    *) echo "fixtures/adapters/$1/in" ;;
  esac
}
tak() {
  "$bin" --adapter "$1" --registry $reg --context "$2" --partner RUR --scheme RURITANIA --stale-after 60 \
    --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
    --key "$certs/sender.nopass.key" $(inputs "$1")
}

python3 ci/tak_check.py listen --out "$work/readback.xml" --seconds 120 --host 127.0.0.1 --port 8089 \
  --server-name takserver --ca "$certs/ca.pem" --cert "$certs/listener.pem" --key "$certs/listener.nopass.key" \
  > "$work/listen.log" 2>&1 &
listener=$!
for _ in $(seq 30); do grep -q listening "$work/listen.log" && break; sleep 1; done

feeds="adsb ais cat062 cot mavlink"
for f in $feeds; do
  tak "$f" $ctx > "$work/sent-$f.jsonl"
  # Held toward RUR: the context marks every record releasable to SYL only.
  tak "$f" ci/tak/context.held.json > "$work/held-$f.jsonl"
done

# C4: what was sent is the same as a dry run, byte for byte.
for f in $feeds; do
  "$bin" --adapter "$f" --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
    $(inputs "$f") | cmp - "$work/sent-$f.jsonl"
done

# A live feed: the same flight replayed over UDP, several frames per datagram, into
# pidgin-tak --listen, which cuts the frames, stamps each with its arrival time and confirms
# with TAK. Checked below like the rest, from the bytes and time on each line.
live() { grep -c . "$work/live-mavlink.jsonl" || true; }
"$bin" --adapter mavlink --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
  --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
  --key "$certs/sender.nopass.key" --listen udp:127.0.0.1:14550 > "$work/live-mavlink.jsonl" 2> "$work/live.log" &
pid=$!
for _ in $(seq 30); do grep -q listening "$work/live.log" && break; sleep 1; done
python3 ci/mavlink/replay.py --flight "$flight" --to 127.0.0.1:14550
frames=$(ls "$flight" | wc -l)
for _ in $(seq 60); do [ "$(live)" -ge "$frames" ] && break; sleep 1; done
sent=$(grep -o '"result":"sent"' "$work/live-mavlink.jsonl" | wc -l)
for _ in $(seq 60); do grep -qx "confirmed $sent events" "$work/live.log" && break; sleep 1; done
kill $pid
echo "live: $frames frames in, $(live) units out, $sent sent; $(tail -n 1 "$work/live.log")"
grep -qx "confirmed $sent events" "$work/live.log"
# Every replayed frame came out as one unit, the same bytes in the same order: nothing lost,
# split or joined. tak_check reads the units from this output, so this ties it to the flight.
python3 - "$flight" "$work/live-mavlink.jsonl" <<'PY'
import json, os, sys
flight, live = sys.argv[1:]
frames = [open(os.path.join(flight, n), "rb").read().hex() for n in sorted(os.listdir(flight))]
units = [json.loads(line)["hex"] for line in open(live)]
if units != frames:
    sys.exit(f"live: {len(frames)} frames replayed, {len(units)} units out, not the same frames in order")
PY

wait $listener
python3 ci/tak_check.py check --readback "$work/readback.xml" --context $ctx \
  --sent $(for f in $feeds; do echo "$f=$work/sent-$f.jsonl"; done) "mavlink=$work/live-mavlink.jsonl" \
  --held $(for f in $feeds; do echo "$f=$work/held-$f.jsonl"; done)
