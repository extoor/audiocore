//! Sample-rate conversion of a stereo stream: a windowed-sinc (Kaiser) filter, polyphase,
//! linear phase.
//!
//! A stream at another rate than the audio output plays through here, once: the output
//! runs at the device's own rate, so nothing else converts it again. Three qualities
//! (`Quality`), the best by default: flat to 95% of the lower of the two Nyquist
//! frequencies (20.9 kHz at 44.1 kHz) and 170 dB down from the Nyquist frequency on —
//! below the noise of 24 bits, a mastering resampler's figures; `High` (120 dB, 90%) and
//! `Fast` (90 dB, 80%) cost a third and a seventh of it, for a slow computer.
//!
//! The rates' ratio reduced (48 → 44.1 kHz is 147 out for 160 in) gives the phases an
//! output frame can fall on: each gets its own row of taps, exactly; a ratio with more
//! phases than the table may hold (a chip's odd rate: OPL3's 49 716 Hz) gets
//! `INTERPOLATED` rows, the ones in between interpolated linearly. Taps and sums in f64
//! (`read64` gives them so; `read` as f32).
//!
//! Output frame `n` is the input at time `n * in_rate / out_rate`: the first output frame
//! is the first input frame, and a stream of `N` input frames gives
//! `ceil(N * out_rate / in_rate)` output frames, so a track keeps its length and its place.

/// The most coefficients a table holds (f64: 4 MB).
const MAX_TABLE: usize = 1 << 19;
/// Rows of an interpolated table (a ratio whose phases do not fit).
const INTERPOLATED: usize = 1024;

/// How good, and how dear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Quality {
    /// 170 dB, flat to 95%.
    #[default]
    Best,
    /// 120 dB, flat to 90%.
    High,
    /// 90 dB, flat to 80%.
    Fast,
}

impl Quality {
    /// By its number (the worklet's `rs_quality`, a controller's word): 0 best, 1 high,
    /// 2 fast.
    pub fn from_number(n: u32) -> Option<Self> {
        Some(match n {
            0 => Self::Best,
            1 => Self::High,
            2 => Self::Fast,
            _ => return None,
        })
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "best" => Self::Best,
            "high" => Self::High,
            "fast" => Self::Fast,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Best => "best",
            Self::High => "high",
            Self::Fast => "fast",
        }
    }

    /// The stopband's depth (dB) and the passband's edge (a fraction of the lower Nyquist
    /// frequency).
    pub fn figures(self) -> (f64, f64) {
        match self {
            Self::Best => (170.0, 0.95),
            Self::High => (120.0, 0.90),
            Self::Fast => (90.0, 0.80),
        }
    }
}

/// Zeroth-order modified Bessel function of the first kind (its series).
pub(crate) fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..256 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-21 {
            break;
        }
    }
    sum
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

pub struct Resampler {
    /// The ratio reduced: `m` input frames for every `l` output frames.
    l: u64,
    m: u64,
    /// Taps a row (input frames).
    k: usize,
    /// Rows of the table: `l` (exact), or `INTERPOLATED` + 1 (interpolated).
    rows: usize,
    exact: bool,
    table: Vec<f64>,
    /// Interleaved stereo input; `buf[0]` is input frame `base` (negative at the start:
    /// the silence before the stream).
    buf: Vec<f32>,
    base: i64,
    /// Output frames given so far.
    out: u64,
    /// Input frames pushed (the stream's own, not the silence around it).
    fed: u64,
    finished: bool,
    quality: Quality,
}

