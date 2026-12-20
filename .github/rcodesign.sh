#!/bin/sh
# rcodesign (apple-codesign) for quasar-sink's macOS programs (release.yml): signs a Mach-O
# on Linux, no Mac needed; a release download pinned by version and sha256, to
# /opt/rcodesign, on the PATH of the job's next steps. Runners: x86_64 Linux.
set -eu
version=0.29.0
sum=dbe85cedd8ee4217b64e9a0e4c2aef92ab8bcaaa41f20bde99781ff02e600002
name=apple-codesign-$version-x86_64-unknown-linux-musl
tmp=$(mktemp -d)
curl -fsSLo "$tmp/rcodesign.tar.gz" "https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign/$version/$name.tar.gz"
echo "$sum  $tmp/rcodesign.tar.gz" | sha256sum -c -
sudo mkdir -p /opt/rcodesign
sudo tar -xzf "$tmp/rcodesign.tar.gz" -C /opt/rcodesign --strip-components=1 "$name/rcodesign"
rm -r "$tmp"
if [ -n "${GITHUB_PATH:-}" ]; then
    echo /opt/rcodesign >> "$GITHUB_PATH"
fi
PATH=/opt/rcodesign:$PATH
rcodesign --version
