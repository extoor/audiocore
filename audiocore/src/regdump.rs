//! PSG files (`.psg`): a dump of an AY's register writes, frame by frame, as emulators and
//! players write them (`PSG` and 0x1A, a version and a frame rate, padding to 16 bytes;
//! then the writes: a register and its value, 0xFF a new frame, 0xFE `n` 4·`n` frames,
//! 0xFD the end). Played as the AY formats are (`ay::Tune`), one chip; no patterns.
//!
//! The frames are as the reference dumps of the AY formats' check read them (the writes
//! after a 0xFF are its frame's; a mark before any write starts nothing).

/// A PSG dump being played.
pub struct Song {
    data: Vec<u8>,
    /// The next byte, idle frames still to come before the next writes, the end.
    at: usize,
    idle: u32,
    done: bool,
    pub regs: [u8; 14],
    struck: [bool; 3],
}

/// The dump's writes, from its header's end; `None` if the bytes are not a PSG dump.
fn body(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(..4)? != b"PSG\x1a" {
        return None;
    }
    bytes.get(16..)
}

impl Song {
    /// `None` if the bytes are not a PSG dump.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut s = Self {
            data: body(bytes)?.to_vec(),
            at: 0,
            idle: 0,
            done: false,
            regs: [0; 14],
            struck: [false; 3],
        };
        s.restart();
        Some(s)
    }

    pub fn restart(&mut self) {
        self.regs = [0; 14];
        self.regs[13] = 0xFF;
        self.struck = [false; 3];
        self.done = false;
        // a mark before any write: no frame of its own (0xFE n: its frames less the one
        // the writes after it take)
        let (at, idle) = match self.data.first() {
            Some(0xFF) => (1, 0),
            Some(0xFE) => (
                2,
                (4 * u32::from(self.data.get(1).copied().unwrap_or(0))).saturating_sub(1),
            ),
            _ => (0, 0),
        };
        self.at = at;
        self.idle = idle;
    }

    /// One frame: idle (the registers kept), or the writes up to the next mark.
    pub fn tick(&mut self) {
        self.regs[13] = 0xFF;
        self.struck = [false; 3];
        if self.idle > 0 {
            self.idle -= 1;
            return;
        }
        let before = self.regs;
        while let Some(&c) = self.data.get(self.at) {
            self.at += 1;
            match c {
                0xFD => {
                    self.done = true;
                    break;
                }
                0xFF => break,
                0xFE => {
                    let n = self.data.get(self.at).copied().unwrap_or(0);
                    self.at += 1;
                    self.idle = (4 * u32::from(n)).saturating_sub(1);
                    break;
                }
                r => {
                    let v = self.data.get(self.at).copied().unwrap_or(0);
                    self.at += 1;
                    if let Some(x) = self.regs.get_mut(usize::from(r)) {
                        *x = v;
                    }
                }
            }
        }
        if self.at >= self.data.len() {
            self.done = true;
        }
        // a channel strikes when its level comes up from silence, or the envelope it
        // takes starts over
        for c in 0..3 {
            let (old, new) = (before[8 + c] & 0x1F, self.regs[8 + c] & 0x1F);
            self.struck[c] = (old == 0 && new != 0) || (new & 0x10 != 0 && self.regs[13] != 0xFF);
        }
    }

    pub fn struck(&self, c: usize) -> bool {
        self.struck.get(c).copied().unwrap_or(false)
    }

    /// The last frame's writes were the dump's last.
    pub fn ended(&self) -> bool {
        self.done && self.idle == 0
    }

    /// Frames in the dump.
    pub fn frames(bytes: &[u8]) -> u64 {
        let Some(d) = body(bytes) else { return 0 };
        let (mut frames, mut wrote, mut i) = (0u64, false, 0usize);
        while let Some(&c) = d.get(i) {
            i += 1;
            match c {
                0xFD => break,
                0xFF | 0xFE => {
                    let n = if c == 0xFF {
                        1
                    } else {
                        i += 1;
                        4 * u64::from(d.get(i - 1).copied().unwrap_or(0))
                    };
                    // the first mark, before any write, starts the first frame
                    frames += if frames == 0 && !wrote {
                        n.saturating_sub(1)
                    } else {
                        n
                    };
                    wrote = true;
                }
                _ => {
                    i += 1;
                    wrote = true;
                }
            }
        }
        frames + u64::from(wrote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(body: &[u8]) -> Vec<u8> {
        let mut b = b"PSG\x1a\x0a\x32".to_vec();
        b.resize(16, 0);
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn frames_and_writes() {
        // frame 0: tone A and its level; then 8 idle frames (0xFE 2: 8 frames, the last
        // with the writes after it); then a level change and the envelope's shape
        let d = dump(&[
            0xFF, 0, 0x34, 1, 0x01, 8, 15, 0xFE, 2, 8, 0x10, 13, 0x0E, 0xFF, 0xFD,
        ]);
        assert_eq!(Song::frames(&d), 10);
        let mut s = Song::parse(&d).unwrap();
        s.tick();
        assert_eq!(
            (s.regs[0], s.regs[1], s.regs[8], s.regs[13]),
            (0x34, 1, 15, 0xFF)
        );
        assert!(s.struck(0) && !s.struck(1));
        for _ in 0..7 {
            s.tick();
            assert_eq!((s.regs[8], s.regs[13]), (15, 0xFF));
        }
        s.tick();
        assert_eq!((s.regs[8], s.regs[13]), (0x10, 0x0E));
        assert!(s.struck(0));
        s.tick();
        assert_eq!((s.regs[8], s.regs[13]), (0x10, 0xFF));
        assert!(s.ended());
        s.restart();
        s.tick();
        assert_eq!(s.regs[8], 15);
    }

    #[test]
    fn not_psg_and_cut() {
        assert!(Song::parse(b"PSG").is_none() && Song::parse(b"PT3!").is_none());
        // cut in a write, in a 0xFE: no panic
        for d in [dump(&[0, 1, 2]), dump(&[0xFE]), dump(&[])] {
            let mut s = Song::parse(&d).unwrap();
            for _ in 0..5 {
                s.tick();
            }
            let _ = Song::frames(&d);
        }
    }
}
