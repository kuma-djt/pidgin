# The feeds and settings every outside check runs, in one place. Sourced from the repo root by
# ci/{tak,zmeta,ditto,aster}/prove.sh and ci/release/smoke.sh.

# Every feed with fixtures, so a new adapter is in every check from its first fixture. Sorted by
# byte, the same on every platform.
feeds=$(export LC_ALL=C; for d in fixtures/adapters/*/in; do d=${d%/in}; echo "${d##*/}"; done)
reg=spec/v0/examples/registry.fictional.json
ctx=fixtures/adapters/context.sites.json
# What ci/tak_check.py expects of detections: air objects, detected out to 2000 m, a wedge with no
# bearing error 10 degrees wide.
detections="--detection-dimension air --detection-range 2000 --detection-fov 10"

# feed_inputs <feed>: its committed inputs, with the public samples where it has them.
feed_inputs() {
  echo "fixtures/adapters/$1/in"
  if [ -d "fixtures/public/$1" ]; then echo "fixtures/public/$1"; fi
}

# outside_readers <dir>: fetch and build the outside decoders that pip does not install, and say
# where ci/tak_check.py finds them: OpenDroneID's own for Remote ID, VolAnti's own for VolAnti,
# Dstl's schema and validator for SAPIENT, Meshtastic's schema for Meshtastic.
outside_readers() {
  ci/remoteid/fetch.sh "$1/opendroneid"
  ci/volanti/fetch.sh "$1/volanti"
  ci/sapient/fetch.sh "$1/sapient"
  ci/meshtastic/fetch.sh "$1/meshtastic"
  export PIDGIN_ODID_READ="$1/opendroneid/read" PIDGIN_VOLANTI_READ="$1/volanti/oracle"
  export PYTHONPATH="$1/sapient/apex:$1/meshtastic/py"
}
