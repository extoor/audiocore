//! Pro Tracker 2 (ZX Spectrum, AY-3-8910) modules: the cells of its pattern streams and
//! the sound of a frame, on the row machinery of `rows`. Written from the format's
//! description (header, samples of 3-byte lines with a vibrato, ornaments, the command
//! bytes) and how players sound it: a volume scaled into the sample's level, glides
//! (also to a note), a noise offset, the envelope.

use crate::rows::{self, Cell, Command, Player, Position, Song, Synth};

/// Pro Tracker 2's note table (the same as Pro Tracker 3's table 1).
const NOTES: [u16; 96] = [
    0xEF8, 0xE10, 0xD60, 0xC80, 0xBD8, 0xB28, 0xA88, 0x9F0, 0x960, 0x8E0, 0x858, 0x7E0, //
    0x77C, 0x708, 0x6B0, 0x640, 0x5EC, 0x594, 0x544, 0x4F8, 0x4B0, 0x470, 0x42C, 0x3FD, //
    0x3BE, 0x384, 0x358, 0x320, 0x2F6, 0x2CA, 0x2A2, 0x27C, 0x258, 0x238, 0x216, 0x1F8, //
    0x1DF, 0x1C2, 0x1AC, 0x190, 0x17B, 0x165, 0x151, 0x13E, 0x12C, 0x11C, 0x10A, 0x0FC, //
    0x0EF, 0x0E1, 0x0D6, 0x0C8, 0x0BD, 0x0B2, 0x0A8, 0x09F, 0x096, 0x08E, 0x085, 0x07E, //
    0x077, 0x070, 0x06B, 0x064, 0x05E, 0x059, 0x054, 0x04F, 0x04B, 0x047, 0x042, 0x03F, //
    0x03B, 0x038, 0x035, 0x032, 0x02F, 0x02C, 0x02A, 0x027, 0x025, 0x023, 0x021, 0x01F, //
    0x01D, 0x01C, 0x01A, 0x019, 0x017, 0x016, 0x015, 0x013, 0x012, 0x011, 0x010, 0x00F,
];

// Header: tempo, length, loop, 32 sample offsets, 16 ornament offsets, the patterns'
// offset, a 30-byte name, then the positions up to 0xFF.
const SAMPLES_AT: usize = 3;
const ORNAMENTS_AT: usize = 67;
const PATTERNS_AT: usize = 99;
const NAME_AT: usize = 101;
const POSITIONS_AT: usize = 131;

/// A sample line: level, the noise and its mask, the tone mask, the vibrato.
#[derive(Debug, Clone, Copy, Default)]
struct Line {
    level: u8,
    noise: u8,
    noise_off: bool,
    tone_off: bool,
    vibrato: i32,
}

#[derive(Debug, Clone, Default)]
struct Sample {
    lines: Vec<Line>,
    looping: usize,
}

#[derive(Debug, Clone, Default)]
struct Ornament {
    lines: Vec<i8>,
    looping: usize,
}

#[derive(Debug, Clone, Default)]
struct Channel {
    enabled: bool,
    envelope: bool,
    note: u8,
    /// The note the tone is built from: during a glide to a note, the one it started on.
    base_note: u8,
    sample: usize,
    in_sample: usize,
    ornament: usize,
    in_ornament: usize,
    volume: u8,
    noise_add: i32,
    sliding: i32,
    glide: i32,
    target: Option<u8>,
}

/// The sound of Pro Tracker 2.
#[derive(Debug, Clone)]
pub struct Pt2Synth {
    samples: Vec<Sample>,
    ornaments: Vec<Ornament>,
    channels: [Channel; 3],
}

impl Pt2Synth {
    fn fresh_channel() -> Channel {
        Channel {
            sample: 1,
            volume: 15,
            ..Channel::default()
        }
    }
}

/// The level of a sample line at a channel volume.
fn level(volume: u8, level: u8) -> u8 {
    let v = u32::from(volume);
    let l = ((v * 17 + u32::from(volume > 7)) * u32::from(level)) / 256;
    u8::try_from(l.min(15)).unwrap_or(15)
}

impl Synth for Pt2Synth {
    fn reset(&mut self) {
        self.channels = [
            Self::fresh_channel(),
            Self::fresh_channel(),
            Self::fresh_channel(),
        ];
    }

