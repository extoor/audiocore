//! SQ-Tracker (ZX Spectrum, AY-3-8910), compiled modules (`.sqt`), TurboSound too (two
//! modules with a `02TS` footer). Written from how its player works, checked against
//! reference register dumps frame by frame.
//!
//! A module holds absolute addresses: a header (size, then the addresses of the sample,
//! ornament and pattern tables, of the positions and of the loop position) and the tables
//! up to the first sample. A position is seven bytes: for channels C, B, A a pattern
//! number (its top bit lets the pattern's volume commands work) and a byte of
//! transposition and attenuation; then the speed. A pattern is its length in rows, then a
//! stream of cells read as the song plays: a cell can play the last one again, shift its
//! note, or repeat it on the rows it skips; samples (two loop bytes and 32 lines of three
//! bytes) and ornaments (two loop bytes and 32 offsets) run their 32 lines and then loop.

/// Tone periods of the 96 notes.
const NOTES: [u16; 96] = [
    0xD5D, 0xC9C, 0xBE7, 0xB3C, 0xA9B, 0xA02, 0x973, 0x8EB, 0x86B, 0x7F2, 0x780, 0x714, //
    0x6AE, 0x64E, 0x5F4, 0x59E, 0x54F, 0x501, 0x4B9, 0x475, 0x435, 0x3F9, 0x3C0, 0x38A, //
    0x357, 0x327, 0x2FA, 0x2CF, 0x2A7, 0x281, 0x25D, 0x23B, 0x21B, 0x1FC, 0x1E0, 0x1C5, //
    0x1AC, 0x194, 0x17D, 0x168, 0x153, 0x140, 0x12E, 0x11D, 0x10D, 0x0FE, 0x0F0, 0x0E2, //
    0x0D6, 0x0CA, 0x0BE, 0x0B4, 0x0AA, 0x0A0, 0x097, 0x08F, 0x087, 0x07F, 0x078, 0x071, //
    0x06B, 0x065, 0x05F, 0x05A, 0x055, 0x050, 0x04C, 0x047, 0x043, 0x040, 0x03C, 0x039, //
    0x035, 0x032, 0x030, 0x02D, 0x02A, 0x028, 0x026, 0x024, 0x022, 0x020, 0x01E, 0x01C, //
    0x01B, 0x019, 0x018, 0x016, 0x015, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E,
];

const MAX_FRAMES: u64 = 50 * 3 * 3600;

/// The channel's flags, as the player keeps them.
const ENVELOPE: u8 = 1;
const ORNAMENT: u8 = 2;
const GLIDE: u8 = 4;
const MUTED: u8 = 8;
/// The pattern's volume commands work (from the position's `ALLOW_VOLUME`).
const VOLUME: u8 = 0x10;
const ALLOW_VOLUME: u8 = 0x20;
/// Reading the row's cell (its stream not yet moved on).
const READING: u8 = 0x40;
/// The last cell plays again on every row it skips.
const REPEAT: u8 = 0x80;

/// The registers of the player's (Z80) channel loop left behind for the next ornament
/// reload when its loop is "none" (B and C after writing a level).
const IDLE_B: u8 = 0xBF;
const IDLE_C: u8 = 0xFD;

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    flags: u8,
    /// Offsets in the module: the sample, its line playing; the ornament, its offset.
    sample: usize,
    line: usize,
    sample_left: u8,
    ornament: usize,
    ornament_at: usize,
    ornament_left: u8,
    attenuation: u8,
    note: u8,
    glide: u16,
    glide_step: u16,
    stream: usize,
    transposition: u8,
    skip: u8,
    /// The next position's pattern stream, transposition and attenuation.
    next_stream: usize,
    next_transposition: u8,
    next_attenuation: u8,
    /// The last cell's first byte.
    last_cell: usize,
    struck: bool,
}

