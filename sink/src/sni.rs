//! Linux with a desktop: the service with an icon in the desktop's tray (`quasar-sink tray`,
//! started at login by an XDG autostart entry). As on Windows and macOS (tray.rs,
//! menubar.rs): the icon's tip and menu say what the service does, the menu pairs a browser
//! again, opens the log, starts it at login or not, and quits. One per user (a lock beside
//! the token). The icon is a StatusNotifierItem (KDE, XFCE, Cinnamon, LXQt, GNOME with the
//! AppIndicator extension, waybar …) with a com.canonical.dbusmenu menu, over the session's
//! D-Bus — spoken here, a few hundred lines, no library. Without a session bus (a Raspberry
//! Pi without a screen, a service of the system) — the service alone; with one but no tray
//! yet (the panel starts after us at login) — the icon comes when the tray does.
#![allow(unsafe_code)] // getuid, dup2 and the environment before the threads

use crate::status::{self, Status};
use anyhow::{Context, Result, bail};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const DBUS: &str = "org.freedesktop.DBus";
/// A method's answer not wanted (a header flag).
const NO_REPLY: u8 = 1;
/// The largest message taken (the bus's own limit is 128 MiB; ours are small).
const MAX_MESSAGE: usize = 1 << 20;

/// The picture, as the extension's PNGs give it, in raw RGBA (made by
/// `magick sink/extension/icons/<n>.png -depth 8 rgba:sink/src/icons/<n>.rgba`).
const ICONS: [(i32, &[u8]); 3] = [
    (16, include_bytes!("icons/16.rgba")),
    (32, include_bytes!("icons/32.rgba")),
    (48, include_bytes!("icons/48.rgba")),
];

// --- the wire: D-Bus marshalling, little-endian ---------------------------------------------

/// A message being written: alignment counts from its start (the body starts on 8).
struct W(Vec<u8>);

