**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# quasar-sink

The player's sound straight to an audio device, bit for bit: the engine (`audiocore`)
decodes natively, PCM goes out at the source's own rate and depth (no resampling, no
volume in software), DSD as it is — native DSD or DoP. Always exclusive, one program
without anything to install around it:

- Linux — ALSA `hw:` devices, no libasound (the device file and its ioctls), static; native
  DSD where the driver has it (USB DACs with XMOS, Amanero …), else DoP;
- macOS — CoreAudio in hog mode, the device's physical format set to the track; DSD as DoP
  (CoreAudio has no native DSD); an output with float formats only (the built-in speakers)
  gets 32-bit float — our 16- and 24-bit samples exactly, but no DoP there (0.8.1);
- Windows — WASAPI exclusive (PCM bit for bit, DSD as DoP) and ASIO drivers of DAC makers
  (native DSD where the driver has it; the Windows program is GPLv3, see below).

It plays what the site's player sends over the network (`serve`: the player's "Output"
to a device, roadmap 18 in `CLAUDE.md`), a local file (`play`), lists the devices
(`devices`) and tells what one takes (`caps`).

```
quasar-sink serve [--listen [::]:7700] [--device auto]
                  [--dsd native|dop|pcm|auto] [--token-file /etc/quasar-sink/token]
                  [--mdns <name>|auto|off] [--alias <name>] [--resample best|high|fast|never]
                  [--dump <file> [--realtime] [--dump-rate <Hz>]]
quasar-sink token --new [<file>]
quasar-sink pair [--token-file <file>] [--port <port>]                    (one more player: 10 minutes)
quasar-sink reset --yes [--token-file <file>] [--port <port>]             (forget everybody)
quasar-sink send ws://<host>:7700 <file> [--token-file <file>] [--pause <s>,<s>] [--output <output>]
quasar-sink service start [serve's keys] | stop | restart | status        (macOS)
quasar-sink devices
quasar-sink caps [[--device] hw:CARD=DAC,DEV=0]
quasar-sink play <file> [--device auto] [--dsd native|dop|pcm|auto]
                        [--resample best|high|fast|never]
                        [--dump <file>] [--dump-rate <Hz>] [--format <format>]
```

- `--device auto` (the default): a USB output — the system's default one if it is USB, else the first —, else
  the system's default (Linux: `hw:0,0`); looked up anew at each opening, so a DAC switched on or
  plugged in later is taken without a restart. Several USB DACs, or a DAC on I2S — name it.
- Plugged in and out while music plays (0.19.0): with `auto` the sound moves to a USB DAC as soon
  as it is plugged in, from its place; a DAC pulled out — also one picked by hand — and the sound
  goes on where the system plays (another USB output, else its default one; DSD there as PCM, never DoP),
  and back once the DAC is there again. The system tells of its outputs itself (CoreAudio's and
  Windows's notifications, inotify on `/dev/snd`): nothing is asked by a timer. An ASIO driver does not
  say that its DAC is gone: the player pauses with the driver's error.
- `devices` lists the outputs and what `--device` takes to name each (USB ones marked).
  Linux: `hw:CARD=<id>,DEV=<n>`; macOS: the device's UID, `default` or a part of its name;
  Windows: the endpoint's id, `default`, a part of its name, or `asio:<driver>` for an ASIO
  driver.
- `caps` (the device bare or after `--device`, as `devices` prints it) opens the device for a moment (nothing plays): its formats, channels, and which
  of the common rates it takes for each format. A busy device is told, not taken.
- `play`: FLAC, WAV, MP3, Ogg Vorbis and Opus, AAC (ADTS, LOAS, MP4), DSF, DSDIFF and DST.
  PCM — the widest of `S32_LE`, `S24_LE`, `S24_3LE`, `S16_LE` the device takes at the
  file's rate (never narrower than the source). A rate it does not take (0.18.0; a
  Bluetooth speaker takes 44.1 kHz alone, and DAB+ radio is 48) is resampled to the
  nearest it takes — the next higher of 44.1, 48, 88.2, 96, 176.4, 192 kHz first, else the
  next lower —, in the widest integers it takes: not bit for bit, and the log, `out`
  (`from`, `resample`), the icon's menu and the player say so. The resampler is the
  engine's (`audiocore::resample`: windowed sinc at the exact phases of the ratio, taps
  and sums in f64, linear phase, the same length and place in time as the stream; to 16
  and 24 bits with TPDF dither of one LSB, none at 32). `--resample` picks its quality:
  `best` (the default: 170 dB, flat to 95% of the lower Nyquist frequency — 20.9 kHz at
  44.1; against soxr's very high quality with the same band, a DAB+ station from 48 to
  44.1 kHz differs by 134 dB), `high` (120 dB, 90%), `fast` (90 dB, 80%), or `never`: a
  rate the device does not take is an error, bit for bit only. Cost, one x86 core: best
  0.11–0.20%, high 0.06–0.10%, fast 0.04–0.06% (`examples/resample_speed.rs`); a Pi 4
  takes several times more, still a few percent. DSD — native first (`DSD_U32_BE`, `_U32_LE`, `_U16_BE`, `_U16_LE`, `_U8`
  at the DSD rate / 8 / bytes), then DoP (DSD rate / 16 in `S32_LE`, `S24_LE`,
  `S24_3LE`), then PCM: the engine's own filters (the player's in the browser: 120 dB, flat
  to 40 kHz) to 88.2 kHz (96 for the 48 kHz family; 44.1 or 48 if the device takes no
  more), 24 bits in `S32_LE`, `S24_LE` or `S24_3LE` — not bit for bit, but DSD always
  plays. `--dsd-rate 88.2|176.4|352.8|705.6|1411.2|max` (0.8.0): that rate instead (the 48
  kHz family's DSD at the same multiple, 96 … 1536; `max` — the highest the device takes; a
  rate it does not take — the next below): the same sound, made at that rate by half-band
  doublings (the band to 40 kHz flat, nothing from 48.2 kHz on, 120 dB), so the DAC's own
  filters need not raise it. `--dsd-filter <filter>` (0.11.0): how the top of the band rolls off, three
  choices in words with `-` between (`wide-soft-minimum`; what is not named — the first):
  `sharp` (as said: flat to 40 kHz, nothing from 48.2; with linear phase it rings at
  44.1 kHz for ±0.3 ms) or `soft` (a slow roll-off: flat to 22.05 kHz, nothing from 66.15,
  ringing three times shorter; what lies between 44.1 and 66.15 kHz folds above 22.05; at
  44.1/48 kHz there is no room for it: sharp there); `linear` or `minimum` (the same
  magnitude with minimum phase: no ringing before a sound, all of it after; the phase turns
  near the top of the band); `normal` or `wide` (at 176.4 kHz and up, from DSD128, the steep
  part an octave up: DSD256 and faster flat to 80 kHz, nothing from 96.4 — soft: 44.1 and
  132.3; DSD128 flat to 50 kHz, nothing from 60 — soft: 35 and 75; DSD64's noise rises from
  25–30 kHz: normal there). All 120 dB where they stop; `out` says the one at work. Cost, %
  of an x86 core: DSD512 to 88.2 kHz — sharp 14.2, soft 13.9, minimum 15.4; to 352.8 kHz
  wide — 18.1, wide minimum 20.1; DSD128 to 352.8 kHz — 5.3, wide 8.4. `--dsd native|dop|pcm|auto` (`off` = `pcm`): `native` and `dop` that way only, PCM
  for a rate the device does not take so; `auto` (the default) — native, else DoP, else
  PCM. A DAC that takes the PCM rate DoP needs but does not decode DoP plays it as loud
  noise: nothing tells, so choose DoP only for a DAC known to take it.
