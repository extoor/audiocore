// quasar-sink: one connection of a page to a device — the frame only hands it on. The
// content script gives this frame one end of a MessageChannel and the device's id; the
// frame passes both, with the page's site, to the extension's service worker (link.js),
// which opens the WebSocket. Not here: a connection to ws:// made in a frame of the tab
// counts as the page's own mixed content, and the browser then calls an HTTPS page "not
// secure"; the worker belongs to no tab. A port the worker can't take: { t: "gone" }.
// The worker learns that the page is gone from this frame's runtime port, which the browser
// disconnects when the frame goes (the page left, reloaded, or kept frozen in the
// back/forward cache). The MessagePort's own "close" did not come then, and the device
// played on for nobody (0.4.1).
"use strict";
let used = false;
addEventListener("message", async (e) => {
  const m = e.data;
  if (used || !m || m.quasarSink !== "port" || !e.ports || !e.ports[0]) return;
  used = true;
  const port = e.ports[0];
  try {
    const key = crypto.randomUUID();
    chrome.runtime.connect({ name: "quasar-sink-life" }).postMessage({ key });
    const reg = await navigator.serviceWorker.ready;
    reg.active.postMessage({ quasarSink: "link", device: m.device, site: e.origin, peek: m.peek === true, look: m.look === true, me: m.me, key }, [port]);
  } catch {
    port.postMessage({ t: "gone" });
    port.close();
  }
});