impl W {
    fn pad(&mut self, n: usize) {
        while !self.0.len().is_multiple_of(n) {
            self.0.push(0);
        }
    }
    fn y(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u(&mut self, v: u32) {
        self.pad(4);
        self.0.extend(v.to_le_bytes());
    }
    fn i(&mut self, v: i32) {
        self.u(v as u32);
    }
    fn b(&mut self, v: bool) {
        self.u(u32::from(v));
    }
    fn s(&mut self, v: &str) {
        self.u(v.len() as u32);
        self.0.extend(v.as_bytes());
        self.0.push(0);
    }
    fn g(&mut self, v: &str) {
        self.0.push(v.len() as u8);
        self.0.extend(v.as_bytes());
        self.0.push(0);
    }
    /// An array of elements aligned on `align`, written by `f`.
    fn a(&mut self, align: usize, f: impl FnOnce(&mut W)) {
        self.pad(4);
        let at = self.0.len();
        self.u(0);
        self.pad(align);
        let start = self.0.len();
        f(self);
        let len = (self.0.len() - start) as u32;
        self.0[at..at + 4].copy_from_slice(&len.to_le_bytes());
    }
    /// A struct or a dict entry begins.
    fn st(&mut self) {
        self.pad(8);
    }
    fn v(&mut self, sig: &str, f: impl FnOnce(&mut W)) {
        self.g(sig);
        f(self);
    }
}

/// A header field's value.
enum F<'a> {
    O(&'a str),
    S(&'a str),
    U(u32),
}

/// A whole message: its kind (1 call, 2 answer, 3 error, 4 signal), flags, serial, header
/// fields (code, value), body signature and body.
fn message(
    kind: u8,
    flags: u8,
    serial: u32,
    fields: &[(u8, F)],
    sig: &str,
    body: impl FnOnce(&mut W),
) -> Vec<u8> {
    let mut w = W(Vec::with_capacity(256));
    w.0.extend([b'l', kind, flags, 1, 0, 0, 0, 0]);
    w.0.extend(serial.to_le_bytes());
    w.a(8, |w| {
        let field = |w: &mut W, code: u8, f: &F| {
            w.st();
            w.y(code);
            match f {
                F::O(o) => w.v("o", |w| w.s(o)),
                F::S(s) => w.v("s", |w| w.s(s)),
                F::U(u) => w.v("u", |w| w.u(*u)),
            }
        };
        for (code, f) in fields {
            field(w, *code, f);
        }
        if !sig.is_empty() {
            w.st();
            w.y(8);
            w.v("g", |w| w.g(sig));
        }
    });
    w.pad(8);
    let start = w.0.len();
    body(&mut w);
    let len = (w.0.len() - start) as u32;
    w.0[4..8].copy_from_slice(&len.to_le_bytes());
    w.0
}

/// A message being read; `None` — it is malformed.
struct R<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> R<'a> {
    fn pad(&mut self, n: usize) -> Option<()> {
        self.p = self.p.div_ceil(n) * n;
        (self.p <= self.b.len()).then_some(())
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    fn y(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u(&mut self) -> Option<u32> {
        self.pad(4)?;
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i(&mut self) -> Option<i32> {
        Some(self.u()? as i32)
    }
    fn s(&mut self) -> Option<&'a str> {
        let n = self.u()? as usize;
        let s = self.take(n + 1)?;
        std::str::from_utf8(&s[..n]).ok()
    }
    fn g(&mut self) -> Option<&'a str> {
        let n = usize::from(self.y()?);
        let s = self.take(n + 1)?;
        std::str::from_utf8(&s[..n]).ok()
    }
    /// Skips one value of the complete type at `sig[*at..]`, `*at` moved past it.
    fn skip(&mut self, sig: &[u8], at: &mut usize) -> Option<()> {
        let c = *sig.get(*at)?;
        *at += 1;
        match c {
            b'y' => {
                self.take(1)?;
            }
            b'n' | b'q' => {
                self.pad(2)?;
                self.take(2)?;
            }
            b'b' | b'i' | b'u' | b'h' => {
                self.u()?;
            }
            b'x' | b't' | b'd' => {
                self.pad(8)?;
                self.take(8)?;
            }
            b's' | b'o' => {
                self.s()?;
            }
            b'g' => {
                self.g()?;
            }
            b'v' => {
                let inner = self.g()?.as_bytes();
                self.skip(inner, &mut 0)?;
            }
            b'a' => {
                let n = self.u()? as usize;
                self.pad(align(*sig.get(*at)?))?;
                self.take(n)?;
                *at = end(sig, *at)?;
            }
            b'(' | b'{' => {
                self.pad(8)?;
                let close = if c == b'(' { b')' } else { b'}' };
                while *sig.get(*at)? != close {
                    self.skip(sig, at)?;
                }
                *at += 1;
            }
            _ => return None,
        }
        Some(())
    }
}

fn align(c: u8) -> usize {
    match c {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 4,
    }
}

/// Where the complete type at `sig[at..]` ends.
fn end(sig: &[u8], at: usize) -> Option<usize> {
    match *sig.get(at)? {
        b'a' => end(sig, at + 1),
        c @ (b'(' | b'{') => {
            let close = if c == b'(' { b')' } else { b'}' };
            let mut p = at + 1;
            while *sig.get(p)? != close {
                p = end(sig, p)?;
            }
            Some(p + 1)
        }
        _ => Some(at + 1),
    }
}

/// A message read: what is needed of its header, and its bytes (the body from `body`).
struct Msg {
    kind: u8,
    flags: u8,
    serial: u32,
    path: String,
    iface: String,
    member: String,
    sender: String,
    sig: String,
    reply: Option<u32>,
    bytes: Vec<u8>,
    body: usize,
}

impl Msg {
    fn parse(bytes: Vec<u8>) -> Option<Msg> {
        let mut r = R { b: &bytes, p: 12 };
        let (kind, flags) = (bytes[1], bytes[2]);
        let serial = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
        let n = r.u()? as usize;
        r.pad(8)?;
        let stop = r.p + n;
        let mut m = Msg {
            kind,
            flags,
            serial,
            path: String::new(),
            iface: String::new(),
            member: String::new(),
            sender: String::new(),
            sig: String::new(),
            reply: None,
            body: 0,
            bytes: Vec::new(),
        };
        while r.p < stop {
            r.pad(8)?;
            let code = r.y()?;
            let sig = r.g()?;
            match (code, sig) {
                (1, "o") => m.path = r.s()?.into(),
                (2, "s") => m.iface = r.s()?.into(),
                (3, "s") => m.member = r.s()?.into(),
                (7, "s") => m.sender = r.s()?.into(),
                (8, "g") => m.sig = r.g()?.into(),
                (5, "u") => m.reply = Some(r.u()?),
                _ => r.skip(sig.as_bytes(), &mut 0)?,
            }
        }
        r.p = stop;
        r.pad(8)?;
        m.body = r.p;
        m.bytes = bytes;
        Some(m)
    }

    fn args(&self) -> R<'_> {
        R {
            b: &self.bytes,
            p: self.body,
        }
    }
}

// --- the bus ----------------------------------------------------------------------------

struct Bus {
    s: UnixStream,
    serial: u32,
    inbox: Vec<u8>,
}

/// The session bus's socket, from `DBUS_SESSION_BUS_ADDRESS` (`unix:path=…` or
/// `unix:abstract=…`), else `$XDG_RUNTIME_DIR/bus`.
fn socket() -> Result<UnixStream> {
    if let Ok(all) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        for addr in all.split(';') {
            let Some(keys) = addr.strip_prefix("unix:") else {
                continue;
            };
            for kv in keys.split(',') {
                if let Some(p) = kv.strip_prefix("path=") {
                    return UnixStream::connect(unescape(p)).context("D-Bus: сокет сессии");
                }
                if let Some(name) = kv.strip_prefix("abstract=") {
                    use std::os::linux::net::SocketAddrExt;
                    let a = std::os::unix::net::SocketAddr::from_abstract_name(unescape(name))?;
                    return UnixStream::connect_addr(&a).context("D-Bus: сокет сессии");
                }
            }
        }
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("D-Bus: нет шины сессии")?;
    UnixStream::connect(Path::new(&dir).join("bus")).context("D-Bus: нет шины сессии")
}

/// An address's value, its `%xx` escapes undone.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Bus {
    fn connect() -> Result<Bus> {
        let mut s = socket()?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        // SAFETY: no arguments
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        s.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = Vec::new();
        let mut one = [0u8; 1];
        while !line.ends_with(b"\r\n") {
            if s.read(&mut one)? == 0 || line.len() > 512 {
                bail!("D-Bus: шина закрылась при входе");
            }
            line.push(one[0]);
        }
        if !line.starts_with(b"OK ") {
            bail!("D-Bus: вход не принят");
        }
        s.write_all(b"BEGIN\r\n")?;
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        Ok(Bus {
            s,
            serial: 0,
            inbox: Vec::new(),
        })
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    fn send(&mut self, m: &[u8]) -> Result<()> {
        self.s.write_all(m).context("D-Bus: запись")
    }

    /// A method call: its serial.
    fn call(
        &mut self,
        dest: &str,
        path: &str,
        iface: &str,
        member: &str,
        sig: &str,
        body: impl FnOnce(&mut W),
    ) -> Result<u32> {
        let serial = self.next_serial();
        let m = message(
            1,
            0,
            serial,
            &[
                (1, F::O(path)),
                (2, F::S(iface)),
                (3, F::S(member)),
                (6, F::S(dest)),
            ],
            sig,
            body,
        );
        self.send(&m)?;
        Ok(serial)
    }

    fn signal(
        &mut self,
        path: &str,
        iface: &str,
        member: &str,
        sig: &str,
        body: impl FnOnce(&mut W),
    ) -> Result<()> {
        let serial = self.next_serial();
        let m = message(
            4,
            NO_REPLY,
            serial,
            &[(1, F::O(path)), (2, F::S(iface)), (3, F::S(member))],
            sig,
            body,
        );
        self.send(&m)
    }

    fn reply(&mut self, to: &Msg, sig: &str, body: impl FnOnce(&mut W)) -> Result<()> {
        if to.flags & NO_REPLY != 0 {
            return Ok(());
        }
        let serial = self.next_serial();
        let m = message(
            2,
            NO_REPLY,
            serial,
            &[(5, F::U(to.serial)), (6, F::S(&to.sender))],
            sig,
            body,
        );
        self.send(&m)
    }

    fn error(&mut self, to: &Msg, name: &str, text: &str) -> Result<()> {
        if to.flags & NO_REPLY != 0 {
            return Ok(());
        }
        let serial = self.next_serial();
        let m = message(
            3,
            NO_REPLY,
            serial,
            &[(4, F::S(name)), (5, F::U(to.serial)), (6, F::S(&to.sender))],
            "s",
            |w| w.s(text),
        );
        self.send(&m)
    }

    /// The next message; `None` — none within a second.
    fn next(&mut self) -> Result<Option<Msg>> {
        loop {
            if self.inbox.len() >= 16 {
                if self.inbox[0] != b'l' {
                    bail!("D-Bus: сообщение не в little-endian");
                }
                let body = u32::from_le_bytes(self.inbox[4..8].try_into()?) as usize;
                let fields = u32::from_le_bytes(self.inbox[12..16].try_into()?) as usize;
                let total = (16 + fields).div_ceil(8) * 8 + body;
                if total > MAX_MESSAGE {
                    bail!("D-Bus: сообщение в {total} байт");
                }
                if self.inbox.len() >= total {
                    let rest = self.inbox.split_off(total);
                    let bytes = std::mem::replace(&mut self.inbox, rest);
                    match Msg::parse(bytes) {
                        Some(m) => return Ok(Some(m)),
                        None => bail!("D-Bus: сообщение не разобрать"),
                    }
                }
            }
            let mut buf = [0u8; 8192];
            match self.s.read(&mut buf) {
                Ok(0) => bail!("D-Bus: шина закрылась"),
                Ok(n) => self.inbox.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e).context("D-Bus: чтение"),
            }
        }
    }
}

