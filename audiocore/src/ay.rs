//! AY music (Pro Tracker 3 with TurboSound, Pro Tracker 2 and 1, Sound Tracker and its
//! Sound Tracker 3 compilation, Sound Tracker Pro, SQ-Tracker, ASC Sound Master, and PSG
//! register dumps, and `.ay` files with their own Z80 player): the replayers of `pt3`,
//! `pt2`, `pt1`, `stc`, `stp`, `sqt`, `asc`, `regdump` and `ayemul` driving emulated
//! AY-3-8910 chips (the `psg` crate, a port of Peter Sovietov's Ayumi), at the clock and
//! frame rate of a machine (`Machine`: a module does not say which it was written on),
//! rendered as stereo at the output's rate. The chip (`Chip`: AY or YM) and the stereo
//! layout (`Stereo`: "ABC", A left, B in the middle, C right, by default, as on most
//! Spectrum players) can change as it plays; with TurboSound every chip the same, summed.

use crate::pt3::Pt3;
use crate::rows::{Player, Synth};

/// A piece's player for one chip: frame by frame, the AY's registers.
pub trait Tune: Send {
    /// Back to the start.
    fn restart(&mut self);
    /// One frame.
    fn tick(&mut self);
    /// The registers of the last frame (13 = 0xFF: the envelope shape not set).
    fn regs(&self) -> [u8; 14];
    /// Whether channel `c` (0..3) started a note on the last frame.
    fn struck(&self, c: usize) -> bool;
    /// The position and row that started on the last frame, if one did.
    fn started(&self) -> Option<(usize, usize)>;
    /// The rows of every position, for the pattern view.
    fn positions(&self) -> crate::aypattern::Positions;
    /// For a player writing in the middle of frames (`.ay`): the last frame's writes at
    /// their times; `None`: the registers once a frame.
    fn timed(&self) -> Option<Timed<'_>> {
        None
    }
    /// Work on the next frame ahead, `part` (0..1) of it, while this one sounds (a
    /// player with much to do a frame spreads it out).
    fn work(&mut self, _part: f64) {}
    /// Back towards frame `frame` for a seek: to the start, or (a player that keeps
    /// snapshots) to one before it; returns the frames played there.
    fn rewind(&mut self, _frame: u64) -> u64 {
        self.restart();
        0
    }
    /// The chip's clock and frames a second the file names, if it does (dumps made on a
    /// known machine): they win over the machine chosen.
    fn machine(&self) -> Option<(f64, f64)> {
        None
    }
}

/// A frame's writes at their times: the frame's length in T-states, the AY writes
/// (T-state, register, value) and the beeper's changes (T-state, level).
pub struct Timed<'a> {
    pub frame: u32,
    pub writes: &'a [(u32, u8, u8)],
    pub beeper: &'a [(u32, bool)],
}

impl Tune for crate::pt3::Song {
    fn restart(&mut self) {
        crate::pt3::Song::restart(self);
    }
    fn tick(&mut self) {
        crate::pt3::Song::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::pt3::Song::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        self.started
    }
    fn positions(&self) -> crate::aypattern::Positions {
        crate::pt3::Song::positions(self)
    }
}

impl Tune for crate::sqt::Song {
    fn restart(&mut self) {
        crate::sqt::Song::restart(self);
    }
    fn tick(&mut self) {
        crate::sqt::Song::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::sqt::Song::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        self.started
    }
    fn positions(&self) -> crate::aypattern::Positions {
        crate::sqt::Song::positions(self)
    }
}

impl Tune for crate::asc::Song {
    fn restart(&mut self) {
        crate::asc::Song::restart(self);
    }
    fn tick(&mut self) {
        crate::asc::Song::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::asc::Song::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        self.started
    }
    fn positions(&self) -> crate::aypattern::Positions {
        crate::asc::Song::positions(self)
    }
}

