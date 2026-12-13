# utils

[English](README.md) | [Українська](README.uk.md) | **Русский**

Вспомогательные скрипты сверки движка с эталонами.

## audiocore-results.sh: все форматы движка против эталонов

Полная сверка audiocore одной командой, для `audiocore/RESULTS.md`:

```sh
utils/audiocore-results.sh [<музыка> [<куда>]]    # PARTS="decoders dsd ay chips modules midi"
```

Из 30 с `<музыки>` (любой файл, который читает FFmpeg; по умолчанию
`build/test-media/sound.mp3`) делает тестовые файлы кодерами FFmpeg (WAV, FLAC, MP3
MPEG-1/2/2.5 CBR и VBR, Vorbis, Opus SILK/гибрид/CELT, AAC в MP4 и ADTS; все, кроме MP3, ещё и 5.1) и
`dsd_encode` (DSF, DSDIFF), дальше запускает `ffmpeg_compare` (FFmpeg, libvorbis, libopus;
потоки AAC ISO/IEC 14496-26 против их эталонных волн и образцы FATE от FFmpeg, если они есть
в `build/test-media/iso/`, `fate/`), `dsd_compare` (точный фильтр, FFmpeg, mpv),
`dst_compare` (потоки DST ISO), тест AY `matches_psg_dumps` на дампах регистров эталонного
плеера для каждого файла AY из `$AY_DIR` (`/media/ay`) и тестовых файлов эталона, и пример
`render` против рендеров эталона (`$ZXTUNE`, zxtune123): его тестовые файлы AY, образцы VGM,
TFC и E-Tracker, каждый модуль из `$MOD_DIR` (`/media/trackers`) и сгенерированную вещь MIDI
против FluidSynth на том же SoundFont (`$SF2`, FluidR3_GM); VGM ещё и против C++ ymfm
(`ymfm-ref.sh`). Файлы из других источников
подключаются, если они есть (скачаны вручную, никогда не в git): `build/test-media/modarchive/`
(S3M, IT, XM), `vgm-opl/` (VGM для OPL3), `midi/` (вещи MIDI). Логи — в `<куда>/logs/`, числа — в
`<куда>/summary.md` (по умолчанию `build/audiocore-results/<дата>/`). Часть без своих файлов
или программ пропускается. Час и больше: запускать из `build/queue/`.

## ymfm-ref.sh: VGM против C++ ymfm, побитово

```sh
utils/ymfm-ref.sh a.vgm b.vgz …    # OUT=<папка> для raw-файлов (по умолчанию build/ymfm/raw)
```

Клонирует нашу копию ymfm (`github.com/extoor/ymfm`, на коммите, за которым идёт порт
audiocore `src/fm/`) в `build/ymfm/`, собирает с ней `utils/ymfm-ref.cpp` — VGM чипов OPL,
сыгранный так, как его играет audiocore: на частоте чипа, команда — когда время чипа до неё
дойдёт, одна запись в регистр на сэмпл чипа, — пишет сэмплы чипа каждого файла (16 бит
стерео) и запускает на них тест `matches_ymfm_bit_for_bit`. `audiocore-results.sh` запускает
его на своих VGM.
