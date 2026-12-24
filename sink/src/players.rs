//! The players the service knows by their keys: the owner's (they let others in, remove
//! them, reset the device) and the guests' (they play). Kept in the state folder
//! (`players.json`, 0600). A removal is at once: the player's connection ends, and there is
//! no list of the removed — it may be let in again as any new one.

use crate::keys::{b64, put};
use anyhow::{Result, bail};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_PLAYERS: usize = 32;
/// Letters of a player's name at most.
const MAX_NAME: usize = 40;
/// How long an invitation waits, and how many at once.
pub const INVITED_FOR: Duration = Duration::from_secs(600);
const MAX_INVITES: usize = 4;
/// The last visit is written at most this often (an SD card).
const VISIT: i64 = 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Guest,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Player {
    /// The public key (base64url of the point).
    pub key: String,
    pub name: String,
    pub role: Role,
    /// Unix seconds by the device's clock (a Raspberry Pi has none of its own: about).
    pub since: i64,
    pub last: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    players: Vec<Player>,
    /// The site the owner's player plays from: a guest's files are downloaded by the device
    /// itself from there only.
    #[serde(default)]
    site: Option<String>,
    /// SHA-256 of the recovery secret, if there is one.
    #[serde(default)]
    recovery: Option<String>,
}

struct Invite {
    secret: String,
    role: Role,
    until: Instant,
}

pub struct Players {
    file: PathBuf,
    kept: Mutex<Kept>,
    invites: Mutex<Vec<Invite>>,
    /// Goes up with every player removed: the connections look again whether they stay.
    turn: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn hash(secret: &str) -> String {
    b64(digest(&SHA256, secret.as_bytes()).as_ref())
}

/// A name as it may be shown: no control characters, not too long; none: "?".
pub fn clean_name(s: &str) -> String {
    let n: String = s
        .chars()
        .filter(|c| !c.is_control() && !"<>\"&\\".contains(*c))
        .take(MAX_NAME)
        .collect();
    let n = n.trim();
    if n.is_empty() { "?".into() } else { n.into() }
}

/// A secret for a QR code: 128 bits.
fn secret() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("случайные байты: {e}"))?;
    Ok(b64(&b))
}

impl Players {
    pub fn open(file: PathBuf) -> Result<Self> {
        let kept = match std::fs::read(&file) {
            // a file that does not read is no reason to forget the owner
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(e) => bail!("{}: {e}", file.display()),
        };
        Ok(Self {
            file,
            kept: Mutex::new(kept),
            invites: Mutex::default(),
            turn: AtomicU64::new(0),
        })
    }

    /// Changes what is kept: written first, and only then so.
    fn change<T>(&self, f: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
        let mut k = lock(&self.kept);
        let mut next = Kept {
            players: k.players.clone(),
            site: k.site.clone(),
            recovery: k.recovery.clone(),
        };
        let r = f(&mut next)?;
        put(&self.file, &serde_json::to_vec_pretty(&next)?)?;
        *k = next;
        Ok(r)
    }

    pub fn owned(&self) -> bool {
        lock(&self.kept)
            .players
            .iter()
            .any(|p| p.role == Role::Owner)
    }

    pub fn get(&self, key: &str) -> Option<Player> {
        lock(&self.kept)
            .players
            .iter()
            .find(|p| p.key == key)
            .cloned()
    }

    /// The number that changes when somebody is removed.
    pub fn turn(&self) -> u64 {
        self.turn.load(Ordering::Acquire)
    }

    /// It came: its name as it says it now, the site of an owner's, the day.
    pub fn came(&self, key: &str, name: &str, site: Option<&str>) {
        let name = clean_name(name);
        let same = {
            let k = lock(&self.kept);
            k.players.iter().find(|p| p.key == key).is_none_or(|p| {
                p.name == name
                    && (now() - p.last).abs() < VISIT
                    && (p.role != Role::Owner || site.is_none() || site == k.site.as_deref())
            })
        };
        if same {
            return;
        }
        let r = self.change(|k| {
            if let Some(p) = k.players.iter_mut().find(|p| p.key == key) {
                p.name = name;
                p.last = now();
                if p.role == Role::Owner && site.is_some() {
                    k.site = site.map(str::to_string);
                }
            }
            Ok(())
        });
        if let Err(e) = r {
            qlog::warn!("{e:#}");
        }
    }

