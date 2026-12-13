//! VGM (`.vgm`): a log of a sound chip's register writes and the waits between them, at
//! 44100 samples a second, played on emulated chips. The OPL family is played (YMF262 /
//! OPL3, YM3812 / OPL2, YM3526 / OPL and the FM part of the Y8950), by the ymfm port in
//! [`crate::fm`]; writes to other chips are skipped. One pass: the loop the file may
//! name is not repeated. The tags (GD3) give the title, game, system and author.
//!
//! Played as it downloads ([`VgmPush`]): the commands run as their bytes come and are
//! let go after; a data block (samples for other chips) is skipped, not kept. A gzipped
//! VGM (`.vgz`) is unpacked before it gets here (the page has the browser's own gzip).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::collections::VecDeque;

use crate::fm::opl::{Ym3526, Ym3812, Ymf262};

/// The VGM timebase: samples a second.
pub const VGM_RATE: u32 = 44_100;

/// A chip's 16-bit sample to the output's -1..1: half scale.
const GAIN: f32 = 0.5 / 32768.0;

/// A VGM file's tags (GD3), English where both are given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: String,
    pub game: String,
    pub system: String,
    pub author: String,
    pub date: String,
}

/// What the header says.
#[derive(Debug, Clone)]
pub struct Header {
    pub version: u32,
    /// Samples (44.1 kHz) in the whole file.
    pub total: u64,
    /// Where the commands start and end.
    pub start: usize,
    pub end: usize,
    /// The chips' clocks, Hz (0: none).
    pub ymf262: u32,
    pub ym3812: u32,
    pub ym3526: u32,
    pub y8950: u32,
    pub tags: Tags,
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The GD3 tag at `at`: its strings, UTF-16LE, each ended by a zero.
fn gd3(b: &[u8], at: usize) -> Tags {
    if b.get(at..at + 4) != Some(b"Gd3 ") {
        return Tags::default();
    }
    let len = le32(b, at + 8) as usize;
    let Some(body) = b.get(at + 12..(at + 12 + len).min(b.len())) else {
        return Tags::default();
    };
    let units: Vec<u16> = body
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let mut s: Vec<String> = units
        .split(|&u| u == 0)
        .map(|u| String::from_utf16_lossy(u).trim().to_string())
        .collect();
    s.resize(11, String::new());
    let pick = |en: usize| {
        if s[en].is_empty() {
            s[en + 1].clone()
        } else {
            s[en].clone()
        }
    };
    Tags {
        title: pick(0),
        game: pick(2),
        system: pick(4),
        author: pick(6),
        date: s[8].clone(),
    }
}

/// The header of a VGM file; `None` if it is not one.
pub fn header(b: &[u8]) -> Option<Header> {
    if b.get(..4)? != b"Vgm " || b.len() < 0x40 {
        return None;
    }
    let version = le32(b, 0x08);
    let start = match le32(b, 0x34) {
        off if version >= 0x150 && off != 0 => 0x34 + off as usize,
        _ => 0x40,
    };
    // the end of the file as the header says (`usize::MAX`: not said)
    let end = match le32(b, 0x04) {
        0 => usize::MAX,
        off => 0x04 + off as usize,
    };
    // a clock is there only if the header reaches it; bit 30 means two chips
    let clock = |at: usize| {
        if at + 4 <= start {
            le32(b, at) & 0x3fff_ffff
        } else {
            0
        }
    };
    let tags = match le32(b, 0x14) {
        0 => Tags::default(),
        off => gd3(b, 0x14 + off as usize),
    };
    Some(Header {
        version,
        total: u64::from(le32(b, 0x18)),
        start: start.min(end),
        end,
        ymf262: clock(0x5c),
        ym3812: clock(0x50),
        ym3526: clock(0x54),
        y8950: clock(0x58),
        tags,
    })
}

/// The chips a file plays on.
enum Chip {
    Opl3(Box<Ymf262>),
    Opl2(Box<Ym3812>),
    Opl(Box<Ym3526>),
}

impl Chip {
    /// The chip's sample, at the output's level: OPL and OPL2 twice ymfm's (their
    /// output there is shifted down a bit more than the OPL3's; the reference render
    /// of an OPL2 piece is twice as loud, the OPL3's level the same).
    fn generate(&mut self) -> (i32, i32) {
        match self {
            Self::Opl3(c) => c.generate_wide(),
            Self::Opl2(c) => {
                let (l, r) = c.generate_wide();
                (l * OPL2_LEVEL, r * OPL2_LEVEL)
            }
            Self::Opl(c) => {
                let (l, r) = c.generate_wide();
                (l * OPL2_LEVEL, r * OPL2_LEVEL)
            }
        }
    }
}

/// OPL's and OPL2's samples at the output, times ymfm's (`Chip::generate`).
const OPL2_LEVEL: i32 = 2;

/// The chip a command writes to, by its byte: which of `Chips`, its port.
fn target(cmd: u8) -> Option<(usize, u8)> {
    match cmd {
        0x5e => Some((0, 0)),
        0x5f => Some((0, 1)),
        0x5a => Some((1, 0)),
        0x5b | 0x5c => Some((2, 0)),
        _ => None,
    }
}

/// A command's length in bytes, by its first byte (`None`: the end, or a broken file).
fn length(b: &[u8], at: usize) -> Option<usize> {
    let cmd = *b.get(at)?;
    Some(match cmd {
        0x66 => return None,
        0x62 | 0x63 | 0x70..=0x8f => 1,
        0x30..=0x3f | 0x4f | 0x50 | 0x94 => 2,
        0x40..=0x4e | 0x51..=0x5f | 0x61 | 0xa0..=0xbf => 3,
        0xc0..=0xdf => 4,
        0x90 | 0x91 | 0x95 | 0xe0..=0xff => 5,
        0x92 => 6,
        0x93 => 11,
        0x68 => 12,
        0x67 => 7 + (le32(b, at + 3) as usize & 0x7fff_ffff),
        _ => 1,
    })
}

/// What a command is, by its bytes so far.
enum Step {
    Ran,
    /// Its bytes are not all in yet.
    More,
    End,
}

/// A VGM file playing as it downloads, at the chip's own rate (OPL3: 49716 Hz; the
/// worklet resamples). Only the bytes not yet run are kept.
pub struct VgmPush {
    /// The bytes from file offset `base` on.
    buf: Vec<u8>,
    base: usize,
    /// The next command's file offset.
    at: usize,
    head: Option<Header>,
    /// The chips by `target`'s index: OPL3, OPL2, OPL (the Y8950's FM too).
    chips: [Option<Chip>; 3],
    chip_rate: u32,
    /// The chip's exact rate as clock / divider (49715.9 Hz, not 49715): the VGM time
    /// of a chip sample, so the commands keep time to the end.
    clock: u64,
    div: u64,
    /// Writes due, one a chip sample: [chip, port, register, value]. A chip needs time
    /// between writes (an OPL2 some 23 µs, a sample); applied at once, a key off and
    /// on again in one sample would be no new note (the chip sees only "on").
    writes: VecDeque<[u8; 4]>,
    /// All the bytes are in; the commands ended; no chip here plays the file.
    finished: bool,
    done: bool,
    unplayable: bool,
    /// The VGM time the next command runs at (samples, 44.1 kHz).
    vgm_pos: u64,
    /// Chip samples made (from the file's start), and in the whole piece (0: unknown).
    chip_pos: u64,
    total: u64,
    /// A seek: the VGM time to run the commands to without sound, before playing.
    seek_to: Option<u64>,
    /// The first chip sample played (after a seek: where it landed).
    first: Option<u64>,
}

impl VgmPush {
    /// A stream to play from `seconds` (0: the start). The bytes always come from the
    /// file's start: the registers at a time are those the commands before it set.
    pub fn new(seconds: f64) -> Self {
        let to = (seconds.max(0.0) * f64::from(VGM_RATE)) as u64;
        Self {
            buf: Vec::new(),
            base: 0,
            at: 0,
            head: None,
            chips: [None, None, None],
            chip_rate: 0,
            clock: 0,
            div: 1,
            writes: VecDeque::new(),
            finished: false,
            done: false,
            unplayable: false,
            vgm_pos: 0,
            chip_pos: 0,
            total: 0,
            seek_to: (to > 0).then_some(to),
            first: None,
        }
    }