- `--version` prints the version.
- `--dump` writes what would go to the device into a file (the device is not opened):
  the check that the output is bit for bit. `--dump-rate <Hz>`: as if the device took that
  rate alone (a check of resampling).

## Over the network

`serve` is the player's worklet moved out of the browser: the page (through the browser
extension, below) sends it the worklet's messages on a WebSocket — `open`, the bytes,
`end`, `play`, `next`, `pause` … — and gets the worklet's answers: `format`, `time`,
`waiting`, `ended`, `want`, `seeked`, `tools`, `error`. The page paces the download as it
does now (its ranges, its buffering), so seeks and gapless playback work the same; the
engine decodes here, natively. The bytes either come from the page or are downloaded here
(`fetch`, below): then a track goes from the site to this device once, not through the
computer, and a closed section's file by a link the site signs for the visitor.

- Messages: JSON text frames, as the worklet's (`{ "t": "open", "id": 1, "kind": "flac" }`);
  a stream's bytes are binary frames — its id first (4 bytes, little-endian), then the
  bytes. Besides the worklet's: `{ "t": "hello", "token" }` first (answered with `hello` —
  the program's version — and `engine`, or `denied` and the connection closed), and
  `{ "t": "out", "format", "rate", "dop" }` when the device is opened (the player's
  `Out:` line; `output`, 0.19.0: its name). An `error` may carry `busy`: the program holding the device.
  0.19.0: `{ "t": "notice", "message" }` — something to know, the sound goes on; `{ "t": "taken" }` — another
  controller plays here now, the connection ends: not to be taken back until the listener plays again.
- Outputs (quasar-sink 0.6.0; `hello` says `outputs: true`): `{ "t": "outputs" }` answers
  `{ "t": "outputs", "list": [{ "id", "name", "usb", "default", "dsd" }], "auto", "chosen" }`
  — the device's outputs (`id`: what `--device` takes; `dsd`, 0.7.0: the DSD modes it can
  do — `native` if it takes a DSD format, `dop` if 24 bits at 176.4 kHz, `pcm` always;
  `pcm`, 0.8.0: the multiples of 88.2 kHz it takes in 24 bits, for DSD made PCM;
  asked of a free output, remembered while it plays, absent if never asked), the one `auto`
  would take now, the one picked; `{ "t": "outputs", "token" }` instead of `hello` answers the same and closes,
  without taking the device over (the extension asks so for the player's Output page while
  another page may be playing). `{ "t": "output", "id" }` plays on that output from now on
  (`null`: on `--device`), answered `{ "t": "output", "id", "ok" }`; only an `id` of the list
  is taken (`ok: false` — none, as started): no path a controller makes up is opened. What
  plays goes on there: the old device let go as a pause lets it. A new controller starts on
  `--device` again (the player says its output first thing). The device is looked up when it
  is opened, not at each write (listing the outputs costs: 50 times a second it was).
