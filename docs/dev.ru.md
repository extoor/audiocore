[English](dev.md) | [Українська](dev.uk.md) | **Русский**

# Разработка

## Тесты на настоящих файлах

Аудио в репозитории нет; тесты движка берут ваши файлы:

```sh
AUDIOCORE_MP3=<a.mp3>:<b.mp3> cargo test --release -p audiocore --test mp3_stream
AUDIOCORE_MODS=<a.mod>:<b.xm> cargo test --release -p audiocore --test tracker -- --nocapture
AUDIOCORE_AY=<a.pt3>:<b.pt3> cargo test --release -p audiocore --test ay -- --nocapture
```

Что проверяет каждый — в [README движка](../audiocore/README.ru.md).

## Свои копии звуковых библиотек

Библиотеки движка берутся из копий в нашем аккаунте GitHub, а не с crates.io (корневой
`Cargo.toml`, `[patch.crates-io]`, каждая закреплена на коммите; `deny.toml` разрешает
git-источники только этого аккаунта):

| Библиотека | Исходная | Наша копия | Ветка |
|------------|----------|------------|-------|
| nanomp3 | github.com/robbie01/nanomp3 (форк на GitHub) | github.com/extoor/nanomp3 | `master` |
| xmrs | codeberg.org/sbechet/xmrs | github.com/extoor/xmrs | `podcast-site` |
| xmrsplayer | codeberg.org/sbechet/xmrsplayer | github.com/extoor/xmrsplayer | `podcast-site` |
| claxon (FLAC) | github.com/ruuda/claxon (форк на GitHub) | github.com/extoor/claxon | `master` (метка `v0.4.3`) |
| ymfm (OPL) | github.com/aaronsgiles/ymfm (форк на GitHub) | github.com/extoor/ymfm | перенесён с `81aec25` |
| rustysynth (MIDI) | github.com/sinshu/rustysynth (форк на GitHub) | github.com/extoor/rustysynth | `main` (`8aa60af`, 1.3.8) |
| lewton (Ogg Vorbis) | github.com/RustAudio/lewton (форк на GitHub) | github.com/extoor/lewton | тег `0.10.2` (`9e377e1`) |
| opus-pure (Opus) | github.com/stephenberry/opus-pure (форк на GitHub) | github.com/extoor/opus-pure | 0.2.6 (`06c585e`) |

ymfm написан на C++: это не зависимость, а перенос на Rust в `audiocore/src/fm/`
(уведомление — в `mod.rs`); копия хранит исходник, по которому сделан перенос. Новая версия
ymfm переносится вручную — разница между двумя коммитами, потом побитовый тест
(`AUDIOCORE_VGM_REF`, README audiocore).

xmrs и xmrsplayer живут на Codeberg, оттуда GitHub форкнуть не умеет: их копии — обычные
репозитории с историей исходных. `podcast-site` в обеих — `main` исходной и наши коммиты: в
xmrsplayer — xmrs по версии, а не по соседнему пути `../xmrs`, которого у git-зависимости нет
(в релизах на crates.io то же самое делается при публикации), и удерживаемая нота XM, которая
затухала на последней точке огибающей; в xmrs — `B00` с `D63` в одной строке и уровни IT от
ModPlug Tracker и ChibiTracker (13.12.2026, найдено полным прогоном, RESULTS audiocore), а ещё паттерны IT, обрезанные
до используемых каналов при загрузке, а сетка импорта — только паттерны из списка позиций и
каналы с данными (IT на 4,5 МБ занимал 270 МБ, теперь 76; S3M на 40 КБ — 39,5 МБ, теперь 15,7).
Предложить их исходным — ещё сделать.

Синхронизировать библиотеку, когда нужно (здесь xmrsplayer, xmrs так же; у остальных без rebase — их
ветка та же, что у исходной):

```sh
git clone https://github.com/extoor/xmrsplayer && cd xmrsplayer
git remote add upstream https://codeberg.org/sbechet/xmrsplayer
git fetch upstream
git push origin upstream/main:main
git switch podcast-site && git rebase upstream/main && git push --force-with-lease
git rev-parse HEAD
```

Для nanomp3, claxon, rustysynth, lewton и opus-pure то же делает `gh repo sync extoor/<имя>`. Новая библиотека движка так же
сначала копируется в аккаунт и подключается из копии, никогда прямо с crates.io. Затем новый коммит — в `rev` в
корневом `Cargo.toml`, `cargo update -p xmrsplayer` (`-p nanomp3`, `-p xmrs`) и проверка,
как при любом обновлении: тесты, `cargo deny check`, `cargo audit`, движок на сайте.
