//! Yamaha FM synthesis: the operators, channels and engine shared by the FM chips, a
//! port of ymfm by Aaron Giles (`ymfm_fm.h`, `ymfm_fm.ipp`, `ymfm.h`), commit
//! 81aec25ccbb98f4873a255f7551ac4dadac59b4a of github.com/aaronsgiles/ymfm. What a chip
//! family differs in (its registers, how they map to channels and operators, its LFO
//! and noise) is a [`Registers`] type: [`opl`] for the OPL family, [`opn`] for the OPN (YM2203). Timers, interrupts and
//! the status register are left out: a music file says when to write what.
//!
//! The tables and the arithmetic are ymfm's, kept bit for bit: they come from the
//! chips' dies and from tests against real chips.
//!
//! ymfm's license (BSD 3-Clause), as it requires:
//!
//! Copyright (c) 2021, Aaron Giles
//! All rights reserved.
//!
//! Redistribution and use in source and binary forms, with or without
//! modification, are permitted provided that the following conditions are met:
//!
//! 1. Redistributions of source code must retain the above copyright notice, this
//!    list of conditions and the following disclaimer.
//!
//! 2. Redistributions in binary form must reproduce the above copyright notice,
//!    this list of conditions and the following disclaimer in the documentation
//!    and/or other materials provided with the distribution.
//!
//! 3. Neither the name of the copyright holder nor the names of its
//!    contributors may be used to endorse or promote products derived from
//!    this software without specific prior written permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
//! AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
//! IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//! DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
//! FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
//! DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//! SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
//! CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
//! OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
//! OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

// The port keeps ymfm's integer widths and wrapping on purpose.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

pub mod opl;
pub mod opn;

/// Bits `start..start + len` of `value`.
#[inline]
pub(crate) fn bits(value: u32, start: u32, len: u32) -> u32 {
    (value >> start) & ((1 << len) - 1)
}

#[inline]
pub(crate) fn bit(value: u32, start: u32) -> u32 {
    (value >> start) & 1
}

// envelope states
pub const EG_DEPRESS: usize = 0;
pub const EG_ATTACK: usize = 1;
pub const EG_DECAY: usize = 2;
pub const EG_SUSTAIN: usize = 3;
pub const EG_RELEASE: usize = 4;
pub const EG_REVERB: usize = 5;
pub const EG_STATES: usize = 6;

/// Why an operator is keyed on: by its channel, by the OPL rhythm section, by CSM.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum KeyOn {
    Normal = 0,
    Rhythm = 1,
    Csm = 2,
}

/// The channel number the OPL rhythm keyons are reported on.
pub const RHYTHM_CHANNEL: u32 = 0xff;
pub const WAVEFORM_LENGTH: usize = 0x400;
/// `OpCache::phase_step` when PM is active: computed on every clock.
pub const PHASE_STEP_DYNAMIC: u32 = 1;

/// An operator's values derived from the registers, refreshed when they change.
#[derive(Clone, Copy, Default)]
pub struct OpCache {
    /// Which of the registers' waveforms.
    pub waveform: usize,
    pub phase_step: u32,
    /// Total level * 8 + KSL.
    pub total_level: u32,
    pub block_freq: u32,
    pub detune: i32,
    /// The multiple, x.1.
    pub multiple: u32,
    /// The sustain level, shifted up to envelope values.
    pub eg_sustain: u32,
    /// Envelope rates, KSR included.
    pub eg_rate: [u8; EG_STATES],
    pub eg_shift: u8,
}

/// A chip family's registers and what depends on them alone.
pub trait Registers {
    const OUTPUTS: usize;
    const CHANNELS: usize;
    const OPERATORS: usize;
    const DEFAULT_PRESCALE: u32;
    const EG_CLOCK_DIVIDER: u32;
    const DYNAMIC_OPS: bool;
    const MODULATOR_DELAY: bool;
    const EG_HAS_SSG: bool = false;
    const EG_HAS_DEPRESS: bool = false;
    const EG_HAS_REVERB: bool = false;
    const REG_MODE: u16;

    fn new() -> Self;
    fn reset(&mut self);
    fn channel_offset(chnum: usize) -> u32;
    fn operator_offset(opnum: usize) -> u32;
    /// Per channel, its operators' numbers (a byte each, 0xFF: none).
    fn operator_map(&self, map: &mut [u32]);
    /// Stores a write; a keyon write gives its channel and operator mask.
    fn write(&mut self, index: u16, data: u8) -> Option<(u32, u32)>;
    /// Clocks the noise generator and the LFOs; the raw PM value.
    fn clock_noise_and_lfo(&mut self) -> i32;
    fn lfo_am_offset(&self, choffs: u32) -> u32;
    fn noise_state(&self) -> u32 {
        0
    }
    fn cache_operator_data(&self, choffs: u32, opoffs: u32, cache: &mut OpCache);
    fn compute_phase_step(&self, choffs: u32, opoffs: u32, cache: &OpCache, lfo_raw_pm: i32)
    -> u32;
    fn waveform(&self, index: usize) -> &[u16; WAVEFORM_LENGTH];
    fn rhythm_enable(&self) -> bool {
        false
    }
    fn noise_enable(&self) -> bool {
        false
    }
    fn op_ssg_eg_enable(&self, _opoffs: u32) -> u32 {
        0
    }
    fn op_ssg_eg_mode(&self, _opoffs: u32) -> u32 {
        0
    }
    fn op_lfo_am_enable(&self, opoffs: u32) -> u32;
    fn ch_feedback(&self, choffs: u32) -> u32;
    fn ch_algorithm(&self, choffs: u32) -> u32;
    fn ch_output_any(&self, choffs: u32) -> u32;
    /// Whether the channel goes to output `n` (0..4).
    fn ch_output(&self, choffs: u32, n: usize) -> u32;
}

