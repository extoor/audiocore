[English](README.md) | **Українська** | [Русский](README.ru.md)

# audiocore

Аудіорушій на Rust і програми на ньому. Він був рушієм плеєра сайту Quasar Radio ([extoor/podcast-site](https://github.com/extoor/podcast-site)) і живе тут окремо, щоб грати будь-де: у браузері (WebAssembly) і нативно — прямо на ЦАП.

| Частина | Що це |
|---------|-------|
| [`audiocore`](audiocore/README.uk.md) | Звуковий рушій плеєра (Rust → WebAssembly), безшовно, файли завантажуються шматками (маленькі файли чипів і модулів — цілком): MP3, FLAC, WAV, DSD (DSF, DFF, DST), Ogg Vorbis і Opus, AAC (LC, HE-AAC v1 і v2); трекерні модулі (MOD, XM, S3M, IT, на xmrsplayer), AY-музика ZX Spectrum (PT3 і TurboSound, PT2, PT1, STC, ST3, ST1, STP, SQT, ASC, AS0, `.ay` з його кодом Z80, дампи PSG, YM, VTX, AYC), TFC, E-Tracker (SAA1099), VGM для чипів OPL, MIDI на SoundFont; звірений з еталонними декодерами й плеєрами ([результати](audiocore/RESULTS.uk.md)) |
| [`quasar-sink`](sink/README.uk.md) | Звук плеєра прямо на ЦАП, біт у біт (Linux ALSA `hw:`, macOS CoreAudio у режимі hog, Windows WASAPI exclusive та ASIO — програма для Windows під GPLv3): PCM на частоті й розрядності джерела, DSD — native або DoP. Для Raspberry Pi з ЦАП на I2S (GentooPlayer) і USB-ЦАП на комп'ютері; плеєр сайту надсилатиме йому звук мережею і через розширення браузера. |
| [`qlog`](qlog/) | Рядки журналу: час UTC, знак, повідомлення (як у програм сайту). |

## Збірка

Rust stable; рушій для браузера:

```sh
cargo build --release -p audiocore --target wasm32-unknown-unknown   # target/wasm32-unknown-unknown/release/audiocore.wasm
cargo build --release -p audiocore --target wasm32-unknown-unknown --no-default-features --features mp3,flac
cargo test
```

Звірка з еталонами: [`docs/dev.uk.md`](docs/dev.uk.md), [`utils/`](utils/README.uk.md), [результати](audiocore/RESULTS.uk.md) рушія.

## Ліцензія

MIT ([LICENSE](LICENSE)); частини, перенесені з інших проєктів, зберігають свої повідомлення (BSD-3-Clause, Apache-2.0 — `audiocore/Cargo.toml`, самі файли).
