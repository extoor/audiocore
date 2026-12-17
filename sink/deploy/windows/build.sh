#!/bin/sh
# quasar-sink's Windows installers from the built programs: QuasarSink-Setup-<version>.exe
# (NSIS) and QuasarSink-<version>.msi (WiX by wixl), both for the user who runs them, no
# administrator. On Linux: makensis (nsis), wixl (msitools), python3. Called by GoReleaser
# after the Windows build (sink/.goreleaser.yaml), or by hand:
#   sh sink/deploy/windows/build.sh <folder with quasar-sink.exe and quasar-sink-tray.exe> <version> <out folder>
set -eu
bin=$1 version=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
sink=$(cd "$here/../.." && pwd)
root=$(cd "$sink/.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

# the files: the programs, the extension's own (as in its release), the help page, the
# licenses and the notice (GPLv3: the program has the ASIO host), the READMEs
cp "$bin/quasar-sink.exe" "$bin/quasar-sink-tray.exe" "$stage/"
mkdir -p "$stage/extension/_locales" "$stage/extension/icons"
for f in "$sink"/extension/*.json "$sink"/extension/*.js "$sink"/extension/*.html "$sink"/extension/*.css "$sink"/extension/*.md; do
    [ -e "$f" ] && cp "$f" "$stage/extension/"
done
cp -r "$sink"/extension/_locales/. "$stage/extension/_locales/"
cp "$sink"/extension/icons/*.png "$stage/extension/icons/"
cp "$here/extension.html" "$stage/"
cp "$root/LICENSE" "$stage/LICENSE"
cp "$sink/LICENSE-GPL-3.0" "$stage/LICENSE-GPL-3.0"
cp "$sink/deploy/NOTICE-windows.txt" "$stage/NOTICE.txt"
for l in "" .uk .ru; do cp "$sink/README$l.md" "$stage/README$l.md"; done

# the icon: the extension's pictures as one .ico (PNG entries, as Windows Vista+ reads)
python3 -I - "$sink/extension/icons" "$stage/quasar-sink.ico" <<'EOF'
import struct, sys
src, dst = sys.argv[1], sys.argv[2]
pngs = [(s, open(f"{src}/{s}.png", "rb").read()) for s in (16, 32, 48, 128)]
head = struct.pack("<HHH", 0, 1, len(pngs))
at = 6 + 16 * len(pngs)
dirs, data = b"", b""
for s, p in pngs:
    dirs += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(p), at + len(data))
    data += p
open(dst, "wb").write(head + dirs + data)
EOF

# the installer's pictures in the program's look
python3 -I "$here/sidebar.py" "$sink/extension" "$stage/side.bmp" "$stage/header.bmp"

# absolute: makensis works in the script's folder, wixl in the stage
mkdir -p "$out"
out=$(cd "$out" && pwd)
makensis -V2 -DVERSION="$version" -DSTAGE="$stage" -DOUT="$out/QuasarSink-Setup-$version.exe" "$here/quasar-sink.nsi"
# the MSI: its files from the same stage, the notice as its license (RTF: what its dialog shows)
python3 -I "$here/msi-files.py" "$stage" > "$stage/files.wxs"
python3 -I - "$stage/NOTICE.txt" "$stage/License.rtf" <<'EOF2'
import sys
text = open(sys.argv[1], encoding="utf-8").read()
esc = "".join(c if c not in "\\{}" and ord(c) < 128 else ("\\" + c if c in "\\{}" else f"\\u{ord(c) if ord(c) < 32768 else ord(c) - 65536}?") for c in text)
open(sys.argv[2], "w").write("{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Consolas;}}\\f0\\fs18 " + esc.replace("\n", "\\par\n") + "}")
EOF2
(cd "$stage" && wixl --ext ui -a x64 -D Version="$version" -D Stage="$stage" -o "$out/QuasarSink-$version.msi" "$here/quasar-sink.wxs" "$stage/files.wxs")
ls -l "$out/QuasarSink-Setup-$version.exe" "$out/QuasarSink-$version.msi"
