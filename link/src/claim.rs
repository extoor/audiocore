//! The first player: both ends know a secret of theirs alone — the code of a melody, or the
//! token of the older way — and prove it to each other, with the keys they will know each
//! other by from then on. SPAKE2: whoever is between them, or listens, can try one guess a
//! melody and learns nothing to search at home (a code is short). The device takes a code
//! for one try, right or wrong.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::words;

/// The longest message of either (SPAKE2's: a byte of the side and a point).
pub const MESSAGE: usize = 33;
pub type Proof = [u8; 32];

/// One end of the exchange, its message sent, the other's awaited.
pub struct Claim {
    state: Spake2<Ed25519Group>,
    device: Vec<u8>,
    player: Vec<u8>,
    message: Vec<u8>,
    side: Side,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Player,
    Device,
}

/// The other's message came: the key both have now, if both had the secret.
pub struct Agreed {
    key: Vec<u8>,
    mine: Vec<u8>,
    theirs: Vec<u8>,
}

impl Claim {
    /// The player's end: `secret` as `code_secret` or a token gives it, the public keys of
    /// both as they are in the device's certificate and in the player's own.
    pub fn player(secret: &[u8], device: &[u8], player: &[u8]) -> Self {
        Self::new(Side::Player, secret, device, player)
    }

    pub fn device(secret: &[u8], device: &[u8], player: &[u8]) -> Self {
        Self::new(Side::Device, secret, device, player)
    }

    fn new(side: Side, secret: &[u8], device: &[u8], player: &[u8]) -> Self {
        let (a, b) = (Identity::new(player), Identity::new(device));
        let start = match side {
            Side::Player => Spake2::<Ed25519Group>::start_a,
            Side::Device => Spake2::<Ed25519Group>::start_b,
        };
        let (state, message) = start(&Password::new(secret), &a, &b);
        Self {
            state,
            device: device.to_vec(),
            player: player.to_vec(),
            message,
            side,
        }
    }

    /// What the other end is sent.
    pub fn message(&self) -> &[u8] {
        &self.message
    }

    /// None: not a message of the other end.
    pub fn agree(self, other: &[u8]) -> Option<Agreed> {
        if other.len() != MESSAGE {
            return None;
        }
        let key = self.state.finish(other).ok()?;
        let (a, b) = match self.side {
            Side::Player => (self.message.as_slice(), other),
            Side::Device => (other, self.message.as_slice()),
        };
        let say = |side| words::claim(side, &self.device, &self.player, a, b);
        let (player, device) = (say("claim player"), say("claim device"));
        let (mine, theirs) = match self.side {
            Side::Player => (player, device),
            Side::Device => (device, player),
        };
        Some(Agreed { key, mine, theirs })
    }
}

impl Agreed {
    fn mac(&self, words: &[u8]) -> Hmac<Sha256> {
        // any length of a key is taken
        let mut m = Hmac::<Sha256>::new_from_slice(&self.key).expect("hmac");
        m.update(words);
        m
    }

    /// For the other end: this one had the secret.
    pub fn proof(&self) -> Proof {
        self.mac(&self.mine).finalize().into_bytes().into()
    }

    /// The other end had it (compared in constant time).
    pub fn proven(&self, proof: &[u8]) -> bool {
        self.mac(&self.theirs).verify_slice(proof).is_ok()
    }
}

/// The secret of a melody's code.
pub fn code_secret(tune: &str, code: u32) -> Vec<u8> {
    format!("melody {tune} {code:06X}").into_bytes()
}

/// The secret of the older way's token.
pub fn token_secret(token: &str) -> Vec<u8> {
    format!("token {token}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ends: whether the player believed the device, and the device the player.
    fn talk(p: &[u8], d: &[u8], seen_device: &[u8], seen_player: &[u8]) -> (bool, bool) {
        let phone = Claim::player(p, seen_device, b"the phone's key");
        let sink = Claim::device(d, b"the sink's key", seen_player);
        let (a, b) = (phone.message().to_vec(), sink.message().to_vec());
        let sink = sink.agree(&a).unwrap();
        let phone = phone.agree(&b).unwrap();
        (phone.proven(&sink.proof()), sink.proven(&phone.proof()))
    }

    #[test]
    fn the_same_code_and_keys() {
        let (k, other) = (code_secret("kalimba", 0xDD_A961), code_secret("kalimba", 1));
        let (d, p) = (b"the sink's key".as_slice(), b"the phone's key".as_slice());
        assert_eq!(talk(&k, &k, d, p), (true, true));
        assert_eq!(talk(&k, &other, d, p), (false, false));
        // somebody between them, with a key of his own
        assert_eq!(talk(&k, &k, b"another key", p), (false, false));
        assert_eq!(talk(&k, &k, d, b"another key"), (false, false));
        assert_ne!(code_secret("musicbox", 1), other);
    }

    #[test]
    fn no_message_no_agreement() {
        for bad in [&[][..], &[0u8; 33][..], &[0x41; 40][..]] {
            assert!(Claim::device(b"x", b"d", b"p").agree(bad).is_none());
        }
        // its own message sent back
        let c = Claim::device(b"x", b"d", b"p");
        let own = c.message().to_vec();
        assert!(c.agree(&own).is_none());
        // a proof is not the other's
        let a = Claim::player(b"x", b"d", b"p");
        let b = Claim::device(b"x", b"d", b"p");
        let m = b.message().to_vec();
        let a = a.agree(&m).unwrap();
        assert!(!a.proven(&a.proof()));
        assert!(!a.proven(&[]));
    }
}
