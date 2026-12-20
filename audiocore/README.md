**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# audiocore

The audio engine of the [text player](https://github.com/extoor/podcast-site/tree/main/web/textplayer): Rust built to WebAssembly and
run in an AudioWorklet. It turns bytes, fed as they arrive, into PCM samples: the player
starts a track before it has downloaded, seeks without the whole file, and goes from one
track to the next on the very next sample.

## What it can do

| Music | Files | Read | A seek | Checked against |
|-------|-------|------|--------|-----------------|
| MP3 (MPEG-1, -2, -2.5, CBR, VBR) | `.mp3` | as it downloads | the bytes from an offset, exact by the LAME tag | `nanomp3::decode_all` bit for bit; FFmpeg above 120 dB |
| FLAC | `.flac` | as it downloads | from a seek point, to the sample | FFmpeg bit for bit |
| WAV (PCM 8–32 bits, float) | `.wav` | as it downloads | the bytes from the frame | FFmpeg bit for bit |
| DSD (DSD64–DSD512) | `.dsf`, `.dff` | as it downloads | from a seek unit, to the sample | an exact f64 reference 122–124 dB (FFmpeg, mpv 107–110) |
| DST (compressed DSDIFF) | `.dff` | as it downloads | from a frame (by the file's index), to the sample | the ISO reference outputs bit for bit (FFmpeg: 12 of 21 streams) |
| Ogg Vorbis | `.ogg`, `.oga` | as it downloads | ~4 s before the time, placed by the granules, to the sample | FFmpeg and libvorbis 131 dB |
| Ogg Opus (SILK, CELT, hybrid; up to 5.1) | `.opus` | as it downloads | as Vorbis | libopus 71–84 dB, SILK bit for bit |
| AAC: LC, HE-AAC, HE-AAC v2 (ADTS, LOAS, MP4) | `.aac`, `.loas`, `.m4a`, `.m4b`, `.mp4` | as it downloads | MP4: the sample before the time, to the sample; ADTS, LOAS: by the bitrate | FFmpeg 137 dB (LC), 128–130 dB (HE-AAC) |
| VGM of the OPL chips | `.vgm`, `.vgz` | as it downloads | the file again, silent up to the time | C++ ymfm bit for bit |
| MIDI (SMF 0, 1) | `.mid`, `.midi`, `.kar` | the file whole, the SoundFont in parts | the controllers, without notes | FluidSynth: loudness 0.98–0.99 |
| Tracker modules | `.mod`, `.xm`, `.s3m`, `.it` | whole | to a row | lengths, the rows against the patterns |
| ZX Spectrum AY music | `.pt3`, `.ts`, `.pt2`, `.pt1`, `.stc`, `.st3`, `.stp`, `.sqt`, `.asc` | whole | to a frame | the registers of every frame against reference dumps; lengths of zxart.ee |
| TurboFM (two YM2203) | `.tfc` | whole | silent from the start | a reference render |
| E-Tracker (SAM Coupé, SAA1099) | `.saa` | whole | silent from the start | a reference render |

"As it downloads": the file is never in memory whole, only what is downloaded ahead.
AY music and modules are small and their songs jump back, so they load whole.

Besides the formats:

- **Gapless**: the encoders' delay and padding (LAME tag, Ogg granules, the MP4 edit list) are cut off
  exactly; a stream ends on its last real sample, and the next track starts on the next.
- **One sample-rate conversion**: a stream at another rate than the device's is converted
  once, by a windowed-sinc filter (flat to 90% of Nyquist, −120 dB above it), not by
  linear interpolation and the browser again.
- **Emulated chips**: AY-3-8910 / YM2149 (Spectrum 128 or Pentagon; ABC, ACB or mono, the
  chip and the stereo changed while playing), YMF262/YM3812/YM3526 and YM2203 (a port of
  ymfm), SAA1099.
- **Data for the player's views**: the patterns of MOD, XM and AY music as their trackers
  show them, the rows and ticks as they play, each channel's level, the AY registers of
  every frame.
- **Safe on any bytes**: `unsafe` is denied in the crate (allowed only in the WebAssembly
  interface and where a module stream lets its module go); a damaged or hostile file ends
  the stream, it does not panic (the tests feed damaged and cut copies).
- **Small**: about 1.65 MB, 647 KB gzipped, with every format; no imports, no JavaScript
  glue: the worklet calls plain exported functions.

## Formats in detail

- **MP3**, streaming and **gapless**: decoded as it downloads (lazily: a stream holds
  compressed bytes, not PCM). The encoder delay and padding from the LAME/Lavc tag are cut
  off exactly, so the next track can start on the very next sample.
- **Tracker modules**: MOD, XM, S3M, IT. The whole file is loaded at once (modules are
  small) and rendered at the output's own rate. One pass of the song, no loops, so the
  next track can follow it. A module with several subsongs plays the first one.
- **AY music** of the ZX Spectrum: Pro Tracker 3 modules (PT3), TurboSound (two or three
  AY chips) too, Pro Tracker 2 and 1 (PT2, PT1), Sound Tracker (STC, and ST3, its compilation by KSA, and ST1, the files of version 1.x) and Sound Tracker Pro (STP), SQ-Tracker (SQT, TurboSound too) and ASC Sound Master (ASC, and AS0 of version 0.x), and PSG register dumps (`regdump`), on emulated
  AY-3-8910s (`ay`, `pt3`, `pt2`, `stc`, `stp`, `sqt`, `asc`; the older ones on the row machinery of `rows`; their format
  from the file's name, `ay_format`), ABC stereo, as on a machine: the
  Pentagon (48.83 Hz, the AY at 1.75 MHz) or the Spectrum 128 (the default: 50 Hz,
  1.7734 MHz), picked with `ay_machine`. Lengths match zxart.ee's to a hundredth of a
  second.
- **`.ay` files** (ZXAYEMUL, the Project AY collection; `ayemul`): the Spectrum's own
  player, Z80 code, run on our own emulated Z80 (`z80`, every instruction with its
  T-states, the undocumented ones too) as the format describes, an interrupt every
  70 000 T-states (50 Hz of 3.5 MHz). Its writes to the AY keep their place in the frame
  (`ay::Tune::timed`): digitised sound, written thousands of times a frame, plays; so
  does the beeper (bit 4 of an even port), mixed in at a sixth of the AY's scale. The
  first song of a file; its length from the header (none: three minutes).
- **Register dumps of whole frames** (`framedump`): YM files (the ST-Sound project's
  `YM2!`, `YM3!`, `YM3b`, `YM5!`, `YM6!`, inside an LHA archive or bare; `lh5`, our own
  unpacker, checked by the archive's CRC), VTX (the Vortex project's, an `-lh5-` stream
  after the header) and AYC (the Amstrad CPC's, each register LZ-packed); at the chip's
  clock and the frame rate the file names (the CPC's AYC: 1 MHz, 50 Hz; YM2/YM3: the
  Atari ST's 2 MHz). YM5/YM6's effects (digidrums, SID voices, sync buzzer) are not
  played.
- **TurboFM music** (TFC, TFM Music Maker's compiled songs; `tfc`): two YM2203 FM chips,
  six channels, on `fm::opn` (ymfm's OPN, ported); the file whole (it is a few KB, and a
  song jumps back in it), through `mod_*` like a module, at the chips' own rate
  (`mod_rate`). A seek plays the song from its start up to the place without sound.
- **E-Tracker music** of the SAM Coupé (compiled modules, `.saa`; `etracker`): on an
  emulated SAA1099 (`saa`), six channels, stereo; the same way as TFC (whole, `mod_*`,
  the chip's own rate, 31 250 Hz). Told by the compiler's note in the module, or by the
  file's name (`ay_format(8)`).
- **FLAC**, streaming as MP3 (`flac_*`, `flac::FlacPush`): decoded frame by frame as
  it downloads (claxon's frame decoder); seeks from a seek point after the file's head,
  to the sample; gapless (FLAC has no delay or padding). At the file's own rate.
- **WAV**, streaming the same way (`wav_new`, then `flac_*`; `wav::WavPush`): integer
  PCM of 8 to 32 bits, float of 32 and 64, also in an extensible head; never the whole
  file in memory. A seek needs no index: the head, then the bytes from the frame.
- **DSD** (DSF and DSDIFF, `.dsf`, `.dff`; DSDIFF compressed by DST too), streaming
  the same way (`dsd_new`, then `flac_*`; `dsd::DsdPush`), any DSD rate (DSD64 to DSD512,
  the 48 kHz family too). The bits become PCM at 88.2 kHz (96 kHz) by our own linear-phase
  filters: eight bits to a sample by tables (a byte and eight taps give one sum, looked
  up), then halvings by half-band filters, 120 dB each; flat to 40 kHz, nothing folds into
  that band; full-scale DSD is 1.0. The worklet then converts to the device's rate. A
  seek: the head, then the bytes from a seek unit a little before the time; the filters'
  warm-up is dropped, the samples are those of the decode from the start, bit for bit.
  As it is (`DsdPush::raw`, `read_raw`; not in WebAssembly yet), for an output that sends
  DSD on bit for bit (native DSD or DoP): no filters, the bits of the first two channels,
  a byte's highest bit first, left and right interleaved — a DSF's blocks and bit order
  undone, DST decoded; a seek is exact to the byte (checked: our DSF, DSDIFF and DST in
  pieces of any size, and real DSF from DSD64 to DSD512 against a reader of our own in
  Python, the same bytes). Those bits made PCM for a DAC (`dsd::RawPcm`, quasar-sink) at
  88.2 kHz and up to 16 times that, with a choice of the filter at the top of the band
  (`dsd::Filter`, 0.19.0), three choices, eight filters: sharp (the above: flat to 40 kHz,
  nothing from 48.2) or soft (flat to 22.05 kHz, nothing from 66.15, ringing three times
  shorter); linear or minimum phase (the same magnitude, no ringing before a sound); normal
  or wide (at 176.4 kHz and up: DSD256 and faster flat to 80 kHz, DSD128 to 50); 120 dB
  each.
- **DST** (Direct Stream Transfer, ISO/IEC 14496-3 subpart 10: SACD's lossless
  compression, in DSDIFF rips), our own decoder (`dst::Dst`): each frame (1/75 s) on its
  own, its channels split into segments with their own prediction filter (up to 128 taps
  over the last bits) and probability table, the residual bits arithmetic coded; all of
  the standard's segmentation and mapping, frames stored plain. The bits then go to the
  DSD filters. A frame is decoded in pieces of 512 bytes a channel, as the reads ask: one
  read is never a whole frame's work. A seek: the bytes from anywhere before a frame (the
  page takes its place from the file's `DSTI` index, else guesses it from the average
  frame), the stream reads on to the next frame.
- **Ogg Vorbis**, streaming the same way (`ogg_new`, then `flac_*`; `ogg::OggPush`): our
  own reader of Ogg pages (CRC checked, packets across pages, found again after a seek
  or damage) and lewton's packet decoder. The granule positions give the length (the
  last page's) and gapless play: the encoder's lead-in and the last page's tail are cut
  off exactly. A seek: the head (up to the first audio page), then the bytes from about
  4 s before the time (a page may last 2 s); the stream places itself by the next page's
  granule and drops the frames up to the target, the samples of the decode from the
  start, bit for bit. Of more channels the front left and right.
- **Ogg Opus** (`.opus`, or an Opus stream in `.ogg`; RFC 7845), the same way and through
  the same reader: [opus-pure](https://github.com/stephenberry/opus-pure)'s decoder (a
  port of libopus to Rust): SILK, CELT and hybrid, frames of 2.5 to 120 ms, mono, stereo
  and the surround layouts of mapping family 1 (up to 7.1, of which the front pair is
  played); always at 48 kHz, the header's gain applied, the pre-skip cut off. A seek as
  Vorbis': the decoder starts from a state of its own and settles on the 4 s before the
  time (RFC 7845 4.6), then the samples are those from the start (SILK within 60 dB).
  Its own feature, `opus` (the page reader is shared with `ogg`; a build with `ogg` and
  without `opus` finds no stream in an Opus file: the track ends at once).
- **Chained Ogg files** (streams one after another, Vorbis or Opus): played through, each
  link's positions counted on from the last one's end (gapless); a link at another rate
  ends the track. The page knows such a file by its last page (another stream's): its
  length is guessed from the bitrate, a seek starts from the file's start.
- **AAC**: LC, HE-AAC and HE-AAC v2, streaming the same way (`aac_new`, then `flac_*`;
  `aac::AacPush`, `mp4`, `sbr`, `ps`): our own decoder, no library: sections, scale factors, pulses, TNS, M/S and
  intensity stereo, PNS, sine and KBD windows, long and eight short blocks, the IMDCT
  through a quarter-size complex FFT; channels by the configuration or a PCE (the front
  pair, mono doubled). ADTS (`.aac`, an ID3v2 tag before it skipped), LOAS (`.loas`: LATM
  in a sync stream, as DAB+ radio sends it; the config in the stream, so 960-sample frames,
  SBR and PS are told; a stream joined in the middle starts at the first frame with the
  config; mux versions 0 and 1, one program of one layer, any subframes) or MP4 (`.m4a`,
  `.m4b`, `.mp4`): the first AAC track, its sample table and edit list (gapless: the
  encoder's delay and the tail cut, the length is the edit's). MP4 asks for bytes
  elsewhere in the file: its `moov` after the samples, the sample a seek starts from
  (`aac_want`, answered by `aac_jump`); a seek decodes the sample before the time and
  drops up to it, the samples of the decode from the start, bit for bit (but for PNS
  noise). ADTS and LOAS have no index: the bytes at the average bitrate. HE-AAC: SBR puts the band
  above the core back (a 32-band QMF analysis, the high bands patched from the low ones
  through a linear predictor, shaped to the envelopes and noise floors sent, sinusoids
  added, a 64-band synthesis), the output at twice the core's rate; signalled in the
  config or found in the first frame. HE-AAC v2: parametric stereo makes the mono
  channel stereo, in full: 20 or 34 stereo bands, as the stream sends them (hybrid
  filters split the lowest QMF bands into 10 or 32; parameters of another count are
  mapped), all-pass decorrelation, the mixing matrix, complex where the phase
  differences (IPD/OPD, smoothed over three frames) come. SBR needs earlier
  frames (its header comes about once a second, envelopes are coded against the last
  frame's): a seek starts 48 frames before the time, an ADTS or LOAS one asks for those bytes
  too (`aac_want`). AAC Main (prediction; a seek decodes 256 frames first, then it is
  bit for bit), LTP, 960-sample frames (DAB+; with SBR and PS too) and coupling channels
  (CCE: before and after TNS, and on the output) are played. Not played: SSR.
- **MIDI** (`mod_*` and `midi_*`; `midi::MidiStream`, `sf2`): Standard MIDI Files 0 and
  1 read here (tempo map, a seek applies controllers and programs), played on a SoundFont
  by rustysynth. Of the SoundFont only the parts the notes need: `midi_need` asks for
  byte ranges (its head, the preset tables, then the samples the notes' regions use, as
  rustysynth picks them), the page downloads them, a small SoundFont of those alone is
  made. Measured on a 95 s piece: 3.2 MB of GeneralUser GS's 32, 10.6 of FluidR3's 148;
  against FluidSynth with the same SoundFont the loudness follows to 0.98–0.99 and the
  octaves' balance to about 1 dB.
- **VGM of the OPL chips**, streaming (`vgm_new`, then `flac_*`; `vgm::VgmPush`):
  YMF262 (OPL3), YM3812 (OPL2), YM3526 (OPL) on `fm`, a port of ymfm, the same samples
  bit for bit, at the chip's own rate; the commands run as they download and are let go,
  data blocks skipped. A seek: a new stream from the file's start, `vgm_new(seconds)`,
  the commands before it run without sound. A `.vgz` is unpacked by the player.
- **Data for the tracker views** (the player's pattern and channels modes): the patterns
  of MOD and XM as their tracker shows them, and the rows and ticks as they play.

No JavaScript glue is generated (no wasm-bindgen): the module exports plain functions,
and the worklet (`web/textplayer/worklet.js`) calls them directly. The engine has no
imports at all.

## Building

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown -p audiocore
```

The result is `target/wasm32-unknown-unknown/release/audiocore.wasm` (about 1.65 MB, 647 KB
gzipped). `sitegen --engine <audiocore.wasm>` (or `$AUDIOCORE_WASM`) puts it on the site
as `player/audiocore.<hash>.wasm`, next to the worklet; the `generator` image builds and
sets it itself.

### Formats in a build

Each format is a Cargo feature, all of them on by default: `mp3`, `flac`, `wav`, `dsd`,
`ogg`, `opus` (Opus in Ogg), `aac`, `modules` (MOD, XM, S3M, IT), `ay` (PT3, PT2, PT1, STC, ST3, STP, SQT, ASC, AS0, ST1, PSG, AY, YM, VTX, AYC),
`vgm`, `tfc`, `saa`, `midi`. A smaller module takes only some:

```sh
cargo build --release --target wasm32-unknown-unknown -p audiocore \
  --no-default-features --features mp3,flac,aac
```

The docker image too: `--build-arg AUDIOCORE_FEATURES=mp3,flac,aac` (empty: all). A
format left out has no exports (`aac_new` and the like) and none of its code or libraries
in the module; the player sees that (the worklet answers `unsupported`) and plays such a
file with the browser's `<audio>` instead; a chip format the browser can't play is
skipped. Sizes (wasm32, release; gzip -9):

| Formats | bytes | gzip |
|---|---|---|
| all | 1,654,283 | 646,869 |
| none (the frame: buffers, sample-rate converter) | 39,724 | 14,855 |
| `mp3` | 94,628 | 41,878 |
| `aac` | 207,731 | 86,277 |
| `opus` | 247,378 | 101,643 |
| `mp3,aac` | 262,475 | 113,575 |
| `mp3,flac,wav,ogg,aac` | 397,932 | 167,837 |
| `dsd` (with DST) | 91,022 | 32,880 |
| `mp3,flac,wav,dsd,ogg,opus,aac` | 645,358 | 266,755 |
| `modules,ay,vgm,tfc,saa,midi` | 1,067,825 | 401,822 |

CI builds without any, with each alone and with a few together (clippy, `-D warnings`).
Tests and examples of a format need it (`required-features`).

Everything except the WebAssembly interface (`src/wasm.rs`, only on wasm32) is plain Rust,
built and tested on the host as well.

## The WebAssembly interface

Streams are numbered handles (`u32`). Bytes and samples pass through buffers in the
module's memory: JS asks for a buffer's address right before each use, because the memory
moves when it grows (and any call can grow it). Output is always interleaved stereo `f32`;
mono is doubled.

Shared buffers:

| Function | |
|----------|-|
| `input_buffer(len) -> *mut u8` | room for `len` bytes: write them there, then call `mp3_push` or `mod_new` |
| `output_buffer(frames) -> *mut f32` | room for `frames` stereo frames, read by `mp3_read` / `mod_read` |

MP3 (`mp3::Mp3Stream`):

| Function | |
|----------|-|
| `mp3_new() -> h` / `mp3_free(h)` | a stream / its end |
| `mp3_push(h, len)` | the first `len` bytes of the input buffer, as they downloaded |
| `mp3_finish(h)` | the file is complete (trailing ID3v1/APE tags are cut off now) |
| `mp3_read(h, frames) -> n` | up to `frames` frames into the output buffer |
| `mp3_ended(h)` | 1 once everything is decoded and read |
| `mp3_sample_rate(h)`, `mp3_bitrate(h)` | from the first frame (0 until decoded) |
| `mp3_total_frames(h) -> f64` | the length after gapless trimming, from the tag; -1 if unknown |
| `mp3_audio_start(h) -> f64` | file offset of the first audio frame; -1 until found |
| `mp3_end_padding(h)`, `mp3_trim_end(h, frames)` | after a seek (a new stream from a byte offset): keep the end cut exact |
| `mp3_pending_bytes(h)` | bytes received and not decoded yet, for download pacing |

FLAC (`flac::FlacPush`), as MP3:

| Function | |
|----------|-|
| `flac_new() -> h` / `flac_free(h)` | a stream / its end |
| `flac_push(h, len)`, `flac_finish(h)` | bytes of the input buffer as they downloaded; all in |
| `flac_read(h, frames) -> n` | up to `frames` frames into the output buffer |
| `flac_ended(h)`, `flac_pending_bytes(h)` | as for MP3 |
| `flac_sample_rate(h)`, `flac_bitrate(h)` | from the head; the average of what was decoded |
| `flac_total_frames(h) -> f64`, `flac_audio_start(h) -> f64` | from the head (-1 until read) |
| `flac_seek_count(h)`, `flac_seek_sample(h, i)`, `flac_seek_offset(h, i)` | the seek points (SEEKTABLE) |
| `flac_skip(h, samples)`, `flac_first_sample(h) -> f64` | after a seek: drop up to the target; where it landed |

WAV (`wav::WavPush`) plays through the same `flac_*` functions (no seek points, no skip):

| Function | |
|----------|-|
| `wav_new(first) -> h` | a WAV stream; after a seek, `first` is the frame the bytes after its head start at |
| `wav_block(h)` | bytes per frame (0 until the head is read): a frame's byte is `flac_audio_start` plus its number times this |

DSD (`dsd::DsdPush`) plays through the same `flac_*` functions too (no seek points, no skip:
the stream drops the frames itself):

| Function | |
|----------|-|
| `dsd_new(first, skip) -> h` | a DSD stream; after a seek, `first` is the frame of the seek unit the bytes after its head start at, `skip` the frames dropped from there (at least `dsd_warmup`) |
| `dsd_granule(h) -> f64` | frames in a seek unit (0 until the head is read); `wav_block` gives its bytes: the unit `k` starts at `flac_audio_start` plus `k` times them (DST: a DST frame, its bytes on average: the bytes may start anywhere before the frame, the stream finds it) |
| `dsd_warmup(h) -> f64` | the frames a seek drops at least (the filters' reach) |

Ogg Vorbis and Opus (`ogg::OggPush`) too (no seek points, no skip: the stream finds its place
itself; `flac_total_frames` is -1: the length is the last page's granule, read by the page):

| Function | |
|----------|-|
| `ogg_new(target) -> h` | an Ogg Vorbis or Opus stream (chained too); after a seek, `target` is the frame it plays from (the bytes after its head start a little before it); `flac_first_sample` is where it landed |

AAC (`aac::AacPush`) too; an MP4 stream may need bytes from elsewhere in the file:

| Function | |
|----------|-|
| `aac_new(target) -> h` | an AAC stream, ADTS, LOAS or MP4 by its first bytes; after a seek, `target` is the frame it plays from (MP4 asks for its sample itself; ADTS and LOAS take the bytes they are given) |
| `aac_want(h) -> f64` | the file offset the stream needs bytes from next, -1 if it reads on (MP4: its `moov` after the samples, the first sample, a seek's sample; with SBR the frames before a seek's) |
| `aac_jump(h, offset)` | the bytes pushed from now on start at `offset` (the answer to `aac_want`; ADTS and LOAS after a seek: where the bytes it is given start) |
| `aac_tools(h) -> u32` | the tools of HE-AAC found so far: 1 SBR (the rate is twice the core's), 2 parametric stereo; 0 for AAC-LC |

VGM (`vgm::VgmPush`) too, at the chip's rate (`flac_sample_rate`), always from the file's
start:

| Function | |
|----------|-|
| `vgm_new(seconds) -> h` | a VGM stream that plays from `seconds` (the commands before it run without sound); `flac_first_sample` is where it landed |

MIDI loads through `mod_new` like a module (the file whole) and plays once its SoundFont's
parts are in:

| Function | |
|----------|-|
| `midi_font(n)` | the SoundFont MIDI loaded from now on plays on: the page's number of it (each one's parts are kept apart) |
| `midi_need(h) -> n` | the byte ranges of its SoundFont piece `h` still needs: `n` (offset, length) pairs in the words buffer; 0: it plays |
| `midi_give(h, at, len)` | the input buffer's first `len` bytes: its SoundFont from byte `at` (a range asked for) |

Tracker modules (`tracker::TrackerStream`):

| Function | |
|----------|-|
| `mod_new(len, rate) -> h` | a module from the first `len` bytes of the input buffer, played at `rate`; `u32::MAX` (-1 in JS) if it isn't one |
| `mod_free(h)` | |
| `mod_read(h, frames) -> n` | up to `frames` frames into the output buffer; fewer: the song has ended |
| `mod_duration(h) -> f64` | the song's length, seconds (row-granular) |
| `mod_rate(h, rate) -> u32` | the rate it renders at: `rate`, but FLAC's, TFC's and E-Tracker's own |
| `audiocore_version() -> u32` | the engine's version: `major << 16 \| minor << 8 \| patch` |
| `mod_seek(h, seconds) -> f64` | jumps there, snapped down to a row start; returns where it landed |
| `mod_ended(h)` | 1 once the song has ended |
| `mod_patterns(h) -> len`, `bytes_buffer()` | the patterns, see below (0: a format without them) |
| `mod_events(h) -> count`, `words_buffer()` | the rows and ticks rendered since the last call, see below |

### Patterns

xmrs, the module loader, keeps effects only in its own typed form, so for the pattern view
the patterns of MOD and XM are read from the file once more (`pattern::Patterns`), with
the effect codes as the tracker shows them (`A0F`, `C20`). Their byte form:

```
kind u8 (1 MOD, 2 XM), channels u8, patterns u16 LE
orders u16 LE, then the order list, a pattern number (u8) each
per pattern: rows u16 LE, then rows × channels cells of 5 bytes:
  note      0 none, 1..=120 (1 = C-0; ProTracker's C-1 is 13), 255 key-off
  instr     0 none
  vol       the XM volume column byte, 0 empty (always 0 in MOD)
  fx, param the effect number (0..=15 in MOD, up to 35 in XM: G..Z) and its parameter
```

AY music has patterns of its own form (`aypattern::Patterns`, as Vortex Tracker shows
them): every position of each chip's song read into rows (PT3 from its channel streams,
as the player reads them; PT2 and STC from their rows), the chips side by side, each
different combination once. The same head with kind 3 and 3 channels a chip; then per
row and chip:

```
flags u8  1: an envelope period set on the row, 2: a noise
env u16 LE, noise u8
3 cells of 8 bytes:
  note      0 none, 1..=96 (1 = C-1), 255 a rest
  sample    the sample's number + 1 (0 none)
  envelope  1..=15 a shape, 16 the envelope off (0 none)
  ornament  the ornament's number + 1 (0 none)
  volume    1..=15 (0 none)
  effect, delay, parameter   as Vortex Tracker numbers the effects (0 none)
```

Its `ROW` events carry the view's pattern at the first chip's position and the row
playing, every frame.

### Events

An observer on xmrsplayer (for AY music the stream itself; its rows are frames) records
what is played, as 32-bit words:

```
ROW      (1 << 28) | pattern << 10 | row        a row starts (pattern: the file's number)
CHANNELS (2 << 28) | count                      on every row and tick, followed by
                                                ceil(count / 4) words: a byte per channel,
                                                low byte first: the channel's peak since
                                                the last tick, 0..=127 for -48..0 dBFS,
                                                +0x80 when the channel (re)starts its sample
REGS     (3 << 28) | chips                      AY music, every frame after CHANNELS:
                                                ceil(14 × chips / 4) words, the chips'
                                                registers 0..13, low byte first (13 is
                                                0xFF when the shape was not written)
```

The worklet takes them after every `mod_read`, so their time is known to a render
quantum (128 frames); the page applies them the output latency later, in time with what
is heard. A seek drops the events not taken yet.

A stream at another rate than the output (`resample::Resampler`) is converted once, by a
windowed-sinc filter (Kaiser, polyphase): flat to 90% of the lower Nyquist frequency
(19.8 kHz at 44.1 kHz), everything from the Nyquist frequency on down by about 120 dB.
Output frame `n` is the input at `n * in_rate / out_rate`, and `N` input frames give
`ceil(N * out_rate / in_rate)`: a track keeps its length and its place.

| Function | |
|----------|-|
| `rs_new(in_rate, out_rate) -> r` | a converter (stereo) |
| `rs_need(r, frames) -> n` | input frames still to push before `frames` output frames can be read |
| `rs_push(r, frames)` | pushes the first `frames` frames of the output buffer (what a stream's read just gave) |
| `rs_finish(r)` | the stream has no more frames |
| `rs_read(r, frames) -> n` | up to `frames` converted frames into the output buffer |
| `rs_ended(r)`, `rs_free(r)` | everything read; let go of it |

## Tests

```sh
cargo test -p audiocore
```

Real files are not in the repository; point the tests to your own:

```sh
AUDIOCORE_MP3=path/to/a.mp3:path/to/b.mp3 cargo test --release -p audiocore --test mp3_stream
AUDIOCORE_MODS=path/to/a.mod:path/to/b.xm cargo test --release -p audiocore --test tracker -- --nocapture
AUDIOCORE_AY=path/to/a.pt3=226.65@p:path/to/b.pt3 cargo test --release -p audiocore --test ay -- --nocapture
AUDIOCORE_AY_PSG=path/to/a.stp=path/to/a.psg cargo test --release -p audiocore --test ay matches_psg -- --nocapture
AUDIOCORE_FLAC=path/to/a.flac=path/to/a.wav cargo test --release -p audiocore --test flac -- --nocapture
AUDIOCORE_WAV=path/to/a.wav:path/to/b.wav cargo test --release -p audiocore --test wav -- --nocapture
AUDIOCORE_DSD=path/to/a.dsf:path/to/b.dff cargo test --release -p audiocore --test dsd -- --nocapture
AUDIOCORE_OGG=path/to/a.ogg:path/to/b.opus cargo test --release -p audiocore --test ogg -- --nocapture
AUDIOCORE_AAC=path/to/a.m4a:path/to/b.aac cargo test --release -p audiocore --test aac -- --nocapture
AUDIOCORE_VGM_REF=path/to/a.vgm=path/to/a.raw cargo test --release -p audiocore --lib matches_ymfm -- --nocapture
AUDIOCORE_SF2=$PWD/a.sf2 AUDIOCORE_MIDI=$PWD/a.mid cargo test --release -p audiocore --lib midi sf2 -- --nocapture
```

- `mp3_stream`: the streaming decoder against `nanomp3::decode_all`, bit for bit, whatever
  the sizes of the chunks the bytes arrive in;
- `tracker`: modules load, play to an end, know their length within a few percent,
  seek; created and dropped many times; every played row is a row of the parsed
  patterns, starting at the first order;
- `ay`: PT3 modules load, play one pass, seek; with `=<seconds>@p|s` after a path, its
  length on the Pentagon (`p`) or the Spectrum 128 (`s`) must be that (zxart.ee's);
  `matches_psg_dumps`: the registers of every frame match a reference dump
  (`AUDIOCORE_AY_PSG`, a list of `module=dump.psg`, the dumps by `zxtune123 --convert mode=psg,filename=a.psg a.stp`;
  `cargo run --release -p audiocore --example ay_regs -- a.stp` prints ours);
  `psg_plays_as_its_source`: each one-chip module of `AUDIOCORE_AY` made into a PSG dump
  plays as the module, bit for bit.
- `wav`: pushed in 64 KB chunks, every frame of the data comes out; a seek the player's
  way (the head, then the bytes from a frame) gives the same samples.
- `dsd`: every frame comes out, the length is the one the head gives; seeks the player's
  way (the head, then the bytes from a seek unit, the warm-up dropped) give the same
  samples, bit for bit.
- `ogg` (Vorbis and Opus files, chained too): the length is the last page's granule
  position (of a chained file the links' together, Opus' pre-skip off); seeks the
  player's way (the head, then the bytes from 4 s before the time; into a later link,
  from the start) land on the target and give the same samples, bit for bit (Opus within
  60 dB: its decoder converges); damaged and cut copies end without a panic.
- `aac`: the bytes in 64 KB chunks, answering the stream's `want`; an MP4 file's length
  is its edit's, nine seeks land on the target with the same samples, bit for bit (a
  file with PNS: another noise); damaged and cut copies end without a panic.
- `matches_ymfm_bit_for_bit`: the chip's samples of a VGM against C++ ymfm driven the
  same way (`a.raw`: 16-bit stereo at the chip's rate, left then right; one register
  write a chip sample, a command at the chip's exact time). `utils/ymfm-ref.sh a.vgm …`
  builds ymfm (our copy) with `utils/ymfm-ref.cpp`, makes the raw files and runs the test.

VGM is checked against a reference render of the same file: the same level and, sample by
sample, the same wave (a correlation of about 0.9). TFC too (`cargo run --release -p audiocore
--example tfc_render -- a.tfc a.wav` renders ours): the same length to the frame, the level
to 1%, the loudness over time with a correlation of 0.99, the wave 0.95. E-Tracker the
same way (`--example saa_render -- a.saa a.wav`): the length to the frame, the notes'
pitches, the loudness over time 0.96 (the noise is random).

MP3, FLAC, WAV, Ogg Vorbis and AAC are checked against FFmpeg, file by file, the way the player reads them
(chunks, stereo) and seeks (the bytes from an offset into a new stream):

```sh
cargo run --release -p audiocore --example ffmpeg_compare -- a.mp3 b.flac c.wav d.ogg e.m4a
```

Each line gives the length against FFmpeg's, the lag, the largest difference, the
signal-to-noise ratio and the share of samples equal bit for bit, then three seeks against
the whole decode: where each lands and whether the samples and the end are the same. FLAC
and WAV (8 to 32 bits, float, mono, 5.1) are the same bit for bit, MP3 (MPEG-1, -2, -2.5,
CBR and VBR) the same length with a difference at the level of rounding (above 120 dB).

Ogg Vorbis is checked the same way (`ffmpeg_compare -- a.ogg`), against FFmpeg's own
Vorbis decoder and against libvorbis (`$VORBIS_REF`: a program that writes the file's
first stream as stereo f32, for example on `ov_read_float`; else FFmpeg's `libvorbis`,
16-bit). Measured (30 s at quality 0, 5 and 10, 5.1 at 48 kHz, mono at 22 kHz, 0.3 s):
the same length to the frame and no lag, 131 dB against FFmpeg and against libvorbis
(the largest difference 4·10⁻⁷; FFmpeg and mpv against libvorbis 136 dB), seeks at 25,
50 and 80% land on the frame with the same samples. Decoding speed (WebAssembly): 210–255
times real time, 5.1 112.

Ogg Opus (`ffmpeg_compare -- a.opus`) is checked against FFmpeg's own Opus decoder and
against libopus, Xiph's reference library (FFmpeg's `libopus`). Files by libopus from
music: 30 s at 64, 128 and 256 kbit/s (60 ms frames), 24 kbit/s (hybrid), 12 kbit/s mono
at 16 kHz (SILK), 5.1 at 256 kbit/s, 0.3 s on one page, two chained links (Opus, and
Vorbis): the same length to the frame and no lag; against libopus 79.1–84.4 dB, hybrid
81.3, 5.1 71.5 (FFmpeg's own 70.4), SILK bit for bit (FFmpeg's own decoder against
libopus: 25–74 dB, SILK a sample late); the chained files against their links decoded apart 77–85 dB.
opus-pure's decode of the RFC 8251 test vectors gives the reference final range on all
of their 21,875 packets. Seeks at 25, 50 and 80% land on the frame with the same samples
(SILK 70 dB: its decoder converges slower). Speed (WebAssembly): 155–475 times real time,
5.1 58.

DSD is checked against an exact reference and against FFmpeg (the decoder of VLC, mpv,
Kodi) and the mpv player. Test files are made from any music by our own fifth-order
sigma-delta modulator (`examples/dsd_encode.rs`; PCM at the DSD rate from FFmpeg):

```sh
ffmpeg -i music.flac -t 20 -af aresample=2822400:resampler=soxr,volume=-6dB -f f32le -ac 2 - \
  | cargo run --release -p audiocore --example dsd_encode -- 2822400 a.dsf
cargo run --release -p audiocore --example dsd_compare -- a.dsf b.dff
```

The reference filters the bits themselves in f64 (140 dB) straight to 44.1 kHz; each
decoder is brought there by the engine's converter, so only the decoders' own work in
the audio band differs. Measured (music, 20 s): ours against the reference 122 dB
(DSD64), 123 dB (DSD128), 124 dB (DSD256, DSD512), 122 dB (DSD64 of the 48 kHz family); FFmpeg and mpv 107–110 dB (their 96-tap filter droops
a little: −0.00025 dB at 15 kHz), the same gain; ours against FFmpeg 107–110 dB. The
length is the same to the frame. Decoding speed (native, one core): DSD64 36 times real
time, DSD128 25.

DST is checked against the reference outputs of the MPEG-4 conformance streams
(ISO/IEC 14496-26: 21 streams of 1 to 6 channels, DSD64, with every segmentation and
mapping, frames stored plain among them; each as MP4 of DST frames and of the frames
decoded):

```sh
cargo run --release -p audiocore --example dst_compare -- <DST mp4 folder> <reference folder> [<out folder>]
```

Every frame of all 21 bit for bit; then each stream as a DSDIFF file (DST, with a `DSTI`
index) and its reference as plain DSDIFF through the DSD stream: the same PCM bit for bit,
from the start and after seeks from the index and from 100 bytes before a frame. FFmpeg
decodes 12 of the streams to the reference (not the segmented ones). Speed: 7 times real
time in stereo in WebAssembly, 6 channels 2 (native 9 and 3); a read of 128 frames under
1 ms. DST adds 34 KB to the module (gzip 10.5 KB). Every number:
[RESULTS.md](RESULTS.md).

AAC is checked the same way against FFmpeg's own decoder: music by FFmpeg's encoder
(64–256 kbit/s, 22–48 kHz, mono, 5.1, PNS, intensity and M/S forced, `moov` first and
last) and the conformance streams of FFmpeg's tests: 136.8–138.0 dB with no lag (the
largest difference 2–5·10⁻⁷), the length of an MP4 file exactly its edit's (FFmpeg does
not trim the end: 4–768 frames more), MP4 seeks land on the sample with the same samples.
HE-AAC: 127.9–129.7 dB, the same length; after a seek the same samples but where SBR adds
noise (its generators run on from the start). HE-AAC v2 (phases, 20 and 34 bands, a switch
between them): 131.6–132.5 dB, the same length. AAC adds 140 KB to the module (61 KB
gzipped), SBR and PS 85 KB of it; decoding speed (WebAssembly): AAC-LC 287–403 times real
time (5.1 225), HE-AAC 103–115, HE-AAC v2 128–209. Against the reference waveforms of
the MPEG-4 conformance streams (ISO/IEC 14496-26), on a par with FFmpeg: AAC-LC 108–131 dB, Main
103.8–132.8 dB (at all 12 rates), LTP 123.5–129.7 dB, 960-sample frames 121.8–123.1 dB
(12 rates), coupling channels 112.8–116.1 dB, SBR and PS 95.9–127.5 dB. Every file
and number: [RESULTS.md](RESULTS.md).

All of it by one command, `utils/audiocore-results.sh` (described in
[utils/README.md](../utils/README.md)): the test files made from a piece of music, every
comparison above, the reference player's register dumps of a whole AY library, and the
synthesised formats against reference renders through the `render` example (`cargo run
--release -p audiocore --example render -- a.mod ours.wav [reference.wav]`: modules, AY music,
VGM, TFC, E-Tracker, MIDI with `AUDIOCORE_SF2`; ours at 44.1 kHz, and against a reference
WAV the lengths, the loudness, how it follows the reference's in 20 and 200 ms blocks, the
waveforms' correlation at the best lag and the speed); the numbers go to a summary that
RESULTS.md is written from.

## Versions

[Semantic Versioning](https://semver.org/): MAJOR for incompatible changes to the
exported functions (the worklet depends on them), MINOR for new features, PATCH for fixes.
The version is the one in `Cargo.toml`; every change goes into [CHANGELOG.md](CHANGELOG.md),
and CI checks that the changelog starts with it and that a change to the crate raises it.

## Dependencies and license

- [nanomp3](https://github.com/robbie01/nanomp3) (MIT or Apache-2.0): a port of minimp3,
  bit-exact with it;
- [xmrsplayer](https://codeberg.org/sbechet/xmrsplayer) and
  [xmrs](https://codeberg.org/sbechet/xmrs) (MIT): the module loader and player;
- [claxon](https://github.com/ruuda/claxon) (Apache-2.0): the FLAC frame decoder;
- [psg](https://github.com/thedjinn/psg-rs) (MIT, its notice in `src/psg/mod.rs`): the
  AY-3-8910 (Ayumi by Peter Sovietov in Rust), taken into `src/psg/` with measured
  volume tables, a stereo of its own (ABC: A and C all on their side, B at 60% on both) and a
  soft top (a resonant low-pass at 9.65 kHz), checked against reference renders;
- the PT3 replayer is a port of [Volutar's C version](https://github.com/Volutar/pt3player)
  (MIT, its notice in `src/pt3.rs`) of Sergey Bulba's PT3 player; PT2, PT1, STC, ST3, STP and SQT are
  this project's own, from the formats' descriptions (STP: KSA's, with its player; ST3:
  Sergey Bulba's) or how the player works (PT1, SQT); ASC after Sergey Bulba's player in
  [Ay_Emul](https://bulba.untergrund.net/) (its sources may be used with a reference to the author);
- [ymfm](https://github.com/aaronsgiles/ymfm) by Aaron Giles (BSD-3-Clause, its notice
  in `src/fm/mod.rs`): the FM chips, ported to Rust in `src/fm/` from commit `81aec25`
  (OPL family; OPN, the YM2203, in `src/fm/opn.rs`);
- the TFC player is this project's own, from how TFM Music Maker's player (Alone Coder)
  reads a compiled song; the E-Tracker player too, from how ESI's player works (Stefan
  Drissen's [disassembly](https://github.com/stefandrissen/e-tracker-player));
- [SAASound](https://github.com/stripwax/SAASound) by Dave Hooper and Simon Owen
  (BSD-3-Clause, its notice in `src/saa.rs`): how the SAA1099 behaves, measured on real
  chips, written anew in `src/saa.rs`;
- [lewton](https://github.com/RustAudio/lewton) (MIT or Apache-2.0): the Vorbis packet
  decoder (without its Ogg reader: the pages are read here);
- [opus-pure](https://github.com/stephenberry/opus-pure) by Stephen Berry (BSD-3-Clause,
  as libopus, by Xiph.Org and the other authors of libopus): the Opus decoder, a port of
  libopus (its Ogg reader not used);
- the Huffman codebooks of AAC, SBR and parametric stereo and SBR's noise table are
  rebuilt, as data, from the tables of PacketVideo's AAC decoder (Android, Apache-2.0,
  the notices in `src/aac_tables.rs` and `src/sbr_tables.rs`); the decoder itself is
  this project's own, from the standard;
- [rustysynth](https://github.com/sinshu/rustysynth) by Nobuaki Tanaka (MIT): the
  SoundFont synthesizer of MIDI.

audiocore itself is MIT, as the rest of the repository; `src/fm/` and `src/saa.rs` are BSD-3-Clause,
`src/aac_tables.rs` and `src/sbr_tables.rs` Apache-2.0 (`license = "MIT AND BSD-3-Clause AND
Apache-2.0"`).

The end of a song is found by the stream itself: a row that starts at no later timeline
entry than the last one means the song came round again (xmrsplayer's own loop count
would end a song at a pattern delay, `EEx`, which repeats a row).

Known limits: xmrs cuts a song short when a row jumps within its own order (`B00` with
`D63` on one row, a ProTracker trick); such a module plays a single row. S3M and IT have
no pattern view yet. Next: the formats in the roadmap (`.ay`, VGM of the OPN chips, other ZX trackers).
