// quasar-sink: the extension's background — the content scripts of the allowed sites
// registered again at each start (sites.js) and the connections to the devices (link.js)
"use strict";
importScripts("sites.js", "link.js");
chrome.runtime.onInstalled.addListener(() => { syncSites(); syncNames(); settle(); findHere().catch(() => {}); });
chrome.runtime.onStartup.addListener(() => { syncSites(); settle(); findHere().catch(() => {}); });
// a site allowed in the window: its window is closed by the browser's question by now
chrome.permissions.onAdded.addListener(() => { settle(); });
