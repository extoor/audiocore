//! ASC Sound Master (ZX Spectrum, AY-3-8910), compiled modules (`.asc`, version 1.x).
//! Written after Sergey Bulba's ASC player in his AY emulator (Ay_Emul,
//! <https://bulba.untergrund.net/>; its sources may be used freely with a reference to
//! the author), checked against reference register dumps frame by frame.
//!
//! A module is a header (tempo, loop position, the offsets of the pattern, sample and
//! ornament tables, the count of positions and the positions; a KSA compilation adds
//! "ASM COMPILATION OF", the name and " BY " the author), then the tables, each offset
//! from its table's start. A pattern is three channel streams of cells read as the song
//! plays: a note ends a cell, before it come commands (rows to skip, sample, ornament,
//! volume, envelope, noise, slides, tempo); 0xFF in channel A's stream ends the pattern.
//! A sample is lines of three bytes (loop and end flags with a noise or envelope offset;
//! a tone offset; level, masks and level slides), an ornament lines of two (loop flags with
//! a noise offset; a note offset); a sample's level and its volume's are multiplied.

/// Tone periods of the 86 notes.
const NOTES: [u16; 0x56] = [
    0xEDC, 0xE07, 0xD3E, 0xC80, 0xBCC, 0xB22, 0xA82, 0x9EC, 0x95C, 0x8D6, 0x858, 0x7E0, //
    0x76E, 0x704, 0x69F, 0x640, 0x5E6, 0x591, 0x541, 0x4F6, 0x4AE, 0x46B, 0x42C, 0x3F0, //
    0x3B7, 0x382, 0x34F, 0x320, 0x2F3, 0x2C8, 0x2A1, 0x27B, 0x257, 0x236, 0x216, 0x1F8, //
    0x1DC, 0x1C1, 0x1A8, 0x190, 0x179, 0x164, 0x150, 0x13D, 0x12C, 0x11B, 0x10B, 0x0FC, //
    0x0EE, 0x0E0, 0x0D4, 0x0C8, 0x0BD, 0x0B2, 0x0A8, 0x09F, 0x096, 0x08D, 0x085, 0x07E, //
    0x077, 0x070, 0x06A, 0x064, 0x05E, 0x059, 0x054, 0x050, 0x04B, 0x047, 0x043, 0x03F, //
    0x03C, 0x038, 0x035, 0x032, 0x02F, 0x02D, 0x02A, 0x028, 0x026, 0x024, 0x022, 0x020, //
    0x01E, 0x01C,
];

const MAX_FRAMES: u64 = 50 * 3 * 3600;

/// The KSA compilation's mark after the positions.
const ID: &[u8] = b"ASM COMPILATION OF ";

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    /// Offsets in the module: the sample set, its line playing, its loop line; the same
    /// for the ornament; the pattern stream.
    initial_sample: usize,
    sample_at: usize,
    sample_loop: usize,
    initial_ornament: usize,
    ornament_at: usize,
    ornament_loop: usize,
    stream: usize,
    tone: u16,
    deviation: u16,
    note: u8,
    add_note: u8,
    rows_to_skip: u8,
    initial_noise: u8,
    noise: u8,
    volume: u8,
    slide_count: u8,
    amplitude: u8,
    level_delay: u8,
    level_delay_count: u8,
    slide: i16,
    slide_step: i16,
    skip: i8,
    add_level: i8,
    envelope: bool,
    sound: bool,
    finished: bool,
    break_loop: bool,
    struck: bool,
}

/// An ASC Sound Master module playing.
#[derive(Debug, Clone)]
pub struct Song {
    bytes: Vec<u8>,
    patterns: usize,
    samples: usize,
    ornaments: usize,
    count: usize,
    loop_position: usize,
    channels: [Channel; 3],
    delay: u8,
    delay_count: u8,
    position: usize,
    row: usize,
    /// The registers (13 = 0xFF: the envelope shape not set this frame).
    pub regs: [u8; 14],
    /// One pass played.
    pub looped: bool,
    /// The position and row that started this frame, if one did.
    pub started: Option<(usize, usize)>,
    /// The row read this frame, for the pattern view.
    view: crate::aypattern::Row,
}

