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
const scriptId = (origin) => `site:${origin}`;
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
