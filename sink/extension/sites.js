// quasar-sink: the content script on the allowed sites ("sites" in chrome.storage.local).
// The browser keeps a registration made by registerContentScripts, but not always: one
// reload or update of the extension and it may be gone, while the site still shows as
// allowed and its pages get nothing (no devices in the player). So each start of the
// extension (background.js) and each opening of its window registers again what is
// missing: a site still allowed by the browser (its permission) gets its script, a script
// whose site is no longer in the list goes.
"use strict";
// What pages are told of the devices ("names"): the name, and whether the device is this
// computer itself (its address 127.0.0.1, localhost, ::1): then the player may leave the
// browser's own outputs out, the device lists them all. Never the address or the token.
const LOCAL = /^wss?:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?(\/|$)/i;
const namesOf = (devices) => devices.map(({ id, name, url }) => ({ id, name, local: LOCAL.test(url || "") }));
// the names again from the devices (an update of the extension: older names had no `local`)
async function syncNames() {
  const { devices = [] } = await chrome.storage.local.get("devices");
  await chrome.storage.local.set({ names: namesOf(devices) });
}
// quasar-sink on this computer: the browser starts it as our native messaging host (its
// manifest names this extension's ID, fixed by the `key` in ours; quasar-sink browser
// install puts it there — Homebrew does), and it answers with the service's address and
// token. Added when no device of this computer is known, its token renewed when it changed.
const HOST = "io.github.extoor.quasar_sink";
function hereToken() {
  return new Promise((done) => {
    try {
      chrome.runtime.sendNativeMessage(HOST, { t: "token" }, (r) => {
        if (chrome.runtime.lastError || !r || r.t !== "token") { done(null); return; }
        done(typeof r.token === "string" && /^[0-9a-f]{64}$/i.test(r.token) && LOCAL.test(r.url || "") ? r : null);
      });
    } catch { done(null); }
  });
}
async function findHere() {
  const got = await hereToken();
  if (!got) return false;
  const { devices = [] } = await chrome.storage.local.get("devices");
  const there = devices.find((d) => d.url === got.url);
  if (there) {
    if (there.token === got.token) return false;
    there.token = got.token;
  } else {
    const p = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || "";
    devices.push({ id: crypto.randomUUID(), name: /mac/i.test(p) ? "Mac" : /win/i.test(p) ? "PC" : "Linux", url: got.url, token: got.token });
  }
  await chrome.storage.local.set({ devices, names: namesOf(devices) });
  return true;
}
// Devices in the network shared by the browsers of one account (chrome.storage.sync, a key
// per device: "dev:<address>" → { name, url, token }), so a device paired in one comes to
// the others with its token (a device gives it by itself only once: quasar-sink 0.12.2).
// This computer's own device (127.0.0.1 …) never: each computer has its own, its own token.
// The id stays each browser's own (the player keeps the chosen output by it).
const SYNC = "dev:";
const shared = (d) => !!d && typeof d.url === "string" && !LOCAL.test(d.url);
const synced = (v) => !!v && typeof v.url === "string" && /^wss?:\/\/[^\s/]{1,200}\/?$/i.test(v.url) && !LOCAL.test(v.url)
  && typeof v.token === "string" && /^[0-9a-f]{64}$/i.test(v.token) && typeof v.name === "string";
const alike = (a, b) => !!a && !!b && a.name === b.name && a.url === b.url && a.token === b.token;
// what changed here goes there: changed or added devices set, removed ones removed
async function syncUp(before, after) {
  const now = new Map(after.filter(shared).map((d) => [d.url, d]));
  const there = await chrome.storage.sync.get(null);
  const set = {};
  for (const [url, { name, token }] of now) {
    if (!alike(there[SYNC + url], { name, url, token })) set[SYNC + url] = { name, url, token };
  }
  const drop = before.filter((d) => shared(d) && !now.has(d.url) && there[SYNC + d.url]).map((d) => SYNC + d.url);
  if (Object.keys(set).length) await chrome.storage.sync.set(set);
  if (drop.length) await chrome.storage.sync.remove(drop);
}
// what changed there comes here: `changes` of chrome.storage.onChanged ("sync"), or all of
// it at a start (`all`: what is only here goes there)
async function syncDown(changes, all = false) {
  const { devices = [] } = await chrome.storage.local.get("devices");
  let changed = false;
  for (const [key, { newValue: v }] of Object.entries(changes)) {
    if (!key.startsWith(SYNC)) continue;
    const url = key.slice(SYNC.length), at = devices.findIndex((d) => d.url === url);
    if (synced(v) && v.url === url) {
      const d = { name: v.name.slice(0, 40), url, token: v.token };
      if (at < 0) { devices.push({ id: crypto.randomUUID(), ...d }); changed = true; }
      else if (!alike(devices[at], d)) { Object.assign(devices[at], d); changed = true; }
    } else if (v === undefined && at >= 0 && shared(devices[at])) {
      devices.splice(at, 1);
      changed = true;
    }
  }
  if (changed) await chrome.storage.local.set({ devices, names: namesOf(devices) });
  else if (all) await syncUp([], devices);
}
async function syncStart() {
  const there = await chrome.storage.sync.get(null);
  await syncDown(Object.fromEntries(Object.entries(there).map(([k, v]) => [k, { newValue: v }])), true);
}
const scriptId = (origin) => `site:${origin}`;
// A site asked for in the extension's window (popup.js: permit): added to "sites" once the
// browser's permission for it is there, its script registered, its tab reloaded. Run when a
// permission is added, at each start, and by the window itself. A question unanswered for
// ten minutes is forgotten.
async function settle() {
  const { pending, sites = [] } = await chrome.storage.local.get(["pending", "sites"]);
  if (!pending) return;
  const old = Date.now() - pending.at > 600000;
  const granted = !old && (await chrome.permissions.contains({ origins: [`${pending.origin}/*`] }));
  if (!granted && !old) return;
  // taken first: a second settle (the window's and the background's) finds nothing to do
  const { pending: still } = await chrome.storage.local.get("pending");
  if (!still || still.at !== pending.at) return;
  await chrome.storage.local.remove("pending");
  if (!granted) return;
  if (!sites.includes(pending.origin)) await chrome.storage.local.set({ sites: [...sites, pending.origin] });
  await syncSites();
  if (pending.tabId) chrome.tabs.reload(pending.tabId).catch(() => {});
}

async function syncSites() {
  const { sites = [] } = await chrome.storage.local.get("sites");
  const there = new Set((await chrome.scripting.getRegisteredContentScripts()).map((s) => s.id));
  const wanted = new Set();
  for (const origin of sites) {
    const id = scriptId(origin);
    if (!(await chrome.permissions.contains({ origins: [`${origin}/*`] }))) continue;
    wanted.add(id);
    if (!there.has(id)) {
      await chrome.scripting.registerContentScripts([{ id, matches: [`${origin}/*`], js: ["content.js"],
        runAt: "document_start", persistAcrossSessions: true }]).catch(() => {});
    }
  }
  const stale = [...there].filter((id) => id.startsWith("site:") && !wanted.has(id));
  if (stale.length) await chrome.scripting.unregisterContentScripts({ ids: stale }).catch(() => {});
}
