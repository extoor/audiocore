# Changelog

All notable changes to the quasar-sink browser extension. Versions follow
[Semantic Versioning](https://semver.org/); the version lives in `manifest.json`.

## 0.8.0

- What plays on a device is seen and handled from any page (quasar-sink 0.22.0): the player shows
  it as its own and pauses, seeks or stops it without taking the device over.

## 0.7.0

- "Let one in" beside each device (quasar-sink 0.20.0): it waits 10 minutes for one more
  player — another browser, the app on a phone — and gives it its token; before, its service
  had to be restarted. The words about a device paired already say how. The window is a little wider.

## 0.6.2

- A link in the popup to quasar-sink's own page on this computer
  (`http://127.0.0.1:7700/`, quasar-sink 0.16.0): the sites allowed to play without the
  extension, the devices in the network.

## 0.6.1

- The devices in the network are shared by the browsers of one account (Chrome's sync, a
  key per device: its name, address and token): a device paired in one comes to the
  others with its token, a token renewed or a device removed in one is so in all. This
  computer's own device is never shared (each computer has its own service and token),
  and the ids stay each browser's own.
- A device that gives no token because it is paired already (quasar-sink 0.12.2 gives it
  once, within an hour of its start) is told apart: the window says it comes by the sync,
  or by a restart of quasar-sink there, or by pasting.

## 0.6.0

- A device found in the network joins with its token by itself: "Find in the network"
  asks each new one for it (`{t:"token"}`, quasar-sink 0.12.1+, which gives it only to
  this extension at an address of the local network, unless `--no-auto-token`) and adds
  it at once. A device that gives none is offered as before, with its token to paste.
- "Check" takes the token again when the device refuses the one kept (a new one made
  there).
- "Check" waits 15 s for the answer, not 5: the first list of outputs after the program
  starts asks each ASIO driver, and a network one (Diretta) took 5.7 s on Windows — the
  check said "not answering" though the device was fine.

## 0.5.4

- "Check" no longer cuts off what plays on the device: it said `hello`, which takes the
  device over (one controller at a time), and the page playing there went on in the
  browser, in PCM, after a click. It now asks for the outputs with the token, as the
  player's Output page does, and shows the version and the output the device would use.

## 0.5.3

- The window's buttons stay on one line ("Find in the network" wrapped in two in English).

## 0.5.2

- "Allow on <site>": the site is noted before the browser is asked, not after (were the
  permission there first, the background would have had nothing to add).

## 0.5.1

- "Allow on <site>" works at the first click: the browser's question closed the window, and
  what came after it never ran — the permission was granted, the site not added until a
  second click. The window now only notes the site as it asks; the background adds it,
  registers its script and reloads its tab when the permission comes
  (`permissions.onAdded`), or at its next start.

## 0.5.0

- quasar-sink on this computer joins by itself, token and all (with quasar-sink 0.9.0): at
  the extension's start and each time its window opens it asks quasar-sink's native
  messaging host (`io.github.extoor.quasar_sink`; Homebrew installs it, else `quasar-sink
  browser install`) for the service's address and token, and adds the device as `Mac`,
  `PC` or `Linux` — or renews its token. The service still lets no one in without it; only
  this extension may start the host (its manifest names our ID), and no web page can.
  New permission: `nativeMessaging`.
- The extension's ID is fixed by a public key in the manifest (`key`), for the host's
  manifest to name it. Its ID changes once with this version: the browser takes it for a
  new extension — devices and allowed sites are to be added again (this computer's by
  itself).

## 0.4.1

- A page that leaves (another site, a reload, or kept frozen in the back/forward cache) now
  ends its connection to the device at once: the worker hears it from the bridge frame's
  runtime port, which the browser disconnects with the frame. The MessagePort's own
  `close` did not come then, and the device played on (it downloads by itself) until
  another page took it.

## 0.4.0

- The player can list a device's outputs and pick one (quasar-sink 0.6.0): a page's
  `connect` with `peek: true` asks the device for its outputs only (`outputs` with the
  token instead of `hello`: the device answers the list and closes, a controller playing
  there goes on).
- The devices' names tell pages whether a device is this computer itself (`local`: its
  address is 127.0.0.1, localhost or ::1), never the address: the player then leaves the
  browser's own outputs out. The names are made again from the devices at each install or
  update (older ones had no `local`).

## 0.3.4

- The site's page stays "secure" with a device connected: the WebSocket to the device moves
  from the hidden frame into the extension's service worker (`link.js`). A `ws://`
  connection made in a frame of the tab counted as the page's own mixed content ("ran
  mixed content"), and Chrome showed the HTTPS page as not secure. The frame now only hands
  the page's `MessagePort` to the worker; the protocol is the same. The worker keeps itself
  alive through a pause with a word the device ignores (`{"t":"keep"}` every 20 s; a browser
  stops an idle worker after 30 s) and ends the connection when the page's port closes.
  Checked in headless Chromium on the site: the page "secure" before and after, the sound
  on the device bit for bit with `play --dump`, a 45 s pause survived, the analyzer's sound
  from the device.

## 0.3.3

- The page's question for the device list no longer loops for ever: the content script heard
  its own answer (a window message reaches every world of the page) as a new question and
  answered again, thousands of times a second — from the player's first opening, and on
  after it closed. The tab took a whole core (101.5% in headless Chromium, 102.5% in the
  owner's Chrome); now none. Only a question (no `list`) is answered.

## 0.3.2

- Its own icon instead of the browser's grey letter: a white speaker sending sound on DOS
  blue, the waves in the player analyzer's green, yellow and red — `icons/` (16, 32, 48,
  128), drawn by `icon.py` from a 32 × 32 pixel grid.

## 0.3.1

- The allowed sites keep working after the extension is reloaded or updated: the browser
  may drop the content scripts registered for them, while the window still lists the
  sites (the player then showed no devices). A background worker (`background.js`)
  registers them again at each start of the extension, and so does opening its window
  (`sites.js`); a site whose permission was taken away gets none.

## 0.3.0

- The device is told the page's site (`site` in `hello`): quasar-sink 0.4.0 downloads a
  stream itself by the link the player hands it (a signed one for a closed section's
  file), only from that site.
- The device's sound back for the player's analyzer (its binary frames) goes to the page as
  `{ t: "vis", buf }`.

## 0.2.0

- "Find in the network": the devices that answer at the common names quasar-sink 0.3.0
  claims (`quasar-sink.local`, `quasar-sink-2.local` … up to 4), each by its own name
  (`who`): "Use" fills in its address (`ws://quasar-<host>.local:7700`), the token is still
  typed in. With no device yet the window looks at once.

## 0.1.0

- First version (Chrome, Edge 116+, Manifest V3): devices (a name, a `ws://` address, the
  token) with a check, and the sites allowed to use them (the browser's permission and the
  content script registered there); the content script answers a page's `quasarSink`
  messages (`devices`, `connect`, `close`), a hidden frame of the extension (`bridge.html`,
  at a per-session address) holds the WebSocket and hands the page a `MessagePort` that
  carries the worklet's protocol. Texts in English, Ukrainian and Russian.