- DSD (0.7.0): `{ "t": "dsd", "mode", "rate" }` — `native`, `dop`, `pcm`, `auto` from now on
  (`null`: as `--dsd`), and (0.8.0) DSD made PCM at 88.2 kHz times `rate` (1, 2, 4, 8, 16;
  0: the most the device takes; `null`: as `--dsd-rate`) by the `filter` (0.11.0: words as
  `--dsd-filter`'s, a choice not named as `--dsd-filter`; `null`: as `--dsd-filter`), answered `{ "t": "dsd", "mode", "rate",
  "filter", "ok" }`; a DSD track playing goes on that way
  (the device let go and opened again). A new controller starts on `--dsd` again. DSD made
  PCM says its rate in `out` (`dsd`: bits a second a channel) and its filter (`filter`).
- Resampling (0.18.0): `{ "t": "resample", "mode" }` — `best`, `high`, `fast` or `never`
  from now on (`null`: as `--resample`), answered `{ "t": "resample", "mode", "ok" }`;
  what plays resampled goes on the new way (the device let go and opened again). PCM
  resampled says the stream's rate in `out` (`from`) and the quality (`resample`); not
  resampled — both `null`.
- Downloads: `hello` may say `site` (the page's origin; the extension's frame says it, not
  the page) — then the answer says `"fetch": true`, and `{ "t": "fetch", "id", "url",
  "from", "to", "pace" }` has this program fetch those bytes of the stream's file itself (one
  request a stream at a time, at most 32 MB, a thread each; HTTPS through rustls with ring
  and the roots of webpki-roots; a connection kept for the next ranges; `pace` — bytes a
  second at most, which the player sends once enough is ahead, so that DSD512's 45 Mbit/s
  doesn't hold up the visitor's own requests to the site; with less than 10 s ahead it is not
  kept and the bytes come as fast as they can (0.22.1: a player that reckoned it by a track's
  silent beginning stopped the sound); the next piece's request, as long
  as this one, is sent while this one's body comes, so that a server slow to answer costs
  its wait once), answered with `{
  "t": "got", "id", "status", "size", "n", "error", "cancelled" }`. Only that site's
  addresses: HTTPS on its origin (plain HTTP to this machine only), redirects only to HTTPS
  (Audius's storage); `jump` cancels a fetch under way. The player hands a closed
  section's file a signed link (`/sig/<session>.<until>.<signature>/lib/…`, a quarter of an
  hour, asked anew before; the site checks it at each request — the section still the
  visitor's, the limits, its file log — and it dies with the visitor's session), any other
  file of the site its own address; the page still fetches a track's first request (its
  tags, its picture) and the small parts it reads.
- The sound back for the player's analyzer and MilkDrop (the page has none of its own when
  a device plays): `hello` answers `"vis": true`, `{ "t": "vis", "on": true }` asks for it
  (the player — only while its analyzer or plugin shows). What the device got comes back in
  binary frames, little-endian: `1` (the kind), `2` (channels), two zero bytes, the
  stream's id (u32), its rate (u32), the frame's sample rate (u32), the stream frame its
  first sample is at (u64), then 16-bit samples, left and right. At most 48 kHz: higher PCM
  is converted to 44.1 or 48 kHz by the engine's converter; DSD as it is goes straight to
  44.1 or 48 kHz by filters made for a view (`src/dsdview.rs`, 0.10.1: a CIC filter of
  order 4 on the bits, then two half-band filters; the spectra as with the engine's 120 dB
  filters but 0.6 dB less at 20 kHz, folded noise below −115 dB; DSD512 — 2.8% of a core of
  the development server instead of 14, DSD64 — 0.8 instead of 3.8); in a thread of its own at the ordinary priority (the audio thread
  only hands it copies, dropped when it lags). The page plays the frames silently into its
  analysers at the moment they are heard: `time` says where the hearing is, the device's
  buffer ahead of it.
- The token: `quasar-sink token --new <file>` writes 32 random bytes (hex) to a file only
  its owner reads (0600), not shown (a terminal keeps what it shows: `cat` it to see); the player is given the same token once.
- One controller at a time, the one that started to play last (0.20.0; before — the one that
  connected last): others may be connected beside it (up to 4), what they say is kept (up to
  8 MB) and done when they play — a `play` not on a pause; then the older one is told `taken`
  and closed. A page opened or a track on a pause stops nobody; the one that plays leaving
  stops the sound. A connection from a web page (an `Origin` other than a browser
  extension's) is refused (but for a page on this very computer, 0.13.0 — below); a program
  (no `Origin`) may connect.
- What plays, for the players that do not play it (0.22.0): `{ "t": "watch", "token", "me" }` instead of `hello` (a guest's
  phone too, by its key; a site's page by its own token; `to` as in `hello`) takes nothing over and answers `{ "t": "watch",
  "version" }`, then `{ "t": "state", "state", "track", "at", "title", "artist", "album", "date", "format", "file", "cover",
  "item", "index", "count", "length", "live", "seek", "next", "prev", "sound", "out", "ahead", "mine" }` at once, at each change and every 5 s while it plays (`state`: `playing`, `paused`, `waiting`, `null` — nothing
  plays; in between the place goes by the clock): all a player shows of a track of its own, so that this one looks the same there — `item` is
  its number at the site, `sound` — what was decoded (`kind`, `rate`, `bits`, `kbps`), `out` — the last `out`; `mine` — the `hello` had the
  same `me`. `{ "t": "remote", "do": "pause" | "resume" | "seek" | "next" | "prev" | "stop", "at", "track" }` handles it: a pause
  and a stop are done here at once, the rest is handed to the player that plays, `{ "t": "remote", "do", "at" }`: the queue, the
  links and the way to a place in a file are its own. An order for another `track` than the one that plays is dropped. The
  player says what a stream is, `{ "t": "about", "id", "title" … "count", "length", "at", "live", "seek", "next", "prev" }`
  (without `id`: paused with no stream open), if `hello` answered `"remote": true`; one that does not (an older one) is
  paused, let go on and stopped here, with no name of its track. A stop is `{ "t": "taken", "why": "stop" }` to it. Up to 16
  look at once; one silent for 75 s is let go. `src/watch.rs`.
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
- A common name too: `quasar-sink.local`, if no other device has it (three probes, as RFC
  6762 §8 says; taken — `quasar-sink-2.local` and on to `-9`; two starting at once settle it
  by their addresses; another device answering for it later — the next one). A browser
  can't browse DNS-SD, but it resolves these: the extension's "Find in the network" tries
  them. `{ "t": "who" }` instead of `hello` (no token) answers the device's own name and
  version and closes: the extension keeps that name, the common one may pass to another
  device after a restart. `{ "t": "token" }` instead of `hello` (0.12.1) answers the token
  (`{ "t": "token", "token", "name" }`) only to our extension (and, 0.14.0, to a program
  without an `Origin`: quasar-sink of another computer, below) — the `Origin`
  `chrome-extension://<its ID>`, which a web page can't send (a page other than one on
  this very computer, below, is refused at the handshake anyway) — from an address of the local network (loopback, private, link-local;
  never a public one: a port forwarded to the device gives nothing), else `denied`; each
  answer is in the log (`denied` says why: `off`, `origin`, `network`, `paired`, `late`). Only to
  pair (0.12.2): within an hour of the service's start and once — given once, or used by
  a browser that has it (back after a restart), and pairing is closed: a
  program in the local network claiming that `Origin` (it can) gets nothing then. Opened again
  for 10 minutes, for one more player (0.20.0), only by someone who is in already:
  `{ "t": "pair", "token" }` instead of `hello` (the app, the extension's “Let one in”;
  answered `{ "t": "pair", "seconds" }`; never by a site's page), `quasar-sink pair` on the
  device, the icon's menu, the service's page; those who have the token go on playing
  meanwhile and don't close it.
  The owner's other browsers get the device from the extension's sync, not from the
  device. `--no-auto-token` turns it off (a shared or guest network; on the Pi —
  `QS_OPTIONS="--no-auto-token"` in the service's settings).
- A page of a site on this very computer, without the extension (0.13.0; since 0.16.0 —
  only of a site the visitor allowed): a connection from the computer itself (loopback) with
  a page's `Origin` — a site on HTTPS, or `http://localhost`, `127.0.0.1`, `[::1]` for one in
  development — passes the handshake. Such a page asks `token`; it gets one only if its site
  is allowed, and then its site's own token (not the device's; `sites.json` beside the token,
  0600), else `{ "t": "denied", "why": "site" }` — no pairing window for pages. It keeps the
  token in the site's `localStorage` and says `hello` with it; a page's token works only for
  pages of its site (the `Origin` the browser sends, which a page can't choose), what the
  device downloads by itself comes only from that origin, `who` is not answered to it.
  `ws://127.0.0.1` is no mixed content for an HTTPS page; Chrome asks the visitor once
  whether the site may reach apps on this computer.
- The service's page, `http://127.0.0.1:7700/` (0.16.0, `page.rs`; the icon's menu “Sites
  and devices…”), for this computer only: the sites allowed (each can be removed — its token
  stops working), the devices in the network (find, forget, 0.20.0: let
  one more player in there), pairing the extension for 10 minutes. A site's “connect” (the strip at the top of its pages) leads to
  `/allow/<the page's address, percent-encoded>`: “allow” or “deny”, then back to that page.
  Plain HTML forms, no script; only by its own name (`Host`: another name pointed at
  127.0.0.1 — 421), every change a POST from the page itself (its `Origin`, `Sec-Fetch-Site`
  same-origin) with this run's number from its forms; no framing, nothing cached.
- A short name for the player (0.18.3, `alias.rs`): `--alias Pi` (on the Pi — `install.sh
  --alias`, `QS_ALIAS` in the service's settings), or set on the service's page ("Name in the
  player"; kept in `alias` beside the token, over the key; emptied — the key's again). Up to
  24 characters, none of `<>"&\` and no control ones. It goes in `who`, `token` and `hello`
  (`"alias"`); the player shows it instead of the mDNS name ("Out: Pi 96 kHz bit-perfect"),
  the devices in the network carry theirs too. The mDNS name stays the device's address and id.
  Changed by itself (0.18.4): the `alias` file is read again when it changes (another copy of
  the service, by hand), `outputs` says the alias too, and the devices in the network are
  asked again — on `outputs` through this service, and `who` of all of them (at most every
  10 s, in the background) when the service's page or a player lists them; the player asks
  `outputs` again every 15 s while its Output page is seen. The log says the name at the start
  (`имя в плеере: Pi (id …)`).
- On to a device in the network (0.14.0, `relay.rs`): such a page can't open
  `ws://` into the network (mixed content), so quasar-sink here carries it there. Found on the
  service's page (0.16.0; before — from the player): it asks the common names
  `quasar-sink[-2..-4].local` (the system's resolver, else one mDNS question of its own) and
  the devices kept, `who` each, and takes the token of a new one while it pairs (`token`
  without an `Origin`: a program — another quasar-sink — may ask, under the
  same pairing, above); the devices are kept in `devices.json` beside the token
  (0600; their addresses and tokens never reach the page, it sees ids — the devices' own
  names). A page with its site's token may ask `{ "t": "devices" }` (the list); `find` and
  `forget` — the extension's or a program's token only. `outputs`, `pair` (0.20.0) and `hello` with `to: <id>`
  go there with that device's token and the page's site, and the connection is carried both
  ways as it is until either side goes; addresses only of the local network.
- Limits: messages up to 4 MB, up to 64 MB of a stream not decoded yet, 4 streams,
  connections waiting for their `hello` (10 s each) — 4 from one address, 32 in all (0.16.0;
  before — 4 in all, which one host of the network could hold).
- `--dump` writes the sound to a file instead (as fast as it decodes): the check that the
  network gives what `play` does; with `--realtime` at a device's pace, half a second
  ahead (a check of what goes by the clock: the position, the analyzer's sound); with
  `--dump-rate` as a device that takes that rate alone. `send` is a controller for checks: it plays a local file
  through a `serve` the way the page does (no more than 8 MB ahead, `want` for MP4, a
  pause with `--pause`).

Checked (13.12.2026): FLAC 16/44.1 and 24/96, AAC in MP4 (`moov` at the end too), MP3,
DSF, DSDIFF and DST through `serve --dump` give the same bytes as `play --dump`, with a
pause too; a wrong token and a web page's `Origin` are refused. A page on this computer
(17.12.2026, headless Chromium, `serve --dump`): FLAC 24/96 the same bytes as `play --dump`, the
device downloading by itself; a second browser after pairing — `paired`. Resampling
(20.12.2026, 0.18.0): a DAB+ station (48 kHz) through `serve --dump --dump-rate 44100`
gives the same bytes as `play --dump --dump-rate 44100`, the end of the track included; a
page → the service: the player says `48→44.1 kHz, not bit-perfect`; `never` refuses
with a message.

## Players by their own keys

Since 0.21.0 a phone (the Quasar Player app) is known by a key of its own instead of the shared
token, over TLS 1.3 on the same port. The service has a key too (P-256, `device.key` in its state
folder, made at the first start); its certificate is only a cover for it, and the phone takes no
other key in its place. The exchange itself is in `link/` (the crate `quasar-link`), one code for
both ends. Browsers go on with the token.

- At each connection the phone proves its key: `{ "t": "player", "key", "name" }` → `{ "t":
  "number", "number" }` → `{ "t": "sign", "sign" }` → `{ "t": "player", "role" }`, and goes on as after
  a `hello` with the token. What is signed: the device's key, the phone's and that number.
- The first phone becomes the **owner's** by a melody: `{ "t": "claim", "key", "name", "tune" }` — the
  service plays a melody (`kalimba`, `musicbox`, `vibraphone`; another name: the first) with a one-time
  code through its DAC, the phone hears it, and both prove they know the code (SPAKE2 over both
  keys): whoever is in the network and not in the room has one guess at 18 bits, and learns
  nothing to search at home. One melody at a time, ten an hour, not over music, about −14 LUFS.
  Or by the token it already has: `adopt`.
- The owner's phones: `invite` (`role`: `guest` or `owner`; a secret for one phone, ten minutes; the
  QR code says the device's name, its key and the secret → `join`), `players`, `remove` (the
  player's connection ends at once), `recovery` (a secret kept outside the phone → `recover`: a new
  owner, the owner's phones before are out, the guests stay; only its hash is kept here),
  `reset`. A guest's phone plays; the device downloads for it by itself only from the owner's
  site.
- With an owner the token is no longer given by itself after a start; the owner opens it for a
  browser (`pair`).
- A reset forgets the owner, the guests, the token and the sites allowed, and makes a new key,
  signed for by the old one (`moves` in `who`: a phone that knew the device tells a reset from a
  stranger); how it sounds stays. From the owner's phone, on the service's page, by
  `quasar-sink reset --yes` on the device — or, on Linux, by switching the machine off and on five
  times in a row, each time for less than a minute: from the second time on it answers by as
  many notes.
- The state folder — beside the token, for a system service `/var/lib/quasar-sink` (0700, made by
  install.sh; `--state` names another): `device.key`, `players.json`, `moved.json`, `starts`, after
  a reset `token` (instead of the one in `/etc/quasar-sink`). Without a folder to write to, the keys
  are off and the token works as before (the log says so).

## Browser extension

`sink/extension/` — the extension that lets a site's player play on these devices (Chrome,
Edge 116+; for the owner for now: not in a store, loaded unpacked — `chrome://extensions`,
developer mode, "Load unpacked", this folder, or the folder `quasar-sink-extension` of the zip
in its release `extension-v<version>`; an update: unpack over it and press ↻). A page on HTTPS may not open `ws://` into
the local network (mixed content); the extension's own frame may.

- Its icon — a white speaker sending sound on DOS blue, the waves in the player
  analyzer's colors — is drawn by `icon.py` (pixel art on a 32 × 32 grid → `icons/`; CI
  checks the PNGs are up to date: change the script, then run it).
- Its window (the toolbar button): the devices — "Find in the network" (the common names
  above; with no device yet at once: a device found fills in its own address), a name (what
  the player shows: `‹ Pi ›`), the address (`ws://quasar-<host>.local:7700`, or an IP), the token (a device
  found gives it by itself, extension 0.6.0 and quasar-sink 0.12.1, once since 0.12.2 — a device in the
  network then comes to the other browsers of the same account by Chrome's sync with its token
  (extension 0.6.1; never this computer's own device: each computer has its own); a refused token is taken
  again at the check, while pairing is open; else `cat /etc/quasar-sink/token` on the device; this computer's quasar-sink is added by itself, see
  "On a computer") — with a check (`outputs` with the token, as the
  player's Output page asks: it takes the device over from no one; the version and the
  output, or why not; extension 0.5.4); and the sites: "Allow on <site>" for the tab's site asks the
  browser's permission for it and registers the content script there (HTTPS sites, and
  `http://localhost` for development). The browser may drop such a registration when the
  extension is reloaded or updated (the site still listed, its pages getting nothing), so
  the extension registers it again at each start (`background.js`) and when its window
  opens (`sites.js`, extension 0.3.1).
- On an allowed site the content script marks the page (`data-quasar-sink` on `<html>`) and
  answers its window messages `{ quasarSink: … }` of its own origin: `devices` — the names
  only (and `local`: the device is this computer, its address 127.0.0.1, localhost or ::1;
  extension 0.4.0), never an address or a token; `connect` — a hidden frame of the extension
  (`bridge.html`, at a per-session address: `use_dynamic_url`) hands the page a
  `MessagePort` and its other end to the extension's service worker (`link.js`), which opens
  the WebSocket and says the token (since 0.3.4: a `ws://` connection made in a frame of the
  tab counts as the page's mixed content, and Chrome called the HTTPS page "not secure"; the
  worker belongs to no tab); `close`. The port carries the worklet's protocol both ways (the
  page's `{ t: "data", id, buf }` as binary frames of at most a MB); the worker tells the
  device the page's site (`site` in `hello`: downloads only from there), adds `gone` when
  the connection ends, passes the device's binary frames (the analyzer's sound, `vis`) as
  `{ t: "vis", buf }`, keeps itself alive through a pause with a word the device ignores
  (`keep`, every 20 s) and ends the connection when the page's port closes. `connect` with
  `look` (0.8.0): `watch` instead of `hello` — what plays there, and orders for it;
  `peek` (0.4.0): the worker says `outputs` with the token instead of `hello` — the device's
  outputs, the connection closed, nobody playing there disturbed. Only pages of
  the allowed sites are served; at most 4 connections a page.
- The player (textplayer 0.25.0 of the site; 0.26.0 hands the links, `fetch`; 0.40.0 each device's outputs, and the browser's own left out while a device on this computer lists them) lists the devices under Options → Output; what
  it does with them — its README, "Output and casting".
- Kept in `chrome.storage.local` of the extension: the devices (with their tokens), their
  names, the sites.

Checked (13.12.2026, headless Chromium with the extension, the player's test page and
`serve --dump`): FLAC 24/96, DSD64 and MP3 one after another give the same bytes as `play
--dump` (the change from FLAC to DSD gapless), a seek too; a PT3 between them played in the
browser, the next file went back to the device. With `fetch` (13.12.2026, quasar-sink 0.4.0,
textplayer 0.26.0): the same bytes, the page fetching only each file's first 512 KB (and
the DSD tag's 10 bytes; after a seek only the file's head), the device the rest; the
site's signed links checked against the site application (a link without a cookie — the
file; another file or signature, the session ended — 403; logged as the user's, with the
device's agent). With `vis` (13.12.2026, quasar-sink 0.4.0, textplayer 0.26.0, `serve --dump
--realtime`): the analyzer on the page moves with FLAC 24/96 and DSD64 played by the device,
settles on a pause and goes on after it and after a seek; the frames come about 0.45 s
before they are heard and are started on time; the device's output stays bit for bit.

## On a computer: macOS and Windows

The site's player in the browser, the DAC on this computer's USB: `quasar-sink serve` runs
here and listens only to this computer (`127.0.0.1:7700`; no mDNS); the browser extension
talks to it as to a Raspberry Pi — the device's address is `ws://127.0.0.1:7700`. The
player then shows it under "Output" and plays bit for bit to the DAC.

On macOS with Homebrew — the cask from our tap (upgrades with `brew update && brew upgrade`: without `brew update` a stale copy of the tap says there is nothing to upgrade):

```
brew install extoor/tap/quasar-sink
quasar-sink devices                          # the outputs, USB ones marked
quasar-sink service start                    # the service: at login, restarted; a token is made
```

The USB DAC is found by itself (`--device auto`), also when it is plugged in after the
start; another output — `service start --device <device>`. `service start` installs `tray` — `serve` with an icon in the menu bar (0.15.0; with the keys given) — as the user's launchd agent
(`~/Library/LaunchAgents/io.github.extoor.quasar-sink.plist`, log
`~/Library/Logs/quasar-sink.log`); `service stop` removes it, `status` tells, `restart`
restarts it (the cask does it after an upgrade; an agent of `serve` from before 0.15.0
becomes one of `tray` then, its keys kept; and since 0.15.1 `serve` started by this agent is
the icon anyway). The icon's menu, as on Windows: the version,
what the service does (the DAC free, playing on it and how, an error), "Pair the browser extension
(10 minutes)", the log (in Console), "Start at macOS login" (off — the agent's file is kept
aside as `….plist.off`) and "Quit" (until the next login). In the user's language
(Ukrainian, Russian, else English); one per user; without a screen (an SSH session) the
service runs without it. Before `brew uninstall` — `service stop`.
The cask takes the quarantine off itself. Its repository: github.com/extoor/homebrew-tap,
written by each release.

