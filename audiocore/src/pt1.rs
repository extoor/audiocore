//! Pro Tracker 1 (ZX Spectrum, AY-3-8910), compiled modules (`.pt1`): the cells of its
//! pattern streams and the sound of a frame, on the row machinery of `rows`. Written from
//! how its player works (a 0x63-byte header: tempo, positions, loop position, 16 sample
//! and 16 ornament offsets, the patterns' offset, a 30-byte name; then the positions,
//! pattern numbers up to 0xFF), checked against reference register dumps frame by frame.
//!
//! A sample is its end and loop line, then lines of three bytes (level and the tone
//! offset's high bits; noise, its masks and the offset's sign; the offset's low byte); it
//! always loops. An ornament is read at the sample's line. A channel's commands (sample,
//! ornament, volume, envelope off) wait until its next note or rest; the envelope's shape
//! is written on the row that sets it.

use crate::rows::{self, Cell, Command, Player, Position, Song, Synth};

/// Pro Tracker 1's note table: Sound Tracker's, but for one note (0x3FD, not 0x3F0).
const NOTES: [u16; 96] = {
    let mut t = crate::stc::NOTES;
    t[23] = 0x3FD;
    t
};

const HEADER: usize = 0x63;
const NAME: std::ops::Range<usize> = 0x45..0x63;

/// The level of a line (0..16) at a volume (0..16).
const fn level(volume: u8, line: u8) -> u8 {
    (volume * line + 7) / 15
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Off,
    On,
    /// On, with the envelope.
    Envelope,
}

#[derive(Debug, Clone, Copy)]
struct Channel {
    state: State,
    note: u8,
    sample: usize,
    ornament: usize,
    volume: u8,
    /// The sample's line playing (it wraps at 256, as the player's byte).
    position: u8,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            state: State::Off,
            note: 0,
            sample: 0,
            ornament: 0,
            volume: 15,
            position: 0,
        }
    }
}

/// The sound of Pro Tracker 1.
#[derive(Debug, Clone)]
pub struct Pt1Synth {
    bytes: Vec<u8>,
    /// Where the samples and ornaments are, by their numbers (offsets in the module).
    samples: [usize; 16],
    ornaments: [usize; 16],
    /// What the channels read, taking effect on a note or a rest.
    next: [Channel; 3],
    channels: [Channel; 3],
    /// The envelope shape and period to set this frame (0: none).
    env_shape: u8,
    env_period: u16,
}

impl Pt1Synth {
    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }
}

impl Synth for Pt1Synth {
    fn reset(&mut self) {
        self.next = [Channel::default(); 3];
        self.channels = [Channel::default(); 3];
        self.env_shape = 0;
        self.env_period = 0;
    }

    fn cell(&mut self, c: usize, cell: &Cell, _regs: &mut [u8; 14]) {
        let next = &mut self.next[c];
        if let Some(s) = cell.sample {
            next.sample = usize::from(s & 15);
        }
        if let Some(o) = cell.ornament {
            next.ornament = usize::from(o & 15);
        }
        if let Some(v) = cell.volume {
            next.volume = v & 15;
        }
        for cmd in &cell.commands {
            match *cmd {
                Command::Envelope(shape, period) => {
                    next.state = State::Envelope;
                    self.env_shape = shape;
                    self.env_period = period;
                }
                Command::EnvelopeOff => next.state = State::On,
                _ => {}
            }
        }
        match cell.enabled {
            Some(true) => {
                next.note = cell.note.unwrap_or(0);
                next.position = 0;
                if next.state != State::Envelope {
                    next.state = State::On;
                }
            }
            Some(false) => next.state = State::Off,
            None => return,
        }
        self.channels[c] = *next;
    }

