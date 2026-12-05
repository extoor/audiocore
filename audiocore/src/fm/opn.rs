//! The OPN family's registers and the YM2203's FM part, a port of ymfm's
//! `opn_registers_base<false>` and `ym2203` (`ymfm_opn.h`, `ymfm_opn.cpp`, ymfm's
//! `detune_adjustment`), its license in [`super`]. The YM2203's SSG (an AY-compatible
//! part) and its timers are left out: the music it plays here drives the FM voices only.

// The port keeps ymfm's integer widths and wrapping on purpose.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use super::{
    EG_ATTACK, EG_DECAY, EG_RELEASE, EG_SUSTAIN, Engine, OpCache, Registers, WAVEFORM_LENGTH,
    abs_sin_attenuation, bit, bits, effective_rate, operator_list, roundtrip_fp,
};

/// Registers of the OPN (YM2203): three 4-operator channels.
pub struct OpnRegisters {
    regdata: Box<[u8; 0x100]>,
    waveform: Box<[u16; WAVEFORM_LENGTH]>,
}

/// A 5-bit key code and a 3-bit detune as a signed phase displacement (ymfm's table,
/// checked by it against Nuked's equations).
fn detune_adjustment(detune: u32, keycode: u32) -> i32 {
    #[rustfmt::skip]
    const TABLE: [[u8; 4]; 32] = [
        [0, 0, 1, 2], [0, 0, 1, 2], [0, 0, 1, 2], [0, 0, 1, 2],
        [0, 1, 2, 2], [0, 1, 2, 3], [0, 1, 2, 3], [0, 1, 2, 3],
        [0, 1, 2, 4], [0, 1, 3, 4], [0, 1, 3, 4], [0, 1, 3, 5],
        [0, 2, 4, 5], [0, 2, 4, 6], [0, 2, 4, 6], [0, 2, 5, 7],
        [0, 2, 5, 8], [0, 3, 6, 8], [0, 3, 6, 9], [0, 3, 7, 10],
        [0, 4, 8, 11], [0, 4, 8, 12], [0, 4, 9, 13], [0, 5, 10, 14],
        [0, 5, 11, 16], [0, 6, 12, 17], [0, 6, 13, 19], [0, 7, 14, 20],
        [0, 8, 16, 22], [0, 8, 16, 22], [0, 8, 16, 22], [0, 8, 16, 22],
    ];
    let result = i32::from(TABLE[keycode as usize & 31][detune as usize & 3]);
    if bit(detune, 2) != 0 { -result } else { result }
}

impl OpnRegisters {
    fn byte(&self, offset: u32, start: u32, count: u32, extra: u32) -> u32 {
        bits(
            u32::from(self.regdata[((offset + extra) & 0xff) as usize]),
            start,
            count,
        )
    }

    /// Block and frequency number: 6 bits of the high register, 8 of the low.
    fn block_freq(&self, high: u32, low: u32, extra: u32) -> u32 {
        (self.byte(high, 0, 6, extra) << 8) | self.byte(low, 0, 8, extra)
    }

    fn multi_freq(&self) -> bool {
        self.byte(0x27, 6, 2, 0) != 0
    }

    fn multi_block_freq(&self, num: u32) -> u32 {
        self.block_freq(0xac, 0xa8, num)
    }

    fn ch_block_freq(&self, choffs: u32) -> u32 {
        self.block_freq(0xa4, 0xa0, choffs)
    }

    pub fn read(&self, index: u8) -> u8 {
        self.regdata[usize::from(index)]
    }
}

impl Registers for OpnRegisters {
    const OUTPUTS: usize = 1;
    const CHANNELS: usize = 3;
    const OPERATORS: usize = 12;
    const DEFAULT_PRESCALE: u32 = 6;
    const EG_CLOCK_DIVIDER: u32 = 3;
    const DYNAMIC_OPS: bool = false;
    const MODULATOR_DELAY: bool = false;
    const EG_HAS_SSG: bool = true;
    const REG_MODE: u16 = 0x27;

    fn new() -> Self {
        let mut waveform = Box::new([0u16; WAVEFORM_LENGTH]);
        for (i, w) in waveform.iter_mut().enumerate() {
            *w = (abs_sin_attenuation(i as u32) | (bit(i as u32, 9) << 15)) as u16;
        }
        Self {
            regdata: Box::new([0; 0x100]),
            waveform,
        }
    }

    fn reset(&mut self) {
        self.regdata.fill(0);
    }

    fn channel_offset(chnum: usize) -> u32 {
        chnum as u32
    }