The extension (0.5.0 and later) then finds this service by itself, token and all: the cask
also puts quasar-sink's native messaging host in place (`quasar-sink browser install`; the service also does it when it starts, for
Chrome, Chromium, Edge and Brave of this user; `brew uninstall --zap` takes it away). The browser
starts `quasar-sink` for our extension alone (the host's manifest names its ID; no web page
can reach it), and it answers with the address and the token; the extension adds the device
"this computer" when it starts and when its window opens, and renews the token after
`token --new`. Nothing else to type.

On Windows — the installer from the latest release (0.12.0 and later), for the user who runs
it, no administrator: `QuasarSink-Setup-<version>.exe` or, for those who prefer it,
`QuasarSink-<version>.msi` — the same. It puts the program in
`%LOCALAPPDATA%\Programs\Quasar Sink` and starts it: an icon by the clock (its tip and menu
say what it does — the DAC free, playing on it and how, an error; the menu opens the log and
the extension's folder, opens pairing again for 10 minutes (“Pair the browser extension”, 0.13.0), starts it at sign-in or not, quits), at each sign-in too; adds a
Start menu shortcut, the browser's way to it (Chrome, Edge, Chromium, Brave), and an
uninstaller in Settings → Apps. Not signed: Windows SmartScreen asks once ("More info" →
"Run anyway"). The extension is not in the stores yet: it comes as a folder beside the
program, and the installer ends by showing how to add it (developer mode → "Load unpacked"
→ that folder; once; after an update press ↻ on the extension). Silent, to install or
update (the icon closed first, started again after): `QuasarSink-Setup-<version>.exe /S`
(`/D=<folder>` elsewhere) or `msiexec /i QuasarSink-<version>.msi /qn`; to remove:
`"%LOCALAPPDATA%\Programs\Quasar Sink\uninstall.exe" /S` or `msiexec /x … /qn`. The
token and the log (`%LOCALAPPDATA%\quasar-sink`) stay. The icon is the service with an icon:
`quasar-sink tray` started by `quasar-sink-tray.exe` without a console (that one with
`--quit` closes it); the installers are built by `sink/deploy/windows/build.sh` (NSIS,
wixl).

By hand (macOS, or Windows without the installer):

1. Download from the latest release: `quasar-sink-darwin-arm64.tar.gz` (Apple silicon) or
   `-darwin-amd64.tar.gz` (Intel), `quasar-sink-windows-amd64.zip`; unpack.
2. `quasar-sink devices` — the DAC and its `--device`; `quasar-sink caps <device>` — what it
   takes.
3. `quasar-sink token --new` — the pairing token, in the user's own folder
   (`~/Library/Application Support/quasar-sink/token`,
   `%LOCALAPPDATA%\quasar-sink\token`).
4. `quasar-sink serve` — keep it running (in a terminal; on macOS — `quasar-sink service
   start`); the USB DAC is found by itself, another output — `--device <device>`.
5. `quasar-sink browser install` — the extension finds the service itself (see above;
   `browser remove` takes it away). Or by hand in the extension: a device named e.g. `Mac:
   <DAC>`, the address `ws://127.0.0.1:7700`, the token from step 3.

On a Linux desktop the same: `quasar-sink browser install`; the host gives the token of
`~/.config/quasar-sink/token` (a service run by the user: `serve --token-file` with it), else
of `/etc/quasar-sink/token` if the user may read it.

macOS: the programs are signed with the project's own certificate (0.18.4), not by an Apple
developer: macOS knows them as the same program in every version, so the Local Network
permission (asked once: the service goes to the devices in the network) stays across upgrades.
Downloaded by a browser, the system puts them in quarantine — once:
`xattr -d com.apple.quarantine quasar-sink`; by `curl` — nothing to do. The device is taken
in hog mode while it plays (other programs hear nothing then) and let go on a pause, at the
rate it played at (0.19.0: its former one, set again at each pause, was one change of rate too many — a
DAC stopped running on it until it was plugged in anew). A DAC that does not start is said in the player, and
the sound goes on on the system's output. The Mac's own outputs (built-in speakers and headphones,
Bluetooth, AirPlay, virtual devices) are opened shared instead (0.15.2): held alone they
silenced the Mac's other sounds and alerts, and gain nothing from it. The volume stays where it was: set it to the full on the DAC's
own control or in Audio MIDI Setup — CoreAudio's volume scales the samples.

Windows: WASAPI exclusive needs "Allow applications to take exclusive control of this device"
(the device's properties, Advanced; on by default); native DSD only through an ASIO driver
from the DAC's maker (`quasar-sink devices` lists them as `ASIO: <driver>`; `--device
asio:<driver>`) — the program tries native DSD there, else DoP; WASAPI devices — DoP.

### Linux with a desktop

On a Linux computer with a desktop (KDE, XFCE, Cinnamon, LXQt, GNOME with the AppIndicator
extension …) the same service runs as the user, with an icon in the tray (0.15.0):

```
quasar-sink tray                             # serve with the icon; the token: ~/.config/quasar-sink/token
```

The icon's menu, as on Windows and macOS: the version, what the service does, "Pair a
browser (10 minutes)", the log (`~/.local/state/quasar-sink/quasar-sink.log`, when started
without a terminal), "Start at login" (an XDG autostart entry,
`~/.config/autostart/quasar-sink.desktop`) and "Quit". In the session's language (`LANG`:
Ukrainian, Russian, else English); one per user. The icon is a StatusNotifierItem over the
session's D-Bus (spoken by the program itself, no library); if the tray starts later (the
panel at login), the icon comes then; without a session bus — a Raspberry Pi without a
screen, the system's service of `install.sh` — there is none, and the service runs alone.
Its keys are `serve`'s; it listens on the home network, as on Linux `serve` does — the
system's service (`install.sh`) and `tray` take the same port: one of them.

### ASIO and the license of the Windows program

The ASIO host (`sink/src/asio.rs`) is written to the interface definitions of the Steinberg
ASIO SDK, which is dual-licensed: a proprietary Steinberg license or the GNU GPL version 3.
We use it under GPLv3. So `sink/src/asio.rs` is GPL-3.0-only, and the Windows program,
which includes it, is distributed under the GPLv3 (`sink/LICENSE-GPL-3.0`, `NOTICE.txt` in
the zip); its complete source is this repository. The rest of quasar-sink, and the Linux and
macOS programs, stay MIT. Nothing is owed to Steinberg on this path (no agreement, no fee);
the ASIO logo is not used.

ASIO is a registered trademark of Steinberg Media Technologies GmbH.

## Install (Linux service)

One line, as root (a Raspberry Pi with GentooPlayer, or any Linux with OpenRC or systemd):

```
curl -fsSL https://github.com/extoor/audiocore/releases/latest/download/install.sh | sh
```

(or `wget -qO- … | sh`). Options go after `sh -s --`, e.g.
`… | sh -s -- --enable --device hw:CARD=DAC,DEV=0`:

- `--enable` — start at boot, and now; without it the service is installed but not started;
- `--device <ALSA device>` (`auto` by default: a USB DAC, else `hw:0,0`; a DAC on I2S — name
  it), `--dsd native|dop|pcm|auto`, `--port <port>` (7700),
  `--name <mDNS name>` (`auto`: `quasar-<host>`; `off`), `--alias <short name in the player>`;
- `--version <x.y.z>` — another release; `--uninstall` — remove everything it installed;
  `--dry-run` — print the plan only.

To read it first: download, read, run —
`curl -fsSLO https://github.com/extoor/audiocore/releases/latest/download/install.sh`,
then `less install.sh`, then `sh install.sh`.

What it does (printed before it does it): the program to `/usr/local/bin/quasar-sink` (the
previous one kept as `quasar-sink.prev`), the user `quasar` in the group `audio`, the
settings `/etc/conf.d/quasar-sink` (OpenRC) or `/etc/default/quasar-sink` (systemd) —
kept on upgrades, only what an option names is changed —, a pairing token
`/etc/quasar-sink/token` (0600, kept), its state folder `/var/lib/quasar-sink` (kept), the service under `supervise-daemon` (OpenRC, log
`/var/log/quasar-sink.log`) or systemd (the journal). Other players and their files are not
touched. The program comes only from this repository's releases, over HTTPS, and only with
the SHA-256 the release wrote into the script; the whole script is one function called on
its last line, so a download cut short runs nothing. Running again upgrades (the service
restarts if it was running).

The service runs as `quasar` with real-time priority for its audio thread and its writer
into the device (`rc_ulimit`, `LimitRTPRIO`). On ALSA the sound goes through a buffer of its own,
about 0.5 s with the device's: some drivers give little (the Pi's I2S DAC: about 450 KB, 40 ms
at 1411.2 kHz DoP), and the writer thread, above the audio thread, copies from ours into the
device's a period at a time. The log says both: `у ЦАПа буфер N кадров (M мс, больше не даёт),
запас R мс`. An underrun is logged with how full ours was: empty — the sound came late
(decoding, the network); not empty — the writer did. Downloads too: the sound running out
before the end of the file (and when it comes again), a piece slower than the sound or its
first byte later than 1 s, and when a stream goes — its pieces, megabytes, speed and first
bytes. The service listens on all addresses, IPv6 and IPv4 (port 7700), answers mDNS as `quasar-<host>.local` and opens the device only while it
plays. Its token, for the player: `cat /etc/quasar-sink/token` as root.

Releases, all by GoReleaser (the workflow `release`, the tag says which):
- `sink-v<version>` (the version in `sink/Cargo.toml`) — `sink/.goreleaser.yaml` builds the
  static Linux programs for arm64 and amd64, the macOS ones (arm64, amd64; `.tar.gz`) and the
  Windows one (amd64; `.zip` with the licenses and `NOTICE.txt`, and the installers
  `QuasarSink-Setup-<version>.exe` and `QuasarSink-<version>.msi` — NSIS and wixl, a hook of
  the build, `sink/deploy/windows/build.sh`) — those two cross-built by
  cargo-zigbuild (Zig, `.github/zig.sh`) —, SHA256SUMS and `install.sh` with the Linux sums
  (`sink/deploy/install-sums.sh`) and publishes them as the latest release; then the
  Homebrew cask (`homebrew_casks`) goes to the tap extoor/homebrew-tap (its deploy key — the
  secret `HOMEBREW_TAP_KEY`);
- `extension-v<version>` (the version in `sink/extension/manifest.json`) —
  `sink/extension/.goreleaser.yaml`: a zip of the extension and SHA256SUMS, never the latest
  (`releases/latest` is quasar-sink's: its `install.sh` is fetched from there).

GoReleaser without Pro takes only plain semver tags, so the workflow runs it with
`--skip=validate` (and checks the clean tree itself). Locally, without publishing:
`goreleaser release -f sink/.goreleaser.yaml --clean --skip=publish,validate` (the files in
`dist/`).

The release is two jobs, so that no code of a package ever runs beside a key: the first, without
secrets, compiles (`goreleaser build`, once every package has passed Socket Firewall Free —
`.github/workflows/packages.yml`); the second signs, packs and publishes what the first made,
with `QS_CARGO=true` — the command `true` in cargo's place.

The macOS programs are signed in the second (`sink/deploy/macos-sign.sh`, rcodesign —
`.github/rcodesign.sh`) with the project's own certificate, the secret `MACOS_SIGN_PEM` (its
key and certificate, PEM) of the environment `macos-sign`, which gives it only to `sink-v*`
tags: the designated requirement — `identifier
"io.github.extoor.quasar-sink" and certificate root = H"<its hash>"` — is the same in every
version, a release without the secret fails. Made once, on the Mac (the key stays there, kept
by its backup; a new certificate is a new program to macOS — one more prompt):

```sh
umask 077; d=~/.config/quasar-sink-sign; mkdir -p "$d"
openssl req -x509 -newkey rsa:3072 -nodes -days 7300 -keyout "$d/key.pem" -out "$d/cert.pem" \
  -subj "/CN=Quasar Sink/O=extoor" -addext "basicConstraints=critical,CA:false" \
  -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning"
# the environment macos-sign first (Settings → Environments), deployment rule: tag sink-v*
cat "$d/key.pem" "$d/cert.pem" | gh secret set MACOS_SIGN_PEM --env macos-sign -R extoor/audiocore
```

## The log

A log line is the local time of the system the service runs on, with its offset from UTC, a
sign (`·` news, `!` a warning, `✗` an error) and the message, the same on Linux, macOS and
Windows, in the log file and on a terminal: `2026-12-20 22:30:09 +02:00  ·  …` (0.18.2;
before, UTC). A stream that runs dry again and again says so once, then a summary a minute.

## Checks

Checked (13.12.2026): the dump of FLAC and WAV (16 and 24 bits, synthetic and real
files) equals FFmpeg's integer decode byte for byte; DSF to `DSD_U8` equals an
independent reader's bits, `DSD_U32_BE` and DoP their framing (DSD64, DSD256).
Multichannel sources are mixed to stereo for now (not bit for bit).

## Build

macOS and Windows, from Linux (as the release; Zig and cargo-zigbuild — `.github/zig.sh`; no
macOS SDK, CoreAudio is opened at run time):

```
MACOSX_DEPLOYMENT_TARGET=11.0 cargo zigbuild --release -p quasar-sink --target aarch64-apple-darwin
cargo zigbuild --release -p quasar-sink --target x86_64-pc-windows-gnu
```

For a Raspberry Pi (aarch64, static; no aarch64 C library needed — only clang and
`llvm-ar` for ring, the TLS of the downloads):

```
CC_aarch64_unknown_linux_musl=clang AR_aarch64_unknown_linux_musl=llvm-ar \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld -C target-feature=+crt-static" \
cargo build --release -p quasar-sink --target aarch64-unknown-linux-musl
```
