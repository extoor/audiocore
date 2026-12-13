**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# quasar-sink

The player's sound straight to an audio device, bit for bit: the engine (`audiocore`)
decodes natively, PCM goes out at the source's own rate and depth (no resampling, no
volume in software), DSD as it is — native DSD or DoP. Linux, ALSA `hw:` devices,
exclusive; no libasound (the device file and its ioctls), one static program.

The first version plays a local file and tells what a device takes; the page's protocol
over the network (the player's "Output" to a device) comes next (roadmap 18 in
`CLAUDE.md`).

```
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

Checked (13.12.2026): the dump of FLAC and WAV (16 and 24 bits, synthetic and real
files) equals FFmpeg's integer decode byte for byte; DSF to `DSD_U8` equals an
independent reader's bits, `DSD_U32_BE` and DoP their framing (DSD64, DSD256).
Multichannel sources are mixed to stereo for now (not bit for bit).

Build for a Raspberry Pi (aarch64, static, no C toolchain needed):

```
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static" \
cargo build --release -p quasar-sink --target aarch64-unknown-linux-musl
```
