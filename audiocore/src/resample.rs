//! Sample-rate conversion of a stereo stream: a windowed-sinc (Kaiser) filter, polyphase.
//!
//! A stream at another rate than the audio output plays through here, once: the output
//! runs at the device's own rate, so nothing else converts it again. The filter keeps the
//! band flat up to 90% of the lower of the two Nyquist frequencies (19.8 kHz at 44.1 kHz)
//! and takes everything from the Nyquist frequency on down by about 120 dB, so no image
//! or alias reaches the audible band. Its coefficients are a table of `PHASES` + 1 phases,
//! the ones in between interpolated linearly (an error far below the stopband).
//!
//! Output frame `n` is the input at time `n * in_rate / out_rate`: the first output frame
//! is the first input frame, and a stream of `N` input frames gives
//! `ceil(N * out_rate / in_rate)` output frames, so a track keeps its length and its place.

/// Phases of the coefficient table.
const PHASES: usize = 512;
/// The stopband's attenuation the Kaiser window is shaped for, dB.
const ATTENUATION: f64 = 120.0;
/// The passband's edge and the stopband's start, as fractions of the lower Nyquist rate.
const PASS: f64 = 0.90;
const STOP: f64 = 1.0;

/// Zeroth-order modified Bessel function of the first kind (its series).
pub(crate) fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..64 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