/// |sin| as attenuation, 4.8 logarithmic, a quarter period (the OPN's table, from the die).
#[rustfmt::skip]
static SIN_TABLE: [u16; 256] = [
    0x859,0x6c3,0x607,0x58b,0x52e,0x4e4,0x4a6,0x471,0x443,0x41a,0x3f5,0x3d3,0x3b5,0x398,0x37e,0x365,
    0x34e,0x339,0x324,0x311,0x2ff,0x2ed,0x2dc,0x2cd,0x2bd,0x2af,0x2a0,0x293,0x286,0x279,0x26d,0x261,
    0x256,0x24b,0x240,0x236,0x22c,0x222,0x218,0x20f,0x206,0x1fd,0x1f5,0x1ec,0x1e4,0x1dc,0x1d4,0x1cd,
    0x1c5,0x1be,0x1b7,0x1b0,0x1a9,0x1a2,0x19b,0x195,0x18f,0x188,0x182,0x17c,0x177,0x171,0x16b,0x166,
    0x160,0x15b,0x155,0x150,0x14b,0x146,0x141,0x13c,0x137,0x133,0x12e,0x129,0x125,0x121,0x11c,0x118,
    0x114,0x10f,0x10b,0x107,0x103,0x0ff,0x0fb,0x0f8,0x0f4,0x0f0,0x0ec,0x0e9,0x0e5,0x0e2,0x0de,0x0db,
    0x0d7,0x0d4,0x0d1,0x0cd,0x0ca,0x0c7,0x0c4,0x0c1,0x0be,0x0bb,0x0b8,0x0b5,0x0b2,0x0af,0x0ac,0x0a9,
    0x0a7,0x0a4,0x0a1,0x09f,0x09c,0x099,0x097,0x094,0x092,0x08f,0x08d,0x08a,0x088,0x086,0x083,0x081,
    0x07f,0x07d,0x07a,0x078,0x076,0x074,0x072,0x070,0x06e,0x06c,0x06a,0x068,0x066,0x064,0x062,0x060,
    0x05e,0x05c,0x05b,0x059,0x057,0x055,0x053,0x052,0x050,0x04e,0x04d,0x04b,0x04a,0x048,0x046,0x045,
    0x043,0x042,0x040,0x03f,0x03e,0x03c,0x03b,0x039,0x038,0x037,0x035,0x034,0x033,0x031,0x030,0x02f,
    0x02e,0x02d,0x02b,0x02a,0x029,0x028,0x027,0x026,0x025,0x024,0x023,0x022,0x021,0x020,0x01f,0x01e,
    0x01d,0x01c,0x01b,0x01a,0x019,0x018,0x017,0x017,0x016,0x015,0x014,0x014,0x013,0x012,0x011,0x011,
    0x010,0x00f,0x00f,0x00e,0x00d,0x00d,0x00c,0x00c,0x00b,0x00a,0x00a,0x009,0x009,0x008,0x008,0x007,
    0x007,0x007,0x006,0x006,0x005,0x005,0x005,0x004,0x004,0x004,0x003,0x003,0x003,0x002,0x002,0x002,
    0x002,0x001,0x001,0x001,0x001,0x001,0x001,0x001,0x000,0x000,0x000,0x000,0x000,0x000,0x000,0x000,
];

/// The absolute sine of a 10-bit phase as a 4.8 attenuation (the second half mirrored).
pub fn abs_sin_attenuation(mut input: u32) -> u32 {
    if bit(input, 8) != 0 {
        input = !input;
    }
    u32::from(SIN_TABLE[(input & 0xff) as usize])
}

