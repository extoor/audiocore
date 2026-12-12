//! `.ay` files (ZXAYEMUL, the format of the Project AY collection): a Spectrum's own music
//! player as Z80 code with its data, run on the emulated processor (`z80`) as the format
//! describes it — memory filled (0xC9 up to 0x00FF, 0xFF up to 0x3FFF, then zeros; EI at
//! 0x0038), a little starter at 0x0000 that calls the song's INIT and then waits for each
//! interrupt (IM 2 when there is no INTERRUPT routine, else IM 1 and a call of it), the
//! data blocks loaded, the registers set from the song's HiReg/LoReg, I = 3 — an interrupt
//! every frame. The player's writes to the AY ports (0xFFFD selects a register, 0xBFFD
//! writes it) give the registers of each frame (`ay::Tune`); no patterns.
//!
//! All the header's words are big-endian; its pointers are signed and relative to where
//! they stand.

use crate::z80::{Io, Z80};

/// T-states between interrupts: 50 Hz of a 3.5 MHz Z80.
pub const FRAME: u32 = 3_500_000 / 50;

/// T-states the interrupt request stays up: an instruction ending later misses it.
const INT_LENGTH: u32 = 24;

/// A pointer of the header: where it points, if inside the file.
fn rel(b: &[u8], at: usize) -> Option<usize> {
    let v = i16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]);
    let to = at.checked_add_signed(isize::from(v))?;
    (to < b.len()).then_some(to)
}