    fn frame(&mut self, _transposition: i8, regs: &mut [u8; 14]) {
        let mut mixer = 0u8;
        for c in 0..3 {
            let ch = self.channels[c];
            if ch.state == State::Off {
                regs[8 + c] = 0;
                continue;
            }
            let sample = self.samples[ch.sample];
            let (end, looping) = (self.byte(sample), self.byte(sample + 1));
            // the offset of a line's bytes, 3 × its number on, is a byte
            let line =
                |i: usize| self.byte(sample + 2 + ((3 * usize::from(ch.position) + i) & 0xFF));
            let (b0, b1, b2) = (line(0), line(1), line(2));
            let offset = self.byte(self.ornaments[ch.ornament] + usize::from(ch.position));
            // the ornament's offset is signed; past the table's ends, its first or last note
            let note = i32::from(ch.note) + i32::from(offset.cast_signed());
            let deviation = i32::from(b0 >> 4) << 8 | i32::from(b2);
            let deviation = if b1 & 0x20 != 0 {
                deviation
            } else {
                -deviation
            };
            rows::set_tone(regs, c, rows::tone(&NOTES, note, deviation));
            regs[8 + c] =
                level(ch.volume, b0 & 15) | if ch.state == State::Envelope { 0x10 } else { 0 };
            if b1 & 0x40 != 0 {
                mixer |= 1 << c;
            }
            if b1 & 0x80 != 0 {
                mixer |= 8 << c;
            } else {
                regs[6] = b1 & 31;
            }
            let ch = &mut self.channels[c];
            ch.position = ch.position.wrapping_add(1);
            if ch.position == end {
                ch.position = looping;
            }
        }
        regs[7] = mixer;
        if self.env_shape != 0 {
            regs[13] = self.env_shape;
            regs[11] = (self.env_period & 0xFF) as u8;
            regs[12] = (self.env_period >> 8) as u8;
            self.env_shape = 0;
        }
    }
}

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
    ])))
}

/// One event of a channel stream: the cell, where the next begins, a new skip count.
fn event(b: &[u8], mut at: usize) -> Option<(Cell, usize, Option<u8>)> {
    let mut cell = Cell::default();
    let mut skip = None;
    for _ in 0..64 {
        let cmd = *b.get(at)?;
        at += 1;
        match cmd {
            0x00..=0x5F => {
                cell.enabled = Some(true);
                cell.note = Some(cmd);
                return Some((cell, at, skip));
            }
            0x60..=0x6F => cell.sample = Some(cmd - 0x60),
            0x70..=0x7F => cell.ornament = Some(cmd - 0x70),
            0x80 => {
                cell.enabled = Some(false);
                return Some((cell, at, skip));
            }
            0x81 => cell.commands.push(Command::EnvelopeOff),
            0x82..=0x8F => {
                let period = u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]);
                at += 2;
                cell.commands.push(Command::Envelope(cmd - 0x81, period));
            }
            0x90 => return Some((cell, at, skip)),
            0x91..=0xA0 => cell.commands.push(Command::Tempo(cmd - 0x91)),
            0xA1..=0xB0 => cell.volume = Some(cmd - 0xA1),
            _ => skip = Some(cmd - 0xB1),
        }
    }
    None
}

