//! Who gets in by a key of their own (0.21.0): over TLS on the same port, the certificate
//! being the service's own key (`keys`), which a player remembers. A player it knows
//! (`players`) proves its key at every connection:
//!
//! ```text
//! → { t: "player", key, name }   ← { t: "number", number }
//! → { t: "sign", sign }          ← { t: "player", role, … }      then any command
//! ```
//!
//! and one it does not know comes in one of four ways, each answered `welcome`:
//!
//! - `claim`: there is no owner yet — the service plays a melody with a one-time code, the
//!   phone hears it, both prove they know it (`quasar_link::claim`);
//! - `adopt`: there is no owner yet, and the player has the token of the older way;
//! - `join`: by an invitation of an owner's player (a QR code: this service's key, a
//!   secret for one);
//! - `recover`: by the recovery secret (a QR code kept by the owner): the phone was lost.
//!
//! The older way — a token, no TLS — goes on beside it for browsers.

use crate::keys::{Identity, b64, point, signed, unb64};
use crate::players::{INVITED_FOR, Players, Role};
use anyhow::{Context, Result, anyhow, bail};
use quasar_link::claim::{Claim, code_secret, token_secret};
use quasar_link::tune;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// Melodies an hour, at most: each is one guess for a stranger, and a sound in the house.
const MELODIES: usize = 10;
const HOUR: Duration = Duration::from_secs(3600);
/// How long the phone may take to understand what it heard.
const THINKING: Duration = Duration::from_secs(20);

/// A connection's bytes: as they are, or through TLS.
pub enum Wire {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
}

impl Wire {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        }
    }
}

impl Read for Wire {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(b),
            Self::Tls(s) => s.read(b),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(b),
            Self::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

/// What a player by its key says before anything else, and an owner's one after it.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Ask {
    Player {
        key: String,
        #[serde(default)]
        name: String,
    },
    Sign {
        sign: String,
    },
    Claim {
        key: String,
        #[serde(default)]
        name: String,
        /// The melody's name (`tune::TUNES`).
        #[serde(default)]
        tune: String,
    },
    Adopt {
        key: String,
        #[serde(default)]
        name: String,
    },
    Pake {
        message: String,
    },
    Proof {
        proof: String,
    },
    Join {
        secret: String,
        key: String,
        #[serde(default)]
        name: String,
    },
    Recover {
        secret: String,
        key: String,
        #[serde(default)]
        name: String,
    },
    // an owner's
    Players,
    Remove {
        id: String,
    },
    Invite {
        role: Role,
    },
    Recovery {
        on: bool,
    },
    Reset,
    #[serde(other)]
    Other,
}

/// A player let in by its key.
pub struct Known {
    pub key: String,
    pub name: String,
    pub role: Role,
}

pub enum Entry {
    /// Answered, the connection is over.
    Done,
    /// Go on with this message; by whom, if by a key.
    On(Option<Known>, String),
}

/// The way in by keys.
struct Own {
    dir: PathBuf,
    id: RwLock<Arc<Identity>>,
    players: Players,
}

/// What plays a sound (48 kHz, mono) through the DAC to its end; an error: the DAC does not
/// open, or there is music.
pub type Sound = Box<dyn Fn(&[f32]) -> Result<()> + Send + Sync>;

pub struct Door {
    token: RwLock<Arc<str>>,
    own: Option<Own>,
    sound: Sound,
    sites: Arc<crate::sites::Sites>,
    /// When the melodies of the last hour were played; held while one plays.
    melodies: Mutex<VecDeque<Instant>>,
    /// Goes up with a reset: every connection ends.
    resets: AtomicU64,
}

/// Where the service keeps its state: the token's own folder, but for the token of a
/// system service (`/etc`): `/var/lib/quasar-sink` (install.sh makes it).
pub fn state_dir(token_file: &str) -> PathBuf {
    if token_file.starts_with("/etc/") {
        return "/var/lib/quasar-sink".into();
    }
    match Path::new(token_file).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.into(),
        _ => ".".into(),
    }
}

/// The token now: a reset's, else the one in `token_file`.
pub fn token(token_file: &str) -> Result<String> {
    let new = state_dir(token_file).join("token");
    match new.to_str() {
        Some(p) if new.exists() => crate::serve::read_token(p),
        _ => crate::serve::read_token(token_file),
    }
}