impl Song {
    /// Reads one ASC Sound Master module; `None` if it is not one.
    /// An ASC Sound Master 0.x module (`.as0`): the header of 1.x but without the loop
    /// position (the song loops to its start).
    pub fn parse_v0(b: &[u8]) -> Option<Self> {
        Self::parse(&v0_as_v1(b)?)
    }

    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 10 || b.len() > 0x10000 {
            return None;
        }
        let word = |at: usize| -> Option<usize> {
            Some(usize::from(u16::from_le_bytes([
                *b.get(at)?,
                *b.get(at + 1)?,
            ])))
        };
        let count = usize::from(b[8]);
        let (patterns, samples, ornaments) = (word(2)?, word(4)?, word(6)?);
        if count == 0 || patterns < 9 + count {
            return None;
        }
        // every position's pattern streams lie in the module, as do the tables
        word(samples + 62)?;
        word(ornaments + 62)?;
        for &p in b.get(9..9 + count)? {
            let at = patterns + 6 * usize::from(p);
            for k in 0..3 {
                if patterns + word(at + 2 * k)? >= b.len() {
                    return None;
                }
            }
        }
        let mut song = Self {
            bytes: b.to_vec(),
            patterns,
            samples,
            ornaments,
            count,
            loop_position: usize::from(b[1]),
            channels: [Channel::default(); 3],
            delay: b[0],
            delay_count: 1,
            position: 0,
            row: 0,
            regs: [0; 14],
            looped: false,
            started: None,
            view: crate::aypattern::Row::default(),
        };
        song.restart();
        Some(song)
    }

    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }

    fn word(&self, at: usize) -> usize {
        usize::from(u16::from_le_bytes([self.byte(at), self.byte(at + 1)]))
    }

    /// The streams of position `p`'s pattern.
    fn start_position(&mut self, p: usize) {
        let at = self.patterns + 6 * usize::from(self.byte(9 + p));
        for k in 0..3 {
            self.channels[k].stream = self.patterns + self.word(at + 2 * k);
        }
    }

    pub fn restart(&mut self) {
        self.channels = [Channel::default(); 3];
        self.delay = self.byte(0);
        self.delay_count = 1;
        self.position = 0;
        self.row = usize::MAX;
        self.looped = false;
        self.started = None;
        self.regs = [0; 14];
        self.regs[7] = 0x3F;
        self.regs[13] = 0xFF;
        self.start_position(0);
    }

    /// One frame.
    pub fn tick(&mut self) {
        self.regs[13] = 0xFF;
        self.started = None;
        for ch in &mut self.channels {
            ch.struck = false;
        }
        self.delay_count = self.delay_count.wrapping_sub(1);
        if self.delay_count == 0 {
            self.view = crate::aypattern::Row::default();
            self.row = self.row.wrapping_add(1);
            for k in 0..3 {
                let ch = &mut self.channels[k];
                ch.skip = ch.skip.wrapping_sub(1);
                if ch.skip >= 0 {
                    continue;
                }
                if k == 0 && self.byte(self.channels[0].stream) == 0xFF {
                    self.position += 1;
                    if self.position >= self.count {
                        self.position = self.loop_position;
                        self.looped = true;
                    }
                    self.row = 0;
                    self.start_position(self.position);
                    for ch in &mut self.channels {
                        ch.initial_noise = 0;
                    }
                }
                self.read_row(k);
            }
            self.started = Some((self.position, self.row));
            self.delay_count = self.delay;
        }
        let mut mixer = 0u8;
        for k in 0..3 {
            self.sound(k, &mut mixer);
            mixer >>= 1;
        }
        self.regs[7] = mixer & 0x3F;
        for k in 0..3 {
            let ch = &self.channels[k];
            self.regs[2 * k] = (ch.tone & 0xFF) as u8;
            self.regs[2 * k + 1] = (ch.tone >> 8) as u8;
            self.regs[8 + k] = ch.amplitude;
        }
    }

    /// The commands and the note of channel `k`'s next cell.
    fn read_row(&mut self, k: usize) {
        use crate::aypattern::{ENV_OFF, OFF};
        let mut keep_sample = false;
        let mut keep_ornament = false;
        let mut at = self.channels[k].stream;
        {
            let ch = &mut self.channels[k];
            ch.slide_count = 0;
            ch.level_delay_count = 0;
        }
        for _ in 0..1024 {
            let a = self.byte(at);
            // the byte after it (a parameter) and the sample or ornament it sets
            let p = self.byte(at + 1);
            let table = match a {
                0xA0..=0xBF => self.samples + self.word(self.samples + 2 * usize::from(a - 0xA0)),
                0xC0..=0xDF => {
                    self.ornaments + self.word(self.ornaments + 2 * usize::from(a - 0xC0))
                }
                _ => 0,
            };
            let cell = &mut self.view.cells[k];
            let ch = &mut self.channels[k];
            match a {
                0..=0x55 => {
                    ch.note = a;
                    ch.struck = true;
                    cell.note = a + 1;
                    at += 1;
                    ch.noise = ch.initial_noise;
                    if (ch.slide_count as i8) <= 0 {
                        ch.slide = 0;
                    }
                    if !keep_sample {
                        ch.add_level = 0;
                        ch.deviation = 0;
                        ch.sample_at = ch.initial_sample;
                        ch.sound = true;
                        ch.finished = false;
                        ch.break_loop = false;
                    }
                    if !keep_ornament {
                        ch.ornament_at = ch.initial_ornament;
                        ch.add_note = 0;
                    }
                    if ch.envelope {
                        self.regs[11] = p;
                        self.view.env = Some(u16::from(self.regs[11]));
                        at += 1;
                    }
                    break;
                }
                0x56..=0x5D => {
                    at += 1;
                    break;
                }
                0x5E => {
                    ch.break_loop = true;
                    at += 1;
                    break;
                }
                0x5F => {
                    ch.sound = false;
                    cell.note = OFF;
                    at += 1;
                    break;
                }
                0x60..=0x9F => ch.rows_to_skip = a - 0x60,
                0xA0..=0xBF => {
                    ch.initial_sample = table;
                    cell.sample = a - 0xA0 + 1;
                }
                0xC0..=0xDF => {
                    ch.initial_ornament = table;
                    cell.ornament = a - 0xC0 + 1;
                }
                0xE0 => {
                    ch.volume = 15;
                    ch.envelope = true;
                }
                0xE1..=0xEF => {
                    ch.volume = a - 0xE0;
                    ch.envelope = false;
                    cell.volume = a - 0xE0;
                    cell.envelope = ENV_OFF;
                }
                0xF0 => {
                    at += 1;
                    ch.initial_noise = p;
                    self.view.noise = Some(p);
                }
                0xF1 => keep_sample = true,
                0xF2 => keep_ornament = true,
                0xF3 => {
                    keep_sample = true;
                    keep_ornament = true;
                }
                0xF4 => {
                    at += 1;
                    self.delay = p;
                    (cell.fx, cell.param) = (0xB, p);
                }
                0xF5 | 0xF6 => {
                    at += 1;
                    let step = i16::from(p as i8) * 16;
                    ch.slide_step = if a == 0xF5 { -step } else { step };
                    ch.slide_count = 255;
                    (cell.fx, cell.param) = (a - 0xF5 + 1, p);
                }
                0xF7 | 0xF9 => {
                    at += 1;
                    if a == 0xF7 {
                        keep_sample = true;
                    }
                    self.glide(k, at, a == 0xF7);
                    self.view.cells[k].fx = 3;
                    self.view.cells[k].param = p;
                }
                0xF8 | 0xFA | 0xFC | 0xFE => {
                    self.regs[13] = a & 15;
                    cell.envelope = a & 15;
                }
                0xFB => {
                    at += 1;
                    let v = p;
                    // bits 7..3: the delay; with bit 5, the level goes down, not up
                    ch.level_delay = if v & 32 == 0 {
                        v << 3
                    } else {
                        ((v << 3) ^ 0xF8).wrapping_add(9)
                    };
                    ch.level_delay_count = ch.level_delay;
                }
                _ => {}
            }
            at += 1;
        }
        let ch = &mut self.channels[k];
        ch.stream = at;
        ch.skip = ch.rows_to_skip as i8;
    }

    /// A glide to the note after the command's parameter (the frames it takes), from the
    /// current note (and, with `keep`, its glide so far).
    fn glide(&mut self, k: usize, at: usize, keep: bool) {
        let frames = i32::from(self.byte(at) as i8);
        let target = self.byte(at + 1);
        let ch = &mut self.channels[k];
        let now = i32::from(ch.slide) / 16;
        let note = NOTES[usize::from(ch.note).min(NOTES.len() - 1)];
        let delta = if target < 0x56 {
            i32::from(note) + if keep { now } else { 0 } - i32::from(NOTES[usize::from(target)])
        } else {
            now
        };
        let delta = i32::from((delta << 4) as i16);
        if frames == 0 {
            ch.slide_step = 0;
            ch.slide = delta as i16;
        } else {
            ch.slide_step = (-delta / frames) as i16;
            ch.slide = (delta - delta % frames) as i16;
        }
        ch.slide_count = frames as u8;
    }

    /// Channel `k`'s sound this frame: its sample, ornament and glide; its mixer bits
    /// into the top of `mixer`.
    fn sound(&mut self, k: usize, mixer: &mut u8) {
        let mut ch = self.channels[k];
        if ch.finished || !ch.sound {
            ch.amplitude = 0;
            self.channels[k] = ch;
            return;
        }
        if ch.level_delay_count != 0 {
            if ch.level_delay_count >= 16 {
                ch.level_delay_count -= 8;
                if ch.add_level < -15 {
                    ch.add_level += 1;
                } else if ch.add_level > 15 {
                    ch.add_level -= 1;
                }
            } else {
                if ch.level_delay_count & 1 != 0 {
                    if ch.add_level > -15 {
                        ch.add_level -= 1;
                    }
                } else if ch.add_level < 15 {
                    ch.add_level += 1;
                }
                ch.level_delay_count = ch.level_delay;
            }
        }
        let (s0, s1, s2) = (
            self.byte(ch.sample_at),
            self.byte(ch.sample_at + 1),
            self.byte(ch.sample_at + 2),
        );
        if s0 & 0x80 != 0 {
            ch.sample_loop = ch.sample_at;
        }
        if s0 & 0x60 == 0x20 {
            ch.finished = true;
        }
        ch.deviation = ch.deviation.wrapping_add(s1 as i8 as u16);
        *mixer |= (s2 & 9) << 3;
        let envelope = s2 & 6 == 2;
        if s2 & 6 == 4 && ch.add_level > -15 {
            ch.add_level -= 1;
        }
        if s2 & 6 == 6 && ch.add_level < 15 {
            ch.add_level += 1;
        }
        let level = (ch.add_level as u8).wrapping_add(s2 >> 4) as i8;
        let level = level.clamp(0, 15) as u8;
        ch.amplitude = ((u16::from(level) * (u16::from(ch.volume) + 1)) >> 4) as u8;
        // the line's 5-bit signed offset: of the envelope's period or of the noise
        let offset = ((s0 << 3) as i8 / 8) as u8;
        if envelope && *mixer & 64 != 0 {
            self.regs[11] = self.regs[11].wrapping_add(offset);
        } else {
            ch.noise = ch.noise.wrapping_add(offset);
        }
        ch.sample_at += 3;
        if s0 & 0x40 != 0 {
            if !ch.break_loop {
                ch.sample_at = ch.sample_loop;
            } else if s0 & 0x20 != 0 {
                ch.finished = true;
            }
        }
        let (o0, o1) = (self.byte(ch.ornament_at), self.byte(ch.ornament_at + 1));
        if o0 & 0x80 != 0 {
            ch.ornament_loop = ch.ornament_at;
        }
        ch.add_note = ch.add_note.wrapping_add(o1);
        ch.noise = ch
            .noise
            .wrapping_add(if o0 & 0x10 != 0 { 0xF0 | o0 } else { o0 });
        ch.ornament_at += 2;
        if o0 & 0x40 != 0 {
            ch.ornament_at = ch.ornament_loop;
        }
        if *mixer & 64 == 0 {
            self.regs[6] = (((ch.slide as u16) >> 8) as u8).wrapping_add(ch.noise) & 0x1F;
        }
        let note = (ch.note.wrapping_add(ch.add_note) as i8).clamp(0, 0x55) as usize;
        ch.tone = NOTES[note]
            .wrapping_add(ch.deviation)
            .wrapping_add((ch.slide / 16) as u16)
            & 0xFFF;
        if ch.slide_count != 0 {
            if (ch.slide_count as i8) > 0 {
                ch.slide_count -= 1;
            }
            ch.slide = ch.slide.wrapping_add(ch.slide_step);
        }
        if ch.envelope && envelope {
            ch.amplitude |= 0x10;
        }
        self.channels[k] = ch;
    }

    /// Whether channel `c` (A, B, C) started a note on the last frame.
    pub fn struck(&self, c: usize) -> bool {
        self.channels.get(c).is_some_and(|ch| ch.struck)
    }

    /// The rows of every position of one pass, for the pattern view: the cells as the
    /// song reads them.
    pub fn positions(&self) -> crate::aypattern::Positions {
        let mut s = self.clone();
        s.restart();
        let mut out: crate::aypattern::Positions = vec![Vec::new(); self.count];
        let mut n = 0u64;
        while n < MAX_FRAMES {
            s.tick();
            n += 1;
            if s.looped {
                break;
            }
            if let Some((p, _)) = s.started
                && let Some(rows) = out.get_mut(p)
                && rows.len() < 256
            {
                rows.push(s.view);
            }
        }
        out
    }

    /// Frames of one pass.
    pub fn frames(&self) -> u64 {
        let mut s = self.clone();
        s.restart();
        let mut n = 0u64;
        while !s.looped && n < MAX_FRAMES {
            s.tick();
            n += 1;
        }
        // the frame that came round is the next pass's first
        n.saturating_sub(1)
    }
}

