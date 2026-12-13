// quasar-sink: one connection of a page to a device. The content script hands this frame
// one end of a MessageChannel and the device's id; the frame looks the device up (its
// address and token stay in the extension), opens the WebSocket, says the token and then
// carries the worklet's protocol both ways: the page's { t: "data", id, buf } as binary
// frames (the stream's id, 4 bytes little-endian, then the bytes; at most a MB each), its
// other messages as JSON text; the device's text as objects. To the page: "hello" once in,
// "denied" (a wrong token), "gone" (the connection ended or never came). The device is told
// the page's site (`site` in hello): it downloads a stream's bytes by a link only from there.
// The device's binary frames (the sound back for the analyzer) go to the page as { t: "vis",
// buf }.
"use strict";
const PIECE = 1 << 20;
let used = false;
addEventListener("message", async (e) => {
  const m = e.data;
  if (used || !m || m.quasarSink !== "port" || !e.ports || !e.ports[0]) return;
  used = true;
  const port = e.ports[0];
  // only for a page of a site the visitor allowed (the content script runs on no other,
  // but this frame can be framed by any page)
  const { devices = [], sites = [] } = await chrome.storage.local.get(["devices", "sites"]);
  const dev = devices.find((d) => d.id === m.device);
  if (!sites.includes(e.origin) || !dev) { port.postMessage({ t: "gone" }); port.close(); return; }
  let ws;
  try { ws = new WebSocket(dev.url); } catch { port.postMessage({ t: "gone" }); return; }
  ws.binaryType = "arraybuffer";
  const queue = [];
  let open = false;
  const send = (x) => (open ? ws.send(x) : queue.push(x));
  ws.onopen = () => {
    ws.send(JSON.stringify({ t: "hello", token: dev.token, site: e.origin }));
    open = true;
    for (const x of queue.splice(0)) ws.send(x);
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
  ws.onclose = () => { port.postMessage({ t: "gone" }); port.close(); };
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
});
