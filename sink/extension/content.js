// quasar-sink: the content script on the sites the visitor allowed (see popup.js). It tells
// the page that the extension is here (data-quasar-sink on <html>) and answers the page's
// window messages { quasarSink: ... } of its own origin:
//   "devices" → { quasarSink: "devices", list: [{ id, name, local }] } (and again on each
//               change): the names only (local — the device is this computer), never an
//               address or a token;
//   "connect", n, device[, peek] → a hidden frame of the extension (bridge.html) opens the
//               WebSocket to the device and gets one end of a MessageChannel, the page
//               the other: { quasarSink: "port", n } with the port (or an error); with
//               peek — the device's outputs only (it answers "outputs" and closes; a
//               controller playing there is not taken over); with look (0.8.0) — what
//               plays there, whoever plays it, and words for it (`state`, `remote`);
//               me — the page's own number, the same in both;
//   "close", n → that frame removed (its connection ends with it).
// The frame does the network: a page on HTTPS may not open ws:// itself (mixed content).
(() => {
  "use strict";
  const KEY = "quasarSink";
  document.documentElement.setAttribute("data-quasar-sink", chrome.runtime.getManifest().version);
  const frames = new Map();
  const tell = (m, ports) => window.postMessage(Object.assign({ [KEY]: "port" }, m), location.origin, ports || []);
  const devices = () => chrome.storage.local.get("names").then(({ names }) => {
    const list = (Array.isArray(names) ? names : []).map(({ id, name, local }) => ({ id, name, local: !!local }));
    window.postMessage({ [KEY]: "devices", list }, location.origin);
  });
  chrome.storage.onChanged.addListener((c, area) => { if (area === "local" && c.names) devices(); });
  window.addEventListener("message", (e) => {
    const m = e.data;
    if (e.source !== window || e.origin !== location.origin || !m || typeof m[KEY] !== "string") return;
    // a request only: the answer ("devices" with its list) comes to this listener too
    // (window messages reach every world of the page), and answering it again looped
    // for ever, thousands of times a second, from the first question on
    if (m[KEY] === "devices" && !("list" in m)) devices();
    else if (m[KEY] === "connect" && Number.isInteger(m.n) && typeof m.device === "string" && !frames.has(m.n)) {
      if (frames.size >= 12) { tell({ n: m.n, error: "too many connections" }); return; }
      const f = document.createElement("iframe");
      f.src = chrome.runtime.getURL("bridge.html");
      f.setAttribute("aria-hidden", "true");
      f.tabIndex = -1;
      f.style.cssText = "position:fixed;width:0;height:0;border:0;visibility:hidden";
      frames.set(m.n, f);
      f.addEventListener("load", () => {
        const ch = new MessageChannel();
        // to the extension's own origin (the frame's address is a per-session one,
        // use_dynamic_url: unguessable, so no other page can frame it)
        f.contentWindow.postMessage({ [KEY]: "port", device: m.device, peek: m.peek === true, look: m.look === true, me: typeof m.me === "string" ? m.me.slice(0, 64) : null }, `chrome-extension://${chrome.runtime.id}`, [ch.port1]);
        tell({ n: m.n }, [ch.port2]);
      }, { once: true });
      document.documentElement.appendChild(f);
    } else if (m[KEY] === "close" && frames.has(m.n)) {
      frames.get(m.n).remove();
      frames.delete(m.n);
    }
  });
})();
