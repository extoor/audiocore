//! The OPL family's registers and chips: YM3526 (OPL), YM3812 (OPL2), YMF262 (OPL3).
//! A port of ymfm's `opl_registers_base` and the chips' `generate` (`ymfm_opl.h`,
//! `ymfm_opl.cpp`); its license is in [`super`].

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

use super::{
    EG_ATTACK, EG_DECAY, EG_DEPRESS, EG_RELEASE, EG_SUSTAIN, Engine, OpCache, PHASE_STEP_DYNAMIC,
    RHYTHM_CHANNEL, Registers, WAVEFORM_LENGTH, abs_sin_attenuation, bit, bits, effective_rate,
    operator_list, roundtrip_fp,
};

/// The registers of an OPL of revision `REV`: 1 OPL, 2 OPL2, 3 OPL3.
pub struct OplRegisters<const REV: u8> {
    lfo_am_counter: u16,
    lfo_pm_counter: u16,
    noise_lfsr: u32,
    lfo_am: u8,
    regdata: Vec<u8>,
    waveforms: Vec<[u16; WAVEFORM_LENGTH]>,
}

/// The key scale attenuation: the top 4 bits of FNUM at block 7, 8 less a block below.
fn key_scale_atten(block: u32, fnum_4msb: u32) -> u32 {
    const FNUM_TO_ATTEN: [i32; 16] = [
        0, 24, 32, 37, 40, 43, 45, 47, 48, 50, 51, 52, 53, 54, 55, 56,
    ];
    (FNUM_TO_ATTEN[fnum_4msb as usize] - 8 * (block ^ 7) as i32).max(0) as u32
}

impl<const REV: u8> OplRegisters<REV> {
    const OPL2: bool = REV == 2;
    const OPL3_PLUS: bool = REV >= 3;
    const REGISTERS: usize = if REV >= 3 { 0x200 } else { 0x100 };
    const WAVEFORMS: usize = if REV >= 3 {
        8
    } else if REV >= 2 {
        4
    } else {
        1
    };

    fn byte(&self, offset: u32, start: u32, count: u32, extra: u32) -> u32 {
        bits(
            u32::from(self.regdata[(offset + extra) as usize]),
            start,
            count,
        )
    }

    fn waveform_enable(&self) -> u32 {
        if Self::OPL2 {
            self.byte(0x01, 5, 1, 0)
        } else {
            u32::from(Self::OPL3_PLUS)
        }
    }
    fn note_select(&self) -> u32 {
        self.byte(0x08, 6, 1, 0)
    }
    fn lfo_am_depth(&self) -> u32 {
        self.byte(0xbd, 7, 1, 0)
    }
    fn lfo_pm_depth(&self) -> u32 {
        self.byte(0xbd, 6, 1, 0)
    }
    /// OPL3 mode: the second register bank, stereo and the extra waveforms.
    pub fn newflag(&self) -> u32 {
        if Self::OPL3_PLUS {
            self.byte(0x105, 0, 1, 0)
        } else {
            0
        }
    }
    fn fourop_enable(&self) -> u32 {
        if Self::OPL3_PLUS {
            self.byte(0x104, 0, 6, 0)
        } else {
            0
        }
    }
    /// A channel's block and FNUM (13 bits).
    pub fn ch_block_freq(&self, choffs: u32) -> u32 {
        (self.byte(0xb0, 0, 5, choffs) << 8) | self.byte(0xa0, 0, 8, choffs)
    }
    fn op_lfo_pm_enable(&self, opoffs: u32) -> u32 {
        self.byte(0x20, 6, 1, opoffs)
    }
    fn op_eg_sustain(&self, opoffs: u32) -> u32 {
        self.byte(0x20, 5, 1, opoffs)
    }
    fn op_ksr(&self, opoffs: u32) -> u32 {
        self.byte(0x20, 4, 1, opoffs)
    }
    fn op_multiple(&self, opoffs: u32) -> u32 {
        self.byte(0x20, 0, 4, opoffs)
    }
    fn op_ksl(&self, opoffs: u32) -> u32 {
        let t = self.byte(0x40, 6, 2, opoffs);
        bit(t, 1) | (bit(t, 0) << 1)
    }
    fn op_total_level(&self, opoffs: u32) -> u32 {
        self.byte(0x40, 0, 6, opoffs)
    }
    fn op_attack_rate(&self, opoffs: u32) -> u32 {
        self.byte(0x60, 4, 4, opoffs)
    }
    fn op_decay_rate(&self, opoffs: u32) -> u32 {
        self.byte(0x60, 0, 4, opoffs)
    }
    fn op_sustain_level(&self, opoffs: u32) -> u32 {
        self.byte(0x80, 4, 4, opoffs)
    }
    fn op_release_rate(&self, opoffs: u32) -> u32 {
        self.byte(0x80, 0, 4, opoffs)
    }
    fn op_waveform(&self, opoffs: u32) -> u32 {
        if self.waveform_enable() != 0 {
            self.byte(0xe0, 0, if self.newflag() != 0 { 3 } else { 2 }, opoffs)
        } else {
            0
        }
    }
    /// A register's value.
    pub fn read(&self, index: u16) -> u8 {
        self.regdata.get(index as usize).copied().unwrap_or(0)
    }
}