    fn cell(&mut self, c: usize, cell: &Cell, regs: &mut [u8; 14]) {
        let ch = &mut self.channels[c];
        if let Some(on) = cell.enabled {
            ch.enabled = on;
            if !on {
                ch.sliding = 0;
                ch.glide = 0;
                ch.target = None;
            }
            ch.in_sample = 0;
            ch.in_ornament = 0;
        }
        if let Some(n) = cell.note {
            // a glide to a note keeps the old note sounding until it gets there
            let to_note = cell
                .commands
                .iter()
                .any(|c| matches!(c, Command::GlideToNote(_)));
            if !to_note {
                ch.base_note = n;
            }
            ch.note = n;
            ch.sliding = 0;
            ch.glide = 0;
            ch.target = None;
        }
        if let Some(s) = cell.sample {
            ch.sample = usize::from(s);
            ch.in_sample = 0;
        }
        if let Some(o) = cell.ornament {
            ch.ornament = usize::from(o);
            ch.in_ornament = 0;
        }
        if let Some(v) = cell.volume {
            ch.volume = v;
        }
        for cmd in &cell.commands {
            match *cmd {
                Command::Envelope(shape, period) => {
                    regs[13] = shape;
                    regs[11] = (period & 0xFF) as u8;
                    regs[12] = (period >> 8) as u8;
                    ch.envelope = true;
                }
                Command::EnvelopeOff => ch.envelope = false,
                Command::NoiseAdd(v) => ch.noise_add = i32::from(v),
                Command::GlideToNote(step) => {
                    ch.sliding = 0;
                    ch.glide = i32::from(step);
                    ch.target = Some(ch.note);
                }
                Command::Glide(step) => {
                    ch.glide = i32::from(step);
                    ch.target = None;
                }
                Command::GlideOff => ch.glide = 0,
                Command::Tempo(_) => {}
            }
        }
    }

