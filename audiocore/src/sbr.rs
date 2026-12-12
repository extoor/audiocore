//! SBR, spectral band replication (ISO/IEC 14496-3 4.6.18): the band above an HE-AAC
//! stream's AAC core, put back from the core's own bands and the envelopes sent for it.
//!
//! The core's 1024 samples go through a 32-band QMF analysis; the bands above the core
//! are made from the ones below it (patches, through a second-order linear predictor
//! with a chirp), then shaped to the envelopes and noise floors of the bitstream, with
//! sinusoids added where it says; a 64-band QMF synthesis gives 2048 samples at twice
//! the core's rate. Without SBR data in a frame (no header yet, or an error) the core
//! alone goes through the two banks: upsampled, with the same delay.
//!
//! Parametric stereo (HE-AAC v2, `ps.rs`) comes in the SBR data of a mono channel: its
//! QMF slots are made stereo before the synthesis, by two banks.

use crate::aac::{Bits, Fft};
use crate::ps::{Ps, SPLIT};
use crate::sbr_tables::{
    BAL_15_F, BAL_15_T, BAL_30_F, BAL_30_T, ENV_15_F, ENV_15_T, ENV_30_F, ENV_30_T, NOISE,
    NOISE_BAL_T, NOISE_T, WINDOW,
};
use std::f64::consts::PI;

/// QMF slots in a frame: 1024 core samples, 32 of 32 (960: 30, `Sbr::slots`).
const SLOTS: usize = 32;
/// The slots of the last frame the high band is made from too (t_HFGen), and how far
/// the envelopes' slots are from the low band's (t_HFAdj).
const GEN: usize = 8;
const ADJ: usize = 2;
/// The low band's slots kept: the last frame's 8, this one's 32.
const LOW: usize = GEN + SLOTS;
/// The high band's slots: up to the last envelope border (16 + 3 time slots) and ADJ.
const HIGH: usize = 40;
/// The adjusted high band's slots, this frame's and the next's first.
const Y: usize = 38;
const MAX_ENV: usize = 5;
/// Bands of the 64-band QMF.
const BANDS: usize = 64;

type C = [f32; 2];

/// The 16-bit scale of the standard's PCM: the envelopes are of it.
const PCM: f32 = 32768.0;

/// The QMF banks: the window, the FFTs the transforms are done by and their twiddles,
/// shared by every channel.
pub struct Qmf {
    window: Box<[f32; 640]>,
    /// Analysis, X[k] = Σ u[n]·2·e^{iπ(k + 0.5)(2n − 0.5)/64}: e^{iπn/64} before a
    /// 64-point FFT, 2·e^{−iπ(k + 0.5)/128} after.
    fft64: Fft,
    ana_pre: [C; 64],
    ana_post: [C; 32],
    /// Synthesis, v[n] = Re Σ X[k]·e^{iπ(k + 0.5)(2n − 255)/128}/64:
    /// e^{−iπ(k + 0.5)·127.5/64}/64 before a 128-point FFT, e^{iπn/128} after.
    fft128: Fft,
    syn_pre: [C; 64],
    syn_post: [C; 128],
}

/// e^{ia}.
fn cis(a: f64, scale: f64) -> C {
    [(scale * a.cos()) as f32, (scale * a.sin()) as f32]
}

impl Default for Qmf {
    fn default() -> Self {
        Self::new()
    }
}

impl Qmf {
    pub fn new() -> Self {
        let mut window = Box::new([0f32; 640]);
        let sign = |i: usize| if (i / 128) % 2 == 1 { -1.0f32 } else { 1.0 };
        for (i, &c) in WINDOW.iter().enumerate() {
            window[i] = c;
            // the prototype is symmetric about 320; the table's signs alternate by 128
            if i > 0 {
                window[640 - i] = c * sign(i) * sign(640 - i);
            }
        }
        Self {
            window,
            fft64: Fft::new(64),
            ana_pre: std::array::from_fn(|n| cis(PI * n as f64 / 64.0, 1.0)),
            ana_post: std::array::from_fn(|k| cis(-PI * (k as f64 + 0.5) / 128.0, 2.0)),
            fft128: Fft::new(128),
            syn_pre: std::array::from_fn(|k| {
                cis(-PI * (k as f64 + 0.5) * 127.5 / 64.0, 1.0 / 64.0)
            }),
            syn_post: std::array::from_fn(|n| cis(PI * n as f64 / 128.0, 1.0)),
        }
    }

    /// One slot of the 32-band analysis: 32 new samples into `x` (the newest first),
    /// the 32 bands out.
    fn analysis(&self, x: &mut [f32; 320], input: &[f32], out: &mut [C; 32]) {
        x.copy_within(0..288, 32);
        for (n, &s) in input.iter().take(32).enumerate() {
            // past full scale by far, or not a number: a broken frame
            let s = if s.is_finite() {
                s.clamp(-8.0, 8.0)
            } else {
                0.0
            };
            x[31 - n] = s * PCM;
        }
        let mut u = [0f32; 64];
        for (n, u) in u.iter_mut().enumerate() {
            let mut s = 0.0;
            for j in 0..5 {
                s += x[n + 64 * j] * self.window[2 * (n + 64 * j)];
            }
            *u = s;
        }
        let (mut re, mut im) = ([0f32; 64], [0f32; 64]);
        for n in 0..64 {
            re[n] = u[n] * self.ana_pre[n][0];
            im[n] = u[n] * self.ana_pre[n][1];
        }
        self.fft64.run(&mut re, &mut im);
        for (k, o) in out.iter_mut().enumerate() {
            let t = self.ana_post[k];
            *o = [re[k] * t[0] - im[k] * t[1], re[k] * t[1] + im[k] * t[0]];
        }
    }

    /// One slot of the 64-band synthesis: the bands into `v`, 64 samples out.
    fn synthesis(&self, v: &mut [f32; 1280], x: &[C; 64], out: &mut [f32]) {
        v.copy_within(0..1152, 128);
        let (mut re, mut im) = ([0f32; 128], [0f32; 128]);
        for k in 0..64 {
            let t = self.syn_pre[k];
            re[k] = x[k][0] * t[0] - x[k][1] * t[1];
            im[k] = x[k][0] * t[1] + x[k][1] * t[0];
        }
        self.fft128.run(&mut re, &mut im);
        for n in 0..128 {
            let t = self.syn_post[n];
            v[n] = re[n] * t[0] - im[n] * t[1];
        }
        let w = &self.window;
        for (j, o) in out.iter_mut().take(64).enumerate() {
            let mut s = 0.0;
            for i in 0..5 {
                s += v[256 * i + j] * w[128 * i + j] + v[256 * i + 192 + j] * w[128 * i + 64 + j];
            }
            let s = s / PCM;
            *o = if s.is_finite() { s } else { 0.0 };
        }
    }
}

/// An SBR header.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Header {
    amp_res: bool,
    start: u8,
    stop: u8,
    xover: u8,
    freq_scale: u8,
    alter_scale: bool,
    noise_bands: u8,
    limiter_bands: u8,
    limiter_gains: u8,
    interpol_freq: bool,
    smoothing: bool,
}

