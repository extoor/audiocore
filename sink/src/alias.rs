//! A short name the device goes by in the player ("Pi" for `quasar-gentooplayer`): the key
//! `--alias`, or set on the service's page (`page`), kept in `alias` beside the token —
//! the page's word wins over the key, and cleared there the key's (or none) is back. Only
//! a name to show: the mDNS name stays the device's id and address (`who`'s `name`).

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

/// Characters at most (it stands for the device in the player's narrow lines).
pub const MAX: usize = 24;

struct Alias {
    file: Option<PathBuf>,
    key: Option<String>,
    now: RwLock<Option<String>>,
}

static ALIAS: OnceLock<Alias> = OnceLock::new();

/// An alias as given, trimmed: 1 to [`MAX`] characters, none of them a control one or one
/// of `<>"&\` (shown in pages and JSON; nothing would need them in a name).
pub fn clean(s: &str) -> Option<String> {
    let s = s.trim();
    let n = s.chars().count();
    ((1..=MAX).contains(&n) && !s.chars().any(|c| c.is_control() || "<>\"&\\".contains(c)))
        .then(|| s.to_string())
}

/// From now on: the key's alias, the page's in `file` over it.
pub fn init(file: Option<PathBuf>, key: Option<String>) {
    let saved = file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| clean(&s));
    let now = RwLock::new(saved.or_else(|| key.clone()));
    let _ = ALIAS.set(Alias { file, key, now });
}

/// The alias now, if there is one.
pub fn get() -> Option<String> {
    let a = ALIAS.get()?;
    a.now
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The page's alias (`None`, or nothing but spaces: none, the key's again); false if it is
/// not one ([`clean`]) or could not be kept.
pub fn set(s: Option<&str>) -> bool {
    let Some(a) = ALIAS.get() else {
        return false;
    };
    let given = s.map(str::trim).filter(|s| !s.is_empty());
    let new = match given {
        Some(s) => match clean(s) {
            Some(c) => Some(c),
            None => return false,
        },
        None => None,
    };
    if let Some(p) = &a.file {
        let kept = match &new {
            Some(n) => {
                let tmp = p.with_extension("new");
                std::fs::write(&tmp, n).and_then(|()| std::fs::rename(&tmp, p))
            }
            None => std::fs::remove_file(p).or_else(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(e)
                }
            }),
        };
        if let Err(e) = kept {
            qlog::warn!("{}: псевдоним не сохранён: {e}", p.display());
            return false;
        }
    }
    let now = new.or_else(|| a.key.clone());
    qlog::info!("псевдоним: {}", now.as_deref().unwrap_or("нет"));
    *a.now
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = now;
    true
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn aliases_cleaned() {
        assert_eq!(clean("  Pi ").as_deref(), Some("Pi"));
        assert_eq!(clean("Кухня 2").as_deref(), Some("Кухня 2"));
        assert_eq!(clean(""), None);
        assert_eq!(clean("   "), None);
        assert_eq!(clean("a<b"), None);
        assert_eq!(clean("a\nb"), None);
        assert_eq!(clean(&"x".repeat(25)), None);
        assert_eq!(clean(&"ы".repeat(24)).map(|s| s.chars().count()), Some(24));
    }
}
