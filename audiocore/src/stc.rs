//! Sound Tracker (ZX Spectrum, AY-3-8910), compiled modules (`.stc`): the cells of its
//! pattern streams and the sound of a frame, on the row machinery of `rows`. Written
//! from the format's description (a 27-byte header, 16 numbered samples of 32 lines and
//! a loop, numbered ornaments of 32 offsets, numbered patterns, positions with a
//! transposition) and how players sound it: a sample plays 32 frames, then its loop, or
//! stops; the envelope is restarted once, on the note that sets it. Sound Tracker 3
//! (`.st3`, `parse_st3`), KSA's compilation of its songs, plays on the same player.

use crate::rows::{self, Cell, Command, Player, Position, Song, Synth};

/// Sound Tracker's note table.
pub(crate) const NOTES: [u16; 96] = [
    0xEF8, 0xE10, 0xD60, 0xC80, 0xBD8, 0xB28, 0xA88, 0x9F0, 0x960, 0x8E0, 0x858, 0x7E0, //
    0x77C, 0x708, 0x6B0, 0x640, 0x5EC, 0x594, 0x544, 0x4F8, 0x4B0, 0x470, 0x42C, 0x3F0, //
    0x3BE, 0x384, 0x358, 0x320, 0x2F6, 0x2CA, 0x2A2, 0x27C, 0x258, 0x238, 0x216, 0x1F8, //
    0x1DF, 0x1C2, 0x1AC, 0x190, 0x17B, 0x165, 0x151, 0x13E, 0x12C, 0x11C, 0x10B, 0x0FC, //
    0x0EF, 0x0E1, 0x0D6, 0x0C8, 0x0BD, 0x0B2, 0x0A8, 0x09F, 0x096, 0x08E, 0x085, 0x07E, //
    0x077, 0x070, 0x06B, 0x064, 0x05E, 0x059, 0x054, 0x04F, 0x04B, 0x047, 0x042, 0x03F, //
    0x03B, 0x038, 0x035, 0x032, 0x02F, 0x02C, 0x02A, 0x027, 0x025, 0x023, 0x021, 0x01F, //
    0x01D, 0x01C, 0x01A, 0x019, 0x017, 0x016, 0x015, 0x013, 0x012, 0x011, 0x010, 0x00F,
];

const HEADER: usize = 27;
const SAMPLE_SIZE: usize = 99;
const ORNAMENT_SIZE: usize = 33;
const PATTERN_ENTRY: usize = 7;

#[derive(Debug, Clone, Copy, Default)]
struct Line {
    level: u8,
    noise: u8,
    noise_off: bool,
    /// The tone off (the envelope alone sounds).
    tone_off: bool,
    effect: i32,
}

#[derive(Debug, Clone, Default)]
struct Sample {
    lines: [Line; 32],
    /// Whether the sample loops, from which line, to which (the loop runs
    /// `loop_end - looping + 1` lines).
    loops: bool,
    looping: usize,
    loop_end: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    note: u8,
    /// Frames left of the sample's run (-1: silent); the line playing.
    countdown: i32,
    position: usize,
    sample: usize,
    ornament: usize,
    /// 0 off, 1 on (the shape is set this frame), 2 on.
    envelope: u8,
}

impl Channel {
    fn next(&mut self, s: &Sample) {
        if self.countdown < 0 {
            return;
        }
        self.countdown -= 1;
        self.position = (self.position + 1) & 31;
        if self.countdown == 0 {
            if s.loops {
                self.position = s.looping & 31;
                #[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)] // < 33
                {
                    self.countdown = (s.loop_end - s.looping + 1) as i32;
                }
            } else {
                self.countdown = -1;
            }
        }
    }
}

/// The sound of Sound Tracker.
#[derive(Debug, Clone)]
pub struct StcSynth {
    /// By their numbers (0..16).
    samples: Vec<Sample>,
    ornaments: Vec<[i8; 32]>,
    channels: [Channel; 3],
    /// The envelope shape and period to set this frame (0: none).
    env_shape: u8,
    env_period: u16,
}

