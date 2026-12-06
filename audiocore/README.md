**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# audiocore

The audio engine of the [text player](../web/textplayer/): Rust built to WebAssembly and
run in an AudioWorklet. It turns bytes, fed as they arrive, into PCM samples.

- **MP3**, streaming and **gapless**: decoded as it downloads (lazily: a stream holds
  compressed bytes, not PCM). The encoder delay and padding from the LAME/Lavc tag are cut
  off exactly, so the next track can start on the very next sample.
- **Tracker modules**: MOD, XM, S3M, IT. The whole file is loaded at once (modules are
  small) and rendered at the output's own rate. One pass of the song, no loops, so the
  next track can follow it. A module with several subsongs plays the first one.
- **AY music** of the ZX Spectrum: Pro Tracker 3 modules (PT3), TurboSound (two or three
  AY chips) too, Pro Tracker 2 and 1 (PT2, PT1), Sound Tracker (STC, and ST3, its compilation by KSA) and Sound Tracker Pro (STP), SQ-Tracker (SQT, TurboSound too) and ASC Sound Master (ASC), on emulated
  AY-3-8910s (`ay`, `pt3`, `pt2`, `stc`, `stp`, `sqt`, `asc`; the older ones on the row machinery of `rows`; their format
  from the file's name, `ay_format`), ABC stereo, as on a machine: the
  Pentagon (48.83 Hz, the AY at 1.75 MHz) or the Spectrum 128 (the default: 50 Hz,
  1.7734 MHz), picked with `ay_machine`. Lengths match zxart.ee's to a hundredth of a
  second.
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
- **DSD** (DSF and DSDIFF, `.dsf`, `.dff`; DST-compressed DSDIFF is not played), streaming
  the same way (`dsd_new`, then `flac_*`; `dsd::DsdPush`), any DSD rate (DSD64 to DSD512,
  the 48 kHz family too). The bits become PCM at 88.2 kHz (96 kHz) by our own linear-phase
  filters: eight bits to a sample by tables (a byte and eight taps give one sum, looked
  up), then halvings by half-band filters, 120 dB each; flat to 40 kHz, nothing folds into
  that band; full-scale DSD is 1.0. The worklet then converts to the device's rate. A
  seek: the head, then the bytes from a seek unit a little before the time; the filters'
  warm-up is dropped, the samples are those of the decode from the start, bit for bit.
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

The result is `target/wasm32-unknown-unknown/release/audiocore.wasm` (about 750 KB, 290 KB
gzipped). `sitegen --engine <audiocore.wasm>` (or `$AUDIOCORE_WASM`) puts it on the site
as `player/audiocore.<hash>.wasm`, next to the worklet; the `generator` image builds and
sets it itself.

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
| `dsd_granule(h) -> f64` | frames in a seek unit (0 until the head is read); `wav_block` gives its bytes: the unit `k` starts at `flac_audio_start` plus `k` times them |
| `dsd_warmup(h) -> f64` | the frames a seek drops at least (the filters' reach) |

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
  `cargo run --release -p audiocore --example ay_regs -- a.stp` prints ours).
- `wav`: pushed in 64 KB chunks, every frame of the data comes out; a seek the player's
  way (the head, then the bytes from a frame) gives the same samples.
- `dsd`: every frame comes out, the length is the one the head gives; seeks the player's
  way (the head, then the bytes from a seek unit, the warm-up dropped) give the same
  samples, bit for bit.
- `matches_ymfm_bit_for_bit`: the chip's samples of a VGM against C++ ymfm driven the
  same way (`a.raw`: 16-bit stereo at the chip's rate, left then right; one register
  write a chip sample, a command at the chip's exact time).

VGM is checked against a reference render of the same file: the same level and, sample by
sample, the same wave (a correlation of about 0.9). TFC too (`cargo run --release -p audiocore
--example tfc_render -- a.tfc a.wav` renders ours): the same length to the frame, the level
to 1%, the loudness over time with a correlation of 0.99, the wave 0.95. E-Tracker the
same way (`--example saa_render -- a.saa a.wav`): the length to the frame, the notes'
pitches, the loudness over time 0.96 (the noise is random).

MP3, FLAC and WAV are checked against FFmpeg, file by file, the way the player reads them
(chunks, stereo) and seeks (the bytes from an offset into a new stream):

```sh
cargo run --release -p audiocore --example ffmpeg_compare -- a.mp3 b.flac c.wav
```

Each line gives the length against FFmpeg's, the lag, the largest difference, the
signal-to-noise ratio and the share of samples equal bit for bit, then three seeks against
the whole decode: where each lands and whether the samples and the end are the same. FLAC
and WAV (8 to 32 bits, float, mono, 5.1) are the same bit for bit, MP3 (MPEG-1, -2, -2.5,
CBR and VBR) the same length with a difference at the level of rounding (above 120 dB).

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
- [rustysynth](https://github.com/sinshu/rustysynth) by Nobuaki Tanaka (MIT): the
  SoundFont synthesizer of MIDI.

audiocore itself is MIT, as the rest of the repository; `src/fm/` and `src/saa.rs` are BSD-3-Clause
(`license = "MIT AND BSD-3-Clause"`).

The end of a song is found by the stream itself: a row that starts at no later timeline
entry than the last one means the song came round again (xmrsplayer's own loop count
would end a song at a pattern delay, `EEx`, which repeats a row).

Known limits: xmrs cuts a song short when a row jumps within its own order (`B00` with
`D63` on one row, a ProTracker trick); such a module plays a single row. S3M and IT have
no pattern view yet. Next: the formats in the roadmap (`.ay`, VGM of the OPN chips, other ZX trackers).
