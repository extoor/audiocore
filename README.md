**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# audiocore

An audio engine in Rust and the programs on it. It was the player's engine of the Quasar Radio site ([extoor/podcast-site](https://github.com/extoor/podcast-site)) and lives here on its own, so that it can play anywhere: in a browser (WebAssembly), and natively — straight to a DAC.

| Part | What it is |
|------|------------|
| [`audiocore`](audiocore/) | The player's audio engine (Rust → WebAssembly), gapless, files downloaded in chunks (the small ones of chips and modules whole): MP3, FLAC, WAV, DSD (DSF, DFF, DST), Ogg Vorbis and Opus, AAC (LC, HE-AAC v1 and v2); tracker modules (MOD, XM, S3M, IT, on xmrsplayer), AY music of the ZX Spectrum (PT3 and TurboSound, PT2, PT1, STC, ST3, ST1, STP, SQT, ASC, AS0, `.ay` with its Z80 code, the dumps PSG, YM, VTX, AYC), TFC, E-Tracker (SAA1099), VGM of the OPL chips, MIDI on a SoundFont; checked against reference decoders and players ([results](audiocore/RESULTS.md)) |
| [`quasar-sink`](sink/) | The player's sound straight to a DAC, bit for bit (Linux ALSA `hw:`, macOS CoreAudio hog mode, Windows WASAPI exclusive and ASIO — the Windows program GPLv3): PCM at the source's rate and depth, DSD native or DoP. For a Raspberry Pi with a DAC on I2S (GentooPlayer) and a USB DAC on a computer; the site's player will send it the sound over the network and through a browser extension. |
| [`qlog`](qlog/) | Log lines: UTC time, a sign, the message (the same as the site's programs). |

## Build

Rust stable; the engine for the browser:

```sh
cargo build --release -p audiocore --target wasm32-unknown-unknown   # target/wasm32-unknown-unknown/release/audiocore.wasm
cargo build --release -p audiocore --target wasm32-unknown-unknown --no-default-features --features mp3,flac
cargo test
```

Checks against references: [`docs/dev.md`](docs/dev.md), [`utils/`](utils/README.md), the engine's [results](audiocore/RESULTS.md).

## License

MIT ([LICENSE](LICENSE)); parts ported from other projects keep their notices (BSD-3-Clause, Apache-2.0 — `audiocore/Cargo.toml`, the files themselves).
