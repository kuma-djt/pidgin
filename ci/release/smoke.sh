#!/usr/bin/env bash
# Check one packaged release folder on the machine it was built for. CI only; runs from the
# repo root (it reads the fixtures, which are not packaged), with `python` on the PATH.
#
#   ci/release/smoke.sh <package dir> <work dir, relative>
#
# 1. Every binary runs over the fixtures; the sha256 of each output goes to
#    <work dir>/outputs.sha256. The `same-bytes` job compares that file across platforms:
#    the same input must give the same bytes on every machine (standing rule 14).
# 2. pidgin-tak sends over TLS with a client certificate to ci/tak/stand_in.py, from files and
#    live over UDP (--listen), and the stand-in counts every event sent. The real TAK Server
#    proof is the `tak` job; this proves TLS and the ping wait work in each build.
# 3. On Linux and macOS, pidgin-tak --listen serial: reads a MeshCore companion radio played on
#    a pseudo-terminal by ci/meshcore/companion.py.
set -euo pipefail
trap 'tail -n 20 "$work"/stand-in.log "$work"/live.log "$work"/serial.log 2> /dev/null || true' ERR
pkg=$1
work=$2  # relative, so Git Bash on Windows hands native programs paths they can read
mkdir -p "$work"
ext=""; [[ -f $pkg/pidgin-tak.exe ]] && ext=.exe
bin() { "$pkg/$1$ext" "${@:2}"; }
reg=spec/v0/examples/registry.fictional.json
ctx=fixtures/adapters/context.sites.json
feeds="adsb ais cat048 cat062 cot klv mavlink meshcore remoteid"

: > "$work/outputs.sha256"
sum=sha256sum; command -v sha256sum > /dev/null || sum="shasum -a 256"
hash() { echo "$($sum | cut -d' ' -f1)  $1" >> "$work/outputs.sha256"; }
inputs="fixtures/conformance spec/v0/examples/envelope.valid.json"
bin pidgin-admit --registry $reg $inputs | hash admit
bin pidgin-release --registry $reg --partner SYL --scheme SYLDAVIA $inputs | hash release-syl
for f in $feeds; do
  bin pidgin-adapt --adapter $f --registry $reg --context $ctx "fixtures/adapters/$f/in" | hash "adapt-$f"
  bin pidgin-tak --adapter $f --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 --msl-geoid egm96 \
    "fixtures/adapters/$f/in" | hash "tak-$f"
  bin pidgin-zmeta --adapter $f --registry $reg --context $ctx --partner RUR --scheme RURITANIA \
    --producer packet-analyzer-pidgin --platform-id pidgin-ci "fixtures/adapters/$f/in" | hash "zmeta-$f"
  bin pidgin-ditto --adapter $f --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 --peer-key pidgin-ci --time-units java "fixtures/adapters/$f/in" | hash "ditto-$f"
  bin pidgin-filter --adapter $f --registry $reg --context $ctx "fixtures/adapters/$f/in" | hash "filter-$f"
done
cat "$work/outputs.sha256"

# MSYS (Git Bash on Windows) would rewrite openssl's -subj /CN=... as a path.
MSYS_NO_PATHCONV=1 ci/tak/test_certs.sh "$work/certs"
certs="$work/certs"
send="--send 127.0.0.1:18089 --server-name takserver --ca $certs/ca.pem --cert $certs/sender.pem --key $certs/sender.key"
stand_in() {
  python ci/tak/stand_in.py --port 18089 --ca "$certs/ca.pem" --cert "$certs/takserver.pem" \
    --key "$certs/takserver.key" "$@" > "$work/stand-in.log" 2>&1 &
  for _ in $(seq 30); do grep -q listening "$work/stand-in.log" && break; sleep 1; done
}
sent() { grep -o '"result":"sent"' "$1" | wc -l | tr -d ' '; }

