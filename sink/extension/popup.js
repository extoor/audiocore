// quasar-sink: the extension's window. Devices (a name, a ws:// address, the token that
// `quasar-sink token --new` wrote on the device) and the sites whose pages may use them.
// Kept in chrome.storage.local: "devices" [{ id, name, url, token }], "names" [{ id, name,
// local }] (what pages are told: namesOf in sites.js), "sites" [origin]. A site allowed: the browser's permission for
// it and the content script registered there (again at each start: sites.js).
"use strict";
const t = (k, ...a) => chrome.i18n.getMessage(k, a.map(String)) || k;
const $ = (s) => document.querySelector(s);
const form = $("#form"), said = $("#said");
document.querySelectorAll("[data-t]").forEach((e) => { e.textContent = t(e.dataset.t); });
document.documentElement.lang = chrome.i18n.getUILanguage().split("-")[0];

const load = () => chrome.storage.local.get(["devices", "sites"])
  .then(({ devices = [], sites = [] }) => ({ devices, sites }));
const keep = (devices) => chrome.storage.local.set({ devices, names: namesOf(devices) });
const say = (text, how = "") => { said.textContent = text; said.className = how; };
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text) e.textContent = text; return e; };

// The device answers? Its outputs with the token ("outputs" instead of "hello": a peek, as
// the player's Output page asks) — a hello would take the device over from the page
// playing there, and the page would go on in the browser. The first answer after the
// program starts can take seconds (each ASIO driver is loaded once): 15 s.
function check(dev) {
  say(t("checking"));
  return new Promise((done) => {
    let ws;
    try { ws = new WebSocket(dev.url); } catch { say(t("unreachable"), "bad"); done(); return; }
    const timer = setTimeout(() => { ws.close(); say(t("unreachable"), "bad"); done(); }, 15000);
    ws.onopen = () => ws.send(JSON.stringify({ t: "outputs", token: dev.token }));
    ws.onmessage = (m) => {
      let v = {};
      try { v = JSON.parse(m.data); } catch { /* not ours */ }
      if (v.t === "outputs") {
        const list = Array.isArray(v.list) ? v.list : [];
        const out = list.find((o) => o && o.id === v.auto) || list[0];
        say(t("ok", v.version || "?", out && typeof out.name === "string" ? out.name.slice(0, 60) : t("noOutputs")), "good");
      }
      else if (v.t === "denied") {
        // the device's token changed (a new one made there): taken again, if it gives it
        clearTimeout(timer);
        ws.close();
        tokenOf(dev.url).then(async ({ token, why }) => {
          if (!token || token === dev.token) { say(t(paired(why) ? "deniedPaired" : "denied"), "bad"); done(); return; }
          const { devices } = await load();
          const d = devices.find((x) => x.id === dev.id);
          if (d) { d.token = token; await keep(devices); }
          say(t("renewed"), "good");
          done();
          check({ ...dev, token });
        });
        return;
      }
      else return;
      clearTimeout(timer);
      ws.close();
      done();
    };
    ws.onerror = () => { clearTimeout(timer); say(t("unreachable"), "bad"); done(); };
  });
}

// One more player let in (quasar-sink 0.20.0): the device waits for it 10 minutes and gives
// its token once more. Only who has the token may ask.
function letIn(dev) {
  say(t("checking"));
  let ws;
  try { ws = new WebSocket(dev.url); } catch { say(t("unreachable"), "bad"); return; }
  let over = false;
  const end = (text, how) => { if (over) return; over = true; clearTimeout(timer); ws.close(); say(text, how); };
  const timer = setTimeout(() => end(t("unreachable"), "bad"), 6000);
  ws.onopen = () => ws.send(JSON.stringify({ t: "pair", token: dev.token }));
  ws.onmessage = (m) => {
    let v = {};
    try { v = JSON.parse(m.data); } catch { /* not ours */ }
    if (v.t === "pair") end(t("letInOpen", dev.name), "good");
    else end(t(v.why === "off" ? "letInOff" : "letInOld"), "bad");
  };
  ws.onerror = () => end(t("unreachable"), "bad");
}