// --- the icon ---------------------------------------------------------------------------

/// The menu's items: their ids in dbusmenu.
const VERSION: i32 = 1;
const STATE: i32 = 2;
const PAIR: i32 = 4;
const LOG: i32 = 5;
const AT_LOGIN: i32 = 6;
const QUIT: i32 = 8;
const PAGE: i32 = 9;
const ITEMS: [i32; 9] = [VERSION, STATE, 3, PAGE, PAIR, LOG, AT_LOGIN, 7, QUIT];

struct Tray {
    bus: Bus,
    name: String,
    words: &'static status::Words,
    now: String,
    revision: u32,
}

/// A menu item's property value.
enum Val {
    S(String),
    B(bool),
    I(i32),
}

impl Val {
    fn put(&self, w: &mut W) {
        match self {
            Val::S(s) => w.v("s", |w| w.s(s)),
            Val::B(b) => w.v("b", |w| w.b(*b)),
            Val::I(i) => w.v("i", |w| w.i(*i)),
        }
    }
}

/// An `as` argument.
fn strings<'a>(a: &mut R<'a>) -> Vec<&'a str> {
    let mut out = Vec::new();
    if let Some(n) = a.u() {
        let stop = a.p + n as usize;
        while a.p < stop {
            match a.s() {
                Some(s) => out.push(s),
                None => break,
            }
        }
    }
    out
}