impl Synth for StcSynth {
    fn reset(&mut self) {
        self.channels = [Channel {
            countdown: -1,
            ..Channel::default()
        }; 3];
        self.env_shape = 0;
        self.env_period = 0;
    }

    fn cell(&mut self, c: usize, cell: &Cell, _regs: &mut [u8; 14]) {
        let ch = &mut self.channels[c];
        if let Some(on) = cell.enabled {
            ch.countdown = if on { 32 } else { -1 };
        }
        if let Some(n) = cell.note {
            ch.note = n;
            ch.position = 0;
        }
        if let Some(s) = cell.sample {
            ch.sample = usize::from(s);
        }
        if let Some(o) = cell.ornament {
            ch.ornament = usize::from(o);
        }
        for cmd in &cell.commands {
            match *cmd {
                Command::Envelope(shape, period) => {
                    self.env_shape = shape;
                    self.env_period = period;
                    ch.envelope = 1;
                }
                Command::EnvelopeOff => ch.envelope = 0,
                _ => {}
            }
        }
    }

    fn frame(&mut self, transposition: i8, regs: &mut [u8; 14]) {
        let empty = Sample::default();
        let mut mixer = 0u8;
        for c in 0..3 {
            let ch = self.channels[c];
            let s = self.samples.get(ch.sample).unwrap_or(&empty);
            // the line of the frame: one on from the cursor
            let mut next = ch;
            next.next(s);
            if next.countdown < 0 {
                regs[8 + c] = 0;
                continue;
            }
            let at = (next.position + 31) & 31;
            let line = s.lines[at];
            let offset = self.ornaments.get(ch.ornament).map_or(0, |o| o[at]);
            let note = i32::from(ch.note) + i32::from(offset) + i32::from(transposition);
            rows::set_tone(regs, c, rows::tone(&NOTES, note, line.effect));
            regs[8 + c] = line.level | if ch.envelope > 0 { 0x10 } else { 0 };
            if line.tone_off {
                mixer |= 1 << c;
            }
            if line.noise_off {
                mixer |= 8 << c;
            } else {
                regs[6] = line.noise & 31;
            }
        }
        regs[7] = mixer;
        if self.env_shape != 0 {
            regs[13] = self.env_shape;
            regs[11] = (self.env_period & 0xFF) as u8;
            regs[12] = (self.env_period >> 8) as u8;
        }
        // on: the cursors, and the envelope's shape is set once
        for c in 0..3 {
            let s = self
                .samples
                .get(self.channels[c].sample)
                .cloned()
                .unwrap_or_default();
            let ch = &mut self.channels[c];
            ch.next(&s);
            if ch.countdown >= 0 && ch.envelope == 1 {
                ch.envelope = 2;
            }
        }
        // the shape is written again every frame until a channel sounds the envelope: set
        // on a silent channel, it would otherwise start before it is heard
        if regs[8..11].iter().any(|&v| v & 0x10 != 0) {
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
            0x70..=0x7F => {
                cell.commands.push(Command::EnvelopeOff);
                cell.ornament = Some(cmd - 0x70);
            }
            0x80 => {
                cell.enabled = Some(false);
                return Some((cell, at, skip));
            }
            0x81 => return Some((cell, at, skip)),
            0x82 => {
                cell.ornament = Some(0);
                cell.commands.push(Command::EnvelopeOff);
            }
            0x83..=0x8E => {
                cell.ornament = Some(0);
                cell.commands
                    .push(Command::Envelope(cmd - 0x80, u16::from(*b.get(at)?)));
                at += 1;
            }
            _ => skip = Some(cmd.wrapping_sub(0xA1)),
        }
    }
    None
}

