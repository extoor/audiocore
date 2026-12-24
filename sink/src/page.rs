//! The service's own page, `http://127.0.0.1:7700/`, for this computer only: the sites
//! allowed to use quasar-sink without the browser extension (`sites.rs`), the devices in
//! the network it carries a page to (`relay.rs`: find, forget), pairing the extension.
//! A site's "connect" leads to `/allow/<its page's address, percent-encoded>`: the visitor
//! allows that site (or not) and goes back to the page.
//!
//! Plain HTML forms, no script. Guarded as a page that changes things on this computer
//! must be: only from this computer (a loopback peer), only by its own name (`Host` —
//! another name pointed at 127.0.0.1 is refused), every change a POST from the page itself
//! (`Origin` — its own, a fetch's `Sec-Fetch-Site` — same-origin) carrying the number this
//! run of the service put in its forms; no framing, nothing cached, no referrer.

use crate::relay;
use crate::sites::{self, Sites};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// The page's address, for the icons' menus (the port the service listens on).
static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_port(port: u16) {
    let _ = URL.set(format!("http://127.0.0.1:{port}/"));
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub fn url() -> String {
    URL.get()
        .cloned()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/", crate::serve::PORT))
}

/// A request's head and body, at most.
const MAX_HEAD: usize = 8 << 10;
const MAX_BODY: usize = 4 << 10;
const READ_WITHIN: Duration = Duration::from_secs(5);

/// What the page works with.
pub struct Ctx {
    pub sites: std::sync::Arc<Sites>,
    pub store: std::sync::Arc<relay::Store>,
    pub me: std::sync::Arc<str>,
    /// The number in the forms (random, this run's).
    pub nonce: String,
    pub door: std::sync::Arc<crate::door::Door>,
}

/// What a connection from this computer is: a plain HTTP request (the page), a
/// WebSocket's, or nothing — closed or silent (a browser opens sockets ahead of need and
/// may never use them): its head looked at without taking it (the handshake reads it).
pub enum Kind {
    Page,
    Socket,
    Nothing,
}

pub fn kind(conn: &TcpStream) -> Kind {
    let mut buf = [0u8; MAX_HEAD];
    let until = Instant::now() + READ_WITHIN;
    if conn.set_read_timeout(Some(READ_WITHIN)).is_err() {
        return Kind::Nothing;
    }
    loop {
        let n = match conn.peek(&mut buf) {
            Ok(0) | Err(_) => return Kind::Nothing,
            Ok(n) => n,
        };
        let head = &buf[..n];
        if let Some(end) = find(head, b"\r\n\r\n") {
            let h = String::from_utf8_lossy(&head[..end]).to_ascii_lowercase();
            let socket = h
                .lines()
                .any(|l| l.starts_with("upgrade:") && l.contains("websocket"));
            return if socket { Kind::Socket } else { Kind::Page };
        }
        // too long or too slow for a head: the handshake says what is wrong
        if n == buf.len() || Instant::now() > until {
            return Kind::Socket;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn find(h: &[u8], what: &[u8]) -> Option<usize> {
    h.windows(what.len()).position(|w| w == what)
}

struct Request {
    method: String,
    path: String,
    host: String,
    origin: Option<String>,
    fetch_site: Option<String>,
    lang: &'static str,
    form: Vec<(String, String)>,
}

impl Request {
    fn field(&self, k: &str) -> &str {
        self.form
            .iter()
            .find(|(n, _)| n == k)
            .map_or("", |(_, v)| v.as_str())
    }
}

fn read(conn: &mut TcpStream) -> Option<Request> {
    conn.set_read_timeout(Some(READ_WITHIN)).ok()?;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(e) = find(&buf, b"\r\n\r\n") {
            break e;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        let n = conn.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let (mut host, mut origin, mut fetch_site, mut length, mut lang) =
        (String::new(), None, None, 0usize, "en");
    for l in lines {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "host" => host = v.to_ascii_lowercase(),
            "origin" => origin = Some(v.to_ascii_lowercase()),
            "sec-fetch-site" => fetch_site = Some(v.to_ascii_lowercase()),
            "content-length" => length = v.parse().ok()?,
            "accept-language" => lang = language(v),
            _ => {}
        }
    }
    if length > MAX_BODY {
        return None;
    }
    let mut body = buf[end + 4..].to_vec();
    while body.len() < length {
        let n = conn.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    let form = String::from_utf8_lossy(&body)
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect();
    Some(Request {
        method,
        path,
        host,
        origin,
        fetch_site,
        lang,
        form,
    })
}

/// The first of uk, ru, en the browser asks for (else English).
fn language(v: &str) -> &'static str {
    for part in v.split(',') {
        let tag = part
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match tag.split('-').next().unwrap_or("") {
            "uk" => return "uk",
            "ru" => return "ru",
            "en" => return "en",
            _ => {}
        }
    }
    "en"
}

/// `%XX` and `+` (a form's space) undone; bad bytes as they are.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(x) => {
                        out.push(x);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Answers one request on `conn` (a peer on this computer), then closes it.
pub fn serve(mut conn: TcpStream, ctx: &Ctx) {
    let _ = conn.set_write_timeout(Some(READ_WITHIN));
    let port = conn.local_addr().map_or(crate::serve::PORT, |a| a.port());
    let Some(req) = read(&mut conn) else {
        let _ = conn.write_all(&answer(400, "", "text/plain", b"bad request\n", None));
        return;
    };
    let own = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    // another name pointed at this computer (DNS rebinding): not ours
    if !own.contains(&req.host) {
        let _ = conn.write_all(&answer(421, "", "text/plain", b"wrong host\n", None));
        return;
    }
    let me = format!("http://{}", req.host);
    let w = words(req.lang);
    let r = if req.method == "GET" {
        get(&req, ctx, w)
    } else if req.method == "POST" {
        // a change: from this page only, with this run's number
        let from_here = req.origin.as_deref() == Some(me.as_str())
            && req.fetch_site.as_deref().is_none_or(|s| s == "same-origin")
            && crate::serve::same(req.field("n").as_bytes(), ctx.nonce.as_bytes());
        if from_here {
            post(&req, ctx, w)
        } else {
            qlog::warn!("страница quasar-sink: отказ — запрос не с неё");
            Reply::Status(403)
        }
    } else {
        Reply::Status(405)
    };
    let bytes = match r {
        Reply::Page(html, also) => answer(
            200,
            "",
            "text/html; charset=utf-8",
            html.as_bytes(),
            also.as_deref(),
        ),
        Reply::See(to) => answer(303, &format!("Location: {to}\r\n"), "text/plain", b"", None),
        Reply::Status(code) => answer(code, "", "text/plain", format!("{code}\n").as_bytes(), None),
    };
    let _ = conn.write_all(&bytes);
    let _ = conn.flush();
}

enum Reply {
    /// A page; a site its form may go back to (`form-action`).
    Page(String, Option<String>),
    See(String),
    Status(u16),
}

fn answer(code: u16, extra: &str, kind: &str, body: &[u8], back_to: Option<&str>) -> Vec<u8> {
    let reason = match code {
        200 => "OK",
        303 => "See Other",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        421 => "Misdirected Request",
        _ => "Error",
    };
    let form_to = back_to.map_or(String::new(), |o| format!(" {o}"));
    // Referrer-Policy same-origin, not no-referrer: with no-referrer Chrome sends a form's
    // POST with `Origin: null`, and the page's own forms would be refused; the site it
    // goes back to still learns nothing (another origin)
    let mut v = format!(
        "HTTP/1.1 {code} {reason}\r\n{extra}Content-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; \
         style-src 'unsafe-inline'; form-action 'self'{form_to}; frame-ancestors 'none'; base-uri 'none'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    v.extend_from_slice(body);
    v
}

/// A page's address of a site (`https://host[:port]/path`): its origin and the path,
/// only plain characters (no quotes, spaces, control characters).
fn page_url(u: &str) -> Option<(String, String)> {
    if u.len() > 1024 {
        return None;
    }
    let (scheme, rest) = u.split_once("://")?;
    let (host, path) = rest
        .find('/')
        .map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    let origin = sites::normal(&format!("{scheme}://{host}"))?;
    path.bytes()
        .all(|c| c.is_ascii_graphic() && !b"\"'<>\\`".contains(&c))
        .then(|| (origin, path.to_string()))
}

fn get(req: &Request, ctx: &Ctx, w: &Words) -> Reply {
    if req.path == "/" {
        // the devices in the network: their names asked again behind the page (reloaded, it
        // shows a name changed there)
        relay::refresh(&ctx.store);
        return Reply::Page(home(ctx, w, None), None);
    }
    if req.path == "/reset" {
        return Reply::Page(reset_page(ctx, w), None);
    }
    if let Some(enc) = req.path.strip_prefix("/allow/") {
        let Some((origin, path)) = page_url(&decode(enc)) else {
            return Reply::Status(404);
        };
        // allowed already: back at once
        if ctx.sites.token_of(&origin).is_some() {
            return Reply::See(format!("{origin}{path}"));
        }
        return Reply::Page(allow_page(ctx, w, &origin, &path), Some(origin));
    }
    Reply::Status(404)
}

fn post(req: &Request, ctx: &Ctx, w: &Words) -> Reply {
    match req.path.as_str() {
        "/allow" | "/deny" => {
            let Some((origin, path)) = page_url(req.field("back")) else {
                return Reply::Status(400);
            };
            if req.path == "/allow" {
                if !ctx.sites.allow(&origin) {
                    return Reply::Status(400);
                }
            } else {
                qlog::info!("сайт не разрешён: {origin}");
            }
            Reply::See(format!("{origin}{path}"))
        }
        "/sites/remove" => {
            ctx.sites.remove(req.field("site"));
            Reply::See("/".into())
        }
        "/devices/forget" => {
            ctx.store.forget(req.field("id"));
            Reply::See("/".into())
        }
        "/reset" => {
            if let Err(e) = ctx.door.reset() {
                qlog::warn!("{e:#}");
            }
            Reply::See("/".into())
        }
        "/devices/pair" => {
            let id = req.field("id");
            let r = ctx
                .store
                .get(id)
                .map_or_else(|| json!({ "t": "gone" }), |d| relay::pair(&d));
            Reply::Page(home(ctx, w, Some(&json!({ "id": id, "pair": r }))), None)
        }
        "/devices/find" => {
            let r = relay::find(&ctx.store, &ctx.me);
            Reply::Page(home(ctx, w, Some(&r)), None)
        }
        "/pair" => {
            crate::serve::pair_again();
            Reply::See("/".into())
        }
        "/alias" => {
            if crate::alias::set(Some(req.field("alias"))) {
                Reply::See("/".into())
            } else {
                Reply::Status(400)
            }
        }
        _ => Reply::Status(404),
    }
}

const STYLE: &str = "body{background:#0a0d16;color:#c9d1e0;font:15px/1.5 ui-monospace,Menlo,Consolas,monospace;margin:0;padding:2rem 1rem}\
main{max-width:46rem;margin:0 auto}h1{font-size:1.1rem;color:#fff;margin:0 0 .2rem}\
h2{font-size:1rem;color:#8fd3ff;border-bottom:1px solid #2a3350;padding-bottom:.2rem;margin:1.6rem 0 .6rem}\
.dim{color:#7c879e}.row{display:flex;gap:1ch;align-items:baseline;padding:.15rem 0}.row .name{flex:1;overflow-wrap:anywhere}\
form{display:inline;margin:0}button{font:inherit;color:#8fd3ff;background:none;border:0;padding:0;cursor:pointer}\
button:hover,button:focus-visible{color:#0a0d16;background:#8fd3ff;outline:none}\
input{font:inherit;color:#fff;background:#141a2a;border:1px solid #2a3350;padding:.1rem .4rem}.ask{border:1px solid #2a3350;padding:1rem;margin:1rem 0}.site{color:#ffc46b;overflow-wrap:anywhere}.warn{color:#ffc46b}";

fn shell(w: &Words, title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\">\
         <title>{}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>",
        w.lang,
        esc(title)
    )
}

fn button(ctx: &Ctx, action: &str, field: Option<(&str, &str)>, label: &str) -> String {
    let f = field.map_or(String::new(), |(k, v)| {
        format!("<input type=\"hidden\" name=\"{k}\" value=\"{}\">", esc(v))
    });
    format!(
        "<form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"n\" value=\"{}\">{f}<button>[{}]</button></form>",
        esc(&ctx.nonce),
        esc(label)
    )
}

fn home(ctx: &Ctx, w: &Words, found: Option<&Value>) -> String {
    let st = crate::status::get();
    let sw = crate::status::words(w.lang);
    let alias = crate::alias::get();
    let mut b = format!(
        "<h1>quasar-sink {}</h1><div class=\"dim\">{}{} · {}</div>",
        env!("CARGO_PKG_VERSION"),
        alias
            .as_deref()
            .map_or(String::new(), |a| format!("{} — ", esc(a))),
        esc(&ctx.me),
        esc(&crate::status::line(&st, sw))
    );
    // the short name the player shows (empty: the key's, or none)
    b += &format!(
        "<h2>{}</h2><p class=\"dim\">{}</p><form method=\"post\" action=\"/alias\">\
         <input type=\"hidden\" name=\"n\" value=\"{}\"><input name=\"alias\" value=\"{}\" \
         maxlength=\"{}\" size=\"16\" autocomplete=\"off\" placeholder=\"{}\"> <button>[{}]</button></form>",
        w.alias,
        w.alias_about,
        esc(&ctx.nonce),
        esc(alias.as_deref().unwrap_or("")),
        crate::alias::MAX,
        esc(&ctx.me),
        w.save
    );
    b += &format!("<h2>{}</h2><p class=\"dim\">{}</p>", w.sites, w.sites_about);
    let list = ctx.sites.list();
    if list.is_empty() {
        b += &format!("<p class=\"dim\">{}</p>", w.sites_none);
    }
    for (o, since) in list {
        b += &format!(
            "<div class=\"row\"><span class=\"name site\">{}</span><span class=\"dim\">{}</span>{}</div>",
            esc(&o),
            date(since),
            button(ctx, "/sites/remove", Some(("site", &o)), w.remove)
        );
    }
    b += &format!(
        "<h2>{}</h2><p class=\"dim\">{}</p>",
        w.devices, w.devices_about
    );
    let ids: Vec<String> = ctx.store.names().as_array().map_or(Vec::new(), |a| {
        a.iter()
            .filter_map(|d| d["id"].as_str().map(str::to_string))
            .collect()
    });
    if ids.is_empty() {
        b += &format!("<p class=\"dim\">{}</p>", w.devices_none);
    }
    for id in &ids {
        b += &format!(
            "<div class=\"row\"><span class=\"name\">{}</span>{}{}</div>",
            esc(id),
            button(ctx, "/devices/pair", Some(("id", id)), w.pair_far),
            button(ctx, "/devices/forget", Some(("id", id)), w.forget)
        );
    }
    // pairing asked to be opened there
    if let Some(r) = found
        && let Some(p) = r.get("pair")
    {
        let (class, said) = match (p["t"].as_str(), p["why"].as_str()) {
            (Some("pair"), _) => ("", w.pair_open),
            (Some("denied"), Some("off")) => ("warn", w.why_off),
            (Some("denied"), _) => ("warn", w.pair_old),
            _ => ("warn", w.why_down),
        };
        b += &format!(
            "<p class=\"{class}\">{}: {said}</p>",
            esc(r["id"].as_str().unwrap_or("?"))
        );
    } else if let Some(r) = found {
        let names = |k: &str| -> Vec<String> {
            r[k].as_array().map_or(Vec::new(), |a| {
                a.iter()
                    .filter_map(|x| x.as_str().or_else(|| x["id"].as_str()).map(str::to_string))
                    .collect()
            })
        };
        let f = names("found");
        b += &format!(
            "<p>{}: {}</p>",
            w.found,
            if f.is_empty() {
                w.nothing.to_string()
            } else {
                esc(&f.join(", "))
            }
        );
        if let Some(d) = r["denied"].as_array().filter(|d| !d.is_empty()) {
            for x in d {
                b += &format!(
                    "<p class=\"warn\">{}: {}</p>",
                    esc(x["id"].as_str().unwrap_or("?")),
                    why(w, x["why"].as_str().unwrap_or(""))
                );
            }
        }
    }
    b += &format!(
        "<div class=\"row\">{}</div>",
        button(ctx, "/devices/find", None, w.find)
    );
    b += &format!(
        "<h2>{}</h2><p class=\"dim\">{}</p><div class=\"row\">{}</div>",
        w.extension,
        w.extension_about,
        button(ctx, "/pair", None, w.pair)
    );
    // who is let in by a key of their own (`door`)
    if let Some(l) = ctx.door.players() {
        b += &format!(
            "<h2>{}</h2><p class=\"dim\">{}</p>",
            w.players, w.players_about
        );
        let l = l.as_array().cloned().unwrap_or_default();
        if l.is_empty() {
            b += &format!("<p class=\"dim\">{}</p>", w.players_none);
        }
        for p in &l {
            let role = if p["role"] == "owner" {
                w.owner
            } else {
                w.guest
            };
            b += &format!(
                "<div class=\"row\"><span class=\"name\">{}</span><span class=\"dim\">{role}, {}</span></div>",
                esc(p["name"].as_str().unwrap_or("?")),
                date(p["since"].as_i64().unwrap_or(0))
            );
        }
        b += &format!("<p><a href=\"/reset\">[{}]</a></p>", w.reset);
    }
    shell(w, "quasar-sink", &b)
}

/// Asks before everybody is forgotten.
fn reset_page(ctx: &Ctx, w: &Words) -> String {
    let name = crate::alias::get().unwrap_or_else(|| ctx.me.to_string());
    let b = format!(
        "<h1>{}</h1><div class=\"ask\"><p>{} <span class=\"site\">{}</span></p><p class=\"dim\">{}</p>\
         <div class=\"row\">{}<a href=\"/\">[{}]</a></div></div>",
        w.reset,
        w.reset_ask,
        esc(&name),
        w.reset_about,
        button(ctx, "/reset", None, w.reset),
        w.back
    );
    shell(w, w.reset, &b)
}

fn allow_page(ctx: &Ctx, w: &Words, origin: &str, path: &str) -> String {
    let back = format!("{origin}{path}");
    let b = format!(
        "<h1>quasar-sink {}</h1><div class=\"ask\"><p>{}</p><p class=\"site\">{}</p><p class=\"dim\">{}</p>\
         <div class=\"row\">{} {}</div></div><p class=\"dim\"><a href=\"/\" style=\"color:#8fd3ff\">{}</a></p>",
        env!("CARGO_PKG_VERSION"),
        w.ask,
        esc(origin),
        w.ask_about,
        button(ctx, "/allow", Some(("back", &back)), w.allow),
        button(ctx, "/deny", Some(("back", &back)), w.deny),
        w.home
    );
    shell(w, "quasar-sink", &b)
}

fn why(w: &Words, code: &str) -> &'static str {
    match code {
        "paired" => w.why_paired,
        "late" => w.why_late,
        "off" => w.why_off,
        "network" | "origin" => w.why_refused,
        _ => w.why_down,
    }
}

/// `YYYY-MM-DD` (UTC) of Unix seconds.
fn date(t: i64) -> String {
    let days = t.div_euclid(86_400);
    // civil from days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

struct Words {
    lang: &'static str,
    sites: &'static str,
    sites_about: &'static str,
    sites_none: &'static str,
    remove: &'static str,
    devices: &'static str,
    devices_about: &'static str,
    devices_none: &'static str,
    forget: &'static str,
    find: &'static str,
    found: &'static str,
    nothing: &'static str,
    extension: &'static str,
    extension_about: &'static str,
    pair: &'static str,
    players: &'static str,
    players_about: &'static str,
    players_none: &'static str,
    owner: &'static str,
    guest: &'static str,
    reset: &'static str,
    reset_ask: &'static str,
    reset_about: &'static str,
    back: &'static str,
    pair_far: &'static str,
    pair_open: &'static str,
    pair_old: &'static str,
    alias: &'static str,
    alias_about: &'static str,
    save: &'static str,
    ask: &'static str,
    ask_about: &'static str,
    allow: &'static str,
    deny: &'static str,
    home: &'static str,
    why_paired: &'static str,
    why_late: &'static str,
    why_off: &'static str,
    why_refused: &'static str,
    why_down: &'static str,
}

fn words(lang: &str) -> &'static Words {
    match lang {
        "uk" => &Words {
            lang: "uk",
            sites: "Сайти",
            sites_about: "Сторінки цих сайтів грають через quasar-sink без розширення браузера. Сайт додається кнопкою «підключити» в смужці вгорі його сторінок.",
            sites_none: "Жодного сайту ще не дозволено.",
            remove: "прибрати",
            devices: "Пристрої в мережі",
            devices_about: "quasar-sink на інших комп'ютерах мережі (Raspberry Pi тощо): сторінка грає на них через цей комп'ютер. Новий пристрій дає ключ протягом години після запуску своєї служби; пізніше нового впускає той, хто вже підключений.",
            devices_none: "Жодного пристрою ще немає.",
            forget: "забути",
            find: "знайти в мережі",
            found: "Знайдено",
            nothing: "нічого",
            extension: "Розширення браузера",
            extension_about: "Розширення бере ключ саме протягом години після запуску служби. Пізніше — ця кнопка відкриває сполучення ще на 10 хвилин.",
            pair: "підключити розширення (10 хвилин)",
            players: "Плеєри зі своїм ключем",
            players_about: "Телефони із застосунком Quasar Player. Впускає й прибирає їх телефон власника.",
            players_none: "Власника ще немає.",
            owner: "власник",
            guest: "гість",
            reset: "скинути підключення",
            reset_ask: "Скинути підключення:",
            reset_about: "Пристрій забуде власника, гостей, браузери й сайти: підключати їх доведеться знову. Налаштування звуку лишаться.",
            back: "назад",
            pair_far: "підключити ще один плеєр",
            pair_open: "10 хвилин чекає на один новий плеєр: натисніть на ньому «знайти» чи «підключити»",
            pair_old: "відмовив: оновіть на ньому quasar-sink (потрібен 0.20.0) або знайдіть пристрій знову",
            alias: "Ім'я в плеєрі",
            alias_about: "Коротке ім'я цього пристрою в плеєрі сайту (наприклад, «Pi» чи «Mac»); порожньо — ім'я з ключа --alias або мережеве.",
            save: "зберегти",
            ask: "Сайт просить доступ до quasar-sink на цьому комп'ютері:",
            ask_about: "Його сторінки зможуть грати на ЦАП і на пристроях у мережі. Дозволяйте лише сайт, яким користуєтеся.",
            allow: "дозволити",
            deny: "відхилити",
            home: "quasar-sink: сайти та пристрої",
            why_paired: "уже сполучений з іншим плеєром: відкрийте підключення з нього (10 хвилин) — у застосунку, на сторінці quasar-sink його комп'ютера чи командою quasar-sink pair на самому пристрої — і шукайте знову",
            why_late: "минула година після запуску служби: відкрийте підключення на 10 хвилин із плеєра, який уже підключено, або командою quasar-sink pair на самому пристрої — і шукайте знову",
            why_off: "видача ключа вимкнена (--no-auto-token)",
            why_refused: "відмовив",
            why_down: "не відповідає",
        },
        "ru" => &Words {
            lang: "ru",
            sites: "Сайты",
            sites_about: "Страницы этих сайтов играют через quasar-sink без расширения браузера. Сайт добавляется кнопкой «подключить» в полоске вверху его страниц.",
            sites_none: "Ни одного сайта ещё не разрешено.",
            remove: "убрать",
            devices: "Устройства в сети",
            devices_about: "quasar-sink на других компьютерах сети (Raspberry Pi и т. п.): страница играет на них через этот компьютер. Новое устройство даёт ключ в течение часа после запуска своей службы; позже нового впускает тот, кто уже подключён.",
            devices_none: "Ни одного устройства ещё нет.",
            forget: "забыть",
            find: "найти в сети",
            found: "Найдено",
            nothing: "ничего",
            extension: "Расширение браузера",
            extension_about: "Расширение берёт ключ само в течение часа после запуска службы. Позже — эта кнопка открывает сопряжение ещё на 10 минут.",
            pair: "подключить расширение (10 минут)",
            players: "Плееры со своим ключом",
            players_about: "Телефоны с приложением Quasar Player. Впускает и убирает их телефон владельца.",
            players_none: "Владельца ещё нет.",
            owner: "владелец",
            guest: "гость",
            reset: "сбросить подключения",
            reset_ask: "Сбросить подключения:",
            reset_about: "Устройство забудет владельца, гостей, браузеры и сайты: подключать их придётся заново. Настройки звука останутся.",
            back: "назад",
            pair_far: "подключить ещё один плеер",
            pair_open: "10 минут ждёт один новый плеер: нажмите на нём «найти» или «подключить»",
            pair_old: "отказал: обновите на нём quasar-sink (нужен 0.20.0) или найдите устройство снова",
            alias: "Имя в плеере",
            alias_about: "Короткое имя этого устройства в плеере сайта (например, «Pi» или «Mac»); пусто — имя по ключу --alias или сетевое.",
            save: "сохранить",
            ask: "Сайт просит доступ к quasar-sink на этом компьютере:",
            ask_about: "Его страницы смогут играть на ЦАП и на устройствах в сети. Разрешайте только сайт, которым пользуетесь.",
            allow: "разрешить",
            deny: "отклонить",
            home: "quasar-sink: сайты и устройства",
            why_paired: "уже сопряжено с другим плеером: откройте подключение из него (10 минут) — в приложении, на странице quasar-sink его компьютера или командой quasar-sink pair на самом устройстве — и ищите снова",
            why_late: "прошёл час после запуска службы: откройте подключение на 10 минут из плеера, который уже подключён, или командой quasar-sink pair на самом устройстве — и ищите снова",
            why_off: "выдача ключа выключена (--no-auto-token)",
            why_refused: "отказал",
            why_down: "не отвечает",
        },
        _ => &Words {
            lang: "en",
            sites: "Sites",
            sites_about: "Pages of these sites play through quasar-sink without the browser extension. A site is added by the \"connect\" button in the strip at the top of its pages.",
            sites_none: "No site allowed yet.",
            remove: "remove",
            devices: "Devices in the network",
            devices_about: "quasar-sink on other computers of the network (a Raspberry Pi and the like): a page plays there through this computer. A new device gives its key within an hour of its service's start; later, whoever is connected to it lets the next one in.",
            devices_none: "No device yet.",
            forget: "forget",
            find: "find in the network",
            found: "Found",
            nothing: "nothing",
            extension: "Browser extension",
            extension_about: "The extension takes its key by itself within an hour of the service's start. Later, this button opens pairing for 10 more minutes.",
            pair: "pair the extension (10 minutes)",
            players: "Players with a key of their own",
            players_about: "Phones with the Quasar Player app. The owner's phone lets them in and removes them.",
            players_none: "No owner yet.",
            owner: "owner",
            guest: "guest",
            reset: "reset the connections",
            reset_ask: "Reset the connections:",
            reset_about: "The device will forget its owner, the guests, the browsers and the sites: they will have to be connected anew. The settings of the sound stay.",
            back: "back",
            pair_far: "let one more player in",
            pair_open: "waits 10 minutes for one new player: press \"find\" or \"connect\" on it",
            pair_old: "refused: update quasar-sink there (0.20.0 is needed), or find the device again",
            alias: "Name in the player",
            alias_about: "A short name of this device in the site's player (\"Pi\" or \"Mac\", say); empty: the name of the key --alias, or the network one.",
            save: "save",
            ask: "A site asks for quasar-sink on this computer:",
            ask_about: "Its pages will be able to play on the DAC and on the devices in the network. Allow only a site you use.",
            allow: "allow",
            deny: "deny",
            home: "quasar-sink: sites and devices",
            why_paired: "paired with another player already: open the connection from it (10 minutes) — in the app, on the quasar-sink page of its computer, or with quasar-sink pair on the device itself — and look again",
            why_late: "an hour has passed since its service started: open the connection for 10 minutes from a player connected before, or with quasar-sink pair on the device itself — and look again",
            why_off: "it gives no key by itself (--no-auto-token)",
            why_refused: "refused",
            why_down: "not answering",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_addresses() {
        assert_eq!(
            page_url("https://Radio.example.org/podcast/a/"),
            Some(("https://radio.example.org".into(), "/podcast/a/".into()))
        );
        assert_eq!(
            page_url("https://radio.example.org"),
            Some(("https://radio.example.org".into(), "/".into()))
        );
        for bad in [
            "javascript:alert(1)",
            "http://radio.example.org/",
            "https://radio.example.org/a\"b",
            "https://radio.example.org/a b",
            "https://user@radio.example.org/",
            "//radio.example.org/",
        ] {
            assert!(page_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn forms_decoded() {
        assert_eq!(decode("a%20b+c%2F"), "a b c/");
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz"), "%zz");
    }

    #[test]
    fn languages() {
        assert_eq!(language("uk-UA,uk;q=0.9,en;q=0.8"), "uk");
        assert_eq!(language("de-DE,ru;q=0.5"), "ru");
        assert_eq!(language("de"), "en");
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_797_465_600), "2026-12-17");
    }
}