    fn operator_offset(opnum: usize) -> u32 {
        (opnum + opnum / 3) as u32
    }

    fn operator_map(&self, map: &mut [u32]) {
        // the order in the map is carrier 1, carrier 2, modulator 1, modulator 2
        const MAP: [u32; 3] = [
            operator_list(0, 6, 3, 9),
            operator_list(1, 7, 4, 10),
            operator_list(2, 8, 5, 11),
        ];
        map[..3].copy_from_slice(&MAP);
    }

    fn write(&mut self, index: u16, data: u8) -> Option<(u32, u32)> {
        let index = u32::from(index) & 0xff;
        // 0xa0-0xaf are latched pairs, the latches kept in the unused 0xb8-0xbf
        if index & 0xf0 == 0xa0 {
            if bits(index, 0, 2) == 3 {
                return None;
            }
            let latch = (0xb8 | bit(index, 3)) as usize;
            if bit(index, 2) != 0 {
                self.regdata[latch] = data & 0x3f;
            } else {
                self.regdata[index as usize] = data;
                self.regdata[(index | 4) as usize] = self.regdata[latch];
            }
            return None;
        }
        if index & 0xf8 == 0xb8 {
            return None;
        }
        self.regdata[index as usize] = data;
        if index == 0x28 {
            let channel = bits(u32::from(data), 0, 2);
            if channel == 3 {
                return None;
            }
            return Some((channel, bits(u32::from(data), 4, 4)));
        }
        None
    }

    fn clock_noise_and_lfo(&mut self) -> i32 {
        // no noise and no LFO on the OPN
        0
    }

    fn lfo_am_offset(&self, _choffs: u32) -> u32 {
        // no LFO: the AM sensitivity is 0, a shift of 7 of a zero value
        0
    }

    fn cache_operator_data(&self, choffs: u32, opoffs: u32, cache: &mut OpCache) {
        cache.waveform = 0;
        let mut block_freq = self.ch_block_freq(choffs);
        // channel 2's multi-frequency mode: operators of their own frequencies
        if self.multi_freq() && choffs == 2 {
            match opoffs {
                2 => block_freq = self.multi_block_freq(1),
                10 => block_freq = self.multi_block_freq(2),
                6 => block_freq = self.multi_block_freq(0),
                _ => {}
            }
        }
        cache.block_freq = block_freq;
        // the keycode: the top 4 bits and, for the last, the next three FNUM bits
        let mut keycode = bits(block_freq, 10, 4) << 1;
        keycode |= bit(0xfe80, bits(block_freq, 7, 4));
        cache.detune = detune_adjustment(self.byte(0x30, 4, 3, opoffs), keycode);
        cache.multiple = self.byte(0x30, 0, 4, opoffs) * 2;
        if cache.multiple == 0 {
            cache.multiple = 1;
        }
        cache.phase_step = self.compute_phase_step(choffs, opoffs, cache, 0);
        cache.total_level = self.byte(0x40, 0, 7, opoffs) << 3;
        // 4-bit sustain level, 15 meaning 31
        let mut sustain = self.byte(0x80, 4, 4, opoffs);
        sustain |= (sustain + 1) & 0x10;
        cache.eg_sustain = sustain << 5;
        let ksrval = keycode >> (self.byte(0x50, 6, 2, opoffs) ^ 3);
        cache.eg_rate[EG_ATTACK] = effective_rate(self.byte(0x50, 0, 5, opoffs) * 2, ksrval) as u8;
        cache.eg_rate[EG_DECAY] = effective_rate(self.byte(0x60, 0, 5, opoffs) * 2, ksrval) as u8;
        cache.eg_rate[EG_SUSTAIN] = effective_rate(self.byte(0x70, 0, 5, opoffs) * 2, ksrval) as u8;
        cache.eg_rate[EG_RELEASE] =
            effective_rate(self.byte(0x80, 0, 4, opoffs) * 4 + 2, ksrval) as u8;
    }

    fn compute_phase_step(
        &self,
        _choffs: u32,
        _opoffs: u32,
        cache: &OpCache,
        _lfo_raw_pm: i32,
    ) -> u32 {
        let fnum = bits(cache.block_freq, 0, 11) << 1;
        let block = bits(cache.block_freq, 11, 3);
        let mut phase_step = (fnum << block) >> 2;
        phase_step = phase_step.wrapping_add_signed(cache.detune);
        // clamped to 17 bits in case the detune overflows
        phase_step &= 0x1ffff;
        (phase_step * cache.multiple) >> 1
    }

