#!/usr/bin/env bash
# Prove Pidgin's output crosses a real Aster mesh unchanged: two Aster nodes under one mission,
# every feed's CoT and ZMeta published on node A while B is down, then B started, and every
# Event checked on B by ci/aster_check.py; then A stopped and B restarted alone, checked again.
# CI only.
#
#   ci/aster/prove.sh <Aster bin dir> <pidgin-tak> <pidgin-zmeta> <work dir>
#
# The Aster bin dir holds aster, aster-agent and asterctl built at the commit pinned in ci.yml.
# Runs from the repo root.
set -euo pipefail
aster=$(realpath "$1")
tak=$(realpath "$2")
zmeta=$(realpath "$3")
mkdir -p "$4"
work=$(realpath "$4")
reg=spec/v0/examples/registry.fictional.json
ctx=fixtures/adapters/context.json
inputs() {
  case $1 in
    ais | cot | klv | meshcore) echo "fixtures/adapters/$1/in fixtures/public/$1" ;;
    *) echo "fixtures/adapters/$1/in" ;;
  esac
}
outputs=()
for f in adsb ais cat062 cot klv mavlink meshcore remoteid; do
  "$tak" --adapter "$f" --registry $reg --context $ctx --partner RUR --scheme RURITANIA --stale-after 60 \
    --msl-geoid egm96 $(inputs "$f") > "$work/cot-$f.jsonl"
  outputs+=("cot=$work/cot-$f.jsonl")
done
for f in adsb ais cat062 cot mavlink meshcore remoteid; do
  "$zmeta" --adapter "$f" --registry $reg --context $ctx --partner RUR --scheme RURITANIA \
    --producer packet-analyzer-pidgin --platform-id pidgin-ci $(inputs "$f") > "$work/zmeta-$f.jsonl"
  outputs+=("zmeta=$work/zmeta-$f.jsonl")
done

# Two nodes, one mission authority, unprotected reference provisioning: Aster's own playground.
"$aster/aster" playground-init --nodes 2 --root "$work/mesh" | tee "$work/init.log"
node() { awk -v i="index=$1" '$2 == i { sub("carrier_id=", "", $3); sub("mission_id=", "", $4); print $3, $4 }' "$work/init.log"; }
read -r carrier_a mission_a <<< "$(node 0)"
read -r carrier_b mission_b <<< "$(node 1)"
for n in 0 1; do (umask 077 && python3 -c 'import secrets; print(secrets.token_hex(32))' > "$work/mesh/node-$n/client.token"); done

agents=()
trap 'kill "${agents[@]}" 2>/dev/null || true' EXIT
# agent <node> <api port> <mesh port> <peer carrier> <peer mesh port> <peer mission>
starts=0
agent() {
  local state="$work/mesh/node-$1" log="$work/node-$1.$((++starts)).log"
  "$aster/aster-agent" --state "$state" --listen "127.0.0.1:$2" --mesh-bind "127.0.0.1:$3" \
    --mission-bundle-unprotected-reference "$state/mission.unprotected-reference.bundle" \
    --client-token-file "$state/client.token" --peer "$4@127.0.0.1:$5=$6" > "$log" 2>&1 &
  agents+=($!)
  for _ in $(seq 30); do grep -q "AGENT status=ready" "$log" && return; sleep 1; done
  echo "node $1 never became ready" >&2 && tail -n 20 "$log" >&2 && return 1
}
check() {
  python3 ci/aster_check.py verify --port 8191 --token-file "$work/mesh/node-1/client.token" \
    --published "$work/published.json"
}

agent 0 8181 4433 "$carrier_b" 4434 "$mission_b"
python3 ci/aster_check.py publish --asterctl "$aster/asterctl" --port 8181 \
  --token-file "$work/mesh/node-0/client.token" --journal "$work/a.journal" --out "$work/published.json" \
  "${outputs[@]}"
agent 1 8191 4434 "$carrier_a" 4433 "$mission_a"
# A node receives only what it subscribes to.
"$aster/asterctl" --port 8191 --token-file "$work/mesh/node-1/client.token" subscribe --scope demo/playground \
  --operation-key pidgin-ci --journal "$work/b.journal" --client-id pidgin-ci mesh.messages
check
# A gone, B restarted: what arrived is durable at B.
kill "${agents[@]}" && wait "${agents[@]}" 2>/dev/null || true
agents=()
agent 1 8191 4434 "$carrier_a" 4433 "$mission_a"
check
