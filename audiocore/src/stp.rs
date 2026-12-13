//! Sound Tracker Pro (KSA Software, ZX Spectrum, AY-3-8910), compiled modules (`.stp`):
//! the cells of its pattern streams and the sound of a frame, on the row machinery of
//! `rows`. Written from the format's description published with KSA's player (Echo #3,
//! 1997) and how that player sounds it, checked frame by frame against other players'
//! register dumps:
//!
//! - header: tempo, the offsets of the positions, the patterns, the ornaments and the
//!   samples, a relocation count (the player adds its address to the pointers of the
//!   tables; offsets from the module's start either way), optionally
//!   "KSA SOFTWARE COMPILATION OF " and a 25-byte name;
//! - positions: count, loop, then pairs (6 × pattern, transposition);
//! - a sample: loop, length, then 4-byte lines (level, tone and noise masks; the
//!   envelope mask and the noise; a 16-bit tone offset); an ornament: loop, length, note
//!   offsets;
//! - a channel's level is the sample's less the channel's attenuation (not below zero);
//!   the envelope lets the sample's envelope bit through; a glide adds to the tone every
//!   frame from the note on; the noise is the last channel's that lets noise through.

use crate::rows::{self, Cell, Command, Player, Position, Song, Synth};
use crate::stc::NOTES;

const HEADER: usize = 10;

/// A channel's sample cursor when it is silent (the cursor of a playing sample is below).
const SILENT: u8 = 0xFC;

/// The ornament an envelope command sets: one step, no offset.
const NO_ORNAMENT: u8 = 0xFF;

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    note: u8,
    /// The sample's offset in the module (its loop byte), the cursor in bytes (4 a line;
    /// `SILENT` and above: silent — a sample of 33 lines or more reaches 128), the loop
    /// and the end in bytes.
    sample: usize,
    position: u8,
    sample_loop: u8,
    sample_end: u8,
    /// The ornament's offset in the module (`None`: the envelope's empty one), its cursor,
    /// loop and length.
    ornament: Option<usize>,
    ornament_position: u8,
    ornament_loop: u8,
    ornament_len: u8,
    /// Taken from the sample's level.
    attenuation: u8,
    /// 0x0F without the envelope, 0x1F with it.
    mask: u8,
    glide: i16,
    /// The glide so far.
    slid: u16,
}

/// The sound of Sound Tracker Pro.
#[derive(Debug, Clone)]
pub struct StpSynth {
    bytes: Vec<u8>,
    samples_at: usize,
    ornaments_at: usize,
    channels: [Channel; 3],
    /// The envelope shape to write this frame (0: none) and its period.
    env_shape: u8,
    env_period: u8,
    noise: u8,
}

impl StpSynth {
    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }

    fn word(&self, at: usize) -> usize {
        usize::from(self.byte(at)) | usize::from(self.byte(at + 1)) << 8
    }

    fn set_ornament(&mut self, c: usize, n: u8) {
        let ch = &mut self.channels[c];
        if n == NO_ORNAMENT {
            ch.ornament = None;
            ch.ornament_loop = 0;
            ch.ornament_len = 1;
        } else {
            let at = self.word(self.ornaments_at + 2 * usize::from(n));
            let (looping, len) = (self.byte(at), self.byte(at + 1));
            let ch = &mut self.channels[c];
            ch.ornament = Some(at);
            ch.ornament_loop = looping;
            ch.ornament_len = len;
        }
    }

    fn set_sample(&mut self, c: usize, n: u8) {
        let at = self.word(self.samples_at + 2 * usize::from(n));
        let (looping, len) = (self.byte(at), self.byte(at + 1));
        let ch = &mut self.channels[c];
        ch.sample = at;
        ch.sample_loop = looping.wrapping_mul(4);
        ch.sample_end = len.wrapping_mul(4);
    }
}

impl Synth for StpSynth {
    fn reset(&mut self) {
        self.channels = [Channel {
            position: SILENT,
            ornament_len: 1,
            mask: 0x0F,
            ..Channel::default()
        }; 3];
        for c in 0..3 {
            self.set_ornament(c, 0);
        }
        self.env_shape = 0;
        self.env_period = 0;
        self.noise = 0;
    }

    fn cell(&mut self, c: usize, cell: &Cell, _regs: &mut [u8; 14]) {
        if let Some(s) = cell.sample {
            self.set_sample(c, s);
            if self.channels[c].position < SILENT {
                self.channels[c].position = 0;
            }
        }
        // a new ornament without a note goes on from the old one's step (a note starts
        // it over); checked against the reference's dumps: 8 more files match
        if let Some(o) = cell.ornament {
            self.set_ornament(c, o);
        }
        let ch = &mut self.channels[c];
        if let Some(v) = cell.volume {
            ch.attenuation = 15 - v;
        }
        for cmd in &cell.commands {
            match *cmd {
                Command::Envelope(shape, period) => {
                    ch.mask = 0x1F;
                    ch.glide = 0;
                    self.env_shape = shape;
                    #[allow(clippy::cast_possible_truncation)] // a byte in the module
                    {
                        self.env_period = period as u8;
                    }
                }
                Command::EnvelopeOff => {
                    ch.mask = 0x0F;
                    ch.glide = 0;
                }
                Command::Glide(step) => ch.glide = i16::from(step),
                _ => {}
            }
        }
        match cell.enabled {
            Some(true) => {
                if let Some(n) = cell.note {
                    ch.note = n;
                }
                ch.position = 0;
                ch.ornament_position = 0;
                ch.slid = 0;
            }
            Some(false) => ch.position = SILENT,
            None => {}
        }
    }