/// 10-bit mantissas with the implied leading bit, shifted left by 2, in reverse order
/// (the OPN's table, from the die).
static POWER_TABLE: [u16; 256] = {
    #[rustfmt::skip]
    const RAW: [u16; 256] = [
        0x3fa,0x3f5,0x3ef,0x3ea,0x3e4,0x3df,0x3da,0x3d4,0x3cf,0x3c9,0x3c4,0x3bf,0x3b9,0x3b4,0x3ae,0x3a9,
        0x3a4,0x39f,0x399,0x394,0x38f,0x38a,0x384,0x37f,0x37a,0x375,0x370,0x36a,0x365,0x360,0x35b,0x356,
        0x351,0x34c,0x347,0x342,0x33d,0x338,0x333,0x32e,0x329,0x324,0x31f,0x31a,0x315,0x310,0x30b,0x306,
        0x302,0x2fd,0x2f8,0x2f3,0x2ee,0x2e9,0x2e5,0x2e0,0x2db,0x2d6,0x2d2,0x2cd,0x2c8,0x2c4,0x2bf,0x2ba,
        0x2b5,0x2b1,0x2ac,0x2a8,0x2a3,0x29e,0x29a,0x295,0x291,0x28c,0x288,0x283,0x27f,0x27a,0x276,0x271,
        0x26d,0x268,0x264,0x25f,0x25b,0x257,0x252,0x24e,0x249,0x245,0x241,0x23c,0x238,0x234,0x230,0x22b,
        0x227,0x223,0x21e,0x21a,0x216,0x212,0x20e,0x209,0x205,0x201,0x1fd,0x1f9,0x1f5,0x1f0,0x1ec,0x1e8,
        0x1e4,0x1e0,0x1dc,0x1d8,0x1d4,0x1d0,0x1cc,0x1c8,0x1c4,0x1c0,0x1bc,0x1b8,0x1b4,0x1b0,0x1ac,0x1a8,
        0x1a4,0x1a0,0x19c,0x199,0x195,0x191,0x18d,0x189,0x185,0x181,0x17e,0x17a,0x176,0x172,0x16f,0x16b,
        0x167,0x163,0x160,0x15c,0x158,0x154,0x151,0x14d,0x149,0x146,0x142,0x13e,0x13b,0x137,0x134,0x130,
        0x12c,0x129,0x125,0x122,0x11e,0x11b,0x117,0x114,0x110,0x10c,0x109,0x106,0x102,0x0ff,0x0fb,0x0f8,
        0x0f4,0x0f1,0x0ed,0x0ea,0x0e7,0x0e3,0x0e0,0x0dc,0x0d9,0x0d6,0x0d2,0x0cf,0x0cc,0x0c8,0x0c5,0x0c2,
        0x0be,0x0bb,0x0b8,0x0b5,0x0b1,0x0ae,0x0ab,0x0a8,0x0a4,0x0a1,0x09e,0x09b,0x098,0x094,0x091,0x08e,
        0x08b,0x088,0x085,0x082,0x07e,0x07b,0x078,0x075,0x072,0x06f,0x06c,0x069,0x066,0x063,0x060,0x05d,
        0x05a,0x057,0x054,0x051,0x04e,0x04b,0x048,0x045,0x042,0x03f,0x03c,0x039,0x036,0x033,0x030,0x02d,
        0x02a,0x028,0x025,0x022,0x01f,0x01c,0x019,0x016,0x014,0x011,0x00e,0x00b,0x008,0x006,0x003,0x000,
    ];
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (RAW[i] | 0x400) << 2;
        i += 1;
    }
    t
};

/// A 5.8 attenuation as a 13-bit linear volume. (A shift past the word's width, as
/// waveform 7's attenuations can give, is silence; in C it was whatever the CPU did.)
pub fn attenuation_to_volume(input: u32) -> u32 {
    u32::from(POWER_TABLE[(input & 0xff) as usize])
        .checked_shr(input >> 8)
        .unwrap_or(0)
}

#[rustfmt::skip]
static INCREMENT_TABLE: [u32; 64] = [
    0x00000000, 0x00000000, 0x10101010, 0x10101010,
    0x10101010, 0x10101010, 0x11101110, 0x11101110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x10101010, 0x10111010, 0x11101110, 0x11111110,
    0x11111111, 0x21112111, 0x21212121, 0x22212221,
    0x22222222, 0x42224222, 0x42424242, 0x44424442,
    0x44444444, 0x84448444, 0x84848484, 0x88848884,
    0x88888888, 0x88888888, 0x88888888, 0x88888888,
];

/// The envelope's attenuation step for a rate at a point of its 8-step cycle.
pub fn attenuation_increment(rate: u32, index: u32) -> u32 {
    bits(INCREMENT_TABLE[rate as usize], 4 * index, 4)
}

/// A rate plus the key scaling, capped (a rate of 0 stays 0).
pub fn effective_rate(rawrate: u32, ksr: u32) -> u32 {
    if rawrate == 0 {
        0
    } else {
        (rawrate + ksr).min(63)
    }
}

/// Four operator numbers as an operator map entry (0xFF: none).
pub const fn operator_list(o1: u8, o2: u8, o3: u8, o4: u8) -> u32 {
    o1 as u32 | (o2 as u32) << 8 | (o3 as u32) << 16 | (o4 as u32) << 24
}

const EG_QUIET: u32 = 0x380;

/// One operator: its phase and envelope.
#[derive(Clone)]
pub struct Operator {
    choffs: u32,
    opoffs: u32,
    /// 10.10
    phase: u32,
    /// 4.6
    env_attenuation: u16,
    env_state: usize,
    ssg_inverted: u8,
    key_state: u8,
    /// bit 0 direct, bit 1 rhythm, bit 2 CSM
    keyon_live: u8,
    cache: OpCache,
}