pub struct Resampler {
    /// Input frames per output frame.
    step: f64,
    /// Taps on each side of the centre (`2 * half` in all), in input frames.
    half: usize,
    /// `(PHASES + 1) * 2 * half` coefficients, phase after phase.
    table: Vec<f32>,
    /// Interleaved stereo input; `buf[0]` is input frame `base` (negative at the start:
    /// the silence before the stream).
    buf: Vec<f32>,
    base: i64,
    /// Output frames given so far.
    out: u64,
    /// Input frames pushed (the stream's own, not the silence around it).
    fed: u64,
    finished: bool,
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let (fin, fout) = (f64::from(in_rate.max(1)), f64::from(out_rate.max(1)));
        // the lower Nyquist rate, as a fraction of the input's
        let m = (fout / fin).min(1.0);
        // the cutoff between the passband's edge and the stopband's start, in cycles per
        // input frame; the transition band's width sets the length (Kaiser's estimate)
        let fc = 0.5 * m * (PASS + STOP) / 2.0;
        let width = 0.5 * m * (STOP - PASS);
        let taps = ((ATTENUATION - 7.95) / (14.36 * width)).ceil() as usize;
        let half = taps.div_ceil(2).max(2);
        let beta = 0.1102 * (ATTENUATION - 8.7);
        let i0b = bessel_i0(beta);
        let n = 2 * half;
        let mut table = vec![0f32; (PHASES + 1) * n];
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row = &mut table[p * n..(p + 1) * n];
            let mut sum = 0.0;
            let mut coef = vec![0f64; n];
            for (k, c) in coef.iter_mut().enumerate() {
                // the distance of tap k from the output's time, in input frames
                let t = frac + (half - 1) as f64 - k as f64;
                let u = t / half as f64;
                if u.abs() >= 1.0 {
                    continue;
                }
                let x = 2.0 * fc * t;
                let sinc = if x.abs() < 1e-12 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                *c = 2.0 * fc * sinc * bessel_i0(beta * (1.0 - u * u).sqrt()) / i0b;
                sum += *c;
            }
            // every phase passes a constant unchanged
            for (r, c) in row.iter_mut().zip(&coef) {
                *r = (c / sum) as f32;
            }
        }
        // the silence before the stream: the first output frame's taps reach back
        let base = -(half as i64 - 1);
        Self {
            step: fin / fout,
            half,
            table,
            buf: vec![0.0; 2 * (half - 1)],
            base,
            out: 0,
            fed: 0,
            finished: false,
        }
    }

    /// Input frames still to push before `frames` more output frames can be read.
    pub fn need(&self, frames: usize) -> usize {
        if frames == 0 || self.finished {
            return 0;
        }
        let last = ((self.out + frames as u64 - 1) as f64 * self.step).floor() as i64;
        let want = last + self.half as i64 + 1;
        let have = self.base + (self.buf.len() / 2) as i64;
        (want - have).max(0) as usize
    }

    /// Interleaved stereo input frames.
    pub fn push(&mut self, input: &[f32]) {
        if self.finished {
            return;
        }
        let input = &input[..input.len() / 2 * 2];
        self.buf.extend_from_slice(input);
        self.fed += (input.len() / 2) as u64;
    }

    /// No more input: the silence after it lets the last output frames be read.
    pub fn finish(&mut self) {
        if !self.finished {
            self.buf.resize(self.buf.len() + 2 * self.half, 0.0);
            self.finished = true;
        }
    }

    /// Output frames in all, once finished.
    fn total(&self) -> u64 {
        (self.fed as f64 / self.step).ceil() as u64
    }

    /// True once finished and every output frame has been read.
    pub fn ended(&self) -> bool {
        self.finished && self.out >= self.total()
    }

    /// Up to `dst.len() / 2` interleaved stereo output frames; returns how many.
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let n = 2 * self.half;
        let frames = (self.buf.len() / 2) as i64;
        let mut done = 0;
        for o in dst.as_chunks_mut::<2>().0 {
            if self.finished && self.out >= self.total() {
                break;
            }
            let x = self.out as f64 * self.step;
            let i = x.floor();
            let first = i as i64 - self.half as i64 + 1 - self.base;
            if first < 0 || first + n as i64 > frames {
                break;
            }
            let ph = (x - i) * PHASES as f64;
            let p = (ph as usize).min(PHASES - 1);
            let f = (ph - p as f64) as f32;
            let (a, b) = (
                &self.table[p * n..(p + 1) * n],
                &self.table[(p + 1) * n..(p + 2) * n],
            );
            let src = &self.buf[2 * first as usize..2 * (first as usize + n)];
            let (mut l0, mut r0, mut l1, mut r1) = (0f32, 0f32, 0f32, 0f32);
            for ((s, &ca), &cb) in src.as_chunks::<2>().0.iter().zip(a).zip(b) {
                l0 += s[0] * ca;
                r0 += s[1] * ca;
                l1 += s[0] * cb;
                r1 += s[1] * cb;
            }
            o[0] = l0 + (l1 - l0) * f;
            o[1] = r0 + (r1 - r0) * f;
            self.out += 1;
            done += 1;
        }
        // let go of the input no output frame reaches any more
        let next = (self.out as f64 * self.step).floor() as i64 - self.half as i64 + 1;
        let drop = (next - self.base).clamp(0, frames) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// Resamples `input` (stereo) whole, in uneven chunks as a player feeds it.
    fn run(input: &[f32], fin: u32, fout: u32) -> Vec<f32> {
        let mut r = Resampler::new(fin, fout);
        let mut out = Vec::new();
        let mut buf = [0f32; 2 * 300];
        let mut at = 0;
        let mut k = 0;
        while at < input.len() {
            let n = 2 * (37 + (k * 101) % 900);
            k += 1;
            let end = (at + n).min(input.len());
            r.push(&input[at..end]);
            at = end;
            loop {
                let g = r.read(&mut buf);
                if g == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..2 * g]);
            }
        }
        r.finish();
        loop {
            let g = r.read(&mut buf);
            if g == 0 {
                break;
            }
            out.extend_from_slice(&buf[..2 * g]);
        }
        assert!(r.ended());
        out
    }

    fn tone(freq: f64, rate: u32, frames: usize, amp: f64) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = (amp * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin()) as f32;
                [v, -v]
            })
            .collect()
    }

    /// Error of `out` against the ideal tone, dB below the tone, away from the ends.
    fn error_db(out: &[f32], freq: f64, rate: u32, amp: f64) -> f64 {
        let frames = out.len() / 2;
        let (mut sig, mut err) = (0f64, 0f64);
        for i in frames / 10..frames * 9 / 10 {
            let want = amp * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin();
            for (c, w) in [(0, want), (1, -want)] {
                let d = f64::from(out[2 * i + c]) - w;
                sig += w * w;
                err += d * d;
            }
        }
        10.0 * (sig / err).log10()
    }

    /// RMS level away from the ends, dB of full scale.
    fn rms_db(out: &[f32]) -> f64 {
        let part = &out[out.len() / 10..out.len() * 9 / 10];
        let s: f64 = part.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
        10.0 * (s / part.len() as f64).log10()
    }

    #[test]
    fn lengths_and_constants() {
        for (fin, fout) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (96_000, 44_100),
            (8000, 48_000),
        ] {
            let frames = 12_345;
            let out = run(&vec![0.5; 2 * frames], fin, fout);
            let want = (frames as f64 * f64::from(fout) / f64::from(fin)).ceil() as usize;
            assert_eq!(out.len() / 2, want, "{fin} -> {fout}: length");
            // a constant passes unchanged once the filter is inside the stream
            let mid = &out[out.len() / 4..out.len() * 3 / 4];
            assert!(
                mid.iter().all(|v| (v - 0.5).abs() < 1e-5),
                "{fin} -> {fout}: DC"
            );
        }
    }

    #[test]
    fn tones_in_the_passband_stay_clean() {
        // 1 kHz and 19 kHz (the passband's top) at 44.1 -> 48 kHz and back
        for (fin, fout) in [(44_100, 48_000), (48_000, 44_100), (96_000, 48_000)] {
            for freq in [1000.0, 19_000.0] {
                let out = run(&tone(freq, fin, 48_000, 0.5), fin, fout);
                let db = error_db(&out, freq, fout, 0.5);
                eprintln!("{fin} -> {fout}, {freq} Hz: error {db:.1} dB below the tone");
                assert!(db > 100.0, "{fin} -> {fout}, {freq} Hz: {db:.1} dB");
            }
        }
    }

    #[test]
    fn what_is_above_the_new_nyquist_is_gone() {
        // a 30 kHz tone from 96 kHz to 44.1 kHz would alias to 14.1 kHz
        let out = run(&tone(30_000.0, 96_000, 96_000, 0.5), 96_000, 44_100);
        let db = rms_db(&out);
        eprintln!("96 kHz -> 44.1 kHz, 30 kHz: {db:.1} dBFS");
        assert!(db < -110.0, "alias: {db:.1} dB");
        // 22.5 kHz from 48 kHz to 44.1 kHz, just above the new Nyquist
        let out = run(&tone(22_500.0, 48_000, 48_000, 0.5), 48_000, 44_100);
        let db = rms_db(&out);
        eprintln!("48 kHz -> 44.1 kHz, 22.5 kHz: {db:.1} dBFS");
        assert!(db < -100.0, "near alias: {db:.1} dB");
    }
}
