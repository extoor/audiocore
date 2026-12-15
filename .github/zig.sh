#!/bin/sh
# Zig and cargo-zigbuild for quasar-sink's macOS and Windows builds (ci.yml, release.yml):
# release downloads pinned by version and sha256 (the same as the site's image), Zig to
# /opt/zig, both on the PATH of the job's next steps. Runners: x86_64 Linux.
set -eu
zig_version=0.17.1 czb_version=0.24.1
zig_sum=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a
czb_sum=32581c8e13f27a807bb244aaaac870522f5b51263c766cf77b1a99771ce9fa5c
tmp=$(mktemp -d)
curl -fsSLo "$tmp/zig.tar.xz" "https://ziglang.org/download/$zig_version/zig-x86_64-linux-$zig_version.tar.xz"
echo "$zig_sum  $tmp/zig.tar.xz" | sha256sum -c -
curl -fsSLo "$tmp/czb.tar.xz" "https://github.com/rust-cross/cargo-zigbuild/releases/download/v$czb_version/cargo-zigbuild-x86_64-unknown-linux-gnu.tar.xz"
echo "$czb_sum  $tmp/czb.tar.xz" | sha256sum -c -
sudo mkdir -p /opt/zig /opt/cargo-zigbuild
sudo tar -xJf "$tmp/zig.tar.xz" -C /opt/zig --strip-components=1
sudo tar -xJf "$tmp/czb.tar.xz" -C /opt/cargo-zigbuild --strip-components=1
rm -r "$tmp"
if [ -n "${GITHUB_PATH:-}" ]; then
    echo /opt/zig >> "$GITHUB_PATH"
    echo /opt/cargo-zigbuild >> "$GITHUB_PATH"
fi
PATH=/opt/zig:/opt/cargo-zigbuild:$PATH
zig version
cargo-zigbuild --version