fn word(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// A NUL-terminated string at `at` (Latin-1).
fn text(b: &[u8], at: Option<usize>) -> String {
    let Some(at) = at else { return String::new() };
    let s = &b[at..];
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len()).min(256);
    s[..end]
        .iter()
        .map(|&c| char::from(c))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The song played: the file's first song (as the header names it).
struct Song {
    data: usize,
}

fn song(b: &[u8]) -> Option<Song> {
    if b.get(..8)? != b"ZXAYEMUL" {
        return None;
    }
    let count = usize::from(*b.get(16)?) + 1;
    let first = usize::from(*b.get(17)?).min(count - 1);
    let songs = rel(b, 18)?;
    let data = rel(b, songs + 4 * first + 2)?;
    Some(Song { data })
}

/// The name of the file's first song and the file's author.
pub fn title_author(b: &[u8]) -> (String, String) {
    let name = song(b)
        .and_then(|_| rel(b, 18))
        .map(|songs| {
            let first = usize::from(b[17]).min(usize::from(b[16]));
            text(b, rel(b, songs + 4 * first))
        })
        .unwrap_or_default();
    let author = if song(b).is_some() {
        text(b, rel(b, 12))
    } else {
        String::new()
    };
    (name, author)
}

/// The AY as the ports see it: the selected register, the registers, the shape written.
#[derive(Default, Clone)]
struct Ports {
    select: u8,
    /// The registers as the processor reads them back (every write at once).
    regs: [u8; 16],
    /// The data writes of the instruction running: register, value.
    writes: Vec<(u8, u8)>,
    /// The beeper's level written by it (bit 4 of an even port), if any.
    beeper: Option<bool>,
}

impl Io for Ports {
    // the ports as a Spectrum 128 decodes them: A15 and A1 (0xFFFD selects, 0xBFFD
    // writes), the beeper on any even port
    fn input(&mut self, port: u16) -> u8 {
        if port & 0xC002 == 0xC000 {
            self.regs[usize::from(self.select & 15)]
        } else {
            0xFF
        }
    }
    fn output(&mut self, port: u16, v: u8) {
        match port & 0xC002 {
            0xC000 => self.select = v,
            0x8000 if self.select < 16 => {
                self.regs[usize::from(self.select)] = v;
                self.writes.push((self.select, v));
            }
            _ => {}
        }
        if port & 1 == 0 {
            self.beeper = Some(v & 0x10 != 0);
        }
    }
}

/// Frames between the snapshots a seek back starts from (10 s), and the most kept.
const MARK_EVERY: u64 = 500;
const MARKS: usize = 256;

/// An `.ay` song being played.
#[derive(Clone)]
pub struct Player {
    file: Vec<u8>,
    cpu: Z80,
    ports: Ports,
    started: bool,
    /// T-states run past the last frame's end (an instruction overlaps it).
    over: u32,
    /// The writes to the AY registers in the last frame: T-state in it, register,
    /// value; the beeper's changes: T-state, level.
    pub writes: Vec<(u32, u8, u8)>,
    pub beeper: Vec<(u32, bool)>,
    /// The next frame being run (`work`): its writes and changes, its T-state, whether
    /// its interrupt is still to be taken, whether it has begun; the beeper's level.
    next_writes: Vec<(u32, u8, u8)>,
    next_beeper: Vec<(u32, bool)>,
    t: u32,
    pending: bool,
    busy: bool,
    level: bool,
    pub regs: [u8; 14],
    struck: [bool; 3],
    frames: u64,
    /// Frames played since the start, and snapshots of the machine after some of them
    /// (`MARK_EVERY`): a seek back goes on from the last one before it.
    frame: u64,
    marks: Vec<(u64, Box<Player>)>,
}

impl Player {
    /// `None` if the bytes are not an `.ay` file with a song to play.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let s = song(bytes)?;
        let frames = u64::from(word(bytes, s.data + 4)?);
        rel(bytes, s.data + 10)?;
        let mut p = Self {
            file: bytes.to_vec(),
            cpu: Z80::new(),
            ports: Ports::default(),
            started: false,
            over: 0,
            writes: Vec::new(),
            beeper: Vec::new(),
            next_writes: Vec::new(),
            next_beeper: Vec::new(),
            t: 0,
            pending: false,
            busy: false,
            level: false,
            regs: [0; 14],
            struck: [false; 3],
            frames,
            frame: 0,
            marks: Vec::new(),
        };
        p.load()?;
        Some(p)
    }

    /// Frames of the song as its header says (0: not said).
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The machine as the song starts.
    fn load(&mut self) -> Option<()> {
        let b = &self.file;
        let s = song(b)?;
        let (hi, lo) = (*b.get(s.data + 8)?, *b.get(s.data + 9)?);
        let points = rel(b, s.data + 10)?;
        let stack = word(b, points)?;
        let mut init = word(b, points + 2)?;
        let interrupt = word(b, points + 4)?;
        let mut blocks = rel(b, s.data + 12);
        let cpu = &mut self.cpu;
        let mem = &mut cpu.mem;
        mem[..0x100].fill(0xC9);
        mem[0x100..0x4000].fill(0xFF);
        mem[0x4000..].fill(0);
        mem[0x38] = 0xFB;
        // the data blocks: address, length, pointer; up to an address of 0
        let mut first = None;
        while let Some(at) = blocks {
            let Some(address) = word(b, at).filter(|&a| a != 0) else {
                break;
            };
            let len = usize::from(word(b, at + 2)?);
            let Some(from) = rel(b, at + 4) else { break };
            first.get_or_insert(address);
            let a = usize::from(address);
            let len = len.min(0x10000 - a).min(b.len() - from);
            mem[a..a + len].copy_from_slice(&b[from..from + len]);
            blocks = Some(at + 6);
        }
        if init == 0 {
            init = first?;
        }
        let [ih, il] = init.to_be_bytes();
        let starter: &[u8] = if interrupt == 0 {
            &[0xF3, 0xCD, il, ih, 0xED, 0x5E, 0xFB, 0x76, 0x18, 0xFA]
        } else {
            let [th, tl] = interrupt.to_be_bytes();
            &[
                0xF3, 0xCD, il, ih, 0xED, 0x56, 0xFB, 0x76, 0xCD, tl, th, 0x18, 0xF7,
            ]
        };
        mem[..starter.len()].copy_from_slice(starter);
        let hl = u16::from_be_bytes([hi, lo]);
        for r in [&mut cpu.a, &mut cpu.b, &mut cpu.d, &mut cpu.h] {
            *r = hi;
        }
        for r in [&mut cpu.f, &mut cpu.c, &mut cpu.e, &mut cpu.l] {
            *r = lo;
        }
        cpu.alt = [hl; 4];
        cpu.ix = hl;
        cpu.iy = hl;
        cpu.sp = stack;
        cpu.pc = 0;
        cpu.i = 0;
        cpu.r = lo;
        cpu.im = 0;
        cpu.iff1 = false;
        cpu.iff2 = false;
        cpu.halted = false;
        Some(())
    }

    pub fn restart(&mut self) {
        self.cpu = Z80::new();
        self.ports = Ports::default();
        self.started = false;
        self.over = 0;
        self.writes.clear();
        self.beeper.clear();
        self.next_writes.clear();
        self.next_beeper.clear();
        self.busy = false;
        self.level = false;
        self.regs = [0; 14];
        self.struck = [false; 3];
        self.frame = 0;
        let _ = self.load();
    }

    /// Back to the last snapshot at or before frame `frame` (or the start); returns the
    /// frames played there.
    pub fn rewind(&mut self, frame: u64) -> u64 {
        let marks = std::mem::take(&mut self.marks);
        match marks.iter().rev().find(|m| m.0 <= frame) {
            Some((_, snap)) => *self = (**snap).clone(),
            None => self.restart(),
        }
        self.marks = marks;
        self.frame
    }

    /// The next frame begun: its interrupt pending (but before the first: the song's
    /// INIT runs from the start).
    fn begin(&mut self) {
        self.next_writes.clear();
        self.next_beeper.clear();
        self.t = self.over;
        self.pending = self.started;
        self.started = true;
        self.busy = true;
    }

    /// The next frame's code run up to T-state `limit` of it.
    fn run(&mut self, limit: u32) {
        let int_end = self.over + INT_LENGTH;
        while self.t < limit {
            if self.pending && self.t < int_end {
                let taken = self.cpu.interrupt();
                if taken > 0 {
                    self.pending = false;
                    self.t += taken;
                    continue;
                }
            }
            // a port write counts at the instruction's start (as the reference player
            // times it)
            let at = self.t;
            self.t += self.cpu.step(&mut self.ports);
            for (r, v) in self.ports.writes.drain(..) {
                self.next_writes.push((at, r, v));
            }
            if let Some(b) = self.ports.beeper.take()
                && b != self.level
            {
                self.level = b;
                self.next_beeper.push((at, b));
            }
        }
    }

    /// Part of the next frame ahead (`part` of it, 0..1), while this one sounds: the
    /// processor's work spread over the frame rather than all at its start.
    pub fn work(&mut self, part: f64) {
        if !self.busy {
            self.begin();
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..FRAME
        let limit = (part.clamp(0.0, 1.0) * f64::from(FRAME - 1)) as u32;
        self.run(limit);
    }

    /// One frame: an interrupt, the code up to the next (what `work` left of it).
    pub fn tick(&mut self) {
        let before = self.regs;
        if !self.busy {
            self.begin();
        }
        self.run(FRAME);
        self.busy = false;
        std::mem::swap(&mut self.writes, &mut self.next_writes);
        std::mem::swap(&mut self.beeper, &mut self.next_beeper);
        let t = self.t;
        self.over = t - FRAME;
        self.regs[13] = 0xFF;
        for &(_, r, v) in &self.writes {
            if let Some(x) = self.regs.get_mut(usize::from(r)) {
                *x = v;
            }
        }
        for c in 0..3 {
            let (old, new) = (before[8 + c] & 0x1F, self.regs[8 + c] & 0x1F);
            self.struck[c] = (old == 0 && new != 0) || (new & 0x10 != 0 && self.regs[13] != 0xFF);
        }
        self.frame += 1;
        if self.frame.is_multiple_of(MARK_EVERY)
            && self.marks.len() < MARKS
            && self.marks.last().is_none_or(|m| m.0 < self.frame)
        {
            let marks = std::mem::take(&mut self.marks);
            let snap = Box::new(self.clone());
            self.marks = marks;
            self.marks.push((self.frame, snap));
        }
    }

    pub fn struck(&self, c: usize) -> bool {
        self.struck.get(c).copied().unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `.ay` file of one song whose INIT sets register 7 and INTERRUPT counts
    /// register 0 up each frame.
    fn file(interrupt: bool) -> Vec<u8> {
        // code at 0x8000: INIT: LD BC,0xFFFD; LD A,7; OUT (C),A; LD B,0xBF; LD A,0x3E;
        // OUT (C),A; RET. INTERRUPT (0x8010): LD HL,0x8100; INC (HL); LD BC,0xFFFD;
        // XOR A; OUT (C),A; LD B,0xBF; LD A,(HL); OUT (C),A; RET
        let mut code = vec![
            0x01, 0xFD, 0xFF, 0x3E, 0x07, 0xED, 0x79, 0x06, 0xBF, 0x3E, 0x3E, 0xED, 0x79, 0xC9,
        ];
        code.resize(0x10, 0);
        code.extend_from_slice(&[
            0x21, 0x00, 0x81, 0x34, 0x01, 0xFD, 0xFF, 0xAF, 0xED, 0x79, 0x06, 0xBF, 0x7E, 0xED,
            0x79, 0xC9,
        ]);
        let mut b = b"ZXAYEMUL\x00\x00\x00\x00".to_vec();
        // author at 12, misc at 14, songs 0 / first 0, songs structure at 18
        let rel = |from: usize, to: usize| ((to as i32 - from as i32) as i16).to_be_bytes();
        // layout: 20 songs structure (4), 24 song data (14), 38 points (6), 44 blocks
        // (6 + 2 terminator), 52 strings, 64 code
        b.extend_from_slice(&rel(12, 52)); // author
        b.extend_from_slice(&rel(14, 52)); // misc
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&rel(18, 20));
        b.extend_from_slice(&rel(20, 56)); // name
        b.extend_from_slice(&rel(22, 24)); // data
        b.extend_from_slice(&[0, 1, 2, 3, 0, 100, 0, 0, 0x12, 0x34]);
        b.extend_from_slice(&rel(34, 38));
        b.extend_from_slice(&rel(36, 44));
        b.extend_from_slice(&[0xC0, 0x00, 0x80, 0x00]);
        b.extend_from_slice(&if interrupt { [0x80, 0x10] } else { [0, 0] });
        b.extend_from_slice(&[0x80, 0x00, 0, code.len() as u8]);
        b.extend_from_slice(&rel(48, 64));
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(b"Me\0\0Tune\0\0\0\0");
        assert_eq!(b.len(), 64);
        b.extend_from_slice(&code);
        b
    }

    #[test]
    fn runs_init_then_the_interrupt_every_frame() {
        let f = file(true);
        assert_eq!(title_author(&f), ("Tune".to_owned(), "Me".to_owned()));
        let mut p = Player::parse(&f).unwrap();
        assert_eq!(p.frames(), 100);
        p.tick();
        assert_eq!((p.regs[7], p.regs[0]), (0x3E, 0));
        for n in 1..=5 {
            p.tick();
            assert_eq!(p.regs[0], n);
        }
        p.restart();
        p.tick();
        p.tick();
        assert_eq!(p.regs[0], 1);
    }

    #[test]
    fn a_rewind_goes_on_as_playing_did() {
        let mut p = Player::parse(&file(true)).unwrap();
        let played: Vec<[u8; 14]> = (0..1200)
            .map(|k| {
                // work ahead as the stream does, in pieces
                p.work(f64::from(k % 7) / 7.0);
                p.tick();
                p.regs
            })
            .collect();
        assert_eq!(p.rewind(1100), 1000);
        assert_eq!(p.rewind(700), 500);
        for want in &played[500..] {
            p.tick();
            assert_eq!(&p.regs, want);
        }
        assert_eq!(p.rewind(100), 0);
        p.tick();
        assert_eq!(p.regs, played[0]);
    }

    #[test]
    fn without_interrupt_init_runs_and_im2_takes_over() {
        // no INTERRUPT: the starter waits in IM 2 (the vector at 0x03FF reads 0xFFFF:
        // a NOP there, then the starter again: INIT each frame)
        let mut p = Player::parse(&file(false)).unwrap();
        for _ in 0..3 {
            p.tick();
            assert_eq!(p.regs[7], 0x3E);
        }
    }

    #[test]
    fn broken_files() {
        assert!(Player::parse(b"ZXAYEMUL").is_none());
        let f = file(true);
        for n in [9, 17, 20, 30, 40] {
            assert!(Player::parse(&f[..n]).is_none(), "{n}");
        }
        // cut in the code: plays what there is
        let mut p = Player::parse(&f[..70]).unwrap();
        p.tick();
        let mut bad = f.clone();
        bad[18] = 0x7F; // the songs structure outside the file
        assert!(Player::parse(&bad).is_none());
    }
}
