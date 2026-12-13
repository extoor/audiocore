**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# quasar-sink

The player's sound straight to an audio device, bit for bit: the engine (`audiocore`)
decodes natively, PCM goes out at the source's own rate and depth (no resampling, no
volume in software), DSD as it is — native DSD or DoP. Linux, ALSA `hw:` devices,
exclusive; no libasound (the device file and its ioctls), one static program.

It plays what the site's player sends over the network (`serve`: the player's "Output"
to a device, roadmap 18 in `CLAUDE.md`), a local file (`play`), and tells what a device
takes (`caps`).

```
quasar-sink serve [--listen 0.0.0.0:7700] [--device hw:CARD=DAC,DEV=0]
                  [--dsd native|dop|auto] [--token-file /etc/quasar-sink/token] [--dump <file>]
quasar-sink token --new <file>
quasar-sink send ws://<host>:7700 <file> [--token-file <file>] [--pause <s>,<s>]
quasar-sink caps [hw:CARD=DAC,DEV=0]
quasar-sink play <file> [--device hw:CARD=DAC,DEV=0] [--dsd native|dop|auto]
                        [--dump <file>] [--format <format>]
```

- `caps` opens the device for a moment (nothing plays): its formats, channels, and which
  of the common rates it takes for each format. A busy device is told, not taken.
- `play`: FLAC, WAV, MP3, Ogg Vorbis and Opus, AAC (ADTS, MP4), DSF, DSDIFF and DST.
  PCM — the widest of `S32_LE`, `S24_LE`, `S24_3LE`, `S16_LE` the device takes at the
  file's rate (never narrower than the source); a rate it does not take is an error, not
  a resampling. DSD — native first (`DSD_U32_BE`, `_U32_LE`, `_U16_BE`, `_U16_LE`, `_U8`
  at the DSD rate / 8 / bytes), then DoP (DSD rate / 16 in `S32_LE`, `S24_LE`,
  `S24_3LE`); `--dsd` picks one.
- `--version` prints the version.
- `--dump` writes what would go to the device into a file (the device is not opened):
  the check that the output is bit for bit.

## Over the network

`serve` is the player's worklet moved out of the browser: the page (through the browser
extension, later) sends it the worklet's messages on a WebSocket — `open`, the bytes,
`end`, `play`, `next`, `pause` … — and gets the worklet's answers: `format`, `time`,
`waiting`, `ended`, `want`, `seeked`, `tools`, `error`. The page fetches the file as it
does now (ranges, its cookies, its buffering), so seeks, gapless playback and private
sections work the same; the engine decodes here, natively.

- Messages: JSON text frames, as the worklet's (`{ "t": "open", "id": 1, "kind": "flac" }`);
  a stream's bytes are binary frames — its id first (4 bytes, little-endian), then the
  bytes. Besides the worklet's: `{ "t": "hello", "token" }` first (answered with `hello` —
  the program's version — and `engine`, or `denied` and the connection closed), and
  `{ "t": "out", "format", "rate", "dop" }` when the device is opened (the player's
  `Out:` line). An `error` may carry `busy`: the program holding the device.
- The token: `quasar-sink token --new <file>` writes 32 random bytes (hex) to a file only
  its owner reads (0600) and prints them; the player is given the same token once.
- One controller at a time: a newer one takes over (the older is closed); one leaving
  stops the sound. A connection from a web page (an `Origin` other than a browser
  extension's) is refused; a program (no `Origin`) may connect.
- The device is held only while there is sound: paused, stopped or at the end it is let
  go, so other players (mpd, Roon …) may use it; a pause keeps what the device had not
  played yet and plays it first when the sound goes on. A busy device is reported with the
  program holding it ("ЦАП занят: mpd (1234)"); nothing else is stopped.
- Limits: messages up to 4 MB, up to 64 MB of a stream not decoded yet, 4 streams, 4
  connections waiting for their `hello` (10 s each).
- `--dump` writes the sound to a file instead (as fast as it decodes): the check that the
  network gives what `play` does. `send` is a controller for checks: it plays a local file
  through a `serve` the way the page does (no more than 8 MB ahead, `want` for MP4, a
  pause with `--pause`).

Checked (13.12.2026): FLAC 16/44.1 and 24/96, AAC in MP4 (`moov` at the end too), MP3,
DSF, DSDIFF and DST through `serve --dump` give the same bytes as `play --dump`, with a
pause too; a wrong token and a web page's `Origin` are refused.

## Checks

Checked (13.12.2026): the dump of FLAC and WAV (16 and 24 bits, synthetic and real
files) equals FFmpeg's integer decode byte for byte; DSF to `DSD_U8` equals an
independent reader's bits, `DSD_U32_BE` and DoP their framing (DSD64, DSD256).
Multichannel sources are mixed to stereo for now (not bit for bit).

## Build

For a Raspberry Pi (aarch64, static, no C toolchain needed):

```
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static" \
cargo build --release -p quasar-sink --target aarch64-unknown-linux-musl
```