impl Tune for crate::ayemul::Player {
    fn restart(&mut self) {
        crate::ayemul::Player::restart(self);
    }
    fn tick(&mut self) {
        crate::ayemul::Player::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::ayemul::Player::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        None
    }
    fn positions(&self) -> crate::aypattern::Positions {
        Vec::new()
    }
    fn work(&mut self, part: f64) {
        crate::ayemul::Player::work(self, part);
    }
    fn rewind(&mut self, frame: u64) -> u64 {
        crate::ayemul::Player::rewind(self, frame)
    }
    fn timed(&self) -> Option<Timed<'_>> {
        Some(Timed {
            frame: crate::ayemul::FRAME,
            writes: &self.writes,
            beeper: &self.beeper,
        })
    }
}

impl Tune for crate::regdump::Song {
    fn restart(&mut self) {
        crate::regdump::Song::restart(self);
    }
    fn tick(&mut self) {
        crate::regdump::Song::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::regdump::Song::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        None
    }
    fn positions(&self) -> crate::aypattern::Positions {
        Vec::new()
    }
}

impl Tune for crate::framedump::Dump {
    fn restart(&mut self) {
        crate::framedump::Dump::restart(self);
    }
    fn tick(&mut self) {
        crate::framedump::Dump::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        crate::framedump::Dump::struck(self, c)
    }
    fn started(&self) -> Option<(usize, usize)> {
        None
    }
    fn positions(&self) -> crate::aypattern::Positions {
        Vec::new()
    }
    fn machine(&self) -> Option<(f64, f64)> {
        Some((self.clock, self.rate))
    }
}

impl<S: Synth + Send> Tune for Player<S> {
    fn restart(&mut self) {
        Player::restart(self);
    }
    fn tick(&mut self) {
        Player::tick(self);
    }
    fn regs(&self) -> [u8; 14] {
        self.regs
    }
    fn struck(&self, c: usize) -> bool {
        self.struck.get(c).copied().unwrap_or(false)
    }
    fn started(&self) -> Option<(usize, usize)> {
        self.started
    }
    fn positions(&self) -> crate::aypattern::Positions {
        Player::positions(self)
    }
}

/// The format of an AY piece: Pro Tracker 3 says so in its first bytes; the others don't,
/// so the file's name tells (`from_extension`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pt3,
    Pt2,
    Stc,
    Stp,
    St3,
    Pt1,
    Sqt,
    Asc,
    /// A dump of the registers (`regdump`).
    Psg,
    /// A Spectrum's own player as Z80 code (`ayemul`).
    Ay,
    /// Dumps of whole frames (`framedump`): YM (ST-Sound), VTX (Vortex), AYC (Amstrad CPC).
    Ym,
    Vtx,
    Ayc,
    /// Sound Tracker 1.x's own files (not compiled).
    St1,
    /// ASC Sound Master 0.x.
    As0,
}

