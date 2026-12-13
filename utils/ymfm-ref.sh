#!/bin/bash
# The reference for audiocore's VGM player: C++ ymfm (our copy, github.com/extoor/ymfm, at
# the commit audiocore's port follows) with utils/ymfm-ref.cpp, and for each VGM given its
# chip samples (<a.vgm>.raw beside it, or in $OUT), then the test against them:
#
#   utils/ymfm-ref.sh a.vgm b.vgz ...
#
# Everything in build/ymfm/ (not in git). A .vgz is unpacked first (gzip).
set -euo pipefail
cd "$(dirname "$0")/.."
REV=81aec25ccbb98f4873a255f7551ac4dadac59b4a
dir=build/ymfm
out=${OUT:-$dir/raw}
mkdir -p $dir $out
if [[ ! -d $dir/src/.git ]]; then
  git clone -q https://github.com/extoor/ymfm $dir/src
fi
git -C $dir/src fetch -q origin
git -C $dir/src checkout -q $REV
if [[ ! -x $dir/ymfm-ref || utils/ymfm-ref.cpp -nt $dir/ymfm-ref ]]; then
  g++ -std=c++17 -O2 -I$dir/src/src utils/ymfm-ref.cpp $dir/src/src/ymfm_opl.cpp \
    $dir/src/src/ymfm_adpcm.cpp $dir/src/src/ymfm_pcm.cpp -o $dir/ymfm-ref
fi
pairs=
for f in "$@"; do
  b=$(basename "$f")
  v=$f
  if [[ $f == *.vgz ]]; then
    v=$out/${b%.vgz}.vgm
    gzip -dc "$f" > "$v"
  fi
  $dir/ymfm-ref "$v" "$out/$b.raw"
  pairs+="$(realpath "$v")=$(realpath "$out/$b.raw"):"
done
AUDIOCORE_VGM_REF=$pairs cargo test -q --release -p audiocore --lib matches_ymfm -- --nocapture