/// A label for dbusmenu: `_` there marks the access key.
fn label(s: &str) -> String {
    s.replace('_', "__")
}

impl Tray {
    /// One item's properties (`names` empty — all).
    fn props(&self, id: i32, names: &[&str]) -> Vec<(&'static str, Val)> {
        let mut all = Vec::new();
        match id {
            0 => all.push(("children-display", Val::S("submenu".into()))),
            3 | 7 => all.push(("type", Val::S("separator".into()))),
            _ => {
                let l = match id {
                    VERSION => status::version(),
                    STATE => self.now.clone(),
                    PAIR => self.words.pair.into(),
                    PAGE => self.words.page.into(),
                    LOG => self.words.log.into(),
                    AT_LOGIN => self.words.at_sign_in.into(),
                    _ => self.words.quit.into(),
                };
                all.push(("label", Val::S(label(&l))));
                if matches!(id, VERSION | STATE) {
                    all.push(("enabled", Val::B(false)));
                }
                if id == AT_LOGIN {
                    all.push(("toggle-type", Val::S("checkmark".into())));
                    all.push(("toggle-state", Val::I(i32::from(at_login()))));
                }
            }
        }
        all.retain(|(k, _)| names.is_empty() || names.contains(k));
        all
    }

    fn dict(w: &mut W, props: &[(&str, Val)]) {
        w.a(8, |w| {
            for (k, v) in props {
                w.st();
                w.s(k);
                v.put(w);
            }
        });
    }

    /// The layout under `parent`: `(ia{sv}av)`.
    fn layout(&self, w: &mut W, id: i32, names: &[&str]) {
        w.st();
        w.i(id);
        Self::dict(w, &self.props(id, names));
        w.a(1, |w| {
            if id == 0 {
                for child in ITEMS {
                    w.v("(ia{sv}av)", |w| self.layout(w, child, names));
                }
            }
        });
    }

    fn pixmaps(w: &mut W) {
        w.a(8, |w| {
            for (n, rgba) in ICONS {
                w.st();
                w.i(n);
                w.i(n);
                // ARGB32 in network byte order
                w.a(1, |w| {
                    for p in rgba.as_chunks::<4>().0 {
                        w.0.extend([p[3], p[0], p[1], p[2]]);
                    }
                });
            }
        });
    }