impl Format {
    /// From a file's extension (any case); `None` if not an AY format.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "pt3" | "ts" => Some(Self::Pt3),
            "pt2" => Some(Self::Pt2),
            "stc" => Some(Self::Stc),
            "stp" => Some(Self::Stp),
            "st3" => Some(Self::St3),
            "pt1" => Some(Self::Pt1),
            "sqt" => Some(Self::Sqt),
            "asc" => Some(Self::Asc),
            "psg" => Some(Self::Psg),
            "ay" => Some(Self::Ay),
            "ym" => Some(Self::Ym),
            "vtx" => Some(Self::Vtx),
            "ayc" => Some(Self::Ayc),
            "st1" => Some(Self::St1),
            "as0" => Some(Self::As0),
            _ => None,
        }
    }

    /// Its short name, as the catalog shows it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pt3 => "PT3",
            Self::Pt2 => "PT2",
            Self::Stc => "STC",
            Self::Stp => "STP",
            Self::St3 => "ST3",
            Self::Pt1 => "PT1",
            Self::Sqt => "SQT",
            Self::Asc => "ASC",
            Self::Psg => "PSG",
            Self::Ay => "AY",
            Self::Ym => "YM",
            Self::Vtx => "VTX",
            Self::Ayc => "AYC",
            Self::St1 => "ST1",
            Self::As0 => "AS0",
        }
    }

    /// The piece's name from its header, where the format has one (else empty).
    pub fn title(self, bytes: &[u8]) -> String {
        match self {
            Self::Pt3 => crate::pt3::Pt3::title_author(bytes).0,
            Self::Pt2 => crate::pt2::title(bytes),
            Self::Stc => String::new(),
            Self::Stp => crate::stp::title(bytes).unwrap_or_default(),
            Self::St3 => crate::stc::st3_title(bytes).unwrap_or_default(),
            Self::Pt1 => crate::pt1::title(bytes).unwrap_or_default(),
            Self::Sqt => String::new(),
            Self::Asc => crate::asc::title_author(bytes).0,
            Self::Psg => String::new(),
            Self::Ay => crate::ayemul::title_author(bytes).0,
            Self::Ym | Self::Vtx | Self::Ayc => {
                self.dump(bytes).map(|d| d.title).unwrap_or_default()
            }
            Self::St1 => String::new(),
            Self::As0 => crate::asc::v0_as_v1(bytes)
                .map(|b| crate::asc::title_author(&b).0)
                .unwrap_or_default(),
        }
    }

    /// The author from the header, where the format has one (`.ay`, ASC, YM, VTX).
    pub fn author(self, bytes: &[u8]) -> String {
        match self {
            Self::Asc => crate::asc::title_author(bytes).1,
            Self::Ay => crate::ayemul::title_author(bytes).1,
            Self::As0 => crate::asc::v0_as_v1(bytes)
                .map(|b| crate::asc::title_author(&b).1)
                .unwrap_or_default(),
            Self::Ym | Self::Vtx | Self::Ayc => {
                self.dump(bytes).map(|d| d.author).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    fn dump(self, bytes: &[u8]) -> Option<crate::framedump::Dump> {
        let kind = match self {
            Self::Ym => crate::framedump::Kind::Ym,
            Self::Vtx => crate::framedump::Kind::Vtx,
            _ => crate::framedump::Kind::Ayc,
        };
        crate::framedump::Dump::parse(bytes, kind)
    }

    /// From its number in the WebAssembly interface (1 PT2, 2 STC, 3 STP, 4 ST3, 5 PT1, 6 SQT,
    /// 7 ASC, 9 PSG, 10 AY, 11 YM, 12 VTX, 13 AYC, 14 ST1, 15 AS0; else PT3).
    pub fn from_index(i: u32) -> Self {
        match i {
            1 => Self::Pt2,
            2 => Self::Stc,
            3 => Self::Stp,
            4 => Self::St3,
            5 => Self::Pt1,
            6 => Self::Sqt,
            7 => Self::Asc,
            9 => Self::Psg,
            10 => Self::Ay,
            11 => Self::Ym,
            12 => Self::Vtx,
            13 => Self::Ayc,
            14 => Self::St1,
            15 => Self::As0,
            _ => Self::Pt3,
        }
    }
}

/// The modules of a file, one per AY chip: TurboSound puts them one after another, their
/// sizes in a footer ".. type size type size 02TS" (16 bytes; 22 for three with 03TS);
/// any other file is one module. `None` if the footer's sizes do not fit the file.
pub fn turbosound_parts(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let footer = |at: usize| -> Option<usize> {
        let i = bytes.len().checked_sub(at)?;
        Some(usize::from(u16::from_le_bytes([
            *bytes.get(i)?,
            *bytes.get(i + 1)?,
        ])))
    };
    Some(if bytes.ends_with(b"02TS") {
        let (s1, s2) = (footer(12)?, footer(6)?);
        vec![bytes.get(..s1)?, bytes.get(s1..s1 + s2)?]
    } else if bytes.ends_with(b"03TS") {
        let (s0, s1, s2) = (footer(18)?, footer(12)?, footer(6)?);
        vec![
            bytes.get(..s0)?,
            bytes.get(s0..s0 + s1)?,
            bytes.get(s0 + s1..s0 + s1 + s2)?,
        ]
    } else {
        vec![bytes]
    })
}

/// The players of a piece (one per chip) and its length in frames; `None` if the bytes
/// are not a piece of that format.
pub fn load(bytes: &[u8], format: Format) -> Option<(Vec<Box<dyn Tune>>, u64)> {
    match format {
        Format::Pt3 => {
            let pt3 = Pt3::parse(bytes)?;
            let frames = pt3.frames();
            let tunes = pt3
                .songs
                .into_iter()
                .map(|s| Box::new(s) as Box<dyn Tune>)
                .collect();
            Some((tunes, frames))
        }
        Format::Pt2 => {
            let mut p = crate::pt2::parse(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::Stc => {
            let mut p = crate::stc::parse(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::Stp => {
            let mut p = crate::stp::parse(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::St3 => {
            let mut p = crate::stc::parse_st3(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::Pt1 => {
            let mut p = crate::pt1::parse(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::Sqt => {
            let songs = crate::sqt::parse(bytes)?;
            let frames = crate::sqt::frames(&songs);
            let tunes = songs
                .into_iter()
                .map(|s| Box::new(s) as Box<dyn Tune>)
                .collect();
            Some((tunes, frames))
        }
        Format::Asc => {
            let s = crate::asc::Song::parse(bytes)?;
            let frames = s.frames();
            Some((vec![Box::new(s)], frames))
        }
        Format::Psg => {
            let s = crate::regdump::Song::parse(bytes)?;
            Some((vec![Box::new(s)], crate::regdump::Song::frames(bytes)))
        }
        Format::Ay => {
            let p = crate::ayemul::Player::parse(bytes)?;
            // a song without a length: three minutes
            let frames = match p.frames() {
                0 => 9000,
                n => n,
            };
            Some((vec![Box::new(p)], frames))
        }
        Format::As0 => {
            let s = crate::asc::Song::parse_v0(bytes)?;
            let frames = s.frames();
            Some((vec![Box::new(s)], frames))
        }
        Format::St1 => {
            let mut p = crate::stc::parse_st1(bytes)?;
            let frames = p.frames();
            Some((vec![Box::new(p)], frames))
        }
        Format::Ym | Format::Vtx | Format::Ayc => {
            let d = format.dump(bytes)?;
            let frames = d.frames();
            Some((vec![Box::new(d)], frames))
        }
    }
}
use crate::aypattern::Patterns;
use crate::events::{CHANNELS, ROW, STRUCK};
use crate::psg::{ChipType, PSG};

/// Event word: `REGS | chips`, then the chips' registers 0..=13 of the frame, 14 bytes a
/// chip, four to a word, low byte first (13 is 0xFF when the shape was not written: a
/// write restarts the envelope). After `CHANNELS`, every AY frame.
pub const REGS: u32 = 3 << 28;

/// The machine the music plays on: the AY's clock (the pitch) and the frame rate (the
/// tempo: the player runs once a frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Machine {
    /// The Pentagon, the clone most of the scene's music was written on: interrupts every
    /// 71680 T-states of 3.5 MHz (48.83 Hz), the AY at 1.75 MHz.
    Pentagon,
    /// The Sinclair ZX Spectrum 128: 50 Hz, the AY at 1.7734 MHz. The default.
    #[default]
    Spectrum128,
}

impl Machine {
    /// From its number in the WebAssembly interface (0 Pentagon, 1 Spectrum 128).
    pub fn from_index(i: u32) -> Self {
        if i == 1 {
            Self::Spectrum128
        } else {
            Self::Pentagon
        }
    }

    pub fn clock(self) -> f64 {
        match self {
            Self::Pentagon => 1_750_000.0,
            Self::Spectrum128 => 1_773_400.0,
        }
    }

    /// Frames a second.
    pub fn frame_rate(self) -> f64 {
        match self {
            Self::Pentagon => 3_500_000.0 / 71_680.0,
            Self::Spectrum128 => 50.0,
        }
    }
}

/// The sound chip: the AY-3-8910 or its Yamaha clone, the YM2149, whose envelope has 32
/// steps instead of 16 (smoother envelopes and "buzzer" basses); notes and tempo are the
/// same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Chip {
    #[default]
    Ay,
    Ym,
}

impl Chip {
    /// From its number in the WebAssembly interface (0 AY, 1 YM).
    pub fn from_index(i: u32) -> Self {
        if i == 1 { Self::Ym } else { Self::Ay }
    }

    fn kind(self) -> ChipType {
        match self {
            Self::Ay => ChipType::AY,
            Self::Ym => ChipType::YM,
        }
    }
}

/// The stereo layout: which channels are heard left, in the middle and right ("ABC", the
/// Spectrum players' usual one, or "ACB"), or every channel in the middle (mono).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stereo {
    #[default]
    Abc,
    Acb,
    Mono,
}

impl Stereo {
    /// From its number in the WebAssembly interface (0 ABC, 1 ACB, 2 mono).
    pub fn from_index(i: u32) -> Self {
        [Self::Abc, Self::Acb, Self::Mono]
            .get(i as usize)
            .copied()
            .unwrap_or_default()
    }

    /// The gains of channels A, B, C on the left and the right: the side
    /// channels all on their side, the middle one at 60% on both; mono keeps a side's sum.
    fn gains(self) -> [(f64, f64); 3] {
        const L: (f64, f64) = (1.0, 0.0);
        const M: (f64, f64) = (0.6, 0.6);
        const R: (f64, f64) = (0.0, 1.0);
        const MONO: (f64, f64) = (1.6 / 3.0, 1.6 / 3.0);
        match self {
            Self::Abc => [L, M, R],
            Self::Acb => [L, R, M],
            Self::Mono => [MONO; 3],
        }
    }
}

/// Bytes into event words, four to a word, low byte first.
fn pack(events: &mut Vec<u32>, bytes: &[u8]) {
    for four in bytes.chunks(4) {
        let mut w = 0u32;
        for (k, &v) in four.iter().enumerate() {
            w |= u32::from(v) << (8 * k);
        }
        events.push(w);
    }
}

/// The beeper's level when high, against the AY output's scale.
const BEEPER: f64 = 1.0 / 6.0;

/// One AY piece and its chips.
pub struct AyStream {
    tunes: Vec<Box<dyn Tune>>,
    chips: Vec<PSG>,
    rate: u32,
    machine: Machine,
    /// Frames a second: the machine's, or the dump's own.
    frame_rate: f64,
    /// Output frames per AY frame (fractional: 44100 / 50 is whole, 48000 / 50 too, but
    /// not every rate is).
    per_frame: f64,
    /// Output frames left of the current AY frame.
    left: f64,
    /// Timed writes (`Tune::timed`) still to come in this frame, a queue a chip: the
    /// output frame in it, register, value; the beeper's changes; the output frame of
    /// the frame being made; the beeper's level and its high-pass state.
    queue: Vec<std::collections::VecDeque<(f64, u8, u8)>>,
    beeps: std::collections::VecDeque<(f64, bool)>,
    pos: f64,
    beep: bool,
    beep_hp: (f64, f64),
    /// AY frames played since the start (not since a seek).
    frame: u64,
    total: u64,
    ended: bool,
    events: Vec<u32>,
    /// The pattern view's bytes (`aypattern::Patterns::to_bytes`), and its pattern at
    /// each position.
    patterns: Vec<u8>,
    orders: Vec<u8>,
    /// The position and row the first chip plays.
    at: (usize, usize),
}

impl AyStream {
    /// A PT3 module (with TurboSound if it has it) to play at `rate` as on `machine`,
    /// on the AY with ABC stereo (see `set_chip`, `set_stereo`); `None` if the bytes are
    /// not one.
    pub fn new(bytes: &[u8], rate: u32, machine: Machine) -> Option<Self> {
        Self::with_format(bytes, rate, machine, Format::Pt3)
    }

    /// The same for a piece of `format` (PT3 and PSG are always tried first: they say what
    /// they are).
    pub fn with_format(bytes: &[u8], rate: u32, machine: Machine, format: Format) -> Option<Self> {
        let format = if bytes.starts_with(b"PSG\x1a") {
            Format::Psg
        } else if bytes.starts_with(b"ZXAYEMUL") {
            Format::Ay
        } else if crate::framedump::is_ym(bytes) {
            Format::Ym
        } else {
            format
        };
        let (tunes, total) = load(bytes, Format::Pt3).or_else(|| match format {
            Format::Pt3 => None,
            f => load(bytes, f),
        })?;
        let rate = rate.max(8000);
        // a dump's own machine, else the one chosen
        let (clock, frame_rate) = tunes
            .first()
            .and_then(|t| t.machine())
            .unwrap_or((machine.clock(), machine.frame_rate()));
        let chips = (0..tunes.len())
            .map(|_| PSG::new(clock, rate))
            .collect::<Option<Vec<_>>>()?;
        let mut s = Self {
            tunes,
            chips,
            rate,
            machine,
            frame_rate,
            per_frame: f64::from(rate) / frame_rate,
            left: 0.0,
            queue: Vec::new(),
            beeps: std::collections::VecDeque::new(),
            pos: 0.0,
            beep: false,
            beep_hp: (0.0, 0.0),
            frame: 0,
            total,
            ended: false,
            events: Vec::new(),
            patterns: Vec::new(),
            orders: Vec::new(),
            at: (0, 0),
        };
        let positions: Vec<_> = s.tunes.iter().map(|t| t.positions()).collect();
        let view = Patterns::new(&positions);
        s.patterns = view.to_bytes();
        s.orders = view.orders;
        s.set_chip(Chip::default());
        s.set_stereo(Stereo::default());
        Some(s)
    }

    /// The chips' kind, at once (the sound changes as it plays).
    pub fn set_chip(&mut self, chip: Chip) {
        for c in &mut self.chips {
            c.set_chip_type(chip.kind());
        }
    }

    /// The stereo layout, at once.
    pub fn set_stereo(&mut self, stereo: Stereo) {
        for chip in &mut self.chips {
            for (c, &(l, r)) in stereo.gains().iter().enumerate() {
                #[allow(clippy::cast_possible_truncation)] // 0..3
                chip.channel_mut(c as u8).set_gains(l, r);
            }
        }
    }

    /// The patterns in the page's byte form (`aypattern::Patterns::to_bytes`).
    pub fn patterns(&self) -> &[u8] {
        &self.patterns
    }

    /// Every song a frame on; where the first one is.
    fn tick(&mut self) {
        for s in &mut self.tunes {
            s.tick();
        }
        if let Some(at) = self.tunes.first().and_then(|t| t.started()) {
            self.at = at;
        }
    }

    /// AY chips (1, 2 with TurboSound, 3).
    pub fn chips(&self) -> usize {
        self.chips.len()
    }

    /// The next AY frame: every song's registers into its chip, and the channels' state
    /// for the page.
    fn next_frame(&mut self) {
        self.tick();
        // the row playing (`ROW | pattern << 10 | row`: the view's pattern at the first
        // chip's position), every frame, so the views keep their place; then the
        // channels' levels
        let channels = 3 * self.tunes.len();
        let (position, row) = self.at;
        let pattern = u32::from(self.orders.get(position).copied().unwrap_or(0));
        #[allow(clippy::cast_possible_truncation)] // masked to its field
        self.events
            .push(ROW | (pattern << 10) | (row as u32 & 0x3FF));
        self.events
            .push(CHANNELS | u32::try_from(channels).unwrap_or(0));
        let mut levels = Vec::with_capacity(channels);
        let mut all = Vec::with_capacity(14 * self.tunes.len());
        self.queue.resize_with(self.chips.len(), Default::default);
        self.pos = 0.0;
        for (i, (song, chip)) in self.tunes.iter().zip(&mut self.chips).enumerate() {
            let regs = song.regs();
            all.extend_from_slice(&regs);
            if let Some(timed) = song.timed() {
                // what the last frame left (its rounding) at once, then this frame's
                // writes at their places in it
                for (_, r, v) in self.queue[i].drain(..) {
                    chip.set_register(r, v);
                }
                let at = |t: u32| f64::from(t) / f64::from(timed.frame) * self.per_frame;
                self.queue[i].extend(timed.writes.iter().map(|&(t, r, v)| (at(t), r, v)));
                if let Some(&(_, b)) = self.beeps.back() {
                    self.beep = b;
                }
                self.beeps.clear();
                self.beeps
                    .extend(timed.beeper.iter().map(|&(t, b)| (at(t), b)));
                for c in 0..3 {
                    levels.push(level(&regs, c) | if song.struck(c) { STRUCK } else { 0 });
                }
                continue;
            }
            for (r, &v) in regs.iter().enumerate() {
                // 13 is the envelope's shape: writing it restarts the envelope, so only
                // when the song set it (0xFF: unchanged)
                if r != 13 || v != 0xFF {
                    #[allow(clippy::cast_possible_truncation)] // 0..14
                    chip.set_register(r as u8, v);
                }
            }
            for c in 0..3 {
                levels.push(level(&regs, c) | if song.struck(c) { STRUCK } else { 0 });
            }
        }
        pack(&mut self.events, &levels);
        self.events
            .push(REGS | u32::try_from(self.tunes.len()).unwrap_or(0));
        pack(&mut self.events, &all);
        if self.events.len() > 1 << 16 {
            self.events.clear();
        }
        self.frame += 1;
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst` (whole frames);
    /// returns how many. Fewer than asked: the song has ended (one pass, no loop).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut n = 0;
        while n + 2 <= dst.len() && !self.ended {
            if self.left <= 0.0 {
                if self.frame >= self.total {
                    self.ended = true;
                    break;
                }
                self.next_frame();
                self.left += self.per_frame;
            }
            let (mut l, mut r) = (0.0, 0.0);
            for (i, chip) in self.chips.iter_mut().enumerate() {
                if let Some(q) = self.queue.get_mut(i) {
                    while q.front().is_some_and(|w| w.0 <= self.pos) {
                        let (_, reg, v) = q.pop_front().unwrap_or_default();
                        chip.set_register(reg, v);
                    }
                }
                let (a, b) = chip.render();
                l += a;
                r += b;
            }
            // a chip at full blast on all three channels reaches 1.6 on a side (the gains
            // 1 + 0.6), 1.9 with the filters' ringing on the square waves' edges; two chips
            // twice that
            #[allow(clippy::cast_precision_loss)] // 1..3
            let gain = 0.48 / self.chips.len() as f64;
            let beeper = self.beeper();
            #[allow(clippy::cast_possible_truncation)] // audio samples
            {
                dst[n] = (l * gain + beeper) as f32;
                dst[n + 1] = (r * gain + beeper) as f32;
            }
            n += 2;
            self.left -= 1.0;
            self.pos += 1.0;
        }
        if !self.ended {
            let part = self.pos / self.per_frame;
            for t in &mut self.tunes {
                t.work(part);
            }
        }
        n
    }

    /// The beeper in this output frame: the share of it the level was high, at
    /// `BEEPER` against the AY's scale, without its constant part (a high-pass at 5 Hz).
    fn beeper(&mut self) -> f64 {
        if self.beeps.is_empty() && !self.beep && self.beep_hp == (0.0, 0.0) {
            return 0.0;
        }
        let (start, end) = (self.pos, self.pos + 1.0);
        let (mut high, mut at) = (0.0, start);
        while let Some(&(t, b)) = self.beeps.front() {
            if t >= end {
                break;
            }
            let t = t.max(start);
            if self.beep {
                high += t - at;
            }
            at = t;
            self.beep = b;
            self.beeps.pop_front();
        }
        if self.beep {
            high += end - at;
        }
        let x = high * BEEPER;
        let k = 1.0 - 2.0 * std::f64::consts::PI * 5.0 / f64::from(self.rate);
        let (px, py) = self.beep_hp;
        let y = x - px + k * py;
        self.beep_hp = if y.abs() < 1e-9 && x == 0.0 {
            (0.0, 0.0)
        } else {
            (x, y)
        };
        y
    }

    /// Length of one pass, seconds.
    pub fn duration(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)] // hours at most
        let s = self.total as f64 / self.frame_rate;
        s
    }

    /// Jumps to `seconds` (a frame boundary); returns where it landed. The songs are run
    /// from the start up to there without sound (the registers only).
    pub fn seek(&mut self, seconds: f64) -> f64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
        let target = ((seconds.max(0.0) * self.frame_rate) as u64).min(self.total);
        if target < self.frame {
            let back: Vec<u64> = self.tunes.iter_mut().map(|s| s.rewind(target)).collect();
            // the songs all at one frame (a snapshot each), or all from the start
            self.frame = if back.windows(2).all(|w| w[0] == w[1]) {
                back.first().copied().unwrap_or(0)
            } else {
                for s in &mut self.tunes {
                    s.restart();
                }
                0
            };
            self.at = (0, 0);
        }
        while self.frame < target {
            self.tick();
            self.frame += 1;
        }
        // the chips take the registers of the landing frame at once
        for (song, chip) in self.tunes.iter().zip(&mut self.chips) {
            for (r, &v) in song.regs().iter().enumerate().take(13) {
                #[allow(clippy::cast_possible_truncation)] // 0..13
                chip.set_register(r as u8, v);
            }
        }
        self.left = 0.0;
        self.ended = false;
        self.events.clear();
        for q in &mut self.queue {
            q.clear();
        }
        self.beeps.clear();
        self.beep = false;
        #[allow(clippy::cast_precision_loss)] // hours at most
        let at = self.frame as f64 / self.frame_rate;
        at
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn machine(&self) -> Machine {
        self.machine
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Moves the events since the last call to the end of `out` (see `events::ROW`).
    pub fn take_events(&mut self, out: &mut Vec<u32>) {
        out.append(&mut self.events);
    }
}

/// A channel's level for the views, as the tracker views take it (0..=127 for -48..0 dB):
/// its amplitude (the AY's 16 steps are about 3 dB each), a fixed high one with the
/// envelope, nothing when the mixer lets neither tone nor noise through and there is no
/// envelope (with one the channel sounds all the same: the "buzzer", the envelope's own
/// wave, has the tone off).
fn level(regs: &[u8; 14], c: usize) -> u8 {
    let mixer = regs[7];
    let amp = regs[8 + c];
    let silent = mixer & (1 << c) != 0 && mixer & (8 << c) != 0 && amp & 0x10 == 0;
    if silent {
        0
    } else if amp & 0x10 != 0 {
        110
    } else {
        // in 16 bits: 15 × 127 does not fit a byte
        u8::try_from(u16::from(amp & 15) * 127 / 15).unwrap_or(127)
    }
}

#[cfg(test)]
mod tests {
    use super::level;

    #[test]
    fn levels() {
        let mut regs = [0u8; 14];
        regs[7] = 0b11_1111; // tone and noise off everywhere
        regs[8] = 15;
        assert_eq!(level(&regs, 0), 0, "a fixed level, nothing let through");
        regs[8] = 0x10;
        assert_eq!(level(&regs, 0), 110, "the envelope alone: a buzzer");
        regs[7] = 0b11_1110;
        regs[8] = 15;
        assert_eq!(level(&regs, 0), 127);
        regs[8] = 0;
        assert_eq!(level(&regs, 0), 0);
    }
}
