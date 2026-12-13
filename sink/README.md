**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# quasar-sink

The player's sound straight to an audio device, bit for bit: the engine (`audiocore`)
decodes natively, PCM goes out at the source's own rate and depth (no resampling, no
volume in software), DSD as it is — native DSD or DoP. Linux, ALSA `hw:` devices,
exclusive; no libasound (the device file and its ioctls), one static program.

It plays what the site's player sends over the network (`serve`: the player's "Output"
to a device, roadmap 18 in `CLAUDE.md`), a local file (`play`), and tells what a device
takes (`caps`).

```
quasar-sink serve [--listen [::]:7700] [--device hw:CARD=DAC,DEV=0]
                  [--dsd native|dop|auto] [--token-file /etc/quasar-sink/token]
                  [--mdns <name>|auto|off] [--dump <file>]
quasar-sink token --new <file>
quasar-sink send ws://<host>:7700 <file> [--token-file <file>] [--pause <s>,<s>]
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

## Over the network

`serve` is the player's worklet moved out of the browser: the page (through the browser
extension, later) sends it the worklet's messages on a WebSocket — `open`, the bytes,
`end`, `play`, `next`, `pause` … — and gets the worklet's answers: `format`, `time`,
`waiting`, `ended`, `want`, `seeked`, `tools`, `error`. The page fetches the file as it
does now (ranges, its cookies, its buffering), so seeks, gapless playback and private
sections work the same; the engine decodes here, natively.

- Messages: JSON text frames, as the worklet's (`{ "t": "open", "id": 1, "kind": "flac" }`);
  a stream's bytes are binary frames — its id first (4 bytes, little-endian), then the
  bytes. Besides the worklet's: `{ "t": "hello", "token" }` first (answered with `hello` —
  the program's version — and `engine`, or `denied` and the connection closed), and
  `{ "t": "out", "format", "rate", "dop" }` when the device is opened (the player's
  `Out:` line). An `error` may carry `busy`: the program holding the device.
- The token: `quasar-sink token --new <file>` writes 32 random bytes (hex) to a file only
  its owner reads (0600), not shown (a terminal keeps what it shows: `cat` it to see); the player is given the same token once.
- One controller at a time: a newer one takes over (the older is closed); one leaving
  stops the sound. A connection from a web page (an `Origin` other than a browser
  extension's) is refused; a program (no `Origin`) may connect.
- The device is held only while there is sound: paused, stopped or at the end it is let
  go, so other players (mpd, Roon …) may use it; a pause keeps what the device had not
  played yet and plays it first when the sound goes on. A busy device is reported with the
  program holding it ("ЦАП занят: mpd (1234)"); nothing else is stopped.
- IPv6 and IPv4: it listens on `[::]:7700`, both at once (without IPv6 on the machine —
  `0.0.0.0`). It answers multicast DNS (RFC 6762, on both) for a name of its own,
  `quasar-<host>.local` (`--mdns <name>`, `--mdns off`): A and AAAA records and the
  DNS-SD service `_quasar-sink._tcp` (port, version) — the player finds it as
  `ws://quasar-<host>.local:7700` with no address typed in. No avahi needed, and avahi may
  run beside it: the name is not the machine's. Only queries from a link the machine is on
  are answered, at most 20 a second.
- Limits: messages up to 4 MB, up to 64 MB of a stream not decoded yet, 4 streams, 4
  connections waiting for their `hello` (10 s each).
- `--dump` writes the sound to a file instead (as fast as it decodes): the check that the
  network gives what `play` does. `send` is a controller for checks: it plays a local file
  through a `serve` the way the page does (no more than 8 MB ahead, `want` for MP4, a
  pause with `--pause`).

Checked (13.12.2026): FLAC 16/44.1 and 24/96, AAC in MP4 (`moov` at the end too), MP3,
DSF, DSDIFF and DST through `serve --dump` give the same bytes as `play --dump`, with a
pause too; a wrong token and a web page's `Origin` are refused.

## Install (Linux service)

One line, as root (a Raspberry Pi with GentooPlayer, or any Linux with OpenRC or systemd):

```
curl -fsSL https://github.com/extoor/audiocore/releases/latest/download/install.sh | sh
```

(or `wget -qO- … | sh`). Options go after `sh -s --`, e.g.
`… | sh -s -- --enable --device hw:CARD=DAC,DEV=0`:

- `--enable` — start at boot, and now; without it the service is installed but not started;
- `--device <ALSA device>`, `--dsd native|dop|auto`, `--port <port>` (7700),
  `--name <mDNS name>` (`auto`: `quasar-<host>`; `off`);
- `--version <x.y.z>` — another release; `--uninstall` — remove everything it installed;
  `--dry-run` — print the plan only.

To read it first: download, read, run —
`curl -fsSLO https://github.com/extoor/audiocore/releases/latest/download/install.sh`,
then `less install.sh`, then `sh install.sh`.

What it does (printed before it does it): the program to `/usr/local/bin/quasar-sink` (the
previous one kept as `quasar-sink.prev`), the user `quasar` in the group `audio`, the
settings `/etc/conf.d/quasar-sink` (OpenRC) or `/etc/default/quasar-sink` (systemd) —
kept on upgrades, only what an option names is changed —, a pairing token
`/etc/quasar-sink/token` (0600, kept), the service under `supervise-daemon` (OpenRC, log
`/var/log/quasar-sink.log`) or systemd (the journal). Other players and their files are not
touched. The program comes only from this repository's releases, over HTTPS, and only with
the SHA-256 the release wrote into the script; the whole script is one function called on
its last line, so a download cut short runs nothing. Running again upgrades (the service
restarts if it was running).

The service runs as `quasar` with real-time priority for its audio thread (`rc_ulimit`,
`LimitRTPRIO`), listens on all addresses, IPv6 and IPv4 (port 7700), answers mDNS as `quasar-<host>.local` and opens the device only while it
plays. Its token, for the player: `cat /etc/quasar-sink/token` as root.

Releases: the tag `sink-v<version>` (the version in `sink/Cargo.toml`) — the workflow
`sink-release` builds the static programs for arm64 and amd64, writes their sums into
`install.sh` and publishes them as the latest release.

## Checks

Checked (13.12.2026): the dump of FLAC and WAV (16 and 24 bits, synthetic and real
files) equals FFmpeg's integer decode byte for byte; DSF to `DSD_U8` equals an
independent reader's bits, `DSD_U32_BE` and DoP their framing (DSD64, DSD256).
Multichannel sources are mixed to stereo for now (not bit for bit).

## Build

For a Raspberry Pi (aarch64, static, no C toolchain needed):

```
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static" \
cargo build --release -p quasar-sink --target aarch64-unknown-linux-musl
```