    fn frame(&mut self, transposition: i8, regs: &mut [u8; 14]) {
        let mut mixer = 0u8;
        for c in 0..3 {
            let ch = self.channels[c];
            // the ornament steps on even when the channel is silent; a step beyond a
            // shorter new ornament's end adds nothing and goes back to its loop
            let offset = ch
                .ornament
                .filter(|_| ch.ornament_position < ch.ornament_len)
                .map_or(0, |at| {
                    self.byte(at + 2 + usize::from(ch.ornament_position))
                });
            let mut next = ch.ornament_position.wrapping_add(1);
            if next >= ch.ornament_len {
                next = ch.ornament_loop;
            }
            self.channels[c].ornament_position = next;
            // the note's index wraps as the player's (a byte, doubled)
            let index = ch
                .note
                .wrapping_add(transposition.cast_unsigned())
                .wrapping_add(offset)
                & 0x7F;
            let base = NOTES.get(usize::from(index)).copied().unwrap_or(0);
            if ch.position >= SILENT {
                regs[8 + c] = 0;
                mixer |= 9 << c;
                continue;
            }
            let line = ch.sample + 2 + usize::from(ch.position);
            let mut next = ch.position.wrapping_add(4);
            if next == ch.sample_end {
                next = ch.sample_loop;
            }
            self.channels[c].position = next;
            let (e, d) = (self.byte(line), self.byte(line + 1));
            #[allow(clippy::cast_possible_truncation)] // a 16-bit word in the module
            let vibrato = self.word(line + 2) as u16;
            let level = (e & 15).saturating_sub(ch.attenuation);
            regs[8 + c] = (level | if d & 1 != 0 { 0x10 } else { 0 }) & ch.mask;
            // the masks as the player rotates them into the mixer
            mixer |= match c {
                0 => (e >> 4) & 0x0F,
                1 => e.rotate_right(3) & 0x1E,
                _ => e.rotate_right(2) & 0x3C,
            };
            if e & 0x80 == 0 {
                self.noise = d >> 1;
            }
            let ch = &mut self.channels[c];
            ch.slid = ch.slid.wrapping_add(ch.glide.cast_unsigned());
            let tone = base.wrapping_add(ch.slid).wrapping_add(vibrato) & 0xFFF;
            rows::set_tone(regs, c, tone);
        }
        regs[6] = self.noise;
        regs[7] = mixer;
        regs[12] = 0;
        if self.env_shape != 0 {
            regs[13] = self.env_shape;
            regs[11] = self.env_period;
        }
        self.env_shape = 0;
    }
}

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
    ])))
}

/// One event of a channel stream: the cell, where the next begins, a new skip count. A
/// channel at its stream's end (0) holds there with nothing to play.
fn event(b: &[u8], mut at: usize) -> Option<(Cell, usize, Option<u8>)> {
    let mut cell = Cell::default();
    let mut skip = None;
    if *b.get(at)? == 0 {
        return Some((cell, at, None));
    }
    for _ in 0..64 {
        let cmd = *b.get(at)?;
        at += 1;
        match cmd {
            0x00 => return None,
            0x01..=0x60 => {
                cell.enabled = Some(true);
                cell.note = Some(cmd - 1);
                return Some((cell, at, skip));
            }
            0x61..=0x6F => cell.sample = Some(cmd - 0x61),
            0x70..=0x7F => {
                cell.ornament = Some(cmd - 0x70);
                cell.commands.push(Command::EnvelopeOff);
            }
            0x80..=0xBF => skip = Some(cmd - 0x80),
            0xC0..=0xCF => {
                cell.ornament = Some(NO_ORNAMENT);
                cell.commands
                    .push(Command::Envelope(cmd - 0xC0, u16::from(*b.get(at)?)));
                at += 1;
            }
            0xD0..=0xDF => {
                cell.enabled = Some(false);
                return Some((cell, at, skip));
            }
            0xE0..=0xEF => return Some((cell, at, skip)),
            0xF0 => {
                cell.commands.push(Command::Glide(b.get(at)?.cast_signed()));
                at += 1;
            }
            0xF1..=0xFF => cell.volume = Some(15 - (cmd - 0xF1)),
        }
    }
    None
}

/// The name in a KSA compilation's header, if it has one.
pub fn title(b: &[u8]) -> Option<String> {
    let id = b.get(HEADER..HEADER + 28)?;
    if id != b"KSA SOFTWARE COMPILATION OF " {
        return None;
    }
    let name = b.get(HEADER + 28..HEADER + 53)?;
    let s: String = name.iter().map(|&c| char::from(c)).collect();
    Some(s.trim_end().to_string())
}

