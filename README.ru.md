[English](README.md) | [Українська](README.uk.md) | **Русский**

# audiocore

Аудиодвижок на Rust и программы на нём. Он был движком плеера сайта Quasar Radio ([extoor/podcast-site](https://github.com/extoor/podcast-site)) и живёт здесь отдельно, чтобы играть где угодно: в браузере (WebAssembly) и нативно — прямо на ЦАП.

| Часть | Что это |
|-------|---------|
| [`audiocore`](audiocore/README.ru.md) | Звуковой движок плеера (Rust → WebAssembly), бесшовно, файлы качаются кусками (маленькие файлы чипов и модулей — целиком): MP3, FLAC, WAV, DSD (DSF, DFF, DST), Ogg Vorbis и Opus, AAC (LC, HE-AAC v1 и v2); трекерные модули (MOD, XM, S3M, IT, на xmrsplayer), AY-музыка ZX Spectrum (PT3 и TurboSound, PT2, PT1, STC, ST3, ST1, STP, SQT, ASC, AS0, `.ay` с его кодом Z80, дампы PSG, YM, VTX, AYC), TFC, E-Tracker (SAA1099), VGM для чипов OPL, MIDI на SoundFont; сверен с эталонными декодерами и плеерами ([результаты](audiocore/RESULTS.ru.md)) |
| [`quasar-sink`](sink/README.ru.md) | Звук плеера прямо на ЦАП, бит в бит (Linux ALSA `hw:`, macOS CoreAudio в режиме hog, Windows WASAPI exclusive и ASIO — программа для Windows под GPLv3): PCM на частоте и разрядности источника, DSD — native или DoP. Для Raspberry Pi с ЦАП на I2S (GentooPlayer) и USB-ЦАП на компьютере; плеер сайта будет слать ему звук по сети и через расширение браузера. |
| [`qlog`](qlog/) | Строки журнала: время UTC, знак, сообщение (как у программ сайта). |

## Сборка

Rust stable; движок для браузера:

```sh
cargo build --release -p audiocore --target wasm32-unknown-unknown   # target/wasm32-unknown-unknown/release/audiocore.wasm
cargo build --release -p audiocore --target wasm32-unknown-unknown --no-default-features --features mp3,flac
cargo test
```

Сверка с эталонами: [`docs/dev.ru.md`](docs/dev.ru.md), [`utils/`](utils/README.ru.md), [результаты](audiocore/RESULTS.ru.md) движка.

## Лицензия

MIT ([LICENSE](LICENSE)); части, перенесённые из других проектов, сохраняют свои уведомления (BSD-3-Clause, Apache-2.0 — `audiocore/Cargo.toml`, сами файлы).