/// A Sound Tracker (compiled) module, ready to play; `None` if the bytes are not one.
pub fn parse(b: &[u8]) -> Option<Player<StcSynth>> {
    if b.len() < HEADER + SAMPLE_SIZE || b.len() > 0x10000 {
        return None;
    }
    let (positions_at, ornaments_at, patterns_at) = (word(b, 1)?, word(b, 3)?, word(b, 5)?);
    // positions: a count less one, then (pattern number, transposition) pairs
    let count = usize::from(*b.get(positions_at)?) + 1;
    let mut positions = Vec::with_capacity(count);
    for i in 0..count {
        let at = positions_at + 1 + 2 * i;
        let number = *b.get(at)?;
        if !(1..=32).contains(&number) {
            return None;
        }
        positions.push(Position {
            pattern: usize::from(number - 1),
            transposition: b.get(at + 1)?.cast_signed(),
        });
    }
    // Patterns, samples, ornaments: numbered entries, the first with a number counts. A
    // table may be shorter than its room, other data after it: an entry with a number
    // already seen is not one.
    let mut patterns: Vec<Vec<rows::Row>> = vec![vec![Default::default(); 64]; 32];
    let mut seen = [false; 32];
    let mut found = false;
    for e in 0..32 {
        let at = patterns_at + e * PATTERN_ENTRY;
        let Some(&number) = b.get(at) else { break };
        if !(1..=32).contains(&number) {
            break;
        }
        if seen[usize::from(number - 1)] {
            continue;
        }
        seen[usize::from(number - 1)] = true;
        let starts = [word(b, at + 1)?, word(b, at + 3)?, word(b, at + 5)?];
        let rows = rows::read_pattern(
            starts,
            |p| event(b, p),
            |p| b.get(p).is_none_or(|&x| x == 0xFF),
        )?;
        patterns[usize::from(number - 1)] = rows;
        found = true;
    }
    if !found {
        return None;
    }
    // samples, by their numbers, right after the header
    let mut samples = vec![Sample::default(); 16];
    let mut seen = [false; 16];
    for e in 0..16 {
        let at = HEADER + e * SAMPLE_SIZE;
        let Some(raw) = b.get(at..at + SAMPLE_SIZE) else {
            break;
        };
        let number = usize::from(raw[0]);
        if number >= 16 || seen[number] {
            continue;
        }
        seen[number] = true;
        let mut lines = [Line::default(); 32];
        for (k, line) in lines.iter_mut().enumerate() {
            let (a, n, lo) = (raw[1 + 3 * k], raw[2 + 3 * k], raw[3 + 3 * k]);
            let v = i32::from(a & 0xF0) * 16 + i32::from(lo);
            *line = Line {
                level: a & 15,
                noise: n & 31,
                noise_off: n & 0x80 != 0,
                tone_off: n & 0x40 != 0,
                effect: if n & 0x20 != 0 { v } else { -v },
            };
        }
        let looping = usize::from(raw[97]).min(32);
        let loop_end = (usize::from(raw[97]) + usize::from(raw[98])).min(32);
        samples[number] = Sample {
            lines,
            loops: looping > 0,
            looping,
            loop_end,
        };
    }
    let mut ornaments = vec![[0i8; 32]; 16];
    let mut seen = [false; 16];
    for e in 0..16 {
        let at = ornaments_at + e * ORNAMENT_SIZE;
        let Some(raw) = b.get(at..at + ORNAMENT_SIZE) else {
            break;
        };
        let number = usize::from(raw[0]);
        if number >= 16 || seen[number] {
            continue;
        }
        seen[number] = true;
        for k in 0..32 {
            ornaments[number][k] = raw[1 + k].cast_signed();
        }
    }
    let song = Song {
        tempo: b[0],
        positions,
        loop_position: 0,
        patterns,
    };
    let mut synth = StcSynth {
        samples,
        ornaments,
        channels: Default::default(),
        env_shape: 0,
        env_period: 0,
    };
    synth.reset();
    Some(Player::new(song, synth))
}

