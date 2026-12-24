//! What is signed, and what a code or a key is proven over. Every one starts with its own
//! purpose and gives the length of each part: words signed for one thing are never good for
//! another, and no two readings of them exist.

/// The parts of a statement in one row of bytes.
fn row(purpose: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + parts.iter().map(|p| p.len() + 4).sum::<usize>());
    out.extend_from_slice(b"quasar-sink/1 ");
    out.extend_from_slice(purpose.as_bytes());
    out.push(0);
    for p in parts {
        out.extend_from_slice(&(p.len() as u32).to_be_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// A player proves its key to the device at each connection: signed by the player over the
/// device's key and the number it gave for this connection.
pub fn hello(device: &[u8], player: &[u8], number: &[u8]) -> Vec<u8> {
    row("hello", &[device, player, number])
}

/// The device forgot everybody and has another key: signed by the old one, so that a player
/// that knew it can tell this from a stranger in its place.
pub fn moved(old: &[u8], new: &[u8]) -> Vec<u8> {
    row("moved", &[old, new])
}

/// What both ends of a `claim` answer for: who they are and what they said.
pub(crate) fn claim(side: &str, device: &[u8], player: &[u8], a: &[u8], b: &[u8]) -> Vec<u8> {
    row(side, &[device, player, a, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_readings() {
        assert_ne!(hello(b"ab", b"c", b"d"), hello(b"a", b"bc", b"d"));
        assert_ne!(moved(b"a", b"b"), moved(b"b", b"a"));
        assert!(hello(b"a", b"b", b"c").starts_with(b"quasar-sink/1 hello\0"));
    }
}
