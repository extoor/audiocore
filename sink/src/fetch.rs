//! Downloads a page hands over (`fetch`): a range of a file of the page's own site,
//! by its link — a signed one for a closed section's file (the site checks it at each
//! request, the session behind it, the limits), or the file's plain address. The bytes go
//! straight into the stream, as the page's would; the page paces the requests as it
//! paces its own (only what it asks for is fetched, one request a stream at a time); with
//! enough already ahead it says how fast (`pace`): DSD512 is 45 Mbit/s, and at the line's
//! speed it held up the visitor's own requests to the site. That pace holds only while
//! enough is ahead here (`Pace`).
//!
//! Only the site the controller's extension let it on (`site` in `hello`): HTTPS (plain
//! HTTP to this machine only — a site under development), its own origin, redirects only
//! to HTTPS (Audius's storage). No other address, no file of this machine.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tungstenite::Bytes;

/// The most a request asks for (the page asks for 16 MB at most).
pub const MAX_RANGE: u64 = 32 << 20;
/// Pieces of a body handed on as they come.
const PIECE: usize = 64 << 10;

/// The pace's naps: a cancel and a change of the pace are heard after one.
const NAP: Duration = Duration::from_millis(100);

/// Bytes a second a request comes at (0: as fast as they come): the page's, while the
/// service lets it. The page reckons it by the bitrate of the first frames, and of a track
/// that begins with silence that is next to nothing (187 bytes a second: the sound ran out
/// and never came back), so the service takes it off while little is ahead (`hurry`).
#[derive(Debug, Default)]
pub struct Pace {
    asked: u64,
    now: AtomicU64,
}

impl Pace {
    pub fn new(asked: u64) -> Self {
        Self {
            asked,
            now: AtomicU64::new(asked),
        }
    }

    /// As fast as they come from now on, or as asked again.
    pub fn hurry(&self, on: bool) {
        self.now
            .store(if on { 0 } else { self.asked }, Ordering::Relaxed);
    }

    fn now(&self) -> u64 {
        self.now.load(Ordering::Relaxed)
    }
}

/// What a request ended with.
#[derive(Debug, Default)]
pub struct Done {
    /// The HTTP status (0: no answer — `error` says why — or cancelled).
    pub status: u16,
    /// The file's size, from `Content-Range` (0: not told).
    pub size: u64,
    /// The bytes handed on.
    pub got: u64,
    pub error: Option<String>,
    pub cancelled: bool,
    /// Seconds from the request to its answer's head (the first byte).
    pub ttfb: f64,
}

/// A request sent and its head read, the body not yet (see `open`).
pub struct Opened {
    res: Result<ureq::http::Response<ureq::Body>, String>,
    /// Seconds waited for its head.
    pub ttfb: f64,
}

impl Opened {
    /// Answered (whatever the status).
    pub fn ok(&self) -> bool {
        self.res.is_ok()
    }
}

