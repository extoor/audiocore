# audiocore: test results

**English** | [Українська](RESULTS.uk.md) | [Русский](RESULTS.ru.md)

How the engine's formats compare with reference decoders and players, file by file where
there are files. A record of measurements, not a specification: each section says when it
was run, against which version, and how to run it again (the commands are in
[README.md](README.md#tests)). The real files are not in the repository.

A full run of every format by one command: `utils/audiocore-results.sh` (described in
[utils/README.md](../utils/README.md)); its last run is the section *Full run* below. The
older sections are each format's own checks, kept for their detail.

## Summary

| Format | Reference | Result | Seeks | Speed (wasm) | Version, date |
|---|---|---|---|---|---|
| AAC-LC (ADTS, MP4) | FFmpeg | 136.8–138.0 dB, lag 0; MP4 length = the edit's | MP4: to the sample, bit for bit; ADTS: ±1 s | 225–1070× | 0.12.0, 06.12.2026 |
| HE-AAC (SBR) | FFmpeg | 127.9–129.7 dB, the same length | MP4: to the sample, bit for bit but for SBR's noise; ADTS: ±0.1 s | 105–115× | 0.12.0, 06.12.2026 |
| AAC Main, LTP, 960, CCE | ISO/IEC 14496-26 reference waveforms; FFmpeg | on a par with FFmpeg: Main 103.8–132.8 dB, LTP 123.5–129.7, 960 121.8–123.1, CCE 112.8–116.1 | MP4: to the sample, bit for bit | 137–458× (native) | 0.13.0, 12.12.2026 |
| HE-AAC v2 (parametric stereo) | FFmpeg | 131.6–132.5 dB, lag 0, the same length; phases (IPD/OPD), 20 and 34 bands | as HE-AAC | 128–209× | 0.12.0, 06.12.2026 |
| Ogg Vorbis | FFmpeg, libvorbis | 131 dB (FFmpeg and mpv against libvorbis 136 dB) | to the sample, bit for bit | 112–255× | 0.11.0, 06.12.2026 |
| Ogg Opus (SILK, CELT, hybrid), chained Ogg | libopus; FFmpeg | 71.5–84.4 dB, SILK bit for bit (FFmpeg's own 17–74); the same length | to the sample (SILK 70 dB) | 58–474× | 0.13.0, 12.12.2026 |
| DSD (DSF, DSDIFF) | exact f64 filter; FFmpeg, mpv | 122–124 dB (FFmpeg, mpv 107–110 dB) | to the sample, bit for bit | 25–36× (native) | 0.10.0, 06.12.2026 |
| DST (compressed DSDIFF) | ISO/IEC 14496-26 reference outputs; FFmpeg | all 21 streams bit for bit (FFmpeg 12) | by the index, to the sample, bit for bit | stereo 7×, 6 channels 2× | 0.13.0, 12.12.2026 |
| FLAC (16, 24 bits at 96 kHz, 5.1) | FFmpeg | bit for bit | to the sample, bit for bit (9 of 9) | 108–449× (native) | 0.13.1, 13.12.2026 |
| WAV (8–32 bits, float, mono, 5.1) | FFmpeg | bit for bit | bit for bit (15 of 15) | 1643–4113× (native) | 0.13.1, 13.12.2026 |
| MP3 (MPEG-1 CBR and VBR, MPEG-2, 2.5) | FFmpeg; `nanomp3::decode_all` | 119.8–121.0 dB, the same length; bit for bit with `decode_all` | by the bitrate, the samples bit for bit (12 of 12) | 608–3493× (native) | 0.13.1, 13.12.2026 |
| VGM (OPL, OPL2, OPL3) | C++ ymfm; reference renders | ymfm bit for bit (5 files, 5.3 million chip samples, 13.12.2026: `utils/ymfm-ref.sh`); renders of an OPL2 and an OPL3 piece: the length exact, the loudness follows at 0.965–0.969 (200 ms: 0.99), waves 0.62–0.83; OPL2 0.99 of the reference's level (twice ymfm's scale, after the run; was half); 3 OPL3 files from elsewhere: the length exact, the level 1.00, follows at 0.993–1.000 | from the start, silent | 46–74× (native) | 0.13.1, 13.12.2026 |
| TFC (2 × YM2203) | a reference render | the length to the frame, the level 0.99, the loudness follows at 0.98, the wave 0.65 | from the start, silent | 76× (native) | 0.13.1, 13.12.2026 |
| E-Tracker (SAA1099) | reference renders | 2 files: the length to the frame, the level 1.00–1.01, the loudness follows at 0.85–0.93 (the noise is random) | from the start, silent | 87–104× (native) | 0.13.1, 13.12.2026 |
| MIDI (SoundFont) | FluidSynth, the same SoundFont | the loudness follows at 0.95 (200 ms: 0.985), the wave 0.81; 11 real pieces 0.94–0.99 (200 ms: 0.96–1.00); octaves ~1 dB | the controllers, no notes | 85× (native) | 0.13.1, 13.12.2026 |
| Tracker modules (MOD, XM, S3M, IT) | reference renders | 328 (the library's and 30 S3M, IT, XM from elsewhere): the length to 0.05 s in 210, within 2% in 323; the loudness follows at a median of 0.88 (200 ms: 0.95); after the fixes that followed the run — `B00` with `D63`, ModPlug's IT levels, a held XM note — 5 MOD more than 2% short (see *Full run*) | inside the module | 30–276× (native) | 0.13.2, 13.12.2026 |
| AY: PT2, PT1, ST3, SQT, ASC, ST1, AS0, PSG, YM, VTX, AYC | register dumps of a reference player | every file (PT2 124, PT1 6, ST3 6, the rest 1–3) | to a frame | 29–75× (native) | 0.13.1, 13.12.2026 |
| AY: STP | the same | 88 of 89 files match (after the run; were 80: an ornament set without a note, a sample of 33 lines; `KSA-27.stp` 5 frames off) | to a frame | — | 0.13.1, 13.12.2026 |
| AY: PT3 | the same | 454 of 456 files match | to a frame | — | 0.13.1, 13.12.2026 |
| AY: STC | the same | 147 of 148 files match | to a frame | — | 0.13.1, 13.12.2026 |
| AY: PSG register dumps | the modules the dumps were made of; the reader of the reference dumps | 821 of 821 one-chip modules of the library bit for bit | to a frame, bit for bit | — | 0.13.0, 12.12.2026 |
| AY: `.ay` files (Z80 player) | the reference's register dumps and renders | registers: 2 files every frame (10 481 frames), the digitised one 147 of 6 909 frames off by one sample at the frame's edge; beepers' loudness follows at 0.994–0.995 | snapshot every 10 s | — | 0.13.0, 12.12.2026 |
| AY: YM, VTX, AYC dumps | the reference's register dumps and renders | 6 of 6 files, every frame (54 444); renders: loudness follows at 0.63–0.88 | — | — | 0.13.0, 12.12.2026 |
| AY: ST1, AS0 | the reference's register dumps | 4 of 4 files, every frame (29 184) | — | — | 0.13.0, 12.12.2026 |
| AY lengths | zxart.ee | 12 PT3 files (6 TurboSound) and 16 of other formats to 0.01 s | — | — | — |

A dash: not measured or not recorded.

## Full run (0.13.1, 13.12.2026)

`utils/audiocore-results.sh` on 30 s of music (`build/test-media/sound.mp3`) and the files
it finds; logs and the summary in `build/audiocore-results/20261213/`. The dumps and renders
of the reference are by zxtune123 as built on 12.12.2026. Speeds are native (x86-64).

- **Decoders against FFmpeg** (27 files made by FFmpeg's encoders): WAV and FLAC bit for bit,
  every seek bit for bit; MP3 119.8–121.0 dB, the same length, seeks bit for bit; Ogg Vorbis
  131.3–131.6 dB (FFmpeg's wrapper of libvorbis is 16-bit and its 5.1 is in another order:
  70–78 dB and 15 dB for FFmpeg's own decoder as for ours — the 131 dB against libvorbis
  itself are in the Ogg Vorbis section); Opus against libopus 78.5–82.6 dB, SILK bit for
  bit (FFmpeg's own decoder against libopus 16.3–82.4 dB); AAC-LC 137.6–137.9 dB, the length
  the file's (FFmpeg's up to 768 frames longer), MP4 seeks land on the sample but FFmpeg's
  encoder uses PNS, whose noise after a seek is another (21–29 dB), ADTS seeks by the
  bitrate (+172…+291 ms).
- **AAC conformance** (ISO/IEC 14496-26, 77 streams): against the reference waveforms
  103.8–131.6 dB, SBR and PS 95.9–127.5, all rates 112.8–132.8 — as FFmpeg's; 76 pass
  (the one left: FFmpeg itself 23 dB off the reference). FFmpeg's FATE samples: 5 of 5.
- **DSD**: 5 files of our modulator (DSD64–256, DSF and DSDIFF, the 48 kHz family) against the
  exact filter 119.5–121.5 dB; FFmpeg and mpv 105.3–109.8. **DST**: 21 streams of 21 bit
  for bit.
- **AY registers** frame by frame against the reference player's dumps, the whole library
  and the reference's test files: 844 files, 5.15 million frames; every file of PT2 (124),
  PT1, ST3, SQT, ASC, ST1, AS0, PSG, YM, VTX and AYC; PT3 454 of 456 (16 frames), STC 147 of
  148, STP 80 of 89 (1 034 frames: an ornament of two steps a frame out of phase where a
  row restarts it, e.g. `Spec19-5.stp` frames 4518–4523 — these dumps are of a newer build
  of the reference than the 05.12.2026 check; after the run 88 of 89: an ornament set
  without a note goes on from the old one's step, and a sample's 33rd line plays — the one
  left, `KSA-27.stp`, 5 frames where a sample is set without a note beside an envelope). `.ay` and TurboSound: the reference makes
  no dumps, their renders below.
- **AY renders** (the reference's 29 test files, Spectrum 128, AY): the lengths to the frame
  (`WeBberTS.pt3`, a Vortex TurboSound module, played its first chip's 66.1 s against
  75.9; after the run its longer chip's: 75.86 against 75.86); the loudness
  follows at 0.64–0.99 (200 ms: 0.76–0.99, median 0.94), ours 1.42–1.49 times louder; the
  waveforms low (0.04–0.96) as the noise and the phases differ.
- **VGM**: the reference's two samples are of the YM2612 (not played here); two pieces made
  by `utils/audiocore-vgm.py`, OPL2 (with drums) and OPL3: the length exact, the loudness
  follows at 0.965–0.969 (200 ms: 0.99), waves 0.62 and 0.83. OPL2 played at half the
  reference's level (ymfm's own scale for the OPL2); after the run OPL and OPL2 play at twice
  that (the chip's samples still ymfm's bit for bit): OPL2 0.987, OPL3 0.984. Three real OPL3 files (the examples of WAV2VGM, GPL-2.0, in
  `build/test-media/vgm-opl/`): the length exact, level 0.998–0.999, follows at 0.993–1.000
  (200 ms: 0.999–1.000), waves 0.41–0.61.
- **TFC** `unbeliev.tfc`: the length to the frame, level 0.99, follows at 0.98, wave 0.65.
  **E-Tracker** `axel`, `carillon`: lengths to the frame, level 1.00–1.01, follows at 0.85–0.93.
- **MIDI** (a piece made by the script, FluidR3_GM, FluidSynth's reverb and chorus off): the
  loudness follows at 0.95 (200 ms: 0.985), the wave 0.81; FluidSynth adds 3 s of release.
  Eleven real pieces (the Mutopia Project: Bach, Mozart, Beethoven, Chopin, Joplin, Vivaldi;
  `build/test-media/midi/`): follows at 0.94–0.99 (200 ms: 0.96–1.00), waves 0.51–0.97,
  FluidSynth's release 1.2–3.2 s longer; ours at 0.43 of FluidSynth's level with `-g 1.0`
  (in all twelve) — a choice of level, not a fault: FluidSynth's own gain is 0.2, `-g 1.0`
  (taken to compare the synthesis) is five times that and clips in 2 pieces of 5; ours is
  2.15 times FluidSynth's default, the peaks 0.17–0.62.
- **Tracker modules** (298 of the library; the figures below are after the fixes that
  followed the run, in our copies of xmrs and xmrsplayer): the length to 0.05 s in 197,
  within 2% in 293; the loudness follows at a median of 0.90 (200 ms: 0.95), the waveforms
  0.36. Fixed: `B00` and `D63` on one row (in ProTracker and FT2 `Bxx` clears the row a
  `Dxx` in a channel to its left set) — `pattern skank`, its vocal version and
  `hoffman_-_pattern_skank` ended at once, 9 modules in all ended at once or early, now all
  to the length; a held XM note faded out once its volume envelope reached its last point
  (`wiklund_-_hoffmans_potion.xm`: follows 0.38 → 0.60, its level 0.66 → 1.17 — evenly over
  the song: the XM level, other XM 0.61–0.95, is open). Open: 5 MOD more than 2% short
  (`the_speris_legacy_-_effects-2` 4.5 s of 65.3, `drop_the_panic` and its copy, `montage`,
  `agent_glitch`); `cardiax-mixed` and `teaser` still follow worst.
- **S3M, IT and more XM** (the library has none or few: 30 of The Mod Archive's most
  favoured, `build/test-media/modarchive/`; with the library's, by format):

  | Format | Modules | Length to 0.05 s | Follows (20 ms), median | Follows (200 ms), median | Waveform, median |
  |---|---|---|---|---|---|
  | MOD | 297 | 197 | 0.897 | 0.952 | 0.360 |
  | XM | 17 | 8 | 0.727 | 0.945 | 0.191 |
  | S3M | 9 | 4 | 0.686 | 0.910 | 0.284 |
  | IT | 5 | 1 | 0.732 | 0.903 | 0.361 |

  All 31 within 2% of the length (29 within 0.3 s). The S3M level 0.92–1.46 (median 1.01);
  IT 0.89–1.05: three IT of five were 2.1–2.9 times louder (`a-windf`, `surasshu_-_eek`,
  `beyond_the_network`) — files of ModPlug Tracker and ChibiTracker, which the reference
  plays at ModPlug's old mix levels (lower with more channels); now so do we.

## PSG (0.13.0, 12.12.2026)

A dump is played by the engine's own AY chain, so it is checked against the modules it can
be made of: `psg_plays_as_its_source` (tests/ay.rs, `AUDIOCORE_AY`) takes every frame's
registers of a module, writes them as a PSG dump (runs of frames without writes as 0xFE),
reads the dump back with the reader of the reference players' dumps (`psg_frames`) and
with `regdump`, and plays dump and module side by side. Every one-chip module of the library
— 821 (PT3, PT2, PT1, STC, ST3, STP, SQT, ASC; the 943 TurboSound files are left out: a
dump holds one chip) — the same samples bit for bit, from the start and after a seek to a
third of the piece; the length to the frame. A dump with `PSG` at its start plays whatever
its name says. A dump of the reference player's own (`Illusion.psg` of its test files):
the same registers in all 10 078 frames.

## AY files (0.13.0, 12.12.2026)

`.ay` files carry their own player, Z80 code; it runs on our Z80 as the format describes.
Register dumps of the reference (its test files' frame-by-frame dumps): a beeper piece
(`1bit_mod`, 4 146 frames) and `SongInLines5` (an AY player, 6 335) — every frame; `AYMD39`
(digitised sound, up to 241 writes a register a frame) — 147 of 6 909 frames differ, each
by one sample landing on the other side of a frame's edge. Renders against the
reference's (`examples/ay_render.rs`, Spectrum 128, 44.1 kHz), all ten test files: the
lengths to the frame; how the loudness follows the reference's, 20 ms by 20 ms — the
beeper pieces of DiHalt 2010 0.994–0.995 (the waveforms 0.87–0.91; `1bit_mod`, all one
loudness, its waveform 0.90), `AYMD39` 0.951 (waveform 0.959),
the chip-only ones 0.61–0.85 as PT3 and STC files of the reference (0.82, 0.82: the
chips' noise generators and phases differ, not the notes). Our output is 1.28–1.45 times
louder, as with every AY format. Speed in WebAssembly: 25–41 times real time, a read of
128 frames at most 3.8 ms (the processor's work spread over the frame), a seek forward
to the end 0.2–1.6 s, back — from a snapshot, 0–0.13 s.

## YM, VTX, AYC (0.13.0, 12.12.2026)

The reference's test files (two of each): the registers frame by frame against its
dumps (`check/ref` and `--convert mode=psg`, test `matches_psg_dumps`) — every frame of
all six. Renders against its own (`ay_render`): the lengths to the frame; the loudness
follows the reference's at 0.63–0.82 on an AY, YM and VTX at 0.71–0.88 with both on a
YM2149; the waveforms 0.11–0.62 at one lag (12–33 samples), as with the other AY formats.
YM2/YM3 files name no clock: ours is the Atari ST's 2 MHz, the reference's the
Spectrum's (with it set to 2 MHz the waveform follows ours better: 0.04 → 0.11).

## DST (0.13.0, 12.12.2026)

`examples/dst_compare.rs` against the reference outputs of the MPEG-4 conformance
streams (ISO/IEC 14496-26, `DST_*_064`: DSD64, the DST frames in MP4, and the same frames
decoded); FFmpeg 7.1.6 on the same streams as DSDIFF files.

| streams | channels | frames | ours | FFmpeg |
|---|---|---|---|---|
| `DST_00_*` | 1, 2, 3, 4, 5, 6 | 400 | bit for bit | bit for bit |
| `DST_01_*` (segments) | 2, 5, 6 | 200, 100, 100 | bit for bit | differs, no error |
| `DST_02_*` (segments) | 2, 5, 6 | 600 | bit for bit | 95% of frames "not yet implemented" |
| `DST_03_*` | 2, 5, 6 | 300 | bit for bit | bit for bit |
| `DST_04_*` | 2, 5, 6 | 400 | bit for bit | bit for bit |
| `DST_06_*` (frames stored plain among them) | 2, 5, 6 | 500 | bit for bit | 1–2 frames rejected |

Then each stream as a DSDIFF file (`FRTE`, a `DSTF` chunk a frame, a `DSTI` index) and its
reference as plain DSDIFF, both through the engine's DSD stream: the same PCM bit for bit,
from the start and after seeks to three frames — from the index's place, from 100 bytes
before it (the stream finds the frame) — and the length to the frame. Without an index
the place is guessed by the average frame: in these streams 25 frames (0.3 s) off at most,
2 s in `DST_06` (long silence stored plain); the time shown is off as much. In headless Chromium (player 0.24.0):
the format line `DFF DSD64 2.8224 MHz Stereo DST`, the length from `FRTE`, seeks through
the index (one request of 12 bytes) and without one.

Speed (one core of a Xeon E5-2687W, 3.1 GHz): native 9–19 times real time for 1–2
channels, 3–5 for 5–6; WebAssembly (the whole stream to 88.2 kHz) 7 in stereo, 2 for 6
channels (plain DSD 41). A frame is decoded in pieces of 512 bytes a channel: the
worklet's read of 128 frames takes under 1 ms (99.9%), 6 channels too. The module grew by
34 KB (gzip 10.5 KB).

## Ogg Opus and chained Ogg files (0.13.0, 12.12.2026)

`ffmpeg_compare` against libopus, Xiph's reference library (FFmpeg's `libopus` decoder),
and FFmpeg's own Opus decoder; files encoded by libopus from music (30 s, but where
said). The decoder is opus-pure's (a port of libopus); on the RFC 8251 test vectors its
final range is the reference one on all 21,875 packets.

| file | ours vs libopus | FFmpeg's own vs libopus |
|---|---|---|
| stereo 128 kbit/s | 84.4 dB | 73.2 dB |
| stereo 64 kbit/s | 79.1 dB | 46.3 dB |
| stereo 256 kbit/s, 60 ms frames | 82.2 dB | 74.2 dB |
| stereo 24 kbit/s (hybrid) | 81.3 dB | 25.0 dB |
| mono 12 kbit/s, 16 kHz (SILK) | bit for bit | 17.4 dB (a sample late) |
| 5.1, 256 kbit/s | 71.5 dB | 70.4 dB |
| 0.3 s on one page | 83.6 dB | 69.2 dB |
| two chained links | 83–85 dB against each link apart | — |

The same length to the frame and no lag everywhere (the pre-skip and the end cut by the
granule positions; one page of 0.3 s too). The chained files — two links of Opus, and two
of Vorbis — against their links decoded apart: Opus 83–85 dB a second, Vorbis 77–83 (as
libvorbis). Seeks at 25, 50 and 80%, the bytes from 4 s before the time: the same samples
but one of SILK at 70 dB (its decoder converges slower); with 2 s, a 5.1 file's seek
landed on a page 6 ms before the time (its pages last up to 2 s) and was off for half a
second — hence 4. Speed (WebAssembly, opus-pure built for size): 155–264 times real time
in stereo, SILK 474, 5.1 58. The module grew by 195 KB (gzip 80 KB); built for speed it
is 70 KB more and 15–20% faster.

## AAC against the conformance references (0.13.0, 12.12.2026)

The MPEG-4 Audio conformance bitstreams (ISO/IEC 14496-26, publicly available) with their
reference waveforms (24-bit, SBR: the high-quality decoder's, PS: the unrestricted one's),
ours and FFmpeg 7.1's against them (`AUDIOCORE_REF_WAV`, `ffmpeg_compare`; SNR in dB).

| Streams | Tools | Ours | FFmpeg |
|---|---|---|---|
| al00–al06, al14, al16, al17 | AAC-LC | 108.9–131.3 | 106.4–131.0 |
| al03_44 | LC | 122.0 | 23.1 |
| al07 (12 rates) | CCE | 112.8–116.1 | 112.8–117.4 |
| al08_44 (pair f13/f14) | LC, 5 channels | 126.8 | — |
| al04sf (12 rates) | 960-sample frames | 121.8–123.1 | 121.8–123.2 |
| am00 (12 rates) | Main | 131.6–132.8 | 132.0–133.3 |
| am01–am07 (44.1 kHz) | Main | 103.8–124.3 | 103.8–124.1 |
| ap01–ap05 | LTP | 123.5–129.7 | 123.6–130.6 |
| al_sbr_qmf, s, gh (48 and 44.1/32 kHz) | SBR | 120.1–127.5 | 120.1–127.6 |
| al_sbr_e (48, 32 kHz) | SBR, envelopes | 117.1–118.5 | 124.2–126.6 |
| al_sbr_i (48, 44.1 kHz) | SBR, inverse filtering | 122.5–125.7 | 124.1–127.6 |
| al_sbr_ps_00–06 | HE-AAC v2 | 95.9–122.6 | 95.9–122.7 |

- al18 and al19 (−3 dB for both decoders): their reference is another signal.
- `al_sbr_e`: the noise table's imaginary parts are of 16 bits (PacketVideo's data, the
  only one under a licence we take), within 2·10⁻⁴ of the standard's; the noise of the
  high band is off by that, 7–8 dB below FFmpeg in the loudest frames.
- 960-sample frames with SBR and PS (`al960_sbr_*`, DAB+): no reference waveform. FFmpeg
  7.1 does not decode SBR there (the core only); faad2 2.11.2 does, but rounds the
  envelope borders of 15 time slots down (0, 7, 15), where fdk-aac's tables and FFmpeg's
  newer code have 0, 8, 15 (as ours). Against faad2: the QMF test 129.7 dB, sinusoids
  102.3; where its borders differ, 25–70 dB.
- Main after a seek: the predictors forget slowly and the encoders of these streams don't
  reset them, so a seek decodes 256 frames (~6 s) first: then bit for bit on every stream
  (48 frames left 34–78 dB).
- Fixed on the way (1024-sample SBR too): the low band above the last frame's kx is not
  kept, and the noise starts over with new band tables: `al_sbr_gh` 44.5 → 127.5 dB.
- Speed (native, one core): AAC-LC 850×, Main 356–458×, LTP 363×, CCE 137–214×, SBR and
  PS 124–316×. The module (all formats) 1 400 517 → 1 424 085 bytes (+23.6 KB, gzip −9
  +9.3 KB).

## AAC (0.12.0, 06.12.2026)

The engine's own AAC decoder (`src/aac.rs`, `src/mp4.rs`; SBR `src/sbr.rs`, parametric
stereo `src/ps.rs`) against FFmpeg 7's native AAC decoder, by `cargo run --release -p
audiocore --example ffmpeg_compare -- <file>`: the file in 64 KB chunks, stereo (mono
doubled, of more channels the front pair), aligned by a lag search, then three seeks
against the engine's own whole decode.

Files: music encoded by FFmpeg's AAC encoder (30 s unless said; `tools` with intensity
and M/S stereo forced, `s96pns` with noise substitution, `fast` with `moov` before the
samples, the rest with `moov` after them), and the AAC conformance streams of the FFmpeg
test suite (FATE, `al*`, `am00`, `ct_faac`, `foo`, `id3v2`, `sbr_edit_end`; `cm48.aac` and
`ps04.aac` are ADTS copies of `al_sbr_cm_48_2` and `al_sbr_ps_04_new`).

| File | Kind | Ours vs FFmpeg | Length (ours / FFmpeg / the file's) | Seeks |
|---|---|---|---|---|
| s64.m4a | 64 kbit/s, 44.1 kHz | 137.5 dB, lag 0 | 1323000 / 1323008 / 1323000 | +0 ms, bit for bit |
| s128.m4a | 128 kbit/s | 137.4 dB | 1323000 / 1323008 / 1323000 | +0 ms, bit for bit |
| s256.m4a | 256 kbit/s | 137.2 dB | 1323000 / 1323008 / 1323000 | +0 ms, bit for bit |
| fast.m4a | `moov` first | 137.4 dB | 1323000 / 1323008 / 1323000 | +0 ms, bit for bit |
| tools.m4a | IS and M/S | 137.4 dB | 1323000 / 1323008 / 1323000 | +0 ms, bit for bit |
| s96pns.m4a | PNS | 137.4 dB | 1323000 / 1323008 / 1323000 | +0 ms, another noise (23 dB) |
| mono.m4a | mono, 22.05 kHz, 10 s | 137.2 dB | 220500 / 221184 / 220500 | +0 ms, bit for bit |
| r22.m4a | 22.05 kHz | 137.4 dB | 661500 / 661504 / 661500 | +0 ms, bit for bit |
| r48.m4a | 48 kHz | 137.6 dB | 1440000 / 1440768 / 1440000 | +0 ms, bit for bit |
| s51.m4a | 5.1, 48 kHz, 10 s | 137.5 dB | 480000 / 480256 / 480000 | +0 ms, bit for bit |
| short.m4a | 0.3 s | 137.4 dB | 13230 / 13312 / 13230 | +0 ms, bit for bit |
| s128.aac | ADTS | 137.4 dB | 1324032 / 1324032 | +47…59 ms, bit for bit from there |
| al04_44.mp4 | conformance | 137.0 dB | 363520 / 363520 / 363520 | +0 ms, bit for bit |
| al05_44.mp4 | conformance | 137.2 dB | 327680 / 327680 / 327680 | +0 ms, bit for bit |
| al06_44.mp4 | conformance | 137.2 dB | 363520 / 363520 / 363520 | +0 ms, bit for bit |
| al17_44.mp4 | two SCE, PCE | 137.2 dB | 330752 / 330752 / 330752 | +0 ms, bit for bit |
| al18_44.mp4 | mono, PNS, 65 s | 136.8 dB | 2880512 / 2880512 / 2880512 | +0 ms, another noise |
| al22_chCfg0PCE_44.mp4 | channels by PCE | 137.5 dB | 53248 / 53248 / 53248 | +0 ms, bit for bit |
| foo.aac | ADTS | 137.6 dB | 87040 / 87040 | +0…45 ms |
| id3v2.aac | ADTS, ID3v2, VBR | 138.0 dB | 239616 / 239616 | +24 ms … −997 ms |
| ct_faac-adts.aac | ADTS, FIL first | 137.7 dB at lag 1024 | 881664 / 880640 | −302 … −734 ms |
| aac-sce-in-stereo.mp4 | SCE in a stereo stream, PNS | — (FFmpeg: left only, ours both) | 220500 / 221184 / 220500 | +0 ms, another noise (85 dB) |
| al07_96.mp4 | CCE, 96 kHz | 137.5 dB (0.13.0) | 798720 / 798720 / 798720 | +0 ms, bit for bit |
| al15_44.mp4 | CCE | 103.4 dB (0.13.0) | 133120 / 133120 / 133120 | +0 ms, bit for bit |
| al04sf_48.mp4 | 960-sample frames | 135.1 dB (0.13.0) | 370560 / 370560 / 370560 | +0 ms, bit for bit |
| am00_88.mp4 | AAC Main | 138.1 dB (0.13.0) | 5781504 / 5781504 / 5781504 | +0 ms, bit for bit (256 frames decoded first) |
| al_sbr_cm_48_2.mp4 | HE-AAC (SBR), stereo, 48 kHz | 127.9 dB, lag 0 | 1544192 / 1544192 / 1544192 | +0 ms, bit for bit; at 25 s another noise (28.7 dB) |
| cm48.aac | the same as ADTS | 127.9 dB | 1544192 / 1544192 | +43…64 ms, bit for bit from there; at 25 s another noise |
| sbr_edit_end.mp4 | HE-AAC, an edit list, 1.1 s | 129.7 dB at lag −128 | 50634 / 51200 / 50634 | +0 ms, bit for bit |
| al_sbr_ps_04_new.mp4 | HE-AAC v2, 20 bands, IPD/OPD | 132.5 dB, lag 0 | 217088 / 217088 / 217088 | +0 ms, bit for bit |
| ps04.aac | the same as ADTS | 132.5 dB | 217088 / 217088 | +72…120 ms, bit for bit from there |
| al_sbr_ps_06_new.mp4 | HE-AAC v2, 10 bands, then 34 | 131.6 dB, lag 0 | 434176 / 434176 / 434176 | +0 ms, bit for bit |

- 136.8–138.0 dB is the level of float rounding: the largest difference is 2–5·10⁻⁷ of
  full scale, and 21–32% of the samples are equal bit for bit.
- FFmpeg does not trim the end of an MP4 file to its edit list: it gives 4–768 frames
  more than the file says. Ours is the edit's length exactly (gapless).
- ADTS has no index: a seek takes the bytes at the average bitrate, so it lands as near
  as the bitrate is constant. `ct_faac-adts`: FFmpeg drops the first frame (it starts with
  a FIL element), ours plays it; the rest is the same.
- PNS noise is the same as FFmpeg's in a decode from the start (the same generator and
  seed); after a seek the generator is elsewhere, so the noise bands differ.
- HE-AAC: SBR's noise and sinusoids come from generators that run on from the stream's
  start; a seek decodes from 48 frames before the time (SBR's headers and time-coded
  envelopes need them), so the samples are the same as from the start but where SBR adds
  noise (as PNS). FFmpeg's `sbr_edit_end` is 128 frames off ours and 566 longer (it does
  not trim the end); ours is the edit's length exactly.
- HE-AAC v2: the full parametric stereo, checked against FFmpeg: 20 and 34 stereo bands
  (the hybrid filters split the QMF bands 0–2 into 10 bands, or 0–4 into 32), parameters
  of another count mapped onto them, the band set switched mid-stream (`al_sbr_ps_06`:
  10 bands, then 34), the phase differences (IPD/OPD) smoothed over three frames. The
  difference is float rounding, as SBR's. The baseline decoder (20 bands, no phases),
  before it: `al_sbr_ps_04` 11.1 dB, `al_sbr_ps_06` 27.6 dB.
- `cargo test --release -p audiocore --test aac` (`AUDIOCORE_AAC`): the 30 playable files
  above, the length, nine seeks each, 200 damaged and cut copies each without a panic.

Size of the WebAssembly module (`cargo build --release --target wasm32-unknown-unknown`,
LTO, one codegen unit, stripped; gzip -9; a format left out with the Cargo features, see
the README):

| | bytes | gzip |
|---|---|---|
| 0.11.0 (without AAC) | 1,262,026 | 485,902 |
| 0.12.0, all but `aac` | 1,260,191 | 485,707 |
| 0.12.0, all, AAC-LC only | 1,315,481 | 508,119 |
| 0.12.0, all, with SBR and the baseline PS | 1,386,877 | 540,792 |
| 0.12.0, all, with SBR and the full PS | 1,400,525 | 546,257 |
| AAC-LC (all against all but `aac`) | +55,290 | +22,412 |
| SBR and the full PS on top | +85,044 | +38,138 |
| the full PS against the baseline | +13,648 | +5,465 |

In the player (headless Chromium): an MP4 file with `moov` at the end plays from the
first request on, its tags come by one more request for the tail, a seek lands on the
time, the next track follows gapless; an ADTS file's length is estimated by the bitrate
of its first 64 frames (30.86 s for 30.02 s), a seek takes the bytes at that bitrate.

In the player too: HE-AAC in MP4 and ADTS plays and seeks; the format line of an
implicitly signalled stream (ADTS, or MP4 without the extension: the header says AAC LC
at the core's rate) is put right once the engine finds SBR and PS (`HE-AAC v2  32 kbps
32 kHz  Stereo`; `al_sbr_ps_06`: when its parametric stereo starts, at 3.4 s).

Decoding speed (WebAssembly in Node, 128-frame reads, one core): stereo 287–403 times
real time, 5.1 225–231, mono (al18) about 1070; HE-AAC stereo 103–115, HE-AAC v2 128–209
(the baseline PS, measured alongside: 149–230; the 6.8 s `al_sbr_ps_04` is the slower end).

## Ogg Vorbis (0.11.0, 06.12.2026)

`ffmpeg_compare` against FFmpeg's Vorbis decoder and against libvorbis (`$VORBIS_REF`).
Files: 30 s at quality 0, 5 and 10, 5.1 at 48 kHz, mono at 22 kHz, 0.3 s. The same length
to the frame and no lag; 131 dB against FFmpeg and against libvorbis (the largest
difference 4·10⁻⁷); FFmpeg and mpv against libvorbis 136 dB. Seeks at 25, 50 and 80% land
on the frame with the same samples. Speed (WebAssembly): 210–255 times real time, 5.1 112.
The module grew by about 88 KB.

## DSD (0.10.0, 06.12.2026)

`examples/dsd_compare.rs`: test files by our own fifth-order modulator from music
(`examples/dsd_encode.rs`), 20 s; the reference filters the bits in f64 (140 dB) straight
to 44.1 kHz, every decoder is brought there by the engine's converter.

| | ours vs reference | FFmpeg, mpv vs reference |
|---|---|---|
| DSD64 | 122 dB | 107–110 dB |
| DSD128 | 123 dB | 107–110 dB |
| DSD256, DSD512 | 124 dB | 107–110 dB |
| DSD64, 48 kHz family | 122 dB | — |

The same gain and length to the frame; FFmpeg's 96-tap filter droops −0.00025 dB at
15 kHz. Speed (native, one core): DSD64 36 times real time, DSD128 25.

## FLAC, WAV, MP3

`ffmpeg_compare`: FLAC and WAV (8 to 32 bits, float, mono, 5.1) bit for bit, seeks land on
the sample. MP3 (MPEG-1, -2, -2.5, CBR and VBR): the same length, the difference at the
level of rounding (above 120 dB); the streaming decoder is bit for bit with
`nanomp3::decode_all` whatever the chunk sizes (`tests/mp3_stream.rs`).

## Chips and synthesizers

- VGM (OPL, OPL2, OPL3): the chip emulation bit for bit with C++ ymfm driven the same way
  (`matches_ymfm_bit_for_bit`); against a reference render the same level and wave
  (correlation ~0.9).
- TFC: against a reference render (`examples/tfc_render.rs`) the length to the frame, the
  level to 1%, the loudness over time 0.99, the wave 0.95.
- E-Tracker (SAA1099): against a reference render (`examples/saa_render.rs`) the length to
  the frame, the pitches, the loudness over time 0.96 (the noise is random).
- MIDI: against FluidSynth with the same SoundFont the loudness over time 0.98–0.99, the
  octaves' balance about 1 dB. SoundFont parts downloaded for a song: about 3.2 MB of
  GeneralUser GS (32 MB), 10.6 MB of FluidR3_GM (148 MB).

## AY music

Frame by frame, the registers against reference dumps (`matches_psg_dumps`,
`AUDIOCORE_AY_PSG`): STP, PT2, PT1, ST3, SQT and ASC — every file of the library; PT3 —
447 of 452; STC — 145 of 146 (05.12.2026; the full run of 13.12.2026, on dumps of a newer build of the reference: STP 80 of 89 — 88 after the fixes that followed it, PT3 454 of 456, STC 147 of 148). Lengths against zxart.ee to a hundredth of a second: 12 PT3
files (6 TurboSound) and 16 of the other formats.