/// One module (one AY chip's song) playing.
#[derive(Debug, Clone)]
pub struct Song {
    bytes: Vec<u8>,
    samples: usize,
    ornaments: usize,
    patterns: usize,
    positions: usize,
    repeat: usize,
    /// By the player's order: channels C, B, A.
    channels: [Channel; 3],
    /// Frames left of the row, rows left of the pattern, frames a row.
    frames_left: u8,
    rows_left: u8,
    speed: u8,
    /// Where the next position is read; which channel reads it next.
    reading: usize,
    next_channel: usize,
    /// Mixer bits of the channels a rest switched off.
    off: u8,
    /// The positions came round to the loop: the next one starts the next pass.
    wrapping: bool,
    /// The first position has started.
    playing: bool,
    position: usize,
    row: usize,
    /// The registers (13 = 0xFF: the envelope shape not set this frame).
    pub regs: [u8; 14],
    /// One pass played.
    pub looped: bool,
    /// The position and row that started this frame, if one did.
    pub started: Option<(usize, usize)>,
    /// The row read this frame, for the pattern view; whether a cell is being read (not
    /// the last one played again).
    view: crate::aypattern::Row,
    fresh: bool,
}

/// The register of channel `k` (C, B, A) and its two mixer bits.
const REG: [usize; 3] = [2, 1, 0];
const MIXER: [u8; 3] = [0x24, 0x12, 0x09];