impl Operator {
    fn new(opoffs: u32) -> Self {
        Self {
            choffs: 0,
            opoffs,
            phase: 0,
            env_attenuation: 0x3ff,
            env_state: EG_RELEASE,
            ssg_inverted: 0,
            key_state: 0,
            keyon_live: 0,
            cache: OpCache::default(),
        }
    }

    fn reset(&mut self) {
        self.phase = 0;
        self.env_attenuation = 0x3ff;
        self.env_state = EG_RELEASE;
        self.ssg_inverted = 0;
        self.key_state = 0;
        self.keyon_live = 0;
    }

    /// The phase's top 10 bits.
    pub fn phase(&self) -> u32 {
        self.phase >> 10
    }

    /// The envelope's attenuation (0 loudest, 0x3FF silent).
    pub fn attenuation(&self) -> u16 {
        self.env_attenuation
    }

    pub fn state(&self) -> usize {
        self.env_state
    }

    /// Refreshes the cache and clocks the key state; whether the operator sounds.
    fn prepare<R: Registers>(&mut self, regs: &R) -> bool {
        regs.cache_operator_data(self.choffs, self.opoffs, &mut self.cache);
        self.clock_keystate(regs, u32::from(self.keyon_live != 0));
        self.keyon_live &= !(1 << KeyOn::Csm as u8);
        let last = if R::EG_HAS_REVERB {
            EG_REVERB
        } else {
            EG_RELEASE
        };
        self.env_state != last || u32::from(self.env_attenuation) < EG_QUIET
    }

    fn clock<R: Registers>(&mut self, regs: &R, env_counter: u32, lfo_raw_pm: i32) {
        if regs.op_ssg_eg_enable(self.opoffs) != 0 {
            self.clock_ssg_eg_state::<R>(regs);
        } else {
            self.ssg_inverted = 0;
        }
        if bits(env_counter, 0, 2) == 0 {
            self.clock_envelope::<R>(regs, env_counter >> 2);
        }
        let mut step = self.cache.phase_step;
        if step == PHASE_STEP_DYNAMIC {
            step = regs.compute_phase_step(self.choffs, self.opoffs, &self.cache, lfo_raw_pm);
        }
        self.phase = self.phase.wrapping_add(step);
    }

    /// The 14-bit signed output at `phase` (its low 10 bits a full period).
    fn compute_volume<R: Registers>(&self, regs: &R, phase: u32, am_offset: u32) -> i32 {
        if u32::from(self.env_attenuation) > EG_QUIET {
            return 0;
        }
        let sin =
            u32::from(regs.waveform(self.cache.waveform)[(phase as usize) & (WAVEFORM_LENGTH - 1)]);
        let env = self.envelope_attenuation::<R>(regs, am_offset) << 2;
        let result = attenuation_to_volume((sin & 0x7fff) + env) as i32;
        if bit(sin, 15) != 0 { -result } else { result }
    }

    /// OPM's noise: the raw envelope, inverted, as an 11-bit value.
    fn compute_noise_volume<R: Registers>(&self, regs: &R, am_offset: u32) -> i32 {
        let result = ((self.envelope_attenuation::<R>(regs, am_offset) ^ 0x3ff) << 1) as i32;
        if bit(regs.noise_state(), 0) != 0 {
            -result
        } else {
            result
        }
    }

    fn keyonoff(&mut self, on: u32, kind: KeyOn) {
        let t = kind as u8;
        self.keyon_live = (self.keyon_live & !(1 << t)) | ((bit(on, 0) as u8) << t);
    }

    fn start_attack<R: Registers>(&mut self, regs: &R, is_restart: bool) {
        if self.env_state == EG_ATTACK {
            return;
        }
        self.env_state = EG_ATTACK;
        if R::EG_HAS_SSG && !is_restart {
            self.ssg_inverted = (regs.op_ssg_eg_enable(self.opoffs)
                & bit(regs.op_ssg_eg_mode(self.opoffs), 2)) as u8;
        }
        if !is_restart {
            self.phase = 0;
        }
        if self.cache.eg_rate[EG_ATTACK] >= 62 {
            self.env_attenuation = 0;
        }
    }

    fn start_release<R: Registers>(&mut self) {
        if self.env_state >= EG_RELEASE {
            return;
        }
        self.env_state = EG_RELEASE;
        if R::EG_HAS_SSG && self.ssg_inverted != 0 {
            self.env_attenuation = (0x200u16.wrapping_sub(self.env_attenuation)) & 0x3ff;
            self.ssg_inverted = 0;
        }
    }

    fn clock_keystate<R: Registers>(&mut self, regs: &R, keystate: u32) {
        if keystate ^ u32::from(self.key_state) != 0 {
            self.key_state = keystate as u8;
            if keystate != 0 {
                if R::EG_HAS_DEPRESS && self.env_attenuation < 0x200 {
                    self.env_state = EG_DEPRESS;
                } else {
                    self.start_attack(regs, false);
                }
            } else {
                self.start_release::<R>();
            }
        }
    }

