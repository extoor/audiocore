//! DSD (Direct Stream Digital, 1-bit audio): DSF (`.dsf`, Sony) and DSDIFF (`.dff`,
//! Philips; plain or DST-compressed: `crate::dst`), decoded as the bytes download (the
//! player's WAV way). Any DSD rate (DSD64, 2.8224 MHz, and its multiples; the 48 kHz
//! family too); stereo out: mono doubled, more channels than two give their first two.
//!
//! The bits become PCM at 88.2 kHz (96 kHz for the 48 kHz family) in steps, all
//! linear-phase FIR filters (Kaiser windows, 120 dB):
//!
//! 1. eight bits to one sample (÷8), by tables: a byte of a channel and eight taps of the
//!    filter give one sum, looked up (`TABLE` entries for each group of eight taps);
//! 2. halving (÷2) as often as needed, half-band filters (every other tap is zero).
//!
//! The band up to `PASS` of the output rate (40 kHz at 88.2 kHz) stays flat, and nothing
//! folds back into it; the noise DSD shapes above it is taken out by the worklet's
//! sample-rate conversion to the device's rate. A full-scale DSD signal (all bits one)
//! is 1.0. The filters are centred: output frame `n` is the sound at bit `n * D` (`D` the
//! whole decimation), the first frame at the stream's start, and a stream of `N` bits per
//! channel gives `ceil(N / D)` frames.
//!
//! Seeking needs no index: the page sends the head, then the bytes from a seek unit (DSF:
//! a group of blocks, DFF: any frame) a little before the time, and says which frame they
//! start at and how many frames to drop (at least `Info::warmup`: the filters' reach), so
//! what comes out is the same, bit for bit, as reading from the start. DST frames have
//! no fixed size: the bytes after the head may start anywhere before a frame (the page
//! knows its place from the file's index, `DSTI`, or guesses it from the average size),
//! and the stream reads on to the next `DSTF` chunk, taken to be the seek unit asked.

use crate::dst::Dst;
use crate::resample::bessel_i0;

/// The stream's format and the samples' place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// DSDIFF (bytes interleaved by channel), else DSF (blocks of `block` bytes a channel).
    pub dff: bool,
    /// Bits per second of a channel.
    pub dsd_rate: u32,
    pub channels: u32,
    /// The first bit in time is a byte's lowest (DSF of 1 bit per sample).
    pub lsb_first: bool,
    /// Bits per channel in the whole stream.
    pub samples: u64,
    /// Where the samples start in the file.
    pub start: usize,
    /// DSF: bytes per channel in a block; DFF: those of one output frame (a seek unit);
    /// DST: those of a DST frame decoded.
    pub block: u32,
    /// DST: the bytes of its `DST ` chunk (0: not compressed).
    pub packed: u64,
}

/// Up to this output rate the halving stops (88.2 or 96 kHz).
const MAX_RATE: u32 = 100_000;
/// The flat band and the band kept clean of aliases, fractions of the output rate: up to
/// `PASS` flat, from `1 - PASS` on stopped (what lies between folds into itself, above
/// `PASS`, and the sample-rate conversion after takes it out).
const PASS: f64 = 0.4535;
/// The stopbands' attenuation, dB.
const ATTENUATION: f64 = 120.0;
/// A soft filter's flat band, a fraction of the stream's rate (22.05 kHz at 88.2 kHz);
/// stopped from `1 - SOFT` of it (66.15 kHz).
const SOFT: f64 = 0.25;
/// How much further its filter reaches than Kaiser's estimate ([`half_band_longer`]).
const SOFT_MORE: usize = 8;

/// [`Filter::wide`] for DSD128: after the halvings to twice the stream's rate, a lowpass
/// flat to 50 kHz, nothing from 60 (fractions of the stream's rate: scaled for the 48 kHz
/// family); its noise rises from about there.
const WIDE_128: (f64, f64) = (50.0 / 88.2, 60.0 / 88.2);
/// The same, soft: flat to 35 kHz, nothing from 75.
const WIDE_128_SOFT: (f64, f64) = (35.0 / 88.2, 75.0 / 88.2);

/// How DSD made PCM by [`RawPcm`] rolls off at the top of the band (quasar-sink's DSD to
/// PCM for a DAC; the PCM read, [`DsdPush::read`], is always the default: sharp, linear
/// phase, the band to 40 kHz). Three choices, each on its own, eight filters in all; it is
/// the step holding the steep part that differs (the last halving, the first doubling, and
/// the wide band's lowpass), the other steps are wide and flat in the band. All stop at
/// 120 dB.
///
/// - Sharp (`soft: false`): flat to 40 kHz, nothing from 48.2 kHz (at 88.2 kHz; at 96:
///   43.5 and 52.5); with linear phase it rings at 44.1 kHz for ±0.3 ms, as much before a
///   sound as after it. Soft: flat to 22.05 kHz, nothing from 66.15 kHz — a slow roll-off
///   above hearing (−6 dB at 44.1 kHz), ringing three times shorter; what lies between
///   44.1 and 66.15 kHz (DSD's noise) folds into 22.05–44.1 kHz. A PCM rate below the
///   stream's (44.1 or 48 kHz) has no room for it: sharp there.
/// - Minimum phase (`minimum`): the same magnitude, no ringing before a sound, all of it
///   after (about as long as the linear one's whole); the phase turns, the most near the
///   top of the band, and the sound comes a few samples later.
/// - Wide (`wide`): for a PCM rate of twice the stream's and up, and DSD128 or faster
///   (DSD64's noise rises from 25–30 kHz: its band stays), the steep part an octave up:
///   DSD256 and up flat to 80 kHz, nothing from 96.4 (soft: 44.1 and 132.3); DSD128 flat
///   to 50 kHz, nothing from 60 (soft: 35 and 75).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Filter {
    pub soft: bool,
    pub minimum: bool,
    pub wide: bool,
}

/// [`Filter::name`]s, by `soft | minimum << 1 | wide << 2`.
const FILTER_NAMES: [&str; 8] = [
    "sharp",
    "soft",
    "minimum",
    "soft-minimum",
    "wide",
    "wide-soft",
    "wide-minimum",
    "wide-soft-minimum",
];

impl Filter {
    /// By name: words with `-` between (see [`Filter::with_words`]) over the default.
    pub fn parse(s: &str) -> Option<Self> {
        Self::default().with_words(s)
    }

    /// This filter with what `s` names changed: words with `-` between, `sharp` or `soft`,
    /// `linear` or `minimum`, `normal` or `wide`; a choice not named stays as it is.
    pub fn with_words(self, s: &str) -> Option<Self> {
        let mut f = self;
        // (bytes: `str::split` shared with the version's parse would grow the WebAssembly
        // module, though this never runs there)
        for w in s.as_bytes().split(|&b| b == b'-') {
            match w {
                b"sharp" => f.soft = false,
                b"soft" => f.soft = true,
                b"linear" => f.minimum = false,
                b"minimum" => f.minimum = true,
                b"normal" => f.wide = false,
                b"wide" => f.wide = true,
                _ => return None,
            }
        }
        Some(f)
    }

    /// `sharp`, or the choices that differ from it: `wide-soft-minimum` …
    pub fn name(self) -> &'static str {
        FILTER_NAMES
            [usize::from(self.soft) | usize::from(self.minimum) << 1 | usize::from(self.wide) << 2]
    }

    /// What of it works for `dsd_rate` bits a second a channel made PCM at `rate`: soft
    /// at the stream's rate and up, wide at twice it and up and from DSD128 (the rest: as
    /// sharp, as normal).
    pub fn at(self, dsd_rate: u32, rate: u32) -> Self {
        let stream = RawPcm::info(dsd_rate).rate();
        Self {
            soft: self.soft && rate >= stream,
            minimum: self.minimum,
            wide: self.wide && rate >= 2 * stream && dsd_rate / stream >= 64,
        }
    }

    /// All eight.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..8).map(|i| Self {
            soft: i & 1 != 0,
            minimum: i & 2 != 0,
            wide: i & 4 != 0,
        })
    }
}

/// Entries of a byte table: 256 bytes, and 256 for "no signal" (before the start, after
/// the end: the filters run on into silence there, not into a DSD pattern).
const TABLE: usize = 257;
const SILENT: u16 = 256;

impl Info {
    /// Halvings after the first step (÷8).
    fn halvings(&self) -> u32 {
        let mut r = self.dsd_rate / 8;
        let mut s = 0;
        while r > MAX_RATE && r.is_multiple_of(2) {
            r /= 2;
            s += 1;
        }
        s
    }

    /// Bits per channel to one output frame.
    pub fn decimation(&self) -> u32 {
        8 << self.halvings()
    }

    /// The output rate.
    pub fn rate(&self) -> u32 {
        self.dsd_rate / self.decimation()
    }

    /// Output frames in the whole stream.
    pub fn frames(&self) -> u64 {
        self.samples.div_ceil(u64::from(self.decimation()))
    }

    /// Bytes of a channel in one output frame.
    fn frame_bytes(&self) -> u64 {
        u64::from(self.decimation() / 8)
    }

    /// Output frames a seek unit holds (a seek lands on a multiple; 0: no seeking).
    pub fn granule(&self) -> u64 {
        let bytes = u64::from(self.block);
        if bytes % self.frame_bytes() == 0 {
            bytes / self.frame_bytes()
        } else {
            0
        }
    }

    /// Bytes of the file in a seek unit, all channels (DST: on average).
    pub fn granule_bytes(&self) -> u64 {
        if self.packed > 0 {
            self.packed / (self.channel_bytes() / u64::from(self.block)).max(1)
        } else {
            u64::from(self.block) * u64::from(self.channels)
        }
    }

    /// Frames after a seek's start the filters still reach before it: to be dropped.
    pub fn warmup(&self) -> u64 {
        let d = f64::from(self.decimation());
        let (_, m) = first_step(self, self.rate());
        // the first step's half length, then each halving's, in bits
        let mut bits = (4 * m) as f64;
        let mut r = f64::from(self.dsd_rate / 8);
        for _ in 0..self.halvings() {
            bits += half_band(r, PASS * f64::from(self.rate())).len() as f64
                * 2.0
                * f64::from(self.dsd_rate)
                / r;
            r /= 2.0;
        }
        (bits / d).ceil() as u64 + 2
    }

    /// The bitrate, kbit/s.
    pub fn bitrate(&self) -> u32 {
        u32::try_from(u64::from(self.dsd_rate) * u64::from(self.channels) / 1000)
            .unwrap_or(u32::MAX)
    }

    /// Bytes of a channel in the whole stream.
    fn channel_bytes(&self) -> u64 {
        self.samples.div_ceil(8)
    }
}

