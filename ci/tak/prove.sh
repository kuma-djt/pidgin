#!/usr/bin/env bash
# Prove Pidgin's output on a real TAK Server: every feed through pidgin-tak over TLS, read back
# by another client, checked by ci/tak_check.py against outside decoders. CI only.
#
#   ci/tak/prove.sh <pidgin-tak binary> <certs dir> <work dir> <MAVLink flight dir> <geoid dir> <learn dir>
#   ci/tak/prove.sh --dry <pidgin-tak binary> <work dir>
#
# --dry needs no TAK Server: the same feeds, flags and check over the committed inputs only (and a
# live AIS feed of them over UDP), with the events pidgin-tak would send taken as read back. It finds a wrong value or an event an
# outside decoder refuses, but not what TAK Server itself loses or changes (ci/prove_local.sh).
#
# The flight dir holds one MAVLink frame per file from a fresh ArduPilot SITL flight
# (ci/mavlink/fly.py). The geoid dir holds GeographicLib's egm96-15.pgm, fetched and checked
# against the committed copy; GeoidEval reads it to check every hae made from an MSL altitude.
# The learn dir is the work dir of ci/learn/prove.sh: a flight as another program's JSON, and the
# mapping pidgin-learn made of it. Runs from the repo root. The TAK Server must be listening on 127.0.0.1:8089 (ci/tak/serve.sh).
set -euo pipefail
dry= gpl= radar= flight= klv_flight=
if [ "$1" = --dry ]; then
  dry=1
  set -- "$2" "" "$3" "" adapters/geoid
fi
bin=$(realpath "$1")
mkdir -p "$3"
work=$(realpath "$3")
geoid=$(realpath "$5")
. ci/feeds.sh

if [ -z "$dry" ]; then
  certs=$(realpath "$2")
  flight=$(realpath "$4")
  learn=$(realpath "$6")

  # The CroatiaControlLtd/asterix CAT062 sample is GPL-2.0: fetched here, pinned by hash, never
  # committed. One ASTERIX data block per file, as the adapter reads them (CAT, LEN; Part 1).
  gpl="$work/cat062-gpl"
  mkdir -p "$gpl"
  curl -sSfL --retry 5 -o "$work/cat062cat065.raw" \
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

  # A recorded capture of seven radars from the same repository, for CAT048, handled the same way.
  # Every run reads a context that gives each of those radars a made-up site (ci/cat048/capture.py).
  curl -sSfL --retry 5 -o "$work/cat_034_048.pcap" \
    https://raw.githubusercontent.com/CroatiaControlLtd/asterix/2c442a31e52d13c46675db3f9a6218714e6e2440/install/sample_data/cat_034_048.pcap
  echo "7f4e9a37641bfa27022ee95ba52f178e68260c1b7e83d6a0e4720a96b3a2cc3d  $work/cat_034_048.pcap" | sha256sum -c -
  radar="$work/cat048-gpl"
  mkdir -p "$radar"
  python3 ci/cat048/capture.py "$work/cat_034_048.pcap" "$radar" $ctx > "$work/context.json"
  ctx="$work/context.json"

  # The SITL flight's positions again, as the KLV a video drone sends beside its video.
  klv_flight="$work/klv-flight"
  python3 ci/klv/from_mavlink.py "$flight" "$klv_flight"
fi

inputs() {
  feed_inputs "$1"
  case $1 in
    cat048) echo "$radar" ;;
    cat062) echo "$gpl" ;;
    klv) echo "$klv_flight" ;;
    mavlink) echo "$flight" ;;
  esac
}
pidgin_tak() {
  "$bin" --adapter "$1" --registry $reg --context "$2" --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 $detections "${@:3}" $(inputs "$1")
}
tak() {
  if [ -n "$dry" ]; then pidgin_tak "$@"; return; fi
  pidgin_tak "$@" --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
    --key "$certs/sender.nopass.key"
}

# One readback client per sending run, connected only while that run's events arrive. TAK Server
# stops flushing each event to a client once it has written it 250 events a minute per server
# core, and then skips writes to that client while its unflushed bytes are over the high-water
# mark (NioNettyHandlerBase.setupFlushHandler, NioNettyTlsServerHandler.setWriter). On a freshly
# started TAK Server, one client reading every run (~1,660 events in under a minute) now and then
# never received a live event TAK had confirmed; with a client per run, kept under that rate, none
# was lost. settle fails a run that sends more than that rate.
listen() {
  if [ -n "$dry" ]; then return; fi
  python3 ci/tak_check.py listen --out "$work/readback-$1.xml" --seconds 600 --host 127.0.0.1 --port 8089 \
    --server-name takserver --ca "$certs/ca.pem" --cert "$certs/listener.pem" --key "$certs/listener.nopass.key" \
    > "$work/listen-$1.log" 2>&1 &
  listener=$!
  for _ in $(seq 30); do grep -q listening "$work/listen-$1.log" && break; sleep 1; done
}
# Stop the run's client once it holds as many events as the run sent and has read nothing for 2 s,
# so a late event that should not be there still lands in its readback; give up waiting after 60 s.
settle() {
  local file="$work/readback-$1.xml" want size=-1
  if [ -n "$dry" ]; then
    python3 -c 'import json, sys
for line in open(sys.argv[1]):
    print(*(r["event"] for r in json.loads(line).get("records", []) if r["result"] == "sent"), sep="")' "$2" > "$file"
    return
  fi
  want=$({ grep -o '"result":"sent"' "$2" || true; } | wc -l)
  if [ "$want" -gt $((250 * $(nproc))) ]; then
    echo "$1: $want events for one readback client, over TAK's $((250 * $(nproc))) a minute here" >&2
    exit 1
  fi
  for _ in $(seq 300); do [ "$(grep -o '<__pidgin' "$file" | wc -l)" -ge "$want" ] && break; sleep 0.2; done
  while [ "$(stat -c %s "$file")" != "$size" ]; do size=$(stat -c %s "$file"); sleep 2; done
  kill "$listener" || true
  wait "$listener" || true
}