impl Header {
    fn read(r: &mut Bits) -> Self {
        let amp_res = r.bit();
        let start = r.read(4) as u8;
        let stop = r.read(4) as u8;
        let xover = r.read(3) as u8;
        r.skip(2);
        let (extra1, extra2) = (r.bit(), r.bit());
        let (freq_scale, alter_scale, noise_bands) = if extra1 {
            (r.read(2) as u8, r.bit(), r.read(2) as u8)
        } else {
            (2, true, 2)
        };
        let (limiter_bands, limiter_gains, interpol_freq, smoothing) = if extra2 {
            (r.read(2) as u8, r.read(2) as u8, r.bit(), r.bit())
        } else {
            (2, 2, true, true)
        };
        Self {
            amp_res,
            start,
            stop,
            xover,
            freq_scale,
            alter_scale,
            noise_bands,
            limiter_bands,
            limiter_gains,
            interpol_freq,
            smoothing,
        }
    }

    /// The fields the band tables come from: a change of them resets the SBR.
    fn bands(&self) -> (u8, u8, u8, u8, bool, u8) {
        (
            self.start,
            self.stop,
            self.xover,
            self.freq_scale,
            self.alter_scale,
            self.noise_bands,
        )
    }
}

/// Rounds half up (the standard's NINT).
fn nint(x: f64) -> i32 {
    (x + 0.5).floor() as i32
}

