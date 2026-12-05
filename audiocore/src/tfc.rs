//! TurboFM Compiled (`.tfc`, "TFMcom1.1x"): music for TurboSound FM, a ZX Spectrum board
//! of two YM2203 chips, six FM channels. Written after the TFC player by Alone Coder
//! (in Shiru's Mega Drive version, part of SGDK, MIT) and a published description of
//! the format; played on the YM2203's FM part (`fm::opn`, the ymfm port).
//!
//! A module is a header ("TFMcom1.1", a version digit, six offsets of the channels'
//! streams, twelve zero bytes, then up to four NUL-ended strings: name, author,
//! comments) and six streams of events, one event a frame (50 Hz; version 1: every
//! sixth). An event writes a frequency and register pairs to its chip, with a key
//! pulse or without; the others wait, slide the frequency, mark and close the loop, or
//! play one event (a "call") or several (an "instrument") from earlier in the stream:
//! everything refers back.

use std::collections::VecDeque;

use crate::fm::opn::Ym2203;

/// The chips' clock on the board, Hz.
pub const CLOCK: u32 = 3_500_000;
const FRAME_RATE: f64 = 50.0;
const MAX_FRAMES: u64 = 50 * 3 * 3600;
/// Nested calls an event may make (the files' never nest; hostile ones could).
const MAX_DEPTH: u32 = 8;

/// One channel's place in its stream (the player's self-modified code).
#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    /// Where the next frame's event is read.
    at: usize,
    /// A wait: counts up to 0xFF.
    wait: u8,
    /// An instrument's frames left, and where the stream goes on after it.
    block_left: u8,
    block_return: usize,
    loop_at: usize,
    /// The last frequency written.
    high: u8,
    low: u8,
    /// The stream came to its loop's end.
    looped: bool,
}

/// A TFC module playing: its six channels' streams, the register writes of each frame.
#[derive(Debug, Clone)]
pub struct Song {
    bytes: Vec<u8>,
    starts: [usize; 6],
    channels: [Channel; 6],
    /// Version 1: an event every sixth frame.
    divider: u8,
    tick: u8,
}

/// A register write: chip (0, 1), register, value.
pub type Write = (u8, u8, u8);

