//! The player's worklet over the network: a WebSocket with the worklet's messages (JSON
//! text frames; a stream's bytes — binary frames, its id first as 4 bytes little-endian),
//! the sound to the device bit for bit.
//!
//! One controller at a time: its first message is `{ t: "hello", token }`, and a newer one
//! takes over (the older is closed). A connection from a web page (any `Origin` but a
//! browser extension's) is refused, but for a page on this computer of a site the visitor
//! allowed on the service's page (`page`, `sites`), with that site's own token. The device is held only while there is sound to play: paused,
//! stopped or ended, it is let go (other players — mpd, Roon — may take it), and a busy
//! device is reported with the program holding it.
//!
//! Threads: one a connection (reads with a short timeout, writes what the audio thread
//! sends it) and the audio thread, which owns the streams and the device (its blocking
//! writes are the clock). The connection's messages go to the audio thread through a
//! bounded channel: a fast sender waits, its socket fills, the page slows down.
//!
//! A stream's bytes may come from the site instead (`fetch`: a range by a link, the page
//! asks for each as it would fetch it itself; see `fetch`), each request in a thread of
//! its own, its pieces through the same channel; `got` tells the page how it went.

use crate::device::{self, DsdMode, DsdWay, Out};
use crate::door::{self, Door, Wire};
use crate::fetch;
use crate::format::{Busy, Listed, Stuck};
use crate::hw::{self, Pcm};
use crate::out;
use crate::players::Role;
use crate::relay;
use crate::stream::{Kind, Start, Stream};
use crate::vis::{self, Vis};
use crate::watch::{self, About, Caller, Do, Now, Pace as Going, Watch};
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::HandshakeError;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Bytes, Message, WebSocket};

/// The default port.
pub const PORT: u16 = 7700;
/// A WebSocket message at most (the page sends a stream in pieces of up to ~1 MB).
const MAX_MESSAGE: usize = 4 << 20;
/// Bytes a stream may hold not decoded yet (the page keeps at most 32 MB ahead, 128 MB
/// when the device downloads itself — 24 s of DSD512 — and a piece of 16 MB on top).
const MAX_AHEAD: usize = 192 << 20;
/// Streams open at once (playing, the next one, a seek's new one, a spare).
const MAX_STREAMS: usize = 4;
/// Connections not past their hello yet: from one address, from all; and how long one has
/// for it. One address can't hold them all (a host in the network keeping connections
/// open without a word would leave none for the controller).
const MAX_UNKNOWN_EACH: usize = 4;
const MAX_UNKNOWN: usize = 32;
const HELLO_WITHIN: Duration = Duration::from_secs(10);
/// How often a connection looks for messages to send.
const POLL: Duration = Duration::from_millis(10);
/// The same of one that only looks: it may stay for hours, and nothing there is in a hurry.
const LOOK_POLL: Duration = Duration::from_millis(50);
/// A slow reader of ours is let go after this.
const WRITE_WITHIN: Duration = Duration::from_secs(5);
/// How often the position goes to the controller (as the worklet: ~0.1 s).
const REPORT: Duration = Duration::from_millis(100);
/// Seconds a stream holds before it is heard, until the page says (`prime`), and the bytes
/// before its bitrate is known — the worklet's numbers.
const PRIME: f64 = 3.0;
const PRIME_UNKNOWN: u64 = 100_000;
/// A stream's stalls in the log: one line, then one summary at most this often.
const STALL_LOG: Duration = Duration::from_secs(60);
/// The audio thread's real-time priority (`SCHED_FIFO`).
const REALTIME: i32 = 45;
/// With fewer seconds ahead than this, a download comes as fast as it can, whatever pace the
/// page asked for (it asks for one with more ahead, by its own reckoning).
const EASY: f64 = 10.0;
/// Sound written at once: a fiftieth of a second (a pause or a switch waits for no more).
const CHUNKS_A_SECOND: u32 = 50;

pub struct Options {
    pub listen: String,
    pub device: String,
    pub dsd: DsdWay,
    pub token: String,
    /// The sound to a file instead of the device (a check: as fast as it decodes).
    pub dump: Option<String>,
    /// The file at the pace of a device, half a second ahead (a check of what goes by the
    /// clock: the analyzer's sound, the position).
    pub realtime: bool,
    /// The mDNS name's label (`<label>.local`); `None`: no mDNS.
    pub mdns: Option<String>,
    /// The token to our browser extension that asks for it (`token`) from an address of
    /// the local network, without being given it (`--no-auto-token`: off).
    pub auto_token: bool,
    /// Where the devices in the network this one carries a page's controller to are kept
    /// (`relay`); `None`: in memory only.
    pub devices: Option<std::path::PathBuf>,
    /// The sites whose pages may use the service without the extension (`sites`), each
    /// allowed on the service's page (`page`); `None`: in memory only.
    pub sites: Option<std::path::PathBuf>,
    /// A PCM rate the device does not take: resampled at this quality, or refused
    /// (`--resample`).
    pub resample: device::Resample,
    /// The short name shown in the player (`--alias`; the service's page may change it).
    pub alias: Option<String>,
    /// With `dump`: the rate the file is written at, as if the device took it alone
    /// (`--dump-rate`; a check of resampling).
    pub dump_rate: Option<u32>,
    /// Where the service keeps its own key and the players it knows (`door`); `None`: no
    /// keys, the token alone.
    pub state: Option<std::path::PathBuf>,
    /// Counts the starts of the machine (`starts`): a service of the system on Linux.
    pub starts: bool,
}

impl Cmd {
    /// Said by a player let in by its key: as with the device's token. False: not for a
    /// guest.
    fn by_key(&mut self, role: Role, own: &str) -> bool {
        let owner = role == Role::Owner;
        match self {
            Self::Hello { token, to, .. } if owner || to.is_none() => *token = own.into(),
            Self::Outputs { token, to } if owner || to.is_none() => *token = Some(own.into()),
            Self::Pair { token, .. } if owner => *token = Some(own.into()),
            Self::Watch { token, to, .. } if owner || to.is_none() => *token = Some(own.into()),
            _ => return false,
        }
        true
    }
}

/// Players in at once besides the one that plays, and what one of them may send ahead of its
/// "play" (more: a page paused at the start of a track — it comes again when played).
const MAX_WAITING: usize = 4;
const MAX_UNPLAYED: usize = 8 << 20;
const MAX_SAID: usize = 512;

/// A player let in while another has the device: what it says is kept until it starts to
/// play, and only then the device changes hands. A page opened, a phone looking, a track
/// restored on a pause stop nobody's music.
struct Waiting {
    n: u64,
    tx: Sender<Message>,
    who: Caller,
    said: Vec<Said>,
    /// The streams' bytes in `said`.
    bytes: usize,
    /// As its words left it: the pause off, and a stream to play.
    paused: bool,
    play: bool,
}

enum Said {
    Cmd(Cmd),
    Data(u32, Bytes),
}

impl Waiting {
    fn new(n: u64, tx: Sender<Message>, who: Caller) -> Self {
        Self {
            n,
            tx,
            who,
            said: Vec::new(),
            bytes: 0,
            paused: false,
            play: false,
        }
    }

    /// Kept; false: too much, it is let go.
    fn keep(&mut self, s: Said) -> bool {
        match &s {
            Said::Cmd(Cmd::Pause) => self.paused = true,
            Said::Cmd(Cmd::Resume) => self.paused = false,
            Said::Cmd(Cmd::Play { id }) => self.play = id.is_some(),
            Said::Cmd(Cmd::Drop { id }) => {
                let gone = *id;
                self.said
                    .retain(|s| !matches!(s, Said::Data(i, _) if *i == gone));
                self.bytes = self
                    .said
                    .iter()
                    .map(|s| if let Said::Data(_, b) = s { b.len() } else { 0 })
                    .sum();
            }
            Said::Cmd(_) => {}
            Said::Data(_, b) => self.bytes += b.len(),
        }
        self.said.push(s);
        self.bytes <= MAX_UNPLAYED && self.said.len() <= MAX_SAID
    }

    /// It started to play.
    fn plays(&self) -> bool {
        self.play && !self.paused
    }

    /// The output it picked, for the list of them.
    fn output(&self) -> Option<&str> {
        self.said.iter().rev().find_map(|s| match s {
            Said::Cmd(Cmd::Output { id }) => Some(id.as_deref()),
            _ => None,
        })?
    }
}

/// A message from a connection to the audio thread.
enum Event {
    /// A controller passed its hello: what it is sent goes through `Sender`.
    Hello(u64, Sender<Message>, Caller),
    /// A player that looks at what plays (`watch`).
    Watch(u64, Sender<Message>, Caller),
    Cmd(u64, Cmd),
    Data(u64, u32, Bytes),
    /// A piece of a `fetch` (its stream, the request's number), and how it ended.
    Fetched(u64, u32, u32, Bytes),
    FetchDone(u64, u32, u32, fetch::Done),
    /// A piece of the sound for the controller's analyzer (see `vis`).
    Vis(Vec<u8>),
    /// An output came or went, or another is the system's default (`hw::watch`).
    Outputs,
    Gone(u64),
}

/// The worklet's messages from the page.
#[derive(Deserialize, Debug)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Cmd {
    Hello {
        /// None by a player's own key (`door`).
        #[serde(default)]
        token: String,
        /// The page's site (`https://host`), as the extension's bridge says.
        #[serde(default)]
        site: Option<String>,
        /// From this computer: not here, carried on to that device in the network (`relay`).
        #[serde(default)]
        to: Option<String>,
        /// A number of its own, the same in its `watch`.
        #[serde(default)]
        me: Option<String>,
    },
    /// Instead of `hello`, with the token: what plays, whoever plays it (`state`, as it
    /// changes), and what to do with it (`remote`); the device stays with its controller.
    Watch {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        to: Option<String>,
        #[serde(default)]
        me: Option<String>,
    },
    /// After `watch`: this, with the track of number `track` (as `state` says it).
    Remote {
        r#do: Do,
        #[serde(default)]
        at: f64,
        #[serde(default)]
        track: Option<u64>,
    },
    /// What the stream is, for the players that look; without `id`: what it would play,
    /// were it not paused.
    About {
        #[serde(default)]
        id: Option<u32>,
        #[serde(flatten)]
        about: About,
    },
    /// Before `hello`, instead of it, from this computer with the token: the devices in the
    /// network kept for `to` (ids), and the connection closed.
    Devices {
        #[serde(default)]
        token: Option<String>,
    },
    /// As `devices`, after looking for them in the network and pairing with new ones.
    Find {
        #[serde(default)]
        token: Option<String>,
    },
    /// As `devices`, that one forgotten first.
    Forget {
        #[serde(default)]
        token: Option<String>,
        #[serde(default)]
        id: String,
    },
    /// Before `hello`, instead of it, with the token (not a site's page): pairing opened for
    /// `PAIR_AGAIN`, for one more player.
    Pair {
        #[serde(default)]
        token: Option<String>,
        /// From this computer: that device's pairing (`relay`).
        #[serde(default)]
        to: Option<String>,
    },
    /// From this computer, with the token: everybody forgotten (`Door::reset`).
    Reset {
        #[serde(default)]
        token: Option<String>,
    },
    /// Before `hello`, instead of it: the device's name and version, and the connection
    /// closed (how the extension finds a device by the common name and keeps its own)
    Who,
    /// Before `hello`, instead of it: the token, if `auto_token` and the asker is our
    /// extension (its `Origin`) at an address of the local network (`local_network`).
    Token,
    Open {
        id: u32,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        first: u64,
        #[serde(default)]
        skip: u64,
        #[serde(default)]
        target: u64,
        #[serde(default)]
        at: u64,
        #[serde(default)]
        trim: u64,
        #[serde(default)]
        prime: u64,
        #[serde(default)]
        seek: bool,
    },
    End {
        id: u32,
    },
    Jump {
        id: u32,
        at: u64,
    },
    /// Bytes `from..=to` of the stream's file, fetched from `url` (see `fetch`).
    Fetch {
        id: u32,
        url: String,
        from: u64,
        to: u64,
        /// Bytes a second at most (0, or an older page: as fast as they come).
        #[serde(default)]
        pace: u64,
    },
    Prime {
        id: u32,
        #[serde(default)]
        seconds: Option<f64>,
        #[serde(default)]
        bytes: u64,
    },
    Fail {
        id: u32,
    },
    Play {
        #[serde(default)]
        id: Option<u32>,
    },
    Next {
        #[serde(default)]
        id: Option<u32>,
    },
    Drop {
        id: u32,
    },
    Pause,
    Resume,
    /// The device's outputs: before `hello`, instead of it, with the token — the list,
    /// and the connection closed (the extension asks so without taking the device over a
    /// playing controller); after it — the list.
    Outputs {
        #[serde(default)]
        token: Option<String>,
        /// From this computer: that device's outputs, asked there (`relay`).
        #[serde(default)]
        to: Option<String>,
    },
    /// DSD this way from now on (`native`, `dop`, `pcm`, `auto`), or as started (`--dsd`):
    /// `null`.
    Dsd {
        #[serde(default)]
        mode: Option<String>,
        /// DSD made PCM at the stream's rate times this (1, 2, 4, 8, 16; 0: the most the
        /// device takes); none: as `--dsd-rate`.
        #[serde(default)]
        rate: Option<u32>,
        /// The filter making it PCM, words as `--dsd-filter`'s (`wide-soft-minimum` …), the
        /// choices not named as `--dsd-filter`; none: as `--dsd-filter`.
        #[serde(default)]
        filter: Option<String>,
    },
    /// A PCM rate the device does not take: resampled at this quality (`best`, `high`,
    /// `fast`) or refused (`never`) from now on; `null` — as started (`--resample`).
    Resample {
        #[serde(default)]
        mode: Option<String>,
    },
    /// Play on this output (one of `outputs`' ids), or as started (`--device`): `null`.
    Output {
        #[serde(default)]
        id: Option<String>,
    },
    /// The sound back for the analyzer, or not (see `vis`).
    Vis {
        #[serde(default)]
        on: bool,
    },
    Gapless {
        #[serde(default)]
        on: bool,
    },
    #[serde(other)]
    Other,
}

