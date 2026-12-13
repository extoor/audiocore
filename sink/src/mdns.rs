//! Multicast DNS (RFC 6762) and DNS-SD (RFC 6763), the least of it: the service answers
//! for its own name, `<name>.local` (A and AAAA: IPv4 and IPv6), and for
//! `_quasar-sink._tcp.local` (where it listens), on IPv4 and IPv6 at once — without
//! avahi, and beside it (the name is its own, never the machine's, which avahi may hold).
//! A browser, a Mac or a phone find it as `ws://<name>.local:7700`.
//!
//! Every packet comes from the network and is read with bounds: names at most 255 bytes,
//! at most 16 compression jumps, questions at most 32. Only queries from a link the
//! machine is on are answered (RFC 6762 §11), at most `MAX_ANSWERS` a second: no use as
//! an amplifier from afar.

use crate::net::{self, Iface};
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::time::{Duration, Instant};

const PORT: u16 = 5353;
const GROUP4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const GROUP6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
const SERVICE: &str = "_quasar-sink._tcp.local";
const SERVICES: &str = "_services._dns-sd._udp.local";
/// Record lifetimes: of addresses and SRV, of the rest (RFC 6762 §10).
const TTL_HOST: u32 = 120;
const TTL_OTHER: u32 = 4500;
const MAX_ANSWERS: u32 = 20;
/// New interfaces and addresses are looked for this often (DHCP, SLAAC).
const REFRESH: Duration = Duration::from_secs(30);

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const AAAA: u16 = 28;
const SRV: u16 = 33;
const ANY: u16 = 255;
const IN: u16 = 1;
const FLUSH: u16 = 0x8000;

#[derive(Clone)]
pub struct Config {
    /// The name's label: `<label>.local`, and the service's instance.
    pub label: String,
    pub port: u16,
}

/// A name for the service from the machine's: `quasar-<host>`, lowercase, `[a-z0-9-]`.
pub fn default_label() -> String {
    let host: String = net::hostname()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let host = host.trim_matches('-');
    if host.is_empty() {
        "quasar-sink".into()
    } else {
        format!("quasar-{host}")
    }
}

/// A label is fine: 1–63 of `[a-z0-9-]`, not at either end `-`.
pub fn valid_label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// Answers on IPv4 and IPv6, each in a thread of its own; a family the machine lacks is
/// left out (told in the log).
pub fn start(cfg: &Config) {
    for v6 in [false, true] {
        let cfg = cfg.clone();
        let family = if v6 { "IPv6" } else { "IPv4" };
        match bind(v6) {
            Ok(sock) => {
                let spawned = std::thread::Builder::new()
                    .name(format!("mdns-{family}"))
                    .spawn(move || Responder::new(cfg, sock, v6).run());
                if let Err(e) = spawned {
                    qlog::warn!("mDNS {family}: поток не запускается: {e}");
                }
            }
            Err(e) => qlog::warn!("mDNS {family}: {e}"),
        }
    }
}

/// UDP 5353, shared with any other responder (avahi), multicast with hop limit 255.
fn bind(v6: bool) -> std::io::Result<UdpSocket> {
    let s = Socket::new(
        if v6 { Domain::IPV6 } else { Domain::IPV4 },
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    let at: SocketAddr = if v6 {
        s.set_only_v6(true)?;
        s.set_multicast_hops_v6(255)?;
        s.set_unicast_hops_v6(255)?;
        s.set_multicast_loop_v6(true)?;
        SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, PORT, 0, 0).into()
    } else {
        s.set_multicast_ttl_v4(255)?;
        s.set_ttl_v4(255)?;
        s.set_multicast_loop_v4(true)?;
        SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into()
    };
    s.bind(&at.into())?;
    s.set_read_timeout(Some(Duration::from_secs(1)))?;
    Ok(s.into())
}

struct Responder {
    cfg: Config,
    sock: UdpSocket,
    v6: bool,
    host: String,
    instance: String,
    ifaces: Vec<Iface>,
    /// Interfaces whose group is joined (by index; IPv4 by address).
    joined: Vec<(u32, IpAddr)>,
    refreshed: Instant,
    /// Answers sent in the current second.
    sent: u32,
    second: Instant,
}

/// A record to answer with.
#[derive(Clone, PartialEq, Eq)]
enum Rec {
    Ptr(String, String, u32),
    Srv,
    Txt,
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
}