/// OPL's phase step: FNUM as a 12-bit fraction, PM by its top 3 bits, the block's shift,
/// the multiple (x.1).
fn phase_step(block_freq: u32, multiple: u32, lfo_raw_pm: i32) -> u32 {
    let mut fnum = bits(block_freq, 0, 10) << 2;
    fnum = fnum.wrapping_add_signed((lfo_raw_pm * bits(block_freq, 7, 3) as i32) >> 1);
    fnum &= 0xfff;
    let block = bits(block_freq, 10, 3);
    let step = (fnum << block) >> 2;
    (step * multiple) >> 1
}

impl<const REV: u8> Registers for OplRegisters<REV> {
    const OUTPUTS: usize = if REV >= 3 { 4 } else { 1 };
    const CHANNELS: usize = if REV >= 3 { 18 } else { 9 };
    const OPERATORS: usize = Self::CHANNELS * 2;
    const DEFAULT_PRESCALE: u32 = if REV >= 4 {
        19
    } else if REV >= 3 {
        8
    } else {
        4
    };
    const EG_CLOCK_DIVIDER: u32 = 1;
    const DYNAMIC_OPS: bool = REV >= 3;
    const MODULATOR_DELAY: bool = REV < 3;
    const REG_MODE: u16 = 0x04;

    fn new() -> Self {
        let mut wf = vec![[0u16; WAVEFORM_LENGTH]; Self::WAVEFORMS];
        for (i, w) in wf[0].iter_mut().enumerate() {
            *w = (abs_sin_attenuation(i as u32) | (bit(i as u32, 9) << 15)) as u16;
        }
        if Self::WAVEFORMS >= 4 {
            let zero = wf[0][0];
            for i in 0..WAVEFORM_LENGTH {
                let (w0, b9, b8) = (wf[0][i], bit(i as u32, 9) != 0, bit(i as u32, 8) != 0);
                wf[1][i] = if b9 { zero } else { w0 };
                wf[2][i] = w0 & 0x7fff;
                wf[3][i] = if b8 { zero } else { w0 & 0x7fff };
                if Self::WAVEFORMS >= 8 {
                    wf[4][i] = if b9 {
                        zero
                    } else {
                        wf[0][(i * 2) % WAVEFORM_LENGTH]
                    };
                    wf[5][i] = if b9 { zero } else { wf[0][(i * 2) & 0x1ff] };
                    wf[6][i] = u16::from(b9) << 15;
                    wf[7][i] = ((if b9 { i ^ 0x13ff } else { i }) << 3) as u16;
                }
            }
        }
        Self {
            lfo_am_counter: 0,
            lfo_pm_counter: 0,
            noise_lfsr: 1,
            lfo_am: 0,
            regdata: vec![0; Self::REGISTERS],
            waveforms: wf,
        }
    }

    fn reset(&mut self) {
        self.regdata.fill(0);
    }

    fn channel_offset(chnum: usize) -> u32 {
        if Self::OPL3_PLUS {
            (chnum % 9) as u32 + 0x100 * (chnum / 9) as u32
        } else {
            chnum as u32
        }
    }

    fn operator_offset(opnum: usize) -> u32 {
        if Self::OPL3_PLUS {
            let o = opnum % 18;
            (o + 2 * (o / 6)) as u32 + 0x100 * (opnum / 18) as u32
        } else {
            (opnum + 2 * (opnum / 6)) as u32
        }
    }