pub fn serve(o: Options) -> Result<()> {
    let listener = listen(&o.listen)?;
    if let Some(label) = &o.mdns {
        #[cfg(unix)]
        crate::mdns::start(&crate::mdns::Config {
            label: label.clone(),
            port: listener.local_addr()?.port(),
        });
        #[cfg(windows)]
        qlog::warn!("mDNS на Windows нет: {label}.local не отвечает");
    }
    match &o.dump {
        Some(d) => qlog::info!("слушаю {}; звук — в файл {d}", o.listen),
        // looked up again at each opening: a DAC switched on later, or plugged in anew
        None => match crate::device::path(&o.device) {
            Ok(path) => qlog::info!(
                "слушаю {}; устройство {} ({path}), DSD: {}, PCM ×{}, фильтр {}",
                o.listen,
                o.device,
                o.dsd.mode.name(),
                o.dsd.up,
                o.dsd.filter.name()
            ),
            Err(e) => qlog::warn!(
                "слушаю {}; устройства {} сейчас нет ({e:#}), DSD: {}, PCM ×{}, фильтр {}",
                o.listen,
                o.device,
                o.dsd.mode.name(),
                o.dsd.up,
                o.dsd.filter.name()
            ),
        },
    }
    let (tx, rx) = mpsc::sync_channel(256);
    let mut player = Player::new(o.device.clone(), o.dsd, o.dump.clone(), tx.clone())?;
    player.realtime = o.realtime;
    player.resample = o.resample;
    player.dump_rate = o.dump_rate;
    let able = (o.dsd.mode, player.vis.is_some());
    if o.dump.is_none() {
        let tx = tx.clone();
        // full: the thread has much to do, and the same news on its way as a rule
        if let Err(e) = hw::watch(move || drop(tx.try_send(Event::Outputs))) {
            qlog::warn!("новые выходы замечаются только с новым треком или после паузы: {e:#}");
        }
    }
    let dump = o.dump.clone();
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            // below the kernel's interrupt threads (50), above every ordinary program
            if dump.is_none() && !hw::realtime(REALTIME) {
                qlog::warn!("поток звука — без приоритета реального времени (нужен RLIMIT_RTPRIO {REALTIME})");
            }
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| player.run(&rx)));
            // no sound without it: the service starts over (its supervisor restarts it)
            qlog::error!(
                "поток звука остановился{}",
                if r.is_err() { " (паника)" } else { "" }
            );
            std::process::exit(1);
        })?;
    // what `who` answers: the device's own mDNS name, or the machine's
    let me: Arc<str> = o
        .mdns
        .clone()
        .unwrap_or_else(|| hostname().to_ascii_lowercase())
        .into();
    // the alias: the key's, the service page's (kept beside the token) over it
    crate::alias::init(
        o.sites.as_ref().map(|p| p.with_file_name("alias")),
        o.alias.clone(),
    );
    // which name the players show for it, said once at the start (0.18.4)
    match crate::alias::get() {
        Some(a) => qlog::info!("имя в плеере: {a} (id {me})"),
        None => qlog::info!("имя в плеере: {me} (короткого нет)"),
    }
    let unknown: Pending = Arc::default();
    let pairing = Arc::new(Pairing::new());
    let store = Arc::new(relay::Store::open(o.devices.clone()));
    let sites = Arc::new(crate::sites::Sites::open(o.sites.clone()));
    // the token of a reset is in the state folder, whatever file was named
    let token = match &o.state {
        Some(d) if d.join("token").exists() => read_token(&d.join("token").to_string_lossy())?,
        _ => o.token,
    };
    let sound = {
        let tx = tx.clone();
        Box::new(move |x: &[f32]| sound(&tx, x))
    };
    let door = Arc::new(Door::open(o.state.clone(), token, sites.clone(), sound));
    if o.starts
        && let Some(d) = &o.state
    {
        crate::starts::watch(door.clone(), d);
    }
    // the service's page (this computer only): what it works with
    let page = Arc::new(crate::page::Ctx {
        sites: sites.clone(),
        store: store.clone(),
        me: me.clone(),
        nonce: new_token()?,
        door: door.clone(),
    });
    if o.auto_token {
        let _ = PAIRING.set(pairing.clone());
        if door.owned() {
            pair_close();
            qlog::info!("владелец есть: новых впускает он");
        } else {
            qlog::info!("сопряжение открыто на час: расширение может взять токен само");
        }
    }
    if let Ok(a) = listener.local_addr() {
        crate::page::set_port(a.port());
    }
    let mut n = 0u64;
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let Ok(ip) = conn.peer_addr().map(|a| plain(a).ip()) else {
            continue;
        };
        // counted until past its hello (or the thread never starts)
        let Some(pending) = Unknown::take(&unknown, ip) else {
            continue;
        };
        n += 1;
        let (tx, door, me, store) = (tx.clone(), door.clone(), me.clone(), store.clone());
        let (sites, page) = (sites.clone(), page.clone());
        let auto = o.auto_token.then(|| pairing.clone());
        let spawned = std::thread::Builder::new()
            .name(format!("conn{n}"))
            .spawn(move || {
                let peer = conn
                    .peer_addr()
                    .map_or_else(|_| "?".to_string(), |a| plain(a).to_string());
                let tls = match starts_tls(&conn) {
                    Some(t) => t,
                    None => return,
                };
                // this computer's browser asking for the service's page, not a WebSocket
                if !tls && ip.is_loopback() {
                    match crate::page::kind(&conn) {
                        crate::page::Kind::Page => {
                            crate::page::serve(conn, &page);
                            drop(pending);
                            return;
                        }
                        crate::page::Kind::Nothing => return,
                        crate::page::Kind::Socket => {}
                    }
                }
                match connection(
                    conn, tls, n, &tx, &door, &me, auto, &store, &sites, able, pending,
                ) {
                    Ok(()) => qlog::info!("{peer}: отключился"),
                    Err(e) => qlog::warn!("{peer}: {e:#}"),
                }
            });
        if let Err(e) = spawned {
            qlog::error!("поток соединения не запускается: {e}");
        }
    }
    Ok(())
}

/// A TCP listener at `at`; the IPv6 any-address (`[::]`) takes IPv4 too (dual stack,
/// whatever the system's default), and without IPv6 on the machine `0.0.0.0` is used.
fn listen(at: &str) -> Result<TcpListener> {
    use socket2::{Domain, Socket, Type};
    use std::net::{SocketAddr, ToSocketAddrs};
    let addr: SocketAddr = at
        .to_socket_addrs()
        .with_context(|| format!("{at}: не адрес"))?
        .next()
        .with_context(|| format!("{at}: не адрес"))?;
    let open = |addr: SocketAddr| -> std::io::Result<TcpListener> {
        let s = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
        s.set_reuse_address(true)?;
        if let SocketAddr::V6(a) = addr
            && a.ip().is_unspecified()
        {
            s.set_only_v6(false)?;
        }
        s.bind(&addr.into())?;
        s.listen(16)?;
        Ok(s.into())
    };
    match open(addr) {
        Ok(l) => Ok(l),
        Err(e)
            if addr.ip() == std::net::IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)
                && e.raw_os_error() == Some(NO_FAMILY) =>
        {
            let v4 = SocketAddr::from(([0, 0, 0, 0], addr.port()));
            qlog::warn!("IPv6 нет: слушаю {v4}");
            open(v4).with_context(|| format!("{v4}: не слушается"))
        }
        Err(e) => Err(e).with_context(|| format!("{at}: не слушается")),
    }
}

/// The error of a socket of a family the machine lacks.
#[cfg(unix)]
const NO_FAMILY: i32 = libc::EAFNOSUPPORT;
#[cfg(windows)]
const NO_FAMILY: i32 = 10047; // WSAEAFNOSUPPORT

/// The machine's name.
pub fn hostname() -> String {
    #[cfg(unix)]
    return crate::net::hostname();
    #[cfg(windows)]
    return std::env::var("COMPUTERNAME").unwrap_or_default();
}

#[cfg(unix)]
pub use crate::mdns::{default_label, valid_label};

/// The mDNS name's label of this machine (without mDNS on Windows: only for the log).
#[cfg(windows)]
pub fn default_label() -> String {
    let host: String = hostname()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("quasar-{}", host.trim_matches('-'))
}

#[cfg(windows)]
pub fn valid_label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// The connections not past their hello, by address.
type Pending = Arc<Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>;

/// A connection not past its hello: counted (for its address) until dropped.
struct Unknown(Pending, std::net::IpAddr);

impl Unknown {
    /// Counted, if its address and all have room.
    fn take(p: &Pending, ip: std::net::IpAddr) -> Option<Self> {
        let mut m = p.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let all: usize = m.values().sum();
        let mine = m.entry(ip).or_insert(0);
        if *mine >= MAX_UNKNOWN_EACH || all >= MAX_UNKNOWN {
            return None;
        }
        *mine += 1;
        Some(Self(p.clone(), ip))
    }
}

/// How long after the service starts our extension or a page may take the token by itself.
const PAIR_WITHIN: Duration = Duration::from_secs(3600);
/// How long pairing stays open when opened again by hand (`pair_again`: the tray icon's
/// menu, the service's page, `quasar-sink pair`, a player paired before — `pair`).
const PAIR_AGAIN: Duration = Duration::from_secs(600);

/// The token given by itself only to pair: within `PAIR_WITHIN` of the start (or
/// `PAIR_AGAIN` of opening it again) and until the device is paired — the token given
/// once, or, after a start, used by someone who has it (a browser paired before, back after
/// a restart; opened by hand, it waits for the new one while the others play on).
/// Then a program in the network forging our extension's `Origin` gets nothing; other
/// browsers of the owner get the device by the extension's sync.
struct Pairing {
    /// Since when, for how long (`PAIR_AGAIN`: by hand).
    open: Mutex<(Instant, Duration)>,
    paired: AtomicBool,
}

/// The service's pairing, for the tray icon (`pair_again`); none with `--no-auto-token`.
static PAIRING: std::sync::OnceLock<Arc<Pairing>> = std::sync::OnceLock::new();

/// Opens pairing again for `PAIR_AGAIN`: the next browser (extension or page) gets the
/// token. False if the service gives no token by itself (`--no-auto-token`) or isn't up.
pub fn pair_again() -> bool {
    let Some(p) = PAIRING.get() else {
        return false;
    };
    p.again();
    qlog::info!("сопряжение открыто снова на 10 минут: один новый плеер");
    true
}

/// The answer to `pair`: for how long it is open now, or why not.
fn paired_again() -> Value {
    if pair_again() {
        json!({ "t": "pair", "seconds": PAIR_AGAIN.as_secs() })
    } else {
        json!({ "t": "denied", "why": "off" })
    }
}

/// Closes pairing: the device has an owner, who lets the others in.
pub fn pair_close() {
    if let Some(p) = PAIRING.get() {
        p.paired.store(true, Ordering::Relaxed);
    }
}

impl Pairing {
    fn new() -> Self {
        Self {
            open: Mutex::new((Instant::now(), PAIR_WITHIN)),
            paired: AtomicBool::new(false),
        }
    }
    fn window(&self) -> std::sync::MutexGuard<'_, (Instant, Duration)> {
        self.open
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn within(&self) -> bool {
        let (since, long) = *self.window();
        since.elapsed() <= long
    }
    /// Opened by hand.
    fn again(&self) {
        let mut w = self.window();
        *w = (Instant::now(), PAIR_AGAIN);
        self.paired.store(false, Ordering::Relaxed);
    }
    /// Why the token can't be given now, if it can't.
    fn closed(&self) -> Option<&'static str> {
        if self.paired.load(Ordering::Relaxed) {
            Some("paired")
        } else if !self.within() {
            Some("late")
        } else {
            None
        }
    }
    /// Takes the one giving: false if another took it first, or the time ran out.
    fn give(&self) -> bool {
        self.within()
            && self
                .paired
                .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
    }
    /// The token was used: paired before. Opened by hand, it stays open: whoever opened it
    /// has the token and goes on using it, and the new one has yet to come.
    fn used(&self) {
        if self.window().1 == PAIR_AGAIN && self.within() {
            return;
        }
        if !self.paired.swap(true, Ordering::Relaxed) && self.within() {
            qlog::info!("сопряжение закрыто: токеном уже пользуются");
        }
    }
}