    fn clock_ssg_eg_state<R: Registers>(&mut self, regs: &R) {
        if bit(u32::from(self.env_attenuation), 9) == 0 {
            return;
        }
        let mode = regs.op_ssg_eg_mode(self.opoffs);
        if bit(mode, 0) != 0 {
            self.ssg_inverted = (bit(mode, 2) ^ bit(mode, 1)) as u8;
            if self.env_state != EG_ATTACK {
                self.env_attenuation = if self.ssg_inverted != 0 { 0x200 } else { 0x3ff };
            }
        } else {
            self.ssg_inverted ^= bit(mode, 1) as u8;
            if self.env_state == EG_DECAY || self.env_state == EG_SUSTAIN {
                self.start_attack(regs, true);
            }
            if bit(mode, 1) == 0 {
                self.phase = 0;
            }
        }
        if self.env_state == EG_RELEASE {
            self.env_attenuation = 0x3ff;
        }
    }

    fn clock_envelope<R: Registers>(&mut self, regs: &R, env_counter: u32) {
        if self.env_state == EG_ATTACK && self.env_attenuation == 0 {
            self.env_state = EG_DECAY;
        }
        if self.env_state == EG_DECAY && u32::from(self.env_attenuation) >= self.cache.eg_sustain {
            self.env_state = EG_SUSTAIN;
        }
        let rate = u32::from(self.cache.eg_rate[self.env_state]);
        let rate_shift = rate >> 2;
        let env_counter = env_counter << rate_shift;
        if bits(env_counter, 0, 11) != 0 {
            return;
        }
        let relevant = bits(
            env_counter,
            if rate_shift <= 11 { 11 } else { rate_shift },
            3,
        );
        let increment = attenuation_increment(rate, relevant);
        if self.env_state == EG_ATTACK {
            // attack rates of 62/63 don't increment once set after the key on
            if rate < 62 {
                let inv = !i32::from(self.env_attenuation);
                self.env_attenuation = self
                    .env_attenuation
                    .wrapping_add(((inv * increment as i32) >> 4) as u16);
            }
        } else {
            if regs.op_ssg_eg_enable(self.opoffs) == 0 {
                self.env_attenuation = self.env_attenuation.wrapping_add(increment as u16);
            } else if self.env_attenuation < 0x200 {
                self.env_attenuation = self.env_attenuation.wrapping_add(4 * increment as u16);
            }
            if self.env_attenuation >= 0x400 {
                self.env_attenuation = 0x3ff;
            }
            if R::EG_HAS_DEPRESS && self.env_state == EG_DEPRESS && self.env_attenuation >= 0x200 {
                self.start_attack(regs, false);
            }
            if R::EG_HAS_REVERB && self.env_state == EG_RELEASE && self.env_attenuation >= 0xc0 {
                self.env_state = EG_REVERB;
            }
        }
    }

    fn envelope_attenuation<R: Registers>(&self, regs: &R, am_offset: u32) -> u32 {
        let mut result = u32::from(self.env_attenuation) >> self.cache.eg_shift;
        if R::EG_HAS_SSG && self.ssg_inverted != 0 {
            result = 0x200u32.wrapping_sub(result) & 0x3ff;
        }
        if regs.op_lfo_am_enable(self.opoffs) != 0 {
            result += am_offset;
        }
        result += self.cache.total_level;
        result.min(0x3ff)
    }
}

/// One channel: two or four operators, the feedback of the first.
#[derive(Clone)]
pub struct Channel {
    choffs: u32,
    feedback: [i16; 2],
    feedback_in: i16,
    /// Its operators (indexes into the engine's), up to four.
    op: [Option<usize>; 4],
}

impl Channel {
    fn new(choffs: u32) -> Self {
        Self {
            choffs,
            feedback: [0; 2],
            feedback_in: 0,
            op: [None; 4],
        }
    }

    fn reset(&mut self) {
        self.feedback = [0; 2];
        self.feedback_in = 0;
    }

    /// Its operators' indexes.
    pub fn operators(&self) -> [Option<usize>; 4] {
        self.op
    }

    fn is4op<R: Registers>(&self) -> bool {
        if R::DYNAMIC_OPS {
            self.op[2].is_some()
        } else {
            R::OPERATORS / R::CHANNELS == 4
        }
    }

    fn keyonoff(&self, ops: &mut [Operator], states: u32, kind: KeyOn) {
        for (n, op) in self.op.iter().enumerate() {
            if let Some(i) = *op {
                ops[i].keyonoff(bit(states, n as u32), kind);
            }
        }
    }

    fn prepare<R: Registers>(&self, ops: &mut [Operator], regs: &R) -> bool {
        let mut active = false;
        for i in self.op.iter().flatten() {
            active |= ops[*i].prepare(regs);
        }
        active
    }

    fn clock<R: Registers>(&mut self, ops: &mut [Operator], regs: &R, env_counter: u32, pm: i32) {
        self.feedback[0] = self.feedback[1];
        self.feedback[1] = self.feedback_in;
        for i in self.op.iter().flatten() {
            ops[*i].clock(regs, env_counter, pm);
        }
    }