    /// More bytes, as they downloaded.
    pub fn push(&mut self, mut bytes: &[u8]) {
        let run = self.at.saturating_sub(self.base);
        if run >= self.buf.len() {
            // all run (a data block's skip may reach into these bytes)
            self.base += self.buf.len();
            self.buf.clear();
            let skip = (self.at - self.base).min(bytes.len());
            self.base += skip;
            bytes = &bytes[skip..];
        } else if run >= 1 << 16 {
            self.buf.drain(..run);
            self.base += run;
        }
        self.buf.extend_from_slice(bytes);
        if self.head.is_none() {
            self.open();
        }
    }

    /// All the bytes are in.
    pub fn finish(&mut self) {
        self.finished = true;
        if self.head.is_none() {
            self.open();
            if self.head.is_none() {
                self.unplayable = true;
            }
        }
    }

    /// The header, once its bytes are in: the chips made, the commands' start.
    fn open(&mut self) {
        let b = &self.buf;
        if b.len() < 0x40 {
            return;
        }
        let Some(head) = header(b) else {
            self.unplayable = true;
            return;
        };
        if b.len() < head.start && !self.finished {
            return; // the clocks are not all in yet
        }
        if head.ymf262 > 0 {
            let c = Ymf262::new();
            self.chip_rate = c.sample_rate(head.ymf262);
            self.clock = u64::from(head.ymf262);
            self.chips[0] = Some(Chip::Opl3(Box::new(c)));
        }
        if head.ym3812 > 0 {
            let c = Ym3812::new();
            if c.sample_rate(head.ym3812) > self.chip_rate {
                self.chip_rate = c.sample_rate(head.ym3812);
                self.clock = u64::from(head.ym3812);
            }
            self.chips[1] = Some(Chip::Opl2(Box::new(c)));
        }
        let opl = head.ym3526.max(head.y8950);
        if opl > 0 {
            let c = Ym3526::new();
            if c.sample_rate(opl) > self.chip_rate {
                self.chip_rate = c.sample_rate(opl);
                self.clock = u64::from(opl);
            }
            self.chips[2] = Some(Chip::Opl(Box::new(c)));
        }
        if self.chip_rate == 0 {
            self.unplayable = true;
            return;
        }
        self.div = (self.clock / u64::from(self.chip_rate)).max(1);
        self.total = self.vgm_to_chip(head.total);
        self.at = head.start;
        self.head = Some(head);
    }