// Devices in the network: each claims a common mDNS name if free (quasar-sink.local,
// quasar-sink-2.local …); a browser can't browse DNS-SD, but it can resolve those. Each that
// answers `who` gives its own name, kept as the address (the common one may pass to another
// device after a restart).
const COMMON = ["quasar-sink", "quasar-sink-2", "quasar-sink-3", "quasar-sink-4"];
const PORT = 7700;
function who(url) {
  return new Promise((done) => {
    let ws;
    try { ws = new WebSocket(url); } catch { done(null); return; }
    const timer = setTimeout(() => { ws.close(); done(null); }, 6000);
    const end = (v) => { clearTimeout(timer); ws.close(); done(v); };
    ws.onopen = () => ws.send(JSON.stringify({ t: "who" }));
    ws.onmessage = (m) => {
      let v = {};
      try { v = JSON.parse(m.data); } catch { /* not ours */ }
      if (v.t === "who" && typeof v.name === "string" && /^[a-z0-9-]{1,63}$/.test(v.name)) {
        end({ name: v.name, version: String(v.version || "?"), url: `ws://${v.name}.local:${PORT}` });
      } else if (v.t === "denied") end({ name: "", version: "", url });   // older, without `who`
      else end(null);
    };
    ws.onerror = () => end(null);
  });
}
// The device's token, if it gives it: quasar-sink 0.12.1+ gives it to this extension (the
// browser marks the request with the extension's origin, no page can) at an address of the
// local network, unless started with --no-auto-token.
// the device gives its token once, within an hour of its start (quasar-sink 0.12.2): paired
const paired = (why) => why === "paired" || why === "late";
function tokenOf(url) {
  return new Promise((done) => {
    let ws;
    try { ws = new WebSocket(url); } catch { done({}); return; }
    const timer = setTimeout(() => { ws.close(); done({}); }, 6000);
    const end = (v) => { clearTimeout(timer); ws.close(); done(v); };
    ws.onopen = () => ws.send(JSON.stringify({ t: "token" }));
    ws.onmessage = (m) => {
      let v = {};
      try { v = JSON.parse(m.data); } catch { /* not ours */ }
      end(v.t === "token" && typeof v.token === "string" && /^[0-9a-f]{64}$/i.test(v.token) ? { token: v.token }
        : { why: typeof v.why === "string" ? v.why : "" });
    };
    ws.onerror = () => end({});
  });
}

async function find() {
  const button = $("#find"), status = $("#finding"), list = $("#found");
  button.disabled = true;
  status.textContent = t("finding");
  list.replaceChildren();
  const got = (await Promise.all(COMMON.map((n) => who(`ws://${n}.local:${PORT}`)))).filter(Boolean);
  const { devices } = await load();
  const seen = new Set(), fresh = got.filter((d) => !seen.has(d.url) && seen.add(d.url) && !devices.some((x) => x.url === d.url));
  // those that give their token: added at once, nothing to copy
  const tokens = await Promise.all(fresh.map((d) => tokenOf(d.url)));
  const added = [];
  fresh.forEach((d, i) => {
    if (!tokens[i].token) return;
    const dev = { id: crypto.randomUUID(), name: (d.name || "quasar-sink").slice(0, 40), url: d.url, token: tokens[i].token };
    devices.push(dev);
    added.push(dev);
  });
  if (added.length) {
    await keep(devices);
    await show();
    say(t("added", added.map((d) => d.name).join(", ")), "good");
  }
  const rest = fresh.map((d, i) => ({ ...d, why: tokens[i].why })).filter((_, i) => !tokens[i].token);
  status.textContent = rest.length || added.length ? "" : t(got.length ? "foundKnown" : "foundNone");
  list.replaceChildren(...rest.map((d) => {
    const li = el("li");
    const use = el("button", "", t("use"));
    use.onclick = () => {
      form.elements.name.value ||= "Pi";
      form.elements.url.value = d.url;
      form.elements.token.focus();
      say(t(paired(d.why) ? "pairedHint" : "pasteToken"));
    };
    li.append(el("span", "n", d.name || "quasar-sink"), el("span", "u", `${d.url}${d.version ? `  ${d.version}` : ""}`), use);
    return li;
  }));
  button.disabled = false;
}
$("#find").onclick = find;