/// The name and the author of a KSA compilation ("ASM COMPILATION OF <name> BY
/// <author>"), else empty.
pub fn title_author(b: &[u8]) -> (String, String) {
    let text = |r: std::ops::Range<usize>| -> String {
        b.get(r)
            .unwrap_or_default()
            .iter()
            .map(|&c| {
                if (0x20..0x7F).contains(&c) {
                    char::from(c)
                } else {
                    ' '
                }
            })
            .collect::<String>()
            .trim()
            .to_string()
    };
    let n = usize::from(b.get(8).copied().unwrap_or(0));
    if b.get(9 + n..9 + n + ID.len()) != Some(ID) {
        return (String::new(), String::new());
    }
    let at = 9 + n + ID.len();
    let author = if b.get(at + 20..at + 24) == Some(b" BY ") {
        text(at + 24..at + 44)
    } else {
        String::new()
    };
    (text(at..at + 20), author)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small module: one position of a 2-row pattern; channel A plays a note on sample
    /// 0 (lines of level 15, the second looping on itself) at volume 15, B and C rest.
    fn module() -> Vec<u8> {
        let mut b = vec![3, 0, 0, 0, 0, 0, 0, 0, 1, 0];
        let patterns = b.len();
        b.extend_from_slice(&[0; 6]);
        let samples = b.len();
        b.extend_from_slice(&[0; 64]);
        let ornaments = b.len();
        b.extend_from_slice(&[0; 64]);
        let sample = b.len();
        b.extend_from_slice(&[0x80, 0, 0xF8, 0x40, 0, 0xF8]); // loop here; back
        let ornament = b.len();
        b.extend_from_slice(&[0xC0, 0]); // one line, looping
        let a = b.len();
        b.extend_from_slice(&[0xEF, 0xA0, 0xC0, 0x20, 0x5F, 0xFF]);
        let rest = b.len();
        b.extend_from_slice(&[0x5F, 0x5F]);
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            b[at..at + 2].copy_from_slice(&u16::try_from(v).unwrap().to_le_bytes());
        };
        put(&mut b, 2, patterns);
        put(&mut b, 4, samples);
        put(&mut b, 6, ornaments);
        put(&mut b, patterns, a - patterns);
        put(&mut b, patterns + 2, rest - patterns);
        put(&mut b, patterns + 4, rest - patterns);
        for i in 0..32 {
            put(&mut b, samples + 2 * i, sample - samples);
            put(&mut b, ornaments + 2 * i, ornament - ornaments);
        }
        b
    }

    #[test]
    fn plays() {
        let s = Song::parse(&module()).expect("a module");
        assert_eq!(s.frames(), 6, "two rows of three frames");
        let mut s = s.clone();
        s.tick();
        assert_eq!(&s.regs[8..11], &[15, 0, 0]);
        assert_eq!(
            u16::from(s.regs[0]) | u16::from(s.regs[1]) << 8,
            NOTES[0x20]
        );
        assert_eq!(s.regs[7] & 9, 8, "tone on, noise off on A");
        assert!(s.struck(0));
        for _ in 0..3 {
            s.tick();
        }
        assert_eq!(s.regs[8], 0, "the rest");
        let p = s.positions();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].len(), 2);
        assert_eq!((p[0][0].cells[0].note, p[0][0].cells[0].sample), (0x21, 1));
    }

    #[test]
    fn title_and_author() {
        let mut b = vec![0u8; 9];
        b[8] = 1;
        b.push(0);
        b.extend_from_slice(b"ASM COMPILATION OF A SONG               BY SOMEONE             ");
        assert_eq!(title_author(&b), ("A SONG".into(), "SOMEONE".into()));
        assert_eq!(title_author(&module()), (String::new(), String::new()));
    }

    #[test]
    fn hostile_bytes_do_not_panic() {
        let good = module();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [
                0x00, 0x01, 0x55, 0x5F, 0x80, 0xBF, 0xE0, 0xF7, 0xF9, 0xFB, 0xFF,
            ] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        cases.push(vec![0xFF; 300]);
        cases.push(vec![0x00; 300]);
        for b in cases {
            if let Some(s) = Song::parse(&b) {
                let n = s.frames().min(500);
                let _ = s.positions();
                let mut s = s.clone();
                for _ in 0..n + 10 {
                    s.tick();
                }
            }
        }
    }
}