    pub fn header(&self) -> Option<&Header> {
        self.head.as_ref()
    }

    /// The chip's rate, the stream's (0 until the header is in).
    pub fn rate(&self) -> u32 {
        self.chip_rate
    }

    /// Chip samples in the whole piece (0: unknown).
    pub fn samples(&self) -> u64 {
        self.total
    }

    /// The commands' start in the file.
    pub fn audio_start(&self) -> Option<usize> {
        self.head.as_ref().map(|h| h.start)
    }

    /// The commands' average bitrate, kbit/s (0: unknown): how far ahead the bytes are.
    pub fn bitrate(&self) -> u32 {
        match &self.head {
            Some(h) if h.total > 0 && h.end != usize::MAX => {
                let bits = (h.end.saturating_sub(h.start) as u64) * 8;
                (bits * u64::from(VGM_RATE) / h.total / 1000).max(1) as u32
            }
            _ => 0,
        }
    }

    /// The bytes in, not yet run.
    pub fn pending_bytes(&self) -> usize {
        (self.base + self.buf.len()).saturating_sub(self.at)
    }

    pub fn first_sample(&self) -> Option<u64> {
        self.first
    }

    pub fn ended(&self) -> bool {
        if self.unplayable || (self.finished && self.head.is_none()) {
            return true;
        }
        if self.total > 0 {
            self.chip_pos >= self.total
        } else {
            self.done && self.chip_time() >= self.vgm_pos
        }
    }

