//! DSD to PCM for the analyzer's sound only (`vis`): what the player draws and MilkDrop
//! hears, not what the DAC plays. It need not be the engine's 120 dB conversion
//! (`dsd::RawPcm`, half a core of a Raspberry Pi 4 at DSD512), only clean down to the
//! analyzer's floor (16 bits out, the player's analysers show down to −100 dB). Every
//! DSD rate goes straight to 44.1 kHz (48 kHz for the 48 kHz family):
//!
//! - a CIC filter of order 4 on the bits down to 4× the output rate (176.4 kHz): its
//!   nulls lie on the multiples of that rate, where what would fold into the band sits.
//!   Its first eight bits by tables (a byte and the three before it, four lookups: the
//!   bits' sum of order 4, `TAPS`), the rest as sums at the byte rate (in wrapping
//!   integers: a CIC's way);
//! - two half-band filters (Kaiser, `ATTENUATION`): 176.4 → 88.2 → 44.1 kHz, the band up
//!   to `PASS` kept clean.
//!
//! The CIC droops 0.7 dB at 20 kHz; the analyzer can't tell. All of it delays the sound
//! by about half an output sample: the page places a piece to 80 ms.

/// The band kept clean, a fraction of the output rate (20 kHz at 44.1 kHz).
const PASS: f64 = 0.4535;
/// The half-band filters' stopband, dB.
const ATTENUATION: f64 = 90.0;
/// The CIC's order.
const ORDER: usize = 4;

/// The bits' sum of order 4 (`ORDER` sums of eight bits in a row): 29 taps, padded to
/// the four bytes they reach.
const TAPS: [i32; 32] = {
    let mut h = [0i32; 32];
    h[0] = 1;
    let mut k = 0;
    while k < ORDER {
        // h * (1 + z^-1 + … + z^-7)
        let mut g = [0i32; 32];
        let mut i = 0;
        while i < 32 {
            let mut j = 0;
            while j < 8 && i + j < 32 {
                g[i + j] += h[i];
                j += 1;
            }
            i += 1;
        }
        h = g;
        k += 1;
    }
    h
};

/// Entries of a table: the 256 bytes, and `SILENT` for no signal (before the stream: the
/// filters start from silence, not from a DSD pattern).
const TABLE: usize = 257;
const SILENT: u16 = 256;

/// For each of the four bytes the taps reach (the newest first), each byte's sum of its
/// eight taps, a bit one +, zero − (the first bit in time the highest).
fn tables() -> Box<[[i32; TABLE]; 4]> {
    let mut t = Box::new([[0; TABLE]; 4]);
    for (g, t) in t.iter_mut().enumerate() {
        for (b, v) in t.iter_mut().take(256).enumerate() {
            // the newest byte's last bit is tap 0
            *v = (0..8)
                .map(|i| {
                    let tap = TAPS[8 * g + 7 - i];
                    if b & (0x80 >> i) != 0 { tap } else { -tap }
                })
                .sum();
        }
    }
    t
}

pub struct DsdView {
    rate: u32,
    /// Bytes (of a channel) to one CIC output.
    r: u32,
    /// Bytes into the current CIC output.
    n: u32,
    tables: Box<[[i32; TABLE]; 4]>,
    /// The last three bytes of each channel (the newest first).
    last: [[u16; 3]; 2],
    /// The integrators and the combs' last inputs, per channel.
    int: [[i64; ORDER]; 2],
    comb: [[i64; ORDER]; 2],
    /// The CIC's gain undone.
    scale: f32,
    /// A left byte whose right one has not come yet.
    half: Option<u8>,
    halves: [Halving; 2],
    /// Frames between the steps.
    a: Vec<f32>,
    b: Vec<f32>,
}

impl DsdView {
    /// For DSD of `dsd_rate` bits a second a channel; `None` for a rate that isn't a
    /// multiple of 4 × 8 × 44.1 or 48 kHz (the engine's filters then).
    pub fn new(dsd_rate: u32) -> Option<Self> {
        let rate = [44_100, 48_000]
            .into_iter()
            .find(|&r| dsd_rate.is_multiple_of(32 * r))?;
        let r = dsd_rate / (32 * rate);
        // the gain: 8r for each sum
        let gain = f64::from(8 * r).powi(ORDER as i32);
        (r <= 64).then(|| Self {
            rate,
            r,
            n: 0,
            tables: tables(),
            last: [[SILENT; 3]; 2],
            int: [[0; ORDER]; 2],
            comb: [[0; ORDER]; 2],
            scale: (1.0 / gain) as f32,
            half: None,
            halves: [
                Halving::new(f64::from(4 * rate), PASS * f64::from(rate)),
                Halving::new(f64::from(2 * rate), PASS * f64::from(rate)),
            ],
            a: Vec::new(),
            b: Vec::new(),
        })
    }

