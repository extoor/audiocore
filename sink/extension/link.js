// quasar-sink: the connections to the devices, in the service worker (see bridge.js: a
// frame of the tab may not open them without the page losing its "secure"). Each comes as
// a MessagePort from the extension's own bridge frame, with the device's id and the page's
// site; the worker looks the device up (its address and token stay in the extension),
// opens the WebSocket, says the token and then carries the worklet's protocol both ways:
// the page's { t: "data", id, buf } as binary frames (the stream's id, 4 bytes
// little-endian, then the bytes; at most a MB each), its other messages as JSON text; the
// device's text as objects. To the page: "hello" once in, "denied" (a wrong token), "gone"
// (the connection ended or never came). The device is told the page's site (`site` in
// hello): it downloads a stream's bytes by a link only from there. The device's binary
// frames (the sound back for the analyzer) go to the page as { t: "vis", buf }.
// With `peek` the device is only asked for its outputs (`outputs` with the token instead of
// hello: it answers the list and closes; a controller playing there goes on).
// With `look` (quasar-sink 0.22.0) it says `watch` instead of hello: what plays there comes as
// `state`, the page's words for it go as `remote`; whoever plays goes on.
// The browser stops an idle worker after 30 s, WebSocket traffic keeps it: a word the
// device ignores every 20 s while paused (`keep`). The page's port closed (the player let the
// device go), or the bridge frame's runtime port gone with its page: the connection ends.
"use strict";
const PIECE = 1 << 20, KEEP = 20000;
// the bridge frames alive, by the key each gives its link: the link's end; a frame gone
// before its link came — the key alone (the link ends as it comes)
const lives = new Map(), early = new Set();
chrome.runtime.onConnect.addListener((p) => {
  if (p.name !== "quasar-sink-life") return;
  let key = null;
  p.onMessage.addListener((m) => { if (m && typeof m.key === "string" && key === null) key = m.key; });
  p.onDisconnect.addListener(() => {
    if (key === null) return;
    const end = lives.get(key);
    lives.delete(key);
    if (end) end(); else { early.add(key); setTimeout(() => early.delete(key), 60000); }
  });
});
self.addEventListener("message", (e) => {
  const m = e.data;
  // only the extension's own pages reach its worker; a port from the bridge frame
  if (!m || m.quasarSink !== "link" || !e.ports || !e.ports[0] || typeof m.device !== "string" || typeof m.site !== "string") return;
  e.waitUntil(link(e.ports[0], m, typeof m.key === "string" ? m.key : null));
});
async function link(port, { device, site, peek, look, me }, key) {
  // only for a page of a site the visitor allowed
  const { devices = [], sites = [] } = await chrome.storage.local.get(["devices", "sites"]);
  const dev = devices.find((d) => d.id === device);
  if (!sites.includes(site) || !dev) { port.postMessage({ t: "gone" }); port.close(); return; }
  let ws;
  try { ws = new WebSocket(dev.url); } catch { port.postMessage({ t: "gone" }); port.close(); return; }
  ws.binaryType = "arraybuffer";
  const queue = [];
  let open = false, keep = 0, done = false;
  const send = (x) => (open ? ws.send(x) : queue.push(x));
  const end = () => {
    if (done) return;
    done = true;
    if (key) lives.delete(key);
    clearInterval(keep);
    try { ws.close(); } catch { /* closed */ }
    port.postMessage({ t: "gone" });
    port.close();
  };
  ws.onopen = () => {
    if (peek) { ws.send(JSON.stringify({ t: "outputs", token: dev.token })); return; }
    ws.send(JSON.stringify(look ? { t: "watch", token: dev.token, me } : { t: "hello", token: dev.token, site, me }));
    open = true;
    for (const x of queue.splice(0)) ws.send(x);
    keep = setInterval(() => { if (ws.readyState === WebSocket.OPEN) ws.send('{"t":"keep"}'); }, KEEP);
  };
  ws.onmessage = (x) => {
    // the sound back for the analyzer (quasar-sink's `vis`: a binary frame, its kind first)
    if (x.data instanceof ArrayBuffer) {
      if (x.data.byteLength > 24 && new Uint8Array(x.data, 0, 1)[0] === 1) port.postMessage({ t: "vis", buf: x.data }, [x.data]);
      return;
    }
    if (typeof x.data !== "string") return;
    let v;
    try { v = JSON.parse(x.data); } catch { return; }
    if (v && typeof v.t === "string") port.postMessage(v);
  };
  ws.onclose = end;
  port.addEventListener("close", end);         // the other end closed
  if (key && early.delete(key)) end();         // its page already gone
  else if (key) lives.set(key, end);
  port.onmessage = (x) => {
    const v = x.data;
    if (!v || typeof v.t !== "string") return;
    if (v.t === "data" && v.buf instanceof ArrayBuffer) {
      const id = v.id >>> 0, all = new Uint8Array(v.buf);
      for (let at = 0; at < all.length; at += PIECE) {
        const piece = all.subarray(at, Math.min(all.length, at + PIECE));
        const frame = new Uint8Array(4 + piece.length);
        new DataView(frame.buffer).setUint32(0, id, true);
        frame.set(piece, 4);
        send(frame.buffer);
      }
    } else if (v.t !== "hello") send(JSON.stringify(v));
  };
  // the connection lives on in its handlers; the worker kept by its traffic
  await new Promise((r) => { ws.addEventListener("open", r); ws.addEventListener("close", r); });
}