    /// The site a player's files may be downloaded from by the device itself: an owner's own
    /// word, a guest's only when it is the owner's.
    pub fn site_for(&self, role: Role, site: Option<String>) -> Option<String> {
        match role {
            Role::Owner => site,
            Role::Guest => site.filter(|s| lock(&self.kept).site.as_ref() == Some(s)),
        }
    }

    /// The first owner. False: there is one already (another was quicker).
    pub fn claim(&self, key: &str, name: &str) -> Result<bool> {
        self.change(|k| {
            if k.players.iter().any(|p| p.role == Role::Owner) {
                return Ok(false);
            }
            add(k, key, name, Role::Owner)?;
            Ok(true)
        })
    }

    /// An invitation's secret, for a QR code: one player, `INVITED_FOR`.
    pub fn invite(&self, role: Role) -> Result<String> {
        let s = secret()?;
        let mut l = lock(&self.invites);
        l.retain(|i| i.until > Instant::now());
        if l.len() >= MAX_INVITES {
            l.remove(0);
        }
        l.push(Invite {
            secret: s.clone(),
            role,
            until: Instant::now() + INVITED_FOR,
        });
        Ok(s)
    }

    /// Comes by an invitation, which is gone with it. None: no such one, or it is late.
    pub fn join(&self, secret: &str, key: &str, name: &str) -> Result<Option<Role>> {
        let role = {
            let mut l = lock(&self.invites);
            l.retain(|i| i.until > Instant::now());
            let Some(at) = l
                .iter()
                .position(|i| crate::serve::same(i.secret.as_bytes(), secret.as_bytes()))
            else {
                return Ok(None);
            };
            l.remove(at).role
        };
        self.change(|k| add(k, key, name, role))?;
        Ok(Some(role))
    }

    /// A new recovery secret (the one before it is no longer good), or none any more.
    pub fn recovery(&self, on: bool) -> Result<Option<String>> {
        let s = if on { Some(secret()?) } else { None };
        self.change(|k| {
            k.recovery = s.as_deref().map(hash);
            Ok(())
        })?;
        Ok(s)
    }

    /// Whether there is a recovery secret.
    pub fn recoverable(&self) -> bool {
        lock(&self.kept).recovery.is_some()
    }

    /// The owner anew by the recovery secret: the owner's players before are gone (a phone
    /// lost), the guests stay; the secret is used up. False: not the secret.
    pub fn recover(&self, secret: &str, key: &str, name: &str) -> Result<bool> {
        let good = lock(&self.kept)
            .recovery
            .as_ref()
            .is_some_and(|h| crate::serve::same(h.as_bytes(), hash(secret).as_bytes()));
        if !good {
            return Ok(false);
        }
        self.change(|k| {
            k.players.retain(|p| p.role != Role::Owner);
            k.recovery = None;
            add(k, key, name, Role::Owner)
        })?;
        lock(&self.invites).clear();
        self.turn.fetch_add(1, Ordering::AcqRel);
        Ok(true)
    }

    /// False: it is the owner's only player (that is a reset).
    pub fn remove(&self, id: &str) -> Result<bool> {
        let done = self.change(|k| {
            let Some(at) = k.players.iter().position(|p| short(&p.key) == id) else {
                return Ok(true);
            };
            let owners = k.players.iter().filter(|p| p.role == Role::Owner).count();
            if k.players[at].role == Role::Owner && owners == 1 {
                return Ok(false);
            }
            let p = k.players.remove(at);
            qlog::info!("плеер убран: {}", p.name);
            Ok(true)
        })?;
        if done {
            self.turn.fetch_add(1, Ordering::AcqRel);
        }
        Ok(done)
    }