async function show() {
  const { devices, sites } = await load();
  const list = $("#devices");
  list.replaceChildren(...(devices.length ? devices.map((d) => {
    const li = el("li");
    const edit = el("button", "link n", d.name);
    edit.onclick = () => {
      form.elements.name.value = d.name;
      form.elements.url.value = d.url;
      form.elements.token.value = d.token;
      form.elements.id.value = d.id;
      $("#submit").textContent = t("save");
    };
    const test = el("button", "", t("check"));
    test.onclick = () => check(d);
    const more = el("button", "", t("letIn"));
    more.title = t("letInTitle");
    more.onclick = () => letIn(d);
    const drop = el("button", "", t("remove"));
    drop.onclick = async () => { await keep((await load()).devices.filter((x) => x.id !== d.id)); show(); };
    // this computer's: said so (the address is always the same), the address on hover
    const u = el("span", "u", LOCAL.test(d.url) ? t("here") : d.url);
    u.title = d.url;
    li.append(edit, u, test, more, drop);
    return li;
  }) : [el("li", "none", t("none"))]));

  const sl = $("#sites");
  sl.replaceChildren(...(sites.length ? sites.map((origin) => {
    const li = el("li");
    const drop = el("button", "", t("remove"));
    drop.onclick = () => forbid(origin);
    li.append(el("span", "u", origin), drop);
    return li;
  }) : [el("li", "none", t("none"))]));

  // the tab's site, to allow (http only for a local address: the site itself is HTTPS)
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true }).catch(() => []);
  let origin = "";
  try { origin = new URL(tab.url).origin; } catch { /* no page */ }
  const ok = /^https:\/\//.test(origin) || /^http:\/\/(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(origin);
  const allow = $("#allow");
  allow.hidden = !ok || sites.includes(origin);
  $("#nosite").hidden = ok;
  allow.textContent = t("allow", origin);
  const had = ok && (await chrome.permissions.contains({ origins: [`${origin}/*`] }));
  allow.onclick = () => permit(origin, tab.id, had);
}

// The browser's question takes the focus, and that closes this window: whatever came after
// `request` here never ran (the site stayed out until a second click). So the window only
// notes the site ("pending") — in the same moment as it asks, nothing awaited before: the
// question needs the click — and the background finishes when the permission comes
// (permissions.onAdded → settle in sites.js). Granted already (onAdded won't come) — here.
function permit(origin, tabId, had) {
  const pending = { origin, tabId, at: Date.now() };
  if (had) {
    chrome.storage.local.set({ pending }).then(settle);
    return;
  }
  // the note sent first (not awaited: the click still holds for the question)
  chrome.storage.local.set({ pending });
  chrome.permissions.request({ origins: [`${origin}/*`] }).catch(() => {});
}
// the list as it is now (the background added the site while this window stayed open)
chrome.storage.onChanged.addListener((c) => { if (c.sites) show(); });
async function forbid(origin) {
  await chrome.scripting.unregisterContentScripts({ ids: [scriptId(origin)] }).catch(() => {});
  await chrome.permissions.remove({ origins: [`${origin}/*`] }).catch(() => {});
  const { sites } = await load();
  await chrome.storage.local.set({ sites: sites.filter((s) => s !== origin) });
  show();
}

form.onsubmit = async (e) => {
  e.preventDefault();
  const f = form.elements;
  const d = { id: f.id.value || crypto.randomUUID(), name: f.name.value.trim(), url: f.url.value.trim(), token: f.token.value.trim() };
  if (!d.name || d.name.length > 40) { say(t("badName"), "bad"); return; }
  let u = null;
  try { u = new URL(d.url); } catch { /* checked below */ }
  if (!u || !/^wss?:$/.test(u.protocol) || u.pathname !== "/" || u.search || u.username) { say(t("badUrl"), "bad"); return; }
  d.url = `${u.protocol}//${u.host}`;
  if (!/^[0-9a-f]{64}$/i.test(d.token)) { say(t("badToken"), "bad"); return; }
  const { devices } = await load();
  const at = devices.findIndex((x) => x.id === d.id);
  if (at >= 0) devices[at] = d; else devices.push(d);
  await keep(devices);
  form.reset();
  f.id.value = "";
  $("#submit").textContent = t("add");
  await show();
  check(d);
};
// the sites' scripts as they should be (sites.js); nothing known yet: look at once
syncSites().catch(() => {});
// quasar-sink on this computer joins by itself; nothing known then: look in the network
show().then(() => findHere()).then((added) => (added ? show() : null))
  .then(() => load()).then(({ devices }) => { if (!devices.length) find(); });