    fn frame(&mut self, _transposition: i8, regs: &mut [u8; 14]) {
        let mut mixer = 0u8;
        for c in 0..3 {
            let Self {
                samples,
                ornaments,
                channels,
            } = self;
            let ch = &mut channels[c];
            if !ch.enabled {
                regs[8 + c] = 0;
                continue;
            }
            let empty_s = Sample::default();
            let empty_o = Ornament::default();
            let s = samples.get(ch.sample).unwrap_or(&empty_s);
            let o = ornaments.get(ch.ornament).unwrap_or(&empty_o);
            let line = s.lines.get(ch.in_sample).copied().unwrap_or_default();
            let offset = o.lines.get(ch.in_ornament).copied().unwrap_or(0);
            let note = i32::from(ch.base_note) + i32::from(offset);
            rows::set_tone(regs, c, rows::tone(&NOTES, note, ch.sliding + line.vibrato));
            if line.tone_off {
                mixer |= 1 << c;
            }
            regs[8 + c] = level(ch.volume, line.level) | if ch.envelope { 0x10 } else { 0 };
            if line.noise_off {
                mixer |= 8 << c;
            } else {
                #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)] // masked
                {
                    regs[6] = ((i32::from(line.noise) + ch.noise_add) & 31) as u8;
                }
            }
            // a glide to a note stops on it
            if let Some(target) = ch.target {
                let span = i32::from(NOTES[usize::from(target.min(95))])
                    - i32::from(NOTES[usize::from(ch.base_note.min(95))]);
                let left = span - (ch.sliding + ch.glide);
                if (ch.glide > 0 && left <= 0) || (ch.glide < 0 && left >= 0) {
                    ch.note = target;
                    ch.base_note = target;
                    ch.target = None;
                    ch.sliding = 0;
                    ch.glide = 0;
                }
            }
            ch.sliding += ch.glide;
            ch.in_sample += 1;
            if ch.in_sample >= s.lines.len() {
                ch.in_sample = s.looping;
            }
            ch.in_ornament += 1;
            if ch.in_ornament >= o.lines.len() {
                ch.in_ornament = o.looping;
            }
        }
        regs[7] = mixer;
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
    // an event is a handful of bytes; this many means junk
    for _ in 0..64 {
        let cmd = *b.get(at)?;
        at += 1;
        match cmd {
            0x00 => {}
            0xE1..=0xFF => cell.sample = Some(cmd - 0xE0),
            0xE0 => {
                cell.enabled = Some(false);
                return Some((cell, at, skip));
            }
            0x80..=0xDF => {
                cell.enabled = Some(true);
                cell.note = Some(cmd - 0x80);
                return Some((cell, at, skip));
            }
            0x7F => cell.commands.push(Command::EnvelopeOff),
            0x71..=0x7E => {
                let period = u16::try_from(word(b, at)?).ok()?;
                at += 2;
                cell.commands.push(Command::Envelope(cmd - 0x70, period));
            }
            0x70 => return Some((cell, at, skip)),
            0x60..=0x6F => cell.ornament = Some(cmd - 0x60),
            0x20..=0x5F => skip = Some(cmd - 0x20),
            0x10..=0x1F => cell.volume = Some(cmd - 0x10),
            0x0F => {
                cell.commands.push(Command::Tempo(*b.get(at)?));
                at += 1;
            }
            0x0E => {
                cell.commands.push(Command::Glide(b.get(at)?.cast_signed()));
                at += 1;
            }
            0x0D => {
                // a step and a limit (unused)
                cell.commands
                    .push(Command::GlideToNote(b.get(at)?.cast_signed()));
                at += 3;
            }
            0x0C => cell.commands.push(Command::GlideOff),
            0x01..=0x0B => {
                cell.commands
                    .push(Command::NoiseAdd(b.get(at)?.cast_signed()));
                at += 1;
            }
        }
    }
    None
}

/// A Pro Tracker 2 module, ready to play; `None` if the bytes are not one.
pub fn parse(b: &[u8]) -> Option<Player<Pt2Synth>> {
    if b.len() < POSITIONS_AT + 2 || b.len() > 0x10000 {
        return None;
    }
    let end = b[POSITIONS_AT..]
        .iter()
        .take(256)
        .position(|&p| p == 0xFF)?;
    if end == 0 {
        return None;
    }
    let order: Vec<u8> = b[POSITIONS_AT..POSITIONS_AT + end].to_vec();
    let patterns_at = word(b, PATTERNS_AT)?;
    let count = usize::from(*order.iter().max()?) + 1;
    if count > 32 {
        return None;
    }
    let mut patterns = Vec::with_capacity(count);
    for p in 0..count {
        let base = patterns_at + p * 6;
        let starts = [word(b, base)?, word(b, base + 2)?, word(b, base + 4)?];
        if starts.iter().any(|&s| s == 0 || s >= b.len()) {
            // a pattern the song doesn't use may be junk
            if order.contains(&u8::try_from(p).ok()?) {
                return None;
            }
            patterns.push(vec![Default::default(); 64]);
            continue;
        }
        let rows = rows::read_pattern(
            starts,
            |at| event(b, at),
            |at| b.get(at).is_none_or(|&x| x == 0),
        )?;
        patterns.push(rows);
    }
    let mut samples = Vec::with_capacity(32);
    for i in 0..32 {
        let at = word(b, SAMPLES_AT + 2 * i)?;
        let s = (|| {
            let size = usize::from(*b.get(at)?);
            let looping = usize::from(*b.get(at + 1)?);
            let lines = (0..size)
                .map(|k| {
                    let l = at + 2 + (k * 3) % 256;
                    let (n, lh, lo) = (*b.get(l)?, *b.get(l + 1)?, *b.get(l + 2)?);
                    let v = (i32::from(lh & 0x0F) << 8) | i32::from(lo);
                    Some(Line {
                        level: lh >> 4,
                        noise: n >> 3,
                        noise_off: n & 1 != 0,
                        tone_off: n & 2 != 0,
                        vibrato: if n & 4 != 0 { v } else { -v },
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Sample {
                looping: looping.min(lines.len()),
                lines,
            })
        })();
        samples.push(if at == 0 {
            Sample::default()
        } else {
            s.unwrap_or_default()
        });
    }
    let mut ornaments = Vec::with_capacity(16);
    for i in 0..16 {
        let at = word(b, ORNAMENTS_AT + 2 * i)?;
        let o = (|| {
            let size = usize::from(*b.get(at)?);
            let looping = usize::from(*b.get(at + 1)?);
            let lines = (0..size)
                .map(|k| b.get(at + 2 + k).map(|x| x.cast_signed()))
                .collect::<Option<Vec<_>>>()?;
            Some(Ornament {
                looping: looping.min(lines.len()),
                lines,
            })
        })();
        ornaments.push(if at == 0 {
            Ornament::default()
        } else {
            o.unwrap_or_default()
        });
    }
    let song = Song {
        tempo: b[0],
        positions: order
            .iter()
            .map(|&p| Position {
                pattern: usize::from(p),
                transposition: 0,
            })
            .collect(),
        loop_position: usize::from(b[2]).min(end - 1),
        patterns,
    };
    let mut synth = Pt2Synth {
        samples,
        ornaments,
        channels: Default::default(),
    };
    synth.reset();
    Some(Player::new(song, synth))
}

/// The module's name (30 bytes at 101), spaces trimmed.
pub fn title(b: &[u8]) -> String {
    b.get(NAME_AT..NAME_AT + 30)
        .map(|n| {
            n.iter()
                .map(|&c| {
                    if (0x20..0x7F).contains(&c) {
                        char::from(c)
                    } else {
                        ' '
                    }
                })
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .unwrap_or_default()
}