    /// Nobody is known.
    pub fn clear(&self) -> Result<()> {
        self.change(|k| {
            *k = Kept::default();
            Ok(())
        })?;
        lock(&self.invites).clear();
        self.turn.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// For an owner's player: everybody, `me` marked; no keys, their short prints.
    pub fn list(&self, me: &str) -> Value {
        json!(
            lock(&self.kept)
                .players
                .iter()
                .map(|p| json!({
                    "id": short(&p.key),
                    "name": p.name,
                    "role": p.role,
                    "since": p.since,
                    "last": p.last,
                    "me": p.key == me,
                }))
                .collect::<Vec<_>>()
        )
    }
}

/// What a player is named by in the list: the start of its key's print.
fn short(key: &str) -> String {
    hash(key).chars().take(16).collect()
}

/// A player in the list, once: let in again, it has the better of its roles.
fn add(k: &mut Kept, key: &str, name: &str, role: Role) -> Result<()> {
    let name = clean_name(name);
    let t = now();
    if let Some(p) = k.players.iter_mut().find(|p| p.key == key) {
        p.name = name;
        p.last = t;
        if role == Role::Owner {
            p.role = role;
        }
        return Ok(());
    }
    if k.players.len() >= MAX_PLAYERS {
        bail!("плееров уже {MAX_PLAYERS}: уберите лишние");
    }
    k.players.push(Player {
        key: key.into(),
        name,
        role,
        since: t,
        last: t,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::tests::folder;

    #[test]
    fn owner_guests_and_back() {
        let d = folder("players");
        let f = d.join("players.json");
        let p = Players::open(f.clone()).unwrap();
        assert!(!p.owned());
        assert!(p.claim("K1", "Pixel <b>").unwrap());
        assert!(!p.claim("K2", "stranger").unwrap(), "one owner by claiming");
        assert_eq!(p.get("K1").unwrap().name, "Pixel b");
        // a guest by an invitation, once
        let s = p.invite(Role::Guest).unwrap();
        assert_eq!(p.join("nonsense", "K3", "x").unwrap(), None);
        assert_eq!(p.join(&s, "K3", "Guest").unwrap(), Some(Role::Guest));
        assert_eq!(p.join(&s, "K4", "Another").unwrap(), None);
        // the owner's site is the only one downloaded from for a guest
        p.came("K1", "Pixel", Some("https://example.org"));
        let site = |s: &str| p.site_for(Role::Guest, Some(s.into()));
        assert_eq!(
            site("https://example.org").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(site("https://elsewhere.example"), None);
        // read again
        let again = Players::open(f.clone()).unwrap();
        assert_eq!(again.get("K3").unwrap().role, Role::Guest);
        assert_eq!(again.list("K1").as_array().unwrap().len(), 2);
        // the only owner stays, a guest goes at once
        assert!(!p.remove(&short("K1")).unwrap());
        let t = p.turn();
        assert!(p.remove(&short("K3")).unwrap());
        assert!(p.turn() > t && p.get("K3").is_none());
        // recovery: another phone instead, the secret once
        let r = p.recovery(true).unwrap().unwrap();
        let r2 = p.recovery(true).unwrap().unwrap();
        assert!(!p.recover(&r, "K5", "New").unwrap(), "the older one");
        assert!(p.recover(&r2, "K5", "New").unwrap());
        assert!(p.get("K1").is_none() && p.get("K5").unwrap().role == Role::Owner);
        assert!(!p.recover(&r2, "K6", "Thief").unwrap());
        // the file has no secrets
        assert!(!std::fs::read_to_string(&f).unwrap().contains(&r2));
        p.clear().unwrap();
        assert!(!Players::open(f.clone()).unwrap().owned());
        // broken: not an empty list
        std::fs::write(&f, b"{").unwrap();
        assert!(Players::open(f).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn invitations_end() {
        let d = folder("invites");
        let p = Players::open(d.join("players.json")).unwrap();
        let first = p.invite(Role::Owner).unwrap();
        for _ in 0..MAX_INVITES {
            p.invite(Role::Guest).unwrap();
        }
        assert_eq!(
            p.join(&first, "K", "x").unwrap(),
            None,
            "too many: the oldest"
        );
        let s = p.invite(Role::Guest).unwrap();
        if let Some(ago) = Instant::now().checked_sub(Duration::from_secs(1)) {
            lock(&p.invites).iter_mut().for_each(|i| i.until = ago);
            assert_eq!(p.join(&s, "K", "x").unwrap(), None);
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
