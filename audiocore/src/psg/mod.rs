//! The AY-3-8910 / YM2149: the [psg](https://github.com/thedjinn/psg-rs) crate by Emil Loer
//! (Ayumi by Peter Sovietov in Rust), taken in with three changes to sound as ZXTune does
//! (measured against its renders, see `ay`):
//!
//! - the volume tables (16 levels of the AY, 32 of the YM's envelope);
//! - a channel's gain on each side set freely (ZXTune's ABC puts B at 60% on both);
//! - a resonant low-pass (9.65 kHz, Q 1) on the oversampled signal, before decimation, as
//!   the soft top of ZXTune's interpolated output.
//!
//! The crate's license:
//!
//! Copyright (c) 2023 Emil Loer
//! Copyright (c) 2023 Peter Sovietov
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

mod channel;
mod dc_filter;
mod decimator;
mod envelope_generator;
mod interpolator;
mod noise_generator;

pub use channel::Channel;
use dc_filter::DCFilter;
use decimator::{DECIMATE_FACTOR, Decimator, FIR_SIZE};
use envelope_generator::EnvelopeGenerator;
use interpolator::Interpolator;
use noise_generator::NoiseGenerator;

/// The AY's 16 levels (each twice: the table is indexed by 5-bit levels), as ZXTune plays
/// them.
const AY_DAC_TABLE: [f64; 32] = [
    0.0, 0.0, 0.0115, 0.0115, 0.0174, 0.0174, 0.0267, 0.0267, 0.0396, 0.0396, 0.0585, 0.0585,
    0.0819, 0.0819, 0.1345, 0.1345, 0.1587, 0.1587, 0.2544, 0.2544, 0.3553, 0.3553, 0.4461, 0.4461,
    0.5636, 0.5636, 0.7080, 0.7080, 0.8423, 0.8423, 1.0, 1.0,
];

/// The YM's 32 levels of the envelope (a fixed level `v` is `2v + 1`), as ZXTune plays them.
const YM_DAC_TABLE: [f64; 32] = [
    0.0, 0.0, 0.0033, 0.0059, 0.0088, 0.0112, 0.0142, 0.0176, 0.0225, 0.0279, 0.0350, 0.0394,
    0.0472, 0.0570, 0.0668, 0.0763, 0.0907, 0.1090, 0.1282, 0.1465, 0.1742, 0.2080, 0.2425, 0.2779,
    0.3312, 0.3981, 0.4651, 0.5317, 0.6318, 0.7535, 0.8772, 1.0,
];

/// The low-pass on the oversampled signal: cutoff and Q.
const LOWPASS_HZ: f64 = 9650.0;
const LOWPASS_Q: f64 = 1.0;

/// The chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipType {
    /// General Instrument AY-3-8910: 16 levels, the envelope's too.
    AY,
    /// Yamaha YM2149: the envelope in 32 steps.
    YM,
}

impl ChipType {
    fn table(self) -> &'static [f64; 32] {
        match self {
            Self::AY => &AY_DAC_TABLE,
            Self::YM => &YM_DAC_TABLE,
        }
    }
}