/// The head as far as the bytes go.
enum Head {
    Done(Info),
    More,
    NotDsd,
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64le(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

fn u64be(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

/// A DSD rate this engine plays: of at least 1 MHz, a multiple of 8, and halving down to
/// `MAX_RATE` or below (else the filters would have no transition band left).
fn rate_ok(rate: u32) -> bool {
    if rate < 1_000_000 || !rate.is_multiple_of(8) {
        return false;
    }
    let mut r = rate / 8;
    while r > MAX_RATE && r.is_multiple_of(2) {
        r /= 2;
    }
    r <= MAX_RATE
}

/// The largest DSF block a channel this engine takes (the format's is 4096 bytes).
const MAX_BLOCK: u32 = 1 << 16;

/// DSF: the `DSD ` chunk, `fmt `, then `data` (little-endian, sizes of 8 bytes).
fn dsf(bytes: &[u8]) -> Head {
    let Some(dsd) = bytes.get(..28) else {
        return Head::More;
    };
    let mut at = usize::try_from(u64le(dsd, 4)).unwrap_or(usize::MAX);
    let mut fmt = None;
    loop {
        let Some(chunk) = bytes.get(at..at.saturating_add(12)) else {
            return Head::More;
        };
        let len = usize::try_from(u64le(chunk, 4)).unwrap_or(usize::MAX);
        if len < 12 {
            return Head::NotDsd;
        }
        match &chunk[..4] {
            b"fmt " => {
                let Some(f) = bytes.get(at..at.saturating_add(52)) else {
                    return Head::More;
                };
                // version 1, format 0 (DSD raw), channels, rate, bits per sample, sample
                // count, block size per channel
                let (format, channels, rate, bits) =
                    (u32le(f, 16), u32le(f, 24), u32le(f, 28), u32le(f, 32));
                let (samples, block) = (u64le(f, 36), u32le(f, 44));
                if format != 0
                    || !(1..=8).contains(&channels)
                    || !rate_ok(rate)
                    || !(bits == 1 || bits == 8)
                    || block == 0
                    || block > MAX_BLOCK
                {
                    return Head::NotDsd;
                }
                fmt = Some((channels, rate, bits == 1, samples, block));
            }
            b"data" => {
                let Some((channels, dsd_rate, lsb_first, samples, block)) = fmt else {
                    return Head::NotDsd;
                };
                return Head::Done(Info {
                    dff: false,
                    dsd_rate,
                    channels,
                    lsb_first,
                    samples,
                    start: at + 12,
                    block,
                    packed: 0,
                });
            }
            _ => {}
        }
        at = at.saturating_add(len);
    }
}

/// DSDIFF: `FRM8` of form `DSD `: `FVER`, `PROP` (`SND `: `FS  `, `CHNL`, `CMPR`), then
/// the samples in `DSD ` (big-endian, sizes of 8 bytes, bodies padded to an even length).
fn dff(bytes: &[u8]) -> Head {
    let Some(form) = bytes.get(..16) else {
        return Head::More;
    };
    if &form[12..16] != b"DSD " {
        return Head::NotDsd;
    }
    // the compression: plain DSD, DST, or another
    let (mut rate, mut channels, mut cmpr) = (0u32, 0u32, *b"DSD ");
    let mut at = 16usize;
    loop {
        let Some(chunk) = bytes.get(at..at + 12) else {
            return Head::More;
        };
        let len = usize::try_from(u64be(chunk, 4)).unwrap_or(usize::MAX);
        let body = at + 12;
        match &chunk[..4] {
            b"PROP" => {
                let Some(prop) = bytes.get(body..body.saturating_add(len)) else {
                    return Head::More;
                };
                if prop.get(..4) != Some(b"SND ") {
                    return Head::NotDsd;
                }
                let mut p = 4;
                while let Some(sub) = prop.get(p..p + 12) {
                    let l = usize::try_from(u64be(sub, 4)).unwrap_or(usize::MAX);
                    let Some(b) = prop.get(p + 12..(p + 12).saturating_add(l)) else {
                        break;
                    };
                    match &sub[..4] {
                        b"FS  " if b.len() >= 4 => {
                            rate = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                        }
                        b"CHNL" if b.len() >= 2 => {
                            channels = u32::from(b[0]) << 8 | u32::from(b[1])
                        }
                        b"CMPR" if b.len() >= 4 => cmpr = [b[0], b[1], b[2], b[3]],
                        _ => {}
                    }
                    p += 12 + l + (l & 1);
                }
            }
            b"DSD " => {
                if &cmpr != b"DSD " || !rate_ok(rate) || !(1..=8).contains(&channels) {
                    return Head::NotDsd;
                }
                let mut info = Info {
                    dff: true,
                    dsd_rate: rate,
                    channels,
                    lsb_first: false,
                    samples: (len / channels as usize) as u64 * 8,
                    start: body,
                    block: 1,
                    packed: 0,
                };
                // a seek unit: one output frame
                info.block = info.decimation() / 8;
                return Head::Done(info);
            }
            // DST: `FRTE` (the frames, their rate) first, then a `DSTF` chunk a frame
            b"DST " => {
                let Some(dst) = Dst::new(channels as usize, rate) else {
                    return Head::NotDsd;
                };
                if &cmpr != b"DST " || !rate_ok(rate) || len < 12 {
                    return Head::NotDsd;
                }
                let Some(frte) = bytes.get(body..body + 18) else {
                    return Head::More;
                };
                let frte_len = u64be(frte, 4);
                if &frte[..4] != b"FRTE" || !(6..=64).contains(&frte_len) {
                    return Head::NotDsd;
                }
                let frames =
                    u64::from(u32::from_be_bytes([frte[12], frte[13], frte[14], frte[15]]));
                let block = dst.frame_bytes() as u64;
                return Head::Done(Info {
                    dff: true,
                    dsd_rate: rate,
                    channels,
                    lsb_first: false,
                    samples: frames * block * 8,
                    // the head: up to the chunk after `FRTE`
                    start: body + 12 + frte_len as usize + (frte_len & 1) as usize,
                    block: block as u32,
                    packed: len as u64,
                });
            }
            _ => {}
        }
        at = body.saturating_add(len).saturating_add(len & 1);
    }
}

fn head(bytes: &[u8]) -> Head {
    let n = bytes.len().min(4);
    match &bytes[..n] {
        b"DSD " => dsf(bytes),
        b"FRM8" => dff(bytes),
        b if b"DSD "[..n] == *b || b"FRM8"[..n] == *b => Head::More,
        _ => Head::NotDsd,
    }
}

/// The head of a DSF or DFF file from its first bytes: `None` if they are not DSD (one
/// this engine plays) or don't reach the samples.
pub fn parse(bytes: &[u8]) -> Option<Info> {
    match head(bytes) {
        Head::Done(info) => Some(info),
        _ => None,
    }
}

// --- the filters -----------------------------------------------------------------------

/// Kaiser's estimate of the length for a transition band `width` (cycles per sample).
fn kaiser_length(width: f64) -> usize {
    ((ATTENUATION - 7.95) / (14.36 * width)).ceil() as usize
}

fn kaiser(u: f64) -> f64 {
    let beta = 0.1102 * (ATTENUATION - 8.7);
    if u.abs() >= 1.0 {
        0.0
    } else {
        bessel_i0(beta * (1.0 - u * u).sqrt()) / bessel_i0(beta)
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

/// The first step's taps (`8 * m`, symmetric) and `m`, the bytes it spans: flat to
/// `PASS` of the output rate, stopped around every multiple of the step's own output rate
/// as far as anything there would fold into the band below `1 - PASS`.
fn first_step(info: &Info, out: u32) -> (Vec<f64>, usize) {
    let f = f64::from(info.dsd_rate);
    let out = f64::from(out);
    let (pass, stop) = (PASS * out, f / 8.0 - (1.0 - PASS) * out);
    let n = kaiser_length((stop - pass) / f);
    // an even number of bytes: centred between two of them
    let m = n.div_ceil(16) * 2;
    let len = 8 * m;
    let fc = (pass + stop) / 2.0 / f;
    let half = len as f64 / 2.0;
    let mut taps: Vec<f64> = (0..len)
        .map(|i| {
            let t = i as f64 + 0.5 - half;
            2.0 * fc * sinc(2.0 * fc * t) * kaiser(t / half)
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    (taps, m)
}

/// A half-band filter at input rate `r` (the output at `r / 2`), the band up to `pass` kept: the taps at the odd
/// distances 1, 3, 5, … from the centre (the even ones are zero, the centre is 1/2).
fn half_band(r: f64, pass: f64) -> Vec<f64> {
    half_band_longer(r, pass, 0)
}

/// [`half_band`] reaching `more` (even) further: Kaiser's estimate of the length falls
/// short for a short filter (the soft one's: 114 dB, not 120).
fn half_band_longer(r: f64, pass: f64, more: usize) -> Vec<f64> {
    // flat to `pass` (that of the output rate at the end), stopped from `r / 2 - pass`:
    // nothing folds into the band kept
    let k = ((kaiser_length((r / 2.0 - 2.0 * pass) / r) / 2) | 1) + more;
    let reach = k as f64 + 1.0;
    let mut taps: Vec<f64> = (1..=k)
        .step_by(2)
        .map(|o| {
            let t = o as f64;
            0.5 * sinc(t / 2.0) * kaiser(t / reach)
        })
        .collect();
    // the sum of all taps is 1: a constant passes unchanged
    let sum: f64 = 0.5 + 2.0 * taps.iter().sum::<f64>();
    let scale = 0.5 / (sum - 0.5);
    taps.iter_mut().for_each(|t| *t *= scale);
    taps
}

/// A filter's whole taps from [`half_band`]'s (the centre 1/2, the taps at odd distances
/// either side, zeros between): `2k + 1` of them.
fn half_band_whole(taps: &[f64]) -> Vec<f64> {
    let k = 2 * taps.len() - 1;
    let mut h = vec![0.0; 2 * k + 1];
    h[k] = 0.5;
    for (i, &t) in taps.iter().enumerate() {
        let o = 2 * i + 1;
        h[k - o] = t;
        h[k + o] = t;
    }
    h
}

/// In place, radix 2 (`x.len()` a power of two), `e^{-i…}`; `inverse`: `e^{+i…}`, not
/// scaled.
fn fft(x: &mut [(f64, f64)], inverse: bool) {
    let n = x.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            x.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let turn: Vec<(f64, f64)> = (0..n / 2)
        .map(|k| {
            let (s, c) = (sign * 2.0 * std::f64::consts::PI * k as f64 / n as f64).sin_cos();
            (c, s)
        })
        .collect();
    let mut len = 2;
    while len <= n {
        let (half, step) = (len / 2, n / len);
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let (c, s) = turn[k * step];
                let (ur, ui) = x[start + k];
                let (vr, vi) = x[start + k + half];
                let (vr, vi) = (vr * c - vi * s, vr * s + vi * c);
                x[start + k] = (ur + vr, ui + vi);
                x[start + k + half] = (ur - vr, ui - vi);
            }
        }
        len <<= 1;
    }
}

/// A minimum-phase filter with the magnitude of `h` (a linear-phase one), as long as it:
/// by the real cepstrum on a fine grid (its folding gives the minimum-phase log spectrum
/// whose real part is the magnitude's log). The stopband's zeros floored 200 dB down;
/// the sum of the taps kept.
fn minimum_phase(h: &[f64]) -> Vec<f64> {
    let n = (h.len() * 64).next_power_of_two();
    let mut x: Vec<(f64, f64)> = (0..n)
        .map(|i| (h.get(i).copied().unwrap_or(0.0), 0.0))
        .collect();
    fft(&mut x, false);
    let peak = x.iter().map(|v| v.0.hypot(v.1)).fold(0.0, f64::max);
    for v in &mut x {
        *v = (v.0.hypot(v.1).max(peak * 1e-10).ln(), 0.0);
    }
    // the real cepstrum, its causal part doubled
    fft(&mut x, true);
    for (i, v) in x.iter_mut().enumerate() {
        let w = match i {
            0 => 1.0,
            i if i == n / 2 => 1.0,
            i if i < n / 2 => 2.0,
            _ => 0.0,
        };
        *v = (v.0 * w / n as f64, 0.0);
    }
    fft(&mut x, false);
    for v in &mut x {
        let m = v.0.exp();
        *v = (m * v.1.cos(), m * v.1.sin());
    }
    fft(&mut x, true);
    let mut out: Vec<f64> = x[..h.len()].iter().map(|v| v.0 / n as f64).collect();
    let (want, got): (f64, f64) = (h.iter().sum(), out.iter().sum());
    out.iter_mut().for_each(|t| *t *= want / got);
    out
}

/// A halving, either kind.
enum Halve {
    Linear(Halving),
    Minimum(MinHalving),
}

impl Halve {
    fn push(&mut self, input: &[f32]) {
        match self {
            Self::Linear(h) => h.push(input),
            Self::Minimum(h) => h.push(input),
        }
    }

    fn finish(&mut self) {
        if let Self::Linear(h) = self {
            h.finish();
        }
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        match self {
            Self::Linear(h) => h.run(out),
            Self::Minimum(h) => h.run(out),
        }
    }
}

/// A halving by a minimum-phase filter (all its taps; not half-band any more): output
/// `j` from inputs `2j - L + 1 ..= 2j` — none ahead, so the end needs no silence after it.
struct MinHalving {
    /// The taps backwards: `taps[L - 1 - n]` weighs input `2j - n`.
    taps: Vec<f32>,
    /// Interleaved stereo input; `buf[0]` is input frame `base`.
    buf: Vec<f32>,
    base: i64,
    fed: u64,
    made: u64,
}

impl MinHalving {
    /// By [`half_band`]'s taps, made minimum phase.
    fn new(half: &[f64]) -> Self {
        let h = minimum_phase(&half_band_whole(half));
        let taps: Vec<f32> = h.iter().rev().map(|&t| t as f32).collect();
        let l = taps.len();
        Self {
            taps,
            buf: vec![0.0; 2 * (l - 1)],
            base: -(l as i64 - 1),
            fed: 0,
            made: 0,
        }
    }

    fn push(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
        self.fed += (input.len() / 2) as u64;
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        let l = self.taps.len();
        while 2 * self.made < self.fed {
            let at = (2 * self.made as i64 - (l as i64 - 1) - self.base) as usize;
            let (mut a, mut b) = (0f32, 0f32);
            for (t, f) in self
                .taps
                .iter()
                .zip(self.buf[2 * at..2 * (at + l)].as_chunks::<2>().0)
            {
                a += t * f[0];
                b += t * f[1];
            }
            out.push(a);
            out.push(b);
            self.made += 1;
        }
        let drop = (2 * self.made as i64 - l as i64 - self.base).max(0) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }
}

/// One halving: stereo frames in, every other one out, filtered.
struct Halving {
    /// Taps at odd distances (see `half_band`), as f32.
    taps: Vec<f32>,
    /// The largest distance (odd).
    k: usize,
    /// Interleaved stereo input; `buf[0]` is input frame `base` (negative: the silence
    /// before the stream).
    buf: Vec<f32>,
    base: i64,
    /// Input frames pushed, output frames made.
    fed: u64,
    made: u64,
    finished: bool,
}

impl Halving {
    /// By [`half_band`]'s taps.
    fn new(half: &[f64]) -> Self {
        let taps: Vec<f32> = half.iter().map(|&t| t as f32).collect();
        let k = 2 * taps.len() - 1;
        Self {
            taps,
            k,
            buf: vec![0.0; 2 * k],
            base: -(k as i64),
            fed: 0,
            made: 0,
            finished: false,
        }
    }

    fn push(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
        self.fed += (input.len() / 2) as u64;
    }

    /// The silence after the stream, so its last frames come out.
    fn finish(&mut self) {
        if !self.finished {
            self.buf.resize(self.buf.len() + 2 * self.k, 0.0);
            self.finished = true;
        }
    }

    /// The output frames the input now allows, onto `out`.
    fn run(&mut self, out: &mut Vec<f32>) {
        let have = self.base + (self.buf.len() / 2) as i64;
        let k = self.k as i64;
        loop {
            // output j is centred on input 2j and reaches k either way
            let c = 2 * self.made as i64;
            if c + k >= have || (self.finished && self.made >= self.fed.div_ceil(2)) {
                break;
            }
            let at = (c - self.base) as usize;
            let (mut l, mut r) = (0.5 * self.buf[2 * at], 0.5 * self.buf[2 * at + 1]);
            for (i, &t) in self.taps.iter().enumerate() {
                let o = 2 * i + 1;
                let (a, b) = (2 * (at - o), 2 * (at + o));
                l += t * (self.buf[a] + self.buf[b]);
                r += t * (self.buf[a + 1] + self.buf[b + 1]);
            }
            out.push(l);
            out.push(r);
            self.made += 1;
        }
        // let go of the input no output reaches any more
        let drop = (2 * self.made as i64 - k - self.base).max(0) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }
}

/// The whole chain, both channels: bytes in (first bit in time the highest), frames out.
struct Decimator {
    /// `m` tables of `TABLE` sums, one for each byte the first step spans.
    tables: Vec<f32>,
    m: usize,
    /// The bytes of both channels (`SILENT`: no signal); `bytes[0]` is byte `base`.
    bytes: Vec<[u16; 2]>,
    base: i64,
    fed: u64,
    made: u64,
    finished: bool,
    halvings: Vec<Halve>,
}

impl Decimator {
    /// To `out` frames a second: the stream's rate ([`Info::rate`]) or that halved.
    fn new(info: &Info, out: u32) -> Self {
        Self::build(info, out, |r, pass, _| {
            Halve::Linear(Halving::new(&half_band(r, pass)))
        })
    }

    /// As [`Decimator::new`], the last halving soft or minimum phase (apart, so that the
    /// PCM read carries none of the other filters: the WebAssembly module stays as small).
    /// Soft only to the stream's rate or above it.
    fn with(info: &Info, out: u32, soft: bool, minimum: bool) -> Self {
        let soft = soft && out >= info.rate();
        Self::build(info, out, |r, pass, last| {
            if !last {
                return Halve::Linear(Halving::new(&half_band(r, pass)));
            }
            let taps = if soft {
                half_band_longer(r, SOFT * f64::from(out), SOFT_MORE)
            } else {
                half_band(r, pass)
            };
            if minimum {
                Halve::Minimum(MinHalving::new(&taps))
            } else {
                Halve::Linear(Halving::new(&taps))
            }
        })
    }

    /// The tables and the halvings, each made by `halving` (its input rate, the band kept,
    /// whether it is the last).
    fn build(info: &Info, out: u32, halving: impl Fn(f64, f64, bool) -> Halve) -> Self {
        let (taps, m) = first_step(info, out);
        let mut tables = vec![0f32; m * TABLE];
        for (g, t) in tables.as_chunks_mut::<TABLE>().0.iter_mut().enumerate() {
            let taps = &taps[8 * g..8 * g + 8];
            for (b, v) in t.iter_mut().take(256).enumerate() {
                let s: f64 = taps
                    .iter()
                    .enumerate()
                    .map(|(i, &c)| if b & (0x80 >> i) != 0 { c } else { -c })
                    .sum();
                *v = s as f32;
            }
        }
        let h = m / 2;
        let mut r = f64::from(info.dsd_rate / 8);
        let n = (info.dsd_rate / 8 / out).trailing_zeros();
        let halvings = (0..n)
            .map(|i| {
                let s = halving(r, PASS * f64::from(out), i + 1 == n);
                r /= 2.0;
                s
            })
            .collect();
        Self {
            tables,
            m,
            bytes: vec![[SILENT; 2]; h],
            base: -(h as i64),
            fed: 0,
            made: 0,
            finished: false,
            halvings,
        }
    }

    fn push(&mut self, l: u8, r: u8) {
        self.bytes.push([u16::from(l), u16::from(r)]);
        self.fed += 1;
    }

    fn finish(&mut self) {
        if !self.finished {
            let h = self.m / 2;
            self.bytes.resize(self.bytes.len() + h, [SILENT; 2]);
            self.finished = true;
        }
    }

    /// Everything the bytes so far allow, through all the steps, onto `out`.
    fn run(&mut self, out: &mut Vec<f32>) {
        let mut a = Vec::new();
        let h = self.m as i64 / 2;
        let have = self.base + self.bytes.len() as i64;
        loop {
            // output k spans bytes k - h .. k + h
            let k = self.made as i64;
            if k + h > have || (self.finished && self.made >= self.fed) {
                break;
            }
            let at = (k - h - self.base) as usize;
            let (mut l, mut r) = (0f32, 0f32);
            for (t, b) in self
                .tables
                .as_chunks::<TABLE>()
                .0
                .iter()
                .zip(&self.bytes[at..at + self.m])
            {
                l += t[usize::from(b[0])];
                r += t[usize::from(b[1])];
            }
            a.push(l);
            a.push(r);
            self.made += 1;
        }
        let drop = (self.made as i64 - h - self.base).max(0) as usize;
        if drop > 8192 {
            self.bytes.drain(..drop);
            self.base += drop as i64;
        }
        let mut b = Vec::new();
        for s in &mut self.halvings {
            s.push(&a);
            if self.finished {
                s.finish();
            }
            b.clear();
            s.run(&mut b);
            std::mem::swap(&mut a, &mut b);
        }
        out.extend_from_slice(&a);
    }
}

/// DSD as it is (what [`DsdPush::read_raw`] gives: byte pairs, left then right, the first
/// bit in time the highest) to PCM at the stream's rate ([`Info::rate`]: 88.2 or 96 kHz) by
/// the same filters as the PCM read — for a view of the sound beside a DAC that gets the
/// bits themselves (quasar-sink's feed of the player's analyzer). Output frame `k` is the
/// sound around byte pair `k × decimation / 8` (no delay).
pub struct RawPcm {
    dec: Decimator,
    /// The wide band's lowpass (DSD128).
    trim: Option<Trim>,
    /// To a rate above the stream's: doublings after it.
    ups: Vec<Up>,
    rate: u32,
    filter: Filter,
    /// A left byte whose right one has not come yet.
    half: Option<u8>,
    /// Frames between the steps.
    a: Vec<f32>,
    b: Vec<f32>,
}

impl RawPcm {
    /// For DSD of `dsd_rate` bits a second a channel, at the stream's rate (88.2 or 96 kHz).
    pub fn new(dsd_rate: u32) -> Self {
        let info = Self::info(dsd_rate);
        Self::at(dsd_rate, info.rate()).unwrap_or_else(|| unreachable!("the stream's rate"))
    }

    fn info(dsd_rate: u32) -> Info {
        Info {
            dff: false,
            dsd_rate,
            channels: 2,
            lsb_first: false,
            samples: 0,
            start: 0,
            block: 0,
            packed: 0,
        }
    }

    /// At `rate`: the stream's (88.2 or 96 kHz) times 1, 2, 4, 8 or 16, or halved (44.1 or
    /// 48 kHz for a device that takes no more); `None` — another rate. Above the stream's
    /// rate the sound is the stream's, made at that rate by doublings (half-band filters,
    /// 120 dB): the band up to 40 kHz flat, nothing from 48.2 kHz on — DSD's shaped noise
    /// above the audio band stays out, as at the stream's rate, and the DAC gets a rate its
    /// own filters need not raise. Halved: flat to `PASS` of that rate.
    pub fn at(dsd_rate: u32, rate: u32) -> Option<Self> {
        Self::with(dsd_rate, rate, Filter::default())
    }

    /// As [`RawPcm::at`], the top of the band rolled off as `filter` says.
    pub fn with(dsd_rate: u32, rate: u32, filter: Filter) -> Option<Self> {
        let info = Self::info(dsd_rate);
        let stream = info.rate();
        // wide: the steep part an octave up, at twice the stream's rate
        let filter = filter.at(dsd_rate, rate);
        let wide = filter.wide;
        let bits = info.dsd_rate / stream;
        let base = if wide { 2 * stream } else { stream };
        let (down, ups) = if rate == stream / 2 && stream.is_multiple_of(2) {
            (rate, 0)
        } else {
            let k = (0..=4).find(|&k| base << k == rate)?;
            (base, k)
        };
        // DSD128's wide band: the halvings sharp to 80 kHz, then a lowpass at 176.4 kHz;
        // faster DSD: the last halving itself, flat to 80 kHz
        let trim = (wide && bits == 64).then(|| {
            let (p, s) = if filter.soft { WIDE_128_SOFT } else { WIDE_128 };
            let fs = f64::from(stream);
            Trim::new(f64::from(base), p * fs, s * fs, filter.minimum)
        });
        let dec = if trim.is_some() {
            Decimator::with(&info, down, false, false)
        } else {
            Decimator::with(&info, down, filter.soft, filter.minimum)
        };
        // the first doubling: the band kept to where the steep step stops (sharp: 40 kHz
        // kept, images out from 48.2; soft: 22.05 and 66.15; DSD128 wide: everything below
        // the lowpass's stop), after it nothing lies above its stop, and that is all a later
        // one must keep
        let first = match &trim {
            Some(t) => t.stop,
            None => (if filter.soft { SOFT } else { PASS }) * f64::from(base),
        };
        let mut r = f64::from(base);
        let ups = (0..ups)
            .map(|i| {
                let pass = if i == 0 {
                    first
                } else {
                    f64::from(base) - first
                };
                let taps = if i == 0 && filter.soft && trim.is_none() {
                    half_band_longer(2.0 * r, pass, SOFT_MORE)
                } else {
                    half_band(2.0 * r, pass)
                };
                r *= 2.0;
                if i == 0 && filter.minimum {
                    Up::Minimum(MinDoubling::new(&taps))
                } else {
                    Up::Linear(Doubling::new(&taps))
                }
            })
            .collect();
        Some(Self {
            dec,
            trim,
            ups,
            rate,
            filter,
            half: None,
            a: Vec::new(),
            b: Vec::new(),
        })
    }

    /// The PCM rate.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The filter at work ([`Filter::at`]).
    pub fn filter(&self) -> Filter {
        self.filter
    }

    /// Byte pairs in (any pieces: a pair may be split between two); the interleaved stereo
    /// frames they allow so far onto `out`.
    pub fn push(&mut self, pairs: &[u8], out: &mut Vec<f32>) {
        let mut pairs = pairs;
        if let Some(l) = self.half.take() {
            let Some((&r, rest)) = pairs.split_first() else {
                self.half = Some(l);
                return;
            };
            self.dec.push(l, r);
            pairs = rest;
        }
        let (whole, rest) = pairs.as_chunks::<2>();
        for &[l, r] in whole {
            self.dec.push(l, r);
        }
        self.half = rest.first().copied();
        if self.ups.is_empty() && self.trim.is_none() {
            self.dec.run(out);
            return;
        }
        self.a.clear();
        self.dec.run(&mut self.a);
        if let Some(t) = &mut self.trim {
            t.push(&self.a);
            if self.ups.is_empty() {
                t.run(out);
                return;
            }
            self.b.clear();
            t.run(&mut self.b);
            std::mem::swap(&mut self.a, &mut self.b);
        }
        let n = self.ups.len();
        for (i, u) in self.ups.iter_mut().enumerate() {
            u.push(&self.a);
            self.b.clear();
            if i + 1 == n {
                u.run(out);
            } else {
                u.run(&mut self.b);
                std::mem::swap(&mut self.a, &mut self.b);
            }
        }
    }
}

/// A lowpass at one rate ([`Filter::wide`]'s for DSD128): flat to `pass`, nothing from
/// `stop`, linear or minimum phase; causal: output `k` from inputs `k - L + 1 ..= k` (linear
/// phase: `L / 2` frames late — on a DAC that is nothing).
struct Trim {
    stop: f64,
    /// The taps backwards.
    taps: Vec<f32>,
    buf: Vec<f32>,
    base: i64,
    fed: u64,
    made: u64,
}

impl Trim {
    fn new(r: f64, pass: f64, stop: f64, minimum: bool) -> Self {
        // Kaiser's estimate, odd, and 24 more (it falls short here: 122 dB with them)
        let n = (kaiser_length((stop - pass) / r) + 24) | 1;
        let half = (n / 2) as f64;
        let fc = (pass + stop) / 2.0 / r;
        let mut h: Vec<f64> = (0..n)
            .map(|i| {
                let t = i as f64 - half;
                2.0 * fc * sinc(2.0 * fc * t) * kaiser(t / (half + 1.0))
            })
            .collect();
        let sum: f64 = h.iter().sum();
        h.iter_mut().for_each(|t| *t /= sum);
        if minimum {
            h = minimum_phase(&h);
        }
        let taps: Vec<f32> = h.iter().rev().map(|&t| t as f32).collect();
        Self {
            stop,
            buf: vec![0.0; 2 * (n - 1)],
            base: -(n as i64 - 1),
            taps,
            fed: 0,
            made: 0,
        }
    }

    fn push(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
        self.fed += (input.len() / 2) as u64;
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        let l = self.taps.len();
        while self.made < self.fed {
            let at = (self.made as i64 - (l as i64 - 1) - self.base) as usize;
            let (mut a, mut b) = (0f32, 0f32);
            for (t, f) in self
                .taps
                .iter()
                .zip(self.buf[2 * at..2 * (at + l)].as_chunks::<2>().0)
            {
                a += t * f[0];
                b += t * f[1];
            }
            out.push(a);
            out.push(b);
            self.made += 1;
        }
        let drop = (self.made as i64 - l as i64 - self.base).max(0) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }
}

/// A doubling, either kind.
enum Up {
    Linear(Doubling),
    Minimum(MinDoubling),
}

impl Up {
    fn push(&mut self, input: &[f32]) {
        match self {
            Self::Linear(d) => d.push(input),
            Self::Minimum(d) => d.push(input),
        }
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        match self {
            Self::Linear(d) => d.run(out),
            Self::Minimum(d) => d.run(out),
        }
    }
}

/// A doubling by a minimum-phase filter (all its taps): outputs `2j` and `2j + 1` from
/// inputs `j - P + 1 ..= j`, by its even and its odd taps (polyphase), times 2.
struct MinDoubling {
    /// The even taps and the odd ones, each backwards and times 2 (`P` of each, the odd
    /// ones padded with a zero).
    even: Vec<f32>,
    odd: Vec<f32>,
    buf: Vec<f32>,
    base: i64,
    fed: u64,
    made: u64,
}

impl MinDoubling {
    /// By [`half_band`]'s taps, made minimum phase.
    fn new(half: &[f64]) -> Self {
        let h = minimum_phase(&half_band_whole(half));
        let p = h.len().div_ceil(2);
        let phase = |o: usize| -> Vec<f32> {
            (0..p)
                .rev()
                .map(|i| h.get(2 * i + o).map_or(0.0, |&t| (2.0 * t) as f32))
                .collect()
        };
        Self {
            even: phase(0),
            odd: phase(1),
            buf: vec![0.0; 2 * (p - 1)],
            base: -(p as i64 - 1),
            fed: 0,
            made: 0,
        }
    }

    fn push(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
        self.fed += (input.len() / 2) as u64;
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        let p = self.even.len();
        while self.made < self.fed {
            let at = (self.made as i64 - (p as i64 - 1) - self.base) as usize;
            let x = self.buf[2 * at..2 * (at + p)].as_chunks::<2>().0;
            for taps in [&self.even, &self.odd] {
                let (mut a, mut b) = (0f32, 0f32);
                for (t, f) in taps.iter().zip(x) {
                    a += t * f[0];
                    b += t * f[1];
                }
                out.push(a);
                out.push(b);
            }
            self.made += 1;
        }
        let drop = (self.made as i64 - p as i64 - self.base).max(0) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }
}

/// One doubling: stereo frames in at `r`, twice as many out — the input with a zero after
/// each frame, through the half-band filter at `2r` (`half_band`: the band up to `pass`
/// kept, its images out from `r - pass`), times 2. An even output is the input frame
/// itself, an odd one the filter's sum between; centred, as the decimator: output `2j`
/// is input `j`.
struct Doubling {
    /// The taps at odd distances 1, 3, 5 … (of the output), times 2.
    taps: Vec<f32>,
    /// Interleaved stereo input; `buf[0]` is input frame `base` (negative: the silence
    /// before the stream).
    buf: Vec<f32>,
    base: i64,
    /// Input frames whose two outputs are made.
    made: u64,
}

impl Doubling {
    /// By [`half_band`]'s taps.
    fn new(half: &[f64]) -> Self {
        let taps: Vec<f32> = half.iter().map(|&t| (2.0 * t) as f32).collect();
        let n = taps.len();
        Self {
            taps,
            buf: vec![0.0; 2 * n],
            base: -(n as i64),
            made: 0,
        }
    }

    fn push(&mut self, input: &[f32]) {
        self.buf.extend_from_slice(input);
    }

    /// The output frames the input now allows, onto `out`.
    fn run(&mut self, out: &mut Vec<f32>) {
        let n = self.taps.len() as i64;
        let have = self.base + (self.buf.len() / 2) as i64;
        loop {
            // output 2j + 1 sums inputs j - i and j + 1 + i, i < n
            let j = self.made as i64;
            if j + n >= have {
                break;
            }
            let at = (j - self.base) as usize;
            out.push(self.buf[2 * at]);
            out.push(self.buf[2 * at + 1]);
            let (mut l, mut r) = (0f32, 0f32);
            for (i, &t) in self.taps.iter().enumerate() {
                let (a, b) = (2 * (at - i), 2 * (at + 1 + i));
                l += t * (self.buf[a] + self.buf[b]);
                r += t * (self.buf[a + 1] + self.buf[b + 1]);
            }
            out.push(l);
            out.push(r);
            self.made += 1;
        }
        // let go of the input no output reaches any more
        let drop = (self.made as i64 - n - self.base).max(0) as usize;
        if drop > 4096 {
            self.buf.drain(..2 * drop);
            self.base += drop as i64;
        }
    }
}

/// A byte with its bits in the other order.
const fn reversed() -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (i as u8).reverse_bits();
        i += 1;
    }
    t
}
const REVERSED: [u8; 256] = reversed();

/// Bytes of a channel decoded at once at most (a bound on the work of one read).
const STEP: u64 = 16 * 1024;

/// Bytes of a channel of a DST frame decoded at once (an eighth of a DSD64 frame).
const DST_STEP: usize = 512;

/// What the bytes of a DST stream start with.
enum Chunk {
    /// A frame: its bytes at `.0`, `.1` of them; the next chunk at `.2`.
    Frame(usize, usize, usize),
    /// Bytes to go past (another chunk, or bytes before the next frame).
    Skip(usize),
    /// Not enough bytes yet.
    More,
}

/// The next chunk of a DST stream's bytes (frames of `n` bytes decoded, all channels):
/// `FRTE` and `DSTC` are passed, a `DSTF` read; anything else is bytes up to the next
/// `DSTF` (a seek starts anywhere before one).
fn dst_chunk(data: &[u8], n: usize, finished: bool) -> Chunk {
    let Some(h) = data.get(..12) else {
        // the stream's last bytes: nothing more to come
        return if finished {
            Chunk::Skip(data.len())
        } else {
            Chunk::More
        };
    };
    let len = u64be(h, 4);
    // a frame holds at most its bytes decoded and one more (a frame stored plain)
    let fits = |len: u64| len >= 1 && len <= n as u64 + 1;
    match &h[..4] {
        b"DSTF" if fits(len) => {
            let len = len as usize;
            match data.get(12..12 + len) {
                Some(_) => Chunk::Frame(12, len, (12 + len + (len & 1)).min(data.len())),
                None if finished => Chunk::Skip(data.len()),
                None => Chunk::More,
            }
        }
        b"FRTE" | b"DSTC" if len <= 1 << 16 => {
            let next = 12 + len as usize + (len & 1) as usize;
            if data.len() >= next || finished {
                Chunk::Skip(next.min(data.len()))
            } else {
                Chunk::More
            }
        }
        _ => {
            // to the next `DSTF` header that may be one (keeping a header's worth that
            // may yet become one)
            let from = data
                .windows(12)
                .skip(1)
                .position(|w| &w[..4] == b"DSTF" && fits(u64be(w, 4)))
                .map(|p| p + 1);
            match from {
                Some(p) => Chunk::Skip(p),
                None if finished => Chunk::Skip(data.len()),
                None => Chunk::Skip(data.len().saturating_sub(11)),
            }
        }
    }
}

/// A DSF or DFF file as it downloads: bytes pushed as they come, PCM read out. From the
/// file's start, or (after a seek) its head and then the bytes from a seek unit.
#[derive(Default)]
pub struct DsdPush {
    buf: Vec<u8>,
    /// Where the samples not decoded yet start in `buf` (once the head is read).
    pos: usize,
    finished: bool,
    info: Option<Info>,
    dec: Option<Decimator>,
    /// The frame the bytes after the head start at (0, or where a seek landed), and the
    /// frames still to drop before the first one given.
    first: u64,
    skip: u64,
    /// The frames dropped in all (`skip` at the start).
    skipped: u64,
    /// Bytes of a channel decoded, from `first`; frames given (after the skip).
    fed: u64,
    /// Frames decoded and not read yet (interleaved), from `out_at`.
    out: Vec<f32>,
    out_at: usize,
    done: bool,
    ended: bool,
    /// DST: the decoder, the frame decoded (interleaved), and the bytes of a channel of it
    /// fed to the filters.
    dst: Option<Box<Dst>>,
    frame: Vec<u8>,
    frame_at: usize,
    /// DSD as it is (`raw`): the first two channels' bytes, interleaved, the first bit in
    /// time the highest (DSDIFF's order), not read yet from `raw_at`; `skip` (frames, as
    /// for PCM) becomes bytes of a channel once the head is read (`raw_bytes`).
    raw: bool,
    raw_bytes: bool,
    raw_out: Vec<u8>,
    raw_at: usize,
}

impl DsdPush {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes after the head start at frame `first` (a multiple of `Info::granule`),
    /// and the first `skip` frames decoded are dropped (a seek: at least `Info::warmup`).
    pub fn starting_at(first: u64, skip: u64) -> Self {
        Self {
            first,
            skip,
            skipped: skip,
            ..Self::default()
        }
    }

    /// DSD as it is, for a player that sends it on bit for bit (native DSD or DoP): the
    /// bytes of the first two channels interleaved (left, right), the first bit in time a
    /// byte's highest, read by [`Self::read_raw`] at `Info::dsd_rate / 8` bytes a second a
    /// channel; no filters (a DST stream decoded, a DSF's blocks and bit order undone).
    pub fn raw() -> Self {
        Self {
            raw: true,
            ..Self::default()
        }
    }

    /// [`Self::raw`] after a seek, with the same numbers as [`Self::starting_at`]: the bytes
    /// after the head start at frame `first` (a multiple of `Info::granule`), and the first
    /// `skip` frames are dropped — `Info::decimation` bits of each channel a frame (no
    /// filters to warm up: any frame, the warm-up need not be in it).
    pub fn raw_starting_at(first: u64, skip: u64) -> Self {
        Self {
            first,
            skip,
            skipped: skip,
            raw: true,
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The whole file (or the rest after a seek) is in.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    pub fn info(&self) -> Option<Info> {
        self.info
    }

    /// The frame the samples given start at: where a seek landed (`first` and the skip);
    /// `None` until the head is read. As it is (`raw`): the same frames (of the PCM rate).
    pub fn first_sample(&self) -> Option<u64> {
        self.info.map(|_| self.first + self.skipped)
    }

    /// Bytes pushed and not decoded yet.
    pub fn pending_bytes(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Decodes what the bytes allow (at most `STEP` bytes a channel); false: nothing more.
    fn decode(&mut self) -> bool {
        let info = match self.info {
            Some(i) => i,
            None => match head(&self.buf) {
                Head::Done(i) => {
                    self.info = Some(i);
                    self.pos = i.start;
                    self.dec = Some(Decimator::new(&i, i.rate()));
                    if i.packed > 0 {
                        self.dst = Dst::new(i.channels as usize, i.dsd_rate).map(Box::new);
                    }
                    i
                }
                Head::More if !self.finished => return false,
                _ => {
                    self.done = true;
                    return false;
                }
            },
        };
        let Some(dec) = self.dec.as_mut() else {
            return false;
        };
        if self.done {
            return false;
        }
        // a frame of the first two channels: to the filters, or as it is
        let raw = self.raw;
        let raw_out = &mut self.raw_out;
        let raw_before = raw_out.len();
        let mut put = |a: u8, b: u8| {
            if raw {
                raw_out.extend_from_slice(&[a, b]);
            } else {
                dec.push(a, b);
            }
        };
        let ch = info.channels as usize;
        let second = usize::from(ch > 1);
        // bytes of a channel still to come
        let left = info
            .channel_bytes()
            .saturating_sub(self.first.saturating_mul(info.frame_bytes()) + self.fed);
        let rev = |b: u8| {
            if info.lsb_first {
                REVERSED[usize::from(b)]
            } else {
                b
            }
        };
        let data = &self.buf[self.pos..];
        let mut took = 0u64;
        let (at, mut empty) = (self.pos, false);
        if info.packed > 0 {
            let n = ch * info.block as usize;
            if self.frame_at * ch >= self.frame.len() {
                self.frame.clear();
                self.frame_at = 0;
                if let Some(d) = self.dst.as_mut() {
                    if d.left() == 0 {
                        // the next frame: its chunk whole (the stream at a seek may start
                        // anywhere before one: on to the next `DSTF`); a damaged frame is
                        // silence
                        match dst_chunk(data, n, self.finished) {
                            Chunk::Frame(at, len, next) => {
                                let _ = d.start(&data[at..at + len]);
                                self.pos += next;
                            }
                            Chunk::Skip(next) => self.pos += next,
                            Chunk::More => {}
                        }
                    }
                    // a piece of it (the work of one read stays small)
                    if d.left() > 0 {
                        self.frame.resize(DST_STEP * ch, 0);
                        let k = d.next(&mut self.frame);
                        self.frame.truncate(k * ch);
                    }
                }
            }
            let k = ((self.frame.len() / ch - self.frame_at) as u64)
                .min(left)
                .min(STEP);
            let from = self.frame_at * ch;
            for f in self.frame[from..].chunks_exact(ch).take(k as usize) {
                put(f[0], f[second]);
            }
            took = k;
            self.frame_at += k as usize;
            // all bytes read and no frame left in them
            empty = self.frame.is_empty()
                && self.pos == self.buf.len()
                && self.dst.as_ref().is_none_or(|d| d.left() == 0);
        } else if info.dff {
            let n = ((data.len() / ch) as u64).min(left).min(STEP);
            for f in data.chunks_exact(ch).take(n as usize) {
                put(f[0], f[second]);
            }
            took = n;
            self.pos += n as usize * ch;
        } else {
            // whole groups of blocks (a channel's block after the other's); the last
            // group's padding is not sound
            let block = info.block as usize;
            let group = block * ch;
            while took < STEP && left > took {
                let rest = &self.buf[self.pos..];
                if rest.len() < group && !self.finished {
                    break;
                }
                // a cut file: what both channels have of the last group
                let n = if rest.len() >= group {
                    block
                } else {
                    rest.len().saturating_sub(second * block).min(block)
                };
                let n = n.min(usize::try_from(left - took).unwrap_or(usize::MAX));
                if n == 0 {
                    break;
                }
                for i in 0..n {
                    put(rev(rest[i]), rev(rest[second * block + i]));
                }
                took += n as u64;
                self.pos += group.min(rest.len());
            }
        }
        self.fed += took;
        let all_in = left == took || (self.finished && took == 0 && (info.packed == 0 || empty));
        let before = self.out.len();
        if raw {
            self.done |= all_in;
        } else if let Some(dec) = self.dec.as_mut() {
            if all_in {
                dec.finish();
                self.done = true;
            }
            dec.run(&mut self.out);
        }
        // let go of what is decoded, now and then
        if self.pos > (1 << 20).max(self.buf.len() / 2) {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        took > 0
            || self.out.len() > before
            || self.raw_out.len() > raw_before
            || all_in
            || self.pos != at
    }

    /// As it is ([`Self::raw`]): moves up to `dst.len()` bytes (whole pairs, left and
    /// right) into `dst`; returns how many. Fewer than asked: waiting for bytes, or the end
    /// (`ended`).
    pub fn read_raw(&mut self, dst: &mut [u8]) -> usize {
        let want = dst.len() / 2 * 2;
        let mut n = 0;
        while n < want {
            // a seek's frames to drop, in bytes of a channel once the rate is known
            if !self.raw_bytes
                && let Some(i) = self.info
            {
                self.skip = self.skip * u64::from(i.decimation()) / 8;
                self.raw_bytes = true;
            }
            let have = self.raw_out.len() - self.raw_at;
            if have == 0 {
                if self.raw_at > 0 {
                    self.raw_out.clear();
                    self.raw_at = 0;
                }
                if !self.decode() {
                    break;
                }
                continue;
            }
            // the bytes a seek drops
            if self.skip > 0 {
                let d = (have / 2).min(usize::try_from(self.skip).unwrap_or(usize::MAX));
                self.raw_at += 2 * d;
                self.skip -= d as u64;
                continue;
            }
            let k = have.min(want - n);
            dst[n..n + k].copy_from_slice(&self.raw_out[self.raw_at..self.raw_at + k]);
            self.raw_at += k;
            n += k;
        }
        if self.done && self.raw_out.len() == self.raw_at {
            self.ended = true;
        }
        n
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst`; returns how many.
    /// Fewer than asked: waiting for bytes, or the end (`ended`).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let want = dst.len() / 2 * 2;
        let mut n = 0;
        while n < want {
            let have = self.out.len() - self.out_at;
            if have == 0 {
                if self.out_at > 0 {
                    self.out.clear();
                    self.out_at = 0;
                }
                if !self.decode() {
                    break;
                }
                continue;
            }
            // the frames a seek drops
            if self.skip > 0 {
                let d = (have / 2).min(usize::try_from(self.skip).unwrap_or(usize::MAX));
                self.out_at += 2 * d;
                self.skip -= d as u64;
                continue;
            }
            let k = have.min(want - n);
            dst[n..n + k].copy_from_slice(&self.out[self.out_at..self.out_at + k]);
            self.out_at += k;
            n += k;
        }
        if self.done && self.out.len() == self.out_at {
            self.ended = true;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// A sine of `freq` at `amp` as DSD bits (one bool per bit), by a second-order
    /// sigma-delta modulator (error feedback, noise shaped by (1 - 1/z)^2).
    pub(crate) fn modulate(freq: f64, amp: f64, rate: u32, bits: usize, phase: f64) -> Vec<bool> {
        let (mut e1, mut e2) = (0f64, 0f64);
        (0..bits)
            .map(|i| {
                let x = amp * (2.0 * PI * freq * i as f64 / f64::from(rate) + phase).sin();
                let v = x + 2.0 * e1 - e2;
                let y = if v >= 0.0 { 1.0 } else { -1.0 };
                e2 = e1;
                e1 = v - y;
                y > 0.0
            })
            .collect()
    }

    /// Bits to bytes, the first bit the highest (or the lowest).
    fn pack(bits: &[bool], lsb: bool) -> Vec<u8> {
        bits.chunks(8)
            .map(|c| {
                c.iter().enumerate().fold(0u8, |b, (i, &v)| {
                    let at = if lsb { i } else { 7 - i };
                    b | (u8::from(v) << at)
                })
            })
            .collect()
    }

    pub(crate) fn dsf_file(channels: &[Vec<bool>], rate: u32) -> Vec<u8> {
        let bits = channels[0].len();
        let block = 4096usize;
        let bytes: Vec<Vec<u8>> = channels.iter().map(|c| pack(c, true)).collect();
        let groups = bytes[0].len().div_ceil(block);
        let mut data = Vec::new();
        for g in 0..groups {
            for c in &bytes {
                let mut b = c[g * block..c.len().min((g + 1) * block)].to_vec();
                b.resize(block, 0);
                data.extend_from_slice(&b);
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"DSD ");
        out.extend_from_slice(&28u64.to_le_bytes());
        out.extend_from_slice(&((92 + data.len()) as u64).to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&52u64.to_le_bytes());
        for v in [1u32, 0, 2, channels.len() as u32, rate, 1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(bits as u64).to_le_bytes());
        out.extend_from_slice(&(block as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&((12 + data.len()) as u64).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    pub(crate) fn dff_file(channels: &[Vec<bool>], rate: u32) -> Vec<u8> {
        let bytes: Vec<Vec<u8>> = channels.iter().map(|c| pack(c, false)).collect();
        let mut data = Vec::new();
        for i in 0..bytes[0].len() {
            for c in &bytes {
                data.push(c[i]);
            }
        }
        let chunk = |id: &[u8], body: &[u8]| {
            let mut c = id.to_vec();
            c.extend_from_slice(&(body.len() as u64).to_be_bytes());
            c.extend_from_slice(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let mut prop = b"SND ".to_vec();
        prop.extend(chunk(b"FS  ", &rate.to_be_bytes()));
        let mut chnl = (channels.len() as u16).to_be_bytes().to_vec();
        for i in 0..channels.len() {
            chnl.extend_from_slice(if i == 0 { b"SLFT" } else { b"SRGT" });
        }
        prop.extend(chunk(b"CHNL", &chnl));
        prop.extend(chunk(b"CMPR", b"DSD \x0enot compressed\0"));
        let mut form = b"DSD ".to_vec();
        form.extend(chunk(b"FVER", &0x0105_0000u32.to_be_bytes()));
        form.extend(chunk(b"PROP", &prop));
        form.extend(chunk(b"COMT", &[0, 0]));
        form.extend(chunk(b"DSD ", &data));
        form.extend(chunk(b"DIIN", &chunk(b"DITI", b"\0\0\0\x05title")));
        chunk(b"FRM8", &form)
    }

    /// The same bits as a DST DSDIFF of frames stored plain (a flags byte of zero, then
    /// the frame's DSD bytes; each frame with a `DSTC` after it); and its frames' places.
    /// The bits: whole frames.
    fn dst_file(channels: &[Vec<bool>], rate: u32) -> (Vec<u8>, Vec<usize>) {
        let plain = dff_file(channels, rate);
        let info = parse(&plain).unwrap();
        let data = &plain[info.start..info.start + info.channel_bytes() as usize * channels.len()];
        let frame = (rate / 75 / 8) as usize * channels.len();
        assert_eq!(data.len() % frame, 0);
        let head = plain.windows(4).position(|w| w == b"DSD ").unwrap();
        let chunk = |id: &[u8], body: &[u8]| {
            let mut c = id.to_vec();
            c.extend_from_slice(&(body.len() as u64).to_be_bytes());
            c.extend_from_slice(body);
            if body.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        // the form up to its samples, the compression another
        let mut form = plain[head..info.start - 12].to_vec();
        let at = form.windows(4).position(|w| w == b"CMPR").unwrap();
        form[at + 12..at + 16].copy_from_slice(b"DST ");
        let mut body = chunk(b"FRTE", &[0, 0, 0, (data.len() / frame) as u8, 0, 75]);
        let mut places = Vec::new();
        let base = 12 + form.len() + 12;
        for f in data.chunks(frame) {
            places.push(base + body.len());
            let mut d = vec![0u8];
            d.extend_from_slice(f);
            body.extend(chunk(b"DSTF", &d));
            body.extend(chunk(b"DSTC", &[1, 2, 3, 4]));
        }
        form.extend(chunk(b"DST ", &body));
        form.extend(chunk(b"DIIN", &chunk(b"DITI", b"\0\0\0\x05title")));
        (chunk(b"FRM8", &form), places)
    }

    pub(crate) fn play(s: &mut DsdPush, file: &[u8], chunk: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0f32; 1000];
        for part in file.chunks(chunk) {
            s.push(part);
            loop {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
            }
        }
        s.finish();
        loop {
            let n = s.read(&mut buf);
            out.extend_from_slice(&buf[..n]);
            if n == 0 {
                break;
            }
        }
        out
    }

    /// The level of `freq` in `x` (one channel of interleaved stereo), and the error left
    /// after it (a least-squares fit of a sine and cosine), away from the ends.
    fn fit(x: &[f32], ch: usize, freq: f64, rate: f64) -> (f64, f64) {
        let n = x.len() / 2;
        let part = n / 8..n * 7 / 8;
        let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for i in part.clone() {
            let w = 2.0 * PI * freq * i as f64 / rate;
            let (s, c, v) = (w.sin(), w.cos(), f64::from(x[2 * i + ch]));
            ss += s * s;
            cc += c * c;
            sc += s * c;
            xs += v * s;
            xc += v * c;
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((xs * cc - xc * sc) / det, (xc * ss - xs * sc) / det);
        let mut err = 0.0;
        for i in part.clone() {
            let w = 2.0 * PI * freq * i as f64 / rate;
            let d = f64::from(x[2 * i + ch]) - a * w.sin() - b * w.cos();
            err += d * d;
        }
        ((a * a + b * b).sqrt(), (err / part.len() as f64).sqrt())
    }

    const DSD64: u32 = 2_822_400;

    #[test]
    fn rates_and_lengths() {
        for (rate, out, d) in [
            (DSD64, 88_200, 32),
            (2 * DSD64, 88_200, 64),
            (8 * DSD64, 88_200, 256),
            (3_072_000, 96_000, 32),
        ] {
            let info = Info {
                dff: true,
                dsd_rate: rate,
                channels: 2,
                lsb_first: false,
                samples: 1000,
                start: 0,
                block: 4096,
                packed: 0,
            };
            assert_eq!((info.rate(), info.decimation()), (out, d), "{rate}");
            assert_eq!(info.frames(), 1000u64.div_ceil(u64::from(d)));
            assert!(
                info.warmup() > 10 && info.warmup() < 200,
                "{}",
                info.warmup()
            );
        }
    }

    #[test]
    fn a_sine_comes_out_clean_from_dsf_and_dff() {
        let bits = DSD64 as usize / 4;
        let l = modulate(1000.0, 0.5, DSD64, bits, 0.0);
        let r = modulate(5000.0, 0.25, DSD64, bits, 1.0);
        let dsf = dsf_file(&[l.clone(), r.clone()], DSD64);
        let dff = dff_file(&[l, r], DSD64);
        let mut a = DsdPush::new();
        let out = play(&mut a, &dsf, 7777);
        assert!(a.ended());
        assert_eq!(out.len() / 2, bits.div_ceil(32));
        let mut b = DsdPush::new();
        let out2 = play(&mut b, &dff, 65_536);
        assert!(b.ended());
        assert_eq!(out, out2, "DSF and DFF of the same bits");
        let (al, el) = fit(&out, 0, 1000.0, 88_200.0);
        let (ar, er) = fit(&out, 1, 5000.0, 88_200.0);
        let (dl, dr) = (20.0 * (el / al).log10(), 20.0 * (er / ar).log10());
        eprintln!("1 kHz {al:.5} ({dl:.1} dB), 5 kHz {ar:.5} ({dr:.1} dB)");
        assert!((al - 0.5).abs() < 1e-3 && (ar - 0.25).abs() < 1e-3);
        // what is left is the modulator's own noise (second order) up to 44.1 kHz
        assert!(dl < -50.0 && dr < -50.0);
    }

    #[test]
    fn raw_to_pcm_at_the_stream_rate_and_halved() {
        // DSD128: the stream's rate is 88.2 kHz (two halvings), halved once — 44.1 kHz
        let rate = 2 * DSD64;
        let bits = rate as usize / 4;
        let l = pack(&modulate(1000.0, 0.5, rate, bits, 0.0), false);
        let r = pack(&modulate(5000.0, 0.25, rate, bits, 1.0), false);
        let pairs: Vec<u8> = l.iter().zip(&r).flat_map(|(&a, &b)| [a, b]).collect();
        for want in [88_200, 44_100, 176_400, 352_800, 1_411_200] {
            let mut p = RawPcm::at(rate, want).expect("a rate it makes");
            assert_eq!(p.rate(), want);
            let mut out = Vec::new();
            for c in pairs.chunks(9_999) {
                p.push(c, &mut out);
            }
            // the filters' reach is still to come: all but that much is out
            let frames = (bits / (rate / want) as usize) as f64;
            assert!((out.len() / 2) as f64 > frames * 0.9, "{want}");
            let (al, el) = fit(&out, 0, 1000.0, f64::from(want));
            let (ar, er) = fit(&out, 1, 5000.0, f64::from(want));
            assert!(
                (al - 0.5).abs() < 1e-3 && (ar - 0.25).abs() < 1e-3,
                "{want}"
            );
            assert!(20.0 * (el / al).log10() < -50.0, "{want}");
            assert!(20.0 * (er / ar).log10() < -50.0, "{want}");
        }
    }

    /// The f64 taps of a filter's steep stage (the last halving, at twice the stream's rate
    /// `base`; the first doubling's are the same), and its stop edge.
    fn steep(filter: Filter, base: f64) -> (Vec<f64>, f64) {
        let pass = if filter.soft { SOFT } else { PASS } * base;
        let more = if filter.soft { SOFT_MORE } else { 0 };
        let h = half_band_whole(&half_band_longer(2.0 * base, pass, more));
        let h = if filter.minimum { minimum_phase(&h) } else { h };
        (h, base - pass)
    }

    /// `h`'s magnitude at `f` (rate `r`), dB.
    fn gain(h: &[f64], f: f64, r: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &t) in h.iter().enumerate() {
            let (s, c) = (2.0 * PI * f * n as f64 / r).sin_cos();
            re += t * c;
            im -= t * s;
        }
        20.0 * re.hypot(im).log10()
    }

    /// The four of the band to 40 kHz (wide is the same an octave up).
    fn narrow() -> impl Iterator<Item = Filter> {
        Filter::all().filter(|f| !f.wide)
    }

    #[test]
    fn filters_by_design() {
        for base in [88_200.0, 96_000.0] {
            let r = 2.0 * base;
            for filter in narrow() {
                let (h, stop) = steep(filter, base);
                // flat to 20 kHz (and to its own edge)
                let edge = if filter.soft { SOFT } else { PASS } * base;
                let flat = (0..=200)
                    .map(|i| gain(&h, edge * f64::from(i) / 200.0, r).abs())
                    .fold(0.0, f64::max);
                // stopped from its edge on
                let stopped = (0..=400)
                    .map(|i| gain(&h, stop + (base - stop) * f64::from(i) / 400.0, r))
                    .fold(f64::MIN, f64::max);
                // the ringing: from the first tap 60 dB under the peak to it, and from it
                // to the last
                let peak = (0..h.len())
                    .max_by(|&a, &b| h[a].abs().total_cmp(&h[b].abs()))
                    .unwrap();
                let big = |n: &usize| h[*n].abs() > h[peak].abs() * 1e-3;
                let first = (0..h.len()).find(big).unwrap();
                let last = (0..h.len()).rev().find(big).unwrap();
                let us = |n: usize| n as f64 / r * 1e6;
                eprintln!(
                    "{:>7} at {:.1} kHz: {} taps, flat to {:.2} kHz ±{flat:.1e} dB, \
                     from {:.2} kHz {stopped:.1} dB, ringing {:.0} µs before, {:.0} after",
                    filter.name(),
                    base / 1000.0,
                    h.len(),
                    edge / 1000.0,
                    stop / 1000.0,
                    us(peak - first),
                    us(last - peak),
                );
                assert!(flat < 1e-4, "{filter:?} {base}");
                assert!(stopped < -119.0, "{filter:?} {base}");
                if filter.minimum {
                    // nothing rings before the sound: the peak comes within its rise
                    assert!(peak - first < 8, "{peak} {first}");
                    // the linear one's magnitude, through the band and its edge
                    let (linear, _) = steep(
                        Filter {
                            minimum: false,
                            ..filter
                        },
                        base,
                    );
                    for i in 0..=100 {
                        let f = stop * f64::from(i) / 100.0;
                        let (a, b) = (gain(&h, f, r), gain(&linear, f, r));
                        // the same in the band, within float's grain deep in the edge
                        let near = if b > -40.0 { 1e-3 } else { 0.05 };
                        assert!((a - b).abs() < near || b < -100.0, "{f}: {a} {b}");
                    }
                } else {
                    assert_eq!(peak - first, last - peak);
                }
            }
        }
    }

    #[test]
    fn minimum_phase_stages_follow_their_taps() {
        // an impulse in: the halving gives every other tap, the doubling every tap times 2
        let minimum = Filter {
            minimum: true,
            ..Filter::default()
        };
        let (h, _) = steep(minimum, 88_200.0);
        for q in [40usize, 41] {
            let mut x = vec![0f32; 2 * 600];
            x[2 * q] = 1.0;
            x[2 * q + 1] = -1.0;
            let mut s = MinHalving::new(&half_band(176_400.0, PASS * 88_200.0));
            let mut y = Vec::new();
            for c in x.chunks(34) {
                s.push(c);
                s.run(&mut y);
            }
            assert_eq!(y.len(), 600);
            for j in 0..300usize {
                let want = (2 * j)
                    .checked_sub(q)
                    .and_then(|n| h.get(n))
                    .copied()
                    .unwrap_or(0.0);
                assert!((f64::from(y[2 * j]) - want).abs() < 1e-6, "{q} {j}");
                assert!((f64::from(y[2 * j + 1]) + want).abs() < 1e-6, "{q} {j}");
            }
        }
        let q = 30;
        let mut x = vec![0f32; 2 * 300];
        x[2 * q] = 1.0;
        let mut d = MinDoubling::new(&half_band(176_400.0, PASS * 88_200.0));
        let mut y = Vec::new();
        for c in x.chunks(22) {
            d.push(c);
            d.run(&mut y);
        }
        assert_eq!(y.len(), 4 * 300);
        for m in 0..600usize {
            let want = (m
                .checked_sub(2 * q)
                .and_then(|n| h.get(n))
                .copied()
                .unwrap_or(0.0))
                * 2.0;
            assert!((f64::from(y[2 * m]) - want).abs() < 2e-6, "{m}");
        }
    }

    #[test]
    fn names_and_words() {
        for f in Filter::all() {
            assert_eq!(Filter::parse(f.name()), Some(f));
        }
        let wide = Filter::parse("wide").unwrap();
        assert!(wide.wide && !wide.soft && !wide.minimum);
        // words change what they name, the rest stays
        let f = wide.with_words("soft-minimum").unwrap();
        assert_eq!(f.name(), "wide-soft-minimum");
        assert_eq!(f.with_words("sharp-linear").unwrap().name(), "wide");
        assert_eq!(f.with_words("normal").unwrap().name(), "soft-minimum");
        for bad in ["", "soft-", "loud", "wide--soft"] {
            assert_eq!(Filter::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_wide_lowpass_by_design() {
        for minimum in [false, true] {
            for (pass, stop) in [WIDE_128, WIDE_128_SOFT] {
                let r = 176_400.0;
                let (pass, stop) = (pass * 88_200.0, stop * 88_200.0);
                let t = Trim::new(r, pass, stop, minimum);
                let h: Vec<f64> = t.taps.iter().rev().map(|&x| f64::from(x)).collect();
                let flat = (0..=200)
                    .map(|i| gain(&h, pass * f64::from(i) / 200.0, r).abs())
                    .fold(0.0, f64::max);
                let stopped = (0..=400)
                    .map(|i| gain(&h, stop + (r / 2.0 - stop) * f64::from(i) / 400.0, r))
                    .fold(f64::MIN, f64::max);
                eprintln!(
                    "wide DSD128 {}: {} taps, flat to {:.0} kHz ±{flat:.1e} dB, from {:.0} kHz {stopped:.1} dB",
                    if minimum { "minimum" } else { "linear" },
                    h.len(),
                    pass / 1000.0,
                    stop / 1000.0
                );
                // f32 taps: their rounding sets the floor
                assert!(flat < 1e-4, "{pass} {minimum}");
                assert!(stopped < -118.0, "{pass} {minimum}");
            }
        }
    }

    #[test]
    fn wide_lets_the_octave_above_through() {
        // DSD256: a tone at 60 kHz comes out wide, not otherwise; DSD128: one at 49 kHz
        // comes out wide, one at 70 kHz does not
        for (rate, tone, kept) in [
            (4 * DSD64, 60_000.0, true),
            (2 * DSD64, 49_000.0, true),
            (2 * DSD64, 70_000.0, false),
        ] {
            let bits = rate as usize / 10;
            let l = pack(&modulate(1000.0, 0.5, rate, bits, 0.0), false);
            let r = pack(&modulate(tone, 0.1, rate, bits, 1.0), false);
            let pairs: Vec<u8> = l.iter().zip(&r).flat_map(|(&a, &b)| [a, b]).collect();
            // (sharp only: a soft one's slope reaches these tones)
            for filter in Filter::all().filter(|f| !f.soft) {
                let want = 352_800;
                let mut p = RawPcm::with(rate, want, filter).unwrap();
                let mut out = Vec::new();
                p.push(&pairs, &mut out);
                let (al, _) = fit(&out, 0, 1000.0, f64::from(want));
                let (ar, _) = fit(&out, 1, tone, f64::from(want));
                let db = 20.0 * (ar / 0.1).log10();
                assert!((al - 0.5).abs() < 1e-3, "{filter:?} {rate} {tone}: {al}");
                if filter.wide && kept {
                    assert!(db.abs() < 0.05, "{filter:?} {rate} {tone}: {db:.2} dB");
                } else {
                    assert!(db < -90.0, "{filter:?} {rate} {tone}: {db:.1} dB");
                }
            }
        }
    }

    #[test]
    fn every_filter_keeps_the_band() {
        let rate = 2 * DSD64;
        let bits = rate as usize / 4;
        let l = pack(&modulate(1000.0, 0.5, rate, bits, 0.0), false);
        let r = pack(&modulate(18_000.0, 0.25, rate, bits, 1.0), false);
        let pairs: Vec<u8> = l.iter().zip(&r).flat_map(|(&a, &b)| [a, b]).collect();
        for filter in Filter::all() {
            for want in [44_100, 88_200, 176_400, 352_800] {
                let mut p = RawPcm::with(rate, want, filter).expect("a rate it makes");
                assert_eq!((p.rate(), p.filter()), (want, filter.at(rate, want)));
                let mut out = Vec::new();
                for c in pairs.chunks(7_777) {
                    p.push(c, &mut out);
                }
                let (al, el) = fit(&out, 0, 1000.0, f64::from(want));
                let (ar, er) = fit(&out, 1, 18_000.0, f64::from(want));
                assert!(
                    (al - 0.5).abs() < 1e-3 && (ar - 0.25).abs() < 1e-3,
                    "{filter:?} {want}: {al} {ar}"
                );
                assert!(20.0 * (el / al).log10() < -50.0, "{filter:?} {want}");
                assert!(20.0 * (er / ar).log10() < -50.0, "{filter:?} {want}");
            }
        }
    }

    /// What each filter costs: `DSD_FILTER_COST=1 cargo test --release -p audiocore
    /// filter_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn filter_cost() {
        for (name, rate) in [
            ("DSD64", DSD64),
            ("DSD128", 2 * DSD64),
            ("DSD512", 8 * DSD64),
        ] {
            let bits = rate as usize;
            let l = pack(&modulate(1000.0, 0.5, rate, bits, 0.0), false);
            let pairs: Vec<u8> = l.iter().flat_map(|&a| [a, a]).collect();
            for want in [88_200, 352_800, 1_411_200] {
                let line: Vec<String> = Filter::all()
                    .filter(|f| want > 88_200 || !f.wide)
                    .map(|filter| {
                        let mut p = RawPcm::with(rate, want, filter).unwrap();
                        let mut out = Vec::with_capacity(4 * want as usize);
                        let t = std::time::Instant::now();
                        for c in pairs.chunks(65_536) {
                            out.clear();
                            p.push(c, &mut out);
                        }
                        format!(
                            "{} {:.1}%",
                            filter.name(),
                            t.elapsed().as_secs_f64() * 100.0
                        )
                    })
                    .collect();
                eprintln!(
                    "{name} → {:.1} kHz: {}",
                    f64::from(want) / 1000.0,
                    line.join(", ")
                );
            }
        }
    }

    #[test]
    fn doubling_keeps_the_frames_and_takes_out_the_images() {
        // the stream's frames are every other one at twice the rate, exactly
        let rate = 2 * DSD64;
        let bits = rate as usize / 8;
        let l = pack(&modulate(1000.0, 0.5, rate, bits, 0.0), false);
        let pairs: Vec<u8> = l.iter().flat_map(|&a| [a, a]).collect();
        let (mut one, mut two) = (RawPcm::new(rate), RawPcm::at(rate, 176_400).unwrap());
        let (mut a, mut b) = (Vec::new(), Vec::new());
        one.push(&pairs, &mut a);
        two.push(&pairs, &mut b);
        let n = (b.len() / 4).min(a.len() / 2);
        assert!(n > 10_000);
        for k in 0..n {
            assert_eq!(
                [a[2 * k], a[2 * k + 1]],
                [b[4 * k], b[4 * k + 1]],
                "frame {k}"
            );
        }
        // a tone near the top of the band: its image (88.2 kHz less it) is gone
        let mut d = Doubling::new(&half_band(176_400.0, PASS * 88_200.0));
        let x: Vec<f32> = (0..88_200)
            .flat_map(|i| {
                let v = (0.9 * (2.0 * PI * 39_000.0 * i as f64 / 88_200.0).sin()) as f32;
                [v, v]
            })
            .collect();
        let mut y = Vec::new();
        d.push(&x);
        d.run(&mut y);
        // amplitudes under a Hann window (its sidelobes fall fast: the tone does not leak
        // into the image's bin, as it would into a plain fit)
        let level = |f: f64| {
            let n = y.len() / 2;
            let (mut re, mut im, mut w_sum) = (0f64, 0f64, 0f64);
            for k in 0..n {
                let w = 0.5 - 0.5 * (2.0 * PI * k as f64 / n as f64).cos();
                let ph = 2.0 * PI * f * k as f64 / 176_400.0;
                re += w * f64::from(y[2 * k]) * ph.cos();
                im += w * f64::from(y[2 * k]) * ph.sin();
                w_sum += w;
            }
            2.0 * (re * re + im * im).sqrt() / w_sum
        };
        let (tone, image) = (level(39_000.0), level(49_200.0));
        eprintln!(
            "tone {tone:.6}, image {:.1} dB",
            20.0 * (image / tone).log10()
        );
        assert!((tone - 0.9).abs() < 1e-3);
        assert!(20.0 * (image / tone).log10() < -110.0);
    }

    #[test]
    fn mono_is_doubled_and_chunks_do_not_matter() {
        let bits = 40_000;
        let m = modulate(3000.0, 0.4, 2 * DSD64, bits, 0.0);
        let file = dsf_file(&[m], 2 * DSD64);
        let whole = play(&mut DsdPush::new(), &file, file.len());
        for chunk in [1, 13, 4096] {
            assert_eq!(
                play(&mut DsdPush::new(), &file, chunk),
                whole,
                "chunk {chunk}"
            );
        }
        assert!(whole.chunks(2).all(|f| f[0] == f[1]));
        assert_eq!(whole.len() / 2, bits.div_ceil(64));
    }

    /// A seek the player's way: the head, then the bytes from a seek unit before the
    /// time, the warm-up dropped: the same samples as from the start.
    #[test]
    fn a_seek_is_exact() {
        let bits = DSD64 as usize / 2;
        let l = modulate(440.0, 0.5, DSD64, bits, 0.0);
        let r = modulate(7000.0, 0.3, DSD64, bits, 2.0);
        for file in [
            dsf_file(&[l.clone(), r.clone()], DSD64),
            dff_file(&[l.clone(), r.clone()], DSD64),
        ] {
            let info = parse(&file).unwrap();
            let all = play(&mut DsdPush::new(), &file, 65_536);
            let g = info.granule();
            for target in [info.warmup(), 5000, 12_345, info.frames() - 3] {
                let first = (target - info.warmup()) / g * g;
                let mut s = DsdPush::starting_at(first, target - first);
                s.push(&file[..info.start]);
                let from = info.start + (first / g * info.granule_bytes()) as usize;
                let rest = play(&mut s, &file[from..], 50_000);
                assert_eq!(s.first_sample(), Some(target));
                assert_eq!(
                    rest,
                    all[2 * target as usize..],
                    "dff {}: from frame {target}",
                    info.dff
                );
            }
        }
    }

    /// Damaged heads (random bytes in the first hundred): no panic, whatever comes out.
    #[test]
    fn damaged_heads_do_not_panic() {
        let bits = modulate(1000.0, 0.5, DSD64, 20_000, 0.0);
        let files = [
            dsf_file(&[bits.clone(), bits.clone()], DSD64),
            dff_file(&[bits.clone(), bits], DSD64),
        ];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..3000 {
            let mut f = files[round % 2].clone();
            for _ in 0..1 + next() % 4 {
                let at = (next() % 120) as usize;
                f[at] = next() as u8;
            }
            let mut s = DsdPush::new();
            let out = play(&mut s, &f, 1 + (next() % 5000) as usize);
            assert!(s.ended(), "round {round}");
            assert!(out.iter().all(|v| v.is_finite()), "round {round}");
        }
    }

    /// DST frames (stored plain) play as the same bits uncompressed, in any pieces, and
    /// seek to the same frames: from a frame's chunk or from bytes before it.
    #[test]
    fn dst_plays_and_seeks_as_plain() {
        let bits = 12 * (DSD64 as usize / 75);
        let l = modulate(440.0, 0.5, DSD64, bits, 0.0);
        let r = modulate(7000.0, 0.3, DSD64, bits, 2.0);
        let plain = dff_file(&[l.clone(), r.clone()], DSD64);
        let (dst, places) = dst_file(&[l, r], DSD64);
        let info = parse(&dst).unwrap();
        assert_eq!(info.frames(), parse(&plain).unwrap().frames());
        let all = play(&mut DsdPush::new(), &plain, 65_536);
        for chunk in [1, 13, 4096, 1 << 20] {
            assert_eq!(
                play(&mut DsdPush::new(), &dst, chunk),
                all,
                "pieces of {chunk}"
            );
        }
        let g = info.granule();
        assert_eq!(g, 1176);
        for (unit, back) in [(1, 0), (3, 1), (5, 5000), (11, 9)] {
            let first = unit as u64 * g;
            let target = first + info.warmup() + 3;
            let mut s = DsdPush::starting_at(first, target - first);
            s.push(&dst[..info.start]);
            let rest = play(&mut s, &dst[places[unit] - back..], 7000);
            assert_eq!(s.first_sample(), Some(target));
            assert_eq!(
                rest,
                all[2 * target as usize..],
                "frame {unit}, {back} bytes before"
            );
        }
    }

    fn play_raw(s: &mut DsdPush, file: &[u8], chunk: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 1001];
        let mut drain = |s: &mut DsdPush| loop {
            let n = s.read_raw(&mut buf);
            out.extend_from_slice(&buf[..n]);
            if n < buf.len() - 1 {
                break;
            }
        };
        for part in file.chunks(chunk) {
            s.push(part);
            drain(s);
        }
        s.finish();
        drain(s);
        assert!(s.ended());
        out
    }

    /// DSD as it is: DSF, DSDIFF and DST give the very bits encoded, the first bit in time
    /// a byte's highest, left and right interleaved, in pieces of any size; a seek from a
    /// seek unit and a byte count lands on that byte exactly.
    #[test]
    fn as_it_is_bit_for_bit() {
        let bits = 12 * (DSD64 as usize / 75);
        let l = modulate(440.0, 0.5, DSD64, bits, 0.0);
        let r = modulate(7000.0, 0.3, DSD64, bits, 2.0);
        let want: Vec<u8> = pack(&l, false)
            .into_iter()
            .zip(pack(&r, false))
            .flat_map(|(a, b)| [a, b])
            .collect();
        let dsf = dsf_file(&[l.clone(), r.clone()], DSD64);
        let dff = dff_file(&[l.clone(), r.clone()], DSD64);
        let (dst, places) = dst_file(&[l, r], DSD64);
        for (name, file) in [("dsf", &dsf), ("dff", &dff), ("dst", &dst)] {
            for chunk in [1, 13, 4096, 1 << 20] {
                let got = play_raw(&mut DsdPush::raw(), file, chunk);
                assert!(
                    got == want,
                    "{name}, pieces of {chunk}: not the bits encoded"
                );
            }
            let info = parse(file).unwrap();
            let (g, per) = (info.granule(), u64::from(info.decimation()) / 8);
            for (unit, skip) in [(0u64, 0u64), (1, 3), (5, 250), (11, 17)] {
                let first = unit * g;
                if first >= info.frames() {
                    continue;
                }
                let mut s = DsdPush::raw_starting_at(first, skip);
                s.push(&file[..info.start]);
                let from = if name == "dst" {
                    places[unit as usize]
                } else {
                    info.start + (first / g * info.granule_bytes()) as usize
                };
                let rest = play_raw(&mut s, &file[from..], 7000);
                let at = 2 * ((first + skip) * per) as usize;
                assert!(
                    rest == want[at..],
                    "{name}: from unit {unit}, {skip} frames on"
                );
                assert_eq!(s.first_sample(), Some(first + skip));
            }
        }
    }

    /// Damaged DST bytes: no panic, the stream ends.
    #[test]
    fn damaged_dst_does_not_panic() {
        let bits = modulate(1000.0, 0.5, DSD64, 4 * (DSD64 as usize / 75), 0.0);
        let (file, places) = dst_file(&[bits.clone(), bits], DSD64);
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..300 {
            let mut f = file.clone();
            for _ in 0..1 + next() % 6 {
                // in the head, a chunk's head, a frame's first bytes (its flags: coded)
                let at = match next() % 3 {
                    0 => (next() % 200) as usize,
                    1 => places[(next() % 4) as usize] + (next() % 12) as usize,
                    _ => places[(next() % 4) as usize] + 12 + (next() % 40) as usize,
                };
                f[at] = next() as u8;
            }
            let mut s = DsdPush::new();
            let out = play(&mut s, &f, 1 + (next() % 9000) as usize);
            assert!(s.ended(), "round {round}");
            assert!(out.iter().all(|v| v.is_finite()), "round {round}");
        }
    }

    #[test]
    fn not_dsd() {
        let mut s = DsdPush::new();
        s.push(b"RIFF....WAVEfmt whatever");
        assert_eq!(s.read(&mut [0.0; 8]), 0);
        assert!(s.ended());
        // rates whose filters would have no room: odd above 100 kHz after the first step
        assert!(parse(&dff_file(&[vec![true; 64]], 1_000_008)).is_none());
        assert!(parse(&dsf_file(&[vec![true; 64]], 2 * 100_001 * 8 + 16)).is_some());
        // a DST compression with samples not compressed
        let mut f = dff_file(&[vec![true; 64]], DSD64);
        let at = f.windows(4).position(|w| w == b"CMPR").unwrap();
        f[at + 12..at + 16].copy_from_slice(b"DST ");
        assert!(parse(&f).is_none());
    }
}
