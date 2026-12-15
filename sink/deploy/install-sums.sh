#!/bin/sh
# The release's install.sh: sink/deploy/install.sh with the version and the programs'
# SHA-256 written in, so that the script installs exactly the programs of its release.
# Run by GoReleaser (sink/.goreleaser.yaml, `signs`: the step that runs after the
# checksums) — install-sums.sh <SHA256SUMS> <install.sh to write> <version>.
set -eu
sums=$1 out=$2 version=$3
case "$version" in *[!0-9.]*|"") echo "install-sums.sh: version x.y.z, not «$version»" >&2; exit 1 ;; esac
sum() { awk -v f="$1" '$2 == f { print $1 }' "$sums"; }
arm=$(sum quasar-sink-linux-arm64)
amd=$(sum quasar-sink-linux-amd64)
[ ${#arm} -eq 64 ] && [ ${#amd} -eq 64 ] || { echo "install-sums.sh: no sums in $sums" >&2; exit 1; }
# the program built here is the release's version (GoReleaser's build of it: <dist>/<build
# id>_<target>/quasar-sink), and its sum is the one in SHA256SUMS
amd64="$(dirname "$sums")/quasar-sink_x86_64-unknown-linux-musl/quasar-sink"
[ "$(sha256sum "$amd64" | cut -d' ' -f1)" = "$amd" ] || { echo "install-sums.sh: $amd64 is not the one summed" >&2; exit 1; }
if [ "$(uname -m)" = x86_64 ]; then
    [ "$("$amd64" --version)" = "quasar-sink $version" ] \
        || { echo "install-sums.sh: the program is not $version" >&2; exit 1; }
fi
sed -e "s/@VERSION@/$version/" -e "s/@SHA_ARM64@/$arm/" -e "s/@SHA_AMD64@/$amd/" \
    sink/deploy/install.sh > "$out"
if grep -n '@[A-Z0-9_]*@' "$out"; then echo "install-sums.sh: a placeholder left in $out" >&2; exit 1; fi
sh -n "$out"
