#!/usr/bin/env bash
# The full check of audiocore's formats against their references, by one command: test
# files are made from a piece of music (FFmpeg's encoders, our DSD modulator), the
# streaming decoders are compared with FFmpeg, libvorbis, libopus, the ISO/IEC 14496-26
# reference waveforms, an exact DSD filter and mpv; the synthesised formats with
# reference renders (ZXTune's zxtune123, FluidSynth on the same SoundFont), AY music with
# the reference player's register dumps frame by frame. Every tool's output goes to
# <out>/logs/, the numbers to <out>/summary.md; audiocore/RESULTS.md is written from it.
#
#   utils/audiocore-results.sh [<music> [<out>]]
#
# <music>: any file FFmpeg reads (30 s are taken, from 10 min in when it is that long);
# default build/test-media/sound.mp3. <out>: default build/audiocore-results/<date>.
# Test files that are not made here are looked for where they are:
#   build/test-media/iso/  — the ISO conformance streams (mp4/, wav/, sbrwav/, rates/, dstref/)
#   build/test-media/fate/ — FFmpeg's AAC conformance samples
#   build/test-media/zxtune-samples/ — the reference's test files (AY formats, VGM, TFC, SAA)
#   /media/ay, /media/trackers — the AY and module libraries (any folders: $AY_DIR, $MOD_DIR)
#   $ZXTUNE — zxtune123 (default build/zxtune/src/bin/linux_x86_64/release/zxtune123)
#   $SF2 — a SoundFont (default /usr/share/sounds/sf2/FluidR3_GM.sf2)
# $PARTS: the parts to run, of decoders, dsd, ay, chips, modules, midi (default all; the
# summary is written from every log there is). A part whose files or tools are missing is
# skipped and says so. Long: an hour or more —
# run it in the background (build/queue/); all cores, under nice.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root" || exit 1
music=${1:-build/test-media/sound.mp3}
out=${2:-build/audiocore-results/$(date -u +%Y%m%d)}
ZXTUNE=${ZXTUNE:-build/zxtune/src/bin/linux_x86_64/release/zxtune123}
SF2=${SF2:-/usr/share/sounds/sf2/FluidR3_GM.sf2}
AY_DIR=${AY_DIR:-/media/ay}
MOD_DIR=${MOD_DIR:-/media/trackers}
TM=build/test-media
jobs=$(nproc)
mkdir -p "$out/media" "$out/logs" "$out/render" "$out/psg"
log() { echo "$(date -u +%T) $*" | tee -a "$out/logs/run.log"; }
have() { command -v "$1" > /dev/null; }
PARTS=${PARTS:-decoders dsd ay chips modules midi}
part() { [[ " $PARTS " == *" $1 "* ]]; }

log "сборка примеров"
nice cargo build -q --release -p audiocore \
  --example ffmpeg_compare --example dsd_encode --example dsd_compare --example dst_compare \
  --example render 2>&1 | tail -5
X=target/release/examples