/// Sound Tracker 1.x's own files (`.st1`, not compiled): 15 samples of 130 bytes (32
/// levels, 32 noises with the masks, 32 effects as words, loop and its length), 256
/// positions (pattern number from 1, transposition) and the count less one, 17 ornaments
/// of 32 offsets, the tempo, the rows a pattern, then the patterns: 64 rows of three
/// cells of 3 bytes (the note: rest bit, halftone from A, octave; sample and effect;
/// the effect's value or the ornament).
const ST1_SAMPLE: usize = 130;
const ST1_POSITIONS: usize = 15 * ST1_SAMPLE;
const ST1_LENGTH: usize = ST1_POSITIONS + 512;
const ST1_ORNAMENTS: usize = ST1_LENGTH + 1;
const ST1_TEMPO: usize = ST1_ORNAMENTS + 17 * 32;
const ST1_PATTERNS: usize = ST1_TEMPO + 2;
const ST1_PATTERN: usize = 64 * 9;

/// A Sound Tracker 1.x module (`.st1`), ready to play; `None` if the bytes are not one.
pub fn parse_st1(b: &[u8]) -> Option<Player<StcSynth>> {
    if b.len() < ST1_PATTERNS + ST1_PATTERN || b.len() > 0x10000 {
        return None;
    }
    let mut samples = vec![Sample::default(); 16];
    for (i, sample) in samples.iter_mut().enumerate().skip(1) {
        let raw = &b[(i - 1) * ST1_SAMPLE..i * ST1_SAMPLE];
        let mut lines = [Line::default(); 32];
        for (k, line) in lines.iter_mut().enumerate() {
            let (level, n) = (raw[k], raw[32 + k]);
            let e = u16::from_le_bytes([raw[64 + 2 * k], raw[65 + 2 * k]]);
            if level > 15 || n & 0x20 != 0 || e >> 8 > 0x1F {
                return None;
            }
            let v = i32::from(e & 0xFFF);
            *line = Line {
                level,
                noise: n & 31,
                noise_off: n & 0x80 != 0,
                tone_off: n & 0x40 != 0,
                effect: if e & 0x1000 != 0 { v } else { -v },
            };
        }
        let (start, len) = (usize::from(raw[128]), usize::from(raw[129]));
        if start > 31 || len > 31 {
            return None;
        }
        *sample = Sample {
            lines,
            loops: start > 0,
            looping: start,
            loop_end: (start + len).min(32),
        };
    }
    let (tempo, rows) = (b[ST1_TEMPO], usize::from(b[ST1_TEMPO + 1]));
    let count = usize::from(b[ST1_LENGTH]) + 1;
    if !(2..=15).contains(&tempo) || !(32..=64).contains(&rows) || count > 128 {
        return None;
    }
    let stored = 1 + (b.len() - ST1_PATTERNS - ST1_PATTERN) / ST1_PATTERN;
    let mut positions = Vec::with_capacity(count);
    let mut patterns: Vec<Vec<rows::Row>> = vec![Vec::new(); 32];
    for i in 0..count {
        let (number, shift) = (b[ST1_POSITIONS + 2 * i], b[ST1_POSITIONS + 2 * i + 1]);
        if !(1..=32).contains(&number) {
            return None;
        }
        let pattern = usize::from(number - 1);
        if patterns[pattern].is_empty() {
            patterns[pattern] = if pattern < stored {
                st1_pattern(&b[ST1_PATTERNS + pattern * ST1_PATTERN..], rows)
            } else {
                vec![Default::default(); rows]
            };
        }
        positions.push(Position {
            pattern,
            transposition: shift.cast_signed(),
        });
    }
    let mut ornaments = vec![[0i8; 32]; 16];
    for (i, ornament) in ornaments.iter_mut().enumerate() {
        for (k, o) in ornament.iter_mut().enumerate() {
            *o = b[ST1_ORNAMENTS + 32 * i + k].cast_signed();
        }
    }
    let song = Song {
        tempo,
        positions,
        loop_position: 0,
        patterns,
    };
    let mut synth = StcSynth {
        samples,
        ornaments,
        channels: Default::default(),
        env_shape: 0,
        env_period: 0,
    };
    synth.reset();
    Some(Player::new(song, synth))
}