impl Door {
    /// `dir`: the state folder; what does not open there leaves the older way alone.
    pub fn open(
        dir: Option<PathBuf>,
        token: String,
        sites: Arc<crate::sites::Sites>,
        sound: Sound,
    ) -> Self {
        let own = dir.and_then(|dir| {
            let r = (|| {
                Ok::<_, anyhow::Error>(Own {
                    id: RwLock::new(Arc::new(Identity::open(&dir)?)),
                    players: Players::open(dir.join("players.json"))?,
                    dir: dir.clone(),
                })
            })();
            r.map_err(|e| {
                qlog::warn!(
                    "ключи плееров выключены ({e:#}): нужна папка {} для службы (её делает установщик)",
                    dir.display()
                );
            })
            .ok()
        });
        Self {
            token: RwLock::new(token.into()),
            own,
            sound,
            sites,
            melodies: Mutex::default(),
            resets: AtomicU64::new(0),
        }
    }

    pub fn token(&self) -> Arc<str> {
        self.token
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn owned(&self) -> bool {
        self.own.as_ref().is_some_and(|o| o.players.owned())
    }

    fn id(&self, own: &Own) -> Arc<Identity> {
        own.id
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// TLS for a connection that starts with it.
    pub fn tls(&self, conn: TcpStream) -> Result<Wire> {
        let own = self
            .own
            .as_ref()
            .context("TLS здесь нет: ключи выключены")?;
        let c = rustls::ServerConnection::new(self.id(own).tls.clone())?;
        Ok(Wire::Tls(Box::new(rustls::StreamOwned::new(c, conn))))
    }

    /// What `who` tells of it: the key, whether there is an owner, the melodies it knows,
    /// the resets.
    pub fn tell(&self, who: &mut Value) {
        let Some(own) = &self.own else { return };
        let id = self.id(own);
        who["key"] = json!(b64(&id.public));
        who["owned"] = json!(own.players.owned());
        who["tunes"] = json!(tune::TUNES.iter().map(|t| t.name).collect::<Vec<_>>());
        if !id.moves.is_empty() {
            who["moves"] = json!(id.moves);
        }
    }

    /// The players, for the service's own page.
    pub fn players(&self) -> Option<Value> {
        self.own.as_ref().map(|o| o.players.list(""))
    }

    /// The first words of a connection through TLS (not a page's).
    pub fn enter(&self, ws: &mut WebSocket<Wire>, first: String) -> Result<Entry> {
        let Some(own) = &self.own else {
            return Ok(Entry::On(None, first));
        };
        let key = |k: &str| point(k).map(|p| (b64(&p), p));
        match serde_json::from_str(&first)? {
            Ask::Player { key: k, name } => {
                let Some((k, p)) = key(&k) else {
                    return denied(ws, "key", "ключ плеера не читается");
                };
                let known = self.signed(own, ws, &k, &p)?;
                let Some(role) = known else {
                    return denied(ws, "unknown", "плеер не известен");
                };
                say(
                    ws,
                    &json!({ "t": "player", "role": role, "recovery": own.players.recoverable() }),
                )?;
                let known = Known { key: k, name, role };
                let next = hear(ws)?;
                if role == Role::Owner && self.command(own, ws, &known, &next)? {
                    return Ok(Entry::Done);
                }
                Ok(Entry::On(Some(known), next))
            }
            Ask::Claim { key: k, name, tune } => match key(&k) {
                Some((k, p)) => self.claim(own, ws, (&k, &p), &name, &tune),
                None => denied(ws, "key", "ключ плеера не читается"),
            },
            Ask::Adopt { key: k, name } => {
                let Some((k, p)) = key(&k) else {
                    return denied(ws, "key", "ключ плеера не читается");
                };
                if own.players.owned() {
                    return denied(ws, "owned", "владелец уже есть");
                }
                self.prove(own, ws, &token_secret(&self.token()), (&k, &p), &name)
            }
            Ask::Join {
                secret,
                key: k,
                name,
            } => match key(&k) {
                Some((k, _)) => match own.players.join(&secret, &k, &name)? {
                    Some(role) => welcome(ws, role, &name, None),
                    None => denied(ws, "secret", "приглашение не то или устарело"),
                },
                None => denied(ws, "key", "ключ плеера не читается"),
            },
            Ask::Recover {
                secret,
                key: k,
                name,
            } => match key(&k) {
                Some((k, _)) => {
                    if !own.players.recover(&secret, &k, &name)? {
                        return denied(ws, "secret", "код восстановления не тот");
                    }
                    let next = own.players.recovery(true)?;
                    welcome(ws, Role::Owner, &name, next)
                }
                None => denied(ws, "key", "ключ плеера не читается"),
            },
            _ => Ok(Entry::On(None, first)),
        }
    }

    /// The player proves its key: its role, if it is known.
    fn signed(
        &self,
        own: &Own,
        ws: &mut WebSocket<Wire>,
        key: &str,
        p: &[u8],
    ) -> Result<Option<Role>> {
        let mut number = [0u8; 32];
        getrandom::fill(&mut number).map_err(|e| anyhow!("случайные байты: {e}"))?;
        say(ws, &json!({ "t": "number", "number": b64(&number) }))?;
        let Ask::Sign { sign } = serde_json::from_str(&hear(ws)?)? else {
            bail!("вместо подписи — другое");
        };
        let words = quasar_link::words::hello(&self.id(own).public, p, &number);
        if !unb64(&sign).is_some_and(|s| signed(p, &words, &s)) {
            return Ok(None);
        }
        Ok(own.players.get(key).map(|p| p.role))
    }

    /// The first owner, by a melody.
    fn claim(
        &self,
        own: &Own,
        ws: &mut WebSocket<Wire>,
        key: (&str, &[u8]),
        name: &str,
        tune: &str,
    ) -> Result<Entry> {
        if own.players.owned() {
            return denied(ws, "owned", "владелец уже есть");
        }
        // one at a time, and not without end
        let Ok(mut played) = self.melodies.try_lock() else {
            return denied(ws, "busy", "мелодия уже играет для другого");
        };
        while played.front().is_some_and(|t| t.elapsed() > HOUR) {
            played.pop_front();
        }
        if played.len() >= MELODIES {
            return denied(ws, "wait", "слишком много мелодий за час");
        }
        played.push_back(Instant::now());
        let tune = tune::named(tune);
        let code = tune.pick().map_err(|e| anyhow!("случайные байты: {e}"))?;
        qlog::info!("{}: мелодия с кодом ({})", name_of(name), tune.name);
        say(
            ws,
            &json!({ "t": "melody", "tune": tune.name, "seconds": (f64::from(tune.seconds()) * 10.0).round() / 10.0 }),
        )?;
        if let Err(e) = (self.sound)(&tune.render(code)) {
            say(
                ws,
                &json!({ "t": "denied", "why": "sound", "message": format!("{e:#}") }),
            )?;
            bye(ws);
            bail!("мелодия не сыграна: {e:#}");
        }
        say(ws, &json!({ "t": "listen" }))?;
        self.prove(own, ws, &code_secret(tune.name, code), key, name)
    }

    /// Both show they have the secret, and the player is the owner's.
    fn prove(
        &self,
        own: &Own,
        ws: &mut WebSocket<Wire>,
        secret: &[u8],
        (key, p): (&str, &[u8]),
        name: &str,
    ) -> Result<Entry> {
        ws.get_ref().tcp().set_read_timeout(Some(THINKING))?;
        let Ask::Pake { message } = serde_json::from_str(&hear(ws)?)? else {
            // the phone did not make it out
            return denied(ws, "code", "код не назван");
        };
        let mine = Claim::device(secret, &self.id(own).public, p);
        let sent = mine.message().to_vec();
        let Some(agreed) = unb64(&message).and_then(|m| mine.agree(&m)) else {
            return denied(ws, "code", "сообщение не читается");
        };
        say(
            ws,
            &json!({ "t": "pake", "message": b64(&sent), "proof": b64(&agreed.proof()) }),
        )?;
        let Ask::Proof { proof } = serde_json::from_str(&hear(ws)?)? else {
            return denied(ws, "code", "код не тот");
        };
        if !unb64(&proof).is_some_and(|b| agreed.proven(&b)) {
            return denied(ws, "code", "код не тот");
        }
        if !own.players.claim(key, name)? {
            return denied(ws, "owned", "владелец уже есть");
        }
        // told to nobody by itself any more
        crate::serve::pair_close();
        let recovery = own.players.recovery(true)?;
        qlog::info!("владелец: {}", name_of(name));
        welcome(ws, Role::Owner, name, recovery)
    }

    /// An owner's command, answered; false: not one of them.
    fn command(&self, own: &Own, ws: &mut WebSocket<Wire>, me: &Known, said: &str) -> Result<bool> {
        let list = |own: &Own| json!({ "t": "players", "list": own.players.list(&me.key), "recovery": own.players.recoverable() });
        let v = match serde_json::from_str(said)? {
            Ask::Players => list(own),
            Ask::Remove { id } => {
                if own.players.remove(&id)? {
                    list(own)
                } else {
                    json!({ "t": "denied", "why": "last" })
                }
            }
            Ask::Invite { role } => {
                qlog::info!("{}: приглашение ({role:?}) на 10 минут", name_of(&me.name));
                json!({
                    "t": "invite",
                    "secret": own.players.invite(role)?,
                    "seconds": INVITED_FOR.as_secs(),
                })
            }
            Ask::Recovery { on } => json!({ "t": "recovery", "secret": own.players.recovery(on)? }),
            Ask::Reset => {
                self.reset()?;
                json!({ "t": "reset" })
            }
            _ => return Ok(false),
        };
        say(ws, &v)?;
        bye(ws);
        Ok(true)
    }

    /// Everybody is forgotten, the key and the token are new: as from the box, but for how
    /// it sounds.
    pub fn reset(&self) -> Result<()> {
        let own = self
            .own
            .as_ref()
            .context("ключи выключены: сбрасывать нечего")?;
        let file = own.dir.join("token");
        let next = self.id(own).renew(&own.dir)?;
        let token = crate::serve::write_token(&file.to_string_lossy())?;
        own.players.clear()?;
        self.sites.clear();
        *own.id.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(next);
        *self.token.write().unwrap_or_else(PoisonError::into_inner) = token.into();
        self.resets.fetch_add(1, Ordering::AcqRel);
        crate::serve::pair_again();
        qlog::info!("сброс: плееры забыты, ключ и токен новые");
        Ok(())
    }

    /// A player let in by its key goes on: the site its files may be downloaded from.
    pub fn came(&self, who: &Known, site: Option<String>) -> Option<String> {
        let own = self.own.as_ref()?;
        own.players.came(&who.key, &who.name, site.as_deref());
        own.players.site_for(who.role, site)
    }

    /// Whether a connection still may go on, asked often: by its key, or by the token.
    pub fn stays(self: &Arc<Self>, key: Option<String>) -> impl FnMut() -> bool + use<> {
        let door = self.clone();
        let resets = door.resets.load(Ordering::Acquire);
        let mut turn = None;
        move || {
            if door.resets.load(Ordering::Acquire) != resets {
                return false;
            }
            let (Some(k), Some(own)) = (&key, &door.own) else {
                return true;
            };
            let now = own.players.turn();
            if turn != Some(now) {
                turn = Some(now);
                return own.players.get(k).is_some();
            }
            true
        }
    }

    /// A few notes: how many times in a row it was switched on.
    pub fn chime(&self, n: usize) {
        if let Err(e) = (self.sound)(&tune::chime(n)) {
            qlog::warn!("ответ звуком не сыгран: {e:#}");
        }
    }
}

fn name_of(n: &str) -> String {
    crate::players::clean_name(n)
}

fn say(ws: &mut WebSocket<Wire>, v: &Value) -> Result<()> {
    Ok(ws.send(Message::text(v.to_string()))?)
}

/// The next words (the socket's own time to wait).
fn hear(ws: &mut WebSocket<Wire>) -> Result<String> {
    loop {
        match ws.read()? {
            Message::Text(t) => return Ok(t.as_str().to_string()),
            Message::Ping(_) | Message::Pong(_) => {}
            _ => bail!("плеер ушёл"),
        }
    }
}

fn bye(ws: &mut WebSocket<Wire>) {
    let _ = ws.close(None);
    let _ = ws.flush();
}

fn denied(ws: &mut WebSocket<Wire>, why: &str, said: &str) -> Result<Entry> {
    let _ = say(ws, &json!({ "t": "denied", "why": why }));
    bye(ws);
    bail!("не впущен: {said}")
}

fn welcome(
    ws: &mut WebSocket<Wire>,
    role: Role,
    name: &str,
    recovery: Option<String>,
) -> Result<Entry> {
    qlog::info!("новый плеер: {} ({role:?})", name_of(name));
    say(
        ws,
        &json!({ "t": "welcome", "role": role, "recovery": recovery }),
    )?;
    bye(ws);
    Ok(Entry::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::tests::folder;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use std::net::TcpListener;

    /// A phone: its key, and the device's key it takes (none: any, for the first time).
    struct Phone {
        key: EcdsaKeyPair,
        name: &'static str,
        device: Option<Vec<u8>>,
        at: std::net::SocketAddr,
    }

    /// The key of the certificate, and nothing else of it: P-256's is the last 65 bytes of
    /// the first public key in it.
    fn key_of(cert: &[u8]) -> Vec<u8> {
        // SubjectPublicKeyInfo of P-256: … BIT STRING (66 bytes) 00 04 x y
        let mark = [0x03, 0x42, 0x00, 0x04];
        let at = cert.windows(4).position(|w| w == mark).unwrap();
        cert[at + 3..at + 3 + 65].to_vec()
    }

    #[derive(Debug)]
    struct Pin(Option<Vec<u8>>, rustls::crypto::CryptoProvider);
    impl ServerCertVerifier for Pin {
        fn verify_server_cert(
            &self,
            cert: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            match &self.0 {
                Some(k) if *k != key_of(cert) => {
                    Err(rustls::Error::General("another device".into()))
                }
                _ => Ok(ServerCertVerified::assertion()),
            }
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Err(rustls::Error::General("TLS 1.2".into()))
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            let algs = &self.1.signature_verification_algorithms;
            rustls::crypto::verify_tls13_signature(m, c, d, algs)
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.1.signature_verification_algorithms.supported_schemes()
        }
    }

    type Line = WebSocket<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>;

    impl Phone {
        fn new(at: std::net::SocketAddr, name: &'static str) -> Self {
            let rng = SystemRandom::new();
            let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
            let k = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
            Self {
                key: EcdsaKeyPair::from_pkcs8(alg, k.as_ref(), &rng).unwrap(),
                name,
                device: None,
                at,
            }
        }
        fn public(&self) -> &[u8] {
            self.key.public_key().as_ref()
        }
        /// A connection, and the device's key in it.
        fn dial(&self) -> Result<(Line, Vec<u8>)> {
            #[allow(deprecated)]
            let p = rustls::crypto::ring::default_provider();
            let c = rustls::ClientConfig::builder_with_provider(Arc::new(p.clone()))
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Pin(self.device.clone(), p)))
                .with_no_client_auth();
            let mut s = TcpStream::connect(self.at)?;
            s.set_read_timeout(Some(Duration::from_secs(10)))?;
            let name = ServerName::try_from("quasar-sink.local")?;
            let mut t = rustls::ClientConnection::new(Arc::new(c), name)?;
            while t.is_handshaking() {
                t.complete_io(&mut s)?;
            }
            let key = key_of(&t.peer_certificates().unwrap()[0]);
            let (ws, _) =
                tungstenite::client("ws://quasar-sink.local/", rustls::StreamOwned::new(t, s))
                    .map_err(|e| anyhow!("{e}"))?;
            Ok((ws, key))
        }
        fn ask(&self, q: Value) -> Value {
            let (mut ws, _) = self.dial().unwrap();
            tell(&mut ws, q);
            next(&mut ws)
        }
        /// In by its own key: the connection after "player", or the refusal.
        fn known(&self) -> (Line, Value) {
            let (mut ws, device) = self.dial().unwrap();
            tell(
                &mut ws,
                json!({ "t": "player", "key": b64(self.public()), "name": self.name }),
            );
            let n = unb64(next(&mut ws)["number"].as_str().unwrap()).unwrap();
            let words = quasar_link::words::hello(&device, self.public(), &n);
            let sign = self.key.sign(&SystemRandom::new(), &words).unwrap();
            tell(&mut ws, json!({ "t": "sign", "sign": b64(sign.as_ref()) }));
            let v = next(&mut ws);
            (ws, v)
        }
        /// An owner's command.
        fn order(&self, q: Value) -> Value {
            let (mut ws, v) = self.known();
            assert_eq!(v["role"], "owner", "{v}");
            tell(&mut ws, q);
            next(&mut ws)
        }
        /// The code's exchange on a line where it is awaited.
        fn prove(&self, ws: &mut Line, secret: &[u8], device: &[u8]) -> Value {
            let mine = Claim::player(secret, device, self.public());
            tell(ws, json!({ "t": "pake", "message": b64(mine.message()) }));
            let v = next(ws);
            let agreed = mine
                .agree(&unb64(v["message"].as_str().unwrap()).unwrap())
                .unwrap();
            let believed = agreed.proven(&unb64(v["proof"].as_str().unwrap()).unwrap());
            tell(ws, json!({ "t": "proof", "proof": b64(&agreed.proof()) }));
            let v = next(ws);
            assert_eq!(believed, v["t"] == "welcome", "{v}");
            v
        }
    }

    fn tell(ws: &mut Line, v: Value) {
        ws.send(Message::text(v.to_string())).unwrap();
    }
    fn next(ws: &mut Line) -> Value {
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => return serde_json::from_str(&t).unwrap(),
                Ok(Message::Close(_)) | Err(_) => return json!({ "t": "closed" }),
                _ => {}
            }
        }
    }

    /// A door on a port, what it "plays" caught; past it every connection hears "in".
    fn house(dir: &Path) -> (Arc<Door>, std::net::SocketAddr, Arc<Mutex<Vec<f32>>>) {
        let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
        let h = heard.clone();
        let sites = Arc::new(crate::sites::Sites::open(None));
        let door = Arc::new(Door::open(
            Some(dir.into()),
            "t".repeat(64),
            sites,
            Box::new(move |x| {
                *h.lock().unwrap() = x.to_vec();
                Ok(())
            }),
        ));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let d = door.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let d = d.clone();
                std::thread::spawn(move || {
                    let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
                    let Ok(w) = d.tls(c) else { return };
                    let Ok(mut ws) = tungstenite::accept(w) else {
                        return;
                    };
                    let Ok(first) = hear(&mut ws) else { return };
                    if let Ok(Entry::On(who, said)) = d.enter(&mut ws, first) {
                        let role = who.as_ref().map(|k| k.role);
                        let _ = say(&mut ws, &json!({ "t": "in", "role": role, "said": said }));
                        let mut stays = d.stays(who.map(|k| k.key));
                        while stays() {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        bye(&mut ws);
                    }
                });
            }
        });
        (door, at, heard)
    }

    #[test]
    fn the_melody_then_guests_then_a_reset() {
        let dir = folder("door");
        let (door, at, heard) = house(&dir);
        let mut phone = Phone::new(at, "Pixel");
        // not known yet
        assert_eq!(phone.known().1["why"], "unknown");
        // the melody: the phone hears it and names the code
        let claim = |p: &Phone, wrong: bool| {
            let (mut ws, device) = p.dial().unwrap();
            tell(
                &mut ws,
                json!({ "t": "claim", "key": b64(p.public()), "name": p.name, "tune": "musicbox" }),
            );
            let v = next(&mut ws);
            if v["t"] == "denied" {
                return (v, device);
            }
            assert_eq!(
                (&v["t"], &v["tune"]),
                (&json!("melody"), &json!("musicbox"))
            );
            assert_eq!(next(&mut ws)["t"], "listen");
            let x = heard.lock().unwrap().clone();
            let h = quasar_link::ear::hear(&x, tune::RATE).unwrap();
            let secret = code_secret(h.tune, h.code ^ u32::from(wrong));
            (p.prove(&mut ws, &secret, &device), device)
        };
        assert_eq!(claim(&phone, true).0["why"], "code");
        assert!(!door.owned());
        let (v, device) = claim(&phone, false);
        assert_eq!((&v["t"], &v["role"]), (&json!("welcome"), &json!("owner")));
        let recovery = v["recovery"].as_str().unwrap().to_string();
        phone.device = Some(device.clone());
        assert_eq!(phone.known().1["role"], "owner");
        // nobody else by a melody or the token
        let stranger = Phone::new(at, "Stranger");
        assert_eq!(claim(&stranger, false).0["why"], "owned");
        let q = json!({ "t": "adopt", "key": b64(stranger.public()) });
        assert_eq!(stranger.ask(q)["why"], "owned");

        // a guest by a QR code: once, and no owner's commands
        let mut guest = Phone::new(at, "Guest");
        guest.device = Some(device.clone());
        let s = phone.order(json!({ "t": "invite", "role": "guest" }))["secret"].clone();
        let q = json!({ "t": "join", "secret": s, "key": b64(guest.public()), "name": guest.name });
        assert_eq!(guest.ask(q.clone())["role"], "guest");
        assert_eq!(guest.ask(q)["why"], "secret");
        let (mut line, v) = guest.known();
        assert_eq!(v["role"], "guest");
        tell(&mut line, json!({ "t": "players" }));
        assert_eq!(
            next(&mut line)["t"],
            "in",
            "left to the service, which refuses"
        );
        // the owner sees both and removes the guest: its line ends
        let l = phone.order(json!({ "t": "players" }));
        let l = l["list"].as_array().unwrap();
        assert_eq!(l.len(), 2);
        assert!(l[0]["me"] == true && l[1]["name"] == "Guest");
        phone.order(json!({ "t": "remove", "id": l[1]["id"] }));
        assert_eq!(next(&mut line)["t"], "closed");
        assert_eq!(guest.known().1["why"], "unknown");
        assert_eq!(
            phone.order(json!({ "t": "remove", "id": l[0]["id"] }))["why"],
            "last"
        );

        // the phone is lost: another by the recovery code, the old one is out
        let mut new = Phone::new(at, "New");
        new.device = Some(device);
        let q =
            json!({ "t": "recover", "secret": recovery, "key": b64(new.public()), "name": "New" });
        let v = new.ask(q.clone());
        assert!(v["role"] == "owner" && v["recovery"].is_string());
        assert_eq!(new.ask(q)["why"], "secret");
        assert_eq!(phone.known().1["why"], "unknown");

        // a reset: another key, signed for by the old one
        let token = door.token();
        assert_eq!(new.order(json!({ "t": "reset" }))["t"], "reset");
        assert!(!door.owned() && door.token() != token);
        assert!(new.dial().is_err(), "the key it knew is no longer there");
        let mut who = json!({});
        door.tell(&mut who);
        let m = &who["moves"][0];
        assert_eq!(m["new"], who["key"]);
        let old = point(m["old"].as_str().unwrap()).unwrap();
        assert_eq!(Some(&old), new.device.as_ref());
        let words = quasar_link::words::moved(&old, &point(m["new"].as_str().unwrap()).unwrap());
        assert!(signed(
            &old,
            &words,
            &unb64(m["sign"].as_str().unwrap()).unwrap()
        ));

        // the older way's token makes an owner with no melody
        let mut p = Phone::new(at, "Adopted");
        let (mut ws, device) = p.dial().unwrap();
        tell(
            &mut ws,
            json!({ "t": "adopt", "key": b64(p.public()), "name": p.name }),
        );
        assert_eq!(
            p.prove(&mut ws, &token_secret(&door.token()), &device)["role"],
            "owner"
        );
        p.device = Some(device);
        assert_eq!(p.known().1["role"], "owner");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn melodies_have_an_end() {
        let dir = folder("melodies");
        let (door, at, _) = house(&dir);
        let now = Instant::now();
        door.melodies.lock().unwrap().extend(vec![now; MELODIES]);
        let p = Phone::new(at, "x");
        let q = json!({ "t": "claim", "key": b64(p.public()) });
        assert_eq!(p.ask(q)["why"], "wait");
        assert_eq!(p.ask(json!({ "t": "claim", "key": "AAAA" }))["why"], "key");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn where_the_state_is() {
        assert_eq!(
            state_dir("/etc/quasar-sink/token"),
            Path::new("/var/lib/quasar-sink")
        );
        assert_eq!(state_dir("a/b/token"), Path::new("a/b"));
        assert_eq!(state_dir("token"), Path::new("."));
    }
}