# --- test files from the music ------------------------------------------------------------
m=$out/media
if [[ ! -f $m/.made ]]; then
  log "тестовые файлы из $music"
  # the length by decoding (a header's may be wrong), up to 11 min
  ffmpeg -v error -y -i "$music" -t 660 -ac 2 -ar 44100 -c:a pcm_f32le $out/whole.wav
  len=$(ffprobe -v error -show_entries format=duration -of csv=p=0 $out/whole.wav | cut -d. -f1)
  ss=0; (( ${len:-0} > 700 )) && ss=600; (( ${len:-0} <= 700 && ${len:-0} > 90 )) && ss=$((len / 3))
  src=$out/source.wav
  ffmpeg -v error -y -ss $ss -t 30 -i $out/whole.wav -c:a pcm_f32le "$src"
  rm -f $out/whole.wav
  [[ $(ffprobe -v error -show_entries format=duration -of csv=p=0 "$src" | cut -d. -f1) -ge 29 ]] \
    || { log "из $music не вышло 30 с звука"; exit 1; }
  f() { ffmpeg -v error -y -i "$src" "$@"; }
  # lossless: the same bits back
  f -c:a pcm_s16le $m/wav16.wav
  f -c:a pcm_s24le $m/wav24.wav
  f -c:a pcm_f32le $m/wavf32.wav
  f -c:a pcm_u8 -ac 1 -ar 22050 $m/wav8mono22k.wav
  f -af "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0*c0|BL=c0|BR=c1" -ar 48000 -c:a pcm_s16le $m/wav51.wav
  f -c:a flac -sample_fmt s16 $m/flac16.flac
  f -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 -ar 96000 $m/flac24_96k.flac
  f -af "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0*c0|BL=c0|BR=c1" -c:a flac $m/flac51.flac
  # MP3 (LAME): MPEG-1 CBR and VBR, MPEG-2, MPEG-2.5
  f -c:a libmp3lame -b:a 320k $m/mp3_cbr320.mp3
  f -c:a libmp3lame -q:a 2 $m/mp3_vbr2.mp3
  f -c:a libmp3lame -b:a 64k -ar 22050 $m/mp3_mpeg2_22k.mp3
  f -c:a libmp3lame -b:a 32k -ar 11025 -ac 1 $m/mp3_mpeg25_11k.mp3
  # Ogg Vorbis (libvorbis), Opus (libopus)
  f -c:a libvorbis -q:a 0 $m/vorbis_q0.ogg
  f -c:a libvorbis -q:a 5 $m/vorbis_q5.ogg
  f -c:a libvorbis -q:a 10 $m/vorbis_q10.ogg
  f -af "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0*c0|BL=c0|BR=c1" -ar 48000 -c:a libvorbis $m/vorbis51.ogg
  f -c:a libopus -b:a 64k -frame_duration 60 $m/opus_64k.opus
  f -c:a libopus -b:a 128k $m/opus_128k.opus
  f -c:a libopus -b:a 256k $m/opus_256k.opus
  f -c:a libopus -b:a 24k $m/opus_24k_hybrid.opus
  f -c:a libopus -b:a 12k -ac 1 -ar 16000 -application voip $m/opus_12k_silk.opus
  f -af "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0*c0|BL=c0|BR=c1" -c:a libopus -b:a 256k $m/opus51.opus
  # AAC-LC (FFmpeg's encoder): MP4 with moov last and first, ADTS, mono, 5.1
  f -c:a aac -b:a 128k $m/aac_128k.m4a
  f -c:a aac -b:a 192k -movflags +faststart $m/aac_192k_faststart.m4a
  f -c:a aac -b:a 128k -f adts $m/aac_128k.aac
  f -c:a aac -b:a 64k -ac 1 -ar 22050 $m/aac_64k_mono22k.m4a
  f -af "pan=5.1|FL=c0|FR=c1|FC=0.5*c0+0.5*c1|LFE=0*c0|BL=c0|BR=c1" -ar 48000 -c:a aac -b:a 320k $m/aac51.m4a
  # DSD from our sigma-delta modulator (examples/dsd_encode.rs), 20 s
  for r in 2822400:dsd64.dsf 5644800:dsd128.dsf 11289600:dsd256.dsf 2822400:dsd64.dff 3072000:dsd64_48k.dsf; do
    rate=${r%%:*}; name=${r#*:}
    ffmpeg -v error -i "$src" -t 20 -af aresample=$rate:resampler=soxr,volume=-6dB -f f32le -ac 2 - \
      | nice $X/dsd_encode $rate $m/$name > /dev/null
  done
  touch $m/.made
fi

# --- streaming decoders against FFmpeg, libvorbis, libopus -----------------------------------
if part decoders; then
log "MP3, FLAC, WAV, Vorbis, Opus, AAC против FFmpeg"
nice $X/ffmpeg_compare $m/*.wav $m/*.flac $m/*.mp3 $m/*.ogg $m/*.opus $m/*.m4a $m/*.aac \
  > $out/logs/decoders.log 2>&1
if [[ -d $TM/fate ]]; then
  log "AAC: образцы FATE (HE-AAC, PS)"
  nice $X/ffmpeg_compare $TM/fate/*.mp4 > $out/logs/fate.log 2>&1
fi
if [[ -d $TM/iso/mp4 && -d $TM/iso/wav ]]; then
  log "AAC: потоки соответствия ISO/IEC 14496-26 против эталонных волн"
  ls $TM/iso/mp4/*.mp4 | grep -v '/DST_' | grep -v sbr > $out/logs/iso.list
  AUDIOCORE_REF_WAV=$TM/iso/wav nice $X/ffmpeg_compare $(cat $out/logs/iso.list) > $out/logs/iso.log 2>&1
  [[ -d $TM/iso/sbrwav ]] && AUDIOCORE_REF_WAV=$TM/iso/sbrwav nice $X/ffmpeg_compare $TM/iso/mp4/*sbr*.mp4 \
    > $out/logs/iso-sbr.log 2>&1
  [[ -d $TM/iso/rates/mp4 ]] && AUDIOCORE_REF_WAV=$TM/iso/rates/wav nice $X/ffmpeg_compare $TM/iso/rates/mp4/*.mp4 \
    > $out/logs/iso-rates.log 2>&1
fi
fi

# --- DSD, DST ------------------------------------------------------------------------------
if part dsd; then
log "DSD против точного фильтра, FFmpeg и mpv"
nice $X/dsd_compare $m/*.dsf $m/*.dff > $out/logs/dsd.log 2>&1
fi
if part dsd && [[ -d $TM/iso/mp4 && -d $TM/iso/dstref ]]; then
  log "DST: потоки соответствия"
  nice $X/dst_compare $TM/iso/mp4 $TM/iso/dstref > $out/logs/dst.log 2>&1
fi

# --- AY: registers frame by frame against the reference's dumps --------------------------------
if [[ -x $ZXTUNE ]]; then
 if part ay; then
  log "AY: дампы регистров эталона ($AY_DIR и образцы)"
  p=$out/psg
  if [[ ! -f $p/.made ]]; then
    { [[ -d $AY_DIR ]] && find "$AY_DIR" -type f; find $TM/zxtune-samples/AY-3-8910 -type f; } \
      | grep -iE '\.(pt3|pt2|pt1|stc|st3|st1|stp|sqt|asc|as0|ym|vtx|ayc|psg)$' \
      | grep -v '/regression/' > $p/files.txt
    # no dumps of .ay (Z80 code) and TurboSound (two chips) from the reference: their renders
    # one folder: each module as a link, its dump beside it (the test's folder mode)
    n=0
    while IFS= read -r file; do
      n=$((n + 1)); ext=${file##*.}
      ln -sf "$(realpath "$file")" "$p/$(printf %05d $n).${ext,,}"
    done < $p/files.txt
    # the links alone (NNNNN.ext), not the dumps (NNNNN.ext.psg)
    ls $p | grep -E '^[0-9]{5}\.[a-z0-9]+$' > $p/links.txt
    xargs -a $p/links.txt -P $jobs -I{} sh -c \
      'timeout 60 nice "$0" --quiet --convert "mode=psg,filename=$1.psg" "$1" > /dev/null 2>&1' \
      "$ZXTUNE" "$p/{}" || true
    touch $p/.made
  fi
  AUDIOCORE_AY_PSG=$(realpath $p) nice cargo test -q --release -p audiocore --test ay matches_psg_dumps -- --nocapture \
    > $out/logs/ay-psg.log 2>&1
  # renders against the reference's, the reference's own test files
  log "AY: рендеры против эталона"
  for file in $(find $TM/zxtune-samples/AY-3-8910 -type f | grep -iE '\.(pt3|pt2|pt1|stc|st3|st1|stp|sqt|asc|as0|ts|ay|ym|vtx|ayc|psg)$' | grep -v /regression/ | sort); do
    b=$(basename "$file")
    timeout 300 nice $ZXTUNE --quiet --wav filename=$out/render/$b.ref.wav "$file" > /dev/null 2>&1
    printf '%s\t' "$b"; timeout 300 nice $X/render "$file" $out/render/$b.ours.wav $out/render/$b.ref.wav 2> /dev/null || echo
  done > $out/logs/ay-render.log
 fi
 if part chips; then
  # VGM (OPL), TFC, E-Tracker: the reference's test files
  log "VGM, TFC, SAA: рендеры против эталона"
  # the reference's VGM samples are of the YM2612: OPL2 and OPL3 pieces made here
  python3 utils/audiocore-vgm.py $m
  # and real OPL3 files where there are some (build/test-media/vgm-opl/)
  for file in $m/opl2.vgm $m/opl3.vgm $(ls $TM/vgm-opl/*.vg[mz] 2>/dev/null) $(find $TM/zxtune-samples/YM2203/tfc $TM/zxtune-samples/SAA1099 -type f 2>/dev/null | sort); do
    b=$(basename "$file")
    timeout 600 nice $ZXTUNE --quiet --wav filename=$out/render/$b.ref.wav "$file" > /dev/null 2>&1
    printf '%s\t' "$b"; timeout 600 nice $X/render "$file" $out/render/$b.ours.wav $out/render/$b.ref.wav 2>&1 | tail -1
  done > $out/logs/chips-render.log
  # the OPL chips' samples against C++ ymfm (built in build/ymfm/), bit for bit
  log "VGM: сэмплы чипа против ymfm"
  OUT=$out/ymfm nice utils/ymfm-ref.sh $m/opl2.vgm $m/opl3.vgm $(ls $TM/vgm-opl/*.vg[mz] 2>/dev/null) \
    > $out/logs/ymfm.log 2>&1 || true
 fi
  # tracker modules of the library, and of build/test-media/modarchive/ (S3M, IT, XM the
  # library lacks): renders against the reference's
  if part modules && [[ -d $MOD_DIR || -d $TM/modarchive ]]; then
    log "модули: рендеры против эталона ($MOD_DIR, $TM/modarchive)"
    { [[ -d $MOD_DIR ]] && find "$MOD_DIR" -type f; [[ -d $TM/modarchive ]] && find $TM/modarchive -type f; } \
      | grep -iE '\.(mod|xm|s3m|it)$' | sort > $out/render/modules.txt
    # the file as an argument ($3), not in the script: names have quotes and spaces
    xargs -a $out/render/modules.txt -d '\n' -P $jobs -I{} sh -c '
      b=$(basename "$3" | tr " \t" __); o=$2/$(printf %s "$3" | md5sum | cut -c1-12)   # zxtune parses quotes in its options
      timeout 600 nice "$0" --quiet --wav "filename=$o.ref.wav" "$3" > /dev/null 2>&1
      r=$(timeout 600 nice "$1" "$3" "$o.ours.wav" "$o.ref.wav" 2> /dev/null)
      rm -f "$o.ours.wav" "$o.ref.wav"
      printf "%s\t%s\n" "$b" "$r"' "$ZXTUNE" "$X/render" "$out/render" {} > $out/logs/modules.log
  fi
else
  log "нет $ZXTUNE: AY, VGM, TFC, SAA и модули пропущены"
fi

# --- MIDI against FluidSynth on the same SoundFont -----------------------------------------------
if ! part midi; then :
elif have fluidsynth && [[ -f $SF2 ]]; then
  log "MIDI против FluidSynth ($(basename $SF2))"
  python3 - "$out/media/test.mid" <<'EOF'
# A test piece: piano, bass, strings, drums, a tempo change, program changes, pitch bend,
# volume and pan controllers — 24 s, format 1.
import struct, sys
def vlq(n):
    b = [n & 0x7F]
    while n > 0x7F:
        n >>= 7; b.insert(0, (n & 0x7F) | 0x80)
    return bytes(b)
def track(events):
    data, last = b"", 0
    for t, ev in sorted(events, key=lambda e: e[0]):
        data += vlq(t - last) + ev; last = t
    data += b"\x00\xff\x2f\x00"
    return b"MTrk" + struct.pack(">I", len(data)) + data
q = 480
tempo = [(0, b"\xff\x51\x03" + (500000).to_bytes(3, "big")), (q * 32, b"\xff\x51\x03" + (400000).to_bytes(3, "big"))]
def notes(ch, prog, seq, vel=96, extra=()):
    ev = [(0, bytes([0xC0 | ch, prog])), (0, bytes([0xB0 | ch, 7, 100])), (0, bytes([0xB0 | ch, 10, 32 + 32 * (ch % 3)]))]
    ev += list(extra)
    for start, length, key in seq:
        ev.append((start, bytes([0x90 | ch, key, vel])))
        ev.append((start + length, bytes([0x80 | ch, key, 0])))
    return ev
melody = [(i * q, q - 20, [60, 64, 67, 72, 71, 67, 64, 62][i % 8]) for i in range(48)]
bass = [(i * 2 * q, 2 * q - 30, [36, 41, 43, 36][i % 4]) for i in range(24)]
chords = [(i * 4 * q, 4 * q - 10, k) for i in range(12) for k in ([60, 64, 67] if i % 2 == 0 else [57, 60, 65])]
bend = [(q * 8 + i * 10, bytes([0xE1, 0, 64 + i])) for i in range(0, 60, 4)]
drums = []
for i in range(96):
    drums.append((i * q // 2, q // 4, 42))
    if i % 4 == 0: drums.append((i * q // 2, q // 4, 36))
    if i % 4 == 2: drums.append((i * q // 2, q // 4, 38))
body = b"MThd" + struct.pack(">IHHH", 6, 1, 5, q)
body += track(tempo) + track(notes(0, 0, melody)) + track(notes(1, 33, bass, extra=bend))
body += track(notes(2, 48, chords, 70)) + track(notes(9, 0, drums, 100))
open(sys.argv[1], "wb").write(body)
EOF
  # reverb and chorus off on both sides (rustysynth has its own: compare the synthesis)
  # and real pieces where there are some (build/test-media/midi/)
  for mid in $m/test.mid $(ls $TM/midi/*.mid 2>/dev/null); do
    b=$(basename "$mid")
    nice fluidsynth -ni -q -R 0 -C 0 -g 1.0 -r 44100 -F $out/render/$b.ref.wav "$SF2" "$mid" > /dev/null 2>&1
    printf '%s\t' "$b"; AUDIOCORE_SF2=$SF2 nice $X/render "$mid" $out/render/$b.ours.wav $out/render/$b.ref.wav 2>&1 | tail -1
    rm -f $out/render/$b.ours.wav $out/render/$b.ref.wav
  done > $out/logs/midi.log
else
  log "нет fluidsynth или $SF2: MIDI пропущен"
fi

# --- the summary -----------------------------------------------------------------------------
log "сводка"
python3 - "$out" > $out/summary.md <<'EOF'
import re, sys, os, statistics as st
out = sys.argv[1]
L = lambda n: open(os.path.join(out, "logs", n), errors="replace").read() if os.path.exists(os.path.join(out, "logs", n)) else ""
ver = re.search(r'^version = "(.*)"', open("audiocore/Cargo.toml").read(), re.M).group(1)
print(f"# audiocore {ver}: the formats against their references\n")
print(f"Run: {os.path.basename(out)}. Logs: `{out}/logs/`.\n")
def rng(v, fmt="{:.1f}"):
    v = [x for x in v if x is not None]
    if not v: return "—"
    return fmt.format(min(v)) if min(v) == max(v) else (fmt + "–" + fmt).format(min(v), max(v))
# ffmpeg_compare lines
line = re.compile(r'^(ok  |DIFF) (\S+) \[(\w+) (\d+) Hz [\d.]+s\] length (\d+) vs (\d+) \(([+-]\d+)\)(?:, the file\'s \d+)?, lag (-?\d+), max (\S+), (exact|[\d.]+ dB), bit-exact ([\d.]+)%.*?×(\d+) real time \| seeks: (.*)$')
def decoders(text):
    rows = {}
    for l in text.splitlines():
        m = line.match(l)
        if m:
            ok, name, kind, rate, lo, lt, d, lag, mx, snr, exact, speed, seeks = m.groups()
            rows[name] = dict(ok=ok.strip() == "ok", kind=kind, snr=None if snr == "exact" else float(snr.split()[0]),
                              exact=snr == "exact", diff=int(d), lag=int(lag), speed=int(speed),
                              seeks_ok=sum(bool(re.search(r"exact ?,", x)) for x in seeks.split(";")),
                              seeks_at=sum(("lands +0 ms" in x or "lands" not in x) for x in seeks.split(";") if x.strip()),
                              seeks_n=len([x for x in seeks.split(";") if x.strip()]), seeks=seeks)
        m = re.match(r'^\s+(\S+): ours against (the reference|libopus|libvorbis): .*?, (exact|[\d.]+ dB)$', l)
        if m and m.group(1) in rows:
            rows[m.group(1)]["ref_" + m.group(2).split()[-1]] = None if m.group(3) == "exact" else float(m.group(3).split()[0])
        m = re.match(r"^\s+(\S+): FFmpeg(?:'s own)? against (the reference|libopus|libvorbis): .*?, (exact|[\d.]+ dB)$", l)
        if m and m.group(1) in rows:
            rows[m.group(1)]["ff_" + m.group(2).split()[-1]] = None if m.group(3) == "exact" else float(m.group(3).split()[0])
    return rows
d = decoders(L("decoders.log"))
groups = [("WAV", lambda n, r: r["kind"] == "wav"), ("FLAC", lambda n, r: r["kind"] == "flac"),
          ("MP3", lambda n, r: r["kind"] == "mp3"), ("Ogg Vorbis", lambda n, r: n.startswith("vorbis")),
          ("Ogg Opus", lambda n, r: n.startswith("opus")), ("AAC-LC (FFmpeg's encoder)", lambda n, r: n.startswith("aac"))]
print("## Streaming decoders\n")
print("| Format | Files | Against FFmpeg | Against the reference library (FFmpeg's own against it) | Length (frames off FFmpeg's) | Seeks bit for bit | Speed (native) |")
print("|---|---|---|---|---|---|---|")
for title, pick in groups:
    rs = {n: r for n, r in d.items() if pick(n, r)}
    if not rs: continue
    ex = sum(r["exact"] for r in rs.values())
    ff = "bit for bit" if ex == len(rs) else (f"{rng([r['snr'] for r in rs.values()])} dB" + (f" ({ex} bit for bit)" if ex else ""))
    lib = [r.get("ref_libvorbis", r.get("ref_libopus")) for r in rs.values() if ("ref_libvorbis" in r or "ref_libopus" in r)]
    flib = [r.get("ff_libvorbis", r.get("ff_libopus")) for r in rs.values() if ("ff_libvorbis" in r or "ff_libopus" in r)]
    libs = f"{rng(lib)} dB ({rng(flib)} dB)" if lib else "—"
    print(f"| {title} | {len(rs)} | {ff} | {libs} | {rng([abs(r['diff']) for r in rs.values()], '{:.0f}')} | {sum(r['seeks_ok'] for r in rs.values())} of {sum(r['seeks_n'] for r in rs.values())} | {rng([r['speed'] for r in rs.values()], '{:.0f}')}× |")
for title, log in [("AAC: FFmpeg's conformance samples (HE-AAC, PS)", "fate.log"), ("AAC: ISO/IEC 14496-26 streams", "iso.log"),
                   ("AAC: ISO streams, SBR and PS", "iso-sbr.log"), ("AAC: ISO streams at all rates", "iso-rates.log")]:
    rs = decoders(L(log))
    if not rs: continue
    refs = [r.get("ref_reference") for r in rs.values() if "ref_reference" in r]
    ffr = [r.get("ff_reference") for r in rs.values() if "ff_reference" in r]
    print(f"\n{title}: {len(rs)} files; against FFmpeg {rng([r['snr'] for r in rs.values()])} dB"
          + (f", against the reference waveforms {rng(refs)} dB (FFmpeg {rng(ffr)} dB)" if refs else "")
          + f"; {sum(r['ok'] for r in rs.values())} pass; speed {rng([r['speed'] for r in rs.values()], '{:.0f}')}×.")
t = L("dsd.log")
if t:
    print("\n## DSD\n")
    snr = [float(x) for x in re.findall(r"ours vs reference:.*SNR ([\d.]+) dB", t)]
    other = re.findall(r"^\s+(ffmpeg|mpv) vs reference:.*SNR ([\d.]+) dB", t, re.M)
    print(f"{len(snr)} files: ours against the exact filter {rng(snr)} dB; "
          + ", ".join(f"{w} {rng([float(s) for x, s in other if x == w])} dB" for w in ("ffmpeg", "mpv")) + ".")
t = L("dst.log")
if t:
    m = re.search(r"(\d+) streams, (\d+) differ", t)
    print(f"\nDST: {m.group(1)} streams, {m.group(2)} differ from the reference outputs." if m else "\nDST: see dst.log.")
t = L("ay-psg.log")
if t:
    print("\n## AY music\n")
    per = {}
    for name, n, k in re.findall(r"^(\S+): (\d+) frames, (\d+) differ", t, re.M):
        ext = name.rsplit(".", 1)[-1].lower()
        a = per.setdefault(ext, [0, 0, 0])
        a[0] += 1; a[1] += int(k) == 0; a[2] += int(n)
    print("Registers frame by frame against the reference's dumps (it makes none of `.ay` files and TurboSound — they are in the renders):\n")
    print("| Format | Files | All frames match | Frames |")
    print("|---|---|---|---|")
    for ext in sorted(per):
        a = per[ext]; print(f"| {ext.upper()} | {a[0]} | {a[1]} | {a[2]} |")
t = L("ymfm.log")
if t:
    same = re.findall(r"(\d+) chip samples the same", t)
    print(f"\nVGM against C++ ymfm: {len(same)} files, {sum(map(int, same))} chip samples the same"
          + ("." if "test result: ok" in t else " — the test FAILED, see ymfm.log."))
def renders(text):
    rows = []
    for l in text.splitlines():
        m = re.match(r"^(\S.*?)\t.*length ([\d.]+) / ([\d.]+) s, loudness ([\d.]+) of the reference, loudness follows it (-?[\d.]+|NaN) \(200 ms: (-?[\d.]+|NaN)\), waveform (-?[\d.]+|NaN) at lag (-?\d+), speed (\d+)x", l)
        if m:
            f = lambda x: float(x) if x != "NaN" else None
            rows.append(dict(name=m.group(1), lo=float(m.group(2)), lr=float(m.group(3)), loud=float(m.group(4)),
                             env=f(m.group(5)), env2=f(m.group(6)), wave=f(m.group(7)), speed=int(m.group(9))))
    return rows
for title, log in [("AY renders (the reference's test files)", "ay-render.log"), ("VGM, TFC, SAA renders", "chips-render.log"),
                   ("MIDI against FluidSynth", "midi.log")]:
    rs = renders(L(log))
    if not rs: continue
    print(f"\n{title}:\n")
    print("| File | Length (ours / reference) | Loudness | Follows (20 ms) | Follows (200 ms) | Waveform |")
    print("|---|---|---|---|---|---|")
    r3 = lambda v: "—" if v is None else f"{v:.3f}"
    for r in rs:
        print(f"| {r['name']} | {r['lo']:.2f} / {r['lr']:.2f} s | {r['loud']:.2f} | {r3(r['env'])} | {r3(r['env2'])} | {r3(r['wave'])} |")
rs = renders(L("modules.log"))
if rs:
    same = sum(abs(r["lo"] - r["lr"]) <= 0.05 for r in rs)
    within = sum(abs(r["lo"] - r["lr"]) <= max(1.0, 0.02 * r["lr"]) for r in rs)
    env = [r["env"] for r in rs if r["env"] is not None]
    env2 = [r["env2"] for r in rs if r["env2"] is not None]
    wave = [r["wave"] for r in rs if r["wave"] is not None]
    print(f"\n## Tracker modules\n\n{len(rs)} modules against the reference's renders: the length to 0.05 s in {same},"
          f" within 2% in {within}; the loudness follows it at a median of {st.median(env):.3f} (from {min(env):.3f}),"
          f" over 200 ms {st.median(env2):.3f} (from {min(env2):.3f}),"
          f" waveforms {st.median(wave):.3f}; speed {rng([r['speed'] for r in rs], '{:.0f}')}× (native).")
    by = {}
    for r in rs:
        by.setdefault(r["name"].rsplit(".", 1)[-1].upper(), []).append(r)
    print("\n| Format | Modules | Length to 0.05 s | Follows (20 ms), median | Follows (200 ms), median | Waveform, median |")
    print("|---|---|---|---|---|---|")
    for ext, v in sorted(by.items()):
        md = lambda k: st.median([r[k] for r in v if r[k] is not None]) if any(r[k] is not None for r in v) else float("nan")
        print(f"| {ext} | {len(v)} | {sum(abs(r['lo'] - r['lr']) <= 0.05 for r in v)} | {md('env'):.3f} | {md('env2'):.3f} | {md('wave'):.3f} |")
    worst = sorted(rs, key=lambda r: r["env"] if r["env"] is not None else -1)[:10]
    print("\nThe ten that follow it worst: " + "; ".join(f"{r['name']} {r['env'] if r['env'] is None else round(r['env'], 3)}" for r in worst) + ".")
EOF
log "готово: $out/summary.md"