/// The piece's name from the header, if it has one.
pub fn title(b: &[u8]) -> Option<String> {
    let s: String = b
        .get(NAME)?
        .iter()
        .map(|&c| {
            if (0x20..0x7F).contains(&c) {
                char::from(c)
            } else {
                ' '
            }
        })
        .collect();
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

/// A Pro Tracker 1 module, ready to play; `None` if the bytes are not one.
pub fn parse(b: &[u8]) -> Option<Player<Pt1Synth>> {
    if b.len() <= HEADER || b.len() > 0x10000 {
        return None;
    }
    let patterns_at = word(b, 0x43)?;
    // positions: pattern numbers up to one of 0x80 or more (the header's count may say
    // fewer), the loop position in the header
    let mut positions = Vec::new();
    let mut patterns: Vec<Vec<rows::Row>> = Vec::new();
    let mut numbers: Vec<usize> = Vec::new();
    for &n in b.get(HEADER..)?.iter().take(256) {
        if n >= 0x80 {
            break;
        }
        // the player's offset of a pattern, 6 × its number, is a byte
        let entry = (6 * usize::from(n)) & 0xFF;
        let pattern = match numbers.iter().position(|&e| e == entry) {
            Some(p) => p,
            None => {
                let at = patterns_at + entry;
                let starts = [word(b, at)?, word(b, at + 2)?, word(b, at + 4)?];
                patterns.push(rows::read_pattern(
                    starts,
                    |p| event(b, p),
                    |p| b.get(p).is_none_or(|&x| x == 0xFF),
                )?);
                numbers.push(entry);
                patterns.len() - 1
            }
        };
        positions.push(Position {
            pattern,
            transposition: 0,
        });
    }
    if positions.is_empty() {
        return None;
    }
    let mut samples = [0; 16];
    let mut ornaments = [0; 16];
    for i in 0..16 {
        samples[i] = word(b, 3 + 2 * i)?;
        ornaments[i] = word(b, 0x23 + 2 * i)?;
    }
    let loop_position = usize::from(b[2]);
    let song = Song {
        tempo: b[0],
        loop_position: if loop_position < positions.len() {
            loop_position
        } else {
            0
        },
        positions,
        patterns,
    };
    let mut synth = Pt1Synth {
        bytes: b.to_vec(),
        samples,
        ornaments,
        next: Default::default(),
        channels: Default::default(),
        env_shape: 0,
        env_period: 0,
    };
    synth.reset();
    Some(Player::new(song, synth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ay::Tune;

    #[test]
    fn levels_as_the_players_table() {
        assert_eq!(level(15, 9), 9);
        assert_eq!(level(1, 7), 0);
        assert_eq!(level(1, 8), 1);
        assert_eq!(level(2, 11), 1);
        assert_eq!(level(2, 12), 2);
        assert_eq!(level(0, 15), 0);
    }

    /// A small module: tempo 3, one position, one pattern whose channels play a note
    /// each on sample 1 with ornament 0, then end.
    fn module() -> Vec<u8> {
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            b[at] = (v & 0xFF) as u8;
            b[at + 1] = (v >> 8) as u8;
        };
        let mut b = vec![0u8; HEADER];
        b[0] = 3;
        b[1] = 1;
        b[NAME][..4].copy_from_slice(b"SONG");
        b.extend_from_slice(&[0, 0xFF]);
        // sample 1: two lines (level 15, then 12, tone on, noise off), looping on the last
        let sample = b.len();
        b.extend_from_slice(&[2, 1, 0x0F, 0x80, 0, 0x0C, 0x80, 0]);
        let ornament = b.len();
        b.extend_from_slice(&[0; 4]);
        // streams: sample 1, ornament 0, skip 1, note; then the end
        let streams = b.len();
        for _ in 0..3 {
            b.extend_from_slice(&[0x61, 0x70, 0xB2, 0x20, 0xFF]);
        }
        let patterns = b.len();
        b.extend_from_slice(&[0; 6]);
        for c in 0..3 {
            put(&mut b, patterns + 2 * c, streams + 5 * c);
        }
        put(&mut b, 3 + 2, sample);
        put(&mut b, 0x23, ornament);
        put(&mut b, 0x43, patterns);
        b
    }

    #[test]
    fn plays() {
        let b = module();
        assert_eq!(title(&b).as_deref(), Some("SONG"));
        let mut p = parse(&b).expect("a module");
        assert_eq!(
            p.frames(),
            5 * 3,
            "a pattern has at least five rows, of three frames"
        );
        p.tick();
        let regs = Tune::regs(&p);
        assert_eq!(regs[8], 15, "the first line's level");
        assert_eq!(regs[7], 0x38, "tones on, noise off");
        assert_eq!(u16::from(regs[0]) | u16::from(regs[1]) << 8, NOTES[0x20]);
        p.tick();
        assert_eq!(Tune::regs(&p)[8], 12);
        p.tick();
        assert_eq!(Tune::regs(&p)[8], 12, "the loop: the last line again");
    }

    /// Hostile bytes: every truncation and single-byte change of a module loads or is
    /// refused, and plays a while, without a panic.
    #[test]
    fn hostile_bytes_do_not_panic() {
        let good = module();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [0x00, 0x01, 0x5F, 0x80, 0x8F, 0x90, 0xB1, 0xFE, 0xFF] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        cases.push(vec![0xFF; 300]);
        cases.push(vec![0x00; 300]);
        for b in cases {
            if let Some(mut p) = parse(&b) {
                let n = p.frames().min(500);
                for _ in 0..n + 10 {
                    p.tick();
                }
            }
        }
    }
}
