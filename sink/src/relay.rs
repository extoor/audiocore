//! Relay: quasar-sink on this computer passes a page's controller on to a device in the
//! local network (a Raspberry Pi), so a page without the browser extension can play there.
//! A page on HTTPS may open `ws://127.0.0.1` (this computer) but not `ws://` into the
//! network (mixed content); this program may. The devices found (`find`: the common names
//! `quasar-sink[-2..-4].local`, each asked `who`, then its token while it pairs) are kept
//! in `devices.json` beside the token — their tokens inside, so only the owner reads it.
//! The page names a device by its id here; its address and token never reach the page.

use crate::door::Wire;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// The port devices listen on (`--listen` by default).
const PORT: u16 = 7700;
/// The common names a device takes (`mdns::ALIAS`, up to `-9`; the first four asked).
const COMMON: [&str; 4] = [
    "quasar-sink",
    "quasar-sink-2",
    "quasar-sink-3",
    "quasar-sink-4",
];
const DIAL_WITHIN: Duration = Duration::from_secs(3);
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
/// How long a relay waits on each side before looking at the other.
const POLL: Duration = Duration::from_millis(5);
/// Kept at most (a home network has a few).
const MAX_DEVICES: usize = 16;
/// How often the kept devices' aliases are asked again, at most ([`refresh`]).
const REFRESH_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Serialize, Deserialize)]
pub struct Dev {
    /// Its own mDNS label (`quasar-<host>`): the id the page names it by.
    pub id: String,
    pub url: String,
    pub token: String,
    /// Its short name (`who`'s `alias`), if it has one: shown instead of the id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

pub struct Store {
    path: Option<PathBuf>,
    list: Mutex<Vec<Dev>>,
}

impl Store {
    /// The devices kept in `path` (none yet: an empty list).
    pub fn open(path: Option<PathBuf>) -> Self {
        let list = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Vec<Dev>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| valid_id(&d.id))
            .take(MAX_DEVICES)
            .collect();
        Self {
            path,
            list: Mutex::new(list),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Dev>> {
        self.list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What the page sees: ids and aliases (no addresses, no tokens).
    pub fn names(&self) -> Value {
        json!(
            self.lock()
                .iter()
                .map(|d| json!({ "id": d.id, "alias": d.alias }))
                .collect::<Vec<_>>()
        )
    }

    pub fn get(&self, id: &str) -> Option<Dev> {
        self.lock().iter().find(|d| d.id == id).cloned()
    }

    fn put(&self, dev: Dev) {
        let mut l = self.lock();
        l.retain(|d| d.id != dev.id);
        l.push(dev);
        l.sort_by(|a, b| a.id.cmp(&b.id));
        l.truncate(MAX_DEVICES);
        self.save(&l);
    }

    pub fn forget(&self, id: &str) {
        let mut l = self.lock();
        l.retain(|d| d.id != id);
        self.save(&l);
    }

    fn save(&self, l: &[Dev]) {
        let Some(p) = &self.path else { return };
        let r = (|| -> Result<()> {
            let tmp = p.with_extension("json.part");
            let body = serde_json::to_vec_pretty(l)?;
            write_private(&tmp, &body)?;
            std::fs::rename(&tmp, p)?;
            Ok(())
        })();
        if let Err(e) = r {
            qlog::warn!(
                "{}: не записан ({e:#}); устройства — до перезапуска",
                p.display()
            );
        }
    }
}

/// A file only the owner reads (it holds tokens).
pub(crate) fn write_private(p: &std::path::Path, body: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)?.write_all(body)?;
    Ok(())
}

/// A device's label as its `who` says it: `a-z 0-9 -`, up to 63.
fn valid_id(s: &str) -> bool {
    crate::serve::valid_label(s)
}

/// The addresses of `host`: the system's resolver, else (`.local`, Unix) one mDNS question.
fn addrs(host: &str) -> Vec<SocketAddr> {
    if let Ok(a) = (host, PORT).to_socket_addrs() {
        let v: Vec<_> = a.collect();
        if !v.is_empty() {
            return v;
        }
    }
    #[cfg(unix)]
    if host.ends_with(".local") {
        return crate::mdns::resolve(host, Duration::from_secs(1))
            .into_iter()
            .map(|ip| SocketAddr::new(ip, PORT))
            .collect();
    }
    Vec::new()
}

/// A WebSocket to `ws://<host>:7700`, only in the local network.
fn dial(host: &str) -> Result<WebSocket<TcpStream>> {
    let mut last = anyhow!("{host}: не найден");
    for a in addrs(host) {
        if !crate::serve::local_network(a.ip()) {
            last = anyhow!("{host}: {} — не локальная сеть", a.ip());
            continue;
        }
        match TcpStream::connect_timeout(&a, DIAL_WITHIN) {
            Ok(c) => {
                let _ = c.set_nodelay(true);
                c.set_read_timeout(Some(ANSWER_WITHIN))?;
                c.set_write_timeout(Some(ANSWER_WITHIN))?;
                let url = format!("ws://{host}:{PORT}/");
                let (ws, _) =
                    tungstenite::client(url.as_str(), c).map_err(|e| anyhow!("{host}: {e}"))?;
                return Ok(ws);
            }
            Err(e) => last = anyhow!("{host} ({a}): {e}"),
        }
    }
    Err(last)
}

/// One question, one answer (a text message), the connection closed.
fn ask(host: &str, q: &Value) -> Result<Value> {
    let mut ws = dial(host)?;
    ws.send(Message::text(q.to_string()))?;
    let until = Instant::now() + ANSWER_WITHIN;
    while Instant::now() < until {
        match ws.read()? {
            Message::Text(t) => {
                let _ = ws.close(None);
                let _ = ws.flush();
                return Ok(serde_json::from_str(&t)?);
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    bail!("{host}: нет ответа")
}

fn host_of(url: &str) -> Option<&str> {
    url.strip_prefix("ws://")?.split([':', '/']).next()
}

/// Looks for devices in the network and pairs with the new ones: what the page is told —
/// the devices kept, the ones found now, and why one would not give its token.
pub fn find(store: &Store, me: &str) -> Value {
    // the common names, and where the devices kept are, each asked `who` at once
    let mut hosts: Vec<String> = COMMON.iter().map(|n| format!("{n}.local")).collect();
    for d in store.lock().iter() {
        if let Some(h) = host_of(&d.url)
            && !hosts.iter().any(|x| x == h)
        {
            hosts.push(h.to_string());
        }
    }
    type Who = Option<(String, String, Option<String>)>;
    let who: Vec<(String, Who)> = std::thread::scope(|s| {
        let jobs: Vec<_> = hosts
            .iter()
            .map(|h| {
                s.spawn(move || {
                    let r = ask(h, &json!({ "t": "who" })).ok().and_then(|v| {
                        let name = v["name"].as_str()?.to_string();
                        let version = v["version"].as_str().unwrap_or("").to_string();
                        let alias = v["alias"].as_str().and_then(crate::alias::clean);
                        valid_id(&name).then_some((name, version, alias))
                    });
                    (h.clone(), r)
                })
            })
            .collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    let mut found = Vec::new();
    let mut denied = Vec::new();
    for (_, w) in who {
        let Some((name, _, alias)) = w else { continue };
        if name == me || found.contains(&name) {
            continue;
        }
        found.push(name.clone());
        let host = format!("{name}.local");
        // kept and its token still taken: nothing to do
        if let Some(d) = store.get(&name)
            && ask(&host, &json!({ "t": "outputs", "token": d.token }))
                .is_ok_and(|v| v["t"] == "outputs")
        {
            // its alias as it says now
            if d.alias != alias {
                store.put(Dev { alias, ..d });
            }
            continue;
        }
        match ask(&host, &json!({ "t": "token" })) {
            Ok(v) if v["t"] == "token" && v["token"].as_str().is_some_and(|t| !t.is_empty()) => {
                qlog::info!("{name}: сопряжено, токен получен");
                store.put(Dev {
                    id: name,
                    url: format!("ws://{host}:{PORT}"),
                    token: v["token"].as_str().unwrap_or_default().to_string(),
                    alias,
                });
            }
            Ok(v) => {
                let why = v["why"].as_str().unwrap_or("denied").to_string();
                qlog::warn!("{name}: токен не дан ({why})");
                denied.push(json!({ "id": name, "why": why }));
            }
            Err(e) => {
                qlog::warn!("{e:#}");
                denied.push(json!({ "id": name, "why": "down" }));
            }
        }
    }
    json!({ "t": "devices", "list": store.names(), "found": found, "denied": denied })
}

/// The device's outputs, asked there with its token (the answer as it comes); its alias as
/// it says it now kept (0.18.4 says it with them, an older one is asked `who`).
pub fn outputs(store: &Store, dev: &Dev) -> Value {
    let host = host_of(&dev.url).unwrap_or("");
    match ask(host, &json!({ "t": "outputs", "token": dev.token })) {
        Ok(v) if v["t"] == "outputs" => {
            let alias = match v.get("alias") {
                Some(a) => Some(a.as_str().and_then(crate::alias::clean)),
                None => who_alias(host),
            };
            if let Some(alias) = alias {
                renamed(store, &dev.id, alias);
            }
            v
        }
        Ok(v) if v["t"] == "denied" => json!({ "t": "denied" }),
        _ => json!({ "t": "gone" }),
    }
}

/// The device's pairing opened there for one more player (0.20.0; an older one refuses).
pub fn pair(dev: &Dev) -> Value {
    let host = host_of(&dev.url).unwrap_or("");
    match ask(host, &json!({ "t": "pair", "token": dev.token })) {
        Ok(v) if v["t"] == "pair" => {
            qlog::info!("{}: подключение открыто на 10 минут", dev.id);
            json!({ "t": "pair", "seconds": v["seconds"] })
        }
        Ok(v) => json!({ "t": "denied", "why": v["why"] }),
        Err(e) => {
            qlog::warn!("{e:#}");
            json!({ "t": "gone" })
        }
    }
}

/// The alias a device's `who` says (`Some(None)`: none), `None` if it did not answer.
fn who_alias(host: &str) -> Option<Option<String>> {
    let v = ask(host, &json!({ "t": "who" })).ok()?;
    Some(v["alias"].as_str().and_then(crate::alias::clean))
}

/// A kept device's alias as it says it now, if it is another.
fn renamed(store: &Store, id: &str, alias: Option<String>) {
    if let Some(d) = store.get(id)
        && d.alias != alias
    {
        qlog::info!("{id}: псевдоним {}", alias.as_deref().unwrap_or("нет"));
        store.put(Dev { alias, ..d });
    }
}

/// The kept devices' aliases asked again, in the background (each `who`, at once), at most
/// every [`REFRESH_EVERY`]: when the service's page or a player lists them, a name changed
/// on a device shows by itself the next time (0.18.4); nothing asked while no one looks.
pub fn refresh(store: &std::sync::Arc<Store>) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_some_and(|t| t.elapsed() < REFRESH_EVERY) {
            return;
        }
        *last = Some(Instant::now());
    }
    let devs: Vec<Dev> = store.lock().clone();
    if devs.is_empty() {
        return;
    }
    let store = std::sync::Arc::clone(store);
    let spawned = std::thread::Builder::new()
        .name("relay-names".into())
        .spawn(move || {
            std::thread::scope(|s| {
                for d in &devs {
                    let store = &store;
                    s.spawn(move || {
                        if let Some(alias) = host_of(&d.url).and_then(who_alias) {
                            renamed(store, &d.id, alias);
                        }
                    });
                }
            });
        });
    if let Err(e) = spawned {
        qlog::warn!("имена устройств не спрошены: {e}");
    }
}

/// The controller's connection carried to the device both ways, as it comes, until either
/// side goes: its `hello` said there with the device's token and the page's site.
pub fn carry(page: &mut WebSocket<Wire>, dev: &Dev, site: Option<String>) -> Result<()> {
    let host = host_of(&dev.url).context("адрес устройства")?;
    let mut far = dial(host)?;
    far.send(Message::text(
        json!({ "t": "hello", "token": dev.token, "site": site }).to_string(),
    ))?;
    far.get_mut().set_read_timeout(Some(POLL))?;
    page.get_ref().tcp().set_read_timeout(Some(POLL))?;
    qlog::info!("пульт — дальше на {}", dev.id);
    let mut from_page = 0u64;
    let mut to_page = 0u64;
    let r = loop {
        let a = step(page, &mut far, &mut from_page);
        let b = step(&mut far, page, &mut to_page);
        match (a, b) {
            (Ok(_), Ok(_)) => {}
            (Err(e), _) | (_, Err(e)) => break e,
        }
    };
    let _ = far.close(None);
    let _ = far.flush();
    qlog::info!(
        "{}: пульт ушёл ({:.1} МБ туда, {:.1} МБ обратно)",
        dev.id,
        from_page as f64 / 1e6,
        to_page as f64 / 1e6
    );
    match r {
        Gone::Closed => Ok(()),
        Gone::Error(e) => Err(e),
    }
}

enum Gone {
    Closed,
    Error(anyhow::Error),
}

/// One message from `from` to `to`, if there is one.
fn step<A: Read + Write, B: Read + Write>(
    from: &mut WebSocket<A>,
    to: &mut WebSocket<B>,
    bytes: &mut u64,
) -> std::result::Result<(), Gone> {
    match from.read() {
        Ok(m @ (Message::Text(_) | Message::Binary(_))) => {
            *bytes += m.len() as u64;
            to.send(m).map_err(|e| gone(e.into()))
        }
        Ok(Message::Close(_)) => Err(Gone::Closed),
        Ok(_) => Ok(()),
        Err(tungstenite::Error::Io(e))
            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(())
        }
        Err(e) => Err(gone(e.into())),
    }
}

fn gone(e: anyhow::Error) -> Gone {
    match e.downcast_ref::<tungstenite::Error>() {
        Some(
            tungstenite::Error::ConnectionClosed
            | tungstenite::Error::AlreadyClosed
            | tungstenite::Error::Protocol(
                tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
            ),
        ) => Gone::Closed,
        _ => Gone::Error(e),
    }
}

#[cfg(test)]
mod tests {
    use super::{Dev, Store, host_of};

    #[test]
    fn devices_kept_beside_the_token() {
        let dir = std::env::temp_dir().join(format!("qs-relay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("devices.json");
        let s = Store::open(Some(p.clone()));
        s.put(Dev {
            id: "quasar-pi".into(),
            url: "ws://quasar-pi.local:7700".into(),
            token: "t".into(),
            alias: None,
        });
        s.put(Dev {
            id: "bad name".into(),
            url: "ws://x.local:7700".into(),
            token: "t".into(),
            alias: None,
        });
        // read again: the bad one dropped, the page sees ids and aliases only
        let again = Store::open(Some(p.clone()));
        assert_eq!(
            again.names().to_string(),
            r#"[{"alias":null,"id":"quasar-pi"}]"#
        );
        assert_eq!(again.get("quasar-pi").unwrap().token, "t");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "tokens inside: the owner only");
        }
        again.forget("quasar-pi");
        assert_eq!(Store::open(Some(p)).names().to_string(), "[]");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hosts_of_addresses() {
        assert_eq!(
            host_of("ws://quasar-pi.local:7700"),
            Some("quasar-pi.local")
        );
        assert_eq!(host_of("ws://quasar-pi.local"), Some("quasar-pi.local"));
        assert_eq!(host_of("http://x"), None);
    }
}