impl Responder {
    fn new(cfg: Config, sock: UdpSocket, v6: bool) -> Self {
        let host = format!("{}.local", cfg.label);
        let instance = format!("{}.{SERVICE}", cfg.label);
        Self {
            cfg,
            sock,
            v6,
            host,
            instance,
            ifaces: Vec::new(),
            joined: Vec::new(),
            refreshed: Instant::now(),
            sent: 0,
            second: Instant::now(),
        }
    }

    fn run(mut self) {
        self.refresh();
        qlog::info!(
            "mDNS {}: {} ({})",
            if self.v6 { "IPv6" } else { "IPv4" },
            self.host,
            match self.addresses() {
                a if a.is_empty() => "адресов этого вида нет".to_string(),
                a => a.join(", "),
            }
        );
        // announced twice, a second apart (RFC 6762 §8.3)
        self.announce();
        let mut announced = 1;
        let mut buf = [0u8; 9000];
        loop {
            match self.sock.recv_from(&mut buf) {
                Ok((n, from)) => self.packet(&buf[..n], from),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => qlog::warn!("mDNS: {e}"),
            }
            if announced < 2 {
                announced += 1;
                self.announce();
            }
            if self.refreshed.elapsed() >= REFRESH {
                let before = self.addresses();
                self.refresh();
                // new addresses: told to the link at once
                if self.addresses() != before {
                    self.announce();
                }
            }
        }
    }

    fn addresses(&self) -> Vec<String> {
        self.ifaces.iter().map(|i| i.addr.to_string()).collect()
    }

    /// The interfaces of this family now, and their groups joined.
    fn refresh(&mut self) {
        self.refreshed = Instant::now();
        self.ifaces = net::interfaces()
            .into_iter()
            .filter(|i| i.addr.is_ipv6() == self.v6)
            .collect();
        for i in &self.ifaces {
            let key = (i.index, if self.v6 { IpAddr::V6(GROUP6) } else { i.addr });
            if self.joined.contains(&key) {
                continue;
            }
            let r = match i.addr {
                IpAddr::V4(a) => self.sock.join_multicast_v4(&GROUP4, &a),
                IpAddr::V6(_) => self.sock.join_multicast_v6(&GROUP6, i.index),
            };
            match r {
                // joined, or already (an interface with two addresses)
                Ok(()) => self.joined.push(key),
                Err(e) if e.raw_os_error() == Some(libc::EADDRINUSE) => self.joined.push(key),
                Err(e) => qlog::warn!("mDNS: группа на {}: {e}", i.name),
            }
        }
    }

    /// Every record, unasked, to every link.
    fn announce(&mut self) {
        let mut recs = vec![
            Rec::Ptr(SERVICES.into(), SERVICE.into(), TTL_OTHER),
            Rec::Ptr(SERVICE.into(), self.instance.clone(), TTL_OTHER),
            Rec::Srv,
            Rec::Txt,
        ];
        recs.extend(self.host_records(true, true));
        let msg = self.message(0, &[], &recs, &[], true);
        for i in self.ifaces.clone() {
            self.multicast(&msg, &i);
        }
    }

    fn host_records(&self, a: bool, aaaa: bool) -> Vec<Rec> {
        // the addresses of both families, whichever answers (a v6 query may want A too)
        net::interfaces()
            .into_iter()
            .filter_map(|i| match i.addr {
                IpAddr::V4(x) if a => Some(Rec::A(x)),
                IpAddr::V6(x) if aaaa => Some(Rec::Aaaa(x)),
                _ => None,
            })
            .collect()
    }

    fn multicast(&self, msg: &[u8], via: &Iface) {
        let r = match via.addr {
            IpAddr::V4(a) => SockRef::from(&self.sock)
                .set_multicast_if_v4(&a)
                .and_then(|()| self.sock.send_to(msg, SocketAddrV4::new(GROUP4, PORT))),
            IpAddr::V6(_) => SockRef::from(&self.sock)
                .set_multicast_if_v6(via.index)
                .and_then(|()| {
                    self.sock
                        .send_to(msg, SocketAddrV6::new(GROUP6, PORT, 0, via.index))
                }),
        };
        if let Err(e) = r {
            qlog::warn!("mDNS: отправка через {}: {e}", via.name);
        }
    }