/// A 0.x module as 1.x has it: the loop position (0) after the tempo, every offset of the
/// header one byte on.
pub fn v0_as_v1(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 9 || b.len() >= 0xFFFF {
        return None;
    }
    let mut v = Vec::with_capacity(b.len() + 1);
    v.extend_from_slice(&[b[0], 0]);
    v.extend_from_slice(&b[1..]);
    for at in [2, 4, 6] {
        let o = u16::from_le_bytes([v[at], v[at + 1]]).checked_add(1)?;
        v[at..at + 2].copy_from_slice(&o.to_le_bytes());
    }
    Some(v)
}

#[cfg(test)]
mod v0_tests {
    use super::*;

    #[test]
    fn a_v0_header_reads_as_v1() {
        // tempo 3, patterns at 20, samples at 30, ornaments at 40, two positions
        let v0 = [3, 20, 0, 30, 0, 40, 0, 2, 0, 1, 0xAA];
        let v1 = v0_as_v1(&v0).unwrap();
        assert_eq!(v1, [3, 0, 21, 0, 31, 0, 41, 0, 2, 0, 1, 0xAA]);
        assert_eq!(v0_as_v1(&[3, 0xFF, 0xFF, 0, 0, 0, 0, 1, 0]), None);
        assert_eq!(v0_as_v1(&[3]), None);
    }
}
