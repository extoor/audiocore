//! The Philips SAA1099 (the SAM Coupé's sound chip, 8 MHz): six square-wave tone
//! generators, two noise generators, two envelope generators, stereo amplitudes.
//!
//! How the chip behaves follows SAASound by Dave Hooper and Simon Owen (commit
//! 3d92322 of github.com/stripwax/SAASound), whose behaviour was measured on real chips:
//! a new frequency takes effect when the generator's half wave ends (an offset alone one
//! half wave later still), the envelope's new shape at the end of its waveform, noise
//! from an 18-bit LFSR, and a channel under an envelope plays the envelope where its tone
//! is low. Written anew in Rust here, ticking on a fixed clock instead of the output's.
//!
//! SAASound's license (BSD 3-Clause), as it requires:
//!
//! Copyright (c) 1998-2004, Dave Hooper <dave@beermex.com>
//! Copyright (c) 2004-2025, Dave Hooper <dave@beermex.com> + Simon Owen <simon@simonowen.com>
//! All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without
//! modification, are permitted provided that the following conditions are met:
//!
//! - Redistributions of source code must retain the above copyright notice, this
//!   list of conditions and the following disclaimer.
//!
//! - Redistributions in binary form must reproduce the above copyright notice,
//!   this list of conditions and the following disclaimer in the documentation
//!   and/or other materials provided with the distribution.
//!
//! - Neither the name Dave Hooper nor the names of its contributors may
//!   be used to endorse or promote products derived from this software without
//!   specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
//! ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
//! WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//! DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE LIABLE FOR
//! ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
//! (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
//! LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
//! ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
//! (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
//! SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

/// The SAM Coupé's clock of the chip.
pub const CLOCK: u32 = 8_000_000;
/// Clocks a tick: the generators move on this grid (250 kHz).
const TICK: i32 = 32;
/// Ticks an output sample: their mean is the sample (31 250 Hz).
const TICKS: u32 = 8;

/// One tone generator: a square wave whose half period is `(511 - offset) << (8 - octave)`
/// clocks.
#[derive(Debug, Clone, Copy)]
struct Tone {
    left: i32,
    level: u8,
    offset: u8,
    octave: u8,
    next_offset: u8,
    next_octave: u8,
    /// New data waits for the half wave's end.
    pending: bool,
    /// An offset written with the octave unchanged waits one half wave more.
    hold_offset: bool,
}

impl Tone {
    fn new() -> Self {
        Self {
            left: 511 << 8,
            level: 1,
            offset: 0,
            octave: 0,
            next_offset: 0,
            next_octave: 0,
            pending: false,
            hold_offset: false,
        }
    }

    fn half(&self) -> i32 {
        (511 - i32::from(self.offset)) << (8 - self.octave)
    }

    fn set_offset(&mut self, v: u8) {
        self.next_offset = v;
        self.pending = true;
        if self.next_octave == self.octave {
            self.hold_offset = true;
        }
    }

    fn set_octave(&mut self, v: u8) {
        self.next_octave = v & 7;
        self.pending = true;
        self.hold_offset = false;
    }

    /// The half wave ended: what was written takes effect.
    fn update(&mut self) {
        if !self.pending {
            return;
        }
        self.octave = self.next_octave;
        if !self.hold_offset {
            self.offset = self.next_offset;
            self.pending = false;
        }
        self.hold_offset = false;
    }

    /// Moves a tick on; how many times the level flipped.
    fn tick(&mut self) -> u32 {
        self.left -= TICK;
        let mut flips = 0;
        while self.left <= 0 {
            self.level ^= 1;
            self.update();
            self.left += self.half();
            flips += 1;
        }
        flips
    }
}

/// A noise generator: an 18-bit LFSR stepped at 31.25, 15.6 or 7.8 kHz, or by a tone
/// generator's flips (source 3).
#[derive(Debug, Clone, Copy)]
struct Noise {
    left: i32,
    source: u8,
    lfsr: u32,
}

impl Noise {
    fn step(&mut self) {
        self.lfsr = if self.lfsr & 1 != 0 {
            (self.lfsr >> 1) ^ 0x20400
        } else {
            self.lfsr >> 1
        };
    }

    fn tick(&mut self) {
        if self.source == 3 {
            return;
        }
        self.left -= TICK;
        while self.left <= 0 {
            self.step();
            self.left += 256 << self.source;
        }
    }

    fn level(&self) -> u8 {
        (self.lfsr & 1) as u8
    }
}

/// An envelope's shapes: the phases (16 steps each) and whether it repeats.
const SHAPES: [(u8, bool); 8] = [
    (1, false), // zero
    (1, true),  // maximum
    (1, false), // single decay
    (1, true),  // repetitive decay
    (2, false), // single triangle
    (2, true),  // repetitive triangle
    (1, false), // single attack
    (1, true),  // repetitive attack
];