    fn add_to_output<R: Registers>(&self, regs: &R, out: &mut [i32; 4], value: i32) {
        if R::OUTPUTS == 1 || regs.ch_output(self.choffs, 0) != 0 {
            out[0] += value;
        }
        for n in 1..4 {
            if R::OUTPUTS > n && regs.ch_output(self.choffs, n) != 0 {
                out[n % R::OUTPUTS] += value;
            }
        }
    }

    /// Operator 1 with its feedback: its value, kept as the next feedback input.
    fn op1<R: Registers>(&mut self, ops: &[Operator], regs: &R, am: u32) -> i32 {
        let mut opmod = 0;
        let feedback = regs.ch_feedback(self.choffs);
        if feedback != 0 {
            opmod = (i32::from(self.feedback[0]) + i32::from(self.feedback[1])) >> (10 - feedback);
        }
        let op = &ops[self.op[0].unwrap_or(0)];
        self.feedback_in =
            op.compute_volume(regs, op.phase().wrapping_add_signed(opmod), am) as i16;
        i32::from(self.feedback_in)
    }

    fn output_2op<R: Registers>(
        &mut self,
        ops: &[Operator],
        regs: &R,
        out: &mut [i32; 4],
        rshift: u32,
        clipmax: i32,
    ) {
        let (Some(_), Some(o2)) = (self.op[0], self.op[1]) else {
            return;
        };
        let am = regs.lfo_am_offset(self.choffs);
        let op1value = self.op1(ops, regs, am);
        if regs.ch_output_any(self.choffs) == 0 {
            return;
        }
        let op2 = &ops[o2];
        let first = if R::MODULATOR_DELAY {
            i32::from(self.feedback[1])
        } else {
            op1value
        };
        let result = if bit(regs.ch_algorithm(self.choffs), 0) == 0 {
            op2.compute_volume(regs, op2.phase().wrapping_add_signed(first >> 1), am) >> rshift
        } else {
            let r = (first >> rshift) + (op2.compute_volume(regs, op2.phase(), am) >> rshift);
            r.clamp(-clipmax - 1, clipmax)
        };
        self.add_to_output(regs, out, result);
    }

    fn output_4op<R: Registers>(
        &mut self,
        ops: &[Operator],
        regs: &R,
        out: &mut [i32; 4],
        rshift: u32,
        clipmax: i32,
    ) {
        let [Some(_), Some(o2), Some(o3), Some(o4)] = self.op else {
            return;
        };
        let am = regs.lfo_am_offset(self.choffs);
        let op1value = self.op1(ops, regs, am);
        if regs.ch_output_any(self.choffs) == 0 {
            return;
        }
        // the inputs of operators 2, 3, 4 (indexes of `opout`) and which of 1, 2, 3 are
        // summed; OPL3's four algorithms are 8..11
        const fn alg(
            op2in: u16,
            op3in: u16,
            op4in: u16,
            op1out: u16,
            op2out: u16,
            op3out: u16,
        ) -> u16 {
            op2in | op3in << 1 | op4in << 4 | op1out << 7 | op2out << 8 | op3out << 9
        }
        const ALGORITHMS: [u16; 12] = [
            alg(1, 2, 3, 0, 0, 0),
            alg(0, 5, 3, 0, 0, 0),
            alg(0, 2, 6, 0, 0, 0),
            alg(1, 0, 7, 0, 0, 0),
            alg(1, 0, 3, 0, 1, 0),
            alg(1, 1, 1, 0, 1, 1),
            alg(1, 0, 0, 0, 1, 1),
            alg(0, 0, 0, 1, 1, 1),
            alg(1, 2, 3, 0, 0, 0),
            alg(0, 2, 3, 1, 0, 0),
            alg(1, 0, 3, 0, 1, 0),
            alg(0, 2, 0, 1, 0, 1),
        ];
        let a = u32::from(ALGORITHMS[regs.ch_algorithm(self.choffs) as usize % 12]);
        // 0, O1, O2, O3, (O4), O1+O2, O1+O3, O2+O3, as the chip's 16-bit sums
        let mut opout = [0i16; 8];
        opout[1] = op1value as i16;
        let (p2, p3, p4) = (&ops[o2], &ops[o3], &ops[o4]);
        let m = i32::from(opout[bits(a, 0, 1) as usize]) >> 1;
        opout[2] = p2.compute_volume(regs, p2.phase().wrapping_add_signed(m), am) as i16;
        opout[5] = opout[1].wrapping_add(opout[2]);
        let m = i32::from(opout[bits(a, 1, 3) as usize]) >> 1;
        opout[3] = p3.compute_volume(regs, p3.phase().wrapping_add_signed(m), am) as i16;
        opout[6] = opout[1].wrapping_add(opout[3]);
        opout[7] = opout[2].wrapping_add(opout[3]);
        let mut result = if regs.noise_enable() && self.choffs == 7 {
            p4.compute_noise_volume(regs, am)
        } else {
            let m = i32::from(opout[bits(a, 4, 3) as usize]) >> 1;
            p4.compute_volume(regs, p4.phase().wrapping_add_signed(m), am)
        };
        result >>= rshift;
        for (b, o) in [(7, 1), (8, 2), (9, 3)] {
            if bit(a, b) != 0 {
                result = (result + (i32::from(opout[o]) >> rshift)).clamp(-clipmax - 1, clipmax);
            }
        }
        self.add_to_output(regs, out, result);
    }