    fn operator_map(&self, map: &mut [u32]) {
        const N: u8 = 0xff;
        if !Self::OPL3_PLUS {
            let fixed = [
                (0, 3),
                (1, 4),
                (2, 5),
                (6, 9),
                (7, 10),
                (8, 11),
                (12, 15),
                (13, 16),
                (14, 17),
            ];
            for (m, (a, b)) in map.iter_mut().zip(fixed) {
                *m = operator_list(a, b, N, N);
            }
            return;
        }
        let f = self.fourop_enable();
        let two = |a: u8, b: u8| operator_list(a, b, N, N);
        let none = operator_list(N, N, N, N);
        for (bank, base) in [(0usize, 0u8), (9, 18)] {
            for k in 0..3u8 {
                let four = bit(f, u32::from(k) + if bank == 0 { 0 } else { 3 }) != 0;
                let (a, b, c, d) = (base + k, base + k + 3, base + k + 6, base + k + 9);
                map[bank + k as usize] = if four {
                    operator_list(a, b, c, d)
                } else {
                    two(a, b)
                };
                map[bank + 3 + k as usize] = if four { none } else { two(c, d) };
                map[bank + 6 + k as usize] = two(base + 12 + k, base + 15 + k);
            }
        }
    }

    fn write(&mut self, index: u16, data: u8) -> Option<(u32, u32)> {
        let i = index as usize;
        if i >= Self::REGISTERS {
            return None;
        }
        // a write to the mode register with the top bit set leaves the low bits
        if index == Self::REG_MODE && data & 0x80 != 0 {
            self.regdata[i] |= 0x80;
        } else {
            self.regdata[i] = data;
        }
        if index == 0xbd {
            let mask = if data & 0x20 != 0 {
                u32::from(data) & 0x1f
            } else {
                0
            };
            return Some((RHYTHM_CHANNEL, mask));
        }
        if index & 0xf0 == 0xb0 {
            let mut channel = u32::from(index & 0x0f);
            if channel < 9 {
                if Self::OPL3_PLUS {
                    channel += 9 * bit(u32::from(index), 8);
                }
                return Some((channel, if data & 0x20 != 0 { 15 } else { 0 }));
            }
        }
        None
    }

    fn clock_noise_and_lfo(&mut self) -> i32 {
        // a 23-bit noise generator for the rhythm section
        let n = self.noise_lfsr << 1;
        self.noise_lfsr = n | (bit(n, 23) ^ bit(n, 9) ^ bit(n, 8) ^ bit(n, 1));
        // the AM LFO: 210*64 steps, a triangle
        let am = u32::from(self.lfo_am_counter);
        self.lfo_am_counter = self.lfo_am_counter.wrapping_add(1);
        if am >= 210 * 64 - 1 {
            self.lfo_am_counter = 0;
        }
        let shift = 9 - 2 * self.lfo_am_depth();
        self.lfo_am = ((if am < 105 * 64 {
            am
        } else {
            210 * 64 + 63 - am
        }) >> shift) as u8;
        // the PM LFO: 8192 steps in 8 chunks, a fraction and sign of FNUM's top bits
        let pm = u32::from(self.lfo_pm_counter);
        self.lfo_pm_counter = self.lfo_pm_counter.wrapping_add(1);
        const PM_SCALE: [i32; 8] = [8, 4, 0, -4, -8, -4, 0, 4];
        PM_SCALE[bits(pm, 10, 3) as usize] >> (self.lfo_pm_depth() ^ 1)
    }

    fn lfo_am_offset(&self, _choffs: u32) -> u32 {
        u32::from(self.lfo_am)
    }

    fn noise_state(&self) -> u32 {
        self.noise_lfsr >> 23
    }

