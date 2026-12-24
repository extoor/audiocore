//! The service's own key (P-256): what the players know it by. Its TLS certificate carries
//! it, and a player that has met the service takes no other in its place (`door`). Made at
//! the first start, kept in the state folder (`device.key`, 0600); a reset makes another,
//! and the old one signs that it did (`moved.json`): a player that knew the old key tells a
//! reset from a stranger.

use anyhow::{Context, Result, anyhow};
use ring::rand::SystemRandom;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair,
    UnparsedPublicKey,
};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Resets remembered at most.
const MAX_MOVES: usize = 8;

pub struct Identity {
    /// The public key as a point: 65 bytes, uncompressed.
    pub public: Vec<u8>,
    pub tls: Arc<rustls::ServerConfig>,
    /// The resets before it, the oldest first.
    pub moves: Vec<Move>,
    pkcs8: Vec<u8>,
}

/// A reset: the key before, the key after, the old one's signature that it is so.
#[derive(Clone, Serialize, Deserialize)]
pub struct Move {
    pub old: String,
    pub new: String,
    pub sign: String,
}

impl Identity {
    /// The key kept in `dir`, or a new one there.
    pub fn open(dir: &Path) -> Result<Self> {
        let file = dir.join("device.key");
        let pkcs8 = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let b = new_key()?;
                put(&file, &b)?;
                qlog::info!("свой ключ создан: {}", file.display());
                b
            }
            Err(e) => return Err(e).with_context(|| file.display().to_string()),
        };
        let moves = std::fs::read(moves_file(dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self::of(pkcs8, moves).with_context(|| file.display().to_string())
    }

    /// Another key instead of this one, kept in `dir`; the note of it signed by this one.
    pub fn renew(&self, dir: &Path) -> Result<Self> {
        let pkcs8 = new_key()?;
        let mut next = Self::of(pkcs8, self.moves.clone())?;
        let rng = SystemRandom::new();
        let old = pair(&self.pkcs8)?;
        let sign = old
            .sign(&rng, &quasar_link::words::moved(&self.public, &next.public))
            .map_err(|_| anyhow!("подпись"))?;
        next.moves.push(Move {
            old: b64(&self.public),
            new: b64(&next.public),
            sign: b64(sign.as_ref()),
        });
        let extra = next.moves.len().saturating_sub(MAX_MOVES);
        next.moves.drain(..extra);
        put(&moves_file(dir), &serde_json::to_vec_pretty(&next.moves)?)?;
        put(&dir.join("device.key"), &next.pkcs8)?;
        Ok(next)
    }

    fn of(pkcs8: Vec<u8>, moves: Vec<Move>) -> Result<Self> {
        let public = pair(&pkcs8)?.public_key().as_ref().to_vec();
        let der = PrivatePkcs8KeyDer::from(pkcs8.clone());
        let key =
            rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&der, &rcgen::PKCS_ECDSA_P256_SHA256)?;
        // nobody checks a name or a date: the key is what is known
        let cert = rcgen::CertificateParams::new(vec!["quasar-sink.local".to_string()])?
            .self_signed(&key)?;
        #[allow(deprecated)] // ring: small, and quick where a processor has no AES (a Pi)
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::Pkcs8(der))?;
        // a connection is a whole handshake: nothing of a former one is kept
        tls.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        tls.send_tls13_tickets = 0;
        Ok(Self {
            public,
            tls: Arc::new(tls),
            moves,
            pkcs8,
        })
    }
}

fn moves_file(dir: &Path) -> PathBuf {
    dir.join("moved.json")
}

fn new_key() -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
        .map(|d| d.as_ref().to_vec())
        .map_err(|_| anyhow!("ключ не создан"))
}

fn pair(pkcs8: &[u8]) -> Result<EcdsaKeyPair> {
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8, &SystemRandom::new())
        .map_err(|e| anyhow!("ключ не читается: {e}"))
}

/// A file only the service reads, whole or not at all.
pub fn put(file: &Path, body: &[u8]) -> Result<()> {
    let tmp = file.with_extension("part");
    crate::relay::write_private(&tmp, body)
        .and_then(|()| Ok(std::fs::rename(&tmp, file)?))
        .with_context(|| format!("{}: не записан", file.display()))
}

/// Whether `sign` (ASN.1) is the key's under `words`.
pub fn signed(public: &[u8], words: &[u8], sign: &[u8]) -> bool {
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, public)
        .verify(words, sign)
        .is_ok()
}

/// A public key of a player as it says it: a point of the curve, uncompressed.
pub fn point(s: &str) -> Option<Vec<u8>> {
    unb64(s).filter(|b| b.len() == 65 && b[0] == 4)
}

const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without the padding.
pub fn b64(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let v = c.iter().fold(0u32, |a, x| a << 8 | u32::from(*x)) << (8 * (3 - c.len()));
        for i in 0..=c.len() {
            out.push(ABC[(v >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

pub fn unb64(s: &str) -> Option<Vec<u8>> {
    if s.len() > 4096 || s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.as_bytes().chunks(4) {
        let mut v = 0u32;
        for x in c {
            v = v << 6 | ABC.iter().position(|a| a == x)? as u32;
        }
        v <<= 6 * (4 - c.len());
        out.extend_from_slice(&v.to_be_bytes()[1..c.len()]);
        // bits past the last byte are none of ours: one text for one value
        if v & ((1 << (8 * (4 - c.len()))) - 1) != 0 {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn base64url() {
        for (b, s) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"\xfb\xff\xfe\x00", "-__-AA"),
        ] {
            assert_eq!(b64(b), s);
            assert_eq!(unb64(s).as_deref(), Some(b));
        }
        for bad in ["Z", "Zh", "Zm9=", "Z+", "Zm9vZ"] {
            assert_eq!(unb64(bad), None, "{bad}");
        }
    }

    #[test]
    fn kept_and_renewed() {
        let d = folder("keys");
        let a = Identity::open(&d).unwrap();
        assert_eq!(a.public.len(), 65);
        assert_eq!(Identity::open(&d).unwrap().public, a.public);
        let b = a.renew(&d).unwrap();
        let again = Identity::open(&d).unwrap();
        assert_eq!(again.public, b.public);
        assert_ne!(again.public, a.public);
        // the old key's word for the new one
        let m = &again.moves[0];
        let words = quasar_link::words::moved(&a.public, &b.public);
        assert!(signed(
            &point(&m.old).unwrap(),
            &words,
            &unb64(&m.sign).unwrap()
        ));
        assert!(!signed(
            &point(&m.new).unwrap(),
            &words,
            &unb64(&m.sign).unwrap()
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.join("device.key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let mut last = b;
        for _ in 0..10 {
            last = last.renew(&d).unwrap();
        }
        assert_eq!(last.moves.len(), MAX_MOVES);
        std::fs::remove_dir_all(d).unwrap();
    }
}