stand_in
bin pidgin-tak --adapter mavlink --registry $reg --context $ctx --partner RUR --scheme RURITANIA \
  --stale-after 60 $send fixtures/adapters/mavlink/in > "$work/files.jsonl"
for _ in $(seq 30); do grep -q events "$work/stand-in.log" && break; sleep 1; done
echo "files: $(sent "$work/files.jsonl") sent, stand-in got $(tail -n 1 "$work/stand-in.log")"
grep -qx "$(sent "$work/files.jsonl") events" "$work/stand-in.log"

# Live, with TAK slow to answer each ping: the feed keeps being read and stamped meanwhile, so
# arrival times follow the sender's 10 ms pace, never a 2 s stall, and no frame is lost.
stand_in --pong-delay 2
# Started directly, not through bin(), so $! is pidgin-tak itself and kill stops it.
"$pkg/pidgin-tak$ext" --config "$pkg/examples/mavlink-to-tak/dry-run.json" $send \
  > "$work/live.jsonl" 2> "$work/live.log" &
pid=$!
for _ in $(seq 30); do grep -q listening "$work/live.log" && break; sleep 1; done
python - <<'PY'
import glob, socket, time
frames = [open(f, "rb").read() for f in sorted(glob.glob("fixtures/adapters/mavlink/in/v*.bin"))]
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(300):
    s.sendto(b"".join(frames), ("127.0.0.1", 14550))
    time.sleep(0.01)
PY
units=$((300 * $(ls fixtures/adapters/mavlink/in/v*.bin | wc -l)))
for _ in $(seq 60); do [ "$(grep -c . "$work/live.jsonl")" -ge $units ] && break; sleep 1; done
want=$(sent "$work/live.jsonl")
for _ in $(seq 30); do grep -qx "confirmed $want events" "$work/live.log" && break; sleep 1; done
kill $pid
echo "live: $(grep -c . "$work/live.jsonl") of $units units, $want sent; $(tail -n 1 "$work/live.log")"
test "$want" -gt 0
grep -qx "confirmed $want events" "$work/live.log"
python - "$work/live.jsonl" $units <<'PY'
import json, sys
t = [u["received_at"]["s"] + u["received_at"]["ns"] / 1e9 for u in map(json.loads, open(sys.argv[1]))]
gap = max(b - a for a, b in zip(t, t[1:]))
print(f"largest gap between arrivals: {gap:.3f} s")
sys.exit(0 if len(t) == int(sys.argv[2]) and gap < 1 else "live: frames lost or stamped late while waiting on TAK")
PY

# A MeshCore companion radio on USB serial, played on a pseudo-terminal (none on Windows):
# this build sets the port with the system's stty and reads every heard packet, in order.
if [[ -z $ext ]]; then
  python ci/meshcore/companion.py --wait "$work/serial.log" --out "$work/companion.json" \
    fixtures/adapters/meshcore/in/*.bin > "$work/radio.log" 2>&1 &
  radio=$!
  for _ in $(seq 30); do [ -s "$work/radio.log" ] && break; sleep 1; done
  # The quickstart's one command (docs/meshcore-radio.md), with the packaged example.
  "$pkg/pidgin-tak" --config "$pkg/examples/meshcore-to-tak/dry-run.json" \
    --listen "serial:$(head -n 1 "$work/radio.log")" > "$work/serial.jsonl" 2> "$work/serial.log" &
  pid=$!
  for _ in $(seq 60); do grep -q streamed "$work/radio.log" && break; sleep 1; done
  sleep 2
  kill $pid $radio
  python - "$work/companion.json" "$work/serial.jsonl" <<'PY'
import json, sys
radio = json.load(open(sys.argv[1]))
units = [l["hex"] for l in map(json.loads, open(sys.argv[2])) if "records" in l]
print(f"serial: {len(radio['packets'])} packets heard, {len(units)} units out")
sys.exit(0 if units == radio["packets"] else "serial: the units out are not the packets heard, in order")
PY
fi