    /// The VGM time of the next chip sample.
    fn chip_time(&self) -> u64 {
        self.chip_pos * u64::from(VGM_RATE) * self.div / self.clock.max(1)
    }

    /// Chip samples in a VGM time (samples at 44.1 kHz).
    fn vgm_to_chip(&self, t: u64) -> u64 {
        (u128::from(t) * u128::from(self.clock) / (u128::from(VGM_RATE) * u128::from(self.div)))
            as u64
    }

    /// Runs the next command: a write goes to its chip, a wait moves the VGM time on.
    fn command(&mut self) -> Step {
        let rel = self.at.saturating_sub(self.base);
        let end = self.head.as_ref().map_or(usize::MAX, |h| h.end);
        let more = if self.finished { Step::End } else { Step::More };
        if self.at < self.base || self.at >= end {
            return if self.at >= end { Step::End } else { more };
        }
        let Some(b) = self.buf.get(rel..).filter(|b| !b.is_empty()) else {
            return more;
        };
        let n = match b[0] {
            0x66 => return Step::End,
            0x67 if b.len() < 7 => return more,
            _ => match length(b, 0) {
                Some(n) => n,
                None => return Step::End,
            },
        };
        // a data block is skipped (its bytes need not be in); anything else whole
        if b[0] != 0x67 && b.len() < n {
            return more;
        }
        let wait = wait_of(b);
        if let Some(w) = target(b[0]).map(|(chip, port)| [chip as u8, port, b[1], b[2]]) {
            // a seek makes no sound: its writes go at once
            if self.seek_to.is_some() {
                self.write(w);
            } else {
                self.writes.push_back(w);
            }
        }
        self.vgm_pos += wait;
        self.at += n;
        Step::Ran
    }

    fn write(&mut self, [chip, port, reg, val]: [u8; 4]) {
        match &mut self.chips[usize::from(chip)] {
            Some(Chip::Opl3(c)) => c.write(port, reg, val),
            Some(Chip::Opl2(c)) => c.write(port, reg, val),
            Some(Chip::Opl(c)) => c.write(port, reg, val),
            None => {}
        }
    }

    /// Runs the commands due by the next chip sample; false: waiting for bytes.
    fn due(&mut self) -> bool {
        let t = self.chip_time();
        while !self.done && self.vgm_pos <= t {
            match self.command() {
                Step::Ran => {}
                Step::More => return false,
                Step::End => self.done = true,
            }
        }
        true
    }

    /// Up to `dst.len() / 2` stereo frames at the chip's rate; fewer: waiting for bytes,
    /// or the end.
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        if self.head.is_none() || self.unplayable {
            return 0;
        }
        if let Some(to) = self.seek_to {
            // a seek: the commands up to the time run without sound
            while !self.done && self.vgm_pos < to {
                match self.command() {
                    Step::Ran => {}
                    Step::More => return 0,
                    Step::End => self.done = true,
                }
            }
            let to = if self.total > 0 {
                to.min(self.total * u64::from(VGM_RATE) * self.div / self.clock)
            } else {
                to
            };
            self.chip_pos = self.vgm_to_chip(to);
            self.seek_to = None;
        }
        if self.first.is_none() {
            self.first = Some(self.chip_pos);
        }
        let mut n = 0;
        while n + 2 <= dst.len() && !self.ended() {
            if !self.due() {
                break;
            }
            if let Some(w) = self.writes.pop_front() {
                self.write(w);
            }
            let (mut l, mut r) = (0, 0);
            for c in self.chips.iter_mut().flatten() {
                let (a, b) = c.generate();
                l += a;
                r += b;
            }
            // half the chip's 16-bit scale, unclamped (measured against a reference render
            // of an OPL3 VGM), the loudest peaks not clipped
            dst[n] = l as f32 * GAIN;
            dst[n + 1] = r as f32 * GAIN;
            self.chip_pos += 1;
            n += 2;
        }
        n
    }
}