/// The level of a shape at a phase and step (4-bit).
fn shape_level(shape: u8, phase: u8, step: u8) -> u8 {
    match (shape, phase) {
        (1, _) => 15,
        (2 | 3, 0) => 15 - step,
        (4 | 5, 0) | (6 | 7, 0) => step,
        (4 | 5, 1) => 15 - step,
        _ => 0,
    }
}

/// An envelope generator: shapes channel 2's (or 5's) amplitude, clocked by tone
/// generator 1 (or 4) or by writes of its register's address.
#[derive(Debug, Clone, Copy, Default)]
struct Envelope {
    enabled: bool,
    external: bool,
    invert: bool,
    /// 1: 4-bit steps, 2: 3-bit.
    resolution: u8,
    shape: u8,
    phases: u8,
    looping: bool,
    phase: u8,
    step: u8,
    ended: bool,
    next: Option<u8>,
    left: u8,
    right: u8,
}

impl Envelope {
    fn new() -> Self {
        let mut e = Self {
            resolution: 1,
            ended: true,
            ..Self::default()
        };
        e.load(0);
        e
    }

    fn write(&mut self, data: u8) {
        let enabled = data & 0x80 != 0;
        if !enabled && !self.enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.ended = true;
            return;
        }
        let resolution = if data & 0x10 != 0 { 2 } else { 1 };
        if self.resolution == 1 && resolution == 2 {
            self.step &= 0x0e;
        } else if self.resolution == 2 && resolution == 1 {
            self.step |= 1;
        }
        self.resolution = resolution;
        if self.ended {
            self.load(data);
            self.next = None;
        } else {
            self.levels();
            self.next = Some(data);
        }
    }

    fn load(&mut self, data: u8) {
        self.phase = 0;
        self.step = 0;
        self.shape = (data >> 1) & 7;
        (self.phases, self.looping) = SHAPES[usize::from(self.shape)];
        self.invert = data & 1 != 0;
        self.external = data & 0x20 != 0;
        self.resolution = if data & 0x10 != 0 { 2 } else { 1 };
        self.enabled = data & 0x80 != 0;
        self.ended = !self.enabled;
        self.levels();
    }

    fn clock(&mut self, external: bool) {
        if self.enabled && self.external == external {
            self.tick();
        }
    }

    fn tick(&mut self) {
        if !self.enabled {
            self.ended = true;
            self.phase = 0;
            self.step = 0;
            return;
        }
        if self.ended {
            return;
        }
        self.step += self.resolution;
        let mut take = false;
        if self.step >= 16 {
            self.phase += 1;
            if self.phase == self.phases {
                if self.looping {
                    self.ended = false;
                    self.phase = 0;
                    self.step -= 16;
                } else {
                    self.ended = true;
                }
                take = true;
            } else {
                self.ended = false;
                self.step -= 16;
            }
        } else {
            self.ended = false;
        }
        match self.next {
            Some(data) if take => {
                self.next = None;
                self.load(data);
            }
            _ => self.levels(),
        }
    }

    fn levels(&mut self) {
        let mut l = if self.ended && !self.looping {
            0
        } else {
            shape_level(self.shape, self.phase, self.step.min(15))
        };
        let top = if self.resolution == 2 {
            l &= 0x0e;
            14
        } else {
            15
        };
        self.left = l;
        self.right = if self.invert { top - l } else { l };
    }
}

/// An amplitude under an envelope: (amplitude / 2) × envelope, as the chip mixes it.
const ENVELOPED: [[u8; 16]; 8] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [0, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18, 20, 21, 23],
    [0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30],
    [0, 3, 5, 8, 10, 13, 15, 18, 20, 23, 25, 28, 30, 33, 35, 38],
    [0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36, 39, 42, 45],
    [0, 4, 7, 11, 14, 18, 21, 25, 28, 32, 35, 39, 42, 46, 49, 53],
];

/// The chip.
#[derive(Debug, Clone)]
pub struct Saa1099 {
    tones: [Tone; 6],
    noise: [Noise; 2],
    env: [Envelope; 2],
    amp: [u8; 6],
    tone_on: u8,
    noise_on: u8,
    enabled: bool,
    sync: bool,
}

impl Default for Saa1099 {
    fn default() -> Self {
        Self::new()
    }
}

impl Saa1099 {
    pub fn new() -> Self {
        Self {
            tones: [Tone::new(); 6],
            noise: [Noise {
                left: 256,
                source: 0,
                lfsr: 0xffff_ffff,
            }; 2],
            env: [Envelope::new(); 2],
            amp: [0; 6],
            tone_on: 0,
            noise_on: 0,
            enabled: false,
            sync: false,
        }
    }

    /// The rate of [`Self::generate`]'s samples.
    pub fn sample_rate() -> u32 {
        CLOCK / (TICK as u32 * TICKS)
    }