    fn cache_operator_data(&self, choffs: u32, opoffs: u32, cache: &mut OpCache) {
        cache.waveform = self.op_waveform(opoffs) as usize % Self::WAVEFORMS;
        let block_freq = self.ch_block_freq(choffs);
        cache.block_freq = block_freq;
        // the keycode: the block and one of FNUM's next two bits (reversed from the
        // manual)
        let keycode = (bits(block_freq, 10, 3) << 1) | bit(block_freq, 9 - self.note_select());
        cache.detune = 0;
        // the multiple as x.1: 0, 1, 2, ... 10, 10, 12, 12, 15, 15 (0 means 0.5)
        let multiple = self.op_multiple(opoffs);
        cache.multiple = ((multiple & 0xe) | bit(0xc2aa, multiple)) * 2;
        if cache.multiple == 0 {
            cache.multiple = 1;
        }
        cache.phase_step = if self.op_lfo_pm_enable(opoffs) == 0 {
            phase_step(cache.block_freq, cache.multiple, 0)
        } else {
            PHASE_STEP_DYNAMIC
        };
        cache.total_level = self.op_total_level(opoffs) << 3;
        let ksl = self.op_ksl(opoffs);
        if ksl != 0 {
            cache.total_level +=
                key_scale_atten(bits(block_freq, 10, 3), bits(block_freq, 6, 4)) << ksl;
        }
        // a 4-bit sustain level, 15 meaning 31
        let mut sustain = self.op_sustain_level(opoffs);
        sustain |= (sustain + 1) & 0x10;
        cache.eg_sustain = sustain << 5;
        let ksrval = keycode >> (2 * (self.op_ksr(opoffs) ^ 1));
        cache.eg_rate[EG_ATTACK] = effective_rate(self.op_attack_rate(opoffs) * 4, ksrval) as u8;
        cache.eg_rate[EG_DECAY] = effective_rate(self.op_decay_rate(opoffs) * 4, ksrval) as u8;
        cache.eg_rate[EG_SUSTAIN] = if self.op_eg_sustain(opoffs) != 0 {
            0
        } else {
            effective_rate(self.op_release_rate(opoffs) * 4, ksrval) as u8
        };
        cache.eg_rate[EG_RELEASE] = effective_rate(self.op_release_rate(opoffs) * 4, ksrval) as u8;
        cache.eg_rate[EG_DEPRESS] = 0x3f;
    }

    fn compute_phase_step(
        &self,
        _choffs: u32,
        opoffs: u32,
        cache: &OpCache,
        lfo_raw_pm: i32,
    ) -> u32 {
        let pm = if self.op_lfo_pm_enable(opoffs) != 0 {
            lfo_raw_pm
        } else {
            0
        };
        phase_step(cache.block_freq, cache.multiple, pm)
    }

    fn waveform(&self, index: usize) -> &[u16; WAVEFORM_LENGTH] {
        &self.waveforms[index]
    }

    fn rhythm_enable(&self) -> bool {
        self.byte(0xbd, 5, 1, 0) != 0
    }

    fn op_lfo_am_enable(&self, opoffs: u32) -> u32 {
        self.byte(0x20, 7, 1, opoffs)
    }

    fn ch_feedback(&self, choffs: u32) -> u32 {
        self.byte(0xc0, 1, 3, choffs)
    }

    fn ch_algorithm(&self, choffs: u32) -> u32 {
        let a = self.byte(0xc0, 0, 1, choffs);
        if Self::OPL3_PLUS {
            a | 8 | (self.byte(0xc3, 0, 1, choffs) << 1)
        } else {
            a
        }
    }

    fn ch_output_any(&self, choffs: u32) -> u32 {
        if self.newflag() != 0 {
            self.byte(0xc0, 4, 4, choffs)
        } else {
            1
        }
    }

    fn ch_output(&self, choffs: u32, n: usize) -> u32 {
        if self.newflag() != 0 {
            self.byte(0xc0, 4 + n as u32, 1, choffs)
        } else {
            match n {
                0 => 1,
                1 => u32::from(Self::OPL3_PLUS),
                _ => 0,
            }
        }
    }
}

/// An OPL chip of revision `REV` (1 YM3526, 2 YM3812, 3 YMF262): register writes in,
/// samples out at its own rate (`sample_rate`).
pub struct Opl<const REV: u8> {
    fm: Engine<OplRegisters<REV>>,
}

pub type Ym3526 = Opl<1>;
pub type Ym3812 = Opl<2>;
pub type Ymf262 = Opl<3>;

impl<const REV: u8> Opl<REV> {
    pub fn new() -> Self {
        let mut fm = Engine::new();
        fm.reset();
        Self { fm }
    }

    /// The rate it renders at when clocked at `clock` Hz.
    pub fn sample_rate(&self, clock: u32) -> u32 {
        self.fm.sample_rate(clock)
    }