outside_readers "$work"
for f in $feeds; do
  listen "sent-$f"
  tak "$f" $ctx > "$work/sent-$f.jsonl"
  settle "sent-$f" "$work/sent-$f.jsonl"
  # Held toward RUR: the context marks every record releasable to SYL only.
  listen "held-$f"
  tak "$f" ci/tak/context.held.json > "$work/held-$f.jsonl"
  settle "held-$f" "$work/held-$f.jsonl"
done

# C4: what was sent is the same as a dry run, byte for byte.
for f in $feeds; do
  pidgin_tak "$f" $ctx | cmp - "$work/sent-$f.jsonl"
done

# Every feed's output against the outside decoders; the arguments are further sent files.
check() {
  cat "$work"/readback-*.xml > "$work/readback.xml"
  python3 ci/tak_check.py check --readback "$work/readback.xml" --context $ctx --geoid-dir "$geoid" \
    --sent $(for f in $feeds; do echo "$f=$work/sent-$f.jsonl"; done) "$@" \
    --held $(for f in $feeds; do echo "$f=$work/held-$f.jsonl"; done)
}
if [ -n "$dry" ]; then
  # Live AIS, one sentence to a datagram as receivers send it: each message comes out whole, and
  # tak_check reads the ships' names from what came out.
  "$bin" --adapter ais --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
    --listen udp:127.0.0.1:14551 > "$work/live-ais.jsonl" 2> "$work/live-ais.log" &
  pid=$!
  for _ in $(seq 50); do grep -q listening "$work/live-ais.log" && break; sleep 0.2; done
  python3 - "$work/live-ais.jsonl" fixtures/adapters/ais/in/type*.nmea <<'PY'
import json, socket, sys, time
messages = [open(f, "rb").read() for f in sys.argv[2:]]
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for sentence in b"".join(messages).splitlines(True):
    sock.sendto(sentence, ("127.0.0.1", 14551))
    time.sleep(0.001)
for _ in range(50):
    time.sleep(0.2)
    units = open(sys.argv[1]).read().splitlines()
    if len(units) >= len(messages):
        break
print(f"live ais: {len(messages)} messages in, {len(units)} units out")
if [json.loads(u)["hex"] for u in units] != [m.hex() for m in messages]:
    sys.exit("live ais: the units out are not the messages sent, in order")
PY
  kill $pid
  settle live-ais "$work/live-ais.jsonl"
  check "ais=$work/live-ais.jsonl"
  exit
fi

# The flight dates its own positions: once SITL's GPS gives the autopilot a time, its SYSTEM_TIME
# frames tie the boot clock to UTC, so its GLOBAL_POSITION_INT frames after that reach TAK with
# their observation time known. tak_check compares each time with pymavlink's reading.
python3 - "$work/sent-mavlink.jsonl" <<'PY'
import json, sys
dated = 0
for line in open(sys.argv[1]):
    unit = json.loads(line)
    if "/frame-" in unit["input"]:
        dated += sum(r["result"] == "sent" and "/time/observed_at" not in r["event"] for r in unit["records"])
print(f"flight: {dated} positions sent with the drone's own time")
if not dated:
    sys.exit("flight: no position reached TAK with its observation time")
PY

# A live feed: the same flight replayed over UDP, several frames per datagram, into
# pidgin-tak --listen, which cuts the frames, stamps each with its arrival time and confirms
# with TAK. Checked below like the rest, from the bytes and time on each line.
live() { grep -c . "$work/live-mavlink.jsonl" || true; }
listen live-mavlink
"$bin" --adapter mavlink --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
  --msl-geoid egm96 \
  --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
  --key "$certs/sender.nopass.key" --listen udp:127.0.0.1:14550 > "$work/live-mavlink.jsonl" 2> "$work/live.log" &