    fn waveform(&self, _index: usize) -> &[u16; WAVEFORM_LENGTH] {
        &self.waveform
    }

    fn op_ssg_eg_enable(&self, opoffs: u32) -> u32 {
        self.byte(0x90, 3, 1, opoffs)
    }

    fn op_ssg_eg_mode(&self, opoffs: u32) -> u32 {
        self.byte(0x90, 0, 3, opoffs)
    }

    fn op_lfo_am_enable(&self, _opoffs: u32) -> u32 {
        0
    }

    fn ch_feedback(&self, choffs: u32) -> u32 {
        self.byte(0xb0, 3, 3, choffs)
    }

    fn ch_algorithm(&self, choffs: u32) -> u32 {
        self.byte(0xb0, 0, 3, choffs)
    }

    fn ch_output_any(&self, _choffs: u32) -> u32 {
        1
    }

    fn ch_output(&self, _choffs: u32, n: usize) -> u32 {
        u32::from(n == 0)
    }
}

/// The FM part of a YM2203: register writes in, samples out at its FM rate (clock / 72
/// at the default prescale).
pub struct Ym2203 {
    fm: Engine<OpnRegisters>,
}

impl Ym2203 {
    pub fn new() -> Self {
        let mut fm = Engine::new();
        fm.reset();
        Self { fm }
    }

    /// The FM rate for a chip clocked at `clock` Hz.
    pub fn sample_rate(&self, clock: u32) -> u32 {
        self.fm.sample_rate(clock)
    }

    /// Writes `data` to register `reg`. The SSG's (0x00-0x0F) and the prescale's
    /// (0x2D-0x2F) are not taken.
    pub fn write(&mut self, reg: u8, data: u8) {
        if reg < 0x10 || (0x2d..=0x2f).contains(&reg) {
            return;
        }
        self.fm.write(u16::from(reg), data);
    }

    /// One FM sample: the three channels, 14-bit each, summed without clipping, then
    /// through the chip's 10.3 floating-point DAC.
    pub fn generate(&mut self) -> i32 {
        let all = (1 << <OpnRegisters as Registers>::CHANNELS) - 1;
        self.fm.clock(all);
        let mut out = [0i32; 4];
        self.fm.output(&mut out, 0, 32767, all);
        roundtrip_fp(out[0])
    }

    pub fn engine(&self) -> &Engine<OpnRegisters> {
        &self.fm
    }
}

impl Default for Ym2203 {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain note: algorithm 7 (all carriers), one operator at full level, the pitch
    /// its FNUM and block say.
    #[test]
    fn a_note_sounds_at_its_pitch() {
        let mut chip = Ym2203::new();
        let clock = 3_500_000;
        let rate = chip.sample_rate(clock);
        assert_eq!(rate, 48_611);
        for op in [0x00u8, 0x04, 0x08, 0x0c] {
            chip.write(0x30 + op, 0x01); // multiple 1
            chip.write(0x40 + op, if op == 0 { 0 } else { 0x7f });
            chip.write(0x50 + op, 0x1f); // fastest attack
            chip.write(0x80 + op, 0x0f);
        }
        chip.write(0xb0, 0x07);
        // 440 Hz: fnum = 440 * 2^(21 - block) / rate, block 4 -> 1186
        let fnum: u16 = 1186;
        chip.write(0xa4, (4 << 3) | (fnum >> 8) as u8);
        chip.write(0xa0, (fnum & 0xff) as u8);
        chip.write(0x28, 0xf0);
        let n = rate as usize;
        let samples: Vec<i32> = (0..n).map(|_| chip.generate()).collect();
        let peak = samples.iter().map(|s| s.abs()).max().unwrap();
        assert!(peak > 1000, "peak {peak}");
        let crossings = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((436..=444).contains(&crossings), "{crossings} Hz");
        chip.write(0x28, 0x00);
        let tail: Vec<i32> = (0..n).map(|_| chip.generate()).collect();
        assert!(tail[n - 100..].iter().all(|s| s.abs() < 64));
    }

    #[test]
    fn the_frequency_is_latched() {
        let mut chip = Ym2203::new();
        chip.write(0xa5, 0x22);
        assert_eq!(
            chip.engine().regs.read(0xa5),
            0,
            "the high byte waits for the low"
        );
        chip.write(0xa1, 0x44);
        assert_eq!(chip.engine().regs.read(0xa5), 0x22);
        assert_eq!(chip.engine().regs.read(0xa1), 0x44);
    }
}