    /// Bass drum: an almost normal channel, operator 1 ignored (not added) with
    /// algorithm 1.
    fn output_rhythm_ch6<R: Registers>(
        &mut self,
        ops: &[Operator],
        regs: &R,
        out: &mut [i32; 4],
        rshift: u32,
    ) {
        let (Some(_), Some(o2)) = (self.op[0], self.op[1]) else {
            return;
        };
        let am = regs.lfo_am_offset(self.choffs);
        let opout1 = self.op1(ops, regs, am);
        let opmod = if bit(regs.ch_algorithm(self.choffs), 0) != 0 {
            0
        } else {
            opout1 >> 1
        };
        let op2 = &ops[o2];
        let result = op2.compute_volume(regs, op2.phase().wrapping_add_signed(opmod), am) >> rshift;
        self.add_to_output(regs, out, result * 2);
    }

    /// High hat (operator 13's envelope, a phase from the noise and the phase select)
    /// and snare drum (operator 16's envelope, a phase from the noise and operator 13).
    fn output_rhythm_ch7<R: Registers>(
        &self,
        ops: &[Operator],
        regs: &R,
        phase_select: u32,
        out: &mut [i32; 4],
        rshift: u32,
        clipmax: i32,
    ) {
        let (Some(o1), Some(o2)) = (self.op[0], self.op[1]) else {
            return;
        };
        let am = regs.lfo_am_offset(self.choffs);
        let noise = bit(regs.noise_state(), 0);
        let phase = (phase_select << 9) | (0xd0 >> (2 * (noise ^ phase_select)));
        let mut result = ops[o1].compute_volume(regs, phase, am) >> rshift;
        let op13phase = ops[o1].phase();
        let phase = (0x100 << bit(op13phase, 8)) ^ (noise << 8);
        result += ops[o2].compute_volume(regs, phase, am) >> rshift;
        result = result.clamp(-clipmax - 1, clipmax);
        self.add_to_output(regs, out, result * 2);
    }

    /// Tom tom (a single operator) and top cymbal (operator 17's envelope, a phase from
    /// the phase select).
    fn output_rhythm_ch8<R: Registers>(
        &self,
        ops: &[Operator],
        regs: &R,
        phase_select: u32,
        out: &mut [i32; 4],
        rshift: u32,
        clipmax: i32,
    ) {
        let (Some(o1), Some(o2)) = (self.op[0], self.op[1]) else {
            return;
        };
        let am = regs.lfo_am_offset(self.choffs);
        let mut result = ops[o1].compute_volume(regs, ops[o1].phase(), am) >> rshift;
        let phase = 0x100 | (phase_select << 9);
        result += ops[o2].compute_volume(regs, phase, am) >> rshift;
        result = result.clamp(-clipmax - 1, clipmax);
        self.add_to_output(regs, out, result * 2);
    }
}

/// The FM engine of a chip: its registers, channels and operators.
pub struct Engine<R: Registers> {
    pub regs: R,
    channels: Vec<Channel>,
    ops: Vec<Operator>,
    env_counter: u32,
    clock_prescale: u32,
    active_channels: u32,
    modified_channels: u32,
    prepare_count: u32,
}

impl<R: Registers> Engine<R> {
    const ALL_CHANNELS: u32 = (1 << R::CHANNELS) - 1;

    pub fn new() -> Self {
        let mut e = Self {
            regs: R::new(),
            channels: (0..R::CHANNELS)
                .map(|c| Channel::new(R::channel_offset(c)))
                .collect(),
            ops: (0..R::OPERATORS)
                .map(|o| Operator::new(R::operator_offset(o)))
                .collect(),
            env_counter: 0,
            clock_prescale: R::DEFAULT_PRESCALE,
            active_channels: Self::ALL_CHANNELS,
            modified_channels: Self::ALL_CHANNELS,
            prepare_count: 0,
        };
        e.assign_operators();
        e
    }

    pub fn reset(&mut self) {
        self.regs.reset();
        self.write(R::REG_MODE, 0);
        self.channels.iter_mut().for_each(Channel::reset);
        self.ops.iter_mut().for_each(Operator::reset);
    }

    /// The output rate for a chip clocked at `clock` Hz.
    pub fn sample_rate(&self, clock: u32) -> u32 {
        clock / (self.clock_prescale * R::OPERATORS as u32)
    }

    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    pub fn operators(&self) -> &[Operator] {
        &self.ops
    }