    /// The PCM rate.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Byte pairs in, left then right (any pieces: a pair may be split between two); the
    /// interleaved stereo frames they allow so far onto `out`.
    pub fn push(&mut self, pairs: &[u8], out: &mut Vec<f32>) {
        let mut pairs = pairs;
        self.a.clear();
        if let Some(l) = self.half.take() {
            let Some((&r, rest)) = pairs.split_first() else {
                self.half = Some(l);
                return;
            };
            self.cic(l, r);
            pairs = rest;
        }
        let (whole, rest) = pairs.as_chunks::<2>();
        for &[l, r] in whole {
            self.cic(l, r);
        }
        self.half = rest.first().copied();
        self.b.clear();
        self.halves[0].run(&self.a, &mut self.b);
        self.halves[1].run(&self.b, out);
    }

    /// One byte pair into the CIC; at every `r`-th an output frame onto `a`.
    #[inline]
    fn cic(&mut self, l: u8, r: u8) {
        for (c, b) in [l, r].into_iter().enumerate() {
            let [p1, p2, p3] = self.last[c];
            let t = &self.tables;
            let x = t[0][usize::from(b)] + t[1][usize::from(p1)];
            let x = i64::from(x + t[2][usize::from(p2)] + t[3][usize::from(p3)]);
            self.last[c] = [u16::from(b), p1, p2];
            let i = &mut self.int[c];
            i[0] = i[0].wrapping_add(x);
            i[1] = i[1].wrapping_add(i[0]);
            i[2] = i[2].wrapping_add(i[1]);
            i[3] = i[3].wrapping_add(i[2]);
        }
        self.n += 1;
        if self.n < self.r {
            return;
        }
        self.n = 0;
        for c in 0..2 {
            let mut y = self.int[c][ORDER - 1];
            for d in &mut self.comb[c] {
                let x = y;
                y = y.wrapping_sub(*d);
                *d = x;
            }
            self.a.push(y as f32 * self.scale);
        }
    }
}

/// One halving: stereo frames in, every other one out, through a half-band filter;
/// centred: output `j` is input frame `2j` (the silence before the stream's start).
struct Halving {
    /// Taps at the odd distances 1, 3, 5 … from the centre (the even ones are zero, the
    /// centre 1/2).
    taps: Vec<f32>,
    /// Interleaved stereo input from `k` frames before the next output's centre.
    buf: Vec<f32>,
    k: usize,
}

impl Halving {
    /// At input rate `r`, the band up to `pass` kept: flat there, stopped from
    /// `r / 2 - pass` (nothing folds into it).
    fn new(r: f64, pass: f64) -> Self {
        let width = (r / 2.0 - 2.0 * pass) / r;
        let len = ((ATTENUATION - 7.95) / (14.36 * width)).ceil() as usize;
        let k = (len / 2) | 1;
        let reach = k as f64 + 1.0;
        let beta = 0.1102 * (ATTENUATION - 8.7);
        let kaiser = |u: f64| bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / bessel_i0(beta);
        let mut taps: Vec<f64> = (1..=k)
            .step_by(2)
            .map(|o| {
                let t = o as f64;
                let x = std::f64::consts::PI * t / 2.0;
                0.5 * x.sin() / x * kaiser(t / reach)
            })
            .collect();
        // the sum of all taps is 1: a constant passes unchanged
        let sum: f64 = 2.0 * taps.iter().sum::<f64>();
        taps.iter_mut().for_each(|t| *t *= 0.5 / sum);
        Self {
            taps: taps.iter().map(|&t| t as f32).collect(),
            buf: vec![0.0; 2 * k],
            k,
        }
    }

    fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        let span = 2 * self.k + 1;
        let mut at = 0;
        // output centred on frame `at + k`, from `at` to `at + 2k`; then two frames on
        while 2 * (at + span) <= self.buf.len() {
            let c = 2 * (at + self.k);
            let (mut l, mut r) = (0.5 * self.buf[c], 0.5 * self.buf[c + 1]);
            for (i, &t) in self.taps.iter().enumerate() {
                let o = 2 * (2 * i + 1);
                l += t * (self.buf[c - o] + self.buf[c + o]);
                r += t * (self.buf[c - o + 1] + self.buf[c + o + 1]);
            }
            out.push(l);
            out.push(r);
            at += 2;
        }
        self.buf.drain(..2 * at);
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(
            DsdView::new(2_822_400).map(|v| (v.rate, v.r)),
            Some((44_100, 2))
        );
        assert_eq!(
            DsdView::new(22_579_200).map(|v| (v.rate, v.r)),
            Some((44_100, 16))
        );
        assert_eq!(
            DsdView::new(3_072_000).map(|v| (v.rate, v.r)),
            Some((48_000, 2))
        );
        assert!(DsdView::new(1_000_000).is_none());
    }

    // A tone, made of DSD by a plain second-order modulator, comes out at its level, and
    // pieces of any size give the same samples as one.
    #[test]
    fn tone_in_pieces() {
        let dsd_rate = 2_822_400 * 8;
        let bits = dsd_rate as usize / 10;
        let (mut s1, mut s2) = (0.0f64, 0.0f64);
        let mut bytes = vec![0u8; bits / 8 * 2];
        for i in 0..bits {
            let x =
                0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / f64::from(dsd_rate)).sin();
            let y = if s2 >= 0.0 { 1.0 } else { -1.0 };
            s1 += x - y;
            s2 += s1 - y;
            if y > 0.0 {
                bytes[2 * (i / 8)] |= 0x80 >> (i % 8);
                bytes[2 * (i / 8) + 1] |= 0x80 >> (i % 8);
            }
        }
        let mut one = Vec::new();
        DsdView::new(dsd_rate).unwrap().push(&bytes, &mut one);
        let mut v = DsdView::new(dsd_rate).unwrap();
        let mut many = Vec::new();
        for p in bytes.chunks(777) {
            v.push(p, &mut many);
        }
        assert_eq!(one, many);
        // the level after the filters' start: the peak near 0.5
        let peak = one[2 * 1000..].iter().fold(0f32, |m, &s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
    }

    fn fft(re: &mut [f64], im: &mut [f64]) {
        let n = re.len();
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let a = -2.0 * std::f64::consts::PI / len as f64;
            for s in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (c, si) = ((a * k as f64).cos(), (a * k as f64).sin());
                    let (u, v) = (s + k, s + k + len / 2);
                    let (tr, ti) = (re[v] * c - im[v] * si, re[v] * si + im[v] * c);
                    re[v] = re[u] - tr;
                    im[v] = im[u] - ti;
                    re[u] += tr;
                    im[u] += ti;
                }
            }
            len <<= 1;
        }
    }

    /// The left channel's spectra, dB re full scale, frames of 4096 (Hann), 50% overlap.
    fn spectra(s: &[f32]) -> Vec<Vec<f64>> {
        const N: usize = 4096;
        let left: Vec<f64> = s.iter().step_by(2).map(|&x| f64::from(x)).collect();
        let win: Vec<f64> = (0..N)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos())
            .collect();
        let norm: f64 = win.iter().sum::<f64>() / 2.0;
        (0..left.len().saturating_sub(N))
            .step_by(N / 2)
            .map(|at| {
                let mut re: Vec<f64> = (0..N).map(|i| left[at + i] * win[i]).collect();
                let mut im = vec![0.0; N];
                fft(&mut re, &mut im);
                (0..N / 2)
                    .map(|k| 20.0 * ((re[k].hypot(im[k]) / norm).max(1e-12)).log10())
                    .collect()
            })
            .collect()
    }

    // The cost and the spectra against the engine's filters (what vis did), on a real DSD
    // file: DSD_VIEW_FILE=<.dsf|.dff> cargo test --release -p quasar-sink -- --ignored
    // --nocapture against_the_engine
    #[test]
    #[ignore]
    fn against_the_engine() {
        use audiocore::dsd::{DsdPush, RawPcm};
        use audiocore::resample::Resampler;
        use std::time::Instant;
        let path = std::env::var("DSD_VIEW_FILE").expect("DSD_VIEW_FILE");
        let mut d = DsdPush::raw();
        d.push(&std::fs::read(&path).unwrap());
        d.finish();
        let mut pairs = vec![0u8; 1 << 16];
        let mut all = Vec::new();
        loop {
            let n = d.read_raw(&mut pairs);
            if n == 0 {
                break;
            }
            all.extend_from_slice(&pairs[..n]);
        }
        let info = d.info().unwrap();
        let secs = all.len() as f64 * 4.0 / f64::from(info.dsd_rate);
        // in pieces of a fiftieth of a second, as the audio thread hands them
        let piece = (info.dsd_rate / 8 / 50 * 2) as usize;

        let t = Instant::now();
        let mut raw = RawPcm::new(info.dsd_rate);
        let mut rs = Resampler::new(raw.rate(), 44_100.max(raw.rate() / 2));
        let (mut pcm, mut eng) = (Vec::new(), Vec::new());
        let mut chunk = [0f32; 4096];
        for p in all.chunks(piece) {
            pcm.clear();
            raw.push(p, &mut pcm);
            rs.push(&pcm);
            loop {
                let n = rs.read(&mut chunk);
                if n == 0 {
                    break;
                }
                eng.extend_from_slice(&chunk[..2 * n]);
            }
        }
        let t_eng = t.elapsed().as_secs_f64();

        let t = Instant::now();
        let mut v = DsdView::new(info.dsd_rate).unwrap();
        let mut cheap = Vec::new();
        for p in all.chunks(piece) {
            v.push(p, &mut cheap);
        }
        let t_cheap = t.elapsed().as_secs_f64();

        let (a, b) = (spectra(&eng), spectra(&cheap));
        let hz = f64::from(v.rate()) / 4096.0;
        let (lo, hi) = ((20.0 / hz) as usize, (20_000.0 / hz) as usize);
        let mut diffs = Vec::new();
        let mut floor = f64::MAX;
        for (x, y) in a.iter().zip(&b) {
            for k in lo..hi {
                if x[k] > -90.0 {
                    diffs.push((x[k] - y[k]).abs());
                }
            }
            floor = floor.min(y[lo..hi].iter().copied().fold(f64::MAX, f64::min));
        }
        // where they part: by band and by the engine's level
        for (flo, fhi) in [
            (20.0, 2_000.0),
            (2_000.0, 8_000.0),
            (8_000.0, 14_000.0),
            (14_000.0, 18_000.0),
            (18_000.0, 20_000.0),
        ] {
            for (llo, lhi) in [(-90.0, -70.0), (-70.0, -50.0), (-50.0, 10.0)] {
                let mut d: Vec<f64> = Vec::new();
                for (x, y) in a.iter().zip(&b) {
                    for k in (flo / hz) as usize..(fhi / hz) as usize {
                        if x[k] > llo && x[k] <= lhi {
                            d.push(y[k] - x[k]);
                        }
                    }
                }
                if d.is_empty() {
                    continue;
                }
                d.sort_by(f64::total_cmp);
                println!(
                    "  {flo:>6.0}–{fhi:<6.0} Hz, engine {llo:>4.0}…{lhi:<4.0} dB: {:>7} bins, view − engine median {:+.2}, 1% {:+.2}, 99% {:+.2}",
                    d.len(),
                    d[d.len() / 2],
                    d[d.len() / 100],
                    d[d.len() * 99 / 100]
                );
            }
        }
        diffs.sort_by(f64::total_cmp);
        let q = |p: f64| diffs[((diffs.len() - 1) as f64 * p) as usize];
        // the band above, where the CIC's images would show
        let top: f64 = b
            .iter()
            .map(|y| {
                y[(20_500.0 / hz) as usize..2048]
                    .iter()
                    .copied()
                    .fold(f64::MIN, f64::max)
            })
            .fold(f64::MIN, f64::max);
        println!(
            "{path}: {secs:.1} s of DSD{}; engine {:.1}% of a core, view {:.2}% ({:.0}× less)",
            info.dsd_rate / 44_100,
            100.0 * t_eng / secs,
            100.0 * t_cheap / secs,
            t_eng / t_cheap
        );
        println!(
            "spectra (bins above −90 dB, 20 Hz–20 kHz): median {:.2} dB apart, 99% {:.2}, worst {:.2}; view's lowest bin {floor:.0} dB, its loudest above 20.5 kHz {top:.0} dB",
            q(0.5),
            q(0.99),
            q(1.0)
        );
    }
}
