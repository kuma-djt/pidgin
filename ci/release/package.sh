#!/usr/bin/env bash
# Put one target's release binaries, docs and the MAVLink-to-TAK example in one folder, and
# archive it (.zip for Windows, .tar.gz elsewhere). CI only. Runs from the repo root after
# `cargo build --release --target <target>` in core/, with `python` on the PATH.
#
#   ci/release/package.sh <target> <name> <out dir>
set -euo pipefail
target=$1 name=$2 out=$3
version=$(sed -n 's/^version = "\(.*\)"/\1/p' core/Cargo.toml | head -n 1)
dir="$out/pidgin-$version-$name"
rm -rf "$dir" && mkdir -p "$dir/docs" "$dir/spec/v0/examples" "$dir/examples"
ext=""; [[ $target == *windows* ]] && ext=.exe
for b in pidgin-tak pidgin-filter pidgin-zmeta pidgin-ditto pidgin-adapt pidgin-learn pidgin-admit pidgin-release; do
  cp "core/target/$target/release/$b$ext" "$dir/"
done
cp README.md LICENSE CHANGELOG.md "$dir/"
cp docs/quickstart.md docs/meshcore-radio.md docs/edge-filter.md docs/unseen-feed.md docs/known-limits.md "$dir/docs/"
cp spec/v0/examples/registry.fictional.json "$dir/spec/v0/examples/"
cp -r examples/mavlink-to-tak examples/meshcore-to-tak examples/edge-filter examples/unseen-feed "$dir/examples/"
(cd core && python ../ci/release/third_party.py --target "$target" --out "../$dir/THIRD-PARTY-LICENSES.txt")
# The binaries embed GeographicLib's EGM96 grid; its source and licence ride along.
printf '\n' >> "$dir/THIRD-PARTY-LICENSES.txt"
cat adapters/geoid/README.md >> "$dir/THIRD-PARTY-LICENSES.txt"
# So do those of the MAVLink message table.
printf '\n' >> "$dir/THIRD-PARTY-LICENSES.txt"
cat adapters/mavlink/README.md >> "$dir/THIRD-PARTY-LICENSES.txt"
cd "$out"
if [[ -n $ext ]]; then
  7z a -bd -tzip "pidgin-$version-$name.zip" "pidgin-$version-$name" > /dev/null
else
  tar -czf "pidgin-$version-$name.tar.gz" "pidgin-$version-$name"
fi
echo "$dir"