/// The rows of a Sound Tracker 1.x pattern. A cell without a note does nothing; an
/// envelope already set on the channel in this pattern is not set again (nor restarted).
fn st1_pattern(p: &[u8], rows: usize) -> Vec<rows::Row> {
    // the halftones from the note's bits 3..6, from A; 0xFF: none
    const HALFTONES: [u8; 16] = [0xFF, 0xFF, 9, 10, 11, 0xFF, 0, 1, 2, 3, 4, 0xFF, 5, 6, 7, 8];
    let mut env = [(0u8, 0u8); 3];
    (0..rows)
        .map(|r| {
            let mut row: rows::Row = Default::default();
            for (c, (slot, env)) in row.iter_mut().zip(&mut env).enumerate() {
                let [note, es, param] =
                    [p[9 * r + 3 * c], p[9 * r + 3 * c + 1], p[9 * r + 3 * c + 2]];
                let mut cell = Cell::default();
                if note & 0x80 != 0 {
                    cell.enabled = Some(false);
                    *slot = Some(cell);
                    continue;
                }
                let half = HALFTONES[usize::from((note >> 3) & 15)];
                if note & 0x78 == 0 || half == 0xFF {
                    continue;
                }
                cell.enabled = Some(true);
                cell.note = Some(half + 12 * (note & 7));
                if es >> 4 != 0 {
                    cell.sample = Some(es >> 4);
                }
                match es & 15 {
                    15 => {
                        cell.ornament = Some(param & 15);
                        cell.commands.push(Command::EnvelopeOff);
                        env.0 = 0;
                    }
                    e @ (8 | 10 | 12 | 13 | 14) => {
                        if (e, param) != *env {
                            *env = (e, param);
                            cell.ornament = Some(0);
                            cell.commands.push(Command::Envelope(e, u16::from(param)));
                        }
                    }
                    1 => {
                        cell.ornament = Some(0);
                        cell.commands.push(Command::EnvelopeOff);
                        env.0 = 0;
                    }
                    _ => {}
                }
                *slot = Some(cell);
            }
            row
        })
        .collect()
}

/// The name KSA's compiler puts at byte 9 of Sound Tracker 3 modules.
const ST3_ID: &[u8] = b"KSA SOFTWARE COMPILATION OF ";
const ST3_SAMPLE_SIZE: usize = 130;