impl Song {
    /// Reads a module; `None` if it is not one.
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 34 || b.len() > 0x10000 || !b.starts_with(b"TFMcom1.1") {
            return None;
        }
        let divider = match b[9] {
            b'1' => 6,
            b'2' => 1,
            _ => return None,
        };
        let mut starts = [0usize; 6];
        for (k, s) in starts.iter_mut().enumerate() {
            *s = usize::from(u16::from_le_bytes([b[10 + 2 * k], b[11 + 2 * k]]));
        }
        if starts[0] < 34 || starts.windows(2).any(|w| w[0] > w[1]) || starts[5] >= b.len() {
            return None;
        }
        let mut song = Self {
            bytes: b.to_vec(),
            starts,
            channels: [Channel::default(); 6],
            divider,
            tick: 0,
        };
        song.restart();
        Some(song)
    }

    pub fn restart(&mut self) {
        for (ch, &s) in self.channels.iter_mut().zip(&self.starts) {
            *ch = Channel {
                at: s,
                wait: 0xFF,
                loop_at: s,
                ..Channel::default()
            };
        }
        self.tick = 0;
    }

    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0x7F)
    }

    /// One frame (an interrupt): its register writes into `out`.
    pub fn frame(&mut self, out: &mut Vec<Write>) {
        self.tick += 1;
        if self.tick < self.divider {
            return;
        }
        self.tick = 0;
        for k in 0..6 {
            self.channel(k, out);
        }
    }

    /// Whether every channel has come to its loop's end once.
    pub fn looped(&self) -> bool {
        self.channels.iter().all(|c| c.looped)
    }

    fn channel(&mut self, k: usize, out: &mut Vec<Write>) {
        let ch = &mut self.channels[k];
        if ch.wait != 0xFF {
            ch.wait += 1;
            return;
        }
        let mut at = ch.at;
        if ch.block_left != 0 {
            ch.block_left -= 1;
            if ch.block_left == 0 {
                at = ch.block_return;
            }
        }
        let at = self.event(k, at, out, 0);
        self.channels[k].at = at;
    }

    /// Runs one event of channel `k` from `at` (loop marks before it too); where the
    /// stream goes on.
    fn event(&mut self, k: usize, mut at: usize, out: &mut Vec<Write>, depth: u32) -> usize {
        let chip = (k / 3) as u8;
        let slot = (k % 3) as u8;
        // marks and loop ends are passed in the same frame (a stream of them only is
        // stopped after a few)
        for _ in 0..16 {
            let op = self.byte(at);
            at += 1;
            match op {
                0x7E => self.channels[k].loop_at = at,
                0x7F => {
                    let ch = &mut self.channels[k];
                    ch.looped = true;
                    at = ch.loop_at;
                }
                0x00..=0x7D | 0x80..=0xBE => {
                    let key = op & 0x80 != 0;
                    if key {
                        out.push((chip, 0x28, slot));
                    }
                    if op & 1 != 0 {
                        let (high, low) = (self.byte(at), self.byte(at + 1));
                        at += 2;
                        let ch = &mut self.channels[k];
                        (ch.high, ch.low) = (high, low);
                        out.push((chip, 0xA4 + slot, high));
                        out.push((chip, 0xA0 + slot, low));
                    }
                    for _ in 0..(op >> 1) & 0x1F {
                        out.push((chip, self.byte(at), self.byte(at + 1)));
                        at += 2;
                    }
                    if key {
                        out.push((chip, 0x28, 0xF0 | slot));
                    }
                    return at;
                }
                0xBF | 0xFF => {
                    // one event from earlier in the stream, then on after the offset
                    let target = if op == 0xBF {
                        let offset = i16::from_be_bytes([self.byte(at), self.byte(at + 1)]);
                        at += 2;
                        at.wrapping_add_signed(isize::from(offset))
                    } else {
                        let offset = self.byte(at);
                        at += 1;
                        (at + usize::from(offset)).wrapping_sub(256)
                    };
                    if depth < MAX_DEPTH {
                        self.event(k, target, out, depth + 1);
                    }
                    return at;
                }
                0xD0 => {
                    // an instrument: its frames, one event each, then back here
                    let frames = self.byte(at);
                    let offset = i16::from_be_bytes([self.byte(at + 1), self.byte(at + 2)]);
                    at += 3;
                    let ch = &mut self.channels[k];
                    ch.block_left = frames;
                    ch.block_return = at;
                    at = at.wrapping_add_signed(isize::from(offset));
                }
                0xC0..=0xDF => {
                    // the low frequency byte moved by -16..15, the high one again
                    let ch = &mut self.channels[k];
                    ch.low = ch.low.wrapping_add(op.wrapping_sub(0xD0));
                    out.push((chip, 0xA4 + slot, ch.high));
                    out.push((chip, 0xA0 + slot, ch.low));
                    return at;
                }
                0xE0..=0xFE => {
                    self.channels[k].wait = op;
                    return at;
                }
            }
        }
        at
    }

    /// Frames of one pass: until the last channel comes to its loop's end (a stream
    /// that never does: MAX_FRAMES).
    pub fn frames(&self) -> u64 {
        let mut s = self.clone();
        s.restart();
        let mut out = Vec::new();
        let mut n = 0;
        while !s.looped() && n < MAX_FRAMES {
            out.clear();
            s.frame(&mut out);
            n += 1;
        }
        // the frame that came round plays the next pass's first event
        n.saturating_sub(1)
    }
}

/// The name and the author: the header's first two strings (empty if absent).
pub fn title_author(b: &[u8]) -> (String, String) {
    let Some(end) = b
        .get(10..12)
        .map(|o| usize::from(u16::from_le_bytes([o[0], o[1]])))
    else {
        return (String::new(), String::new());
    };
    let area = b.get(34..end.min(b.len())).unwrap_or_default();
    let mut strings = area.split(|&c| c == 0).map(|s| {
        s.iter()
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
    });
    let name = strings.next().unwrap_or_default();
    let author = strings.next().unwrap_or_default();
    (name, author)
}

/// A TFC module rendered at the chips' FM rate (the worklet resamples it), mono on both
/// sides as the board sums its chips.
pub struct TfcStream {
    song: Song,
    chips: [Ym2203; 2],
    rate: u32,
    frames: u64,
    /// Samples a frame, as a fraction: the next frame starts when `phase` passes it.
    phase: f64,
    per_frame: f64,
    frame_no: u64,
    writes: Vec<Write>,
    /// Writes due, one a chip sample for each chip: applied at once, a key off and on
    /// again in one sample would be no new note (the chip sees only "on").
    due: [VecDeque<(u8, u8)>; 2],
}

/// The output scale: the two chips' sum (each up to ±32767) to ±1 at half the range,
/// as measured on a reference render.
const GAIN: f32 = 0.5 / 32768.0;