    /// One sample's clock: envelopes, phases, LFOs.
    pub fn clock(&mut self, chanmask: u32) {
        let due = if self.modified_channels != 0 {
            true
        } else {
            let c = self.prepare_count;
            self.prepare_count += 1;
            c >= 4096
        };
        if due {
            if R::DYNAMIC_OPS {
                self.assign_operators();
            }
            self.active_channels = 0;
            for (n, ch) in self.channels.iter().enumerate() {
                if bit(chanmask, n as u32) != 0 && ch.prepare(&mut self.ops, &self.regs) {
                    self.active_channels |= 1 << n;
                }
            }
            self.modified_channels = 0;
            self.prepare_count = 0;
        }
        if R::EG_CLOCK_DIVIDER == 1 {
            self.env_counter = self.env_counter.wrapping_add(4);
        } else {
            self.env_counter = self.env_counter.wrapping_add(1);
            if bits(self.env_counter, 0, 2) == R::EG_CLOCK_DIVIDER {
                self.env_counter += 4 - R::EG_CLOCK_DIVIDER;
            }
        }
        let pm = self.regs.clock_noise_and_lfo();
        for (n, ch) in self.channels.iter_mut().enumerate() {
            if bit(chanmask, n as u32) != 0 {
                ch.clock(&mut self.ops, &self.regs, self.env_counter, pm);
            }
        }
    }

    /// The channels' sum into `out` (`R::OUTPUTS` of them).
    pub fn output(&mut self, out: &mut [i32; 4], rshift: u32, clipmax: i32, chanmask: u32) {
        let chanmask = chanmask & self.active_channels;
        let (ops, regs) = (&self.ops, &self.regs);
        if regs.rhythm_enable() {
            let p13 = ops[13].phase();
            let p17 = ops[17].phase();
            let phase_select =
                (bit(p13, 2) ^ bit(p13, 7)) | bit(p13, 3) | (bit(p17, 5) ^ bit(p17, 3));
            for (n, ch) in self.channels.iter_mut().enumerate() {
                if bit(chanmask, n as u32) == 0 {
                    continue;
                }
                match n {
                    6 => ch.output_rhythm_ch6(ops, regs, out, rshift),
                    7 => ch.output_rhythm_ch7(ops, regs, phase_select, out, rshift, clipmax),
                    8 => ch.output_rhythm_ch8(ops, regs, phase_select, out, rshift, clipmax),
                    _ if ch.is4op::<R>() => ch.output_4op(ops, regs, out, rshift, clipmax),
                    _ => ch.output_2op(ops, regs, out, rshift, clipmax),
                }
            }
        } else {
            for (n, ch) in self.channels.iter_mut().enumerate() {
                if bit(chanmask, n as u32) == 0 {
                    continue;
                }
                if ch.is4op::<R>() {
                    ch.output_4op(ops, regs, out, rshift, clipmax);
                } else {
                    ch.output_2op(ops, regs, out, rshift, clipmax);
                }
            }
        }
    }

    /// A register write, as the chip takes it.
    pub fn write(&mut self, regnum: u16, data: u8) {
        self.modified_channels = Self::ALL_CHANNELS;
        let Some((channel, opmask)) = self.regs.write(regnum, data) else {
            return;
        };
        if regnum == R::REG_MODE {
            return;
        }
        if (channel as usize) < R::CHANNELS {
            self.channels[channel as usize].keyonoff(&mut self.ops, opmask, KeyOn::Normal);
        } else if R::CHANNELS >= 9 && channel == RHYTHM_CHANNEL {
            let ch = &self.channels;
            ch[6].keyonoff(
                &mut self.ops,
                if bit(opmask, 4) != 0 { 3 } else { 0 },
                KeyOn::Rhythm,
            );
            ch[7].keyonoff(
                &mut self.ops,
                bit(opmask, 0) | (bit(opmask, 3) << 1),
                KeyOn::Rhythm,
            );
            ch[8].keyonoff(
                &mut self.ops,
                bit(opmask, 2) | (bit(opmask, 1) << 1),
                KeyOn::Rhythm,
            );
        }
    }

    fn assign_operators(&mut self) {
        let mut map = vec![0u32; R::CHANNELS];
        self.regs.operator_map(&mut map);
        for (n, ch) in self.channels.iter_mut().enumerate() {
            for index in 0..4 {
                let opnum = bits(map[n], 8 * index as u32, 8);
                ch.op[index] = (opnum != 0xff).then_some(opnum as usize);
                if opnum != 0xff {
                    self.ops[opnum as usize].choffs = ch.choffs;
                }
            }
        }
    }
}

impl<R: Registers> Default for Engine<R> {
    fn default() -> Self {
        Self::new()
    }
}

/// ymfm's `roundtrip_fp`: a value through a 10.3 floating-point DAC (the YM3014's).
pub fn roundtrip_fp(value: i32) -> i32 {
    if value < -32768 {
        return -32768;
    }
    if value > 32767 {
        return 32767;
    }
    let scan = value ^ (value >> 31);
    let exponent = (7 - ((scan << 17) as u32).leading_zeros() as i32).max(1) - 1;
    let mask = (1 << exponent) - 1;
    value & !mask
}