    fn packet(&mut self, p: &[u8], from: SocketAddr) {
        let scope = match from {
            SocketAddr::V6(s) => s.scope_id(),
            SocketAddr::V4(_) => 0,
        };
        let src = match from.ip() {
            IpAddr::V6(a) => a.to_ipv4_mapped().map_or(IpAddr::V6(a), IpAddr::V4),
            a => a,
        };
        // only from a link of ours
        let Some(via) = self.ifaces.iter().find(|i| i.has(src, scope)).cloned() else {
            return;
        };
        let Some(q) = Query::parse(p) else { return };
        if q.response {
            return;
        }
        let mut answers = Vec::new();
        let mut extra = Vec::new();
        let mut unicast = false;
        for (name, kind, qu) in &q.questions {
            let before = answers.len();
            let is = |n: &str| name.eq_ignore_ascii_case(n);
            if is(&self.host) {
                answers.extend(
                    self.host_records(matches!(*kind, A | ANY), matches!(*kind, AAAA | ANY)),
                );
            } else if is(SERVICE) && matches!(*kind, PTR | ANY) {
                answers.push(Rec::Ptr(SERVICE.into(), self.instance.clone(), TTL_OTHER));
                extra.extend([Rec::Srv, Rec::Txt]);
                extra.extend(self.host_records(true, true));
            } else if is(SERVICES) && matches!(*kind, PTR | ANY) {
                answers.push(Rec::Ptr(SERVICES.into(), SERVICE.into(), TTL_OTHER));
            } else if is(&self.instance) {
                if matches!(*kind, SRV | ANY) {
                    answers.push(Rec::Srv);
                }
                if matches!(*kind, TXT | ANY) {
                    answers.push(Rec::Txt);
                }
                extra.extend(self.host_records(true, true));
            }
            unicast |= *qu && answers.len() > before;
        }
        if answers.is_empty() || !self.allowed() {
            return;
        }
        extra.retain(|r| !answers.contains(r));
        dedup(&mut answers);
        dedup(&mut extra);
        // a plain DNS client asking 5353 (dig, legacy): its id, its questions, to it
        if from.port() != PORT {
            let msg = self.message(q.id, &q.raw_questions, &answers, &extra, false);
            let _ = self.sock.send_to(&msg, from);
            return;
        }
        let msg = self.message(0, &[], &answers, &extra, true);
        if unicast {
            let _ = self.sock.send_to(&msg, from);
        } else {
            self.multicast(&msg, &via);
        }
    }

    /// At most `MAX_ANSWERS` a second.
    fn allowed(&mut self) -> bool {
        if self.second.elapsed() >= Duration::from_secs(1) {
            self.second = Instant::now();
            self.sent = 0;
        }
        self.sent += 1;
        self.sent <= MAX_ANSWERS
    }

    /// A response: `questions` as they came (legacy unicast), the records; `mdns`: the
    /// cache-flush bit on unique records and full lifetimes (else 10 s, RFC 6762 §6.7).
    fn message(
        &self,
        id: u16,
        questions: &[u8],
        answers: &[Rec],
        extra: &[Rec],
        mdns: bool,
    ) -> Vec<u8> {
        let mut m = Vec::with_capacity(512);
        m.extend(id.to_be_bytes());
        m.extend(0x8400u16.to_be_bytes()); // a response, authoritative
        let qd = count(questions);
        m.extend(qd.to_be_bytes());
        m.extend((answers.len() as u16).to_be_bytes());
        m.extend(0u16.to_be_bytes());
        m.extend((extra.len() as u16).to_be_bytes());
        m.extend(questions.get(2..).unwrap_or_default());
        for r in answers.iter().chain(extra) {
            self.record(&mut m, r, mdns);
        }
        m
    }

    fn record(&self, m: &mut Vec<u8>, r: &Rec, mdns: bool) {
        let flush = if mdns { FLUSH } else { 0 };
        let ttl = |t: u32| if mdns { t } else { t.min(10) };
        let (name, kind, class, ttl, data): (&str, u16, u16, u32, Vec<u8>) = match r {
            Rec::Ptr(from, to, t) => (from, PTR, IN, ttl(*t), name(to)),
            Rec::Srv => {
                let mut d = vec![0, 0, 0, 0];
                d.extend(self.cfg.port.to_be_bytes());
                d.extend(name(&self.host));
                (&self.instance, SRV, IN | flush, ttl(TTL_HOST), d)
            }
            Rec::Txt => {
                let mut d = Vec::new();
                for s in [
                    format!("v={}", env!("CARGO_PKG_VERSION")),
                    "proto=ws".into(),
                ] {
                    d.push(s.len() as u8);
                    d.extend(s.bytes());
                }
                (&self.instance, TXT, IN | flush, ttl(TTL_OTHER), d)
            }
            Rec::A(a) => (
                &self.host,
                A,
                IN | flush,
                ttl(TTL_HOST),
                a.octets().to_vec(),
            ),
            Rec::Aaaa(a) => (
                &self.host,
                AAAA,
                IN | flush,
                ttl(TTL_HOST),
                a.octets().to_vec(),
            ),
        };
        m.extend(self::name(name));
        m.extend(kind.to_be_bytes());
        m.extend(class.to_be_bytes());
        m.extend(ttl.to_be_bytes());
        m.extend((data.len() as u16).to_be_bytes());
        m.extend(data);
    }
}