    /// The item's property `name` as a variant; `false` — no such.
    fn item_prop(&self, w: &mut W, name: &str) -> bool {
        match name {
            "Category" => w.v("s", |w| w.s("Hardware")),
            "Id" | "Title" => w.v("s", |w| w.s("quasar-sink")),
            "Status" => w.v("s", |w| w.s("Active")),
            "IconName" | "OverlayIconName" | "AttentionIconName" | "AttentionMovieName"
            | "IconThemePath" => w.v("s", |w| w.s("")),
            "IconPixmap" => w.v("a(iiay)", Self::pixmaps),
            "OverlayIconPixmap" | "AttentionIconPixmap" => w.v("a(iiay)", |w| w.a(8, |_| {})),
            "ToolTip" => w.v("(sa(iiay)ss)", |w| {
                w.st();
                w.s("");
                w.a(8, |_| {});
                w.s("quasar-sink");
                w.s(&self.now);
            }),
            "ItemIsMenu" => w.v("b", |w| w.b(true)),
            "Menu" => w.v("o", |w| w.s(MENU)),
            _ => return false,
        }
        true
    }

    fn menu_prop(w: &mut W, name: &str) -> bool {
        match name {
            "Version" => w.v("u", |w| w.u(3)),
            "TextDirection" => w.v("s", |w| w.s("ltr")),
            "Status" => w.v("s", |w| w.s("normal")),
            "IconThemePath" => w.v("as", |w| w.a(4, |_| {})),
            _ => return false,
        }
        true
    }

    const ITEM_PROPS: [&str; 14] = [
        "Category",
        "Id",
        "Title",
        "Status",
        "IconName",
        "IconPixmap",
        "OverlayIconName",
        "OverlayIconPixmap",
        "AttentionIconName",
        "AttentionIconPixmap",
        "AttentionMovieName",
        "ToolTip",
        "ItemIsMenu",
        "Menu",
    ];
    const MENU_PROPS: [&str; 4] = ["Version", "TextDirection", "Status", "IconThemePath"];

    fn introspect(path: &str) -> String {
        let common = r#"<interface name="org.freedesktop.DBus.Introspectable"><method name="Introspect"><arg type="s" direction="out"/></method></interface><interface name="org.freedesktop.DBus.Properties"><method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method><method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method></interface>"#;
        let own = match path {
            ITEM => {
                r#"<interface name="org.kde.StatusNotifierItem"><method name="Activate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method><method name="SecondaryActivate"><arg type="i" direction="in"/><arg type="i" direction="in"/></method><method name="ContextMenu"><arg type="i" direction="in"/><arg type="i" direction="in"/></method><method name="Scroll"><arg type="i" direction="in"/><arg type="s" direction="in"/></method><signal name="NewToolTip"/><property name="Category" type="s" access="read"/><property name="Id" type="s" access="read"/><property name="Title" type="s" access="read"/><property name="Status" type="s" access="read"/><property name="IconName" type="s" access="read"/><property name="IconPixmap" type="a(iiay)" access="read"/><property name="ToolTip" type="(sa(iiay)ss)" access="read"/><property name="ItemIsMenu" type="b" access="read"/><property name="Menu" type="o" access="read"/></interface>"#
            }
            MENU => {
                r#"<interface name="com.canonical.dbusmenu"><method name="GetLayout"><arg type="i" direction="in"/><arg type="i" direction="in"/><arg type="as" direction="in"/><arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method><method name="GetGroupProperties"><arg type="ai" direction="in"/><arg type="as" direction="in"/><arg type="a(ia{sv})" direction="out"/></method><method name="GetProperty"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method><method name="Event"><arg type="i" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/><arg type="u" direction="in"/></method><method name="EventGroup"><arg type="a(isvu)" direction="in"/><arg type="ai" direction="out"/></method><method name="AboutToShow"><arg type="i" direction="in"/><arg type="b" direction="out"/></method><method name="AboutToShowGroup"><arg type="ai" direction="in"/><arg type="ai" direction="out"/><arg type="ai" direction="out"/></method><signal name="LayoutUpdated"><arg type="u"/><arg type="i"/></signal><property name="Version" type="u" access="read"/><property name="TextDirection" type="s" access="read"/><property name="Status" type="s" access="read"/><property name="IconThemePath" type="as" access="read"/></interface>"#
            }
            _ => "",
        };
        format!(
            r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd"><node>{common}{own}</node>"#
        )
    }

