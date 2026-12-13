//! Downloads a page hands over (`fetch`): a range of a file of the page's own site,
//! by its link — a signed one for a closed section's file (the site checks it at each
//! request, the session behind it, the limits), or the file's plain address. The bytes go
//! straight into the stream, as the page's would; the page paces the requests as it
//! paces its own (only what it asks for is fetched, one request a stream at a time).
//!
//! Only the site the controller's extension let it on (`site` in `hello`): HTTPS (plain
//! HTTP to this machine only — a site under development), its own origin, redirects only
//! to HTTPS (Audius's storage). No other address, no file of this machine.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tungstenite::Bytes;

/// The most a request asks for (the page asks for 4 MB at most).
pub const MAX_RANGE: u64 = 32 << 20;
/// Pieces of a body handed on as they come.
const PIECE: usize = 64 << 10;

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
pub fn range(
    url: &str,
    from: u64,
    to: u64,
    cancel: &Arc<AtomicBool>,
    mut give: impl FnMut(Bytes) -> bool,
) -> Done {
    let want = to.saturating_sub(from) + 1;
    let https = url.starts_with("https:");
    let r = agent()
        .get(url)
        .header("Range", format!("bytes={from}-{to}"))
        .config()
        .https_only(https)
        .build()
        .call();
    let mut res = match r {
        Ok(res) => res,
        Err(e) => {
            return Done {
                error: Some(e.to_string()),
                ..Done::default()
            };
        }
    };
    let status = res.status().as_u16();
    let mut done = Done {
        status,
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
    while done.got < want {
        if cancel.load(Ordering::Relaxed) {
            done.cancelled = true;
            return done;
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

    /// TLS (graviola, webpki-roots) against a real server: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn over_https() {
        let url = "https://github.com/extoor/audiocore/releases/latest/download/install.sh";
        let mut got = Vec::new();
        let d = range(url, 0, 9, &Arc::new(AtomicBool::new(false)), |b| {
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
