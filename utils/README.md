# utils

**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

Helper scripts of the engine's checks against references.

## audiocore-results.sh: every engine format against its reference

The full check of audiocore by one command, for `audiocore/RESULTS.md`:

```sh
utils/audiocore-results.sh [<music> [<out>]]    # PARTS="decoders dsd ay chips modules midi"
```

From 30 s of `<music>` (any file FFmpeg reads; default `build/test-media/sound.mp3`) it makes
test files with FFmpeg's encoders (WAV, FLAC, MP3 MPEG-1/2/2.5 CBR and VBR, Vorbis, Opus
SILK/hybrid/CELT, AAC in MP4 and ADTS; 5.1 but for MP3) and `dsd_encode` (DSF, DSDIFF), then runs
`ffmpeg_compare` (FFmpeg, libvorbis, libopus; the ISO/IEC 14496-26 AAC streams against their
reference waveforms and FFmpeg's FATE samples, if they are in `build/test-media/iso/`,
`fate/`), `dsd_compare` (exact filter, FFmpeg, mpv), `dst_compare` (the ISO DST streams), the
AY test `matches_psg_dumps` on the reference player's register dumps of every AY file of
`$AY_DIR` (`/media/ay`) and of the reference's test files, and the `render` example against
the reference's renders (`$ZXTUNE`, zxtune123): its AY test files, VGM, TFC and E-Tracker
samples, every module of `$MOD_DIR` (`/media/trackers`), and a generated MIDI piece against
FluidSynth on the same SoundFont (`$SF2`, FluidR3_GM); the VGM also against C++ ymfm
(`ymfm-ref.sh`). Files from elsewhere join in where they
are (downloaded by hand, never in git): `build/test-media/modarchive/` (S3M, IT, XM),
`vgm-opl/` (OPL3 VGM), `midi/` (MIDI pieces). Logs go to `<out>/logs/`, the numbers
to `<out>/summary.md` (default `build/audiocore-results/<date>/`). A part without its files
or tools is skipped. An hour or more: run it from `build/queue/`.

## ymfm-ref.sh: VGM against C++ ymfm, bit for bit

```sh
utils/ymfm-ref.sh a.vgm b.vgz …    # OUT=<folder> for the raw files (default build/ymfm/raw)
```

Clones our copy of ymfm (`github.com/extoor/ymfm`, at the commit audiocore's port `src/fm/`
follows) into `build/ymfm/`, builds `utils/ymfm-ref.cpp` with it — a VGM of the OPL chips
played as audiocore plays it: at the chip's rate, a command once the chip's time reaches
it, one register write a chip sample — writes each file's chip samples (16-bit stereo) and
runs the test `matches_ymfm_bit_for_bit` on them. `audiocore-results.sh` runs it on its VGM.