/// A biquad low-pass (RBJ), one channel.
#[derive(Debug, Clone, Copy, Default)]
struct Lowpass {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Lowpass {
    fn new(cutoff: f64, q: f64, rate: f64) -> Self {
        let w = std::f64::consts::TAU * cutoff / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let b1 = (1.0 - cos) / a0;
        Self {
            b: [b1 / 2.0, b1, b1 / 2.0],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            ..Self::default()
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// The programmable sound generator.
pub struct PSG {
    channels: [Channel; 3],
    noise_generator: NoiseGenerator,
    envelope_generator: EnvelopeGenerator,

    log2lin_table: &'static [f64; 32],

    // Clock signal
    x: f64,
    step: f64,

    // Interpolators
    left_interpolator: Interpolator,
    right_interpolator: Interpolator,

    // The low-pass, on the oversampled signal
    left_lowpass: Lowpass,
    right_lowpass: Lowpass,

    // Decimators (anti-alias filters)
    left_decimator: Decimator,
    right_decimator: Decimator,
    decimator_index: usize,

    // DC filter
    dc_filter: DCFilter,
}

impl PSG {
    /// A chip at `clock_rate` rendered at `sample_rate`; `None` if the clock is too high for
    /// the rate (above 128 times it). An AY.
    pub fn new(clock_rate: f64, sample_rate: u32) -> Option<Self> {
        #[allow(clippy::cast_precision_loss)] // 8
        let oversampled = f64::from(sample_rate) * DECIMATE_FACTOR as f64;
        let step = clock_rate / (oversampled * 8.0);
        if step >= 1.0 {
            return None;
        }
        let lowpass = Lowpass::new(LOWPASS_HZ, LOWPASS_Q, oversampled);
        Some(Self {
            channels: [Channel::new(), Channel::new(), Channel::new()],
            noise_generator: NoiseGenerator::new(),
            envelope_generator: EnvelopeGenerator::new(),
            log2lin_table: ChipType::AY.table(),
            x: 0.0,
            step,
            left_interpolator: Interpolator::new(),
            right_interpolator: Interpolator::new(),
            left_lowpass: lowpass,
            right_lowpass: lowpass,
            left_decimator: Decimator::new(),
            right_decimator: Decimator::new(),
            decimator_index: 0,
            dc_filter: DCFilter::new(),
        })
    }

    /// The chip's kind (its volume tables).
    pub fn set_chip_type(&mut self, chip_type: ChipType) {
        self.log2lin_table = chip_type.table();
    }

    /// One chip clock tick (of 8 master clocks): the left and right levels.
    fn render_tick(&mut self) -> (f64, f64) {
        let noise = self.noise_generator.render();
        let envelope = self.envelope_generator.render();

        self.channels
            .iter_mut()
            .fold((0.0, 0.0), |(left, right), channel| {
                let mut level = (channel.render() | u8::from(channel.tone_off))
                    & (noise | u8::from(channel.noise_off));

                level *= if channel.envelope_on {
                    envelope
                } else {
                    channel.amplitude * 2 + 1
                };

                let amplitude = self.log2lin_table[usize::from(level & 31)];

                (
                    left + amplitude * channel.pan_left,
                    right + amplitude * channel.pan_right,
                )
            })
    }

    /// The next output frame: left and right.
    pub fn render(&mut self) -> (f64, f64) {
        let decimator_start = FIR_SIZE - self.decimator_index * DECIMATE_FACTOR;

        self.decimator_index = (self.decimator_index + 1) % (FIR_SIZE / DECIMATE_FACTOR - 1);

        // fill the decimator buffers in reverse
        for offset in (0..DECIMATE_FACTOR).rev() {
            self.x += self.step;

            if self.x >= 1.0 {
                self.x -= 1.0;

                let (left, right) = self.render_tick();

                self.left_interpolator.feed(left);
                self.right_interpolator.feed(right);
            }

            self.left_decimator.buffer[decimator_start + offset] = self
                .left_lowpass
                .run(self.left_interpolator.interpolate(self.x));
            self.right_decimator.buffer[decimator_start + offset] = self
                .right_lowpass
                .run(self.right_interpolator.interpolate(self.x));
        }

        self.dc_filter.render(
            self.left_decimator.render(decimator_start),
            self.right_decimator.render(decimator_start),
        )
    }

    /// Channel `index` (0..3).
    pub fn channel_mut(&mut self, index: u8) -> &mut Channel {
        &mut self.channels[usize::from(index)]
    }

    /// Sets a register (0..=13; the others are ignored).
    pub fn set_register(&mut self, register: u8, value: u8) {
        match register {
            0 => self.channels[0].set_period_lsb(value),
            1 => self.channels[0].set_period_msb(value),
            2 => self.channels[1].set_period_lsb(value),
            3 => self.channels[1].set_period_msb(value),
            4 => self.channels[2].set_period_lsb(value),
            5 => self.channels[2].set_period_msb(value),
            6 => self.noise_generator.set_period(value),
            7 => {
                for (c, ch) in self.channels.iter_mut().enumerate() {
                    ch.set_tone_disabled(value & (1 << c) != 0);
                    ch.set_noise_disabled(value & (8 << c) != 0);
                }
            }
            8 => self.channels[0].set_amplitude_and_envelope_enabled(value),
            9 => self.channels[1].set_amplitude_and_envelope_enabled(value),
            10 => self.channels[2].set_amplitude_and_envelope_enabled(value),
            11 => self.envelope_generator.set_period_lsb(value),
            12 => self.envelope_generator.set_period_msb(value),
            13 => self.envelope_generator.set_shape(value),
            _ => (),
        }
    }
}