impl TfcStream {
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let song = Song::parse(bytes)?;
        let frames = song.frames();
        let chips = [Ym2203::new(), Ym2203::new()];
        let rate = chips[0].sample_rate(CLOCK);
        Some(Self {
            song,
            chips,
            rate,
            frames,
            phase: 0.0,
            per_frame: f64::from(rate) / FRAME_RATE,
            frame_no: 0,
            writes: Vec::new(),
            due: [VecDeque::new(), VecDeque::new()],
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn duration(&self) -> f64 {
        self.frames as f64 / FRAME_RATE
    }

    pub fn ended(&self) -> bool {
        self.frame_no >= self.frames && self.phase <= 0.0
    }

    fn next_frame(&mut self) {
        self.writes.clear();
        self.song.frame(&mut self.writes);
        for &(chip, reg, value) in &self.writes {
            self.due[usize::from(chip) & 1].push_back((reg, value));
        }
        self.frame_no += 1;
        self.phase += self.per_frame;
    }

    /// Renders stereo frames into `dst` (interleaved); how many samples were written
    /// (fewer: the song has ended).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut n = 0;
        while n + 1 < dst.len() {
            if self.phase < 1.0 {
                if self.frame_no >= self.frames {
                    break;
                }
                self.next_frame();
            }
            let mut v = 0;
            for (chip, due) in self.chips.iter_mut().zip(&mut self.due) {
                if let Some((reg, value)) = due.pop_front() {
                    chip.write(reg, value);
                }
                v += chip.generate();
            }
            let v = v as f32 * GAIN;
            dst[n] = v;
            dst[n + 1] = v;
            n += 2;
            self.phase -= 1.0;
        }
        n
    }

    /// Plays on from `seconds`: the song again from the start, the frames before it run
    /// without sound (their register writes kept); where it plays from.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        let target = ((seconds.max(0.0) * FRAME_RATE) as u64).min(self.frames);
        self.song.restart();
        self.chips = [Ym2203::new(), Ym2203::new()];
        self.frame_no = 0;
        self.phase = 0.0;
        self.due.iter_mut().for_each(VecDeque::clear);
        while self.frame_no < target {
            self.next_frame();
            self.phase = 0.0;
            // a seek makes no sound: its writes go at once
            for (chip, due) in self.chips.iter_mut().zip(&mut self.due) {
                for (reg, value) in due.drain(..) {
                    chip.write(reg, value);
                }
            }
        }
        target as f64 / FRAME_RATE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module: channel 1 sets a voice and keys a note on, waits, loops; the others
    /// only loop.
    fn module() -> Vec<u8> {
        let mut b = b"TFMcom1.12".to_vec();
        b.extend_from_slice(&[0; 24]);
        b.extend_from_slice(b"NAME\0AUTHOR\0");
        let start = b.len();
        // a key-on event: frequency (block 4, fnum 1186), 6 pairs: the carrier's
        // multiple, level, attack, release, the others' level off, algorithm 7
        b.extend_from_slice(&[0x7E, 0x80 | 1 | (6 << 1), 0x24, 0xA2]);
        b.extend_from_slice(&[0x30, 0x01, 0x40, 0x00, 0x50, 0x1F, 0x80, 0x0F, 0x44, 0x7F]);
        b.extend_from_slice(&[0xB0, 0x07]);
        b.extend_from_slice(&[0xFE - 8, 0x7F]); // a wait of 9 frames, the loop's end
        let mut offsets = vec![start];
        for _ in 0..5 {
            offsets.push(b.len());
            b.extend_from_slice(&[0x7E, 0x00, 0x7F]);
        }
        for (k, o) in offsets.iter().enumerate() {
            b[10 + 2 * k..12 + 2 * k].copy_from_slice(&u16::try_from(*o).unwrap().to_le_bytes());
        }
        b
    }

    #[test]
    fn plays() {
        let m = module();
        let song = Song::parse(&m).expect("a module");
        assert_eq!(song.frames(), 11, "the event, the wait and its 9 frames");
        let mut s = song.clone();
        let mut out = Vec::new();
        s.frame(&mut out);
        assert_eq!(out.first(), Some(&(0, 0x28, 0)), "key off first");
        assert_eq!(out.last(), Some(&(0, 0x28, 0xF0)), "key on last");
        assert!(out.contains(&(0, 0xA4, 0x24)) && out.contains(&(0, 0xA0, 0xA2)));
        assert_eq!(title_author(&m), ("NAME".into(), "AUTHOR".into()));
        let mut t = TfcStream::new(&m).expect("a stream");
        let mut buf = vec![0f32; 2 * 4096];
        let n = t.read(&mut buf);
        assert_eq!(n, buf.len());
        let peak = buf.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.05, "peak {peak}");
        let at = t.seek(0.1);
        assert!((at - 0.1).abs() < 1e-9);
    }

    #[test]
    fn hostile_bytes_do_not_panic() {
        let good = module();
        let mut cases: Vec<Vec<u8>> = (0..good.len()).map(|n| good[..n].to_vec()).collect();
        for i in 0..good.len() {
            for v in [
                0x00, 0x01, 0x7E, 0x7F, 0x80, 0xBF, 0xC0, 0xD0, 0xE0, 0xFE, 0xFF,
            ] {
                let mut b = good.clone();
                b[i] = v;
                cases.push(b);
            }
        }
        for b in cases {
            if let Some(s) = Song::parse(&b) {
                let mut s = s.clone();
                let mut out = Vec::new();
                for _ in 0..2000 {
                    out.clear();
                    s.frame(&mut out);
                }
            }
        }
    }
}