/// A Sound Tracker Pro (compiled) module, ready to play; `None` if the bytes are not one.
pub fn parse(b: &[u8]) -> Option<Player<StpSynth>> {
    if b.len() < HEADER + 8 || b.len() > 0x10000 {
        return None;
    }
    let tempo = b[0];
    let (positions_at, patterns_at, ornaments_at, samples_at) =
        (word(b, 1)?, word(b, 3)?, word(b, 5)?, word(b, 7)?);
    let tables = [positions_at, patterns_at, ornaments_at, samples_at];
    if tempo == 0 || tables.iter().any(|&t| t < HEADER || t >= b.len()) {
        return None;
    }
    let count = usize::from(*b.get(positions_at)?);
    let loop_position = usize::from(*b.get(positions_at + 1)?);
    if count == 0 || loop_position >= count {
        return None;
    }
    // patterns by their entries' numbers (an entry is 6 bytes: three stream offsets)
    let mut positions = Vec::with_capacity(count);
    let mut numbers: Vec<usize> = Vec::new();
    for i in 0..count {
        let at = positions_at + 2 + 2 * i;
        let entry = usize::from(*b.get(at)?);
        if entry % 6 != 0 {
            return None;
        }
        let number = entry / 6;
        if !numbers.contains(&number) {
            numbers.push(number);
        }
        positions.push(Position {
            pattern: number,
            transposition: b.get(at + 1)?.cast_signed(),
        });
    }
    let last = numbers.iter().copied().max().unwrap_or(0);
    let mut patterns: Vec<Vec<rows::Row>> = vec![Vec::new(); last + 1];
    for &n in &numbers {
        let at = patterns_at + 6 * n;
        let starts = [word(b, at)?, word(b, at + 2)?, word(b, at + 4)?];
        if starts.iter().any(|&s| s < HEADER || s >= b.len()) {
            return None;
        }
        patterns[n] = rows::read_pattern(
            starts,
            |p| event(b, p),
            |p| b.get(p).is_none_or(|&x| x == 0),
        )?;
    }
    let song = Song {
        tempo,
        positions,
        loop_position,
        patterns,
    };
    let mut synth = StpSynth {
        bytes: b.to_vec(),
        samples_at,
        ornaments_at,
        channels: Default::default(),
        env_shape: 0,
        env_period: 0,
        noise: 0,
    };
    synth.reset();
    Some(Player::new(song, synth))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small module: tempo 3, one position, one pattern whose channels play a note
    /// each on sample 1 with ornament 0, then end.
    fn module() -> Vec<u8> {
        let mut b = vec![0u8; HEADER];
        b[0] = 3;
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            b[at] = (v & 0xFF) as u8;
            b[at + 1] = (v >> 8) as u8;
        };
        // streams: sample 1, ornament 0, skip 1, note; then the end
        let streams = b.len();
        for _ in 0..3 {
            b.extend_from_slice(&[0x61, 0x70, 0x81, 0x20, 0x00]);
        }
        let positions = b.len();
        b.extend_from_slice(&[1, 0, 0, 0]);
        let patterns = b.len();
        for c in 0..3 {
            b.extend_from_slice(&[0, 0]);
            let at = b.len() - 2;
            put(&mut b, at, streams + 5 * c);
        }
        let ornament = b.len();
        b.extend_from_slice(&[0, 1, 0]);
        let ornaments = b.len();
        b.extend_from_slice(&[0, 0]);
        let at = b.len() - 2;
        put(&mut b, at, ornament);
        let sample = b.len();
        b.extend_from_slice(&[0, 2, 0x0F, 0, 0, 0, 0x0C, 0, 1, 0]);
        let samples = b.len();
        b.extend_from_slice(&[0, 0]);
        let at = b.len() - 2;
        put(&mut b, at, sample);
        put(&mut b, 1, positions);
        put(&mut b, 3, patterns);
        put(&mut b, 5, ornaments);
        put(&mut b, 7, samples);
        b
    }

    #[test]
    fn plays() {
        use crate::ay::Tune;
        let mut p = parse(&module()).expect("a module");
        assert_eq!(
            p.frames(),
            5 * 3,
            "a pattern has at least five rows, of three frames"
        );
        p.tick();
        let regs = Tune::regs(&p);
        assert_eq!(regs[8], 15, "the first line's level");
        assert_eq!(regs[7] & 7, 0, "tones on");
        p.tick();
        assert_eq!(Tune::regs(&p)[8], 12);
    }

    /// Hostile bytes: every truncation and single-byte change of a module loads or is
    /// refused, and plays a while, without a panic.
    #[test]
    fn hostile_bytes_do_not_panic() {
        use crate::ay::Tune;
        let good = module();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [0x00, 0x01, 0x5F, 0x80, 0xC0, 0xCF, 0xF0, 0xFF] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        cases.push(vec![0xFF; 300]);
        for b in cases {
            if let Some(mut p) = parse(&b) {
                let n = p.frames().min(500);
                for _ in 0..n + 10 {
                    p.tick();
                    let _ = Tune::regs(&p);
                }
            }
        }
    }
}