impl Song {
    /// Reads one SQ-Tracker module; `None` if it is not one.
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 14 || b.len() > 0x10000 {
            return None;
        }
        let word = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        // the sample table's address is the module's byte 10
        let base = word(2).checked_sub(10)?;
        let offset = |addr: u16| usize::from(addr.wrapping_sub(base));
        let [samples, ornaments, patterns, positions, repeat] =
            [2, 4, 6, 8, 10].map(|at| offset(word(at)));
        let in_module = |o: usize| o < b.len();
        if !(in_module(positions) && in_module(repeat) && in_module(patterns)) {
            return None;
        }
        // the first position plays a pattern of a non-zero length
        let first = *b.get(positions)?;
        if first == 0 {
            return None;
        }
        let entry = patterns + usize::from(first << 1);
        let pattern = offset(u16::from_le_bytes([*b.get(entry)?, *b.get(entry + 1)?]));
        if b.get(pattern).is_none_or(|&rows| rows == 0) {
            return None;
        }
        let mut song = Self {
            bytes: b.to_vec(),
            samples,
            ornaments,
            patterns,
            positions,
            repeat,
            channels: [Channel::default(); 3],
            frames_left: 1,
            rows_left: 1,
            speed: 1,
            reading: positions,
            next_channel: 0,
            off: 0,
            wrapping: false,
            playing: false,
            position: 0,
            row: 0,
            regs: [0; 14],
            looped: false,
            started: None,
            view: crate::aypattern::Row::default(),
            fresh: false,
        };
        song.restart();
        Some(song)
    }

    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }

    /// The module offset of the address at `at`.
    fn pointer(&self, at: usize) -> usize {
        let base = u16::from_le_bytes([self.byte(2), self.byte(3)]).wrapping_sub(10);
        let addr = u16::from_le_bytes([self.byte(at), self.byte(at + 1)]);
        usize::from(addr.wrapping_sub(base))
    }

    pub fn restart(&mut self) {
        self.channels = [Channel {
            flags: MUTED,
            ..Channel::default()
        }; 3];
        self.frames_left = 1;
        self.rows_left = 1;
        self.speed = 1;
        self.reading = self.positions;
        self.next_channel = 0;
        self.off = 0;
        self.wrapping = false;
        self.playing = false;
        self.position = 0;
        self.row = 0;
        self.looped = false;
        self.started = None;
        self.regs = [0; 14];
        self.regs[7] = 0x3F;
        self.regs[13] = 0xFF;
        for _ in 0..3 {
            self.read_position();
        }
    }

    /// Reads the next position's entry for the next channel.
    fn read_position(&mut self) {
        if self.byte(self.reading) == 0 {
            self.reading = self.repeat;
            self.wrapping = true;
        }
        let number = self.byte(self.reading);
        let second = self.byte(self.reading + 1);
        let stream = self.pointer(self.patterns + usize::from(number << 1)) + 1;
        self.reading += 2;
        let k = self.next_channel;
        self.next_channel += 1;
        let Some(ch) = self.channels.get_mut(k) else {
            return;
        };
        ch.flags &= !ALLOW_VOLUME;
        if number & 0x80 != 0 {
            ch.flags |= ALLOW_VOLUME;
        }
        ch.next_attenuation = second & 15;
        let high = second >> 4;
        ch.next_transposition = if high < 9 { high } else { !(high - 9) };
        ch.next_stream = stream;
    }

    /// The next position starts: the rows of its pattern.
    fn next_position(&mut self) -> u8 {
        if !self.playing {
            self.playing = true;
        } else if self.wrapping {
            self.wrapping = false;
            self.looped = true;
            self.position = self.repeat.saturating_sub(self.positions) / 7;
        } else {
            self.position += 1;
        }
        for ch in &mut self.channels {
            ch.attenuation = ch.next_attenuation;
            ch.stream = ch.next_stream;
            ch.transposition = ch.next_transposition;
            ch.skip = 0;
            ch.flags &= !VOLUME;
            if ch.flags & ALLOW_VOLUME != 0 {
                ch.flags |= VOLUME;
            }
        }
        let rows = self.byte(self.channels[0].next_stream.wrapping_sub(1));
        let speed = self.byte(self.reading);
        self.reading += 1;
        self.next_channel = 0;
        self.frames_left = speed;
        self.rows_left = rows;
        self.speed = speed;
        rows
    }

    /// One frame.
    pub fn tick(&mut self) {
        self.regs[13] = 0xFF;
        self.started = None;
        for ch in &mut self.channels {
            ch.struck = false;
        }
        self.frames_left = self.frames_left.wrapping_sub(1);
        if self.frames_left == 0 {
            self.frames_left = self.speed;
            self.rows_left = self.rows_left.wrapping_sub(1);
            let mut left = self.rows_left;
            if left == 0 {
                left = self.next_position();
                self.row = 0;
            } else {
                self.row += 1;
            }
            if left < 4 {
                self.read_position();
            }
            self.started = Some((self.position, self.row));
            self.view = crate::aypattern::Row::default();
            for k in 0..3 {
                self.fresh = true;
                self.read_row(k);
            }
            self.fresh = false;
        }
        let (mut tones, mut noises) = (0u8, 0u8);
        for k in 0..3 {
            let (tone, noise) = self.sound(k);
            tones = tones << 1 | u8::from(tone);
            noises = noises << 1 | u8::from(noise);
        }
        self.regs[7] = (!(noises << 3 | tones) | self.off) & 0x3F;
    }

    /// The row's cell of channel `k`.
    fn read_row(&mut self, k: usize) {
        if self.channels[k].skip != 0 {
            self.channels[k].skip -= 1;
            if self.channels[k].flags & REPEAT != 0 {
                self.play_last_cell(k);
            }
            return;
        }
        let ch = &mut self.channels[k];
        let mut at = ch.stream;
        ch.flags = (ch.flags | READING) & !REPEAT;
        let a = self.byte(at);
        at += 1;
        if a & 0x80 != 0 {
            self.channels[k].stream = at;
            if a & 0x40 != 0 {
                self.channels[k].last_cell = at - 1;
                self.set_sample(k, a & 31);
            } else if a & 0x20 == 0 {
                // the last cell again, its note shifted
                let n = a & 15;
                let ch = &mut self.channels[k];
                ch.note = if a & 0x10 != 0 {
                    ch.note.wrapping_sub(n)
                } else {
                    ch.note.wrapping_add(n)
                };
                self.view_note(k);
                self.play_last_cell(k);
            } else {
                // rows to skip; with bit 4, the last cell again (on each of them)
                let n = a & 15;
                self.channels[k].skip = n;
                if a & 0x10 != 0 {
                    if n != 0 {
                        self.channels[k].flags |= REPEAT;
                    }
                    self.play_last_cell(k);
                }
            }
            return;
        }
        if a < 96 {
            let ch = &mut self.channels[k];
            ch.note = a;
            ch.last_cell = at - 1;
            ch.struck = true;
            self.view_note(k);
            self.sample_ornament(k, &mut at);
            if self.channels[k].flags & READING != 0 {
                self.channels[k].stream = at;
            }
            return;
        }
        let mut a = a - 96;
        if a >= 15 {
            self.view.cells[k].note = crate::aypattern::OFF;
            self.off |= MIXER[k];
            self.channels[k].flags |= MUTED;
            a -= 15;
            if a == 0 {
                self.channels[k].stream = at;
                return;
            }
        }
        self.command(k, a, &mut at);
    }

    /// Plays the last cell again (without its note: the channel's note stays).
    fn play_last_cell(&mut self, k: usize) {
        self.fresh = false;
        let ch = &mut self.channels[k];
        let mut at = ch.last_cell;
        ch.flags &= !READING;
        let a = self.byte(at);
        if a & 0x80 != 0 {
            self.set_sample(k, a & 31);
        } else {
            at += 1;
            self.sample_ornament(k, &mut at);
        }
    }

    /// The byte after a note: a sample and an ornament with a command, or a command.
    fn sample_ornament(&mut self, k: usize, at: &mut usize) {
        let a = self.byte(*at);
        *at += 1;
        if a & 0x80 == 0 {
            self.command(k, a, at);
            return;
        }
        let sample = (a >> 1) & 31;
        if sample != 0 {
            self.set_sample(k, sample);
        }
        if a & 0x40 == 0 {
            return;
        }
        let x = self.byte(*at);
        let ornament = (a & 1) << 4 | x >> 4;
        if ornament != 0 {
            self.set_ornament(k, ornament);
        }
        *at += 1;
        let command = x & 15;
        if command != 0 {
            self.command(k, command, at);
        }
    }

    /// A command (1..=16) with its parameter, the next byte.
    fn command(&mut self, k: usize, a: u8, at: &mut usize) {
        let what = a.wrapping_sub(1);
        let param = self.byte(*at);
        *at += 1;
        let ch = &mut self.channels[k];
        if ch.flags & READING != 0 {
            ch.stream = *at;
            ch.flags &= !READING;
        }
        if self.fresh {
            let volume = self.channels[k].flags & VOLUME != 0;
            let cell = &mut self.view.cells[k];
            match what {
                8.. => {
                    cell.envelope = what;
                    self.view.env = Some(u16::from(param));
                }
                6 | 7 => (cell.fx, cell.param) = (what - 5, param),
                4 | 5 if volume => (cell.fx, cell.param) = (0xB, param),
                _ => {}
            }
        }
        let ch = &mut self.channels[k];
        if what >= 8 {
            // the envelope: its shape and the low byte of its period, written now
            ch.flags |= ENVELOPE;
            self.regs[13] = what;
            self.regs[11] = param;
            return;
        }
        if what >= 6 {
            // a glide down or up by the parameter a frame
            ch.flags |= GLIDE;
            ch.glide = 0;
            ch.glide_step = if what == 6 {
                0xFF00 | u16::from(0u8.wrapping_sub(param))
            } else {
                u16::from(param)
            };
            return;
        }
        if ch.flags & VOLUME == 0 {
            return;
        }
        let speed = |v: u8| match v & 31 {
            0 => 32,
            s => s,
        };
        match what {
            0 => ch.attenuation = param & 15,
            1 => ch.attenuation = param.wrapping_add(ch.attenuation) & 15,
            2 => {
                for ch in &mut self.channels {
                    ch.attenuation = param;
                }
            }
            3 => {
                for ch in &mut self.channels {
                    ch.attenuation = ch.attenuation.wrapping_add(param) & 15;
                }
            }
            4 => {
                self.frames_left = speed(param);
                self.speed = self.frames_left;
            }
            _ => {
                self.frames_left = speed(self.frames_left.wrapping_add(param));
                self.speed = self.frames_left;
            }
        }
    }

    fn set_sample(&mut self, k: usize, n: u8) {
        let sample = self.pointer(self.samples + 2 * usize::from(n));
        if self.fresh {
            self.view.cells[k].sample = n + 1;
        }
        let ch = &mut self.channels[k];
        ch.flags &= 0xF0;
        ch.sample = sample;
        ch.line = sample + 2;
        ch.sample_left = 32;
        self.off &= !MIXER[k];
    }

    fn set_ornament(&mut self, k: usize, n: u8) {
        let ornament = self.pointer(self.ornaments + 2 * usize::from(n));
        if self.fresh {
            self.view.cells[k].ornament = n + 1;
        }
        let ch = &mut self.channels[k];
        ch.ornament = ornament;
        ch.ornament_at = ornament + 2;
        ch.ornament_left = 32;
        ch.flags |= ORNAMENT;
    }

    /// The frame's registers of channel `k`: level, noise, tone; its mixer bits (tone on,
    /// noise on).
    fn sound(&mut self, k: usize) -> (bool, bool) {
        let r = REG[k];
        let ch = self.channels[k];
        if ch.flags & MUTED != 0 {
            self.regs[8 + r] = 0;
            return (false, false);
        }
        let (l0, l1, l2) = (
            self.byte(ch.line),
            self.byte(ch.line + 1),
            self.byte(ch.line + 2),
        );
        let level = l0 & 15;
        self.regs[8 + r] = if level == 0 {
            if ch.flags & ENVELOPE != 0 { 16 } else { 0 }
        } else {
            level.saturating_sub(ch.attenuation)
        };
        if l1 & 0x20 != 0 {
            self.regs[6] = ((l0 & 0xF0) >> 3) + (l1 >> 7);
        }
        let fine = u16::from(l1 & 15) << 8 | u16::from(l2);
        let (mut b, mut c) = (IDLE_B, IDLE_C);
        let mut ch = ch;
        // The ornament still plays on the frame the sample ends on.
        let ornament = ch.flags & ORNAMENT != 0;
        ch.line += 3;
        ch.sample_left = ch.sample_left.wrapping_sub(1);
        if ch.sample_left == 0 {
            let looping = self.byte(ch.sample);
            let length = self.byte(ch.sample + 1);
            if looping == 32 {
                ch.flags = (ch.flags | MUTED) & !ORNAMENT;
            }
            ch.line = ch.sample + 2 + usize::from(looping.wrapping_mul(3));
            ch.sample_left = length;
            (b, c) = (looping, length);
        }
        let mut note = ch.note;
        if ornament {
            note = note.wrapping_add(self.byte(ch.ornament_at));
            ch.ornament_at += 1;
            ch.ornament_left = ch.ornament_left.wrapping_sub(1);
            if ch.ornament_left == 0 {
                let looping = self.byte(ch.ornament);
                let (at, left) = if looping == 32 {
                    (b, c)
                } else {
                    (looping, self.byte(ch.ornament + 1))
                };
                ch.ornament_at = ch.ornament + 2 + usize::from(at);
                ch.ornament_left = left;
            }
        }
        let note = usize::from(note.wrapping_add(ch.transposition)).min(NOTES.len() - 1);
        let mut tone = if l1 & 0x10 != 0 {
            NOTES[note].wrapping_add(fine)
        } else {
            NOTES[note].wrapping_sub(fine)
        };
        if ch.flags & GLIDE != 0 {
            tone = tone.wrapping_add(ch.glide);
            ch.glide = ch.glide.wrapping_add(ch.glide_step);
        }
        self.regs[2 * r] = (tone & 0xFF) as u8;
        self.regs[2 * r + 1] = (tone >> 8) as u8;
        self.channels[k] = ch;
        (l1 & 0x40 != 0, l1 & 0x20 != 0)
    }

    /// The note channel `k` plays now, into the view (shifted by the position's
    /// transposition, as it sounds).
    fn view_note(&mut self, k: usize) {
        let ch = &self.channels[k];
        let note = ch.note.wrapping_add(ch.transposition).min(95);
        self.view.cells[k].note = note + 1;
    }

    /// The rows of every position of one pass, for the pattern view: the cells as the
    /// song reads them (by channel A, B, C).
    pub fn positions(&self) -> crate::aypattern::Positions {
        let mut s = self.clone();
        s.restart();
        let mut out: crate::aypattern::Positions = Vec::new();
        let mut n = 0u64;
        while n < MAX_FRAMES {
            s.tick();
            n += 1;
            if s.looped {
                break;
            }
            if let Some((p, _)) = s.started {
                if p >= 256 {
                    break;
                }
                if out.len() <= p {
                    out.resize_with(p + 1, Vec::new);
                }
                let mut row = s.view;
                row.cells = [s.view.cells[2], s.view.cells[1], s.view.cells[0]];
                out[p].push(row);
            }
        }
        out
    }

    /// Whether channel `c` (A, B, C) started a note on the last frame.
    pub fn struck(&self, c: usize) -> bool {
        REG.iter()
            .position(|&r| r == c)
            .is_some_and(|k| self.channels[k].struck)
    }
}