/// The wait a command makes, samples (`b`: from its first byte).
fn wait_of(b: &[u8]) -> u64 {
    match b[0] {
        0x61 => u64::from(u16::from_le_bytes([
            b.get(1).copied().unwrap_or(0),
            b.get(2).copied().unwrap_or(0),
        ])),
        0x62 => 735,
        0x63 => 882,
        n @ 0x70..=0x7f => u64::from(n & 15) + 1,
        n @ 0x80..=0x8f => u64::from(n & 15),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VGM of one OPL2 note: `secs` of 440 Hz.
    fn file(secs: u32) -> Vec<u8> {
        let mut cmds = Vec::new();
        for (reg, val) in [
            (0x20u8, 0x21u8),
            (0x40, 0x3f),
            (0x60, 0xf0),
            (0x80, 0x07),
            (0x23, 0x21),
            (0x43, 0x00),
            (0x63, 0xf0),
            (0x83, 0x07),
            (0xc0, 0x01),
            (0xa0, 0x44),
            (0xb0, 0x32),
        ] {
            cmds.extend_from_slice(&[0x5a, reg, val]);
        }
        cmds.extend(std::iter::repeat_n(0x62, secs as usize * 60)); // 1/60 s each
        cmds.push(0x66);
        let mut b = vec![0u8; 0x100];
        b[..4].copy_from_slice(b"Vgm ");
        b[0x08..0x0c].copy_from_slice(&0x151u32.to_le_bytes());
        b[0x18..0x1c].copy_from_slice(&(secs * 44_100).to_le_bytes());
        b[0x34..0x38].copy_from_slice(&(0x100u32 - 0x34).to_le_bytes());
        b[0x50..0x54].copy_from_slice(&3_579_545u32.to_le_bytes());
        b.extend_from_slice(&cmds);
        let eof = (b.len() - 4) as u32;
        b[0x04..0x08].copy_from_slice(&eof.to_le_bytes());
        b
    }

    /// Plays `file` pushed in `chunk`-byte pieces, from `at` seconds: the frames.
    fn play(file: &[u8], chunk: usize, at: f64) -> (VgmPush, Vec<f32>) {
        let mut s = VgmPush::new(at);
        let mut out = Vec::new();
        let mut buf = vec![0f32; 2 * 1024];
        for c in file.chunks(chunk) {
            s.push(c);
            loop {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
            }
        }
        s.finish();
        while !s.ended() {
            let n = s.read(&mut buf);
            out.extend_from_slice(&buf[..n]);
            assert!(n > 0, "stuck");
        }
        (s, out)
    }

    #[test]
    fn plays_its_length_at_its_pitch() {
        let (s, out) = play(&file(2), 100_000, 0.0);
        let rate = s.rate() as usize;
        assert_eq!(rate, 49_715);
        assert_eq!(out.len() / 2, s.samples() as usize);
        // the exact rate, 3579545 / 72 = 49715.9 Hz
        assert_eq!(s.samples(), 2 * 3_579_545 / 72);
        let crossings = out[..2 * rate]
            .chunks(2)
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| w[0][0] < 0.0 && w[1][0] >= 0.0)
            .count();
        assert!((436..=444).contains(&crossings), "{crossings} Hz");
    }

    #[test]
    fn small_pieces_play_the_same() {
        let f = file(1);
        assert_eq!(play(&f, 1, 0.0).1, play(&f, f.len(), 0.0).1);
        assert_eq!(play(&f, 7, 0.0).1, play(&f, 1000, 0.0).1);
    }

    #[test]
    fn a_data_block_is_skipped() {
        // a 100 KB block (samples for another chip) before the commands
        let f = file(1);
        let start = 0x100;
        let mut g = f[..start].to_vec();
        g.extend_from_slice(&[0x67, 0x66, 0x00]);
        g.extend_from_slice(&100_000u32.to_le_bytes());
        g.extend(std::iter::repeat_n(0x5a, 100_000));
        g.extend_from_slice(&f[start..]);
        let eof = (g.len() - 4) as u32;
        g[0x04..0x08].copy_from_slice(&eof.to_le_bytes());
        assert_eq!(play(&g, 4096, 0.0).1, play(&f, 4096, 0.0).1);
    }

    #[test]
    fn seeks() {
        let (s, out) = play(&file(3), 4096, 1.5);
        let at = 3 * 3_579_545 / 72 / 2;
        assert_eq!(s.first_sample(), Some(at));
        assert_eq!((out.len() / 2) as u64, s.samples() - at);
        assert!(
            out.iter().any(|v| v.abs() > 0.01),
            "the held note sounds after the seek"
        );
    }

    /// Against ymfm itself: AUDIOCORE_VGM_REF=`a.vgm=a.raw` (`:`-separated), the raw file
    /// the chip's samples (16-bit left, right) that ymfm's C++ makes driven the same way
    /// (a command runs once the chip's time reaches it). Every sample the same, the file
    /// pushed in 64 KB pieces.
    #[test]
    fn matches_ymfm_bit_for_bit() {
        let Ok(pairs) = std::env::var("AUDIOCORE_VGM_REF") else {
            return;
        };
        for pair in pairs.split(':').filter(|p| !p.is_empty()) {
            let (vgm, raw) = pair.split_once('=').expect("a.vgm=a.raw");
            let (_, out) = play(&std::fs::read(vgm).unwrap(), 65_536, 0.0);
            let want = std::fs::read(raw).unwrap();
            // the reference may run on past the piece's length
            let n = (out.len() / 2).min(want.len() / 4);
            assert!(want.len() / 4 - n < 100, "{vgm}: {n} samples played");
            // an OPL or OPL2 file plays at twice the chip's level (`Chip::generate`)
            let file = std::fs::read(vgm).unwrap();
            let level = if header(&file).is_some_and(|h| h.ymf262 > 0) {
                1.0
            } else {
                OPL2_LEVEL as f32
            };
            for (i, w) in want.as_chunks::<4>().0[..n].iter().enumerate() {
                // the chip's own samples: the output's scale undone, clamped as ymfm does
                let chip = |v: f32| ((v / GAIN / level).round() as i32).clamp(-32768, 32767);
                let l = i32::from(i16::from_le_bytes([w[0], w[1]]));
                let r = i32::from(i16::from_le_bytes([w[2], w[3]]));
                assert_eq!(
                    (chip(out[2 * i]), chip(out[2 * i + 1])),
                    (l, r),
                    "{vgm}: chip sample {i}"
                );
            }
            eprintln!("{vgm}: {n} chip samples the same");
        }
    }

    #[test]
    fn not_vgm() {
        let mut s = VgmPush::new(0.0);
        s.push(&[b'x'; 0x100]);
        s.finish();
        assert!(s.ended());
        // a VGM for a chip this engine lacks (SN76489 only)
        let mut b = file(1);
        b[0x50..0x54].copy_from_slice(&0u32.to_le_bytes());
        b[0x0c..0x10].copy_from_slice(&3_579_545u32.to_le_bytes());
        let mut s = VgmPush::new(0.0);
        s.push(&b);
        s.finish();
        assert!(s.ended());
    }
}