impl Drop for Unknown {
    fn drop(&mut self) {
        let mut m = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

/// The answer to an HTTP request that is not a WebSocket's.
const UPGRADE_REQUIRED: &[u8] = b"HTTP/1.1 426 Upgrade Required\r\nUpgrade: websocket\r\n\
Connection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 47\r\n\r\n\
quasar-sink: WebSocket only (ws://<host>:7700)\n";

/// An address as it is: IPv4 through the dual-stack socket comes as `::ffff:a.b.c.d`.
fn plain(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

#[allow(clippy::too_many_arguments)] // what each connection shares with the service
fn connection(
    conn: TcpStream,
    tls: bool,
    n: u64,
    tx: &SyncSender<Event>,
    door: &Arc<Door>,
    me: &str,
    auto_token: Option<Arc<Pairing>>,
    store: &Arc<relay::Store>,
    sites: &crate::sites::Sites,
    // what the hello says: the DSD mode, the sound back for the analyzer
    able: (DsdMode, bool),
    pending: Unknown,
) -> Result<()> {
    let peer = plain(conn.peer_addr()?);
    let token = door.token();
    let _ = conn.set_nodelay(true);
    conn.set_read_timeout(Some(HELLO_WITHIN))?;
    conn.set_write_timeout(Some(WRITE_WITHIN))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    // a plain HTTP request (a browser, curl) is told what this is, not just cut off
    let raw = conn.try_clone()?;
    let conn = if tls {
        door.tls(conn)?
    } else {
        Wire::Plain(conn)
    };
    let mut from = None;
    let check = |req: &Request, res: Response| {
        from = req
            .headers()
            .get("origin")
            .and_then(|o| o.to_str().ok())
            .map(str::to_string);
        origin(req, res, peer.ip())
    };
    let mut ws = match tungstenite::accept_hdr_with_config(conn, check, Some(config)) {
        Ok(ws) => ws,
        Err(e) => {
            if let HandshakeError::Failure(tungstenite::Error::Protocol(_)) = &e
                && !tls
            {
                let _ = (&raw).write_all(UPGRADE_REQUIRED);
            }
            bail!("рукопожатие WebSocket: {e}");
        }
    };
    let mut first = match ws.read()? {
        Message::Text(t) => Some(t.as_str().to_string()),
        _ => None,
    };
    // through TLS: a player by its own key, or on its way to be one
    let mut who = None;
    if tls
        && from.is_none()
        && local_network(peer.ip())
        && let Some(t) = first.take()
    {
        match door.enter(&mut ws, t)? {
            door::Entry::Done => return Ok(()),
            door::Entry::On(k, t) => (who, first) = (k, Some(t)),
        }
    }
    let mut hello = first.and_then(|t| serde_json::from_str::<Cmd>(&t).ok());
    if let (Some(k), Some(c)) = (&who, &mut hello)
        && !c.by_key(k.role, &token)
    {
        hello = None;
    }
    // a page of a site (not our extension): what it may download from is its own origin,
    // whatever it claims
    let page = from.as_deref().filter(|o| page_origin(o));
    // a page's token is its site's own (allowed on the service's page), never the main one
    let ok = |t: &str| match page {
        Some(o) => sites.allows(o, t),
        None => same(t.as_bytes(), token.as_bytes()),
    };
    // what only a controller on this computer may ask: the devices in the network (`relay`)
    let here = peer.ip().is_loopback();
    let answer = |ws: &mut WebSocket<Wire>, v: Value| {
        let _ = ws.send(Message::text(v.to_string()));
        let _ = ws.close(None);
        let _ = ws.flush();
    };
    // the extension's or a program's token: paired (a site's own isn't pairing)
    let paired = || {
        if page.is_none()
            && let Some(p) = &auto_token
        {
            p.used();
        }
    };
    match &hello {
        Some(
            Cmd::Devices { token: Some(t) }
            | Cmd::Find { token: Some(t) }
            | Cmd::Forget { token: Some(t), .. },
        ) if ok(t)
            && here
            // searching and forgetting: on the service's page, not by a site's page
            && (page.is_none() || matches!(hello, Some(Cmd::Devices { .. }))) =>
        {
            paired();
            drop(pending);
            let v = match &hello {
                Some(Cmd::Find { .. }) => {
                    ws.get_ref().tcp().set_read_timeout(None)?;
                    relay::find(store, me)
                }
                Some(Cmd::Forget { id, .. }) => {
                    store.forget(id);
                    json!({ "t": "devices", "list": store.names() })
                }
                _ => {
                    // the list as kept; their names asked again behind it (the next list)
                    relay::refresh(store);
                    json!({ "t": "devices", "list": store.names() })
                }
            };
            answer(&mut ws, v);
            return Ok(());
        }
        Some(Cmd::Outputs {
            token: Some(t),
            to: Some(id),
        }) if ok(t) && here => {
            paired();
            drop(pending);
            let v = store
                .get(id)
                .map_or_else(|| json!({ "t": "gone" }), |d| relay::outputs(store, &d));
            answer(&mut ws, v);
            return Ok(());
        }
        Some(Cmd::Reset { token: Some(t) }) if page.is_none() && ok(t) && here => {
            drop(pending);
            let v = match door.reset() {
                Ok(()) => json!({ "t": "reset" }),
                Err(e) => json!({ "t": "denied", "message": format!("{e:#}") }),
            };
            answer(&mut ws, v);
            return Ok(());
        }
        // the token is asked by whoever has it already, for one more; a page of a site has
        // only its site's own, and does not let others in
        Some(Cmd::Pair { token: Some(t), to }) if page.is_none() && ok(t) => {
            paired();
            drop(pending);
            let v = match to {
                None => paired_again(),
                Some(id) if here => store
                    .get(id)
                    .map_or_else(|| json!({ "t": "gone" }), |d| relay::pair(&d)),
                Some(_) => json!({ "t": "denied" }),
            };
            answer(&mut ws, v);
            return Ok(());
        }
        Some(Cmd::Watch {
            token: Some(t),
            to: Some(id),
            me: own,
        }) if ok(t) && here => {
            drop(pending);
            let Some(dev) = store.get(id) else {
                answer(&mut ws, json!({ "t": "gone" }));
                return Ok(());
            };
            return relay::carry(&mut ws, &dev, json!({ "t": "watch", "me": own }));
        }
        Some(Cmd::Hello {
            token: t,
            site: s,
            to: Some(id),
            me: own,
        }) if ok(t) && here => {
            paired();
            drop(pending);
            let site = match page {
                Some(o) => Some(o.to_string()),
                None => s.clone().filter(|s| s.len() <= 256),
            };
            let Some(dev) = store.get(id) else {
                answer(&mut ws, json!({ "t": "gone" }));
                bail!("нет устройства {id}");
            };
            qlog::info!("{peer}: пульт для {id}");
            return relay::carry(
                &mut ws,
                &dev,
                json!({ "t": "hello", "site": site, "me": own }),
            );
        }
        _ => {}
    }
    let short = |m: Option<String>| m.filter(|m| m.len() <= 64);
    let name = || who.as_ref().map(|k| crate::players::clean_name(&k.name));
    let (site, own) = match hello {
        Some(Cmd::Watch {
            token: Some(t),
            to: None,
            me: own,
        }) if ok(&t) => {
            drop(pending);
            let (otx, orx) = mpsc::channel();
            let _ = otx.send(Message::text(
                json!({ "t": "watch", "version": env!("CARGO_PKG_VERSION") }).to_string(),
            ));
            let caller = Caller {
                site: None,
                name: name(),
                me: short(own),
            };
            tx.send(Event::Watch(n, otx, caller))
                .map_err(|_| anyhow!("поток звука остановлен"))?;
            ws.get_ref().tcp().set_read_timeout(Some(LOOK_POLL))?;
            let stays = door.stays(who.map(|k| k.key));
            let r = pump(&mut ws, n, tx, &orx, Some(watch::SILENT), stays);
            let _ = tx.send(Event::Gone(n));
            return r;
        }
        Some(Cmd::Hello {
            token: t,
            site: s,
            to: None,
            me: own,
        }) if ok(&t) => {
            paired();
            let site = match page {
                Some(o) => Some(o.to_string()),
                None => s.filter(|s| s.len() <= 256),
            };
            let site = match &who {
                Some(k) => door.came(k, site),
                None => site,
            };
            (site, short(own))
        }
        Some(Cmd::Outputs {
            token: Some(t),
            to: None,
        }) if ok(&t) => {
            paired();
            let _ = ws.send(Message::text(outputs(None).to_string()));
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        // a page of a site: its own token if the visitor allowed the site on the service's
        // page; else told to go there (`site`) — no pairing window for pages
        Some(Cmd::Token) if page.is_some() => {
            let o = page.unwrap_or_default();
            let v = match sites.token_of(o) {
                Some(t) => {
                    json!({ "t": "token", "token": t, "name": me, "alias": crate::alias::get() })
                }
                None => json!({ "t": "denied", "why": "site" }),
            };
            let given = v["t"] == "token";
            answer(&mut ws, v);
            if given {
                qlog::info!("{peer}: токен сайта выдан странице {o}");
                return Ok(());
            }
            bail!("токен не выдан: сайт {o} не разрешён (страница quasar-sink)");
        }
        Some(Cmd::Token) => {
            // our extension, and a program (no `Origin`): quasar-sink on a computer of the
            // network that carries a page to this device (`relay`) — it could claim our
            // extension's `Origin` anyway; the pairing (once, within the hour) is what guards
            let ours = from.as_deref() == Some(crate::browser::EXTENSION.trim_end_matches('/'))
                || from.is_none();
            let local = local_network(peer.ip());
            // why not, in the order the asker can do something about it
            let why = match &auto_token {
                None => Some("off"),
                Some(_) if !ours => Some("origin"),
                Some(_) if !local => Some("network"),
                Some(p) => p.closed().or_else(|| (!p.give()).then_some("paired")),
            };
            let given = why.is_none();
            let answer = match why {
                None => {
                    json!({ "t": "token", "token": &*token, "name": me, "alias": crate::alias::get() })
                }
                Some(w) => json!({ "t": "denied", "why": w }),
            };
            let _ = ws.send(Message::text(answer.to_string()));
            let _ = ws.close(None);
            let _ = ws.flush();
            if given {
                qlog::info!("{peer}: токен выдан, сопряжение закрыто");
                return Ok(());
            }
            bail!(
                "токен не выдан: {}",
                match why {
                    Some("off") => "автовыдача выключена (--no-auto-token)",
                    Some("origin") => "просит не наше расширение",
                    Some("network") => "адрес не из локальной сети",
                    Some("paired") =>
                        "устройство уже сопряжено (откройте подключение на 10 минут: из подключённого плеера, на странице службы или «quasar-sink pair»)",
                    _ =>
                        "сопряжение закрыто: прошёл час после запуска службы (откройте на 10 минут: из подключённого плеера, на странице службы или «quasar-sink pair»)",
                }
            );
        }
        // the name and version without the token: for our extension's search of the
        // network, not for a page (any site the visitor let reach this computer)
        Some(Cmd::Who) if page.is_none() => {
            let mut v = json!({
                "t": "who",
                "name": me,
                "alias": crate::alias::get(),
                "version": env!("CARGO_PKG_VERSION"),
            });
            door.tell(&mut v);
            let _ = ws.send(Message::text(v.to_string()));
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        _ => {
            let _ = ws.send(Message::text(json!({ "t": "denied" }).to_string()));
            let _ = ws.close(None);
            let _ = ws.flush();
            bail!("отказ: не тот токен");
        }
    };
    drop(pending);
    qlog::info!(
        "{peer}: пульт подключён{}{}",
        who.as_ref().map_or_else(String::new, |k| format!(
            ", {}",
            crate::players::clean_name(&k.name)
        )),
        site.as_ref()
            .map_or_else(String::new, |s| format!(", сайт {s}"))
    );
    let (otx, orx) = mpsc::channel();
    for m in greeting(able.0, able.1, site.is_some()) {
        let _ = otx.send(Message::text(m.to_string()));
    }
    let caller = Caller {
        site,
        name: name(),
        me: own,
    };
    tx.send(Event::Hello(n, otx, caller))
        .map_err(|_| anyhow!("поток звука остановлен"))?;
    ws.get_ref().tcp().set_read_timeout(Some(POLL))?;
    let r = pump(&mut ws, n, tx, &orx, None, door.stays(who.map(|k| k.key)));
    let _ = tx.send(Event::Gone(n));
    r
}

/// Whether a connection starts with TLS (a handshake's first byte is 22), looked at without
/// taking it; none: closed, or silent.
fn starts_tls(conn: &TcpStream) -> Option<bool> {
    let mut b = [0u8; 1];
    conn.set_read_timeout(Some(HELLO_WITHIN)).ok()?;
    match conn.peek(&mut b) {
        Ok(1) => Some(b[0] == 22),
        _ => None,
    }
}

/// The numbers of the service's own controllers: from here on.
const OWN: u64 = 1 << 63;

/// Plays a sound of the service's own (48 kHz, mono) through the DAC, to its end: as a
/// controller of its own, a WAV. Not over music.
fn sound(tx: &SyncSender<Event>, x: &[f32]) -> Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(OWN);
    if matches!(crate::status::get(), crate::status::Status::Playing { .. }) {
        bail!("играет музыка");
    }
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let rate = quasar_link::tune::RATE;
    let bytes = x.len() as u32 * 3;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    for part in [
        &b"RIFF"[..],
        &(bytes + 36).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &rate.to_le_bytes(),
        &(rate * 3).to_le_bytes(),
        &3u16.to_le_bytes(),
        &24u16.to_le_bytes(),
        b"data",
        &bytes.to_le_bytes(),
    ] {
        wav.extend_from_slice(part);
    }
    for v in x {
        let s = (v.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
        wav.extend_from_slice(&s.to_le_bytes()[..3]);
    }
    let (otx, orx) = mpsc::channel();
    let say = |e| tx.send(e).map_err(|_| anyhow!("поток звука остановлен"));
    say(Event::Hello(n, otx, Caller::default()))?;
    say(Event::Cmd(
        n,
        Cmd::Open {
            id: 1,
            kind: Some("wav".into()),
            first: 0,
            skip: 0,
            target: 0,
            at: 0,
            trim: 0,
            prime: 0,
            seek: false,
        },
    ))?;
    say(Event::Data(n, 1, wav.into()))?;
    say(Event::Cmd(n, Cmd::End { id: 1 }))?;
    say(Event::Cmd(n, Cmd::Play { id: Some(1) }))?;
    let until = Instant::now() + Duration::from_secs(x.len() as u64 / u64::from(rate) + 20);
    let r = loop {
        let left = until.saturating_duration_since(Instant::now());
        let Ok(m) = orx.recv_timeout(left) else {
            break Err(anyhow!("ЦАП не отвечает"));
        };
        let v: Value = m
            .to_text()
            .ok()
            .and_then(|t| serde_json::from_str(t).ok())
            .unwrap_or_default();
        match v["t"].as_str() {
            Some("ended") => break Ok(()),
            Some("error") => {
                break Err(anyhow!(
                    "{}",
                    v["message"].as_str().unwrap_or("ЦАП не открылся")
                ));
            }
            Some("taken") => break Err(anyhow!("заиграла музыка")),
            _ => {}
        }
    };
    let _ = say(Event::Gone(n));
    r
}

/// The answer to a controller's hello, by its connection's own thread: the audio thread may
/// be at a DAC that takes its time to start, and a page left without it goes away.
fn greeting(dsd: DsdMode, vis: bool, site: bool) -> [Value; 2] {
    [
        json!({
            "t": "hello",
            "version": env!("CARGO_PKG_VERSION"),
            "dsd": dsd.name(),
            // the stream's bytes by a link, from its site (`fetch`)
            "fetch": site,
            // the sound back for the analyzer (`vis`)
            "vis": vis,
            // an output may be picked (`output`)
            "outputs": true,
            // a live stream (LOAS, the site's radio) plays here: one stream with no
            // length, its bytes by the page
            "live": true,
            // told what a stream is (`about`), it says it to the players that look, and what
            // they ask for (`remote`)
            "remote": true,
            // the short name to show for the device (`alias`), if it has one
            "alias": crate::alias::get(),
        }),
        // as the worklet does first: the engine's version, for the player's About
        json!({ "t": "engine", "version": audiocore::VERSION }),
    ]
}

/// Moves messages both ways until either side is gone.
fn pump(
    ws: &mut WebSocket<Wire>,
    n: u64,
    tx: &SyncSender<Event>,
    orx: &Receiver<Message>,
    silent: Option<Duration>,
    mut stays: impl FnMut() -> bool,
) -> Result<()> {
    let stopped = || anyhow!("поток звука остановлен");
    let mut heard = Instant::now();
    loop {
        // removed by the owner, or the device was reset
        if !stays() {
            let _ = ws.send(Message::text(
                json!({ "t": "denied", "why": "removed" }).to_string(),
            ));
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        let got = ws.read();
        if got.is_ok() {
            heard = Instant::now();
        } else if silent.is_some_and(|s| heard.elapsed() > s) {
            return Ok(());
        }
        match got {
            Ok(Message::Text(t)) => match serde_json::from_str::<Cmd>(&t) {
                Ok(c) => tx.send(Event::Cmd(n, c)).map_err(|_| stopped())?,
                Err(e) => qlog::warn!("непонятное сообщение: {e}"),
            },
            Ok(Message::Binary(b)) if b.len() >= 4 => {
                let id = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                tx.send(Event::Data(n, id, b.slice(4..)))
                    .map_err(|_| stopped())?;
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // gone, with or without a closing handshake (a tab closed, a program stopped)
            Err(
                tungstenite::Error::ConnectionClosed
                | tungstenite::Error::AlreadyClosed
                | tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
                ),
            ) => {
                return Ok(());
            }
            // the same of a player through TLS, its socket closed without a word
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::UnexpectedEof => {
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
        let mut wrote = false;
        loop {
            match orx.try_recv() {
                Ok(m) => {
                    ws.write(m)?;
                    wrote = true;
                }
                Err(TryRecvError::Empty) => break,
                // another controller took over
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Ok(());
                }
            }
        }
        if wrote {
            ws.flush()?;
        }
    }
}

/// An address of the local network: this computer, a private range (IPv4 RFC 1918, IPv6
/// unique local fc00::/7) or link-local (169.254/16, fe80::/10). Never one of the
/// internet: a port forwarded to the device must not hand the token out.
pub fn local_network(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        std::net::IpAddr::V6(a) => {
            a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local()
        }
    }
}

/// Only a browser extension's page, a program (no `Origin`), or — from this computer only — a
/// page of a site (`page_origin`) may connect; each still needs the token.
#[allow(clippy::result_large_err)] // tungstenite's callback type
fn origin(req: &Request, res: Response, peer: std::net::IpAddr) -> Result<Response, ErrorResponse> {
    let Some(o) = req.headers().get("origin") else {
        return Ok(res);
    };
    let o = o.to_str().unwrap_or("");
    if [
        "chrome-extension://",
        "moz-extension://",
        "safari-web-extension://",
    ]
    .iter()
    .any(|p| o.starts_with(p))
        || (peer.to_canonical().is_loopback() && page_origin(o))
    {
        return Ok(res);
    }
    qlog::warn!("отказ странице {o}");
    let mut e = ErrorResponse::new(None);
    *e.status_mut() = StatusCode::FORBIDDEN;
    Err(e)
}

/// A page's origin the service talks to: a site on HTTPS, or one on this computer (a
/// site in development) on HTTP; only a scheme, a host and a port.
pub(crate) fn page_origin(o: &str) -> bool {
    let rest = if let Some(r) = o.strip_prefix("https://") {
        r
    } else if let Some(r) = o.strip_prefix("http://") {
        let host = r.rsplit_once(':').map_or(r, |(h, p)| {
            if p.bytes().all(|c| c.is_ascii_digit()) {
                h
            } else {
                r
            }
        });
        if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
            return false;
        }
        r
    } else {
        return false;
    };
    (1..=253).contains(&rest.len())
        && rest
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
}

/// Equal, in a time that does not tell where they differ.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// The next piece's request, sent while the one before still comes (`fetch`).
struct Spare {
    url: String,
    from: u64,
    to: u64,
    head: mpsc::Receiver<fetch::Opened>,
}

/// What the downloads of a stream took (said when it goes).
#[derive(Default)]
struct Loads {
    pieces: u32,
    bytes: u64,
    secs: f64,
    ttfb: f64,
    worst: f64,
}

/// A stream the page opened.
struct Track {
    id: u32,
    stream: Stream,
    /// Silent until enough is in (`prime`): at its start, after a seek, after a stall.
    hold: bool,
    /// The page's guess of the bytes `secs` are, before the bitrate is known.
    prime: u64,
    secs: f64,
    /// `format` sent.
    told: bool,
    /// Opened for a seek: where it landed goes to the page (`seeked`).
    seek: bool,
    /// What it is, in the controller's words.
    about: Option<About>,
    /// Given to the device: PCM frames; DSD bytes of a channel.
    written: u64,
    /// DSD bits in a frame of its PCM rate (0: PCM): the unit of its frame numbers.
    decimation: u32,
    /// Its frames a second (once `told`).
    rate: u32,
    /// The kind it was opened as, and its kbit/s when it was told.
    named: String,
    kbps: u32,
    /// AAC: the HE-AAC tools told.
    tools: u32,
    /// The offset asked for (`want`), once.
    wanted: Option<u64>,
    /// Reads that gave nothing with all of it in (a decoder that does not say it ended).
    dry: u32,
    /// A read gave nothing with bytes still in (a FLAC's metadata cut in the middle of
    /// its picture, a frame not whole): not ready again until more bytes come, however
    /// many are in — else the loop reads again at once, round and round (a core spun
    /// after each seek on a Pi until the device's download went on).
    stuck: bool,
    /// The `fetch` under way: its number (pieces of an older one are dropped) and what
    /// stops it.
    fetching: u32,
    cancel: Option<Arc<AtomicBool>>,
    /// The `fetch` under way: when it began and the bytes it brought so far (the log
    /// says how fast it comes when the sound runs out).
    fetch_at: Option<Instant>,
    fetched: u64,
    /// Its pace, and the whole file's frames (0: not known).
    pace: Option<Arc<fetch::Pace>>,
    total: u64,
    /// The next piece asked for ahead, and the file's size (0: not known yet).
    spare: Option<Spare>,
    size: u64,
    loads: Loads,
    /// The sound ran out before the end of the file: since when, and the log of it.
    stalls: Stalls,
}

/// A stream's stalls in the log: the first said, then at most one a [`STALL_LOG`] with the
/// ones not said since (how many, how long without sound) — a stream that runs dry again
/// and again (a live one with no seconds waited for: hundreds a minute) fills no log.
#[derive(Default)]
struct Stalls {
    /// The stall now: since when.
    since: Option<Instant>,
    /// When one was last said, and whether the one now was.
    said: Option<Instant>,
    loud: bool,
    unsaid: u32,
    unsaid_secs: f64,
}

impl Stalls {
    /// The sound ran out at `now`: `Some` — say it, with this after (the ones not said).
    fn dry(&mut self, now: Instant) -> Option<String> {
        self.since = Some(now);
        self.loud = self.said.is_none_or(|s| now - s >= STALL_LOG);
        if !self.loud {
            self.unsaid += 1;
            return None;
        }
        self.said = Some(now);
        Some(self.unsaid_line())
    }

    /// The sound is back at `now`: `Some(seconds)` — say how long it was gone.
    fn back(&mut self, now: Instant) -> Option<f64> {
        let a = self.since.take()?;
        let secs = (now - a).as_secs_f64();
        if self.loud {
            Some(secs)
        } else {
            self.unsaid_secs += secs;
            None
        }
    }

    /// The ones not said since the last line (and forgets them): `; …` or nothing.
    fn unsaid_line(&mut self) -> String {
        if self.unsaid == 0 {
            return String::new();
        }
        let line = format!(
            "; до этого ещё провалов: {}, без звука {:.1} с",
            self.unsaid, self.unsaid_secs
        );
        self.unsaid = 0;
        self.unsaid_secs = 0.0;
        line
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
        let more = self.stalls.unsaid_line();
        if !more.is_empty() {
            qlog::warn!("поток {}: в конце{}", self.id, more.trim_start_matches(';'));
        }
        let l = &self.loads;
        if l.pieces > 0 {
            qlog::info!(
                "поток {}: загрузок {}, {:.1} МБ, {:.2} МБ/с; первый байт — в среднем через {:.2} с, худший {:.2} с",
                self.id,
                l.pieces,
                l.bytes as f64 / 1e6,
                l.bytes as f64 / l.secs.max(0.001) / 1e6,
                l.ttfb / f64::from(l.pieces),
                l.worst
            );
        }
    }
}

impl Track {
    /// Frames (of its rate) given to the device.
    fn frames(&self) -> u64 {
        if self.decimation > 0 {
            self.written * 8 / u64::from(self.decimation)
        } else {
            self.written
        }
    }

    /// Bytes a second of its sound: of what was decoded, or of the whole file if that is
    /// more (a silent beginning says nothing of the rest); 0: not known yet.
    fn speed(&self) -> f64 {
        let whole = if self.total > 0 && self.rate > 0 {
            self.size as f64 * f64::from(self.rate) / self.total as f64
        } else {
            0.0
        };
        whole.max(f64::from(self.stream.bitrate()) * 125.0)
    }

    /// The download under way keeps the page's pace only with enough ahead: what plays now
    /// (`current`) must not wait for it.
    fn hasten(&self, current: bool) {
        if let Some(p) = &self.pace {
            p.hurry(current && (self.hold || (self.stream.pending() as f64) < self.speed() * EASY));
        }
    }

    /// The bytes that are the seconds it waits for (the worklet's `prime`).
    fn primed(&self) -> bool {
        if self.stream.all {
            return true;
        }
        if self.stuck {
            return false;
        }
        if self.secs <= 0.0 {
            return true;
        }
        let kbps = if self.told { self.stream.bitrate() } else { 0 };
        let need = if kbps > 0 {
            self.prime.max((f64::from(kbps) * 125.0 * self.secs) as u64)
        } else if self.prime > 0 {
            self.prime
        } else {
            PRIME_UNKNOWN
        };
        self.stream.pending() as u64 >= need
    }

    fn ended(&mut self) -> bool {
        if self.stream.ended() {
            return true;
        }
        // all of it in and nothing comes out (none left, or bytes it can't use: a file cut
        // short): a few tries, then it ended
        if self.stream.all && self.stream.want().is_none() {
            self.dry += 1;
        }
        self.dry > if self.stream.pending() == 0 { 2 } else { 16 }
    }
}

/// Where the sound goes.
enum Target {
    Device(Pcm),
    Dump(std::io::BufWriter<std::fs::File>, Option<Pace>),
}

/// A file written at a device's pace: at most `AHEAD` of the clock.
struct Pace {
    start: std::time::Instant,
    frames: u64,
    rate: u64,
    frame: usize,
}

impl Pace {
    const AHEAD: f64 = 0.5;

    /// Frames the clock has played.
    fn played(&self) -> u64 {
        (self.start.elapsed().as_secs_f64() * self.rate as f64) as u64
    }

    fn wrote(&mut self, bytes: usize) {
        let played = self.played();
        // fed late (an underrun): the clock goes on from now, as a device's would
        if played > self.frames {
            self.start += std::time::Duration::from_secs_f64(
                (played - self.frames) as f64 / self.rate as f64,
            );
        }
        self.frames += (bytes / self.frame.max(1)) as u64;
        let ahead = self.frames.saturating_sub(self.played()) as f64 / self.rate as f64;
        if ahead > Self::AHEAD {
            std::thread::sleep(std::time::Duration::from_secs_f64(ahead - Self::AHEAD));
        }
    }

    fn delay(&self) -> u64 {
        self.frames.saturating_sub(self.played())
    }
}

struct Dev {
    target: Target,
    out: Out,
    /// The last bytes written (as many as the device holds): what a pause cuts off.
    tail: VecDeque<u8>,
    tail_max: usize,
    underruns: u32,
}

impl Dev {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        match &mut self.target {
            Target::Device(p) => p.write(bytes, &mut self.underruns)?,
            Target::Dump(f, pace) => {
                f.write_all(bytes)?;
                if let Some(p) = pace {
                    p.wrote(bytes.len());
                }
            }
        }
        if self.tail_max > 0 {
            self.tail.extend(bytes);
            let over = self.tail.len().saturating_sub(self.tail_max);
            self.tail.drain(..over);
        }
        Ok(())
    }

    /// Frames written and not played yet.
    fn delay(&self) -> u64 {
        match &self.target {
            Target::Device(p) => p.delay(),
            Target::Dump(_, pace) => pace.as_ref().map_or(0, Pace::delay),
        }
    }

    fn cut(&mut self) {
        if let Target::Device(p) = &mut self.target
            && let Err(e) = p.cut()
        {
            qlog::warn!("сброс буфера ЦАП: {e:#}");
        }
        self.tail.clear();
    }

    /// Lets the device go; `drain`: what is in it plays out first.
    fn close(mut self, drain: bool) {
        match &mut self.target {
            Target::Device(p) if drain => {
                if let Err(e) = p.drain() {
                    qlog::warn!("ЦАП: {e:#}");
                }
            }
            Target::Dump(f, _) => {
                let _ = f.flush();
            }
            Target::Device(_) => {}
        }
        if self.underruns > 0 {
            qlog::warn!("опустошений буфера ЦАП: {}", self.underruns);
        }
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        device::auto_plays(None);
    }
}

/// An output as it was listed.
#[derive(PartialEq, Eq)]
struct Seen {
    path: String,
    name: String,
    usb: bool,
}

fn seen(list: &[Listed]) -> Vec<Seen> {
    list.iter()
        .filter_map(|l| {
            Some(Seen {
                path: hw::device_path(&l.spec).ok()?,
                name: l.name.clone(),
                usb: l.usb,
            })
        })
        .collect()
}

/// After the news of an output, before it is looked at: they come in a bunch.
const SETTLED: Duration = Duration::from_millis(300);
/// Between the tries of a DAC that does not open yet; then the sound stays where it is.
const MOVES: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

struct Player {
    /// The device as named (`--device`: `auto`, `hw:CARD=DAC,DEV=0` …), the output the
    /// controller picked instead (one of `hw::list`), and the device's file when last opened.
    spec: String,
    chosen: Option<String>,
    path: String,
    /// DSD as started (`--dsd`), and as the controller said instead.
    mode: DsdWay,
    said: Option<DsdWay>,
    /// Resampling as started (`--resample`), and as the controller said instead.
    resample: device::Resample,
    said_resample: Option<device::Resample>,
    /// `Options::dump_rate`.
    dump_rate: Option<u32>,
    /// The controller's connection found gone while sending to it (see `send`).
    lost: bool,
    dump: Option<String>,
    /// The file at a device's pace (`Options::realtime`).
    realtime: bool,
    /// The controller: its number and what goes to it.
    ctl: Option<(u64, Sender<Message>)>,
    /// Let in, not playing yet (`Waiting`).
    others: Vec<Waiting>,
    /// Who it is; its site: `fetch` only from there.
    who: Caller,
    /// The players that look, and what they see: kept while a pause has no stream open.
    watch: Watch,
    seen: Option<Now>,
    /// The last `out`.
    told_out: Value,
    /// The controller said what it plays: it does what it is asked (`remote`).
    knows: bool,
    /// Paused by one of them, and the controller does not know such things (no `about`): what
    /// it plays next is heard.
    held: bool,
    /// The audio thread's own channel: where fetches send their pieces.
    me: SyncSender<Event>,
    /// The analyzer's feed (see `vis`), and whether the controller wants it.
    vis: Option<Vis>,
    vis_on: bool,
    tracks: HashMap<u32, Track>,
    cur: Option<u32>,
    next: Option<u32>,
    paused: bool,
    gapless: bool,
    dev: Option<Dev>,
    /// The outputs as last looked at (`look`), and when to look again: the news come in
    /// a bunch, and a DAC just plugged in is not ready at once.
    outputs: Vec<Seen>,
    look: Option<Instant>,
    looks: usize,
    /// The output to open whatever `auto` says: the last move did not come off.
    pin: Option<String>,
    /// The output it played on is gone, and it plays on where the system does.
    astray: bool,
    /// The output that did not start: not tried again until something is plugged in or out,
    /// or the listener picks another.
    dead: Option<String>,
    /// How the device is opened for each kind of stream (asking it takes it a moment).
    memo: HashMap<Kind, Out>,
    /// What a pause cut off: played first when the sound goes on (in the same format).
    refeed: Vec<u8>,
    refeed_out: Option<Out>,
    /// DoP markers and part-groups go on across writes; anew after a cut.
    conv: out::Dsd,
    /// PCM at a rate the device does not take: resampled (the filter's state goes on
    /// across writes and gapless tracks of one rate; anew after a cut).
    rs: Option<out::Resampled>,
    /// The stream it said "waiting" for (once a stall).
    waiting: Option<u32>,
    reported: Instant,
    pcm: Vec<f32>,
    dsd: Vec<u8>,
    bytes: Vec<u8>,
}

impl Player {
    fn new(
        spec: String,
        mode: DsdWay,
        dump: Option<String>,
        me: SyncSender<Event>,
    ) -> Result<Self> {
        Ok(Self {
            spec,
            chosen: None,
            path: String::new(),
            mode,
            said: None,
            resample: device::Resample::default(),
            said_resample: None,
            dump_rate: None,
            lost: false,
            dump,
            realtime: false,
            ctl: None,
            others: Vec::new(),
            who: Caller::default(),
            watch: Watch::default(),
            seen: None,
            told_out: Value::Null,
            knows: false,
            held: false,
            vis: {
                let me = me.clone();
                // full: the piece is dropped, the page's view skips a beat
                Vis::start(move |f| match me.try_send(Event::Vis(f)) {
                    Ok(()) | Err(mpsc::TrySendError::Full(_)) => true,
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                })
            },
            vis_on: false,
            me,
            tracks: HashMap::new(),
            cur: None,
            next: None,
            paused: false,
            gapless: true,
            dev: None,
            outputs: Vec::new(),
            look: None,
            looks: 0,
            pin: None,
            astray: false,
            dead: None,
            memo: HashMap::new(),
            refeed: Vec::new(),
            refeed_out: None,
            conv: out::Dsd::new(),
            rs: None,
            waiting: None,
            reported: Instant::now(),
            pcm: Vec::new(),
            dsd: Vec::new(),
            bytes: Vec::new(),
        })
    }

    fn run(&mut self, rx: &Receiver<Event>) {
        if self.dump.is_none() {
            self.outputs = seen(&hw::list());
        }
        loop {
            // nothing to write: wait for a message (or the time to report, to let the
            // device go)
            if !self.sounding() {
                match rx.recv_timeout(REPORT) {
                    Ok(e) => self.event(e),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            // what came meanwhile (bounded: the sound goes on between)
            for _ in 0..64 {
                match rx.try_recv() {
                    Ok(e) => self.event(e),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if self.look.is_some_and(|at| Instant::now() >= at) {
                self.look();
            }
            self.step();
            self.report();
            self.show();
            if std::mem::take(&mut self.lost) && self.ctl.is_none() {
                qlog::info!("пульт пропал");
                self.stop();
            }
            self.let_go();
        }
    }

    /// There is sound to write now.
    fn sounding(&self) -> bool {
        !self.paused
            && self
                .cur
                .and_then(|id| self.tracks.get(&id))
                .is_some_and(|t| !t.hold || t.primed())
    }

    /// To the controller. Its connection gone (its `Gone` still on the way): it is let go
    /// here, all it played stopped at the loop's next turn (`lost`) — `Gone` no longer
    /// matches a controller that is not there, and the DAC stayed held, silent, until the
    /// next controller came.
    fn send(&mut self, v: &Value) {
        if let Some((_, tx)) = &self.ctl
            && tx.send(Message::text(v.to_string())).is_err()
        {
            self.ctl = None;
            self.lost = true;
        }
    }

    fn event(&mut self, e: Event) {
        let ours =
            |n: u64, ctl: &Option<(u64, Sender<Message>)>| ctl.as_ref().is_some_and(|c| c.0 == n);
        match e {
            Event::Watch(n, tx, who) => {
                // too many: its connection ends with its `Sender`
                if !self.watch.add(n, tx, who) {
                    qlog::warn!(
                        "смотрят уже {} плееров: ещё один не принят",
                        watch::MAX_WATCHERS
                    );
                }
            }
            Event::Gone(n) if self.watch.get(n).is_some() => self.watch.gone(n),
            Event::Cmd(n, Cmd::Remote { r#do, at, track }) if self.watch.get(n).is_some() => {
                self.remote(n, r#do, at, track);
            }
            Event::Hello(n, tx, who) => {
                if self.ctl.is_none() {
                    self.seat(n, tx, who);
                    return;
                }
                if self.others.len() >= MAX_WAITING {
                    // the oldest: its connection ends with its `Sender`
                    self.others.remove(0);
                }
                self.others.push(Waiting::new(n, tx, who));
            }
            Event::Gone(n) if self.others.iter().any(|w| w.n == n) => {
                self.others.retain(|w| w.n != n);
            }
            Event::Cmd(n, c) if self.others.iter().any(|w| w.n == n) => {
                self.waits(n, Said::Cmd(c));
            }
            Event::Data(n, id, b) if self.others.iter().any(|w| w.n == n) => {
                self.waits(n, Said::Data(id, b));
            }
            // ours, or none is there (found gone while sending: `lost`) — all it played stops
            Event::Gone(n) if ours(n, &self.ctl) || self.ctl.is_none() => {
                self.ctl = None;
                self.lost = false;
                self.stop();
            }
            Event::Cmd(n, c) if ours(n, &self.ctl) => self.command(c),
            Event::Data(n, id, b) if ours(n, &self.ctl) => self.data(id, &b),
            Event::Outputs => {
                self.look = Some(Instant::now() + SETTLED);
                self.looks = 0;
            }
            Event::Vis(f) => {
                if self.vis_on
                    && let Some((_, tx)) = &self.ctl
                {
                    let _ = tx.send(Message::binary(f));
                }
            }
            Event::Fetched(n, id, k, b) if ours(n, &self.ctl) => {
                if let Some(t) = self.tracks.get_mut(&id)
                    && t.fetching == k
                {
                    t.fetched += b.len() as u64;
                    self.data(id, &b);
                    self.hasten(id);
                }
            }
            Event::FetchDone(n, id, k, d) if ours(n, &self.ctl) => {
                let Some(t) = self.tracks.get_mut(&id) else {
                    return;
                };
                if t.fetching != k {
                    return;
                }
                t.cancel = None;
                t.pace = None;
                if let Some(e) = &d.error {
                    qlog::warn!("загрузка потока {id}: {e}");
                }
                if d.size > 0 {
                    t.size = d.size;
                }
                // slower than the sound plays, or the first byte late: said (the bitrate
                // known); all of them when the stream goes (`Loads`)
                let secs = t.fetch_at.take().map_or(0.0, |a| a.elapsed().as_secs_f64());
                let l = &mut t.loads;
                l.pieces += 1;
                l.bytes += d.got;
                l.secs += secs;
                l.ttfb += d.ttfb;
                l.worst = l.worst.max(d.ttfb);
                let need = f64::from(t.stream.bitrate()) * 125.0;
                if (t.told && need > 0.0 && secs >= 1.0 && (d.got as f64) < need * secs)
                    || d.ttfb >= 1.0
                {
                    qlog::warn!(
                        "загрузка потока {id}: {:.1} МБ за {secs:.1} с — {:.2} МБ/с (звук — {:.2}), первый байт через {:.2} с",
                        d.got as f64 / 1e6,
                        d.got as f64 / secs.max(0.001) / 1e6,
                        need / 1e6,
                        d.ttfb
                    );
                }
                self.send(&json!({
                    "t": "got",
                    "id": id,
                    "status": d.status,
                    "size": d.size,
                    "n": d.got,
                    "error": d.error,
                    "cancelled": d.cancelled,
                }));
            }
            _ => {}
        }
    }

    /// The controller from now on; the one before it, if any, is told and let go.
    fn seat(&mut self, n: u64, tx: Sender<Message>, who: Caller) {
        if self.ctl.is_some() {
            qlog::info!("играет новый пульт: прежний отключён");
            // not a connection broken: another page plays now, this one is to stay quiet
            self.send(&json!({ "t": "taken" }));
        }
        self.stop();
        self.lost = false;
        // the device may have changed meanwhile
        self.memo.clear();
        self.ctl = Some((n, tx));
        self.who = who;
        // a new controller says its own output, if any
        self.chosen = None;
        self.pin = None;
        self.astray = false;
        self.said = None;
        self.said_resample = None;
    }

    /// What a player says before it plays: kept, and once it plays the device is its.
    fn waits(&mut self, n: u64, s: Said) {
        let Some(i) = self.others.iter().position(|w| w.n == n) else {
            return;
        };
        let w = &mut self.others[i];
        if matches!(s, Said::Cmd(Cmd::Outputs { .. })) {
            let v = outputs(w.output());
            let _ = w.tx.send(Message::text(v.to_string()));
            return;
        }
        if !w.keep(s) {
            qlog::info!("пульт на паузе прислал лишнее: отключён до «играть»");
            self.others.remove(i);
            return;
        }
        if !w.plays() {
            return;
        }
        let w = self.others.remove(i);
        self.seat(w.n, w.tx, w.who);
        for s in w.said {
            match s {
                Said::Cmd(c) => self.command(c),
                Said::Data(id, b) => self.data(id, &b),
            }
        }
    }

    /// Everything stops and is forgotten; the device is let go.
    fn stop(&mut self) {
        self.tracks.clear();
        self.who = Caller::default();
        self.seen = None;
        self.told_out = Value::Null;
        self.knows = false;
        self.held = false;
        self.vis_on = false;
        self.cur = None;
        self.next = None;
        self.paused = false;
        self.refeed.clear();
        self.rs = None;
        self.waiting = None;
        if let Some(mut d) = self.dev.take() {
            d.cut();
            d.close(false);
            qlog::info!("ЦАП свободен");
            crate::status::set(crate::status::Status::Idle);
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Open {
                id,
                kind,
                first,
                skip,
                target,
                at,
                trim,
                prime,
                seek,
            } => {
                let kind = kind.unwrap_or_else(|| "mp3".into());
                if self.tracks.len() >= MAX_STREAMS && !self.tracks.contains_key(&id) {
                    self.send(
                        &json!({ "t": "error", "id": id, "message": "слишком много потоков" }),
                    );
                    return;
                }
                let start = Start {
                    first,
                    skip,
                    target,
                    at,
                    trim,
                };
                match Stream::new(&kind, start) {
                    Ok(stream) => {
                        if seek {
                            qlog::info!("поток {id}: перемотка");
                        }
                        self.tracks.insert(
                            id,
                            Track {
                                id,
                                stream,
                                hold: true,
                                prime,
                                secs: PRIME,
                                told: false,
                                seek,
                                about: None,
                                written: 0,
                                decimation: 0,
                                rate: 0,
                                named: kind,
                                kbps: 0,
                                tools: 0,
                                wanted: None,
                                dry: 0,
                                stuck: false,
                                fetching: 0,
                                cancel: None,
                                fetch_at: None,
                                fetched: 0,
                                pace: None,
                                total: 0,
                                spare: None,
                                size: 0,
                                loads: Loads::default(),
                                stalls: Stalls::default(),
                            },
                        );
                    }
                    Err(_) => self.send(&json!({ "t": "unsupported", "id": id, "kind": kind })),
                }
            }
            Cmd::End { id } => {
                if let Some(t) = self.tracks.get_mut(&id) {
                    t.stream.finish();
                    t.stuck = false;
                }
                self.want(id);
            }
            Cmd::Jump { id, at } => {
                if let Some(t) = self.tracks.get_mut(&id) {
                    // bytes from elsewhere: a fetch under way is not wanted any more
                    if let Some(c) = t.cancel.take() {
                        c.store(true, Ordering::Relaxed);
                    }
                    t.fetching += 1;
                    t.stream.jump(at);
                    t.wanted = None;
                }
            }
            Cmd::Fetch {
                id,
                url,
                from,
                to,
                pace,
            } => self.fetch(id, url, from, to, pace),
            Cmd::Prime { id, seconds, bytes } => {
                if let Some(t) = self.tracks.get_mut(&id) {
                    t.prime = bytes;
                    if let Some(s) = seconds.filter(|s| s.is_finite() && *s >= 0.0) {
                        t.secs = s;
                    }
                }
            }
            Cmd::Fail { id } => {
                if self.tracks.contains_key(&id) {
                    self.send(&json!({ "t": "error", "id": id }));
                }
            }
            Cmd::Play { id } => {
                let id = id.filter(|i| self.tracks.contains_key(i));
                if let Some(t) = id.and_then(|i| self.tracks.get_mut(&i)) {
                    t.hold = true;
                }
                if let Some(c) = self.cur
                    && Some(c) != id
                {
                    self.tracks.remove(&c);
                }
                if self.next == id {
                    self.next = None;
                }
                self.cur = id;
                if std::mem::take(&mut self.held) && id.is_some() {
                    self.paused = false;
                }
                self.waiting = None;
                // a switch or a seek: what the device still holds is the old sound
                self.refeed.clear();
                self.conv = out::Dsd::new();
                self.rs = None;
                if let Some(d) = &mut self.dev {
                    d.cut();
                }
            }
            Cmd::Next { id } => {
                let id = id.filter(|i| self.tracks.contains_key(i));
                if let Some(n) = self.next
                    && Some(n) != id
                {
                    self.tracks.remove(&n);
                }
                self.next = id;
            }
            Cmd::Drop { id } => {
                self.tracks.remove(&id);
                if self.cur == Some(id) {
                    self.cur = None;
                    if let Some(d) = &mut self.dev {
                        d.cut();
                    }
                }
                if self.next == Some(id) {
                    self.next = None;
                }
            }
            Cmd::Pause => {
                self.held = false;
                if !self.paused {
                    self.paused = true;
                    self.pause();
                }
            }
            Cmd::Resume => {
                self.held = false;
                self.paused = false;
            }
            Cmd::About { id, about } => {
                let about = about.clean();
                self.knows = true;
                match id {
                    Some(id) => {
                        if let Some(t) = self.tracks.get_mut(&id) {
                            t.about = Some(about);
                        }
                    }
                    // paused, with no stream open
                    None if self.cur.is_none() => {
                        let was = self.seen.take();
                        self.seen = Some(Now {
                            at: about.at,
                            pace: Going::Paused,
                            sound: was.map_or(Value::Null, |w| w.sound),
                            out: self.told_out.clone(),
                            ahead: 0.0,
                            about: Some(about),
                        });
                    }
                    None => {}
                }
            }
            Cmd::Gapless { on } => self.gapless = on,
            Cmd::Vis { on } => self.vis_on = on && self.vis.is_some(),
            Cmd::Outputs { .. } => {
                let v = outputs(self.chosen.as_deref());
                self.send(&v);
            }
            Cmd::Output { id } => self.output(id),
            Cmd::Dsd { mode, rate, filter } => self.dsd(mode, rate, filter),
            Cmd::Resample { mode } => self.resample(mode),
            Cmd::Hello { .. }
            | Cmd::Who
            | Cmd::Token
            | Cmd::Pair { .. }
            | Cmd::Reset { .. }
            | Cmd::Devices { .. }
            | Cmd::Find { .. }
            | Cmd::Forget { .. }
            | Cmd::Watch { .. }
            | Cmd::Remote { .. }
            | Cmd::Other => {}
        }
    }

    /// What a player that looks asks for (see `watch`).
    fn remote(&mut self, n: u64, what: Do, at: f64, track: Option<u64>) {
        if self.ctl.is_none() {
            return;
        }
        let Some(w) = self.watch.get(n) else { return };
        // meant for a track that is over: a pause and a stop hold for any
        if !matches!(what, Do::Pause | Do::Stop) && track.is_some_and(|t| t != self.watch.track()) {
            return;
        }
        qlog::info!(
            "{} — с другого плеера{}",
            what.words(),
            w.who
                .name
                .as_ref()
                .map_or_else(String::new, |n| format!(", {n}"))
        );
        // one that says what it plays does what it is asked
        let can = match (what, self.seen.as_ref().and_then(|s| s.about.as_ref())) {
            (Do::Seek, Some(a)) => a.seek && at.is_finite() && at >= 0.0,
            (Do::Next, Some(a)) => a.next,
            (Do::Prev, Some(a)) => a.prev,
            (Do::Seek | Do::Next | Do::Prev, None) => false,
            _ => true,
        };
        if !can {
            return;
        }
        match what {
            Do::Stop => {
                // as another one's music would: it stays quiet, and may say why
                self.send(&json!({ "t": "taken", "why": "stop" }));
                self.ctl = None;
                self.lost = false;
                self.stop();
                return;
            }
            Do::Pause => {
                self.command(Cmd::Pause);
                self.held = !self.knows;
            }
            Do::Resume if !self.knows => self.command(Cmd::Resume),
            _ => {}
        }
        if self.knows {
            let at = at.max(0.0);
            self.send(&json!({ "t": "remote", "do": what.name(), "at": at }));
        }
    }

    /// What plays, to the players that look.
    fn show(&mut self) {
        match self.cur.and_then(|id| self.tracks.get(&id)) {
            Some(t) => {
                let at = t.about.as_ref().map_or(0.0, |a| a.at);
                let heard = if t.rate > 0 {
                    t.frames().saturating_sub(self.held_frames(t)) as f64 / f64::from(t.rate)
                } else {
                    0.0
                };
                let kbps = t.stream.bitrate();
                let (rate, bits) = match t.stream.kind() {
                    Some(Kind::Pcm { rate, bits }) => (rate, bits),
                    Some(Kind::Dsd { rate, .. }) => (rate, 1),
                    None => (0, 0),
                };
                self.seen = Some(Now {
                    sound: if t.told {
                        json!({ "kind": t.named, "rate": rate, "bits": bits, "kbps": t.kbps })
                    } else {
                        Value::Null
                    },
                    out: self.told_out.clone(),
                    ahead: if kbps > 0 {
                        t.stream.pending() as f64 / (f64::from(kbps) * 125.0)
                    } else {
                        0.0
                    },
                    about: t.about.clone(),
                    at: at + heard,
                    pace: if self.paused {
                        Going::Paused
                    } else if t.hold {
                        Going::Waiting
                    } else {
                        Going::Playing
                    },
                });
            }
            // paused with no stream (a station, a seek meanwhile): as it was
            None if self.paused && self.ctl.is_some() => {
                if let Some(s) = &mut self.seen {
                    s.pace = Going::Paused;
                }
            }
            None => self.seen = None,
        }
        // not a sound of its own (`sound`)
        let own = self.ctl.as_ref().is_some_and(|c| c.0 >= OWN);
        if !self.watch.is_empty() && !own {
            let ctl = self.ctl.is_some().then_some(&self.who);
            self.watch.tell(self.seen.clone(), ctl, Instant::now());
        }
    }

    /// A range of the stream's file from its site, in a thread of its own; refused (`got`
    /// with status 0) if not the site's, too large, or the stream has a fetch under way.
    fn fetch(&mut self, id: u32, url: String, from: u64, to: u64, pace: u64) {
        let Some((n, _)) = self.ctl.as_ref().map(|c| (c.0, ())) else {
            return;
        };
        let ok = self
            .who
            .site
            .as_deref()
            .is_some_and(|s| fetch::allowed(&url, s))
            && to >= from
            && to - from < fetch::MAX_RANGE;
        let Some(t) = self.tracks.get_mut(&id) else {
            return;
        };
        let refuse = |why: &str| json!({ "t": "got", "id": id, "status": 0, "n": 0, "error": why });
        if !ok {
            qlog::warn!("загрузка потока {id}: адрес не своего сайта или слишком много");
            let v = refuse("refused");
            self.send(&v);
            return;
        }
        if t.cancel.is_some() {
            let v = refuse("busy");
            self.send(&v);
            return;
        }
        t.fetching += 1;
        t.fetch_at = Some(Instant::now());
        t.fetched = 0;
        let k = t.fetching;
        let cancel = Arc::new(AtomicBool::new(false));
        t.cancel = Some(cancel.clone());
        let pace = Arc::new(fetch::Pace::new(pace));
        t.pace = Some(pace.clone());
        t.hasten(self.cur == Some(id));
        // this piece asked for ahead (the same link, from here, as far at least)
        let ahead = t
            .spare
            .take()
            .filter(|s| s.url == url && s.from == from && s.to >= to)
            .map(|s| s.head);
        // and the next one now, as long as this, unless this one reaches the end: its
        // head comes while this one's body does
        let (a, len) = (to + 1, to - from + 1);
        if t.size == 0 || a < t.size {
            let b = if t.size > 0 {
                (a + len - 1).min(t.size - 1)
            } else {
                a + len - 1
            };
            let (tx, head) = mpsc::sync_channel(1);
            let u = url.clone();
            if std::thread::Builder::new()
                .name(format!("next{id}"))
                .spawn(move || {
                    let _ = tx.send(fetch::open(&u, a, b));
                })
                .is_ok()
            {
                t.spare = Some(Spare {
                    url: url.clone(),
                    from: a,
                    to: b,
                    head,
                });
            }
        }
        let me = self.me.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("fetch{id}"))
            .spawn(move || {
                let at = Instant::now();
                let mut head = ahead
                    .and_then(|h| h.recv().ok())
                    .filter(fetch::Opened::ok)
                    .unwrap_or_else(|| fetch::open(&url, from, to));
                head.ttfb = at.elapsed().as_secs_f64();
                let done = fetch::read(head, from, to, &pace, &cancel, |b| {
                    !cancel.load(Ordering::Relaxed) && me.send(Event::Fetched(n, id, k, b)).is_ok()
                });
                let _ = me.send(Event::FetchDone(n, id, k, done));
            });
        if spawned.is_err()
            && let Some(t) = self.tracks.get_mut(&id)
        {
            t.cancel = None;
            t.pace = None;
            let v = refuse("no thread");
            self.send(&v);
        }
    }

    /// See `Track::hasten`.
    fn hasten(&self, id: u32) {
        if let Some(t) = self.tracks.get(&id) {
            t.hasten(self.cur == Some(id));
        }
    }

    fn data(&mut self, id: u32, b: &[u8]) {
        let Some(t) = self.tracks.get_mut(&id) else {
            return;
        };
        if t.stream.pending() + b.len() > MAX_AHEAD {
            self.tracks.remove(&id);
            self.send(
                &json!({ "t": "error", "id": id, "message": "поток слишком далеко впереди" }),
            );
            return;
        }
        t.stream.push(b);
        t.stuck = false;
        self.want(id);
    }

    /// AAC in MP4: the bytes it needs from elsewhere in the file, asked once.
    fn want(&mut self, id: u32) {
        let Some(t) = self.tracks.get_mut(&id) else {
            return;
        };
        if let Some(at) = t.stream.want()
            && t.wanted != Some(at)
        {
            t.wanted = Some(at);
            self.send(&json!({ "t": "want", "id": id, "at": at }));
        }
    }

    /// Paused: the device is let go; what it held and had not played is kept for later.
    fn pause(&mut self) {
        let Some(mut d) = self.dev.take() else {
            return;
        };
        let fb = d.out.format.bytes() * 2;
        let keep = (usize::try_from(d.delay()).unwrap_or(0) * fb).min(d.tail.len());
        self.refeed.clear();
        self.refeed.extend(d.tail.range(d.tail.len() - keep..));
        self.refeed_out = Some(d.out);
        d.cut();
        d.close(false);
        qlog::info!("пауза: ЦАП свободен");
        crate::status::set(crate::status::Status::Idle);
    }

    fn wait(&mut self, id: u32) {
        if self.waiting != Some(id) {
            self.waiting = Some(id);
            self.send(&json!({ "t": "waiting", "id": id }));
        }
    }

    /// Writes the next piece of sound of the stream playing.
    fn step(&mut self) {
        if self.paused {
            return;
        }
        let Some(id) = self.cur else { return };
        let Some(t) = self.tracks.get_mut(&id) else {
            self.cur = None;
            return;
        };
        if t.hold {
            if !t.primed() {
                self.wait(id);
                return;
            }
            t.hold = false;
        }
        let dsd = t.stream.is_dsd();
        let n = match t.stream.kind() {
            Some(Kind::Pcm { rate, .. }) => {
                let k = 2 * (rate / CHUNKS_A_SECOND).max(64) as usize;
                self.pcm.resize(k, 0.0);
                t.stream.read_pcm(&mut self.pcm)
            }
            Some(Kind::Dsd { rate, .. }) => {
                let k = 2 * (rate / 8 / CHUNKS_A_SECOND).max(64) as usize;
                self.dsd.resize(k, 0);
                t.stream.read_dsd(&mut self.dsd)
            }
            // the first read: the kind is known after it
            None if dsd => {
                self.dsd.resize(16_384, 0);
                t.stream.read_dsd(&mut self.dsd)
            }
            None => {
                self.pcm.resize(4_096, 0.0);
                t.stream.read_pcm(&mut self.pcm)
            }
        };
        if n == 0 {
            if t.ended() {
                self.end(id);
            } else {
                // the bytes ran out before the end: a few seconds are waited for again,
                // and at least one more piece
                // (not at the start: the page's first piece is a fraction of a second)
                if t.stalls.since.is_none()
                    && t.rate > 0
                    && t.frames() >= u64::from(t.rate)
                    && let Some(more) = t.stalls.dry(Instant::now())
                {
                    let how = match t.fetch_at {
                        Some(a) => {
                            let s = a.elapsed().as_secs_f64().max(0.001);
                            format!(
                                "загрузка идёт: {:.1} МБ за {s:.1} с ({:.2} МБ/с)",
                                t.fetched as f64 / 1e6,
                                t.fetched as f64 / s / 1e6
                            )
                        }
                        None => "загрузки нет (байты шлёт страница)".into(),
                    };
                    qlog::warn!(
                        "поток {id}: звук кончился раньше файла, жду {:.0} с звука; {how}{more}",
                        t.secs
                    );
                }
                t.hold = true;
                t.stuck = true;
                t.hasten(true);
                self.want(id);
                self.wait(id);
            }
            return;
        }
        self.waiting = None;
        t.stuck = false;
        t.dry = 0;
        if let Some(secs) = t.stalls.back(Instant::now()) {
            qlog::info!("поток {id}: звук снова через {secs:.1} с");
        }
        let Some(kind) = t.stream.kind() else { return };
        if let Kind::Dsd { decimation, .. } = kind {
            t.decimation = decimation;
        }
        if !t.told
            && let Some(f) = t.stream.facts()
        {
            t.told = true;
            t.rate = f.rate;
            t.kbps = f.bitrate;
            t.total = u64::try_from(f.total).unwrap_or(0);
            let landed = t.seek.then(|| t.stream.landed()).flatten();
            let rate = f.rate;
            let mut v = serde_json::to_value(&f).unwrap_or_default();
            v["t"] = json!("format");
            v["id"] = json!(id);
            self.send(&v);
            if let Some(at) = landed {
                if let Some(a) = self.tracks.get_mut(&id).and_then(|t| t.about.as_mut()) {
                    a.at = at as f64 / f64::from(rate);
                }
                self.send(&json!({ "t": "seeked", "id": id, "at": at as f64 / f64::from(rate) }));
            }
        }
        // AAC: the tools of HE-AAC as they show (parametric stereo may start later)
        if let Some(t) = self.tracks.get_mut(&id) {
            let tools = t.stream.tools();
            if tools & !t.tools != 0 {
                t.tools |= tools;
                let (tools, rate) = (t.tools, t.rate);
                self.send(&json!({ "t": "tools", "id": id, "tools": tools, "rate": rate }));
            }
        }
        let out = match self.device(kind) {
            Ok(o) => o,
            Err(e) => {
                let busy = e
                    .chain()
                    .find_map(|c| c.downcast_ref::<Busy>())
                    .map(|b| b.to_string());
                qlog::warn!("{e:#}");
                crate::status::set(crate::status::Status::Error(format!("{e:#}")));
                self.send(
                    &json!({ "t": "error", "id": id, "message": format!("{e:#}"), "busy": busy }),
                );
                self.tracks.remove(&id);
                self.cur = None;
                return;
            }
        };
        self.bytes.clear();
        match kind {
            Kind::Pcm { bits, .. } => match out.from {
                Some((from, q)) => {
                    let same =
                        |r: &out::Resampled| r.from == from && r.to == out.rate && r.quality() == q;
                    if !self.rs.as_ref().is_some_and(same) {
                        self.rs = Some(out::Resampled::new(from, out.rate, q));
                    }
                    if let Some(r) = &mut self.rs {
                        r.put(&self.pcm[..n], out.format, &mut self.bytes);
                    }
                }
                None => out::pcm(&self.pcm[..n], bits, out.format, &mut self.bytes),
            },
            Kind::Dsd { .. } => self.conv.put(&self.dsd[..n], out, &mut self.bytes),
        }
        let Some(d) = &mut self.dev else { return };
        let refeed = std::mem::take(&mut self.refeed);
        let r = d.write(&refeed).and_then(|()| d.write(&self.bytes));
        if let Err(e) = r {
            // pulled out: the sound goes on, on the system's output (less than half a second
            // of it, what the DAC held, is lost)
            if self.gone() {
                return;
            }
            qlog::error!("ЦАП: {e:#}");
            crate::status::set(crate::status::Status::Error(format!("{e:#}")));
            self.send(&json!({ "t": "error", "id": id, "message": format!("ЦАП: {e:#}") }));
            if let Some(d) = self.dev.take() {
                d.close(false);
            }
            self.tracks.remove(&id);
            self.cur = None;
            return;
        }
        if let Some(t) = self.tracks.get_mut(&id) {
            if self.vis_on
                && let Some(v) = &self.vis
            {
                let sound = match kind {
                    Kind::Pcm { .. } => vis::Sound::Pcm(self.pcm[..n].to_vec()),
                    Kind::Dsd { rate, .. } => vis::Sound::Dsd {
                        dsd_rate: rate,
                        bytes: self.dsd[..n].to_vec(),
                    },
                };
                v.send(vis::Piece {
                    id,
                    pos: t.frames(),
                    rate: t.rate,
                    sound,
                });
            }
            t.written += n as u64 / 2;
        }
    }

    /// The stream played out: with gapless, the next one goes on at once.
    fn end(&mut self, id: u32) {
        let next = if self.gapless { self.next } else { None };
        self.next = None;
        self.send(&json!({ "t": "ended", "id": id, "next": next }));
        self.tracks.remove(&id);
        self.cur = next;
        match next.and_then(|n| self.tracks.get_mut(&n)) {
            Some(t) => t.hold = false,
            // nothing follows: what the device holds plays out, and it is let go
            None => {
                self.flush_rs();
                self.let_go();
            }
        }
    }

    /// An output came or went: said in the log; what plays moves to the output it is meant
    /// for, once that one can be opened.
    fn look(&mut self) {
        self.look = None;
        let list = hw::list();
        let now = seen(&list);
        for o in now.iter().filter(|o| !self.outputs.contains(o)) {
            qlog::info!(
                "появился выход: {}{}",
                o.name,
                if o.usb { " (USB)" } else { "" }
            );
        }
        for o in self.outputs.iter().filter(|o| !now.contains(o)) {
            qlog::info!("пропал выход: {}", o.name);
        }
        if now != self.outputs {
            self.outputs = now;
            // another card may come under the same name (Linux numbers them); an open one is
            // what it was
            if self.dev.is_none() {
                self.memo.clear();
            }
            self.pin = None;
            self.dead = None;
        }
        if self.path.is_empty() {
            return;
        }
        if !list.iter().any(|l| device::is(l, &self.path)) {
            self.gone();
            return;
        }
        let Some((path, name)) = self.meant(&list) else {
            return;
        };
        if path == self.path {
            return;
        }
        // nothing plays: the next sound finds it by itself
        let kind = self
            .cur
            .and_then(|id| self.tracks.get(&id))
            .and_then(|t| t.stream.kind());
        let (Some(kind), true) = (kind, self.dev.is_some()) else {
            return;
        };
        // it is asked while the sound goes on where it is
        let (way, resample) = self.ways(false);
        if let Err(e) = device::choose(&path, kind, way, resample) {
            match MOVES.get(self.looks) {
                Some(wait) => {
                    self.looks += 1;
                    self.look = Some(Instant::now() + *wait);
                    qlog::info!("{name}: ещё не готов ({e:#})");
                }
                None => {
                    qlog::warn!("{name}: не открывается, играю дальше на прежнем выходе: {e:#}");
                    self.pin = Some(self.path.clone());
                }
            }
            return;
        }
        qlog::info!(
            "перехожу на {name}: {}",
            if self.astray {
                "выход снова здесь"
            } else {
                "подключён"
            }
        );
        // what the old one holds plays out: nothing is lost
        self.flush_rs();
        if let Some(d) = self.dev.take() {
            d.close(true);
        }
        self.conv = out::Dsd::new();
        self.memo.clear();
        let before = std::mem::replace(&mut self.astray, false);
        let was = std::mem::take(&mut self.path);
        if let Err(e) = self.device(kind) {
            qlog::warn!("{name}: не открывается, играю дальше на прежнем выходе: {e:#}");
            self.memo.clear();
            self.astray = before;
            self.pin = Some(was);
        }
    }

    /// The output it is meant to play on, of those there: the one picked; by `auto` a USB
    /// one, else the system's default. `None`: where it plays is right (`auto` leaves no USB
    /// output for another), or the one picked is not there.
    fn meant(&self, list: &[Listed]) -> Option<(String, String)> {
        let spec = self.chosen.as_deref().unwrap_or(&self.spec);
        let l = if spec != device::AUTO {
            let path = hw::device_path(spec).ok()?;
            list.iter().find(|l| device::is(l, &path))?
        } else if list.iter().any(|l| l.usb && device::is(l, &self.path)) {
            return None;
        } else {
            device::auto_of(list).or_else(|| {
                list.iter()
                    .find(|l| l.default)
                    .filter(|_| hw::follows(&self.path))
            })?
        };
        let path = hw::device_path(&l.spec).ok()?;
        (self.dead.as_ref() != Some(&path)).then(|| (path, l.name.clone()))
    }

    /// Whether the output it played on is no longer there: then it is let go, and the next
    /// piece of sound opens the system's (`path_now`).
    fn gone(&mut self) -> bool {
        let there = || hw::list().iter().any(|l| device::is(l, &self.path));
        // an error may come before the system takes it off its list
        for wait in [0, 50, 100, 200, 400] {
            std::thread::sleep(Duration::from_millis(wait));
            if !there() {
                let name = self.outputs.iter().find(|o| o.path == self.path);
                let name = name.map_or(self.path.as_str(), |o| &o.name);
                if let Some(mut d) = self.dev.take() {
                    qlog::warn!("{name}: отключён, играю дальше на выходе системы");
                    d.tail.clear();
                    d.close(false);
                }
                self.astray = true;
                self.path.clear();
                self.memo.clear();
                self.pin = None;
                self.refeed.clear();
                self.rs = None;
                self.conv = out::Dsd::new();
                // its going is said in the log, and a DAC back at once is seen
                self.look = Some(Instant::now() + SETTLED);
                self.looks = 0;
                return true;
            }
        }
        false
    }

    /// The path to open: the one picked, or what `auto` finds — and that too while the one
    /// picked is not there.
    fn path_now(&self) -> Result<String> {
        if let Some(p) = &self.pin {
            return Ok(p.clone());
        }
        let picked = self.chosen.as_deref().unwrap_or(&self.spec);
        match device::path(picked) {
            Err(_) if self.chosen.is_some() || self.astray => device::auto(self.dead.as_deref()),
            Ok(p) if self.dead.as_ref() == Some(&p) => device::auto(Some(&p)),
            // a path made of numbers (Linux) is not looked up
            Ok(p) if self.astray && !hw::list().iter().any(|l| device::is(l, &p)) => {
                device::auto(None)
            }
            r => r,
        }
    }

    /// How DSD goes out and PCM is resampled. `astray`: on an output nobody picked, which is
    /// no DAC as a rule — DoP there is loud noise, so DSD is made PCM.
    fn ways(&self, astray: bool) -> (DsdWay, device::Resample) {
        let mut way = self.said.unwrap_or(self.mode);
        if astray {
            way.mode = DsdMode::Pcm;
        }
        (way, self.said_resample.unwrap_or(self.resample))
    }

    /// The device opened for `kind` (as it is, or anew: another format plays out first).
    /// The system's output, right after the DAC is gone: a few tries, it may not be its
    /// default yet.
    fn device(&mut self, kind: Kind) -> Result<Out> {
        let mut r = self.opened(kind);
        // there, and does not run: the sound goes on without it, and the page says why
        if let Err(e) = &r
            && e.downcast_ref::<Stuck>().is_some()
            && self.dead.is_none()
        {
            qlog::warn!("{e:#}; играю на выходе системы");
            let name = self.outputs.iter().find(|o| o.path == self.path);
            let name = name.map_or_else(|| self.path.clone(), |o| o.name.clone());
            self.send(&json!({
                "t": "notice",
                "message": format!("{name} не отвечает: отключите его и подключите снова. Пока играю на выходе системы."),
            }));
            self.dead = Some(std::mem::take(&mut self.path));
            self.astray = true;
            self.memo.clear();
            r = self.opened(kind);
        }
        for _ in 0..4 {
            if r.is_ok() || !self.astray || self.dev.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
            self.path.clear();
            self.memo.clear();
            r = self.opened(kind);
        }
        r
    }

    fn opened(&mut self, kind: Kind) -> Result<Out> {
        // looked up when opening (listing the outputs costs; an open device stays the same)
        if self.dump.is_none() && self.dev.is_none() {
            let path = self.path_now()?;
            // another card under the name: what it takes is asked anew
            if path != self.path {
                qlog::info!("устройство: {path}");
                self.memo.clear();
                self.path = path;
            }
        }
        let out = match self.memo.get(&kind) {
            Some(&o) => o,
            None => {
                let usb = self.outputs.iter().any(|o| o.usb && o.path == self.path);
                let (way, resample) = self.ways(self.astray && !usb);
                let o = if self.dump.is_some() {
                    device::assume(kind, way, self.dump_rate, resample)?
                } else {
                    // asking the device needs it free
                    self.flush_rs();
                    if let Some(d) = self.dev.take() {
                        d.close(true);
                    }
                    device::choose(&self.path, kind, way, resample)?
                };
                self.memo.insert(kind, o);
                o
            }
        };
        if self.dev.as_ref().is_some_and(|d| d.out == out) {
            return Ok(out);
        }
        self.flush_rs();
        if let Some(d) = self.dev.take() {
            d.close(true);
            self.conv = out::Dsd::new();
        }
        if self.refeed_out != Some(out) {
            self.refeed.clear();
        }
        let (target, tail_max, what) = match &self.dump {
            Some(f) => {
                let file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(f)
                    .with_context(|| format!("{f}: не открывается"))?;
                let pace = self.realtime.then(|| Pace {
                    start: std::time::Instant::now(),
                    frames: 0,
                    rate: u64::from(out.rate),
                    frame: out.format.bytes() * 2,
                });
                (
                    Target::Dump(std::io::BufWriter::new(file), pace),
                    0,
                    f.clone(),
                )
            }
            None => {
                let p = device::open(&self.path, out)?;
                let tail = usize::try_from(p.buffer).unwrap_or(0) * out.format.bytes() * 2;
                let what = format!(
                    "{}, буфер {} кадров, период {}",
                    p.describe(),
                    p.buffer,
                    p.period
                );
                (Target::Device(p), tail, what)
            }
        };
        qlog::info!("ЦАП: {} ({what})", out.describe());
        crate::status::set(crate::status::playing(&what, &out));
        let v = json!({
            "t": "out",
            "format": out.format.name(),
            "rate": out.rate,
            "dop": out.dop,
            // DSD made PCM: its rate, and the filter
            "dsd": out.dsd,
            "filter": (out.dsd > 0).then(|| out.filter.name()),
            // PCM resampled (not bit for bit): the stream's rate and the resampler's quality
            "from": out.from.map(|(r, _)| r),
            "resample": out.from.map(|(_, q)| q.name()),
            // the output it is, by its name
            "output": self.outputs.iter().find(|o| o.path == self.path).map(|o| &o.name),
        });
        self.send(&v);
        self.told_out = v;
        // what auto plays on, for the player's list of outputs
        if self.dump.is_none() && self.chosen.is_none() {
            device::auto_plays(Some(self.path.clone()));
        }
        self.dev = Some(Dev {
            target,
            out,
            tail: VecDeque::with_capacity(tail_max),
            tail_max,
            underruns: 0,
        });
        Ok(out)
    }

    /// Frames of the stream the device was given and has not played yet.
    fn held_frames(&self, t: &Track) -> u64 {
        let (held, dev_rate) = match &self.dev {
            Some(d) => {
                let fb = (d.out.format.bytes() * 2) as u64;
                (d.delay() + self.refeed.len() as u64 / fb, d.out.rate)
            }
            // paused: what the pause cut off is played again
            None => match self.refeed_out {
                Some(o) => ((self.refeed.len() / (o.format.bytes() * 2)) as u64, o.rate),
                None => (0, 1),
            },
        };
        let rate = if t.rate > 0 { t.rate } else { dev_rate };
        held * u64::from(rate) / u64::from(dev_rate.max(1))
    }

    /// The position (frames of the stream heard: given to the device, less what it still
    /// holds) and the bytes held, as the worklet's `time`.
    fn report(&mut self) {
        if self.reported.elapsed() < REPORT {
            return;
        }
        self.reported = Instant::now();
        let Some(id) = self.cur else { return };
        let Some(t) = self.tracks.get(&id) else {
            return;
        };
        t.hasten(true);
        let held = self.held_frames(t);
        let next = self
            .next
            .and_then(|n| self.tracks.get(&n).map(|x| (n, x.stream.pending())));
        let v = json!({
            "t": "time",
            "id": id,
            "frames": t.frames().saturating_sub(held),
            "pending": t.stream.pending(),
            "nextId": next.map(|n| n.0),
            "nextPending": next.map_or(0, |n| n.1),
        });
        self.send(&v);
    }

    /// Nothing plays: what the device holds plays out, and it is let go.
    /// Another output picked: what plays goes on there (the device let go, as a pause does,
    /// and opened again on the next write). One not among the outputs (gone, or never
    /// one) is refused: no path the controller makes up is opened.
    fn output(&mut self, id: Option<String>) {
        let ok = id
            .as_ref()
            .is_none_or(|i| hw::list().iter().any(|l| &l.spec == i));
        let id = if ok { id } else { None };
        if id != self.chosen {
            self.chosen = id;
            self.pin = None;
            self.astray = false;
            self.dead = None;
            self.memo.clear();
            if self.dev.is_some() {
                self.pause();
            }
            qlog::info!(
                "выход: {}",
                self.chosen.as_deref().unwrap_or(self.spec.as_str())
            );
        }
        self.send(&json!({ "t": "output", "id": self.chosen, "ok": ok }));
    }

    /// DSD another way: what plays goes on that way (the device let go, as a pause does).
    fn dsd(&mut self, mode: Option<String>, rate: Option<u32>, filter: Option<String>) {
        let parsed = mode.as_deref().map(DsdMode::parse);
        // the choices named; the rest as `--dsd-filter`
        let filter = filter.map(|f| self.mode.filter.with_words(&f).ok_or(()));
        let ok = parsed.as_ref().is_none_or(Result::is_ok)
            && rate.is_none_or(DsdWay::up_ok)
            && filter.is_none_or(|f| f.is_ok());
        let filter = filter.and_then(Result::ok);
        let way = |mode| DsdWay {
            mode,
            up: rate.unwrap_or(self.mode.up),
            filter: filter.unwrap_or(self.mode.filter),
        };
        let said = match (ok, parsed) {
            (true, Some(Ok(mode))) => Some(way(mode)),
            (true, None) if rate.is_some() || filter.is_some() => Some(way(self.mode.mode)),
            _ => None,
        };
        if ok && said != self.said {
            self.said = said;
            self.memo.clear();
            if self.dev.is_some()
                && self
                    .cur
                    .is_some_and(|c| self.tracks.get(&c).is_some_and(|t| t.stream.is_dsd()))
            {
                self.pause();
            }
            let w = self.said.unwrap_or(self.mode);
            qlog::info!(
                "DSD: {}, PCM ×{}, фильтр {}",
                w.mode.name(),
                w.up,
                w.filter.name()
            );
        }
        let mode = self.said.map(|w| w.mode.name());
        let rate = self.said.map(|w| w.up);
        let filter = self.said.map(|w| w.filter.name());
        self.send(&json!({ "t": "dsd", "mode": mode, "rate": rate, "filter": filter, "ok": ok }));
    }

    /// The resampler's last frames into the device: its input ended (the last track, or
    /// the device opens another way).
    fn flush_rs(&mut self) {
        let (Some(mut r), Some(d)) = (self.rs.take(), &mut self.dev) else {
            return;
        };
        let mut b = Vec::new();
        r.finish(d.out.format, &mut b);
        if let Err(e) = d.write(&b) {
            qlog::warn!("ЦАП: {e:#}");
        }
    }

    /// `{t:"resample", mode}`: resampling from now on (see `Cmd::Resample`); answered with
    /// what holds. What plays resampled reopens the device the new way.
    fn resample(&mut self, mode: Option<String>) {
        let parsed = mode.as_deref().map(device::Resample::parse);
        let ok = parsed.as_ref().is_none_or(Result::is_ok);
        let said = parsed.and_then(Result::ok);
        if ok && said != self.said_resample {
            self.said_resample = said;
            self.memo.clear();
            if self.dev.as_ref().is_some_and(|d| d.out.from.is_some()) {
                self.pause();
                self.rs = None;
            }
            let r = self.said_resample.unwrap_or(self.resample);
            qlog::info!("пересчёт частоты: {}", r.name());
        }
        let mode = self.said_resample.map(device::Resample::name);
        self.send(&json!({ "t": "resample", "mode": mode, "ok": ok }));
    }

    fn let_go(&mut self) {
        if self.cur.is_none()
            && let Some(d) = self.dev.take()
        {
            d.close(true);
            qlog::info!("ЦАП свободен");
            crate::status::set(crate::status::Status::Idle);
        }
    }
}

/// `{ t: "outputs", list: [{ id, name, usb, default, dsd }], auto, chosen, version, alias }`: the outputs
/// (`id` — what `output` takes; `dsd` — the DSD modes it can do, `device::modes`, and `pcm`
/// — the multiples of 88.2 kHz it takes for DSD made PCM, `device::pcm_ups`; absent if never
/// asked: busy), the one `auto` would take now, and the one picked.
fn outputs(chosen: Option<&str>) -> Value {
    let list = hw::list();
    // asked of a free output, remembered for when it is busy (playing)
    type Known = (String, Vec<&'static str>, Vec<u32>);
    static KNOWN: std::sync::Mutex<Vec<Known>> = std::sync::Mutex::new(Vec::new());
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut modes = |spec: &str| {
        let asked =
            hw::device_path(spec).and_then(|p| Ok((device::modes(&p)?, device::pcm_ups(&p)?)));
        match asked {
            Ok((m, ups)) => {
                let m: Vec<&str> = m.into_iter().map(DsdMode::name).collect();
                known.retain(|k| k.0 != spec);
                known.push((spec.to_string(), m.clone(), ups.clone()));
                Some((m, ups))
            }
            Err(_) => known
                .iter()
                .find(|k| k.0 == spec)
                .map(|k| (k.1.clone(), k.2.clone())),
        }
    };
    // what auto plays on now; nothing open: a USB output, the system's default — or, with neither (the
    // default playing in CoreAudio's hog mode has no default then: the player's "auto"
    // was left without its name), the one auto took last
    let auto = device::auto_now()
        .and_then(|p| list.iter().find(|l| device::is(l, &p)))
        .or_else(|| device::auto_of(&list))
        .or_else(|| list.iter().find(|l| l.default))
        .map(|l| l.spec.clone())
        .or_else(|| device::last_auto().filter(|s| list.iter().any(|l| &l.spec == s)));
    json!({
        "t": "outputs",
        "list": list
            .iter()
            .map(|l| {
                let m = modes(&l.spec);
                json!({
                    "id": l.spec,
                    "name": l.name,
                    "usb": l.usb,
                    "default": l.default,
                    "dsd": m.as_ref().map(|m| &m.0),
                    // DSD made PCM: the rates it takes for it, 88.2 kHz times these
                    "pcm": m.as_ref().map(|m| &m.1),
                })
            })
            .collect::<Vec<_>>(),
        "auto": auto,
        "chosen": chosen,
        // for a check that must not take the device over (the extension's window)
        "version": env!("CARGO_PKG_VERSION"),
        // its short name as it is now: the player, asking again while its Output page is
        // seen, shows a name changed here (0.18.4)
        "alias": crate::alias::get(),
    })
}

/// A new pairing token: 32 random bytes, hex.
pub fn new_token() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow!("случайные байты: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// The token from `file` (it must not be readable by others).
pub fn read_token(file: &str) -> Result<String> {
    let m = std::fs::metadata(file)
        .with_context(|| format!("{file}: нет файла токена (создать: quasar-sink token --new)"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o077 != 0 {
            qlog::warn!("{file}: его читают и другие пользователи (нужно 0600)");
        }
    }
    // Windows: the user's own folder (%LOCALAPPDATA%) is closed to others already
    let _ = m;
    let t = std::fs::read_to_string(file)?.trim().to_string();
    if t.len() < 32 {
        bail!("{file}: токен короче 32 знаков");
    }
    Ok(t)
}

/// Writes a new token to `file` (0600) and returns it.
pub fn write_token(file: &str) -> Result<String> {
    let t = new_token()?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o
        .open(file)
        .with_context(|| format!("{file}: не создаётся"))?;
    writeln!(f, "{t}")?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hundreds of stalls a minute say one line, then one with how many there were.
    #[test]
    fn stalls_say_once_a_minute() {
        let mut st = Stalls::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert_eq!(st.dry(at(0)).as_deref(), Some(""));
        assert_eq!(st.back(at(100)), Some(0.1));
        let mut said = 0;
        for i in 1..300 {
            if st.dry(at(i * 200)).is_some() {
                said += 1;
            }
            assert_eq!(st.back(at(i * 200 + 50)), None);
        }
        assert_eq!(said, 0, "within the minute");
        let line = st.dry(at(60_000)).unwrap();
        assert!(line.contains("провалов: 299"), "{line}");
        assert!(line.contains("без звука 15.0 с"), "{line}");
        assert_eq!(st.back(at(60_100)), Some(0.1));
        assert_eq!(st.dry(at(61_000)), None);
        assert!(st.unsaid_line().contains("провалов: 1"));
    }

    #[test]
    fn the_token_given_once_within_the_hour() {
        let p = Pairing::new();
        assert_eq!(p.closed(), None);
        assert!(p.give());
        assert!(!p.give(), "a second asker gets nothing");
        assert_eq!(p.closed(), Some("paired"));
        // used by a browser that had it: closed without a giving
        let p = Pairing::new();
        p.used();
        assert_eq!(p.closed(), Some("paired"));
        assert!(!p.give());
        // late
        let p = Pairing::new();
        let Some(long_ago) = Instant::now().checked_sub(PAIR_WITHIN * 2) else {
            return;
        };
        *p.open.lock().unwrap() = (long_ago, PAIR_WITHIN);
        assert_eq!(p.closed(), Some("late"));
        assert!(!p.give());
        // opened by hand: the ones that have the token go on using it, one new one gets it
        p.again();
        p.used();
        assert_eq!(p.closed(), None);
        assert!(p.give());
        assert!(!p.give());
        p.used();
        assert_eq!(p.closed(), Some("paired"));
        let Some(ago) = Instant::now().checked_sub(PAIR_AGAIN * 2) else {
            return;
        };
        p.again();
        p.open.lock().unwrap().0 = ago;
        assert_eq!(p.closed(), Some("late"));
    }

    /// A player let in takes the device when it plays, not before.
    #[test]
    fn whoever_plays_has_it() {
        let words = |rx: &mpsc::Receiver<Message>| -> Vec<String> {
            rx.try_iter()
                .filter_map(|m| serde_json::from_str::<Value>(m.to_text().ok()?).ok())
                .filter_map(|v| v["t"].as_str().map(str::to_string))
                .collect()
        };
        let cmd = |s: &str| serde_json::from_str::<Cmd>(s).unwrap();
        let (me, _rx) = mpsc::sync_channel(256);
        let way = DsdWay {
            mode: DsdMode::Auto,
            up: 1,
            filter: Default::default(),
        };
        let mut p = Player::new("auto".into(), way, Some("/dev/null".into()), me).unwrap();
        let (a, a_rx) = mpsc::channel();
        let (b, b_rx) = mpsc::channel();
        p.event(Event::Hello(1, a, Caller::default()));
        assert_eq!(p.ctl.as_ref().unwrap().0, 1, "nobody there: it is the one");
        p.event(Event::Cmd(1, cmd(r#"{"t":"open","id":1,"kind":"wav"}"#)));
        p.event(Event::Cmd(1, cmd(r#"{"t":"play","id":1}"#)));
        // another comes with a track on a pause: the first plays on
        p.event(Event::Hello(
            2,
            b,
            Caller {
                site: Some("https://example.org".into()),
                ..Caller::default()
            },
        ));
        for s in [
            r#"{"t":"pause"}"#,
            r#"{"t":"open","id":7,"kind":"flac"}"#,
            r#"{"t":"play","id":7}"#,
        ] {
            p.event(Event::Cmd(2, cmd(s)));
        }
        p.event(Event::Data(2, 7, Bytes::from_static(b"fLaC")));
        assert_eq!(p.ctl.as_ref().unwrap().0, 1);
        assert_eq!(p.cur, Some(1));
        assert!(!words(&a_rx).contains(&"taken".to_string()));
        // it asks for the outputs: told at once
        p.event(Event::Cmd(2, cmd(r#"{"t":"outputs"}"#)));
        assert_eq!(words(&b_rx), ["outputs"]);
        // it plays: the device is its, with all it said before
        p.event(Event::Cmd(2, cmd(r#"{"t":"resume"}"#)));
        assert_eq!(p.ctl.as_ref().unwrap().0, 2);
        assert_eq!(p.cur, Some(7));
        assert!(!p.paused && p.others.is_empty());
        assert_eq!(p.who.site.as_deref(), Some("https://example.org"));
        assert!(words(&a_rx).contains(&"taken".to_string()));
        assert!(matches!(a_rx.try_recv(), Err(TryRecvError::Disconnected)));
        // the first one's connection ends: nothing changes
        p.event(Event::Gone(1));
        assert_eq!(p.cur, Some(7));
        // one that sends too much without playing is let go, one gone is forgotten
        let (c, c_rx) = mpsc::channel();
        p.event(Event::Hello(3, c, Caller::default()));
        p.event(Event::Cmd(3, cmd(r#"{"t":"pause"}"#)));
        for _ in 0..9 {
            p.event(Event::Data(3, 1, Bytes::from(vec![0u8; 1 << 20])));
        }
        assert!(p.others.is_empty());
        assert!(matches!(c_rx.try_recv(), Err(TryRecvError::Disconnected)));
        let (d, _d_rx) = mpsc::channel();
        p.event(Event::Hello(4, d, Caller::default()));
        p.event(Event::Gone(4));
        assert!(p.others.is_empty());
        assert_eq!(p.ctl.as_ref().unwrap().0, 2);
        // no more of them than there may be
        let mut kept = Vec::new();
        for n in 10..20 {
            let (t, r) = mpsc::channel();
            kept.push(r);
            p.event(Event::Hello(n, t, Caller::default()));
        }
        assert_eq!(p.others.len(), MAX_WAITING);
        assert_eq!(p.others[0].n, 16);
    }

    /// The ones that look see what plays and handle it; the device stays with its controller.
    #[test]
    fn handled_by_those_who_look() {
        type Heard = mpsc::Receiver<Message>;
        let all = |rx: &Heard| -> Vec<Value> {
            rx.try_iter()
                .filter_map(|m| serde_json::from_str::<Value>(m.to_text().ok()?).ok())
                .collect()
        };
        let asked = |rx: &Heard| -> Vec<String> {
            all(rx)
                .iter()
                .filter(|v| v["t"] == "remote" || v["t"] == "taken")
                .map(|v| format!("{} {} {}", v["t"], v["do"], v["at"]).replace('"', ""))
                .collect()
        };
        let cmd = |s: &str| serde_json::from_str::<Cmd>(s).unwrap();
        let way = DsdWay {
            mode: DsdMode::Auto,
            up: 1,
            filter: Default::default(),
        };
        let (me, _rx) = mpsc::sync_channel(256);
        let mut p = Player::new("auto".into(), way, Some("/dev/null".into()), me).unwrap();
        let (a, a_rx) = mpsc::channel();
        let (w, w_rx) = mpsc::channel();
        p.event(Event::Watch(9, w, Caller::default()));
        p.show();
        assert_eq!(all(&w_rx)[0]["state"], Value::Null);
        // nobody plays: nothing to handle
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"resume"}"#)));
        p.event(Event::Hello(1, a, Caller::default()));
        p.event(Event::Cmd(1, cmd(r#"{"t":"open","id":1,"kind":"wav"}"#)));
        p.event(Event::Cmd(1, cmd(r#"{"t":"play","id":1}"#)));

        // an older controller: paused and let on here, no seek; what it plays next is heard
        p.show();
        let v = all(&w_rx);
        assert_eq!(
            (&v[0]["state"], &v[0]["title"]),
            (&json!("waiting"), &Value::Null)
        );
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"pause"}"#)));
        assert!(p.paused);
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"seek","at":10}"#)));
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"resume"}"#)));
        assert!(!p.paused);
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"pause"}"#)));
        p.event(Event::Cmd(1, cmd(r#"{"t":"open","id":2,"kind":"wav"}"#)));
        p.event(Event::Cmd(1, cmd(r#"{"t":"play","id":2}"#)));
        assert!(!p.paused);
        assert!(asked(&a_rx).is_empty());

        // one that says what it plays: asked, and does it itself but for the pause
        p.event(Event::Cmd(
            1,
            cmd(r#"{"t":"about","id":2,"title":"One","album":"Best","length":200,"at":30,"seek":true,"next":true}"#),
        ));
        p.show();
        let v = all(&w_rx).pop().unwrap();
        assert_eq!((&v["title"], &v["at"]), (&json!("One"), &json!(30.0)));
        assert_eq!(
            (&v["album"], &v["state"]),
            (&json!("Best"), &json!("waiting"))
        );
        let track = v["track"].as_u64().unwrap();
        for (word, extra) in [
            ("seek", format!(r#","at":90,"track":{track}"#)),
            ("seek", format!(r#","at":5,"track":{}"#, track - 1)),
            ("next", String::new()),
            ("prev", String::new()),
            ("pause", String::new()),
            ("resume", String::new()),
        ] {
            p.event(Event::Cmd(
                9,
                cmd(&format!(r#"{{"t":"remote","do":"{word}"{extra}}}"#)),
            ));
        }
        assert_eq!(
            asked(&a_rx),
            [
                "remote seek 90.0",
                "remote next 0.0",
                "remote pause 0.0",
                "remote resume 0.0"
            ]
        );
        assert!(p.paused, "until the controller goes on itself");
        // it closed the stream for the pause: what it holds is still seen, and where
        p.event(Event::Cmd(1, cmd(r#"{"t":"drop","id":2}"#)));
        p.event(Event::Cmd(
            1,
            cmd(r#"{"t":"about","title":"One","length":200,"at":120,"seek":true}"#),
        ));
        p.show();
        let v = all(&w_rx).pop().unwrap();
        assert_eq!((&v["state"], &v["at"]), (&json!("paused"), &json!(120.0)));

        // the end: the controller is let go as by another's music
        p.event(Event::Cmd(9, cmd(r#"{"t":"remote","do":"stop"}"#)));
        assert_eq!(asked(&a_rx), ["taken null null"]);
        assert!(p.ctl.is_none() && p.tracks.is_empty());
        p.show();
        assert_eq!(all(&w_rx).pop().unwrap()["state"], Value::Null);
        // the one looking gone: not the controller's end
        p.event(Event::Gone(9));
        assert!(p.watch.is_empty());
    }

    #[test]
    fn pages_by_their_origin() {
        for o in [
            "https://example.org",
            "https://radio.example.org:8443",
            "http://localhost:8080",
            "http://127.0.0.1:7070",
            "http://[::1]:8080",
            "http://localhost",
        ] {
            assert!(page_origin(o), "{o}");
        }
        for o in [
            "http://example.org",
            "http://192.0.2.1:8080",
            "http://localhost.example.org",
            "https://",
            "https://a/b",
            "https://a b",
            "file://",
            "null",
            "chrome-extension://abc",
        ] {
            assert!(!page_origin(o), "{o}");
        }
    }

    #[test]
    fn the_token_only_to_the_local_network() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.20",
            "169.254.3.4",
            "::1",
            "fd12:3456::1",
            "fe80::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(local_network(a.parse().unwrap()), "{a}");
        }
        for a in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "2001:db8::1",
            "2a00:1450::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(!local_network(a.parse().unwrap()), "{a}");
        }
    }
}
