**English** | [Українська](dev.uk.md) | [Русский](dev.ru.md)

# Development

## Tests with real files

The repository has no audio; the engine's tests take your own files:

```sh
AUDIOCORE_MP3=<a.mp3>:<b.mp3> cargo test --release -p audiocore --test mp3_stream
AUDIOCORE_MODS=<a.mod>:<b.xm> cargo test --release -p audiocore --test tracker -- --nocapture
AUDIOCORE_AY=<a.pt3>:<b.pt3> cargo test --release -p audiocore --test ay -- --nocapture
```

See [audiocore's README](../audiocore/README.md) for what each checks.

## Our copies of the audio libraries

The engine's libraries come from copies under our GitHub account, not from crates.io
(the root `Cargo.toml`, `[patch.crates-io]`, each pinned to a commit; `deny.toml`
allows git sources of this account only):

| Library | Upstream | Our copy | Branch we use |
|---------|----------|----------|---------------|
| nanomp3 | github.com/robbie01/nanomp3 (a GitHub fork) | github.com/extoor/nanomp3 | `master` |
| xmrs | codeberg.org/sbechet/xmrs | github.com/extoor/xmrs | `podcast-site` |
| xmrsplayer | codeberg.org/sbechet/xmrsplayer | github.com/extoor/xmrsplayer | `podcast-site` |
| claxon (FLAC) | github.com/ruuda/claxon (a GitHub fork) | github.com/extoor/claxon | `master` (the tag `v0.4.3`) |
| ymfm (OPL) | github.com/aaronsgiles/ymfm (a GitHub fork) | github.com/extoor/ymfm | ported from `81aec25` |
| rustysynth (MIDI) | github.com/sinshu/rustysynth (a GitHub fork) | github.com/extoor/rustysynth | `main` (`8aa60af`, 1.3.8) |
| lewton (Ogg Vorbis) | github.com/RustAudio/lewton (a GitHub fork) | github.com/extoor/lewton | the tag `0.10.2` (`9e377e1`) |
| opus-pure (Opus) | github.com/stephenberry/opus-pure (a GitHub fork) | github.com/extoor/opus-pure | 0.2.6 (`06c585e`) |

ymfm is C++: not a dependency but ported to Rust in `audiocore/src/fm/` (its notice in
`mod.rs`); the copy keeps the source the port follows. A newer ymfm is brought in by
hand, the change between the two commits, then the bit-for-bit test
(`AUDIOCORE_VGM_REF`, audiocore's README).

xmrs and xmrsplayer live on Codeberg, which GitHub can't fork from: their copies are
plain repositories holding the upstream history. `podcast-site` in both is upstream's
`main` plus our commits: in xmrsplayer xmrs by version, not by the sibling path `../xmrs`,
which a git dependency doesn't have (crates.io releases get the same change when
published), and a held XM note that faded out on its envelope's last point; in xmrs `B00`
with `D63` on one row and ModPlug Tracker's and ChibiTracker's IT levels (13.12.2026,
found by the full run, audiocore's RESULTS), and loading that takes less memory (IT patterns cut
to their used channels, the import grid only for the patterns an order names and the
channels with data: a 4.5 MB IT took 270 MB, now 76; a 40 KB S3M 39.5 MB, now 15.7). Offering them upstream is still to do.

To sync a library when needed (here xmrsplayer, xmrs the same way; the others without the
rebase, their branch is upstream's own):

```sh
git clone https://github.com/extoor/xmrsplayer && cd xmrsplayer
git remote add upstream https://codeberg.org/sbechet/xmrsplayer
git fetch upstream
git push origin upstream/main:main
git switch podcast-site && git rebase upstream/main && git push --force-with-lease
git rev-parse HEAD
```

For nanomp3, claxon, rustysynth, lewton and opus-pure, `gh repo sync extoor/<name>` does the same. A new library of the
engine is copied the same way first, and used from the copy, never straight from crates.io. Then put the new commit into
`rev` in the root `Cargo.toml`, run `cargo update -p xmrsplayer` (`-p nanomp3`,
`-p xmrs`), and check as for any update: tests, `cargo deny check`, `cargo audit`, the
engine on the site.
