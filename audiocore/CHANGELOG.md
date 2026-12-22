# Changelog

All notable changes to audiocore, the text player's audio engine. Versions follow
[Semantic Versioning](https://semver.org/): MAJOR for incompatible changes to the exported
WebAssembly functions (the worklet depends on them), MINOR for new features (formats,
functions), PATCH for fixes. The version is the one in `Cargo.toml`; CI checks that this
file starts with it and that a change to the crate raises it.

## 0.22.0

- `sf2::Font`: a SoundFont in parts for any program with the engine, not only the web page: what a MIDI piece still
  wants of the file (`want`), its bytes as they come (`give`), a limit of what is kept between the pieces
  (`Font::keeping`). It was a part of the WebAssembly functions, which use it now; they are the same. A part given is
  looked up among the samples asked for, not among all the piece's notes again.

## 0.21.0

- The resampler (`resample::Resampler`) is better and has three qualities
  (`resample::Quality`): best, the default (Kaiser window for 170 dB, flat to 95% of the
  lower Nyquist frequency), high (120 dB, 90%: the old figures) and fast (90 dB, 80%).
  The ratio of the two rates is reduced, and each phase an output frame can fall on gets
  its own row of taps, exactly; only a ratio with more phases than the table holds (4 MB of
  f64: a chip's odd rate) interpolates between rows, as all ratios did before. The taps and
  sums are f64, four sums interleaved; `read64` gives the output in f64, for a device's
  24 or 32 bits. Measured against the old resampler: the error of a tone in the passband is
  150–154 dB below it (was 110–134; the f32 input itself limits it), and an alias of
  22.5–30 kHz is at −165 … −169 dBFS (was −133 … −148). Against soxr (very high quality,
  95% passband, through FFmpeg), a DAB+ station from 48 to 44.1 kHz differs by 134 dB and
  is the same length and frame for frame in time.
- Its cost, one core, 20 s of stereo (`examples/resample_speed.rs`): natively best takes
  0.11–0.20% of real time (the old one 0.17–0.27%), so it is faster; in WebAssembly
  (Node, the same code the worklet runs) best takes 3.5% (44.1↔48 kHz) to 7.6%
  (96 → 44.1 kHz), high 1.6–2.7% (the old one 1.6–2.9%), fast 0.7–1.2%.
- `rs_quality(q)`: the quality of the converters `rs_new` makes from then on (0 best, 1
  high, 2 fast).

## 0.20.0

- AAC in LOAS/LATM (`.loas`, `latm`): the sync stream DAB+ radio is relayed in. Its config
  is in the stream, so the 960-sample frames, SBR and PS are told (ADTS cannot say 960);
  `aac_new` tells it by its first bytes, as ADTS and MP4. Mux versions 0 and 1, one
  program of one layer, any subframes, payload lengths in bytes; a stream joined in the
  middle starts at the first frame with the config; seeks as ADTS (by the bitrate, SBR's
  frames before asked for). The same frames in LOAS and in MP4 decode bit for bit alike.
- `Config::read`: the AudioSpecificConfig from a bit reader (LATM version 0 gives no
  length); GASpecificConfig's `extensionFlag3` is read when the extension flag is set.
- `bitrate` of a stream of 960-sample frames counts 960 a frame, not 1024.

## 0.19.0

- `dsd::Filter` and `dsd::RawPcm::with`: DSD made PCM with a choice of how the top of the
  band rolls off — three choices, each on its own, eight filters (`Filter::all`; names
  `sharp`, `soft-minimum`, `wide-soft-minimum` …, `Filter::parse`), and `Filter::at` says
  what of one works at a rate.
  - Sharp or soft. Sharp is what it was (bit for bit): flat to 40 kHz, nothing from 48.2.
    Soft: flat to 22.05 kHz, nothing from 66.15, its ringing three times shorter (±96 µs,
    not ±300); at 44.1/48 kHz it is sharp.
  - Linear or minimum phase. Minimum has the linear one's magnitude (within 0.001 dB) and
    no ringing before a sound; it is made by the real cepstrum on a fine grid (its own FFT)
    at the start of a stream.
  - Normal or wide: at 176.4 kHz and up, from DSD128, the steep part an octave up. DSD256
    and up: flat to 80 kHz, nothing from 96.4 (soft: 44.1 and 132.3) — the last halving
    stops at twice the stream's rate. DSD128: a lowpass at 176.4 kHz after it, flat to
    50 kHz, nothing from 60 (soft: 35 and 75). DSD64's noise rises from 25–30 kHz: no
    wide there.
  It is the step holding the steep part that differs; all keep 120 dB (119.3–123.4
  measured). Cost, % of an x86 core: DSD512 to 88.2 kHz — sharp 14.2, soft 13.9,
  minimum 15.4; to 352.8 kHz — 16.4, wide 18.1, wide minimum 20.1; DSD128 to 352.8 kHz —
  5.3, wide 8.4. The PCM read (`DsdPush::read`, the player in the browser) stays sharp
  and carries none of the others (the WebAssembly module: +1.2 KB).

## 0.18.1

- The pushed streams (FLAC, WAV, DSD, Ogg, AAC) let go of the bytes they decoded once they
  are past half the buffer, not every megabyte: with much held ahead (quasar-sink: up to
  128 MB of DSD512) each megabyte moved all the rest — 2.6 s of a core in 45 s of DSD512.

## 0.18.0

- `dsd::RawPcm::at` (instead of `halved`): DSD to PCM at the stream's rate times 2, 4, 8 or
  16 too (up to 1411.2 kHz), by half-band doublings after it (120 dB): the band to 40 kHz
  flat, nothing from 48.2 kHz on — the stream's frames themselves every 2ⁿ-th, DSD's noise
  above the audio band left out. DSD512 to 1411.2 kHz costs 15.5% of an x86 core (88.2 kHz:
  12.2%).

## 0.17.0

- `dsd::RawPcm::halved`: the same filters at the stream's rate halved (44.1 or 48 kHz), flat
  to 0.4535 of that rate — quasar-sink's DSD to PCM for a device that takes neither DSD nor
  88.2 kHz. `RawPcm::push` takes any pieces (a pair split between two was misread).

## 0.16.0

- `dsd::RawPcm`: DSD as it is (the byte pairs `DsdPush::read_raw` gives) to PCM by the same
  filters as the PCM read, no delay — quasar-sink's feed of the player's analyzer beside a
  DAC that gets the bits themselves (DSD64 at 3% of an x86 core, DSD512 at 15%).

## 0.15.0

- The streams fed as they download (FLAC, WAV, DSD, Ogg, AAC, VGM) behind one public trait,
  `push::Push`, for a native output as for the worklet: `quasar-sink` answers the page with
  the very numbers the worklet does. New in it: `bits`, the source's integer sample width
  (FLAC, PCM WAV; 0 for lossy and floating point). `VERSION`, the engine's version. The
  WebAssembly module is the same functions (no change for the site).
- `DsdPush::raw_starting_at` takes `skip` in frames, as `starting_at` and the worklet's
  `open` do (it was bytes of a channel): a seek opens a stream as it is with the page's
  numbers unchanged. Checked as before (`as_it_is_bit_for_bit`).

## 0.14.0

- DSD as it is (`dsd::DsdPush::raw`, `raw_starting_at`, `read_raw`), for an output that
  sends DSD on bit for bit (native DSD or DoP): no filters, the first two channels' bytes
  interleaved, a byte's highest bit first (DSF blocks and bit order undone, DST decoded);
  a seek from a seek unit and a byte count is exact to the byte. Native only for now (the
  coming `quasar-sink`); the WebAssembly functions are unchanged. Checked: DSF, DSDIFF
  and DST in pieces of any size and with seeks (`as_it_is_bit_for_bit`), and real DSF from
  DSD64 to DSD512 against an independent reader: the same bytes.

## 0.13.4

- Tracker modules, in our copy of xmrs (`bc95f27`): loading takes less memory again — IT
  rows are unpacked at the width the module uses (not 64 channels and cut afterwards), the
  loader hands its patterns to the import instead of copying them, and the import grid holds
  only the patterns an order list names and the channels with anything in them:
  `beyond_the_network.it` 111 → 76 MB, a 40 KB S3M 39.5 → 15.7 MB, XM 38–47 → 35–43 MB.
  All 301 modules at hand (MOD, XM, S3M, IT) load the same as before.

## 0.13.3

- Tracker modules, in our copy of xmrs (`e6cff87`): an IT module's patterns are cut to the
  channels it uses as it loads (xmrs widened every row to 64 channels and kept all patterns
  so at once): `beyond_the_network.it` (4.5 MB) took 270 MB, now 111; the module played is
  the same. The site's scan read it too, and the application ran out of memory on it.

## 0.13.2

- Tracker modules, in our copies of xmrs (`87002b4`) and xmrsplayer (`490d3c7`), branch
  `podcast-site`: `B00` and `D63` on one row — in ProTracker and FT2 a `Bxx` clears the row
  a `Dxx` in a channel to its left set (`position_jump_resets_break_row`): 9 modules ended
  at once or early, now all to their length; IT of ModPlug Tracker and ChibiTracker at the
  old ModPlug mix levels, lower with more channels, as the reference plays them (were 2.1–2.9
  times louder, now 0.89–1.05); an XM note held on its volume envelope's last point no longer
  fades out (`wiklund_-_hoffmans_potion.xm` follows the reference 0.38 → 0.60).

## 0.13.1

- `examples/render.rs`: any synthesised format (modules, AY music, VGM, TFC, E-Tracker,
  MIDI on a SoundFont) rendered as the player hears it, at 44.1 kHz, and against a
  reference WAV: the lengths, the loudness, how it follows the reference's in 20 and 200 ms
  blocks (each about its own mean: a chip's DC wanders with its volume), the waveforms'
  correlation at the best lag, the speed. `utils/audiocore-results.sh` runs it with every
  other comparison for RESULTS.md.
- PT3: the length of a Vortex Tracker TurboSound module (one module, byte 98) is its
  longer chip's: `WeBberTS.pt3` played its first chip's 66.12 s, the reference 75.86 (the
  second chip's). `02TS`/`03TS` files keep the first chip's, as the reference plays them
  (checked on the library's 940 TurboSound modules: the 36 whose chips differ in length,
  4 of Vortex's form, all now as the reference).
- STP: an ornament set without a note goes on from the old one's step instead of starting
  over (a step beyond a shorter new ornament's end adds nothing, then its loop), and a
  sample of 33 lines or more plays its 33rd line (the cursor reaches 128, which counted as a
  silent channel): against the reference's register dumps 88 of 89 files match (were 80).
- VGM: OPL and OPL2 at twice ymfm's output scale (their output is shifted down a bit more
  than the OPL3's): an OPL2 piece played at half the reference render's level, now 0.99;
  the chip's samples are still ymfm's bit for bit (`matches_ymfm_bit_for_bit` scales back).

## 0.13.0

- AAC Main: backward-adaptive prediction (the lattice predictors of every line, rounded
  as the standard asks, reset groups, the TNS of order 20), and a seek decodes 256 frames
  first: the predictors forget slowly, then the samples are the same as from the start.
- AAC LTP: long-term prediction from the last frames' output (a forward MDCT of the
  windowed prediction, TNS on it, the bands the stream picks), a seek starts 48 frames
  before.
- 960-sample frames (`frameLengthFlag`, DAB+): their band tables, windows and the
  IMDCT/MDCT of 1920 and 240 (a mixed-radix FFT), SBR of 30 QMF slots (15 time slots, the
  envelope borders rounded) and parametric stereo over them.
- Coupling channels (CCE): dependent ones before or after TNS (their own TNS applied),
  independent ones on the output, the gains common or per band; to the played pair and
  single channels.
- SBR: the low band above the last frame's kx is no longer kept into the next frame, and
  the noise starts over when the band tables change (a stream whose header changes every
  frame: 44.5 → 127.5 dB against the reference).
- Checked against the reference waveforms of the MPEG-4 conformance streams (ISO/IEC
  14496-26) at all rates, on a par with FFmpeg: Main 103.8–132.8 dB, LTP 123.5–129.7, 960-sample
  frames 121.8–123.1, CCE 112.8–116.1. Not played: SSR.
- Opus in Ogg (`.opus`; RFC 7845), a feature of its own (`opus`): opus-pure's decoder (a
  port of libopus, BSD-3-Clause) through the same page reader as Vorbis (`ogg_new`): SILK,
  CELT and hybrid, mono, stereo and the surround layouts of mapping family 1, at 48 kHz,
  the header's gain, the pre-skip cut. Against libopus 71.5–84.4 dB, SILK bit for bit.
  opus-pure is built for size (`opt-level = "s"`: 70 KB less, 15–20% slower), from our
  copy (`github.com/extoor/opus-pure`, the 0.2.6 commit), as the other engine libraries.
- Chained Ogg files (Vorbis or Opus links one after another) play through, gapless; a link
  at another rate ends the track. Before, the first link only.
- A stream all on one page: its start is the stream's start (the page's granule position
  is its end, the padding cut there), not that position less the frames decoded.
- `ffmpeg_compare`: `.opus`, and libopus as the reference of Opus files; Ogg seeks with
  the bytes from 4 s before the time, as the player now asks.
- `ffmpeg_compare`: `$AUDIOCORE_REF_WAV` (the decoder's reference output, ours and
  FFmpeg's against it; a pair of files for more channels, `$AUDIOCORE_REF_PAIR`),
  `$AUDIOCORE_DUMP`, and the speed of ours.
- DST (DSDIFF compressed by Direct Stream Transfer, ISO/IEC 14496-3 subpart 10; SACD
  rips), our own decoder (`dst`): the segments of each channel, the filters' and
  probability tables' mapping, the coefficients coded or not, the half probability, frames
  stored plain; bit for bit with the reference outputs of all 21 conformance streams
  (FFmpeg: 12, it lacks segmentation). A frame is decoded in pieces of 512 bytes a channel
  as the stream reads: no read of the worklet's waits for a whole frame (1/75 s).
- DST seeks: the bytes from anywhere before a frame, the stream reads on to the next
  `DSTF` chunk; `wav_block` is the average frame (a guess), the page takes the exact place
  from the file's `DSTI` index. `dsd::Info::packed`: the `DST ` chunk's size.
- `examples/dst_compare.rs`: the conformance streams against their references, then as
  DSDIFF files (DST and plain) through the DSD stream, from the start and after seeks.
- PSG register dumps (`.psg`, `regdump`): the writes of an AY frame by frame, played on
  the same chip emulation as the AY formats (`ay_format` 9, or by the `PSG` signature);
  the registers and the channels' views, no patterns. A dump made of a module's registers
  plays as the module bit for bit, from the start and after a seek.
- `.ay` files (ZXAYEMUL, the Project AY collection; `ayemul`, `ay_format` 10 or the
  signature): the file's own Z80 player on our own Z80 (`z80`: every instruction with its
  T-states, the undocumented ones, IXH/IXL, the flags' bits 3 and 5), loaded as the
  format describes, an interrupt every 70 000 T-states. The AY's writes keep their
  T-state (`ay::Tune::timed`), the stream sets the registers at that place in the frame:
  digitised sound plays; the beeper (bit 4 of an even port) too, at a sixth of the AY's
  scale less its constant part. The next frame's code runs ahead in pieces as the frame
  sounds (`Tune::work`), not all at once; a seek back starts from a snapshot of the machine
  every 10 s. The registers frame by frame match the reference's dumps of the test files
  (a beeper piece and an AY player: every frame; digitised sound: but one sample at a
  frame's edge in 147 frames of 6 909); the beeper's loudness follows the reference
  render at 0.994–0.995. `examples/ay_render.rs`
  renders any AY format and compares it with a reference render (`AY_CHIP=ym`: on a
  YM2149).
- Register dumps of whole frames (`framedump`; `ay_format` 11 YM, 12 VTX, 13 AYC, YM also
  by its signature): YM2/3/3b/5/6 (ST-Sound), VTX (Vortex), AYC (Amstrad CPC), at the
  chip's clock and frame rate the file names (`Tune::machine`). LHA's `-lh5-` by our own
  unpacker (`lh5`; an archive is checked by its CRC). The registers of the reference's
  test files match in every frame (6 files, 54 444 frames).
- Sound Tracker 1.x's own files (`.st1`, `stc::parse_st1`, `ay_format` 14): the
  uncompiled module (samples, positions, ornaments, the patterns as rows of cells) on the
  STC player; an envelope set again with the same values in a pattern is not restarted.
  ASC Sound Master 0.x (`.as0`, `asc::Song::parse_v0`, `ay_format` 15): its header read as
  1.x's (no loop position). The registers of the reference's test files match in every
  frame (ST1: 2 files, 20 800 frames; AS0: 2, 8 384).

## 0.12.0

- AAC-LC (`aac::AacPush`, exported as `aac_new`, `aac_want`, `aac_jump`, played with the
  `flac_*` functions): our own decoder, no library. ADTS (`.aac`, an ID3v2 tag before it
  skipped) and MP4 (`.m4a`, `.m4b`, `.mp4`: `mp4::track`, the first AAC track's
  AudioSpecificConfig, sample table and edit list). All of AAC-LC: sections, scale
  factors, pulses, TNS, M/S and intensity stereo, PNS (the same noise generator as
  FFmpeg's), sine and KBD windows, long and eight short blocks, the IMDCT through a
  quarter-size complex FFT; channels by the channel configuration or a PCE (the front
  pair; mono doubled). The Huffman codebooks are rebuilt as data from PacketVideo's
  tables (Apache-2.0, the notice in `aac_tables.rs`).
- As the bytes download, never the whole file in memory. An MP4 file with its `moov`
  after the samples asks for it (`aac_want`: a file offset; the page answers with the
  bytes from there after `aac_jump`), then for the first sample. Gapless by the edit
  list: the encoder's delay and the tail are cut, the length is the edit's. A seek in
  MP4: the stream asks for the sample before the target, decodes it and drops the frames
  up to the target: the same samples as from the start, bit for bit (but for PNS noise).
  ADTS: the bytes at the average bitrate, the first frame dropped. `flac_bitrate` of an
  ADTS stream: from its first 64 frames' headers until that many are decoded (a page
  estimates the length by it).
- HE-AAC: SBR (`sbr.rs`, ISO/IEC 14496-3 4.6.18) puts the band above the core back, the
  output at twice the core's rate: a 32-band QMF analysis and 64-band synthesis (through
  the FFT, the standard's window), the band tables of the header, the high bands patched
  from the low ones through a second-order predictor with chirp, envelopes and noise
  floors (coupled pairs too), the limiter, smoothing, noise and sinusoids. Signalled in
  the config (object 5 or 29, or the sync extension) or found in the first frame
  (implicit; an MP4 file of LC at 24 kHz or less is tried by its first sample). SBR's
  Huffman trees and noise table are data from PacketVideo's decoder (`sbr_tables.rs`,
  with its notice).
- HE-AAC v2: parametric stereo (`ps.rs`, 8.6.4), in full: the mono channel made stereo
  over 20 or 34 stereo bands, as the stream sends them (hybrid filters split the QMF
  bands 0–2 into 10 bands, or 0–4 into 32; parameters of another count mapped onto
  them; a switch of the band set mid-stream maps the matrices and starts the
  decorrelation over), all-pass decorrelation with transient ducking, the mixing
  matrices R_A and R_B interpolated over the envelopes, complex where the phase
  differences (IPD/OPD, smoothed over three frames) come, a second synthesis bank. `aac_tools` tells the page which tools
  a stream uses (implicit signalling: the header says AAC LC at the core's rate).
- SBR needs frames before the one played: a seek starts 48 frames before the time (an
  MP4 one from the sample table; an ADTS one is given the offset of its bytes with
  `aac_jump` and asks, `aac_want`, for those before), and so does the start of an MP4
  file, whose first sample may carry the only header for a while.
- Not played: AAC Main, SSR, LTP, 960-sample frames, coupling channels (CCE are skipped
  when the played channels are already decoded).
- Against FFmpeg: AAC-LC 136.8–138.0 dB with no lag on 22 files (music by FFmpeg's encoder
  and conformance streams), lengths exact; HE-AAC 127.9–129.7 dB; HE-AAC v2 (phases, 20
  and 34 bands) 131.6–132.5 dB. The module grew by 140 KB (61 KB gzip), SBR and PS 85 KB
  of it; AAC-LC 225–1070 times real time, HE-AAC 103–115, HE-AAC v2 128–209. The numbers
  are in the new `RESULTS.md` (also in Ukrainian and Russian), with the earlier results of
  the other formats.
- `ffmpeg_compare` takes `.aac`, `.m4a`, `.m4b`, `.mp4`; `tests/aac.rs` (`AUDIOCORE_AAC`).
- Every format is a Cargo feature, all on by default (`mp3`, `flac`, `wav`, `dsd`, `ogg`,
  `aac`, `modules`, `ay`, `vgm`, `tfc`, `saa`, `midi`): a build without some has neither
  their code nor their libraries (the dependencies are optional) nor their exports; from
  40 KB with none to 1.40 MB with all. The WebAssembly interface's streams are traits
  (`Push`, `Piece`) instead of enums, so a format is only its constructor's `cfg`; the
  full module is 2 KB smaller. The views' event words moved to `events` (`tracker`
  re-exports them). Tests and examples name the features they need.
- lewton from its copy, `github.com/extoor/lewton` (the tag `0.10.2`).

## 0.11.0

- Ogg Vorbis (`ogg::OggPush`, exported as `ogg_new`, played with the `flac_*` functions):
  decoded as the bytes download, never the whole file in memory. Our own Ogg page reader
  (CRC checked, packets across pages, resync after a seek or damage) and lewton's packet
  decoder (no `ogg` crate). Gapless by the granule positions: the encoder's lead-in and
  the last page's tail are cut exactly; the length is the last granule. A seek: the head
  (up to the first audio page), then the bytes from about 2 s before the time; the stream
  places itself by the next page's granule and drops frames up to the target, the same
  samples as the decode from the start, bit for bit. lewton gives a long block before a
  short one up to the short window's start, not its centre: the modes' block flags are
  read from the setup header (backwards from its end) and that lead is counted, so the
  position is exact. Front left and right of more channels (Vorbis order), mono doubled.
  Only the first logical stream of a chained file plays; Opus in Ogg is not played.
- `ffmpeg_compare` takes `.ogg`/`.oga` (against FFmpeg's native decoder, and against
  libvorbis: `$VORBIS_REF` or FFmpeg's `libvorbis`) and seeks them the player's way.

## 0.10.0

- DSD (`dsd::DsdPush`, exported as `dsd_new`, `dsd_granule`, `dsd_warmup`, played with the
  `flac_*` functions): DSF and DSDIFF (`.dsf`, `.dff`; DST-compressed DSDIFF is not
  played), any DSD rate (DSD64 to DSD512, the 48 kHz family too), decoded as the bytes
  download, never the whole file in memory. The bits become PCM at 88.2 kHz (96 kHz) by
  our own linear-phase filters: eight bits to a sample by byte tables, then half-band
  halvings, 120 dB each, flat to 40 kHz with nothing folded into that band; full-scale
  DSD is 1.0; the output frame `n` is the sound at bit `n * D`, the length `ceil(N / D)`.
  A seek: the head, then the bytes from a seek unit (DSF: a group of blocks, DSDIFF: a
  frame) a little before the time; the filters' warm-up is dropped and the samples are
  those of the decode from the start, bit for bit. `wav_block` gives a DSD stream's bytes
  per seek unit.
- Checked (`examples/dsd_compare.rs`, files made by `examples/dsd_encode.rs`, a
  fifth-order sigma-delta modulator, from music): against an exact reference (the bits
  filtered in f64 straight to 44.1 kHz, 140 dB) 122–124 dB at DSD64, DSD128, DSD256,
  DSD512 and DSD64 of the 48 kHz family; FFmpeg and the mpv player 107–110 dB against
  the same reference, the same gain; ours against FFmpeg 107–110 dB; the length the
  same to the frame. Speed in WebAssembly (V8): DSD64 48 times real time, DSD128 30,
  DSD256 16, DSD512 9. The module grew by 16 KB (7 KB gzipped).

## 0.9.0

- Sample-rate conversion (`resample::Resampler`, exported as `rs_new`, `rs_need`,
  `rs_push`, `rs_finish`, `rs_read`, `rs_ended`, `rs_free`): a windowed-sinc filter
  (Kaiser, polyphase, 512 phases interpolated), flat to 90% of the lower Nyquist
  frequency, about 120 dB down from it on; a track keeps its length to the frame. Measured:
  tones up to 19 kHz come out with an error 110–134 dB below them, a 30 kHz tone from
  96 kHz to 44.1 kHz at −148 dBFS.
- A mono MP3 is no longer read as stereo pairs on its first read: before any frame was
  decoded the format was not known, so `mp3_read` took the first quantum (about 6 ms) as
  interleaved stereo — a click at the start of every mono track and a shift of 128
  samples. `Mp3Stream::read_stereo` finds the format first (`probe`) and always gives
  stereo; `mp3_read` reads through it.
- Checked against FFmpeg (`examples/ffmpeg_compare.rs`): WAV (8, 16, 24, 32 bits, float 32
  and 64, mono, 5.1, 96 kHz) and FLAC (16 and 24 bits, mono, 48 kHz) the same bit for bit,
  seeks in WAV exact to the sample; MP3 (MPEG-1, -2 and -2.5, CBR and VBR, mono) the same
  length to the sample, the difference at the level of rounding (SNR above 120 dB).

## 0.8.0

- E-Tracker music of the SAM Coupé (`etracker::EtrackerStream`, compiled modules,
  `.saa`): through `mod_*`, told by the compiler's note in the module or by `ay_format(8)`,
  at the chip's own rate (31 250 Hz, `mod_rate`). The player is written from how ESI's
  compiled-module player works (its quirks kept: channel 3's envelope command sets the
  first envelope generator); the SAA1099 (`saa::Saa1099`) behaves as SAASound measured on
  real chips (a frequency taking effect at a half wave's end, an envelope's new shape at
  the end of its waveform, the 18-bit noise, a silent channel playing its envelope), ticking
  at 250 kHz, the output's constant part taken away by a 5 Hz high-pass. Against a
  reference render: the length to the frame, the notes' pitches, the level, the loudness
  over time with a correlation of 0.96.
- TurboFM music (`tfc`, `tfc::TfcStream`): TFM Music Maker's compiled songs (`TFMcom1.1`)
  on two YM2203 FM chips, through `mod_*` (told by its signature), at the chips' own rate
  (`mod_rate`). The OPN of ymfm ported to `fm::opn` (`Ym2203`). The player is written from
  how the original one reads a song (events of register writes with key off and on,
  waits, calls, instruments, loops); one register write a chip sample, so a key off and on
  again is a new note. Against a reference render: the length to the frame, the level to
  1%, the loudness over time with a correlation of 0.99. The name and the author from its
  header (`tfc::title_author`).
- ASC Sound Master 1.x (`asc`, `ay::Format::Asc`, `ay_format(7)`): written after Sergey
  Bulba's ASC player in Ay_Emul (its sources may be used with a reference to the author);
  the library's module matches the reference register dump frame for frame. The name and
  the author of a KSA "ASM COMPILATION" (`asc::title_author`); the pattern view from the
  rows as the song reads them.
- SQ-Tracker (`sqt`, `ay::Format::Sqt`, `ay_format(6)`), TurboSound too (two modules with
  a `02TS` footer, `ay::turbosound_parts`, shared with PT3): written from how its player
  works (absolute addresses, patterns read as the song plays: a cell can play the last one
  again, shift its note or repeat it on the rows it skips; volume commands per position);
  both TurboSound modules of the library match the reference register dumps frame for
  frame, chip by chip. The pattern view from the rows as the song reads them.
- Pro Tracker 1 (`pt1`, `ay::Format::Pt1`, `ay_format(5)`): written from its player's
  disassembly (its own note table, a volume table of 16 × 16 levels, a channel's commands
  taking effect on its next note or rest, samples always looping); all 5 modules of the
  library match the reference register dumps frame for frame. The name from its header.
- Sound Tracker 3 (`st3`, `ay::Format::St3`, `ay_format(4)`): KSA's compilation of Sound
  Tracker songs (samples of 32 lines with a 16-bit tone offset and a loop start and end,
  sample numbers from 0), on Sound Tracker's player, after Sergey Bulba's description of
  the format; all 5 modules of the library match the reference register dumps frame for
  frame (a loop runs from its start to its end, the end at most line 31; the noise of the
  last channel with one). The name of a "KSA SOFTWARE
  COMPILATION" (`stc::st3_title`).
- Sound Tracker Pro (`stp`, `ay::Format::Stp`, `ay_format(3)`): compiled modules of KSA's
  tracker, relocated or not, on the rows of `rows`; written from KSA's published format
  and player, checked against reference register dumps: all 58 distinct modules of the
  library frame for frame (an ornament command starts its ornament again and a sample
  command its sample). The name of a "KSA SOFTWARE COMPILATION" (`ay::Format::title`).
- PT3 of Pro Tracker 3.3 and 3.4: a wrong cell in their volume table (volume 12, level 13
  gave 11, not 10; the table now as the player's own generator makes it) made 141 of the
  library's 452 distinct PT3 sound otherwise than the reference. A sample's envelope offset
  accumulates in 16 bits (in 8 it wrapped from -128 to +127). PT3: 447 of 452 now match
  frame for frame; the 5 left differ in a few dozen frames each (a portamento to
  the note playing, right after a glissando).
- STC: the envelope's shape is written again every frame until a channel sounds the
  envelope (set on a silent channel it used to start before it was heard): 145 of 146
  match (the last one's pattern runs past its end).
- `ay::Format::label`, `title`: a format's short name and its piece's name, for the catalog.
- The AY test `matches_psg_dumps` (`AUDIOCORE_AY_PSG`): the replayers' registers frame by
  frame against another player's PSG dump; the example `ay_regs` prints them.
- MIDI (`midi::MidiStream`): Standard MIDI Files 0 and 1 read here (the tracks merged,
  the tempo map applied, SMPTE time too), played on a SoundFont by rustysynth (our copy,
  1.3.8); a seek applies the controllers, programs and bends before the time. Loaded by
  `mod_new` (the file whole); `midi_font`, `midi_need`, `midi_give`: the SoundFont comes
  in parts the page downloads — the head, the preset tables, the samples the notes'
  regions use (`sf2`: rustysynth's choice of preset and region repeated), a small
  SoundFont made of them, the samples not downloaded pointing at silence. The parts are
  kept for the next pieces.
- VGM of the OPL chips (`vgm::VgmPush`): YMF262 (OPL3, stereo), YM3812 (OPL2),
  YM3526 (OPL), plain or `.vgz` (the player unpacks the gzip). Played as it downloads:
  the commands run as their bytes come and are let go after, a data block is skipped,
  never held. The chip's own rate is the stream's (OPL3: 49716 Hz), a command runs at
  its VGM time. `vgm_new(seconds)` makes one the `flac_*` functions play; a seek is a
  new stream from the file's start, the commands before the time run without sound.
  The GD3 tag (`vgm::header`). Register writes go one a chip sample, as a chip needs
  them spaced (all at once, a key off and on again in one sample was no new note: the
  drums fell silent); the time from the chip's exact rate (49715.9 Hz, not 49715: no
  drift by the end); half scale, unclamped (measured on a
  reference render: the same level, the same wave).
- `fm`: a port of Aaron Giles's [ymfm](https://github.com/aaronsgiles/ymfm) (BSD-3-Clause,
  its notice in `src/fm/mod.rs`): the FM engine and the OPL family (`fm::opl`), the same
  samples as ymfm bit for bit (the test `matches_ymfm_bit_for_bit`, `AUDIOCORE_VGM_REF`).
- WAV (`wav::WavPush`): integer PCM of 8 (unsigned), 16, 24 and 32 bits, IEEE float of
  32 and 64 bits, also in a WAVE_FORMAT_EXTENSIBLE head; mono doubled, more channels
  than two give their first two. Decoded as the bytes download, the file never held
  whole (what is read is let go); chunks after the data (LIST, id3) are not samples.
- `wav_new(first)` makes a WAV stream that the `flac_*` functions play; after a seek
  `first` is the frame the bytes after the head start at (a frame's byte is the data's
  start plus its number times `wav_block(h)`, the bytes per frame).
- `tests/wav.rs`: real files (`AUDIOCORE_WAV`) pushed in chunks, every frame out, a
  seek the player's way gives the same samples.

## 0.7.0

- The Spectrum 128 (50 Hz, AY at 1.7734 MHz) is the default machine for AY music
  (`ay::Machine::default()`, `ay_machine` before it is called), the Pentagon the other.

## 0.6.0

- FLAC as it downloads, the MP3 way (`flac::FlacPush`, `flac_*` as `mp3_*`): bytes
  pushed as they come, each frame decoded once it is all in (a frame not in yet waits),
  the head and its seek points (SEEKTABLE) read first. After a seek the stream gets the
  head and then the bytes from a seek point (`flac_skip`: the samples up to the target
  dropped) or from anywhere (the next frame is found; `flac_first_sample` says which).
  FLAC has no encoder delay or padding, so a next file follows on the very next sample.
  Checked on real files: pushed in 64 KB chunks, every sample the same as the WAV; a
  seek as the player makes it lands on the target sample.

## 0.5.0

- `audiocore_version()`: the engine's version (`major << 16 | minor << 8 | patch`), for
  the player's About.

## 0.4.0

- FLAC (`flac::FlacStream`): the whole file in memory, decoded a frame at a time as it
  plays by claxon (Apache-2.0; only its frame decoder, over a plain cursor: STREAMINFO
  is read here). 4 to 32 bits, any rate, mono doubled, more than two channels give
  their first two; at the file's own rate (`mod_rate(h, rate)`: the worklet resamples
  it). Seeking to the sample: a bisection over the frames' positions by the sample
  number in their headers (claxon's frame time is wrong for the last, shorter frame of
  a fixed-blocksize stream: recomputed from the frame number). `mod_new` takes FLAC
  first (by its `fLaC`). Checked: generated files bit for bit (a unit test), and
  `flac` 1.5 files at levels 0, 5 and 8, 16 and 24 bits, 44.1 and 96 kHz, mono, against
  their WAV (`tests/flac.rs`, `AUDIOCORE_FLAC`), seeks included.

## 0.3.0

- Pro Tracker 2 (`pt2`) and Sound Tracker, compiled (`stc`), on the row machinery of
  `rows` (the pattern streams read into rows, then positions, rows and frames), written
  from the formats' descriptions; `ay::Tune` plays any of the three on a chip. The
  file's extension tells their format (`ay::Format`, `ay_format(f)` before `mod_new`):
  they don't say it themselves. Checked against zxart.ee: 8 PT2 and 8 STC modules as
  long as there to a hundredth of a second; 2487 PT2 and 1998 of 2003 STC files read.
- AY music: Pro Tracker 3 modules (`pt3`), TurboSound too (two modules with a `02TS`
  footer, three with `03TS`, or Vortex Tracker's one-module form), on emulated
  AY-3-8910 chips (`ay::AyStream`; `psg`: the psg crate, Ayumi in Rust, MIT, taken in
  with measured volume tables of the AY and the YM, a stereo — the side channels all on
  their side, the middle one at 60% on both — and a soft top, a resonant low-pass at
  9.65 kHz on the oversampled signal; checked against reference renders to a tenth of a
  dB). The replayer
  is a port of Volutar's C version of Sergey Bulba's PT3 player (MIT), its note and
  volume tables for every PT3 version; the sample's envelope offset as in Bulba's
  original. As on a machine, `ay::Machine`: the Pentagon (48.83 Hz, AY at 1.75 MHz,
  the default) or the Spectrum 128 (50 Hz, 1.7734 MHz); ABC stereo. Checked against
  zxart.ee: 12 modules (6 TurboSound) as long as there to a hundredth of a second.
  The same `mod_*` functions play it (`mod_new` tries PT3 first); `ay_machine(m)` picks
  the machine for the next ones; `ay_chip(c)` (AY-3-8910 or YM2149, `ay::Chip`) and
  `ay_stereo(s)` (ABC, ACB, mono; `ay::Stereo`) change at once, also
  what is playing. Channels events per frame (3 or 6 channels), then `REGS | chips` and
  the chips' registers 0..13 of the frame (`ay::REGS`; 13 is 0xFF when the shape was not
  written), for the player's AY views. The pattern view for AY music (`aypattern`):
  every position's rows as Vortex Tracker shows them, PT3 read from its channel streams
  as the player reads them (checked: on 2740 library files every position has as many
  rows as the player plays), PT2 and STC from their rows; the chips side by side, each
  different combination once; `mod_patterns` gives their bytes (kind 3), and `ROW`
  carries the view's pattern and the row playing. A channel's level for the views: the
  volume scaled in 16 bits (in a byte it overflowed: a full volume read as 7 of 127), and
  a channel with the envelope on sounds even with tone and noise off (the "buzzer").

## 0.2.0

- Tracker modules — MOD, XM, S3M, IT — on xmrsplayer (`tracker::TrackerStream`): the
  whole file is loaded at once, rendered as stereo at the output's own rate, one pass of
  the song (no loops), so the next track can follow it. Seeking snaps to a row start.
  The stream finds the end itself: where a row starts at no later timeline entry than
  the last one (the song came round to its start or loop point), or a little after the
  song's length at the latest. xmrsplayer's own loop count is off: it ended songs with a
  pattern delay (EEx) at that row, and played on past the end after a seek. A module
  with several subsongs plays the first one.
- WebAssembly functions: `mod_new` (from the input buffer; `u32::MAX` if not a module),
  `mod_read`, `mod_duration`, `mod_seek`, `mod_ended`, `mod_free`.
- For the player's tracker views: `pattern::Patterns` reads MOD and XM patterns from
  the file as the tracker shows them (xmrs keeps effects only in its own typed form),
  with the song's order list;
  `mod_patterns` / `bytes_buffer` give them in a compact byte form. An observer on the
  player records every row start (pattern, row) and every tick (each channel's peak
  since the last tick on a dB scale, from the channels' own sound, and a new-note flag): `mod_events` / `words_buffer`. Checked on 300 MOD and an XM: every
  played row is a row of the parsed patterns, starting at the first order.

## 0.1.0

- Streaming MP3 (`mp3::Mp3Stream`) on nanomp3 (a bit-exact port of minimp3): bytes go in
  as they download, PCM comes out; decoding is lazy, so a stream holds compressed bytes
  only.
- Gapless: the encoder delay and padding from the LAME/Lavc tag are cut off exactly as
  `nanomp3::decode_all` does; trailing ID3v1/APE tags are cut before decoding, so the last
  frame is not lost. After a seek, `trim_end(padding)` keeps the end cut exact.
- WebAssembly interface without generated glue: `mp3_new`, `input_buffer`, `mp3_push`,
  `mp3_finish`, `output_buffer`, `mp3_read` (stereo f32), `mp3_sample_rate`,
  `mp3_total_frames`, `mp3_bitrate`, `mp3_audio_start`, `mp3_end_padding`,
  `mp3_trim_end`, `mp3_pending_bytes`, `mp3_ended`, `mp3_free`.