impl Resampler {
    /// The best quality.
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        Self::with(in_rate, out_rate, Quality::Best)
    }

    pub fn with(in_rate: u32, out_rate: u32, quality: Quality) -> Self {
        let (fin, fout) = (u64::from(in_rate.max(1)), u64::from(out_rate.max(1)));
        let g = gcd(fin, fout);
        let (l, m) = (fout / g, fin / g);
        let (attenuation, pass) = quality.figures();
        // cycles per input frame: the passband's edge, the stopband's start (the lower
        // Nyquist frequency), the cutoff between them; the transition band's width sets
        // the length (Kaiser's estimate)
        let lower = fin.min(fout) as f64 / fin as f64;
        let (fp, fs) = (0.5 * lower * pass, 0.5 * lower);
        let fc = (fp + fs) / 2.0;
        let taps = ((attenuation - 7.95) / (14.36 * (fs - fp))).ceil() as usize;
        let k = taps.div_ceil(2).max(2) * 2;
        let exact = (l as usize).saturating_mul(k) <= MAX_TABLE;
        let rows = if exact { l as usize } else { INTERPOLATED + 1 };
        let beta = 0.1102 * (attenuation - 8.7);
        let i0b = bessel_i0(beta);
        let half = (k / 2) as f64;
        let mut table = vec![0f64; rows * k];
        for (p, row) in table.chunks_exact_mut(k).enumerate() {
            let frac = p as f64 / if exact { l as f64 } else { INTERPOLATED as f64 };
            let mut sum = 0.0;
            for (j, c) in row.iter_mut().enumerate() {
                // the distance of tap j from the output's time, in input frames
                let t = frac + half - 1.0 - j as f64;
                let u = t / half;
                if u.abs() >= 1.0 {
                    continue;
                }
                let x = 2.0 * fc * t;
                let sinc = if x.abs() < 1e-15 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                *c = 2.0 * fc * sinc * bessel_i0(beta * (1.0 - u * u).sqrt()) / i0b;
                sum += *c;
            }
            // every phase passes a constant unchanged
            for c in row.iter_mut() {
                *c /= sum;
            }
        }
        let lead = k / 2 - 1;
        Self {
            l,
            m,
            k,
            rows,
            exact,
            table,
            buf: vec![0.0; 2 * lead],
            base: -(lead as i64),
            out: 0,
            fed: 0,
            finished: false,
            quality,
        }
    }

    pub fn quality(&self) -> Quality {
        self.quality
    }

    /// Taps a row and rows (for a log).
    pub fn shape(&self) -> (usize, usize) {
        (self.k, self.rows)
    }

    /// The input frame output frame `n` falls on and its place after it (0..1).
    fn at(&self, n: u64) -> (u64, u64) {
        let x = n * self.m;
        (x / self.l, x % self.l)
    }

    /// Input frames still to push before `frames` more output frames can be read.
    pub fn need(&self, frames: usize) -> usize {
        if frames == 0 || self.finished {
            return 0;
        }
        let (last, _) = self.at(self.out + frames as u64 - 1);
        let want = last as i64 + (self.k / 2) as i64 + 1;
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
            self.buf.resize(self.buf.len() + self.k * 2, 0.0);
            self.finished = true;
        }
    }

    /// Output frames in all, once finished.
    fn total(&self) -> u64 {
        (self.fed * self.l).div_ceil(self.m)
    }

    /// True once finished and every output frame has been read.
    pub fn ended(&self) -> bool {
        self.finished && self.out >= self.total()
    }

    /// The next output frame, if the input reaches it.
    fn frame(&mut self) -> Option<(f64, f64)> {
        if self.finished && self.out >= self.total() {
            return None;
        }
        let k = self.k;
        let (i, p) = self.at(self.out);
        let first = i as i64 - (k / 2 - 1) as i64 - self.base;
        if first < 0 || first + k as i64 > (self.buf.len() / 2) as i64 {
            return None;
        }
        let src = &self.buf[2 * first as usize..2 * (first as usize + k)];
        let (mut a, mut b) = (0f64, 0f64);
        if self.exact {
            // two taps a step, four sums: the adds do not wait on each other (`k` is even)
            let row = &self.table[p as usize * k..(p as usize + 1) * k];
            let (mut a2, mut b2) = (0f64, 0f64);
            for (s, c) in src.as_chunks::<4>().0.iter().zip(row.as_chunks::<2>().0) {
                a += f64::from(s[0]) * c[0];
                b += f64::from(s[1]) * c[0];
                a2 += f64::from(s[2]) * c[1];
                b2 += f64::from(s[3]) * c[1];
            }
            a += a2;
            b += b2;
        } else {
            let ph = p as f64 / self.l as f64 * INTERPOLATED as f64;
            let r = (ph as usize).min(INTERPOLATED - 1);
            let f = ph - r as f64;
            let (ra, rb) = (
                &self.table[r * k..(r + 1) * k],
                &self.table[(r + 1) * k..(r + 2) * k],
            );
            for ((s, &ca), &cb) in src.as_chunks::<2>().0.iter().zip(ra).zip(rb) {
                let c = ca + (cb - ca) * f;
                a += f64::from(s[0]) * c;
                b += f64::from(s[1]) * c;
            }
        }
        self.out += 1;
        Some((a, b))
    }

    /// Let go of the input no output frame reaches any more.
    fn tidy(&mut self) {
        let frames = (self.buf.len() / 2) as i64;
        let (next, _) = self.at(self.out);
        let next = next as i64 - (self.k / 2 - 1) as i64;
        let drop = (next - self.base).clamp(0, frames) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }

    /// Up to `dst.len() / 2` interleaved stereo output frames; returns how many.
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut done = 0;
        for o in dst.as_chunks_mut::<2>().0 {
            let Some((a, b)) = self.frame() else { break };
            *o = [a as f32, b as f32];
            done += 1;
        }
        self.tidy();
        done
    }

    /// As `read`, in f64 (no rounding to f32 on the way to a device's 24 or 32 bits).
    pub fn read64(&mut self, dst: &mut [f64]) -> usize {
        let mut done = 0;
        for o in dst.as_chunks_mut::<2>().0 {
            let Some((a, b)) = self.frame() else { break };
            *o = [a, b];
            done += 1;
        }
        self.tidy();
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

    /// `input` whole through `r`, in f64.
    fn run64(r: &mut Resampler, input: &[f32]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut buf = [0f64; 2 * 512];
        for c in input.chunks(2 * 1009) {
            r.push(c);
            loop {
                let g = r.read64(&mut buf);
                if g == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..2 * g]);
            }
        }
        r.finish();
        loop {
            let g = r.read64(&mut buf);
            if g == 0 {
                break;
            }
            out.extend_from_slice(&buf[..2 * g]);
        }
        out
    }

    /// Error against the ideal tone (left channel), dB below the tone, away from the ends.
    fn error64(out: &[f64], freq: f64, rate: u32, amp: f64) -> f64 {
        let frames = out.len() / 2;
        let (mut sig, mut err) = (0f64, 0f64);
        for i in frames / 10..frames * 9 / 10 {
            let want = amp * (2.0 * PI * freq * i as f64 / f64::from(rate)).sin();
            sig += want * want;
            err += (out[2 * i] - want).powi(2);
        }
        10.0 * (sig / err).log10()
    }

    #[test]
    fn each_quality_keeps_its_figures() {
        // a tone at the top of each passband passes clean; one just above the new Nyquist
        // frequency is down by the stopband's depth (less a little: the window's estimate)
        for q in [Quality::Best, Quality::High, Quality::Fast] {
            let (depth, pass) = q.figures();
            let top = 22_050.0 * pass * 0.98;
            let mut r = Resampler::with(48_000, 44_100, q);
            let out = run64(&mut r, &tone(top, 48_000, 48_000, 0.5));
            let db = error64(&out, top, 44_100, 0.5);
            let mut r = Resampler::with(48_000, 44_100, q);
            let alias = run64(&mut r, &tone(23_000.0, 48_000, 48_000, 0.5));
            let part = &alias[alias.len() / 10..alias.len() * 9 / 10];
            let rms = 10.0 * (part.iter().map(|v| v * v).sum::<f64>() / part.len() as f64).log10();
            let (k, rows) = Resampler::with(48_000, 44_100, q).shape();
            eprintln!(
                "{}: {top:.0} Hz error {db:.1} dB below, 23 kHz alias {rms:.1} dBFS, {k} taps × {rows} rows",
                q.name()
            );
            assert!(db > depth - 25.0, "{}: passband {db:.1} dB", q.name());
            assert!(rms < -(depth - 15.0), "{}: alias {rms:.1} dBFS", q.name());
        }
    }

    /// The input is f32 (24 bits of mantissa: its own error is ~150 dB below the tone):
    /// the best adds nothing that shows above it.
    #[test]
    fn best_in_f64_is_below_24_bits() {
        for (fin, fout) in [(44_100, 48_000), (48_000, 44_100), (96_000, 44_100)] {
            let mut r = Resampler::new(fin, fout);
            let out = run64(&mut r, &tone(1000.0, fin, 48_000, 0.5));
            let db = error64(&out, 1000.0, fout, 0.5);
            eprintln!("{fin} -> {fout} in f64, 1 kHz: error {db:.1} dB below the tone");
            assert!(db > 150.0, "{fin} -> {fout}: {db:.1} dB");
        }
    }

    #[test]
    fn an_odd_ratio_is_interpolated_and_still_clean() {
        // OPL3's rate: 4000 phases to 48 kHz, more than the table holds
        let r = Resampler::new(49_716, 48_000);
        assert!(!r.exact);
        let mut r = Resampler::new(49_716, 48_000);
        let out = run64(&mut r, &tone(1000.0, 49_716, 49_716, 0.5));
        assert_eq!(out.len() / 2, 48_000);
        let db = error64(&out, 1000.0, 48_000, 0.5);
        eprintln!("49716 -> 48000 (interpolated), 1 kHz: error {db:.1} dB below the tone");
        assert!(db > 120.0, "{db:.1} dB");
    }
}
