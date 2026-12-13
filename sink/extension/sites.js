// quasar-sink: the content script on the allowed sites ("sites" in chrome.storage.local).
// The browser keeps a registration made by registerContentScripts, but not always: one
// reload or update of the extension and it may be gone, while the site still shows as
// allowed and its pages get nothing (no devices in the player). So each start of the
// extension (background.js) and each opening of its window registers again what is
// missing: a site still allowed by the browser (its permission) gets its script, a script
// whose site is no longer in the list goes.
"use strict";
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