    /// A menu item clicked.
    fn clicked(&mut self, id: i32) -> Result<()> {
        match id {
            PAIR => {
                crate::serve::pair_again();
            }
            PAGE => {
                let _ = std::process::Command::new("xdg-open")
                    .arg(crate::page::url())
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            LOG => {
                let _ = std::process::Command::new("xdg-open")
                    .arg(log_file())
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            AT_LOGIN => {
                if let Err(e) = set_at_login(!at_login()) {
                    qlog::warn!("{e:#}");
                }
                self.changed()?;
            }
            QUIT => {
                qlog::info!("значок: выход");
                std::process::exit(0);
            }
            _ => {}
        }
        Ok(())
    }

    /// The menu changed: hosts read the layout again.
    fn changed(&mut self) -> Result<()> {
        self.revision += 1;
        let rev = self.revision;
        self.bus
            .signal(MENU, "com.canonical.dbusmenu", "LayoutUpdated", "ui", |w| {
                w.u(rev);
                w.i(0);
            })
    }

    /// A method called on us: answered with a body built first (it starts on 8, as a body
    /// does, so its alignment holds).
    fn answer(&mut self, m: &Msg) -> Result<()> {
        let mut a = m.args();
        let mut w = W(Vec::new());
        let bad = "org.freedesktop.DBus.Error.InvalidArgs";
        let unknown = "org.freedesktop.DBus.Error.UnknownProperty";
        let mut clicks = Vec::new();
        let sig = match (m.path.as_str(), m.iface.as_str(), m.member.as_str()) {
            (_, "org.freedesktop.DBus.Peer", "Ping") => "",
            (p @ (ITEM | MENU | "/"), "org.freedesktop.DBus.Introspectable", "Introspect") => {
                if p == "/" {
                    w.s(r#"<node><node name="StatusNotifierItem"/><node name="MenuBar"/></node>"#);
                } else {
                    w.s(&Self::introspect(p));
                }
                "s"
            }
            (p @ (ITEM | MENU), "org.freedesktop.DBus.Properties", "Get") => {
                let (Some(_), Some(name)) = (a.s(), a.s()) else {
                    return self.bus.error(m, bad, "Get(ss)");
                };
                let known = if p == ITEM {
                    self.item_prop(&mut w, name)
                } else {
                    Self::menu_prop(&mut w, name)
                };
                if !known {
                    return self.bus.error(m, unknown, name);
                }
                "v"
            }
            (p @ (ITEM | MENU), "org.freedesktop.DBus.Properties", "GetAll") => {
                let names: &[&str] = if p == ITEM {
                    &Self::ITEM_PROPS
                } else {
                    &Self::MENU_PROPS
                };
                w.a(8, |w| {
                    for n in names {
                        w.st();
                        w.s(n);
                        if p == ITEM {
                            self.item_prop(w, n);
                        } else {
                            Self::menu_prop(w, n);
                        }
                    }
                });
                "a{sv}"
            }
            (ITEM, "org.kde.StatusNotifierItem", _) => "",
            (MENU, "com.canonical.dbusmenu", "GetLayout") => {
                let (Some(parent), Some(_depth)) = (a.i(), a.i()) else {
                    return self.bus.error(m, bad, "GetLayout(iias)");
                };
                let names = strings(&mut a);
                w.u(self.revision);
                self.layout(&mut w, parent, &names);
                "u(ia{sv}av)"
            }
            (MENU, "com.canonical.dbusmenu", "GetGroupProperties") => {
                let mut ids = Vec::new();
                if let Some(n) = a.u() {
                    let stop = a.p + n as usize;
                    while a.p < stop {
                        match a.i() {
                            Some(i) => ids.push(i),
                            None => break,
                        }
                    }
                }
                let names = strings(&mut a);
                if ids.is_empty() {
                    ids = std::iter::once(0).chain(ITEMS).collect();
                }
                w.a(8, |w| {
                    for id in ids.iter().filter(|i| **i == 0 || ITEMS.contains(i)) {
                        w.st();
                        w.i(*id);
                        Self::dict(w, &self.props(*id, &names));
                    }
                });
                "a(ia{sv})"
            }
            (MENU, "com.canonical.dbusmenu", "GetProperty") => {
                let (Some(id), Some(name)) = (a.i(), a.s()) else {
                    return self.bus.error(m, bad, "GetProperty(is)");
                };
                let Some((_, v)) = self.props(id, &[name]).into_iter().next() else {
                    return self.bus.error(m, unknown, name);
                };
                v.put(&mut w);
                "v"
            }
            (MENU, "com.canonical.dbusmenu", "Event") => {
                let (Some(id), Some(event)) = (a.i(), a.s()) else {
                    return self.bus.error(m, bad, "Event(isvu)");
                };
                if event == "clicked" {
                    clicks.push(id);
                }
                ""
            }
            (MENU, "com.canonical.dbusmenu", "EventGroup") => {
                if let Some(n) = a.u()
                    && a.pad(8).is_some()
                {
                    let stop = a.p + n as usize;
                    while a.p < stop {
                        let _ = a.pad(8);
                        let (Some(id), Some(event)) = (a.i(), a.s()) else {
                            break;
                        };
                        if event == "clicked" {
                            clicks.push(id);
                        }
                        if a.skip(b"vu", &mut 0)
                            .and_then(|_| a.skip(b"vu", &mut 1))
                            .is_none()
                        {
                            break;
                        }
                    }
                }
                w.a(4, |_| {});
                "ai"
            }
            (MENU, "com.canonical.dbusmenu", "AboutToShow") => {
                w.b(false);
                "b"
            }
            (MENU, "com.canonical.dbusmenu", "AboutToShowGroup") => {
                w.a(4, |_| {});
                w.a(4, |_| {});
                "aiai"
            }
            _ => {
                return self.bus.error(
                    m,
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    &format!("{} {}.{}", m.path, m.iface, m.member),
                );
            }
        };
        self.bus
            .reply(m, sig, |out| out.0.extend_from_slice(&w.0))?;
        for id in clicks {
            self.clicked(id)?;
        }
        Ok(())
    }

    /// The watcher told of us (again: when the tray starts anew).
    fn register(&mut self) -> Result<()> {
        let name = self.name.clone();
        self.bus.call(
            WATCHER,
            "/StatusNotifierWatcher",
            WATCHER,
            "RegisterStatusNotifierItem",
            "s",
            |w| w.s(&name),
        )?;
        qlog::info!("значок в трее");
        Ok(())
    }

    /// Waits for the answer to `serial`, answering calls meanwhile: its body's first `b`.
    fn wait_bool(&mut self, serial: u32) -> Result<bool> {
        for _ in 0..10 {
            while let Some(m) = self.bus.next()? {
                match m.kind {
                    1 => self.answer(&m)?,
                    2 if m.reply == Some(serial) => {
                        return Ok(m.args().u().is_some_and(|v| v != 0));
                    }
                    3 if m.reply == Some(serial) => return Ok(false),
                    _ => {}
                }
            }
        }
        bail!("D-Bus: шина не ответила")
    }

    fn run(mut self) -> Result<()> {
        self.bus
            .call(DBUS, "/org/freedesktop/DBus", DBUS, "Hello", "", |_| {})?;
        let name = self.name.clone();
        self.bus.call(
            DBUS,
            "/org/freedesktop/DBus",
            DBUS,
            "RequestName",
            "su",
            |w| {
                w.s(&name);
                w.u(4); // do not queue
            },
        )?;
        let rule = format!(
            "type='signal',sender='{DBUS}',interface='{DBUS}',member='NameOwnerChanged',arg0='{WATCHER}'"
        );
        self.bus
            .call(DBUS, "/org/freedesktop/DBus", DBUS, "AddMatch", "s", |w| {
                w.s(&rule)
            })?;
        let ask = self.bus.call(
            DBUS,
            "/org/freedesktop/DBus",
            DBUS,
            "NameHasOwner",
            "s",
            |w| w.s(WATCHER),
        )?;
        if self.wait_bool(ask)? {
            self.register()?;
        } else {
            qlog::info!("значок появится, когда появится трей");
        }
        loop {
            while let Some(m) = self.bus.next()? {
                match m.kind {
                    1 => self.answer(&m)?,
                    // the tray started (again): it is told of us
                    4 if m.member == "NameOwnerChanged" => {
                        let mut a = m.args();
                        if a.s() == Some(WATCHER)
                            && a.s().is_some()
                            && a.s().is_some_and(|new| !new.is_empty())
                        {
                            self.register()?;
                        }
                    }
                    _ => {}
                }
            }
            // the state follows the service: checked once a second, told when it changed
            let now = status::line(&status::get(), self.words);
            if now != self.now {
                self.now = now;
                self.bus
                    .signal(ITEM, "org.kde.StatusNotifierItem", "NewToolTip", "", |_| {})?;
                self.changed()?;
            }
        }
    }
}

// --- the rest: language, files, start at login ------------------------------------------

/// The language of the menu: the session's (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`).
fn lang() -> &'static str {
    let l = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    if l.starts_with("uk") {
        "uk"
    } else if l.starts_with("ru") {
        "ru"
    } else {
        "en"
    }
}

fn home(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(default)))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The user's token: `~/.config/quasar-sink/token` (as the browser's host finds it).
pub fn token_file() -> String {
    home("XDG_CONFIG_HOME", ".config")
        .join("quasar-sink/token")
        .to_string_lossy()
        .into_owned()
}

