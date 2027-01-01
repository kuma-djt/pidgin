#!/usr/bin/env bash
# Prove the loop on a feed Pidgin has no adapter for: an ArduPilot SITL flight as the JSON
# mavlink2rest makes of it, recorded, worked out by pidgin-learn and checked against pymavlink's
# reading of the same flight, untouched and broken on purpose (ci/learn/check.py). CI only.
#
#   ci/learn/prove.sh <dir of pidgin-learn and pidgin-tak> <dir of arducopter and copter.parm> <work dir>
#
# Runs from the repo root. ci/tak/prove.sh then sends the same feed, live, through a TAK Server.
set -euo pipefail
mkdir -p "$3"
work=$(realpath "$3")

# mavlink2rest (the MAVLink project, MIT): its own release binary, pinned by hash.
curl -sSfL --retry 5 -o "$work/mavlink2rest" \
  https://github.com/mavlink/mavlink2rest/releases/download/1.1.1/mavlink2rest-x86_64-unknown-linux-musl
echo "935d68576b63112837882c71c9da3fd92b10a2c88abd27897b20e1fb454c06d9  $work/mavlink2rest" | sha256sum -c -
chmod +x "$work/mavlink2rest"

(cd "$work" && exec ./mavlink2rest -c udpin:127.0.0.1:14650 -s 127.0.0.1:8099) > "$work/mavlink2rest.log" 2>&1 &
rest=$!
trap 'kill $rest 2>/dev/null || true' EXIT
for _ in $(seq 30); do (exec 3<> /dev/tcp/127.0.0.1/8099) 2>/dev/null && break; sleep 1; done
python3 ci/learn/record.py --from 127.0.0.1:8099 --out "$work/flight.jsonl" &
recorder=$!
python3 ci/mavlink/fly.py --sitl "$2/arducopter" --defaults "$2/copter.parm" --out "$work/frames" \
  --forward 127.0.0.1:14650 --laps 1
sleep 1
kill $recorder
wait $recorder

python3 ci/learn/check.py flight --bin "$1" --flight "$work/frames" --recording "$work/flight.jsonl" \
  --registry spec/v0/examples/registry.fictional.json --context fixtures/adapters/context.json --out "$work/check"
