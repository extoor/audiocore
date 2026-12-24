//! The sites whose pages may use quasar-sink on this computer without the browser
//! extension. The visitor allows each on the service's own page (`page.rs`: a site's
//! "connect" leads there, the site named in the link); each gets a token of its own, which
//! only its pages are given (the browser says a page's origin, a page can't claim
//! another's). Kept in `sites.json` beside the token (0600: the tokens are inside). The
//! program names no site: the list is the visitor's.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

/// Allowed at most (a visitor has a site or two).
const MAX_SITES: usize = 32;

#[derive(Clone, Serialize, Deserialize)]
pub struct Site {
    /// `https://host[:port]` (or a site on this computer, `http://localhost:…`), lowercase.
    pub origin: String,
    pub token: String,
    /// When it was allowed (Unix seconds).
    pub since: i64,
}

pub struct Sites {
    path: Option<PathBuf>,
    list: Mutex<Vec<Site>>,
}

impl Sites {
    /// The sites kept in `path` (none yet: an empty list).
    pub fn open(path: Option<PathBuf>) -> Self {
        let list = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Vec<Site>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| {
                normal(&s.origin).as_deref() == Some(s.origin.as_str()) && s.token.len() >= 32
            })
            .take(MAX_SITES)
            .collect();
        Self {
            path,
            list: Mutex::new(list),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Site>> {
        self.list
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The token of an allowed site's pages.
    pub fn token_of(&self, origin: &str) -> Option<String> {
        let o = normal(origin)?;
        self.lock()
            .iter()
            .find(|s| s.origin == o)
            .map(|s| s.token.clone())
    }

    /// Whether `token` is the one of `origin`'s pages (in a time that tells nothing).
    pub fn allows(&self, origin: &str, token: &str) -> bool {
        self.token_of(origin)
            .is_some_and(|t| crate::serve::same(t.as_bytes(), token.as_bytes()))
    }

    /// Allows `origin` (its token kept if it was allowed already); false: not a site's
    /// origin, or the list is full.
    pub fn allow(&self, origin: &str) -> bool {
        let Some(o) = normal(origin) else {
            return false;
        };
        let mut l = self.lock();
        if l.iter().any(|s| s.origin == o) {
            return true;
        }
        if l.len() >= MAX_SITES {
            return false;
        }
        let Ok(token) = crate::serve::new_token() else {
            return false;
        };
        l.push(Site {
            origin: o.clone(),
            token,
            since: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
        });
        self.save(&l);
        qlog::info!("сайт разрешён: {o}");
        true
    }

    /// Takes a site off the list: its token no longer works.
    pub fn remove(&self, origin: &str) {
        let Some(o) = normal(origin) else { return };
        let mut l = self.lock();
        let before = l.len();
        l.retain(|s| s.origin != o);
        if l.len() != before {
            self.save(&l);
            qlog::info!("сайт убран: {o}");
        }
    }

    /// No site is allowed any more (a reset).
    pub fn clear(&self) {
        let mut l = self.lock();
        l.clear();
        self.save(&l);
    }

    /// The sites allowed, with since when.
    pub fn list(&self) -> Vec<(String, i64)> {
        self.lock()
            .iter()
            .map(|s| (s.origin.clone(), s.since))
            .collect()
    }

    fn save(&self, l: &[Site]) {
        let Some(p) = &self.path else { return };
        let r = (|| -> anyhow::Result<()> {
            let tmp = p.with_extension("json.part");
            crate::relay::write_private(&tmp, &serde_json::to_vec_pretty(l)?)?;
            std::fs::rename(&tmp, p)?;
            Ok(())
        })();
        if let Err(e) = r {
            qlog::warn!(
                "{}: не записан ({e:#}); сайты — до перезапуска",
                p.display()
            );
        }
    }
}

/// A site's origin as it is kept: lowercase, no trailing `/`; `None` if it isn't one
/// (`serve::page_origin`: HTTPS, or HTTP on this computer; a scheme, a host, a port).
pub fn normal(o: &str) -> Option<String> {
    let o = o.trim().trim_end_matches('/').to_ascii_lowercase();
    crate::serve::page_origin(&o).then_some(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_kept_and_removed() {
        let dir = std::env::temp_dir().join(format!("qs-sites-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("sites.json");
        let s = Sites::open(Some(p.clone()));
        assert!(!s.allow("javascript:alert(1)"));
        assert!(!s.allow("http://radio.example.org"));
        assert!(s.allow("https://Radio.Example.org/"));
        let t = s.token_of("https://radio.example.org").unwrap();
        assert!(s.allows("https://radio.example.org", &t));
        assert!(!s.allows("https://other.example.org", &t));
        assert!(!s.allows("https://radio.example.org", "x"));
        // kept, with the same token
        let again = Sites::open(Some(p.clone()));
        assert_eq!(again.token_of("https://radio.example.org"), Some(t.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "tokens inside: the owner only");
        }
        again.remove("https://radio.example.org");
        assert!(
            Sites::open(Some(p.clone()))
                .token_of("https://radio.example.org")
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