/// The log: `~/.local/state/quasar-sink/quasar-sink.log`.
fn log_file() -> PathBuf {
    home("XDG_STATE_HOME", ".local/state").join("quasar-sink/quasar-sink.log")
}

fn autostart() -> PathBuf {
    home("XDG_CONFIG_HOME", ".config").join("autostart/quasar-sink.desktop")
}

fn at_login() -> bool {
    autostart().exists()
}

/// Started at login (`on`: an XDG autostart entry for `tray`) or not.
fn set_at_login(on: bool) -> Result<()> {
    let path = autostart();
    if !on {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().context("путь программы")?;
    let quoted: String = exe
        .to_string_lossy()
        .chars()
        .flat_map(|c| match c {
            '"' | '`' | '$' | '\\' => vec!['\\', c],
            '\n' | '\r' => vec![],
            c => vec![c],
        })
        .collect();
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=quasar-sink\n\
         Comment=Bit-perfect player output: the site's sound straight to a DAC\n\
         Exec=\"{quoted}\" tray\nIcon=audio-card\nTerminal=false\nNoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, text).with_context(|| format!("{}: не пишется", path.display()))
}

/// Started without a terminal (at login): the log goes to its file, without colours
/// (older than 4 MB — kept as `.log.1`). Before any thread and any line of the log.
fn log_to_file() {
    use std::io::IsTerminal;
    if std::io::stderr().is_terminal() {
        return;
    }
    let path = log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 4 << 20) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    use std::os::fd::AsRawFd;
    // SAFETY: two open descriptors; no other thread yet (the environment is changed alone)
    unsafe {
        libc::dup2(f.as_raw_fd(), 2);
        std::env::set_var("NO_COLOR", "1");
    }
}

