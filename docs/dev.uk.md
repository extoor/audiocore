[English](dev.md) | **Українська** | [Русский](dev.ru.md)

# Розробка

## Тести на справжніх файлах

Аудіо в репозиторії немає; тести рушія беруть ваші файли:

```sh
AUDIOCORE_MP3=<a.mp3>:<b.mp3> cargo test --release -p audiocore --test mp3_stream
AUDIOCORE_MODS=<a.mod>:<b.xm> cargo test --release -p audiocore --test tracker -- --nocapture
AUDIOCORE_AY=<a.pt3>:<b.pt3> cargo test --release -p audiocore --test ay -- --nocapture
```

Що перевіряє кожен — у [README рушія](../audiocore/README.uk.md).

## Власні копії звукових бібліотек

Бібліотеки рушія беруться з копій у нашому акаунті GitHub, а не з crates.io (кореневий
`Cargo.toml`, `[patch.crates-io]`, кожна закріплена на коміті; `deny.toml` дозволяє
git-джерела лише цього акаунта):

| Бібліотека | Вихідна | Наша копія | Гілка |
|------------|----------|------------|-------|
| nanomp3 | github.com/robbie01/nanomp3 (форк на GitHub) | github.com/extoor/nanomp3 | `master` |
| xmrs | codeberg.org/sbechet/xmrs | github.com/extoor/xmrs | `podcast-site` |
| xmrsplayer | codeberg.org/sbechet/xmrsplayer | github.com/extoor/xmrsplayer | `podcast-site` |
| claxon (FLAC) | github.com/ruuda/claxon (форк на GitHub) | github.com/extoor/claxon | `master` (мітка `v0.4.3`) |
| ymfm (OPL) | github.com/aaronsgiles/ymfm (форк на GitHub) | github.com/extoor/ymfm | перенесено з `81aec25` |
| rustysynth (MIDI) | github.com/sinshu/rustysynth (форк на GitHub) | github.com/extoor/rustysynth | `main` (`8aa60af`, 1.3.8) |
| lewton (Ogg Vorbis) | github.com/RustAudio/lewton (форк на GitHub) | github.com/extoor/lewton | тег `0.10.2` (`9e377e1`) |
| opus-pure (Opus) | github.com/stephenberry/opus-pure (форк на GitHub) | github.com/extoor/opus-pure | 0.2.6 (`06c585e`) |

ymfm написано на C++: це не залежність, а перенесення на Rust в `audiocore/src/fm/`
(повідомлення — у `mod.rs`); копія зберігає вихідний код, за яким зроблено перенесення. Нова версія
ymfm переноситься вручну — різниця між двома комітами, потім побітовий тест
(`AUDIOCORE_VGM_REF`, README audiocore).

xmrs і xmrsplayer живуть на Codeberg, звідти GitHub форкнути не вміє: їхні копії — звичайні
репозиторії з історією вихідних. `podcast-site` в обох — `main` вихідної і наші коміти: у
xmrsplayer — xmrs за версією, а не за сусіднім шляхом `../xmrs`, якого в git-залежності немає
(у релізах на crates.io те саме робиться під час публікації), і утримувана нота XM, що
затухала на останній точці обвідної; у xmrs — `B00` з `D63` в одному рядку і рівні IT від
ModPlug Tracker і ChibiTracker (13.12.2026, знайдено повним прогоном, RESULTS audiocore), а також паттерни IT, обрізані
до використаних каналів під час завантаження, а сітка імпорту — лише паттерни зі списку позицій
і канали з даними (IT на 4,5 МБ займав 270 МБ, тепер 76; S3M на 40 КБ — 39,5 МБ, тепер 15,7).
Запропонувати їх вихідним — ще зробити.

Синхронізувати бібліотеку, коли потрібно (тут xmrsplayer, xmrs так само; в інших без rebase — їхня
гілка та сама, що й у вихідної):

```sh
git clone https://github.com/extoor/xmrsplayer && cd xmrsplayer
git remote add upstream https://codeberg.org/sbechet/xmrsplayer
git fetch upstream
git push origin upstream/main:main
git switch podcast-site && git rebase upstream/main && git push --force-with-lease
git rev-parse HEAD
```

Для nanomp3, claxon, rustysynth, lewton і opus-pure те саме робить `gh repo sync extoor/<ім'я>`. Нову бібліотеку рушія так само
спершу копіюють в акаунт і підключають із копії, ніколи просто з crates.io. Потім новий коміт — у `rev` у
кореневому `Cargo.toml`, `cargo update -p xmrsplayer` (`-p nanomp3`, `-p xmrs`) і перевірка,
як за будь-якого оновлення: тести, `cargo deny check`, `cargo audit`, рушій на сайті.