/// An SQ-Tracker file: one song per AY chip (two with TurboSound).
pub fn parse(bytes: &[u8]) -> Option<Vec<Song>> {
    crate::ay::turbosound_parts(bytes)?
        .into_iter()
        .map(Song::parse)
        .collect()
}

/// Frames of one pass of the song (the first chip's: the other follows it).
pub fn frames(songs: &[Song]) -> u64 {
    let Some(first) = songs.first() else {
        return 0;
    };
    let mut s = first.clone();
    s.restart();
    let mut n = 0u64;
    while !s.looped && n < MAX_FRAMES {
        s.tick();
        n += 1;
    }
    // the frame that came round is the next pass's first
    n.saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small module at address 0x8000: one position of a 2-row pattern on every
    /// channel, a note on sample 1 (32 lines of level 15, then silence), speed 3.
    fn module() -> Vec<u8> {
        const BASE: u16 = 0x8000 - 10;
        let mut b = vec![0u8; 14];
        let put = |b: &mut Vec<u8>, at: usize, v: usize| {
            let a = BASE + u16::try_from(v).unwrap();
            b[at..at + 2].copy_from_slice(&a.to_le_bytes());
        };
        // sample 1's address at 12 (the sample table at 10)
        let sample = b.len();
        b.push(32); // no loop
        b.push(0);
        for _ in 0..32 {
            b.extend_from_slice(&[0x0F, 0x40, 0]); // level 15, tone on
        }
        let ornaments = b.len();
        b.extend_from_slice(&[0; 4]);
        let pattern = b.len();
        b.extend_from_slice(&[2, 0x20, 0x82, 0xA0]); // 2 rows: a note, sample 1; nothing
        let patterns = b.len();
        b.extend_from_slice(&[0; 4]);
        put(&mut b, patterns + 2, pattern);
        let positions = b.len();
        b.extend_from_slice(&[1, 0, 1, 0, 1, 0, 3, 0]);
        put(&mut b, 2, 10);
        put(&mut b, 4, ornaments);
        put(&mut b, 6, patterns);
        put(&mut b, 8, positions);
        put(&mut b, 10, positions);
        put(&mut b, 12, sample);
        b
    }

    #[test]
    fn plays() {
        let songs = parse(&module()).expect("a module");
        assert_eq!(frames(&songs), 6, "two rows of three frames");
        let mut s = songs[0].clone();
        s.tick();
        assert_eq!(&s.regs[8..11], &[15, 15, 15]);
        assert_eq!(s.regs[7], 0x38, "tones on, noise off");
        assert_eq!(
            u16::from(s.regs[0]) | u16::from(s.regs[1]) << 8,
            NOTES[0x20]
        );
        assert!(s.struck(0));
    }

    #[test]
    fn pattern_view() {
        let songs = parse(&module()).expect("a module");
        let p = songs[0].positions();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].len(), 2, "two rows");
        for c in p[0][0].cells {
            assert_eq!((c.note, c.sample), (0x21, 2), "note 0x20, sample 1");
        }
        assert_eq!(p[0][1], crate::aypattern::Row::default());
    }

    #[test]
    fn hostile_bytes_do_not_panic() {
        let good = module();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [0x00, 0x01, 0x20, 0x5F, 0x6F, 0x7F, 0x80, 0xB5, 0xC1, 0xFF] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        cases.push(vec![0xFF; 300]);
        cases.push(vec![0x00; 300]);
        for b in cases {
            if let Some(songs) = parse(&b) {
                let n = frames(&songs).min(500);
                let _ = songs[0].positions();
                let mut s = songs[0].clone();
                for _ in 0..n + 10 {
                    s.tick();
                }
            }
        }
    }
}
