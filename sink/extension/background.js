// quasar-sink: the extension's background, for one thing only — the content scripts of the
// allowed sites registered again at each start (see sites.js)
"use strict";
importScripts("sites.js");
chrome.runtime.onInstalled.addListener(() => { syncSites(); });
chrome.runtime.onStartup.addListener(() => { syncSites(); });