fn dedup(v: &mut Vec<Rec>) {
    let mut seen = Vec::with_capacity(v.len());
    v.retain(|r| {
        let new = !seen.contains(r);
        if new {
            seen.push(r.clone());
        }
        new
    });
}

/// The questions of `raw` (as `Query::raw_questions` keeps them).
fn count(raw: &[u8]) -> u16 {
    if raw.is_empty() {
        0
    } else {
        u16::from_be_bytes([raw[0], raw[1]])
    }
}

/// A name in DNS form (labels, no compression).
fn name(n: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(n.len() + 2);
    for l in n.split('.').filter(|l| !l.is_empty()) {
        v.push(l.len().min(63) as u8);
        v.extend(&l.as_bytes()[..l.len().min(63)]);
    }
    v.push(0);
    v
}

/// What is read of a packet.
struct Query {
    id: u16,
    response: bool,
    /// Name, type, and the unicast-response bit.
    questions: Vec<(String, u16, bool)>,
    /// The question count (2 bytes) and the questions uncompressed, for a legacy answer.
    raw_questions: Vec<u8>,
}

impl Query {
    fn parse(p: &[u8]) -> Option<Self> {
        let word = |at: usize| p.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        let id = word(0)?;
        let flags = word(2)?;
        let qd = word(4)?.min(32);
        let mut at = 12;
        let mut questions = Vec::new();
        let mut raw = Vec::new();
        raw.extend(qd.to_be_bytes());
        for _ in 0..qd {
            let (n, next) = read_name(p, at)?;
            let kind = word(next)?;
            let class = word(next + 2)?;
            at = next + 4;
            raw.extend(name(&n));
            raw.extend(kind.to_be_bytes());
            raw.extend((class & !FLUSH).to_be_bytes());
            if class & !FLUSH == IN || class & !FLUSH == ANY {
                questions.push((n, kind, class & FLUSH != 0));
            }
        }
        Some(Self {
            id,
            response: flags & 0x8000 != 0 || flags & 0x7800 != 0,
            questions,
            raw_questions: raw,
        })
    }
}

/// A name at `at` (compression followed, bounded); and where what follows it starts.
fn read_name(p: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *p.get(at)? as usize;
        match len {
            0 => {
                return Some((out, end.unwrap_or(at + 1)));
            }
            l if l & 0xc0 == 0xc0 => {
                let to = ((l & 0x3f) << 8) | *p.get(at + 1)? as usize;
                end.get_or_insert(at + 2);
                jumps += 1;
                if jumps > 16 {
                    return None;
                }
                at = to;
            }
            l if l < 64 => {
                let label = p.get(at + 1..at + 1 + l)?;
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(&String::from_utf8_lossy(label));
                if out.len() > 255 {
                    return None;
                }
                at += 1 + l;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compressed_and_bounded() {
        // "a.local" at 12, then a pointer to it
        let mut p = vec![0u8; 12];
        p.extend(name("a.local"));
        let at = p.len();
        p.extend([1, b'b', 0xc0, 12]);
        assert_eq!(read_name(&p, 12), Some(("a.local".into(), at)));
        assert_eq!(read_name(&p, at), Some(("b.a.local".into(), at + 4)));
        // a pointer to itself: no loop
        let p = [0xc0, 0];
        assert_eq!(read_name(&p, 0), None);
        // cut short
        assert_eq!(read_name(&[5, b'a'], 0), None);
    }

    #[test]
    fn labels() {
        assert!(valid_label("quasar-gentooplayer"));
        assert!(!valid_label("-x") && !valid_label("Upper") && !valid_label(""));
    }
}
