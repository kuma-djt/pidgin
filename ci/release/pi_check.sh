#!/usr/bin/env bash
# Check a published release on the machine in front of you, a Raspberry Pi above all. Runs from
# the root of a clone of the repo; needs curl, git, python3 and openssl (Raspberry Pi OS has all
# but git). Writes everything it prints to pi-check-<version>/report.txt as well.
#
#   ci/release/pi_check.sh v0.1.0
#
# 1. Says what the machine is: board, CPU features, page size, OS.
# 2. Downloads the release archive for this machine and checks it against the release's SHA256SUMS.
# 3. Runs that release's own ci/release/smoke.sh on it: every binary over the fixtures, then
#    pidgin-tak over TLS to a stand-in TAK Server, from files and live over UDP.
# 4. Compares the output hashes with ci/release/expected/<version>.sha256, which are the bytes
#    the same-bytes job found on all four platforms when the release was built.
set -euo pipefail
v=${1:?usage: ci/release/pi_check.sh <version tag, e.g. v0.1.0>}
expected=$PWD/ci/release/expected/$v.sha256
work=$PWD/pi-check-$v
rm -rf "$work" && mkdir -p "$work/bin"
exec > >(tee "$work/report.txt") 2>&1

echo "== machine"
tr -d '\0' < /proc/device-tree/model 2> /dev/null && echo || echo 'no board model (not a Pi)'
uname -srm
grep -m1 PRETTY_NAME /etc/os-release || true
echo "page size $(getconf PAGESIZE)"
grep -m1 -i '^features' /proc/cpuinfo || true
case $(uname -m) in
  aarch64) name=linux-arm64 ;;
  x86_64) name=linux-x86_64 ;;
  *) echo "FAIL: $(uname -m) has no release build; a Pi needs the 64-bit OS"; exit 1 ;;
esac

echo "== download $v $name"
archive=pidgin-${v#v}-$name
url=https://github.com/kuma-djt/pidgin/releases/download/$v
(cd "$work" && curl -sSfLO "$url/SHA256SUMS" && curl -sSfLO "$url/$archive.tar.gz" \
  && sha256sum -c SHA256SUMS --ignore-missing && tar -xzf "$archive.tar.gz")

echo "== smoke ($v's own ci/release/smoke.sh and fixtures)"
mkdir "$work/src" && git archive "$v" | tar -x -C "$work/src"
ln -s "$(command -v python3)" "$work/bin/python"  # smoke.sh calls python
(cd "$work/src" && PATH=$work/bin:$PATH ci/release/smoke.sh "$work/$archive" smoke)

echo "== output bytes against $v's other platforms"
if diff "$expected" "$work/src/smoke/outputs.sha256"; then
  echo "PASS: $v on $(uname -m) gives the same bytes as every CI platform and sends over TLS"
else
  echo "FAIL: output bytes differ from CI (lines above)"; exit 1
fi
