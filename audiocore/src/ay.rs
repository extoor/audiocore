//! AY music (Pro Tracker 3, with TurboSound): the replayer of `pt3` driving emulated
//! AY-3-8910 chips (the `psg` crate, a port of Peter Sovietov's Ayumi), at the clock and
//! frame rate of a machine (`Machine`: a module does not say which it was written on),
//! rendered as stereo at the output's rate. The chip (`Chip`: AY or YM) and the stereo
//! layout (`Stereo`: "ABC", A left, B in the middle, C right, by default, as on most
//! Spectrum players) can change as it plays; with TurboSound every chip the same, summed.

use crate::pt3::Pt3;
use crate::tracker::{CHANNELS, ROW, STRUCK};
use psg::{ChipType, PSG};

/// The machine the music plays on: the AY's clock (the pitch) and the frame rate (the
/// tempo: the player runs once a frame).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Machine {
    /// The Pentagon, the clone most of the scene's music was written on: interrupts every
    /// 71680 T-states of 3.5 MHz (48.83 Hz), the AY at 1.75 MHz. The default.
    #[default]
    Pentagon,
    /// The Sinclair ZX Spectrum 128: 50 Hz, the AY at 1.7734 MHz.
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

    /// Where channels A, B, C sit, 0 (left) .. 1 (right).
    fn pans(self) -> [f64; 3] {
        const L: f64 = 0.15;
        const M: f64 = 0.5;
        const R: f64 = 0.85;
        match self {
            Self::Abc => [L, M, R],
            Self::Acb => [L, R, M],
            Self::Mono => [M, M, M],
        }
    }
}

/// One AY piece and its chips.
pub struct AyStream {
    pt3: Pt3,
    chips: Vec<PSG>,
    rate: u32,
    machine: Machine,
    /// Output frames per AY frame (fractional: 44100 / 50 is whole, 48000 / 50 too, but
    /// not every rate is).
    per_frame: f64,
    /// Output frames left of the current AY frame.
    left: f64,
    /// AY frames played since the start (not since a seek).
    frame: u64,
    total: u64,
    ended: bool,
    events: Vec<u32>,
}

impl AyStream {
    /// A PT3 module (with TurboSound if it has it) to play at `rate` as on `machine`,
    /// on the AY with ABC stereo (see `set_chip`, `set_stereo`); `None` if the bytes are
    /// not one.
    pub fn new(bytes: &[u8], rate: u32, machine: Machine) -> Option<Self> {
        let pt3 = Pt3::parse(bytes)?;
        let rate = rate.max(8000);
        let chips = (0..pt3.songs.len())
            .map(|_| PSG::new(machine.clock(), rate).ok())
            .collect::<Option<Vec<_>>>()?;
        let total = pt3.frames();
        let mut s = Self {
            pt3,
            chips,
            rate,
            machine,
            per_frame: f64::from(rate) / machine.frame_rate(),
            left: 0.0,
            frame: 0,
            total,
            ended: false,
            events: Vec::new(),
        };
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
            for (c, pan) in stereo.pans().iter().enumerate() {
                #[allow(clippy::cast_possible_truncation)] // 0..3
                chip.channel_mut(c as u8).set_panning(*pan, true);
            }
        }
    }

    /// AY chips (1, 2 with TurboSound, 3).
    pub fn chips(&self) -> usize {
        self.chips.len()
    }

    /// The next AY frame: every song's registers into its chip, and the channels' state
    /// for the page.
    fn next_frame(&mut self) {
        // a row event (pattern 0, the frame number as the row) marks the frames, so the
        // views keep their place; then the channels' levels
        let channels = 3 * self.pt3.songs.len();
        #[allow(clippy::cast_possible_truncation)] // masked
        self.events.push(ROW | (self.frame as u32 & 0x3FF));
        self.events
            .push(CHANNELS | u32::try_from(channels).unwrap_or(0));
        let mut levels = Vec::with_capacity(channels);
        for (song, chip) in self.pt3.songs.iter_mut().zip(&mut self.chips) {
            song.tick();
            for (r, &v) in song.regs.iter().enumerate() {
                // 13 is the envelope's shape: writing it restarts the envelope, so only
                // when the song set it (0xFF: unchanged)
                if r != 13 || v != 0xFF {
                    #[allow(clippy::cast_possible_truncation)] // 0..14
                    chip.set_register(r as u8, v);
                }
            }
            for c in 0..3 {
                levels.push(level(&song.regs, c) | if song.struck(c) { STRUCK } else { 0 });
            }
        }
        for four in levels.chunks(4) {
            let mut w = 0u32;
            for (k, &v) in four.iter().enumerate() {
                w |= u32::from(v) << (8 * k);
            }
            self.events.push(w);
        }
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
            for chip in &mut self.chips {
                let (a, b) = chip.render();
                l += a;
                r += b;
            }
            // a chip at full blast on all three channels reaches about 2.0 on a side (the
            // pan factors 0.92 + 0.71 + 0.39), 2.3 with the filter's ringing on the square
            // waves' edges; two chips twice that
            #[allow(clippy::cast_precision_loss)] // 1..3
            let gain = 0.4 / self.chips.len() as f64;
            #[allow(clippy::cast_possible_truncation)] // audio samples
            {
                dst[n] = (l * gain) as f32;
                dst[n + 1] = (r * gain) as f32;
            }
            n += 2;
            self.left -= 1.0;
        }
        n
    }

    /// Length of one pass, seconds.
    pub fn duration(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)] // hours at most
        let s = self.total as f64 / self.machine.frame_rate();
        s
    }

    /// Jumps to `seconds` (a frame boundary); returns where it landed. The songs are run
    /// from the start up to there without sound (the registers only).
    pub fn seek(&mut self, seconds: f64) -> f64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
        let target = ((seconds.max(0.0) * self.machine.frame_rate()) as u64).min(self.total);
        if target < self.frame {
            for s in &mut self.pt3.songs {
                s.restart();
            }
            self.frame = 0;
        }
        while self.frame < target {
            for s in &mut self.pt3.songs {
                s.tick();
            }
            self.frame += 1;
        }
        // the chips take the registers of the landing frame at once
        for (song, chip) in self.pt3.songs.iter().zip(&mut self.chips) {
            for (r, &v) in song.regs.iter().enumerate().take(13) {
                #[allow(clippy::cast_possible_truncation)] // 0..13
                chip.set_register(r as u8, v);
            }
        }
        self.left = 0.0;
        self.ended = false;
        self.events.clear();
        #[allow(clippy::cast_precision_loss)] // hours at most
        let at = self.frame as f64 / self.machine.frame_rate();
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

    /// Moves the events since the last call to the end of `out` (see `tracker::ROW`).
    pub fn take_events(&mut self, out: &mut Vec<u32>) {
        out.append(&mut self.events);
    }
}

/// A channel's level for the views, as the tracker views take it (0..=127 for -48..0 dB):
/// its amplitude (the AY's 16 steps are about 3 dB each), a fixed high one with the
/// envelope, nothing when the mixer lets neither tone nor noise through.
fn level(regs: &[u8; 14], c: usize) -> u8 {
    let mixer = regs[7];
    let silent = mixer & (1 << c) != 0 && mixer & (8 << c) != 0;
    let amp = regs[8 + c];
    if silent {
        0
    } else if amp & 0x10 != 0 {
        110
    } else {
        (amp & 15) * 127 / 15
    }
}