/// The piece's name, if the module has KSA's 55-byte name after its header.
pub fn st3_title(b: &[u8]) -> Option<String> {
    let name = b.get(9..64).filter(|n| n.starts_with(ST3_ID))?;
    let s: String = name[ST3_ID.len()..]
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

/// A Sound Tracker 3 module (`.st3`, KSA's compilation of Sound Tracker songs, after
/// Sergey Bulba's description): a 9-byte header (tempo; offsets of the positions, the
/// sample and ornament tables, the patterns), samples of 130 bytes (loop start and end,
/// 32 lines of a 16-bit tone offset, level with the tone and noise masks, noise),
/// ornaments of 32 offsets, Sound Tracker's pattern streams (samples counted from 0) and
/// positions of (transposition, 6 × pattern). `None` if the bytes are not one.
pub fn parse_st3(b: &[u8]) -> Option<Player<StcSynth>> {
    if b.len() < 9 + ST3_SAMPLE_SIZE || b.len() > 0x10000 {
        return None;
    }
    let [positions_at, samples_at, ornaments_at, patterns_at] =
        [word(b, 1)?, word(b, 3)?, word(b, 5)?, word(b, 7)?];
    // the sample and ornament tables may hold addresses: the first sample is right after
    // the header (and the name, if there is one)
    let first = if b[9..].starts_with(ST3_ID) { 64 } else { 9 };
    let base = word(b, samples_at + 1)?.checked_sub(first)?;
    let count = usize::from(*b.get(positions_at)?);
    if count == 0 {
        return None;
    }
    let mut positions = Vec::with_capacity(count);
    let mut patterns: Vec<Vec<rows::Row>> = Vec::new();
    for i in 0..count {
        let at = positions_at + 1 + 2 * i;
        let pattern = usize::from(*b.get(at + 1)?) / 6;
        while patterns.len() <= pattern {
            let entry = patterns_at + 6 * patterns.len();
            let starts = [word(b, entry)?, word(b, entry + 2)?, word(b, entry + 4)?];
            patterns.push(rows::read_pattern(
                starts,
                |p| event(b, p),
                |p| b.get(p).is_none_or(|&x| x == 0xFF),
            )?);
        }
        positions.push(Position {
            pattern,
            transposition: b.get(at)?.cast_signed(),
        });
    }
    let mut samples = vec![Sample::default(); 16];
    for (e, sample) in samples
        .iter_mut()
        .enumerate()
        .take(usize::from(*b.get(samples_at)?))
    {
        let at = word(b, samples_at + 1 + 2 * e)?.checked_sub(base)?;
        let raw = b.get(at..at + ST3_SAMPLE_SIZE)?;
        let mut lines = [Line::default(); 32];
        for (k, line) in lines.iter_mut().enumerate() {
            let l = &raw[2 + 4 * k..6 + 4 * k];
            *line = Line {
                level: l[2] & 15,
                noise: l[3] & 31,
                noise_off: l[2] & 0x80 != 0,
                tone_off: l[2] & 0x10 != 0,
                effect: i32::from(i16::from_le_bytes([l[0], l[1]])),
            };
        }
        let (start, end) = (usize::from(raw[0]).min(31), usize::from(raw[1]).min(31));
        // as Sound Tracker's (repeat, length): no loop from line 0
        *sample = Sample {
            lines,
            loops: start != 0,
            looping: start,
            loop_end: (end + 1).max(start),
        };
    }
    let mut ornaments = vec![[0i8; 32]; 16];
    for (e, ornament) in ornaments
        .iter_mut()
        .enumerate()
        .take(usize::from(*b.get(ornaments_at)?))
    {
        let at = word(b, ornaments_at + 1 + 2 * e)?.checked_sub(base)?;
        for (k, o) in b.get(at..at + 32)?.iter().enumerate() {
            ornament[k] = o.cast_signed();
        }
    }
    let song = Song {
        tempo: b[0],
        positions,
        loop_position: 0,
        patterns,
    };
    let mut synth = StcSynth {
        samples,
        ornaments,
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

    /// A small Sound Tracker 3 module: tempo 3, one position, one pattern whose channels
    /// play a note each on sample 0 with ornament 0, then end.
    fn st3() -> Vec<u8> {
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            b[at] = (v & 0xFF) as u8;
            b[at + 1] = (v >> 8) as u8;
        };
        let mut b = vec![0u8; 9];
        b[0] = 3;
        // sample 0: no loop, a line of level 15, then 12, then silence
        let sample = b.len();
        b.extend_from_slice(&[0; ST3_SAMPLE_SIZE]);
        b[sample + 2 + 2] = 0x0F;
        b[sample + 6 + 2] = 0x0C;
        let ornament = b.len();
        b.extend_from_slice(&[0; 32]);
        // streams: sample 0, ornament 0, skip 1, note; then the end
        let streams = b.len();
        for _ in 0..3 {
            b.extend_from_slice(&[0x60, 0x70, 0xA2, 0x20, 0xFF]);
        }
        let patterns = b.len();
        b.extend_from_slice(&[0; 6]);
        for c in 0..3 {
            put(&mut b, patterns + 2 * c, streams + 5 * c);
        }
        let positions = b.len();
        b.extend_from_slice(&[1, 0, 0]);
        let samples = b.len();
        b.extend_from_slice(&[1, 0, 0]);
        put(&mut b, samples + 1, sample);
        let ornaments = b.len();
        b.extend_from_slice(&[1, 0, 0]);
        put(&mut b, ornaments + 1, ornament);
        put(&mut b, 1, positions);
        put(&mut b, 3, samples);
        put(&mut b, 5, ornaments);
        put(&mut b, 7, patterns);
        b
    }

    #[test]
    fn st3_plays() {
        let mut p = parse_st3(&st3()).expect("a module");
        assert_eq!(
            p.frames(),
            5 * 3,
            "a pattern has at least five rows, of three frames"
        );
        p.tick();
        let regs = Tune::regs(&p);
        assert_eq!(regs[8], 15, "the first line's level");
        assert_eq!(regs[7] & 7, 0, "tones on");
        assert_eq!(u16::from(regs[0]) | u16::from(regs[1]) << 8, NOTES[0x20]);
        p.tick();
        assert_eq!(Tune::regs(&p)[8], 12);
    }

    /// A small Sound Tracker 1.x module: one position of a 32-row pattern, a note on
    /// sample 1 (levels 15, 12, then 0) in channel A at row 0.
    fn st1() -> Vec<u8> {
        let mut b = vec![0u8; ST1_PATTERNS + ST1_PATTERN];
        b[0] = 15;
        b[1] = 12;
        b[ST1_POSITIONS] = 1;
        b[ST1_TEMPO] = 3;
        b[ST1_TEMPO + 1] = 32;
        // C of octave 1: halftone 6 (C) in bits 3..6, the octave below
        b[ST1_PATTERNS] = (6 << 3) | 1;
        b[ST1_PATTERNS + 1] = 0x10;
        b
    }

    #[test]
    fn st1_plays() {
        let mut p = parse_st1(&st1()).expect("a module");
        assert_eq!(p.frames(), 32 * 3);
        p.tick();
        let regs = Tune::regs(&p);
        assert_eq!(regs[8], 15);
        assert_eq!(u16::from(regs[0]) | u16::from(regs[1]) << 8, NOTES[12]);
        p.tick();
        assert_eq!(Tune::regs(&p)[8], 12);
        let mut bad = st1();
        bad[ST1_TEMPO + 1] = 70;
        assert!(parse_st1(&bad).is_none(), "more rows than a pattern holds");
    }

    #[test]
    fn st1_hostile_bytes_do_not_panic() {
        let good = st1();
        let mut cases: Vec<Vec<u8>> = [0, 100, ST1_PATTERNS, good.len() - 1]
            .iter()
            .map(|&n| good[..n].to_vec())
            .collect();
        for i in (0..good.len()).step_by(7) {
            for v in [0x00, 0x0F, 0x1F, 0x20, 0x41, 0x80, 0xFF] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        for b in cases {
            if let Some(mut p) = parse_st1(&b) {
                for _ in 0..p.frames().min(300) + 10 {
                    p.tick();
                }
            }
        }
    }

    #[test]
    fn st3_title_is_read() {
        let mut b = st3();
        b.splice(9..9, b"KSA SOFTWARE COMPILATION OF SONG  ".iter().copied());
        assert_eq!(st3_title(&b).as_deref(), Some("SONG"));
        assert_eq!(st3_title(&st3()), None);
    }

    /// Hostile bytes: every truncation and single-byte change of a module loads or is
    /// refused, and plays a while, without a panic.
    #[test]
    fn st3_hostile_bytes_do_not_panic() {
        let good = st3();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [0x00, 0x01, 0x1F, 0x20, 0x5F, 0x80, 0x8E, 0xFE, 0xFF] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        cases.push(vec![0xFF; 300]);
        cases.push(vec![0x00; 300]);
        for b in cases {
            if let Some(mut p) = parse_st3(&b) {
                let n = p.frames().min(500);
                for _ in 0..n + 10 {
                    p.tick();
                }
            }
        }
    }
}
