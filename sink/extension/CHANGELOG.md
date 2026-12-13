# Changelog

All notable changes to the quasar-sink browser extension. Versions follow
[Semantic Versioning](https://semver.org/); the version lives in `manifest.json`.

## 0.1.0

- First version (Chrome, Edge 116+, Manifest V3): devices (a name, a `ws://` address, the
  token) with a check, and the sites allowed to use them (the browser's permission and the
  content script registered there); the content script answers a page's `quasarSink`
  messages (`devices`, `connect`, `close`), a hidden frame of the extension (`bridge.html`,
  at a per-session address) holds the WebSocket and hands the page a `MessagePort` that
  carries the worklet's protocol. Texts in English, Ukrainian and Russian.