/// Sorts a few band numbers (the library's sort is much bigger code).
fn sort<T: PartialOrd + Copy>(v: &mut [T]) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && v[j - 1] > v[j] {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// k2, the band SBR stops at, by `bs_stop_freq` (0..13) at the SBR rate.
fn stop_band(rate: u32, stop: u8) -> usize {
    let hz = if rate < 32000 {
        6000
    } else if rate < 64000 {
        8000
    } else {
        10000
    };
    let min = nint(f64::from(hz * 128) / f64::from(rate)).max(1);
    let at = |p: i32| nint(f64::from(min) * (64.0 / f64::from(min)).powf(f64::from(p) / 13.0));
    let mut dk: Vec<i32> = (0..13).map(|p| at(p + 1) - at(p)).collect();
    sort(&mut dk);
    let k2 = min + dk.iter().take(stop as usize).sum::<i32>();
    k2.clamp(0, 64) as usize
}

/// The band tables of a header (4.6.18.3.2) and the patches (4.6.18.6.3).
#[derive(Debug)]
struct Tables {
    k0: usize,
    kx: usize,
    m: usize,
    high: Vec<usize>,
    low: Vec<usize>,
    noise: Vec<usize>,
    lim: Vec<usize>,
    /// The first source band and the bands of each patch.
    patches: Vec<(usize, usize)>,
}

/// Differences of NINT(start·(stop/start)^(k/bands)), sorted.
fn log_bands(start: usize, stop: usize, bands: i32) -> Option<Vec<usize>> {
    if bands <= 0 || start == 0 {
        return None;
    }
    let at = |k: i32| {
        nint(start as f64 * (stop as f64 / start as f64).powf(f64::from(k) / f64::from(bands)))
    };
    let mut dk: Vec<i32> = (0..bands).map(|k| at(k + 1) - at(k)).collect();
    sort(&mut dk);
    if dk[0] <= 0 {
        return None;
    }
    Some(dk.into_iter().map(|d| d as usize).collect())
}

impl Tables {
    fn new(h: &Header, rate: u32) -> Option<Self> {
        // k0: the start
        const OFFSET: [[i8; 16]; 6] = [
            [-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7],
            [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13],
            [-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            [-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
            [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
        ];
        let hz = if rate < 32000 {
            3000
        } else if rate < 64000 {
            4000
        } else {
            5000
        };
        let row = match rate {
            0..=16000 => 0,
            16001..=22050 => 1,
            22051..=24000 => 2,
            24001..=32000 => 3,
            32001..=64000 => 4,
            _ => 5,
        };
        let k0 = nint(f64::from(hz * 128) / f64::from(rate))
            + i32::from(OFFSET[row][usize::from(h.start & 15)]);
        let k0 = usize::try_from(k0).ok().filter(|&k| k > 0)?;
        let k2 = match h.stop {
            14 => 2 * k0,
            15 => 3 * k0,
            s => stop_band(rate, s),
        }
        .min(64);
        let reach = if rate <= 32000 {
            48
        } else if rate <= 44100 {
            35
        } else {
            32
        };
        if k2 <= k0 || k2 - k0 > reach {
            return None;
        }
        // the master table
        let mut master = vec![k0];
        if h.freq_scale == 0 {
            let (dk, bands) = if h.alter_scale {
                (2, 2 * nint((k2 - k0) as f64 / 4.0))
            } else {
                (1, 2 * ((k2 - k0) as i32 / 2))
            };
            if bands <= 0 {
                return None;
            }
            let bands = bands as usize;
            let mut v = vec![dk as i32; bands];
            let mut diff = k2 as i32 - (k0 + bands * dk) as i32;
            let (step, mut k): (i32, i32) = if diff < 0 {
                (1, 0)
            } else {
                (-1, bands as i32 - 1)
            };
            while diff != 0 {
                let slot = v.get_mut(usize::try_from(k).ok()?)?;
                *slot -= step;
                k += step;
                diff += step;
            }
            for d in v {
                if d <= 0 {
                    return None;
                }
                master.push(master[master.len() - 1] + d as usize);
            }
        } else {
            let bands = [12.0, 10.0, 8.0][usize::from(h.freq_scale.min(3)) - 1];
            let warp = if h.alter_scale { 1.3 } else { 1.0 };
            let two = k2 as f64 / k0 as f64 > 2.2449;
            let k1 = if two { 2 * k0 } else { k2 };
            let n0 = 2 * nint(bands * (k1 as f64 / k0 as f64).ln() / (2.0 * 2f64.ln()));
            let d0 = log_bands(k0, k1, n0)?;
            for d in &d0 {
                master.push(master[master.len() - 1] + d);
            }
            if two {
                let n1 = 2 * nint(bands * (k2 as f64 / k1 as f64).ln() / (2.0 * 2f64.ln() * warp));
                let mut d1 = log_bands(k1, k2, n1)?;
                let top = d0[d0.len() - 1];
                if d1[0] < top {
                    let change = top - d1[0];
                    let last = d1.len() - 1;
                    d1[0] = top;
                    d1[last] = d1[last].checked_sub(change).filter(|&d| d > 0)?;
                    sort(&mut d1);
                }
                for d in d1 {
                    master.push(master[master.len() - 1] + d);
                }
            }
        }
        let n_master = master.len() - 1;
        let xover = usize::from(h.xover);
        if xover >= n_master {
            return None;
        }
        let kx = master[xover];
        let top = master[n_master];
        if kx > 32 || top > 64 || top <= kx {
            return None;
        }
        let m = top - kx;
        let high = master[xover..].to_vec();
        let n_high = high.len() - 1;
        let n_low = n_high / 2 + n_high % 2;
        let low: Vec<usize> = (0..=n_low)
            .map(|i| high[if i == 0 { 0 } else { 2 * i - (n_high & 1) }])
            .collect();
        let n_q = if h.noise_bands == 0 {
            1
        } else {
            nint(f64::from(h.noise_bands) * (top as f64 / kx as f64).log2()).max(1) as usize
        };
        if n_q > 5 {
            return None;
        }
        let mut noise = vec![low[0]];
        let mut i = 0;
        for k in 1..=n_q {
            i += (n_low - i) / (n_q + 1 - k);
            noise.push(low[i]);
        }
        // the patches
        let mut patches = Vec::new();
        let (mut msb, mut usb) = (k0, kx);
        let goal = nint(2.048e6 / f64::from(rate)) as usize;
        let mut k = if goal < kx + m {
            master.iter().position(|&f| f >= goal).unwrap_or(n_master)
        } else {
            n_master
        };
        for _ in 0..16 {
            let mut j = k + 1;
            let (sb, odd) = loop {
                j = j.checked_sub(1)?;
                let sb = master[j];
                let odd = (sb + k0) & 1;
                if sb + 1 + odd <= k0 + msb {
                    break (sb, odd);
                }
            };
            let len = sb.saturating_sub(usb);
            if len > 0 {
                let start = k0.checked_sub(odd + len)?;
                patches.push((start, len));
                usb = sb;
                msb = sb;
            } else {
                msb = kx;
            }
            if master[k] < sb + 3 {
                k = n_master;
            }
            if sb == kx + m {
                break;
            }
        }
        if patches.len() > 1 && patches[patches.len() - 1].1 < 3 {
            patches.pop();
        }
        if patches.is_empty() || patches.len() > 5 || patches.iter().any(|p| p.0 == 0) {
            return None;
        }
        // the limiter bands
        let lim = if h.limiter_bands == 0 {
            vec![low[0], low[n_low]]
        } else {
            let per_octave = [1.2, 2.0, 3.0][usize::from(h.limiter_bands.min(3)) - 1];
            let mut borders = vec![kx];
            for p in &patches {
                borders.push(borders[borders.len() - 1] + p.1);
            }
            let mut t = low.clone();
            t.extend_from_slice(&borders[1..borders.len() - 1]);
            sort(&mut t);
            let mut k = 1;
            while k < t.len() {
                let octaves = (t[k] as f64 / t[k - 1] as f64).log2();
                if octaves * per_octave < 0.49 {
                    if t[k] == t[k - 1] || !borders.contains(&t[k]) {
                        t.remove(k);
                    } else if borders.contains(&t[k - 1]) {
                        k += 1;
                    } else {
                        t.remove(k - 1);
                    }
                } else {
                    k += 1;
                }
            }
            t
        };
        Some(Self {
            k0,
            kx,
            m,
            high,
            low,
            noise,
            lim,
            patches,
        })
    }

    fn n_high(&self) -> usize {
        self.high.len() - 1
    }

    fn n_low(&self) -> usize {
        self.low.len() - 1
    }

    fn n_q(&self) -> usize {
        self.noise.len() - 1
    }

    /// The bands of a frequency resolution: high or low.
    fn res(&self, high: bool) -> &[usize] {
        if high { &self.high } else { &self.low }
    }
}

/// A channel's time grid of a frame.
#[derive(Clone, Copy, Default)]
struct Grid {
    envs: usize,
    noises: usize,
    /// The envelopes' and noise floors' borders, in time slots (two QMF slots each).
    t_e: [usize; MAX_ENV + 1],
    t_q: [usize; 3],
    /// High frequency resolution, by envelope.
    res: [bool; MAX_ENV],
    /// The envelope a transient starts (l_A), -1: none.
    l_a: i32,
    amp_res: bool,
}

/// The pointer's bits: ceil(log2(envelopes + 1)).
fn pointer_bits(envs: usize) -> u32 {
    usize::BITS - envs.leading_zeros()
}

impl Grid {
    /// `ts`: the frame's time slots (16, or 15).
    fn read(r: &mut Bits, amp_res: bool, ts: usize) -> Result<Self, ()> {
        let mut g = Self {
            amp_res,
            ..Self::default()
        };
        let class = r.read(2);
        let (lead, trail, rel0, rel1, pointer);
        let mut bord0 = [0usize; 4];
        let mut bord1 = [0usize; 4];
        match class {
            // FIXFIX
            0 => {
                g.envs = 1 << r.read(2);
                if g.envs > 4 {
                    return Err(());
                }
                let res = r.bit();
                g.res = [res; MAX_ENV];
                if g.envs == 1 {
                    g.amp_res = false;
                }
                (lead, trail, pointer) = (0, ts, 0);
                rel0 = g.envs - 1;
                rel1 = 0;
                bord0
                    .iter_mut()
                    .for_each(|b| *b = (ts + g.envs / 2) / g.envs);
            }
            // FIXVAR, VARFIX, VARVAR
            _ => {
                let var0 = if class & 2 != 0 {
                    r.read(2) as usize
                } else {
                    0
                };
                let var1 = if class & 1 != 0 {
                    r.read(2) as usize
                } else {
                    0
                };
                rel0 = if class & 2 != 0 {
                    r.read(2) as usize
                } else {
                    0
                };
                rel1 = if class & 1 != 0 {
                    r.read(2) as usize
                } else {
                    0
                };
                g.envs = rel0 + rel1 + 1;
                if g.envs > MAX_ENV {
                    return Err(());
                }
                for b in bord0.iter_mut().take(rel0) {
                    *b = 2 * r.read(2) as usize + 2;
                }
                for b in bord1.iter_mut().take(rel1) {
                    *b = 2 * r.read(2) as usize + 2;
                }
                pointer = r.read(pointer_bits(g.envs)) as usize;
                if pointer > g.envs + 1 {
                    return Err(());
                }
                // FIXVAR's resolutions come from the last envelope back
                for e in 0..g.envs {
                    let at = if class == 1 { g.envs - 1 - e } else { e };
                    g.res[at] = r.bit();
                }
                lead = var0;
                trail = if class & 1 != 0 { ts + var1 } else { ts };
            }
        }
        let n = g.envs;
        g.t_e[0] = lead;
        g.t_e[n] = trail;
        for i in 0..rel0 {
            g.t_e[i + 1] = g.t_e[i] + bord0[i];
        }
        for i in 0..rel1 {
            g.t_e[n - 1 - i] = g.t_e[n - i].checked_sub(bord1[i]).ok_or(())?;
        }
        if g.t_e[..=n].windows(2).any(|w| w[0] >= w[1]) || trail > ts + 3 {
            return Err(());
        }
        g.l_a = match class {
            0 => -1,
            2 if pointer <= 1 => -1,
            2 => pointer as i32 - 1,
            _ if pointer == 0 => -1,
            _ => (n + 1 - pointer) as i32,
        };
        g.noises = if n > 1 { 2 } else { 1 };
        g.t_q = [g.t_e[0], g.t_e[n], 0];
        if n > 1 {
            let middle = match class {
                0 => n / 2,
                2 => match pointer {
                    0 => 1,
                    1 => n - 1,
                    p => p - 1,
                },
                _ if pointer > 1 => n + 1 - pointer,
                _ => n - 1,
            };
            if middle == 0 || middle >= n {
                return Err(());
            }
            g.t_q = [g.t_e[0], g.t_e[middle], g.t_e[n]];
        }
        Ok(g)
    }
}

/// A Huffman tree's delta.
pub(crate) fn huff(r: &mut Bits, tree: &[[i8; 2]]) -> Result<i32, ()> {
    let mut i = 0usize;
    for _ in 0..32 {
        let n = tree.get(i).ok_or(())?[r.read(1) as usize];
        if n < 0 {
            return Ok(i32::from(n) + 64);
        }
        i = n as usize;
    }
    Err(())
}

/// A channel's state: its filter banks, what the last frame left, this frame's data.
struct Channel {
    ana: [f32; 320],
    syn: [f32; 1280],
    /// The low band: [32 bands][LOW slots].
    low: Vec<C>,
    /// The adjusted high band, this frame's and the last one's: [Y slots][64].
    y: [Vec<C>; 2],
    cur: usize,
    // this frame's data
    grid: Grid,
    df_env: [bool; MAX_ENV],
    df_noise: [bool; 2],
    invf: [u8; 5],
    env: [[i32; BANDS]; MAX_ENV],
    noise: [[i32; 5]; 2],
    harmonic_flag: bool,
    harmonic: [bool; BANDS],
    e_orig: [[f32; BANDS]; MAX_ENV],
    q_orig: [[f32; 5]; 2],
    // what the last frame left
    last_env: [i32; BANDS],
    last_res: bool,
    last_noise: [i32; 5],
    last_invf: [u8; 5],
    bw: [f32; 5],
    /// The last envelope border (time slots), the bands of the high band then.
    last_trail: usize,
    last_kx: usize,
    last_m: usize,
    /// A transient at the last frame's end: this frame's first envelope has it.
    transient_at_end: bool,
    last_sines: [bool; BANDS],
    /// The gains and noise levels of the last 4 slots, then this frame's (smoothing).
    g_temp: Vec<[f32; BANDS]>,
    q_temp: Vec<[f32; BANDS]>,
    index_noise: usize,
    index_sine: usize,
}

impl Channel {
    fn new(ts: usize) -> Self {
        Self {
            ana: [0.0; 320],
            syn: [0.0; 1280],
            low: vec![[0.0; 2]; 32 * LOW],
            y: [vec![[0.0; 2]; Y * BANDS], vec![[0.0; 2]; Y * BANDS]],
            cur: 0,
            grid: Grid::default(),
            df_env: [false; MAX_ENV],
            df_noise: [false; 2],
            invf: [0; 5],
            env: [[0; BANDS]; MAX_ENV],
            noise: [[0; 5]; 2],
            harmonic_flag: false,
            harmonic: [false; BANDS],
            e_orig: [[0.0; BANDS]; MAX_ENV],
            q_orig: [[0.0; 5]; 2],
            last_env: [0; BANDS],
            last_res: false,
            last_noise: [0; 5],
            last_invf: [0; 5],
            bw: [0.0; 5],
            last_trail: ts,
            last_kx: 32,
            last_m: 0,
            transient_at_end: false,
            last_sines: [false; BANDS],
            g_temp: vec![[0.0; BANDS]; 4 + Y],
            q_temp: vec![[0.0; BANDS]; 4 + Y],
            index_noise: 0,
            index_sine: 0,
        }
    }

    fn dtdf(&mut self, r: &mut Bits) {
        for e in 0..self.grid.envs {
            self.df_env[e] = r.bit();
        }
        for q in 0..self.grid.noises {
            self.df_noise[q] = r.bit();
        }
    }

    fn invf(&mut self, r: &mut Bits, n_q: usize) {
        for v in &mut self.invf[..n_q] {
            *v = r.read(2) as u8;
        }
    }

    /// The envelopes; `balance`: the second channel of a coupled pair.
    fn envelope(&mut self, r: &mut Bits, t: &Tables, balance: bool) -> Result<(), ()> {
        let delta = if balance { 2 } else { 1 };
        let (bits, tt, ft): (u32, &[[i8; 2]], &[[i8; 2]]) = match (self.grid.amp_res, balance) {
            (false, false) => (7, &ENV_15_T, &ENV_15_F),
            (true, false) => (6, &ENV_30_T, &ENV_30_F),
            (false, true) => (6, &BAL_15_T, &BAL_15_F),
            (true, true) => (5, &BAL_30_T, &BAL_30_F),
        };
        let odd = t.n_high() & 1;
        for e in 0..self.grid.envs {
            let res = self.grid.res[e];
            let bands = if res { t.n_high() } else { t.n_low() };
            if self.df_env[e] {
                let (prev, prev_res) = if e == 0 {
                    (self.last_env, self.last_res)
                } else {
                    (self.env[e - 1], self.grid.res[e - 1])
                };
                for (j, v) in self.env[e][..bands].iter_mut().enumerate() {
                    let k = if res == prev_res {
                        j
                    } else if res {
                        (j + odd) >> 1
                    } else if j == 0 {
                        0
                    } else {
                        2 * j - odd
                    };
                    *v = prev[k.min(BANDS - 1)] + delta * huff(r, tt)?;
                }
            } else {
                self.env[e][0] = delta * r.read(bits) as i32;
                for j in 1..bands {
                    self.env[e][j] = self.env[e][j - 1] + delta * huff(r, ft)?;
                }
            }
        }
        self.last_env = self.env[self.grid.envs - 1];
        self.last_res = self.grid.res[self.grid.envs - 1];
        Ok(())
    }

    /// The noise floors.
    fn noise(&mut self, r: &mut Bits, t: &Tables, balance: bool) -> Result<(), ()> {
        let delta = if balance { 2 } else { 1 };
        let (tt, ft): (&[[i8; 2]], &[[i8; 2]]) = if balance {
            (&NOISE_BAL_T, &BAL_30_F)
        } else {
            (&NOISE_T, &ENV_30_F)
        };
        let n_q = t.n_q();
        for q in 0..self.grid.noises {
            if self.df_noise[q] {
                let prev = if q == 0 {
                    self.last_noise
                } else {
                    self.noise[q - 1]
                };
                for j in 0..n_q {
                    self.noise[q][j] = prev[j] + delta * huff(r, tt)?;
                }
            } else {
                self.noise[q][0] = delta * r.read(5) as i32;
                for j in 1..n_q {
                    self.noise[q][j] = self.noise[q][j - 1] + delta * huff(r, ft)?;
                }
            }
        }
        self.last_noise = self.noise[self.grid.noises - 1];
        Ok(())
    }

    fn sines(&mut self, r: &mut Bits, t: &Tables) {
        self.harmonic_flag = r.bit();
        self.harmonic = [false; BANDS];
        if self.harmonic_flag {
            for v in &mut self.harmonic[..t.n_high()] {
                *v = r.bit();
            }
        }
    }

    /// The envelopes and noise floors as energies (uncoupled).
    fn dequant(&mut self, t: &Tables) {
        let alpha = if self.grid.amp_res { 1.0 } else { 0.5 };
        for e in 0..self.grid.envs {
            for j in 0..t.res(self.grid.res[e]).len() - 1 {
                self.e_orig[e][j] = exp2(alpha * self.env[e][j] as f32 + 6.0);
            }
        }
        for q in 0..self.grid.noises {
            for j in 0..t.n_q() {
                self.q_orig[q][j] = exp2(6.0 - self.noise[q][j] as f32);
            }
        }
    }
}

/// 2^x, x kept where a broken stream cannot overflow what follows.
fn exp2(x: f32) -> f32 {
    x.clamp(-64.0, 64.0).exp2()
}

/// The chirp factor's target, by the inverse filtering mode and the last one.
fn new_bw(mode: u8, last: u8) -> f32 {
    match (mode, last) {
        (0, 1) => 0.6,
        (0, _) => 0.0,
        (1, 0) => 0.6,
        (1, _) => 0.75,
        (2, _) => 0.9,
        _ => 0.98,
    }
}

/// The second-order predictor of a low band (its 40 slots, or 38): alpha0, alpha1.
fn predictor(x: &[C]) -> (C, C) {
    let mul_conj = |a: C, b: C| {
        (
            f64::from(a[0]) * f64::from(b[0]) + f64::from(a[1]) * f64::from(b[1]),
            f64::from(a[1]) * f64::from(b[0]) - f64::from(a[0]) * f64::from(b[1]),
        )
    };
    let (mut p01, mut p02, mut p12) = ((0.0, 0.0), (0.0, 0.0), (0.0, 0.0));
    let (mut p11, mut p22) = (0.0, 0.0);
    for n in 0..x.len() - 2 {
        let (x0, x1, x2) = (x[n + 2], x[n + 1], x[n]);
        let a = mul_conj(x0, x1);
        let b = mul_conj(x0, x2);
        let c = mul_conj(x1, x2);
        p01 = (p01.0 + a.0, p01.1 + a.1);
        p02 = (p02.0 + b.0, p02.1 + b.1);
        p12 = (p12.0 + c.0, p12.1 + c.1);
        p11 += mul_conj(x1, x1).0;
        p22 += mul_conj(x2, x2).0;
    }
    let d = p22 * p11 - (p12.0 * p12.0 + p12.1 * p12.1) / (1.0 + 1e-6);
    let a1 = if d != 0.0 {
        // (p01·p12 − p02·p11) / d
        (
            (p01.0 * p12.0 - p01.1 * p12.1 - p02.0 * p11) / d,
            (p01.0 * p12.1 + p01.1 * p12.0 - p02.1 * p11) / d,
        )
    } else {
        (0.0, 0.0)
    };
    let a0 = if p11 != 0.0 {
        // −(p01 + a1·conj(p12)) / p11
        (
            -(p01.0 + a1.0 * p12.0 + a1.1 * p12.1) / p11,
            -(p01.1 + a1.1 * p12.0 - a1.0 * p12.1) / p11,
        )
    } else {
        (0.0, 0.0)
    };
    if a0.0 * a0.0 + a0.1 * a0.1 >= 16.0 || a1.0 * a1.0 + a1.1 * a1.1 >= 16.0 {
        return ([0.0; 2], [0.0; 2]);
    }
    ([a0.0 as f32, a0.1 as f32], [a1.0 as f32, a1.1 as f32])
}

/// The SBR of one element: a single channel or a channel pair.
pub struct Sbr {
    /// The SBR's rate: twice the core's.
    rate: u32,
    /// QMF slots of a frame: 32, or 30 (960-sample frames).
    slots: usize,
    header: Option<Header>,
    tables: Option<Tables>,
    ch: Vec<Box<Channel>>,
    /// This frame's data was read whole (else the core is only upsampled).
    ready: bool,
    /// The band tables changed with this frame's header.
    reset: bool,
    coupling: bool,
    /// The high band made from the low (before its gains): [64 bands][HIGH slots].
    high: Vec<C>,
    /// The parametric stereo of a mono channel, once its data came.
    ps: Option<Box<Ps>>,
    /// The frame's QMF slots for the synthesis, and the right side's (parametric stereo).
    x: Box<[[C; BANDS]; SLOTS]>,
    xr: Box<[[C; BANDS]; SLOTS]>,
}

impl Sbr {
    /// The SBR of a core at `core_rate`, of frames of 1024 samples or (`short_frame`)
    /// of 960.
    pub fn new(core_rate: u32, short_frame: bool) -> Self {
        Self {
            rate: core_rate * 2,
            slots: if short_frame { 30 } else { SLOTS },
            header: None,
            tables: None,
            ch: Vec::new(),
            ready: false,
            reset: false,
            coupling: false,
            high: vec![[0.0; 2]; BANDS * HIGH],
            ps: None,
            x: Box::new([[[0.0; 2]; BANDS]; SLOTS]),
            xr: Box::new([[[0.0; 2]; BANDS]; SLOTS]),
        }
    }

    fn channels(&mut self, n: usize) {
        while self.ch.len() < n {
            self.ch.push(Box::new(Channel::new(self.slots / 2)));
        }
    }

    /// Reads an SBR extension payload of the element before it (`pair`: a channel
    /// pair), which ends at bit `end` of the reader.
    pub fn read(&mut self, r: &mut Bits, end: usize, pair: bool, crc: bool) {
        self.channels(if pair { 2 } else { 1 });
        let ok = self.data(r, pair, crc).is_ok();
        self.ready = ok && !r.over && r.pos <= end;
    }

    fn data(&mut self, r: &mut Bits, pair: bool, crc: bool) -> Result<(), ()> {
        if crc {
            r.skip(10);
        }
        if r.bit() {
            let h = Header::read(r);
            let old = self.header;
            if old != Some(h) {
                if old.map(|o| o.bands()) != Some(h.bands()) {
                    self.reset = true;
                    // new tables start the noise over
                    for c in &mut self.ch {
                        c.index_noise = 0;
                    }
                }
                if old.map(|o| (o.bands(), o.limiter_bands)) != Some((h.bands(), h.limiter_bands)) {
                    self.tables = Tables::new(&h, self.rate);
                }
            }
            self.header = Some(h);
        }
        let (Some(h), Some(t)) = (self.header, self.tables.as_ref()) else {
            return Err(());
        };
        let n_q = t.n_q();
        if pair {
            if r.bit() {
                r.skip(8);
            }
            self.coupling = r.bit();
            let [a, b] = &mut self.ch[..2] else {
                return Err(());
            };
            a.grid = Grid::read(r, h.amp_res, self.slots / 2)?;
            if self.coupling {
                b.grid = a.grid;
                a.dtdf(r);
                b.dtdf(r);
                a.invf(r, n_q);
                b.invf = a.invf;
                a.envelope(r, t, false)?;
                a.noise(r, t, false)?;
                b.envelope(r, t, true)?;
                b.noise(r, t, true)?;
            } else {
                b.grid = Grid::read(r, h.amp_res, self.slots / 2)?;
                a.dtdf(r);
                b.dtdf(r);
                a.invf(r, n_q);
                b.invf(r, n_q);
                a.envelope(r, t, false)?;
                b.envelope(r, t, false)?;
                a.noise(r, t, false)?;
                b.noise(r, t, false)?;
            }
            a.sines(r, t);
            b.sines(r, t);
            if self.coupling {
                couple(a, b, t);
            } else {
                a.dequant(t);
                b.dequant(t);
            }
        } else {
            if r.bit() {
                r.skip(4);
            }
            self.coupling = false;
            let c = &mut self.ch[0];
            c.grid = Grid::read(r, h.amp_res, self.slots / 2)?;
            c.dtdf(r);
            c.invf(r, n_q);
            c.envelope(r, t, false)?;
            c.noise(r, t, false)?;
            c.sines(r, t);
            c.dequant(t);
        }
        // extended data: parametric stereo (of a single channel), the rest skipped
        if r.bit() {
            let mut count = r.read(4) as usize;
            if count == 15 {
                count += r.read(8) as usize;
            }
            let end = r.pos + 8 * count;
            while end.saturating_sub(r.pos) > 7 {
                if r.read(2) != 2 || pair {
                    break;
                }
                let slots = self.slots;
                let ps = self.ps.get_or_insert_with(|| {
                    let mut ps = Box::new(Ps::new());
                    ps.slots = slots;
                    ps
                });
                ps.read(r, end - r.pos);
            }
            r.seek(end);
        }
        Ok(())
    }

    /// Channel `c` of the element: the core's 1024 samples (`core`) to 2048 at twice the
    /// rate, into `out`'s channel `side` (interleaved stereo; both if `None`).
    pub fn process(
        &mut self,
        c: usize,
        qmf: &Qmf,
        core: &[f32],
        out: &mut [f32],
        side: Option<usize>,
    ) {
        self.channels(c + 1);
        let slots = self.slots;
        let ready = self.ready && self.tables.is_some();
        let reset = self.reset;
        let h = self.header;
        let (Some(ch), high) = (self.ch.get_mut(c), &mut self.high) else {
            return;
        };
        // the analysis: the last frame's last 8 slots, then this frame's 32 (or 30)
        // (of the bands below the last frame's kx: above it the low band was not kept)
        for k in 0..32 {
            if k < ch.last_kx {
                ch.low
                    .copy_within(k * LOW + slots..k * LOW + slots + GEN, k * LOW);
            } else {
                ch.low[k * LOW..k * LOW + GEN].fill([0.0; 2]);
            }
        }
        let mut bands = [[0f32; 2]; 32];
        for l in 0..slots {
            qmf.analysis(&mut ch.ana, &core[32 * l..32 * l + 32], &mut bands);
            for (k, b) in bands.iter().enumerate() {
                ch.low[k * LOW + GEN + l] = *b;
            }
        }
        let (kx, m) = match (ready, self.tables.as_ref(), h) {
            (true, Some(t), Some(h)) => {
                adjust(ch, t, &h, reset, high, slots);
                (t.kx, t.m)
            }
            _ => (32, 0),
        };
        // the synthesis: the slots the last frame's envelopes reach, then this frame's
        let i_temp = (2 * ch.last_trail).saturating_sub(slots);
        for (l, x) in self.x.iter_mut().enumerate().take(slots) {
            let (lkx, lm, y, at) = if l < i_temp {
                (ch.last_kx, ch.last_m, &ch.y[1 - ch.cur], l + slots)
            } else {
                (kx, m, &ch.y[ch.cur], l)
            };
            for (k, x) in x.iter_mut().enumerate() {
                *x = if k < lkx {
                    ch.low[k * LOW + l + ADJ]
                } else if k < lkx + lm && at < Y {
                    y[at * BANDS + k - lkx]
                } else {
                    [0.0; 2]
                };
            }
        }
        let mut pcm = [0f32; 64];
        // parametric stereo: a single channel played on both sides
        match self.ps.as_mut().filter(|p| p.start && side.is_none()) {
            Some(ps) => {
                if !ps.running {
                    ps.syn.copy_from_slice(&ch.syn);
                    ps.running = true;
                }
                // the low bands' next slots, for the hybrid filters (none above the core)
                let tail: [[C; 6]; SPLIT] = std::array::from_fn(|k| {
                    std::array::from_fn(|j| {
                        if k < kx {
                            ch.low[k * LOW + slots + j + ADJ]
                        } else {
                            [0.0; 2]
                        }
                    })
                });
                ps.apply(&mut self.x, &tail, kx + m, &mut self.xr);
                for l in 0..slots {
                    qmf.synthesis(&mut ch.syn, &self.x[l], &mut pcm);
                    for (j, &s) in pcm.iter().enumerate() {
                        out[2 * (64 * l + j)] = s;
                    }
                    qmf.synthesis(&mut ps.syn, &self.xr[l], &mut pcm);
                    for (j, &s) in pcm.iter().enumerate() {
                        out[2 * (64 * l + j) + 1] = s;
                    }
                }
            }
            None => {
                if let Some(ps) = self.ps.as_mut() {
                    ps.running = false;
                }
                for l in 0..slots {
                    qmf.synthesis(&mut ch.syn, &self.x[l], &mut pcm);
                    for (j, &s) in pcm.iter().enumerate() {
                        let i = 64 * l + j;
                        match side {
                            Some(sd) => out[2 * i + sd] = s,
                            None => {
                                out[2 * i] = s;
                                out[2 * i + 1] = s;
                            }
                        }
                    }
                }
            }
        }
        ch.last_kx = kx;
        ch.last_m = m;
        ch.last_trail = if ready {
            ch.grid.t_e[ch.grid.envs]
        } else {
            slots / 2
        };
        ch.cur ^= 1;
    }

    /// Whether the last frame was made stereo by parametric stereo.
    pub fn parametric(&self) -> bool {
        self.ps.as_ref().is_some_and(|p| p.running)
    }

    /// The frame is over: its data is used.
    pub fn end_frame(&mut self) {
        self.ready = false;
        self.reset = false;
    }
}

/// A coupled pair's envelopes and noise floors: the level in the first channel, the
/// balance in the second.
fn couple(a: &mut Channel, b: &mut Channel, t: &Tables) {
    let alpha = if a.grid.amp_res { 1.0 } else { 0.5 };
    let pan = if a.grid.amp_res { 12.0 } else { 24.0 };
    for e in 0..a.grid.envs {
        for j in 0..t.res(a.grid.res[e]).len() - 1 {
            let level = exp2(alpha * a.env[e][j] as f32 + 7.0);
            let ratio = exp2(alpha * (pan - b.env[e][j] as f32));
            a.e_orig[e][j] = level / (1.0 + ratio);
            b.e_orig[e][j] = a.e_orig[e][j] * ratio;
        }
    }
    for q in 0..a.grid.noises {
        for j in 0..t.n_q() {
            let level = exp2(7.0 - a.noise[q][j] as f32);
            let ratio = exp2(12.0 - b.noise[q][j] as f32);
            a.q_orig[q][j] = level / (1.0 + ratio);
            b.q_orig[q][j] = a.q_orig[q][j] * ratio;
        }
    }
}

/// The smoothing filter of the gains (newest first).
const SMOOTH: [f32; 5] = [
    0.333_333_33,
    0.301_502_83,
    0.218_169_5,
    0.115_163_83,
    0.031_830_5,
];

/// The limiter's largest gain, by `bs_limiter_gains`: −3 dB, 0, +3 dB, none.
const LIMIT: [f32; 4] = [0.707_95, 1.0, 1.412_54, 1e10];

/// Makes the high band of a frame (4.6.18.6) and adjusts it to the envelopes (4.6.18.7)
/// into the channel's `y`.
fn adjust(ch: &mut Channel, t: &Tables, h: &Header, reset: bool, high: &mut [C], slots: usize) {
    let g = ch.grid;
    let (kx, m, n_q) = (t.kx, t.m, t.n_q());
    let (from, to) = (2 * g.t_e[0], 2 * g.t_e[g.envs]);
    // the predictors of the source bands
    let mut a0 = [[0f32; 2]; 32];
    let mut a1 = [[0f32; 2]; 32];
    for p in 1..t.k0.min(32) {
        (a0[p], a1[p]) = predictor(&ch.low[p * LOW..p * LOW + GEN + slots]);
    }
    // the chirp factors
    let mut bw = [0f32; 5];
    for q in 0..n_q {
        let new = new_bw(ch.invf[q], ch.last_invf[q]);
        let old = ch.bw[q];
        let b = if new < old {
            0.75 * new + 0.25 * old
        } else {
            0.906_25 * new + 0.093_75 * old
        };
        bw[q] = if b < 0.015_625 {
            0.0
        } else {
            b.min(0.996_093_75)
        };
    }
    ch.bw = bw;
    ch.last_invf = ch.invf;
    // the patches
    for k in kx..kx + m {
        high[k * HIGH..k * HIGH + HIGH].fill([0.0; 2]);
    }
    let mut k = kx;
    for &(start, len) in &t.patches {
        for p in start..start + len {
            if k >= kx + m || p >= 32 {
                break;
            }
            let q = t.noise[1..n_q].iter().take_while(|&&f| f <= k).count();
            let b = bw[q];
            let c0 = [a0[p][0] * b, a0[p][1] * b];
            let c1 = [a1[p][0] * b * b, a1[p][1] * b * b];
            let x = &ch.low[p * LOW..p * LOW + LOW];
            let y = &mut high[k * HIGH..k * HIGH + HIGH];
            for l in from + ADJ..to + ADJ {
                let (x0, x1, x2) = (x[l], x[l - 1], x[l - 2]);
                y[l] = [
                    x0[0] + c0[0] * x1[0] - c0[1] * x1[1] + c1[0] * x2[0] - c1[1] * x2[1],
                    x0[1] + c0[0] * x1[1] + c0[1] * x1[0] + c1[0] * x2[1] + c1[1] * x2[0],
                ];
            }
            k += 1;
        }
    }
    // the energies of the high band, by envelope
    let mut e_curr = [[0f32; BANDS]; MAX_ENV];
    for e in 0..g.envs {
        let (lo, hi) = (2 * g.t_e[e] + ADJ, 2 * g.t_e[e + 1] + ADJ);
        let slots = (hi - lo) as f32;
        let energy = |k: usize| -> f32 {
            high[k * HIGH + lo..k * HIGH + hi]
                .iter()
                .map(|v| v[0] * v[0] + v[1] * v[1])
                .sum()
        };
        if h.interpol_freq {
            for (mm, v) in e_curr[e][..m].iter_mut().enumerate() {
                *v = energy(kx + mm) / slots;
            }
        } else {
            let table = t.res(g.res[e]);
            for w in table.windows(2) {
                let sum: f32 = (w[0]..w[1]).map(energy).sum();
                let v = sum / (slots * (w[1] - w[0]) as f32);
                for k in w[0]..w[1] {
                    e_curr[e][k - kx] = v;
                }
            }
        }
    }
    // the gains, noise levels and sinusoids, by envelope
    let transient_first = ch.transient_at_end;
    let transient = |e: usize| e as i32 == g.l_a || (e == 0 && transient_first);
    let mut gain = [[0f32; BANDS]; MAX_ENV];
    let mut q_m = [[0f32; BANDS]; MAX_ENV];
    let mut s_m = [[0f32; BANDS]; MAX_ENV];
    let mut sines = [false; BANDS];
    for e in 0..g.envs {
        let table = t.res(g.res[e]);
        let mut e_orig = [0f32; BANDS];
        let mut q_mapped = [0f32; BANDS];
        for (i, w) in table.windows(2).enumerate() {
            for k in w[0]..w[1] {
                e_orig[k - kx] = ch.e_orig[e][i];
            }
        }
        let qi = usize::from(g.noises > 1 && g.t_e[e] >= g.t_q[1]);
        for (i, w) in t.noise.windows(2).enumerate() {
            for k in w[0]..w[1] {
                q_mapped[k - kx] = ch.q_orig[qi][i];
            }
        }
        let mut s_index = [false; BANDS];
        if ch.harmonic_flag {
            for (i, w) in t.high.windows(2).enumerate() {
                let mid = (w[0] + w[1]) / 2 - kx;
                s_index[mid] = ch.harmonic[i] && (e as i32 >= g.l_a || ch.last_sines[mid]);
            }
        }
        let mut s_mapped = [false; BANDS];
        for w in table.windows(2) {
            let any = (w[0]..w[1]).any(|k| s_index[k - kx]);
            s_mapped[w[0] - kx..w[1] - kx].fill(any);
        }
        let delta = if transient(e) { 0.0 } else { 1.0 };
        for w in t.lim.windows(2) {
            let band = w[0] - kx..w[1] - kx;
            for mm in band.clone() {
                let (eo, q, ec) = (e_orig[mm], q_mapped[mm], e_curr[e][mm]);
                let temp = eo / (1.0 + q);
                q_m[e][mm] = (temp * q).sqrt();
                s_m[e][mm] = if s_index[mm] { temp.sqrt() } else { 0.0 };
                gain[e][mm] = if s_mapped[mm] {
                    (eo * q / ((1.0 + ec) * (1.0 + q))).sqrt()
                } else {
                    (eo / ((1.0 + ec) * (1.0 + q * delta))).sqrt()
                } + f32::MIN_POSITIVE;
            }
            const EPS: f32 = 1e-12;
            let orig: f32 = e_orig[band.clone()].iter().sum();
            let curr: f32 = e_curr[e][band.clone()].iter().sum();
            let max = (LIMIT[usize::from(h.limiter_gains.min(3))]
                * ((EPS + orig) / (EPS + curr)).sqrt())
            .min(1e5);
            for mm in band.clone() {
                let q_max = q_m[e][mm] * max / gain[e][mm];
                q_m[e][mm] = q_m[e][mm].min(q_max);
                gain[e][mm] = gain[e][mm].min(max);
            }
            let mut after = 0.0;
            for mm in band.clone() {
                after += e_curr[e][mm] * gain[e][mm] * gain[e][mm] + s_m[e][mm] * s_m[e][mm];
                if delta != 0.0 && s_m[e][mm] == 0.0 {
                    after += q_m[e][mm] * q_m[e][mm];
                }
            }
            let boost = ((EPS + orig) / (EPS + after)).sqrt().min(1.584_893_2);
            for mm in band {
                gain[e][mm] *= boost;
                q_m[e][mm] *= boost;
                s_m[e][mm] *= boost;
            }
        }
        sines = s_index;
    }
    ch.last_sines = sines;
    ch.transient_at_end = g.l_a == g.envs as i32;
    // the gains slot by slot, smoothed over the last four
    let smooth = !h.smoothing;
    if reset {
        for i in 0..4 {
            ch.g_temp[i] = gain[0];
            ch.q_temp[i] = q_m[0];
        }
    }
    for e in 0..g.envs {
        for l in 2 * g.t_e[e]..2 * g.t_e[e + 1] {
            ch.g_temp[4 + l - from] = gain[e];
            ch.q_temp[4 + l - from] = q_m[e];
        }
    }
    let y = &mut ch.y[ch.cur];
    y.fill([0.0; 2]);
    let mut g_filt = [0f32; BANDS];
    let mut q_filt = [0f32; BANDS];
    for e in 0..g.envs {
        let tr = transient(e);
        for l in 2 * g.t_e[e]..2 * g.t_e[e + 1] {
            let r = 4 + l - from;
            if smooth && !tr {
                for mm in 0..m {
                    let (mut gs, mut qs) = (0.0, 0.0);
                    for (j, &hj) in SMOOTH.iter().enumerate() {
                        gs += ch.g_temp[r - j][mm] * hj;
                        qs += ch.q_temp[r - j][mm] * hj;
                    }
                    g_filt[mm] = gs;
                    q_filt[mm] = qs;
                }
            } else {
                g_filt = ch.g_temp[r];
                q_filt = ch.q_temp[r];
            }
            let row = &mut y[l * BANDS..l * BANDS + BANDS];
            let isin = ch.index_sine;
            let (sre, sim) = ([1.0, 0.0, -1.0, 0.0][isin], [0.0, 1.0, 0.0, -1.0][isin]);
            let mut noise = ch.index_noise;
            for mm in 0..m {
                let x = high[(kx + mm) * HIGH + l + ADJ];
                let gf = g_filt[mm];
                let mut v = [x[0] * gf, x[1] * gf];
                noise = (noise + 1) & 511;
                let s = s_m[e][mm];
                if s != 0.0 || tr {
                    let sign = if (mm + kx) & 1 == 1 { -1.0 } else { 1.0 };
                    v[0] += s * sre;
                    v[1] += s * sim * sign;
                } else {
                    v[0] += q_filt[mm] * NOISE[noise][0];
                    v[1] += q_filt[mm] * NOISE[noise][1];
                }
                row[mm] = v;
            }
            ch.index_noise = (ch.index_noise + m) & 511;
            ch.index_sine = (isin + 1) & 3;
        }
    }
    // the last four slots' gains, for the next frame's smoothing
    let n = to - from;
    for i in 0..4 {
        ch.g_temp[i] = ch.g_temp[n + i];
        ch.q_temp[i] = ch.q_temp[n + i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_bands_match_the_table() {
        // the standard's k2 by bs_stop_freq at the SBR rates it lists
        let table: [(u32, [usize; 13]); 5] = [
            (48000, [21, 23, 25, 27, 29, 32, 35, 38, 41, 45, 49, 54, 59]),
            (44100, [23, 25, 27, 29, 31, 34, 37, 40, 43, 47, 51, 55, 59]),
            (32000, [32, 34, 36, 38, 40, 42, 44, 46, 49, 52, 55, 58, 61]),
            (22050, [35, 36, 38, 40, 42, 44, 46, 48, 50, 52, 55, 58, 61]),
            (16000, [48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 60, 62]),
        ];
        for (rate, k2) in table {
            for (s, &k) in k2.iter().enumerate() {
                assert_eq!(stop_band(rate, s as u8), k, "{rate} {s}");
            }
        }
    }

    #[test]
    fn trees_are_complete() {
        let trees: [&[[i8; 2]]; 10] = [
            &ENV_15_T,
            &ENV_15_F,
            &BAL_15_T,
            &BAL_15_F,
            &ENV_30_T,
            &ENV_30_F,
            &BAL_30_T,
            &BAL_30_F,
            &NOISE_T,
            &NOISE_BAL_T,
        ];
        for tree in trees {
            let (mut seen, mut leaves) = (vec![false; tree.len()], 0);
            let mut stack = vec![0usize];
            while let Some(i) = stack.pop() {
                assert!(!seen[i]);
                seen[i] = true;
                for &n in &tree[i] {
                    if n >= 0 {
                        stack.push(n as usize);
                    } else {
                        leaves += 1;
                    }
                }
            }
            assert!(seen.iter().all(|&s| s));
            assert_eq!(leaves, tree.len() + 1);
        }
    }

    #[test]
    fn the_window_is_the_prototype() {
        let q = Qmf::new();
        // the prototype is symmetric, its peak in the middle
        let p = |i: usize| q.window[i] * if (i / 128) % 2 == 1 { -1.0 } else { 1.0 };
        for i in 1..320 {
            assert_eq!(p(i), p(640 - i), "{i}");
        }
        assert!((p(320) - 0.853_738_56).abs() < 1e-7);
    }

    #[test]
    fn the_transforms_match_their_definitions() {
        let q = Qmf::new();
        let mut seed = 1u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 - 0.5
        };
        // synthesis: v[n] = Re Σ X[k]·e^{iπ(k + 0.5)(2n − 255)/128}/64 (the window's
        // part left out: an empty window but for the first value of v)
        let x: [C; 64] = std::array::from_fn(|_| [rnd(), rnd()]);
        let mut v = [0f32; 1280];
        let mut out = [0f32; 64];
        q.synthesis(&mut v, &x, &mut out);
        for (n, &got) in v.iter().enumerate().take(128) {
            let want: f64 = (0..64)
                .map(|k| {
                    let a = PI / 128.0 * (k as f64 + 0.5) * (2.0 * n as f64 - 255.0);
                    (f64::from(x[k][0]) * a.cos() - f64::from(x[k][1]) * a.sin()) / 64.0
                })
                .sum();
            assert!((f64::from(got) - want).abs() < 1e-6, "{n}");
        }
        // analysis: from u[n], the window's sums
        let mut xs = [0f32; 320];
        let input: Vec<f32> = (0..32).map(|_| rnd() / PCM).collect();
        let mut bands = [[0f32; 2]; 32];
        q.analysis(&mut xs, &input, &mut bands);
        let u: Vec<f64> = (0..64)
            .map(|n| {
                (0..5)
                    .map(|j| f64::from(xs[n + 64 * j]) * f64::from(q.window[2 * (n + 64 * j)]))
                    .sum()
            })
            .collect();
        for (k, band) in bands.iter().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (n, u) in u.iter().enumerate() {
                let a = PI / 64.0 * (k as f64 + 0.5) * (2.0 * n as f64 - 0.5);
                re += 2.0 * u * a.cos();
                im += 2.0 * u * a.sin();
            }
            assert!(
                (f64::from(band[0]) - re).abs() < 1e-5 && (f64::from(band[1]) - im).abs() < 1e-5,
                "{k}"
            );
        }
    }

    #[test]
    fn the_banks_upsample() {
        // a tone through the analysis and synthesis, no high band: the same tone at
        // twice the rate, after the banks' delay
        let qmf = Qmf::new();
        let mut sbr = Sbr::new(24000, false);
        let f = 1000.0 / 24000.0;
        let mut out = vec![0f32; 4096 * 8];
        for frame in 0..8 {
            let core: Vec<f32> = (0..1024)
                .map(|i| (0.5 * (2.0 * PI * f * (frame * 1024 + i) as f64).sin()) as f32)
                .collect();
            sbr.process(
                0,
                &qmf,
                &core,
                &mut out[frame * 4096..frame * 4096 + 4096],
                None,
            );
        }
        // fit the tone at 48 kHz to the last frames
        let s: Vec<f64> = out.iter().step_by(2).map(|&v| f64::from(v)).collect();
        let w = 2.0 * PI * 1000.0 / 48000.0;
        let range = 8192..16384;
        let (mut c, mut d) = (0.0, 0.0);
        for i in range.clone() {
            c += s[i] * (w * i as f64).cos();
            d += s[i] * (w * i as f64).sin();
        }
        let n = range.len() as f64;
        let (c, d) = (2.0 * c / n, 2.0 * d / n);
        let amp = (c * c + d * d).sqrt();
        let err: f64 = range
            .clone()
            .map(|i| {
                let e = s[i] - (c * (w * i as f64).cos() + d * (w * i as f64).sin());
                e * e
            })
            .sum::<f64>()
            / n;
        let snr = 10.0 * (amp * amp / 2.0 / err).log10();
        assert!((amp - 0.5).abs() < 0.01, "amplitude {amp}");
        assert!(snr > 60.0, "{snr} dB");
    }
}