/// The one HTTP agent (its connections are kept for the next requests: one TLS handshake
/// for a track, not one a range).
fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        // the process's crypto for rustls: ring (rustls marks it deprecated for having no
        // post-quantum key exchange; aws-lc-rs, which has it, needs cmake and a C library
        // for aarch64 — and a file's bytes for a few minutes are not worth that)
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let _ = provider.install_default();
        ureq::Agent::config_builder()
            .user_agent(concat!("quasar-sink/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(180)))
            .max_redirects(3)
            // a status is an answer, told to the page (401, 403, 404 …)
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

/// Whether `url` may be fetched for a controller on `site` (`https://host[:port]`, as
/// the extension's bridge says): the same origin, HTTPS, or HTTP to this machine.
pub fn allowed(url: &str, site: &str) -> bool {
    let Ok(u) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let (Some(scheme), Some(auth)) = (u.scheme_str(), u.authority()) else {
        return false;
    };
    let origin = format!("{scheme}://{auth}");
    let local = matches!(auth.host(), "localhost" | "127.0.0.1" | "[::1]");
    !auth.as_str().contains('@')
        && origin.eq_ignore_ascii_case(site)
        && (scheme == "https" || (scheme == "http" && local))
}

/// Fetches bytes `from..=to` of `url`, handing them on in pieces (`give`) until done or
/// `cancel` is set; what it ended with.
/// `pace`: bytes a second at most (0: as fast as they come). (The service opens the
/// next piece ahead, `open` and `read`; this is both at once.)
#[cfg(test)]
pub fn range(
    url: &str,
    from: u64,
    to: u64,
    pace: u64,
    cancel: &Arc<AtomicBool>,
    give: impl FnMut(Bytes) -> bool,
) -> Done {
    read(
        open(url, from, to),
        from,
        to,
        &Pace::new(pace),
        cancel,
        give,
    )
}

/// Sends the request for bytes `from..=to` and waits for its head: the next piece's,
/// while the one before still comes (a server slow to answer costs its wait once, not at
/// each piece).
pub fn open(url: &str, from: u64, to: u64) -> Opened {
    let https = url.starts_with("https:");
    let at = Instant::now();
    let res = agent()
        .get(url)
        .header("Range", format!("bytes={from}-{to}"))
        .config()
        .https_only(https)
        .build()
        .call()
        .map_err(|e| e.to_string());
    Opened {
        res,
        ttfb: at.elapsed().as_secs_f64(),
    }
}

/// The body of an `open`ed request, as `range`; the pace may change as it comes.
pub fn read(
    opened: Opened,
    from: u64,
    to: u64,
    pace: &Pace,
    cancel: &Arc<AtomicBool>,
    mut give: impl FnMut(Bytes) -> bool,
) -> Done {
    let want = to.saturating_sub(from) + 1;
    let ttfb = opened.ttfb;
    let mut res = match opened.res {
        Ok(res) => res,
        Err(e) => {
            return Done {
                error: Some(e),
                ttfb,
                ..Done::default()
            };
        }
    };
    let status = res.status().as_u16();
    let mut done = Done {
        status,
        ttfb,
        ..Done::default()
    };
    // `bytes a-b/size`
    done.size = res
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit_once('/'))
        .and_then(|(_, n)| n.parse().ok())
        .unwrap_or(0);
    // only a range is wanted (a whole file only from its start)
    if !(status == 206 || (status == 200 && from == 0)) {
        return done;
    }
    let mut body = res.body_mut().as_reader();
    let mut buf = vec![0u8; PIECE];
    // the pace now: since when, and the bytes before it
    let (mut rate, mut since, mut before) = (pace.now(), Instant::now(), 0);
    while done.got < want {
        if cancel.load(Ordering::Relaxed) {
            done.cancelled = true;
            return done;
        }
        let now = pace.now();
        if now != rate {
            (rate, since, before) = (now, Instant::now(), done.got);
        }
        // ahead of the pace: waits
        if rate > 0 {
            let due = (done.got - before) as f64 / rate as f64 - since.elapsed().as_secs_f64();
            if due > 0.0 {
                std::thread::sleep(NAP.min(Duration::from_secs_f64(due)));
                continue;
            }
        }
        let most = usize::try_from((want - done.got).min(PIECE as u64)).unwrap_or(PIECE);
        match body.read(&mut buf[..most]) {
            Ok(0) => break,
            Ok(n) => {
                done.got += n as u64;
                if !give(Bytes::copy_from_slice(&buf[..n])) {
                    done.cancelled = true;
                    return done;
                }
            }
            Err(e) => {
                done.error = Some(e.to_string());
                break;
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paced request takes the time its pace says, not the line's.
    #[test]
    fn paced() {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let body = vec![7u8; 1 << 20];
        let server = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut head = [0u8; 1024];
            let _ = c.read(&mut head).unwrap();
            let n = body.len();
            let h = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {n}\r\nContent-Range: bytes 0-{}/{n}\r\n\r\n",
                n - 1
            );
            c.write_all(h.as_bytes()).unwrap();
            let _ = c.write_all(&body);
        });
        let url = format!("http://127.0.0.1:{port}/a.dsf");
        let t = Instant::now();
        let mut got = 0;
        let d = range(
            &url,
            0,
            (1 << 20) - 1,
            4 << 20,
            &Arc::new(AtomicBool::new(false)),
            |b| {
                got += b.len();
                true
            },
        );
        let took = t.elapsed();
        server.join().unwrap();
        assert_eq!((d.status, d.got, got), (206, 1 << 20, 1 << 20));
        // a quarter of a second for 1 MB at 4 MB/s (the last piece's wait is not needed)
        assert!(
            took >= Duration::from_millis(230) && took < Duration::from_millis(600),
            "{took:?}"
        );
    }

    /// A file of 1 MB served once, on this machine.
    fn served() -> String {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.flac", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let _ = c.read(&mut [0u8; 1024]).unwrap();
            let n = 1 << 20;
            let h = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {n}\r\nContent-Range: bytes 0-{}/{n}\r\n\r\n",
                n - 1
            );
            let _ = c.write_all(h.as_bytes());
            let _ = c.write_all(&vec![7u8; n]);
        });
        url
    }

    /// A pace next to nothing (a track's silent beginning): taken off, the rest comes at
    /// once; and while it holds, a cancel is heard.
    #[test]
    fn a_pace_taken_off_and_a_cancel() {
        for stop in [false, true] {
            let url = served();
            let (pace, cancel) = (Arc::new(Pace::new(187)), Arc::new(AtomicBool::new(false)));
            let (p, c) = (pace.clone(), cancel.clone());
            let other = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                if stop {
                    c.store(true, Ordering::Relaxed);
                } else {
                    p.hurry(true);
                }
            });
            let t = Instant::now();
            let to = (1 << 20) - 1;
            let d = read(open(&url, 0, to), 0, to, &pace, &cancel, |_| true);
            let took = t.elapsed();
            other.join().unwrap();
            assert!(took >= Duration::from_millis(290), "{took:?}");
            assert!(took < Duration::from_secs(2), "{took:?}");
            assert_eq!(d.cancelled, stop);
            assert_eq!(d.got == 1 << 20, !stop);
        }
    }

    /// TLS (graviola, webpki-roots) against a real server: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn over_https() {
        let url = "https://github.com/extoor/audiocore/releases/latest/download/install.sh";
        let mut got = Vec::new();
        let d = range(url, 0, 9, 0, &Arc::new(AtomicBool::new(false)), |b| {
            got.extend_from_slice(&b);
            true
        });
        assert_eq!((d.status, d.got, d.error), (206, 10, None));
        assert!(d.size > 10);
        assert_eq!(&got[..2], b"#!");
    }

    #[test]
    fn only_the_site() {
        let site = "https://radio.example.org";
        assert!(allowed(
            "https://radio.example.org/sig/1.2.x/lib/a.flac",
            site
        ));
        assert!(allowed("https://RADIO.example.org/media/a.mp3", site));
        for bad in [
            "https://other.example.org/a.flac",
            "https://radio.example.org:8443/a.flac",
            "http://radio.example.org/a.flac",
            "https://user@radio.example.org/a.flac",
            "file:///etc/passwd",
            "/media/a.mp3",
            "",
        ] {
            assert!(!allowed(bad, site), "{bad}");
        }
        assert!(allowed(
            "http://127.0.0.1:8080/a.flac",
            "http://127.0.0.1:8080"
        ));
        assert!(allowed("http://[::1]:8080/a.flac", "http://[::1]:8080"));
        assert!(!allowed(
            "http://192.0.2.7:8080/a.flac",
            "http://192.0.2.7:8080"
        ));
    }
}