pid=$!
for _ in $(seq 30); do grep -q listening "$work/live.log" && break; sleep 1; done
python3 ci/mavlink/replay.py --flight "$flight" --to 127.0.0.1:14550
frames=$(ls "$flight" | wc -l)
for _ in $(seq 60); do [ "$(live)" -ge "$frames" ] && break; sleep 1; done
sent=$(grep -o '"result":"sent"' "$work/live-mavlink.jsonl" | wc -l)
for _ in $(seq 60); do grep -qx "confirmed $sent events" "$work/live.log" && break; sleep 1; done
settle live-mavlink "$work/live-mavlink.jsonl"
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

# A MeshCore companion radio on USB serial, played on a pseudo-terminal by
# ci/meshcore/companion.py from MeshCore's own frame format: boot text, the radio's other
# frames and every packet it heard, into pidgin-tak --listen serial:, which sets the port with
# stty, takes each heard packet as one unit and confirms with TAK.
mc="$(ls fixtures/adapters/meshcore/in/*.bin fixtures/public/meshcore/*.bin)"
listen live-meshcore
python3 ci/meshcore/companion.py --wait "$work/serial.log" --out "$work/companion.json" $mc > "$work/radio.log" 2>&1 &
radio=$!
for _ in $(seq 30); do [ -s "$work/radio.log" ] && break; sleep 1; done
"$bin" --adapter meshcore --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
  --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
  --key "$certs/sender.nopass.key" --listen "serial:$(head -n 1 "$work/radio.log")" \
  > "$work/live-meshcore.jsonl" 2> "$work/serial.log" &
pid=$!
for _ in $(seq 60); do grep -q streamed "$work/radio.log" && break; sleep 1; done
units() { grep -c '"records"' "$work/live-meshcore.jsonl" || true; }
packets=$(python3 -c 'import json, sys; print(len(json.load(open(sys.argv[1]))["packets"]))' "$work/companion.json")
for _ in $(seq 30); do [ "$(units)" -ge "$packets" ] && break; sleep 1; done
sent=$(grep -o '"result":"sent"' "$work/live-meshcore.jsonl" | wc -l)
for _ in $(seq 60); do grep -qx "confirmed $sent events" "$work/serial.log" && break; sleep 1; done
settle live-meshcore "$work/live-meshcore.jsonl"
kill $pid $radio
echo "serial: $packets packets heard, $(units) units out, $sent sent; $(tail -n 1 "$work/serial.log")"
grep -qx "confirmed $sent events" "$work/serial.log"
# Every heard packet came out as one unit, the same bytes in the same order, and every other
# byte on the line was counted as skipped: nothing lost, split, joined or made up.
python3 - "$work/companion.json" "$work/live-meshcore.jsonl" <<'PY'
import json, sys
radio = json.load(open(sys.argv[1]))
lines = [json.loads(line) for line in open(sys.argv[2])]
units = [l["hex"] for l in lines if "records" in l]
skipped = sum(l.get("skipped_bytes", 0) for l in lines)
if units != radio["packets"] or skipped != radio["skipped"]:
    sys.exit(f"serial: {len(radio['packets'])} packets and {radio['skipped']} other bytes written, "
             f"{len(units)} units out and {skipped} bytes skipped, not the same")
PY

check "mavlink=$work/live-mavlink.jsonl" "meshcore=$work/live-meshcore.jsonl"

# A feed Pidgin has no adapter for, live: every fourth position of the learn dir's flight, as the
# JSON mavlink2rest made of it, one message to a datagram, read by the mapping pidgin-learn saved.
# ci/learn/check.py holds what TAK relayed to pymavlink's reading of the flight.
listen unseen
"$bin" --mapping "$learn/check/0/saved/mapping.json" --registry $reg --context fixtures/adapters/context.json \
  --partner RUR --scheme RURITANIA --stale-after 60 \
  --send 127.0.0.1:8089 --server-name takserver --ca "$certs/ca.pem" --cert "$certs/sender.pem" \
  --key "$certs/sender.nopass.key" --listen udp:127.0.0.1:14552 > "$work/unseen.jsonl" 2> "$work/unseen.log" &
pid=$!
for _ in $(seq 30); do grep -q listening "$work/unseen.log" && break; sleep 1; done
messages=$(python3 - "$learn/check/0/messages" <<'PY'
import glob, socket, sys, time
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
messages = sorted(glob.glob(f"{sys.argv[1]}/*.json"))[::4]
for name in messages:
    sock.sendto(open(name, "rb").read(), ("127.0.0.1", 14552))
    time.sleep(0.01)
print(len(messages))
PY
)
for _ in $(seq 60); do [ "$(grep -c . "$work/unseen.jsonl")" -ge "$messages" ] && break; sleep 1; done
sent=$(grep -o '"result":"sent"' "$work/unseen.jsonl" | wc -l)
for _ in $(seq 60); do grep -qx "confirmed $sent events" "$work/unseen.log" && break; sleep 1; done
settle unseen "$work/unseen.jsonl"
kill $pid
echo "unseen feed: $messages messages in, $(grep -c . "$work/unseen.jsonl") units out, $sent sent"
[ "$(grep -c . "$work/unseen.jsonl")" -eq "$messages" ]
python3 ci/learn/check.py readback --flight "$learn/frames" --sent "$work/unseen.jsonl" --readback "$work/readback-unseen.xml"