pub fn run(o: crate::serve::Options, token_file: &str) -> Result<()> {
    log_to_file();
    if !status::alone(token_file)? {
        qlog::info!("значок уже есть");
        return Ok(());
    }
    if std::fs::metadata(token_file).is_err() {
        if let Some(dir) = Path::new(token_file).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::serve::write_token(token_file)?;
        qlog::info!("токен спаривания создан: {token_file}");
    }
    let mut o = o;
    o.token = crate::serve::read_token(token_file)?;
    let bus = match Bus::connect() {
        Ok(b) => b,
        Err(e) => {
            qlog::info!("без значка: {e:#}");
            return crate::serve::serve(o);
        }
    };
    let service = std::thread::Builder::new()
        .name("serve".into())
        .spawn(move || {
            if let Err(e) = crate::serve::serve(o) {
                qlog::error!("{e:#}");
                status::set(Status::Error(format!("{e:#}")));
            }
        })
        .context("поток службы")?;
    let words = status::words(lang());
    let tray = Tray {
        bus,
        name: format!("org.kde.StatusNotifierItem-{}-1", std::process::id()),
        words,
        now: status::line(&status::get(), words),
        revision: 1,
    };
    if let Err(e) = tray.run() {
        qlog::warn!("без значка: {e:#}");
    }
    // the service goes on without the icon
    let _ = service.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message written and read back.
    #[test]
    fn messages_round_trip() {
        let m = message(
            1,
            0,
            7,
            &[
                (1, F::O("/x")),
                (2, F::S("a.b")),
                (3, F::S("Get")),
                (7, F::S(":1.5")),
            ],
            "sv(is)as",
            |w| {
                w.s("hello");
                w.v("ai", |w| {
                    w.a(4, |w| {
                        w.i(1);
                        w.i(-2);
                    })
                });
                w.st();
                w.i(3);
                w.s("x");
                w.a(4, |w| w.s("q"));
            },
        );
        let msg = Msg::parse(m).unwrap();
        assert_eq!(
            (msg.kind, msg.serial, msg.path.as_str(), msg.member.as_str()),
            (1, 7, "/x", "Get")
        );
        assert_eq!(
            (msg.sender.as_str(), msg.sig.as_str()),
            (":1.5", "sv(is)as")
        );
        let mut r = msg.args();
        assert_eq!(r.s(), Some("hello"));
        let mut at = 0;
        while at < 7 {
            r.skip(b"v(is)as", &mut at).unwrap();
        }
        assert_eq!(at, 7);
        assert_eq!(r.p, msg.bytes.len(), "every byte read");
    }

    #[test]
    fn labels_keep_underscores() {
        assert_eq!(label("DAC_1"), "DAC__1");
    }
}