    /// Selects a register and writes it (an address write of 0x18 or 0x19 clocks an
    /// envelope that runs on writes).
    pub fn write(&mut self, reg: u8, data: u8) {
        let reg = reg & 0x1f;
        if reg == 0x18 || reg == 0x19 {
            self.env[usize::from(reg - 0x18)].clock(true);
        }
        match reg {
            0x00..=0x05 => self.amp[usize::from(reg)] = data,
            0x08..=0x0d => self.tones[usize::from(reg - 8)].set_offset(data),
            0x10..=0x12 => {
                let ch = usize::from(reg - 0x10) * 2;
                self.tones[ch].set_octave(data);
                self.tones[ch + 1].set_octave(data >> 4);
            }
            0x14 => self.tone_on = data,
            0x15 => self.noise_on = data,
            0x16 => {
                self.noise[0].source = data & 3;
                self.noise[1].source = (data >> 4) & 3;
            }
            0x18 | 0x19 => self.env[usize::from(reg - 0x18)].write(data),
            0x1c => {
                let sync = data & 2 != 0;
                if sync != self.sync {
                    self.sync = sync;
                    if sync {
                        for t in &mut self.tones {
                            t.left = 0;
                            t.level = 1;
                            t.octave = t.next_octave;
                            t.offset = t.next_offset;
                            t.left = t.half();
                        }
                        for n in &mut self.noise {
                            n.left = 256 << n.source;
                        }
                    }
                }
                self.enabled = data & 1 != 0;
            }
            _ => {}
        }
    }

    /// One tick: the stereo sum of the six channels (each up to 480).
    fn tick(&mut self) -> (u32, u32) {
        if self.sync {
            return (0, 0);
        }
        self.noise[0].tick();
        self.noise[1].tick();
        let (mut l, mut r) = (0, 0);
        for ch in 0..6 {
            let flips = self.tones[ch].tick();
            for _ in 0..flips {
                match ch {
                    0 | 3 if self.noise[ch / 3].source == 3 => self.noise[ch / 3].step(),
                    1 | 4 => self.env[ch / 3].clock(false),
                    _ => {}
                }
            }
            if !self.enabled {
                continue;
            }
            let tone = self.tones[ch].level;
            let noise = self.noise[ch / 3].level();
            let mix = match (self.tone_on >> ch & 1, self.noise_on >> ch & 1) {
                (0, 0) => 0,
                (1, 0) => tone * 2,
                (0, _) => noise * 2,
                _ => tone * (2 - noise),
            };
            let amp = self.amp[ch];
            let env = &self.env[ch / 3];
            if (ch == 2 || ch == 5) && env.enabled {
                let el = ENVELOPED[usize::from(amp >> 1 & 7)][usize::from(env.left)];
                let er = ENVELOPED[usize::from(amp >> 5 & 7)][usize::from(env.right)];
                l += u32::from(el) * 4 * u32::from(2 - mix);
                r += u32::from(er) * 4 * u32::from(2 - mix);
            } else {
                l += u32::from(amp & 15) * u32::from(mix) * 16;
                r += u32::from(amp >> 4) * u32::from(mix) * 16;
            }
        }
        (l, r)
    }

    /// The next output sample, left and right, each the mean of its ticks (0..2880).
    pub fn generate(&mut self) -> (u32, u32) {
        let (mut l, mut r) = (0, 0);
        for _ in 0..TICKS {
            let (a, b) = self.tick();
            l += a;
            r += b;
        }
        (l / TICKS, r / TICKS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_has_its_pitch() {
        let mut c = Saa1099::new();
        c.write(0x1c, 2);
        c.write(0x1c, 1);
        c.write(0x00, 0xff);
        c.write(0x14, 1);
        // octave 4, offset 0x21: 15625 × 16 / (511 − 33) = 523 Hz (C5)
        c.write(0x10, 4);
        c.write(0x08, 0x21);
        // the new offset waits two half waves of the old one: counted from 0.5 s on
        let rate = Saa1099::sample_rate() as usize;
        let s: Vec<u32> = (0..rate).map(|_| c.generate().0).collect();
        let rises = s[rate / 2..]
            .windows(2)
            .filter(|w| w[0] < 200 && w[1] >= 200)
            .count();
        assert!((260..=263).contains(&rises), "{rises} in half a second");
    }

    #[test]
    fn an_envelope_sounds_on_a_silent_channel() {
        let mut c = Saa1099::new();
        c.write(0x1c, 1);
        c.write(0x02, 0xee);
        // repetitive decay, clocked by tone generator 1
        c.write(0x18, 0x80 | 3 << 1);
        c.write(0x11 - 1, 0x70);
        let s: Vec<u32> = (0..2000).map(|_| c.generate().0).collect();
        assert!(s.iter().any(|&v| v > 0));
        assert!(s.contains(&0));
    }
}