    /// Writes `data` to register `reg` of bank `port` (OPL3: 0 or 1; the others: 0).
    pub fn write(&mut self, port: u8, reg: u8, data: u8) {
        let mut address = u16::from(reg);
        if REV >= 3 && port & 1 != 0 {
            address |= 0x100;
            // in OPL2 mode the second bank is the first, but for 0x105
            if self.fm.regs.newflag() == 0 && address != 0x105 {
                address &= 0xff;
            }
        }
        self.fm.write(address, data);
    }

    /// One sample: left and right (OPL3: its outputs A and B; the others mono), 16-bit.
    pub fn generate(&mut self) -> (i32, i32) {
        let (l, r) = self.generate_wide();
        (l.clamp(-32768, 32767), r.clamp(-32768, 32767))
    }

    /// One sample as [`Self::generate`], but the OPL3's sum not clamped to 16 bits (its
    /// DAC would clip the loudest; a player may scale it down instead).
    pub fn generate_wide(&mut self) -> (i32, i32) {
        let all = (1 << <OplRegisters<REV> as Registers>::CHANNELS) - 1;
        self.fm.clock(all);
        let mut out = [0i32; 4];
        if REV >= 3 {
            self.fm.output(&mut out, 0, 32767, all);
            (out[0], out[1])
        } else {
            self.fm.output(&mut out, 1, 32767, all);
            let v = roundtrip_fp(out[0]);
            (v, v)
        }
    }

    pub fn engine(&self) -> &Engine<OplRegisters<REV>> {
        &self.fm
    }
}

impl<const REV: u8> Default for Opl<REV> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain OPL2 note: a sine at the frequency its FNUM and block say.
    #[test]
    fn a_note_sounds_at_its_pitch() {
        let mut chip = Ym3812::new();
        let clock = 3_579_545;
        let rate = chip.sample_rate(clock);
        assert_eq!(rate, 49_715);
        // channel 0: operator 0 a silent modulator, operator 3 a sustained sine carrier
        // (0x20 bit 5: the note holds until its key is off)
        for (reg, val) in [
            (0x20, 0x21),
            (0x40, 0x3f),
            (0x60, 0xf0),
            (0x80, 0x07),
            (0x23, 0x21),
            (0x43, 0x00),
            (0x63, 0xf0),
            (0x83, 0x07),
            (0xc0, 0x01),
            // 440 Hz: fnum = 440 * 2^(20 - block) / rate, block 4 -> 580
            (0xa0, (580 & 0xff) as u8),
            (0xb0, 0x20 | (4 << 2) | (580 >> 8) as u8),
        ] {
            chip.write(0, reg, val);
        }
        let n = rate as usize;
        let samples: Vec<i32> = (0..n).map(|_| chip.generate().0).collect();
        let peak = samples.iter().map(|s| s.abs()).max().unwrap();
        assert!(peak > 1000, "peak {peak}");
        let crossings = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((436..=444).contains(&crossings), "{crossings} Hz");
        // key off: the release brings it down to silence
        chip.write(0, 0xb0, (4 << 2) | (580 >> 8) as u8);
        let tail: Vec<i32> = (0..n).map(|_| chip.generate().0).collect();
        assert!(tail[n - 100..].iter().all(|s| s.abs() < 64));
    }

    /// OPL3 mode: a channel goes to the outputs its register says.
    #[test]
    fn opl3_stereo() {
        let mut chip = Ymf262::new();
        chip.write(1, 0x05, 0x01); // OPL3 mode
        for (reg, val) in [
            (0x20, 0x01),
            (0x40, 0x3f),
            (0x60, 0xf0),
            (0x80, 0x07),
            (0x23, 0x01),
            (0x43, 0x00),
            (0x63, 0xf0),
            (0x83, 0x07),
            (0xc0, 0x10 | 0x01), // left only
            (0xa0, 0x44),
            (0xb0, 0x20 | (4 << 2) | 0x02),
        ] {
            chip.write(0, reg, val);
        }
        let mut l = 0;
        let mut r = 0;
        for _ in 0..5000 {
            let (a, b) = chip.generate();
            l = l.max(a.abs());
            r = r.max(b.abs());
        }
        assert!(l > 1000 && r == 0, "left {l}, right {r}");
    }
}
