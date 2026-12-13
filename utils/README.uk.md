# utils

[English](README.md) | **Українська** | [Русский](README.ru.md)

Допоміжні скрипти звірки рушія з еталонами.

## audiocore-results.sh: усі формати рушія проти еталонів

Повна звірка audiocore однією командою, для `audiocore/RESULTS.md`:

```sh
utils/audiocore-results.sh [<музика> [<куди>]]    # PARTS="decoders dsd ay chips modules midi"
```

З 30 с `<музики>` (будь-який файл, який читає FFmpeg; типово `build/test-media/sound.mp3`)
робить тестові файли кодерами FFmpeg (WAV, FLAC, MP3 MPEG-1/2/2.5 CBR і VBR, Vorbis, Opus
SILK/гібрид/CELT, AAC в MP4 і ADTS; усі, крім MP3, ще й 5.1) і `dsd_encode` (DSF, DSDIFF), далі запускає
`ffmpeg_compare` (FFmpeg, libvorbis, libopus; потоки AAC ISO/IEC 14496-26 проти їхніх
еталонних хвиль і зразки FATE від FFmpeg, якщо вони є в `build/test-media/iso/`, `fate/`),
`dsd_compare` (точний фільтр, FFmpeg, mpv), `dst_compare` (потоки DST ISO), тест AY
`matches_psg_dumps` на дампах регістрів еталонного плеєра для кожного файла AY з `$AY_DIR`
(`/media/ay`) і тестових файлів еталона, і приклад `render` проти рендерів еталона
(`$ZXTUNE`, zxtune123): його тестові файли AY, зразки VGM, TFC і E-Tracker, кожен модуль із
`$MOD_DIR` (`/media/trackers`) і згенерований твір MIDI проти FluidSynth на тому самому
SoundFont (`$SF2`, FluidR3_GM); VGM ще й проти C++ ymfm (`ymfm-ref.sh`). Файли з інших джерел долучаються, якщо вони є (завантажені
вручну, ніколи не в git): `build/test-media/modarchive/` (S3M, IT, XM), `vgm-opl/` (VGM для
OPL3), `midi/` (твори MIDI). Логи — у `<куди>/logs/`, числа — у `<куди>/summary.md`
(типово `build/audiocore-results/<дата>/`). Частина без своїх файлів чи програм
пропускається. Година й більше: запускати з `build/queue/`.

## ymfm-ref.sh: VGM проти C++ ymfm, побітово

```sh
utils/ymfm-ref.sh a.vgm b.vgz …    # OUT=<тека> для raw-файлів (типово build/ymfm/raw)
```

Клонує нашу копію ymfm (`github.com/extoor/ymfm`, на коміті, за яким іде порт audiocore
`src/fm/`) у `build/ymfm/`, збирає з нею `utils/ymfm-ref.cpp` — VGM чипів OPL, зіграний так,
як його грає audiocore: на частоті чипа, команда — коли час чипа до неї дійде, один запис у
регістр на семпл чипа, — пише семпли чипа кожного файлу (16 біт стерео) і запускає на них
тест `matches_ymfm_bit_for_bit`. `audiocore-results.sh` запускає його на своїх VGM.
