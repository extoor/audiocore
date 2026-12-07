//! AAC-LC (ISO/IEC 14496-3, the low-complexity profile): this project's own decoder.
//!
//! A frame (an ADTS frame's payload, or an MP4 sample) is a raw data block: its elements
//! are read in turn, the first channel pair (or, without one, the first single channel)
//! is decoded to 1024 frames of stereo, the rest of the elements read and let go. The
//! spectral tools of LC are all here: sections, scale factors, the 11 spectral
//! codebooks with escapes, pulses, temporal noise shaping, mid/side and intensity
//! stereo, perceptual noise substitution; the filter bank is an IMDCT of 2048 or eight
//! of 256 (through a complex FFT of a quarter of that), sine or Kaiser-Bessel-derived
//! windows, long, start, short and stop sequences.
//!
//! HE-AAC: SBR (`sbr.rs`) puts the band above the core back, the output at twice the
//! core's rate (2048 frames a block), signalled in the config or found in the first
//! block (implicit); parametric stereo (HE-AAC v2, `ps.rs`: 20 and 34 bands, phases) makes
//! a mono channel stereo.
//!
//! Not decoded: coupling channel elements (a frame with one is silent), the Main, SSR
//! and LTP profiles, the 960-sample frames of DAB.

use crate::aac_tables::{BOOKS, RATES, SCALEFACTORS, TNS_MAX_BANDS, bands};
use crate::mp4;
use crate::resample::bessel_i0;
use crate::sbr::{Qmf, Sbr};
use std::f64::consts::PI;

/// The stream's configuration (AudioSpecificConfig, or an ADTS header's fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The audio object type: 2 for LC (HE-AAC's core is LC too).
    pub object: u8,
    /// The index of the core's sampling rate (`RATES`), and that rate.
    pub rate_index: usize,
    pub rate: u32,
    /// The channel configuration (0: a program config element says).
    pub channels: u8,
    /// HE-AAC: the stream carries SBR (signalled in the config, or found in its first
    /// frame); the output is at twice `rate`.
    pub sbr: bool,
    /// Which elements are the front left and right.
    pub front: Front,
}

/// The elements played as the front left and right: of more channels, the outer front
/// pair (a program config element lists the front from the centre out).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Front {
    /// The first channel pair (or the first single channel, or the first two).
    #[default]
    First,
    /// The channel pair of this many before it (configuration 7: the second).
    Pair(u8),
    /// The channel pair of this element tag.
    PairTag(u8),
    /// The single channels of these tags.
    Singles(u8, u8),
}

/// The index of the band table nearest to an explicit sampling rate.
fn rate_index(rate: u32) -> usize {
    const FROM: [u32; 11] = [
        92017, 75132, 55426, 46009, 37566, 27713, 23004, 18783, 13856, 11502, 9391,
    ];
    FROM.iter().position(|&f| rate >= f).unwrap_or(11)
}

impl Config {
    /// An AudioSpecificConfig (an MP4's `esds`): LC and HE-AAC (whose core is LC).
    pub fn parse(b: &[u8]) -> Option<Self> {
        let mut r = Bits::new(b);
        let object = |r: &mut Bits| match r.read(5) {
            31 => 32 + r.read(6),
            o => o,
        };
        let rate_of = |r: &mut Bits| match r.read(4) {
            15 => {
                let f = r.read(24);
                (rate_index(f), f)
            }
            i if (i as usize) < RATES.len() => (i as usize, RATES[i as usize]),
            _ => (usize::MAX, 0),
        };
        let mut o = object(&mut r);
        let (rate_index, rate) = rate_of(&mut r);
        let channels = r.read(4) as u8;
        let mut sbr = false;
        if o == 5 || o == 29 {
            sbr = true;
            rate_of(&mut r);
            o = object(&mut r);
        }
        if o != 2 || rate_index >= RATES.len() || rate == 0 {
            return None;
        }
        // GASpecificConfig: 1024-sample frames only
        if r.bit() {
            return None;
        }
        if r.bit() {
            r.skip(14);
        }
        r.skip(1);
        let front = match channels {
            0 => program_config(&mut r),
            7 => Front::Pair(1),
            _ => Front::First,
        };
        let whole = !r.over;
        // SBR signalled after the core's config (backward compatible)
        if !sbr && r.left() >= 16 && r.read(11) == 0x2B7 && object(&mut r) == 5 && r.bit() {
            sbr = rate_of(&mut r).1 > 0 && !r.over;
        }
        whole.then_some(Self {
            object: 2,
            rate_index,
            rate,
            channels,
            sbr,
            front,
        })
    }
}

/// A bit reader, the highest bit first; past the end it reads zeros and says so (`over`).
pub(crate) struct Bits<'a> {
    b: &'a [u8],
    pub(crate) pos: usize,
    pub(crate) over: bool,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Self {
            b,
            pos: 0,
            over: false,
        }
    }

    /// The next `n` bits (1..=32) without taking them.
    pub(crate) fn peek(&self, n: u32) -> u32 {
        let at = self.pos >> 3;
        let w = match self.b.get(at..at + 8) {
            Some(s) => u64::from_be_bytes(s.try_into().unwrap_or([0; 8])),
            None => (0..8).fold(0u64, |w, i| {
                w << 8 | u64::from(*self.b.get(at + i).unwrap_or(&0))
            }),
        };
        ((w << (self.pos & 7)) >> (64 - n)) as u32
    }

    pub(crate) fn skip(&mut self, n: u32) {
        self.pos += n as usize;
        if self.pos > self.b.len() * 8 {
            self.over = true;
        }
    }

    pub(crate) fn read(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }

    pub(crate) fn bit(&mut self) -> bool {
        self.read(1) == 1
    }

    /// Goes to bit `pos` (past the end: `over`).
    pub(crate) fn seek(&mut self, pos: usize) {
        self.pos = pos;
        if pos > self.b.len() * 8 {
            self.over = true;
        }
    }

    /// The bits not read yet.
    pub(crate) fn left(&self) -> usize {
        (self.b.len() * 8).saturating_sub(self.pos)
    }

    pub(crate) fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

/// A Huffman codebook as a table of the first `ROOT` bits, longer codes in second-level
/// tables: a leaf is `symbol << 5 | length`, a link `1 << 31 | offset << 5 | bits`.
struct Huff {
    t: Vec<u32>,
    root: u32,
}

const ROOT: u32 = 9;

impl Huff {
    #[inline(never)]
    fn new(book: &[u32]) -> Self {
        let max = book.iter().map(|e| e & 31).max().unwrap_or(1);
        let root = ROOT.min(max);
        let mut t = vec![0u32; 1 << root];
        for (sym, &e) in book.iter().enumerate() {
            let (code, len) = (e >> 5, e & 31);
            if len <= root {
                let shift = root - len;
                for j in 0..1 << shift {
                    t[((code << shift) | j) as usize] = (sym as u32) << 5 | len;
                }
            }
        }
        // the longer codes, by their first `root` bits
        for prefix in 0..1u32 << root {
            let long: Vec<(usize, u32, u32)> = book
                .iter()
                .enumerate()
                .filter(|(_, e)| *e & 31 > root && *e >> 5 >> ((*e & 31) - root) == prefix)
                .map(|(s, e)| (s, e >> 5, e & 31))
                .collect();
            let Some(sub) = long.iter().map(|&(_, _, l)| l - root).max() else {
                continue;
            };
            let off = t.len() as u32;
            t.resize(t.len() + (1 << sub), 0);
            t[prefix as usize] = 1 << 31 | off << 5 | sub;
            for (sym, code, len) in long {
                let rest = code & ((1 << (len - root)) - 1);
                let shift = sub - (len - root);
                for j in 0..1 << shift {
                    t[(off + ((rest << shift) | j)) as usize] = (sym as u32) << 5 | (len - root);
                }
            }
        }
        Self { t, root }
    }

    fn decode(&self, r: &mut Bits) -> usize {
        let e = self.t[r.peek(self.root) as usize];
        if e >> 31 == 0 {
            r.skip(e & 31);
            return (e >> 5) as usize;
        }
        r.skip(self.root);
        let sub = e & 31;
        let off = (e >> 5) & 0x03FF_FFFF;
        let e = self
            .t
            .get((off + r.peek(sub)) as usize)
            .copied()
            .unwrap_or(0);
        r.skip(e & 31);
        (e >> 5) as usize
    }
}

// window sequences other than ONLY_LONG (0)
const LONG_START: u8 = 1;
const EIGHT_SHORT: u8 = 2;
const LONG_STOP: u8 = 3;

const ZERO_HCB: u8 = 0;
const NOISE_HCB: u8 = 13;
const INTENSITY_HCB2: u8 = 14;
const INTENSITY_HCB: u8 = 15;

/// An individual channel stream's window information.
#[derive(Clone, Copy, Default)]
struct IcsInfo {
    seq: u8,
    shape: u8,
    max_sfb: usize,
    /// The windows in each group (short windows), 1 group of 1 window when long.
    groups: [u8; 8],
    num_groups: usize,
}

impl IcsInfo {
    fn short(&self) -> bool {
        self.seq == EIGHT_SHORT
    }
}

#[derive(Clone, Copy, Default)]
struct TnsFilter {
    /// Bands it reaches down from the top (`length`), its order, direction (downwards).
    length: u8,
    order: u8,
    down: bool,
    /// The LPC coefficients (`a[1..=order]`).
    lpc: [f32; 12],
}

/// One channel's stream, decoded to its spectrum.
struct Ics {
    info: IcsInfo,
    /// Each group's bands: the codebook, and the scale factor (or the intensity position,
    /// or the noise energy).
    cb: [[u8; 64]; 8],
    sf: [[i32; 64]; 8],
    /// TNS filters of each window (up to 3 of a long one, 1 of a short one).
    tns: [[TnsFilter; 3]; 8],
    tns_count: [u8; 8],
    /// The spectrum: 1024 lines, or eight windows of 128.
    coef: [f32; 1024],
}

impl Default for Ics {
    #[inline(never)]
    fn default() -> Self {
        Self {
            info: IcsInfo::default(),
            cb: [[0; 64]; 8],
            sf: [[0; 64]; 8],
            tns: [[TnsFilter::default(); 3]; 8],
            tns_count: [0; 8],
            coef: [0.0; 1024],
        }
    }
}

/// A channel's filter-bank state: the second half of the last block, its window shape.
struct Channel {
    overlap: [f32; 1024],
    shape: u8,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            overlap: [0.0; 1024],
            shape: 0,
        }
    }
}

/// A complex FFT of a power-of-two size (its twiddles e^{+2πi jk/n}).
pub(crate) struct Fft {
    n: usize,
    twiddle: Vec<(f32, f32)>,
    rev: Vec<u16>,
}

impl Fft {
    #[inline(never)]
    pub(crate) fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        Self {
            n,
            twiddle: (0..n / 2)
                .map(|k| {
                    let a = 2.0 * PI * k as f64 / n as f64;
                    (a.cos() as f32, a.sin() as f32)
                })
                .collect(),
            rev: (0..n)
                .map(|i| ((i as u32).reverse_bits() >> (32 - bits)) as u16)
                .collect(),
        }
    }

    pub(crate) fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        for (i, &j) in self.rev.iter().enumerate().take(n) {
            let j = j as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let (c, s) = self.twiddle[k * step];
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len *= 2;
        }
    }
}

/// The IMDCT of `n` outputs (n/2 coefficients), through an FFT of n/4:
/// x[i] = Σ X[k] cos(2π/n (i + n0)(k + 1/2)), n0 = (n/2 + 1)/2, times `scale`.
struct Imdct {
    n: usize,
    fft: Fft,
    /// The pre- and post-twiddle: cos and sin of 2π(k + 1/8)/n, times √scale, negated.
    tw: Vec<(f32, f32)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Imdct {
    #[inline(never)]
    fn new(n: usize, scale: f64) -> Self {
        let s = scale.sqrt();
        Self {
            n,
            fft: Fft::new(n / 4),
            tw: (0..n / 4)
                .map(|k| {
                    let a = 2.0 * PI * (k as f64 + 0.125) / n as f64;
                    ((-a.cos() * s) as f32, (-a.sin() * s) as f32)
                })
                .collect(),
            re: vec![0.0; n / 4],
            im: vec![0.0; n / 4],
        }
    }

    fn run(&mut self, input: &[f32], out: &mut [f32]) {
        let (n, n2, n4, n8) = (self.n, self.n / 2, self.n / 4, self.n / 8);
        for k in 0..n4 {
            let (a, b) = (input[n2 - 1 - 2 * k], input[2 * k]);
            let (c, s) = self.tw[k];
            self.re[k] = b * s - a * c;
            self.im[k] = -(a * s + b * c);
        }
        self.fft.run(&mut self.re, &mut self.im);
        // the middle half of the output, n/2 values from n/4
        let half = &mut out[n4..n4 + n2];
        for k in 0..n8 {
            let (p, q) = (n8 - k - 1, n8 + k);
            let (c, s) = self.tw[p];
            let r0 = self.im[p] * s - self.re[p] * c;
            let i1 = self.im[p] * c + self.re[p] * s;
            let (c, s) = self.tw[q];
            let r1 = self.im[q] * s - self.re[q] * c;
            let i0 = self.im[q] * c + self.re[q] * s;
            half[2 * p] = r0;
            half[2 * p + 1] = i0;
            half[2 * q] = r1;
            half[2 * q + 1] = i1;
        }
        for k in 0..n4 {
            out[k] = -out[n2 - k - 1];
            out[n - k - 1] = out[n2 + k];
        }
    }
}

/// The rising halves of the windows: sine and Kaiser-Bessel-derived (alpha 4 long, 6
/// short), of a long block (1024 values) and a short one (128).
struct Windows {
    long: [Vec<f32>; 2],
    short: [Vec<f32>; 2],
}

#[inline(never)]
fn sine(n: usize) -> Vec<f32> {
    (0..n / 2)
        .map(|i| (PI / n as f64 * (i as f64 + 0.5)).sin() as f32)
        .collect()
}

#[inline(never)]
fn kbd(n: usize, alpha: f64) -> Vec<f32> {
    let q = n / 4;
    let kaiser: Vec<f64> = (0..=n / 2)
        .map(|j| {
            let x = (j as f64 - q as f64) / q as f64;
            bessel_i0(PI * alpha * (1.0 - x * x).max(0.0).sqrt())
        })
        .collect();
    let total: f64 = kaiser.iter().sum();
    let mut acc = 0.0;
    (0..n / 2)
        .map(|i| {
            acc += kaiser[i];
            (acc / total).sqrt() as f32
        })
        .collect()
}

/// The decoder of a stream's raw data blocks.
pub struct Decoder {
    tools: Tools,
    bank: Bank,
    /// The channel pair's two streams, the first two single channels', kept until the
    /// block's end; two more for the elements read through.
    pair: [Box<Ics>; 2],
    mono: [Box<Ics>; 2],
    spare: [Box<Ics>; 2],
    /// Whether the output came from two channels (stereo) in the last block.
    pub stereo: bool,
    /// SBR: the QMF banks; the SBR of the channel pair and of the two single channels.
    qmf: Option<Box<Qmf>>,
    sbr: [Option<Box<Sbr>>; 3],
    /// Whether the output is SBR's (2048 frames at twice the rate): by the config, or by
    /// the first block decoded (SBR data in it: signalled implicitly).
    mode: Option<bool>,
    /// Each channel's core output, before SBR.
    core: Box<[[f32; 1024]; 2]>,
}

/// What reading the channel streams needs.
struct Tools {
    cfg: Config,
    books: Vec<Huff>,
    scalefactors: Huff,
    pow43: Vec<f32>,
    random: u32,
}

/// The filter bank: windows, transforms, each output channel's overlap.
struct Bank {
    windows: Windows,
    long: Imdct,
    short: Imdct,
    channels: [Channel; 2],
    block: Vec<f32>,
    tmp: Vec<f32>,
}

/// x^(4/3) for 0..8192: x times its cube root (Newton's method, in f64).
fn pow43() -> Vec<f32> {
    let mut root = 1.0f64;
    (0..8192u32)
        .map(|i| {
            let x = f64::from(i);
            if i < 2 {
                return x as f32;
            }
            for _ in 0..6 {
                root -= (root * root * root - x) / (3.0 * root * root);
            }
            (x * root) as f32
        })
        .collect()
}

/// The output scale: the standard's PCM is of 16 bits.
const SCALE: f64 = 1.0 / 32768.0;

impl Decoder {
    pub fn new(cfg: Config) -> Self {
        Self {
            tools: Tools {
                cfg,
                books: BOOKS.iter().map(|b| Huff::new(b)).collect(),
                scalefactors: Huff::new(&SCALEFACTORS),
                pow43: pow43(),
                random: 0x1F2E_3D4C,
            },
            bank: Bank {
                windows: Windows {
                    long: [sine(2048), kbd(2048, 4.0)],
                    short: [sine(256), kbd(256, 6.0)],
                },
                long: Imdct::new(2048, 2.0 / 2048.0 * SCALE),
                short: Imdct::new(256, 2.0 / 256.0 * SCALE),
                channels: [Channel::default(), Channel::default()],
                block: vec![0.0; 2048],
                tmp: vec![0.0; 256],
            },
            pair: [Box::default(), Box::default()],
            mono: [Box::default(), Box::default()],
            spare: [Box::default(), Box::default()],
            stereo: false,
            qmf: None,
            sbr: [None, None, None],
            mode: cfg.sbr.then_some(true),
            core: Box::new([[0.0; 1024]; 2]),
        }
    }

    /// Whether the output is SBR's: twice the core's rate, 2048 frames a block.
    pub fn sbr(&self) -> bool {
        self.mode == Some(true)
    }

    /// The tools of HE-AAC in use: 1 SBR, 2 parametric stereo (in the last block).
    pub fn tools(&self) -> u32 {
        u32::from(self.sbr()) | u32::from(self.sbr.iter().flatten().any(|s| s.parametric())) << 1
    }

    /// The frames of a block's output.
    pub fn frames(&self) -> usize {
        if self.sbr() { 2048 } else { 1024 }
    }

    /// The output's rate.
    pub fn rate(&self) -> u32 {
        self.tools.cfg.rate * if self.sbr() { 2 } else { 1 }
    }

    pub fn config(&self) -> Config {
        self.tools.cfg
    }

    /// Decodes a raw data block into `frames()` frames of interleaved stereo (`out`, 4096
    /// values: room for SBR's 2048 frames); returns the bytes it took. An error leaves
    /// silence there and the filter bank as it was (`None`).
    pub fn decode(&mut self, frame: &[u8], out: &mut [f32]) -> Option<usize> {
        self.block(frame, out).ok()
    }

    fn block(&mut self, frame: &[u8], out: &mut [f32]) -> Result<usize, ()> {
        let len = out.len().min(4096);
        out[..len].fill(0.0);
        let mut r = Bits::new(frame);
        let mut pair = false;
        // the element an SBR extension that follows is of: its SBR, and whether a pair
        let mut last: Option<(usize, bool)> = None;
        let mut sbr_seen = false;
        let mut pairs_seen = 0u8;
        // single channels kept: the first (mono), and a second (with it, a stereo pair)
        let mut singles = 0;
        loop {
            let id = r.read(3);
            if r.over {
                return Err(());
            }
            match id {
                // a single channel (or LFE): the first two kept, in case there is no pair
                0 | 3 => {
                    let tag = r.read(4) as u8;
                    let slot: usize = match self.tools.cfg.front {
                        _ if id != 0 || pair => 0,
                        Front::Singles(l, _) if tag == l => 1,
                        Front::Singles(_, rt) if tag == rt => 2,
                        Front::First if singles < 2 => singles + 1,
                        _ => 0,
                    };
                    let ics = match slot {
                        1 | 2 => &mut self.mono[slot - 1],
                        _ => &mut self.spare[0],
                    };
                    self.tools.ics_stream(&mut r, ics, None)?;
                    last = (slot > 0).then_some((slot, false));
                    if slot > 0 {
                        singles += 1;
                    }
                }
                1 => {
                    let tag = r.read(4) as u8;
                    let wanted = match self.tools.cfg.front {
                        Front::First | Front::Singles(..) => true,
                        Front::Pair(n) => pairs_seen == n,
                        Front::PairTag(t) => tag == t,
                    };
                    pairs_seen = pairs_seen.saturating_add(1);
                    if pair || !wanted {
                        // another pair: read through
                        let [a, b] = &mut self.spare;
                        self.tools.pair(&mut r, a, b)?;
                        last = None;
                    } else {
                        let [a, b] = &mut self.pair;
                        self.tools.pair(&mut r, a, b)?;
                        pair = true;
                        last = Some((0, true));
                    }
                }
                // a coupling channel: not decoded; past the channels played, the rest
                // of the block is let go
                2 if pair || singles > 0 => break,
                2 => return Err(()),
                // data stream
                4 => {
                    r.skip(4);
                    let align = r.bit();
                    let mut count = r.read(8);
                    if count == 255 {
                        count += r.read(8);
                    }
                    if align {
                        r.align();
                    }
                    r.skip(8 * count);
                }
                5 => self.tools.cfg.front = program_config(&mut r),
                // fill, or an extension: SBR of the element before it
                6 => {
                    let mut count = r.read(4) as usize;
                    if count == 15 {
                        count += r.read(8) as usize;
                        count -= 1;
                    }
                    let end = r.pos + 8 * count;
                    let kind = r.peek(4);
                    if let Some((e, two)) = last.filter(|_| count > 0 && self.mode != Some(false))
                        && (kind == 13 || kind == 14)
                    {
                        r.skip(4);
                        sbr_seen = true;
                        let rate = self.tools.cfg.rate;
                        let s = self.sbr[e].get_or_insert_with(|| Box::new(Sbr::new(rate)));
                        s.read(&mut r, end, two, kind == 14);
                    }
                    r.seek(end);
                }
                _ => break,
            }
            if r.over {
                return Err(());
            }
        }
        if self.mode.is_none() {
            self.mode = Some(sbr_seen);
        }
        let sbr = self.sbr();
        let rate = self.tools.cfg.rate_index;
        let core = &mut self.core;
        let two = if pair { Some(&self.pair) } else { None };
        // each channel played: its element's SBR and its channel there
        let mut played: [Option<(usize, usize)>; 2] = [None, None];
        if let Some(two) = two.or((singles == 2).then_some(&self.mono)) {
            for (c, ics) in two.iter().enumerate() {
                self.bank.synth(c, ics, rate, &mut core[c]);
                played[c] = Some(if pair { (0, c) } else { (1 + c, 0) });
            }
            self.stereo = true;
        } else if singles == 1 {
            self.bank.synth(0, &self.mono[0], rate, &mut core[0]);
            played[0] = Some((1, 0));
            self.stereo = false;
        }
        for (c, p) in played.iter().enumerate() {
            let Some((e, ch)) = *p else { continue };
            let side = self.stereo.then_some(c);
            if sbr {
                let qmf = self.qmf.get_or_insert_with(|| Box::new(Qmf::new()));
                let core_rate = self.tools.cfg.rate;
                let s = self.sbr[e].get_or_insert_with(|| Box::new(Sbr::new(core_rate)));
                s.process(ch, qmf, &core[c], out, side);
                self.stereo |= s.parametric();
            } else {
                for (i, &v) in core[c].iter().enumerate() {
                    match side {
                        Some(s) => out[2 * i + s] = v,
                        None => {
                            out[2 * i] = v;
                            out[2 * i + 1] = v;
                        }
                    }
                }
            }
        }
        for s in self.sbr.iter_mut().flatten() {
            s.end_frame();
        }
        r.align();
        Ok(r.pos / 8)
    }
}

impl Tools {
    /// A channel pair element: the two streams, mid/side and intensity stereo.
    #[inline(never)]
    fn pair(&mut self, r: &mut Bits, a: &mut Ics, b: &mut Ics) -> Result<(), ()> {
        let common = r.bit();
        let mut ms = [[false; 64]; 8];
        let mut ms_present = 0;
        let mut info = None;
        if common {
            let i = self.ics_info(r)?;
            ms_present = r.read(2);
            if ms_present == 1 {
                for g in ms.iter_mut().take(i.num_groups) {
                    for m in g.iter_mut().take(i.max_sfb) {
                        *m = r.bit();
                    }
                }
            } else if ms_present == 3 {
                return Err(());
            }
            info = Some(i);
        }
        self.ics_stream(r, a, info)?;
        self.ics_stream(r, b, info)?;
        if !common {
            return Ok(());
        }
        let info = a.info;
        let (long, short) = bands(self.cfg.rate_index);
        let swb = if info.short() { short } else { long };
        let mut w0 = 0;
        for g in 0..info.num_groups {
            let len = info.groups[g] as usize;
            for sfb in 0..info.max_sfb {
                let lo = if sfb == 0 { 0 } else { swb[sfb - 1] as usize };
                let hi = swb[sfb] as usize;
                let used = ms_present == 2 || ms[g][sfb];
                let (ca, cb) = (a.cb[g][sfb], b.cb[g][sfb]);
                let is = cb == INTENSITY_HCB || cb == INTENSITY_HCB2;
                for w in w0..w0 + len {
                    let (x, y) = (&mut a.coef[w * 128..], &mut b.coef[w * 128..]);
                    if is {
                        let mut sign = if cb == INTENSITY_HCB { 1.0 } else { -1.0 };
                        if used {
                            sign = -sign;
                        }
                        let scale = sign * pow2(-b.sf[g][sfb], 0);
                        for k in lo..hi {
                            y[k] = x[k] * scale;
                        }
                    } else if used && ca != NOISE_HCB && cb != NOISE_HCB {
                        for k in lo..hi {
                            let (m, s) = (x[k], y[k]);
                            x[k] = m + s;
                            y[k] = m - s;
                        }
                    }
                }
            }
            w0 += len;
        }
        Ok(())
    }

    #[inline(never)]
    fn ics_info(&self, r: &mut Bits) -> Result<IcsInfo, ()> {
        r.skip(1);
        let seq = r.read(2) as u8;
        let shape = r.read(1) as u8;
        let mut i = IcsInfo {
            seq,
            shape,
            ..IcsInfo::default()
        };
        let (long, short) = bands(self.cfg.rate_index);
        if seq == EIGHT_SHORT {
            i.max_sfb = r.read(4) as usize;
            let grouping = r.read(7);
            i.groups[0] = 1;
            i.num_groups = 1;
            for w in 0..7 {
                if grouping >> (6 - w) & 1 == 1 {
                    i.groups[i.num_groups - 1] += 1;
                } else {
                    i.groups[i.num_groups] = 1;
                    i.num_groups += 1;
                }
            }
            if i.max_sfb > short.len() {
                return Err(());
            }
        } else {
            i.max_sfb = r.read(6) as usize;
            i.groups[0] = 1;
            i.num_groups = 1;
            // prediction: not in LC
            if r.bit() || i.max_sfb > long.len() {
                return Err(());
            }
        }
        Ok(i)
    }

    /// An individual channel stream, decoded to its spectrum (`ics.coef`).
    #[inline(never)]
    fn ics_stream(
        &mut self,
        r: &mut Bits,
        ics: &mut Ics,
        common: Option<IcsInfo>,
    ) -> Result<(), ()> {
        let global = r.read(8) as i32;
        ics.info = match common {
            Some(i) => i,
            None => self.ics_info(r)?,
        };
        let info = ics.info;
        let (long, short) = bands(self.cfg.rate_index);
        let swb = if info.short() { short } else { long };
        // sections
        let (bits, esc) = if info.short() { (3, 7) } else { (5, 31) };
        for cbs in ics.cb.iter_mut().take(info.num_groups) {
            let mut k = 0;
            while k < info.max_sfb {
                let cb = r.read(4) as u8;
                if cb == 12 {
                    return Err(());
                }
                let mut len = 0;
                loop {
                    let incr = r.read(bits);
                    len += incr as usize;
                    if incr != esc || r.over {
                        break;
                    }
                }
                if len == 0 || k + len > info.max_sfb || r.over {
                    return Err(());
                }
                cbs[k..k + len].fill(cb);
                k += len;
            }
        }
        // scale factors
        let (mut sf, mut is, mut noise) = (global, 0i32, global - 90);
        let mut first_noise = true;
        for g in 0..info.num_groups {
            for b in 0..info.max_sfb {
                ics.sf[g][b] = match ics.cb[g][b] {
                    ZERO_HCB => 0,
                    INTENSITY_HCB | INTENSITY_HCB2 => {
                        is += self.scalefactors.decode(r) as i32 - 60;
                        is
                    }
                    NOISE_HCB => {
                        if first_noise {
                            first_noise = false;
                            noise += r.read(9) as i32 - 256;
                        } else {
                            noise += self.scalefactors.decode(r) as i32 - 60;
                        }
                        noise
                    }
                    _ => {
                        sf += self.scalefactors.decode(r) as i32 - 60;
                        if !(0..=255).contains(&sf) {
                            return Err(());
                        }
                        sf
                    }
                };
            }
        }
        // pulses
        let mut pulses = [(0usize, 0i32); 4];
        let mut pulse_count = 0;
        if r.bit() {
            if info.short() {
                return Err(());
            }
            pulse_count = r.read(2) as usize + 1;
            let start = r.read(6) as usize;
            if start >= long.len() {
                return Err(());
            }
            let mut k = if start == 0 {
                0
            } else {
                long[start - 1] as usize
            };
            for p in pulses.iter_mut().take(pulse_count) {
                k += r.read(5) as usize;
                *p = (k, r.read(4) as i32);
            }
            if k >= 1024 {
                return Err(());
            }
        }
        // temporal noise shaping
        ics.tns_count = [0; 8];
        if r.bit() {
            self.tns(r, ics)?;
        }
        // gain control: not in LC
        if r.bit() {
            return Err(());
        }
        // the spectrum: quantized values, then pulses, then the scale
        let mut q = [0i32; 1024];
        let mut w0 = 0;
        for g in 0..info.num_groups {
            let len = info.groups[g] as usize;
            for b in 0..info.max_sfb {
                let cb = ics.cb[g][b];
                if cb == ZERO_HCB || cb >= NOISE_HCB {
                    continue;
                }
                let lo = if b == 0 { 0 } else { swb[b - 1] as usize };
                let hi = swb[b] as usize;
                for w in w0..w0 + len {
                    self.spectral(r, cb, &mut q[w * 128 + lo..w * 128 + hi])?;
                }
            }
            w0 += len;
        }
        for &(k, amp) in &pulses[..pulse_count] {
            q[k] += if q[k] > 0 { amp } else { -amp };
        }
        ics.coef.fill(0.0);
        let mut w0 = 0;
        for g in 0..info.num_groups {
            let len = info.groups[g] as usize;
            for b in 0..info.max_sfb {
                let lo = if b == 0 { 0 } else { swb[b - 1] as usize };
                let hi = swb[b] as usize;
                let cb = ics.cb[g][b];
                for w in w0..w0 + len {
                    let o = w * 128;
                    match cb {
                        ZERO_HCB | INTENSITY_HCB | INTENSITY_HCB2 => {}
                        NOISE_HCB => {
                            let band = &mut ics.coef[o + lo..o + hi];
                            let mut energy = 0.0;
                            for v in band.iter_mut() {
                                self.random = self
                                    .random
                                    .wrapping_mul(1_664_525)
                                    .wrapping_add(1_013_904_223);
                                *v = self.random as i32 as f32;
                                energy += *v * *v;
                            }
                            let scale = pow2(ics.sf[g][b], 0) / energy.max(1e-30).sqrt();
                            band.iter_mut().for_each(|v| *v *= scale);
                        }
                        _ => {
                            let scale = pow2(ics.sf[g][b], 100);
                            for k in o + lo..o + hi {
                                let v = q[k];
                                let m = self
                                    .pow43
                                    .get(v.unsigned_abs() as usize)
                                    .copied()
                                    .ok_or(())?;
                                ics.coef[k] = if v < 0 { -m } else { m } * scale;
                            }
                        }
                    }
                }
            }
            w0 += len;
        }
        if r.over { Err(()) } else { Ok(()) }
    }

    /// One band of one window's quantized values, in codebook `cb` (1..=11).
    #[inline(never)]
    fn spectral(&self, r: &mut Bits, cb: u8, out: &mut [i32]) -> Result<(), ()> {
        let book = &self.books[cb as usize - 1];
        let unsigned = !matches!(cb, 1 | 2 | 5 | 6);
        if cb <= 4 {
            for quad in out.as_chunks_mut::<4>().0 {
                let i = book.decode(r) as i32;
                let off = if unsigned { 0 } else { 1 };
                quad[0] = i / 27 - off;
                quad[1] = i / 9 % 3 - off;
                quad[2] = i / 3 % 3 - off;
                quad[3] = i % 3 - off;
                if unsigned {
                    for v in quad.iter_mut() {
                        if *v != 0 && r.bit() {
                            *v = -*v;
                        }
                    }
                }
            }
        } else {
            let (m, off) = match cb {
                5 | 6 => (9, 4),
                7 | 8 => (8, 0),
                9 | 10 => (13, 0),
                _ => (17, 0),
            };
            for pair in out.as_chunks_mut::<2>().0 {
                let i = book.decode(r) as i32;
                pair[0] = i / m - off;
                pair[1] = i % m - off;
                if unsigned {
                    for v in pair.iter_mut() {
                        if *v != 0 && r.bit() {
                            *v = -*v;
                        }
                    }
                }
                if cb == 11 {
                    for v in pair.iter_mut() {
                        if v.abs() == 16 {
                            let mut n = 0;
                            while r.bit() {
                                n += 1;
                                if n > 8 {
                                    return Err(());
                                }
                            }
                            let e = (1 << (n + 4)) + r.read(n + 4) as i32;
                            *v = if *v < 0 { -e } else { e };
                        }
                    }
                }
            }
        }
        if r.over { Err(()) } else { Ok(()) }
    }

    #[inline(never)]
    fn tns(&self, r: &mut Bits, ics: &mut Ics) -> Result<(), ()> {
        let short = ics.info.short();
        let (windows, nbits, lbits, obits, max_order) = if short {
            (8, 1, 4, 3, 7)
        } else {
            (1, 2, 6, 5, 12)
        };
        for w in 0..windows {
            let n = r.read(nbits) as usize;
            ics.tns_count[w] = n as u8;
            if n == 0 {
                continue;
            }
            let res = r.read(1) + 3;
            for filt in ics.tns[w].iter_mut().take(n) {
                filt.length = r.read(lbits) as u8;
                filt.order = r.read(obits) as u8;
                if filt.order as usize > max_order {
                    return Err(());
                }
                if filt.order == 0 {
                    continue;
                }
                filt.down = r.bit();
                let bits = res - r.read(1);
                let iq = ((1 << (res - 1)) as f64 - 0.5) / (PI / 2.0);
                let iqm = ((1 << (res - 1)) as f64 + 0.5) / (PI / 2.0);
                let mut parcor = [0f64; 12];
                for p in parcor.iter_mut().take(filt.order as usize) {
                    let c = r.read(bits) as i32;
                    // sign-extended from `bits`
                    let c = (c << (32 - bits)) >> (32 - bits);
                    *p = if c >= 0 {
                        (c as f64 / iq).sin()
                    } else {
                        (c as f64 / iqm).sin()
                    };
                }
                // reflection coefficients to LPC
                let order = filt.order as usize;
                let mut a = [0f64; 13];
                a[0] = 1.0;
                for m in 1..=order {
                    let mut b = a;
                    for i in 1..m {
                        b[i] = a[i] + parcor[m - 1] * a[m - i];
                    }
                    a[1..m].copy_from_slice(&b[1..m]);
                    a[m] = parcor[m - 1];
                }
                for i in 0..order {
                    filt.lpc[i] = a[i + 1] as f32;
                }
            }
        }
        Ok(())
    }
}

impl Bank {
    /// TNS (if any), the filter bank and the overlap of channel `c`, into `out` (1024).
    #[inline(never)]
    fn synth(&mut self, c: usize, ics: &Ics, rate: usize, out: &mut [f32]) {
        let info = ics.info;
        let mut coef = ics.coef;
        let (long, short) = bands(rate);
        let (tl, ts) = TNS_MAX_BANDS[rate];
        let (swb, max_bands, windows) = if info.short() {
            (short, ts, 8)
        } else {
            (long, tl, 1)
        };
        let reach = (max_bands as usize).min(info.max_sfb);
        let offset = |b: usize| if b == 0 { 0 } else { swb[b - 1] as usize };
        for w in 0..windows {
            let mut top = swb.len();
            for &filt in ics.tns[w].iter().take(ics.tns_count[w] as usize) {
                let bottom = top.saturating_sub(filt.length as usize);
                let (start, end) = (offset(bottom.min(reach)), offset(top.min(reach)));
                top = bottom;
                let order = filt.order as usize;
                if order == 0 || end <= start {
                    continue;
                }
                let spec = &mut coef[w * 128..];
                let mut state = [0f32; 12];
                let size = end - start;
                for m in 0..size {
                    let k = if filt.down { end - 1 - m } else { start + m };
                    let mut y = spec[k];
                    for j in 0..order {
                        y -= state[j] * filt.lpc[j];
                    }
                    state.copy_within(0..order - 1, 1);
                    state[0] = y;
                    spec[k] = y;
                }
            }
        }
        let ch = &mut self.channels[c];
        let prev = ch.shape as usize;
        let cur = info.shape as usize;
        let block = &mut self.block;
        let w = &self.windows;
        if info.short() {
            block.fill(0.0);
            for k in 0..8 {
                self.short.run(&coef[k * 128..k * 128 + 128], &mut self.tmp);
                let rise = &w.short[if k == 0 { prev } else { cur }];
                let fall = &w.short[cur];
                let at = 448 + 128 * k;
                for i in 0..128 {
                    block[at + i] += self.tmp[i] * rise[i];
                    block[at + 128 + i] += self.tmp[128 + i] * fall[127 - i];
                }
            }
        } else {
            self.long.run(&coef, block);
            let fall_long = &w.long[cur];
            match info.seq {
                LONG_STOP => {
                    block[..448].fill(0.0);
                    let rise = &w.short[prev];
                    for i in 0..128 {
                        block[448 + i] *= rise[i];
                    }
                }
                _ => {
                    let rise = &w.long[prev];
                    for i in 0..1024 {
                        block[i] *= rise[i];
                    }
                }
            }
            if info.seq == LONG_START {
                let fall = &w.short[cur];
                for i in 0..128 {
                    block[1472 + i] *= fall[127 - i];
                }
                block[1600..].fill(0.0);
            } else {
                for i in 0..1024 {
                    block[1024 + i] *= fall_long[1023 - i];
                }
            }
        }
        for i in 0..1024 {
            out[i] = block[i] + ch.overlap[i];
        }
        ch.overlap.copy_from_slice(&block[1024..]);
        ch.shape = info.shape;
    }
}

/// 2^((sf - offset) / 4).
fn pow2(sf: i32, offset: i32) -> f32 {
    const Q: [f32; 4] = [1.0, 1.189_207_1, std::f32::consts::SQRT_2, 1.681_792_8];
    let e = sf - offset;
    let int = e.div_euclid(4).clamp(-126, 127);
    Q[e.rem_euclid(4) as usize] * f32::from_bits(((127 + int) as u32) << 23)
}

/// A program config element: read through (the elements are taken as they come).
/// A program config element: which elements are the front left and right.
fn program_config(r: &mut Bits) -> Front {
    r.skip(4 + 2 + 4);
    let front = r.read(4);
    let side = r.read(4);
    let back = r.read(4);
    let lfe = r.read(2);
    let data = r.read(3);
    let cc = r.read(4);
    // mono and stereo mixdown (an element each), matrix mixdown (2 bits and a flag)
    for bits in [4, 4, 3] {
        if r.bit() {
            r.skip(bits);
        }
    }
    let mut singles = Vec::new();
    let mut pair = None;
    for _ in 0..front {
        let cpe = r.bit();
        let tag = r.read(4) as u8;
        if cpe {
            pair = Some(tag);
        } else {
            singles.push(tag);
        }
    }
    r.skip(5 * (side + back) + 4 * (lfe + data) + 5 * cc);
    r.align();
    let comment = r.read(8);
    r.skip(8 * comment);
    // an odd count: the first is the centre
    let lr = &singles[singles.len() % 2..];
    match pair {
        Some(tag) => Front::PairTag(tag),
        None if lr.len() >= 2 => Front::Singles(lr[0], lr[1]),
        None => Front::First,
    }
}

/// An ADTS header at the start of `b`: the frame's length (header included), the
/// header's length, the raw data blocks in the frame, and the stream's configuration.
pub fn adts(b: &[u8]) -> Option<(usize, usize, usize, Config)> {
    if b.len() < 7 || b[0] != 0xFF || b[1] & 0xF6 != 0xF0 {
        return None;
    }
    let mut r = Bits::new(&b[..7]);
    r.skip(15);
    let crc = !r.bit();
    let object = r.read(2) as u8 + 1;
    let rate_index = r.read(4) as usize;
    r.skip(1);
    let channels = r.read(3) as u8;
    r.skip(4);
    let len = r.read(13) as usize;
    r.skip(11);
    let blocks = r.read(2) as usize + 1;
    let head = if crc { 9 } else { 7 };
    if object != 2 || rate_index >= RATES.len() || len <= head {
        return None;
    }
    Some((
        len,
        head,
        blocks,
        Config {
            object,
            rate_index,
            rate: RATES[rate_index],
            channels,
            sbr: false,
            front: if channels == 7 {
                Front::Pair(1)
            } else {
                Front::First
            },
        },
    ))
}

/// The frames decoded before a seek's with SBR: its header comes about once a second,
/// and the envelopes are coded against the last frame's.
const PREROLL: usize = 48;

/// The bytes skipped while waiting rather than asked for anew (`want`).
const GAP: u64 = 64 * 1024;

/// The largest `moov` box read (a long file's sample table is a few MB).
const MAX_MOOV: u64 = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Container {
    #[default]
    Unknown,
    Adts,
    Mp4,
}

/// An AAC file as it downloads: ADTS (`.aac`) or MP4 (`.m4a`), bytes pushed as they come,
/// PCM read out. An MP4 file says where it needs bytes from (`want`): its `moov` box
/// after the samples, then the first sample (or a seek's), and the page answers with
/// those bytes (`jump`). An ADTS file has no index: a seek is the bytes from about there.
#[derive(Default)]
pub struct AacPush {
    buf: Vec<u8>,
    /// Where the bytes not read yet start in `buf`, and the file offset of `buf[0]`.
    pos: usize,
    base: u64,
    finished: bool,
    container: Container,
    dec: Option<Box<Decoder>>,
    /// MP4: the track, the next top-level box, the next sample to decode and the offset
    /// the stream needs bytes from (answered by `jump`).
    track: Option<mp4::Track>,
    scan: u64,
    next: usize,
    want: Option<u64>,
    /// The frame to start at, the frames still to drop, and where the stream landed.
    target: u64,
    skip: u64,
    landed: Option<u64>,
    /// MP4: the frames of the output (after the edit), and the output frame of the next
    /// decoded frame's first one (it can be before 0: the encoder's delay).
    total: Option<u64>,
    at: i64,
    /// Where the audio starts in the file (the ADTS frames, or the first sample).
    audio_start: Option<u64>,
    /// ADTS: the first frame decoded is to be placed (a seek's target is in frames of
    /// the output, known by then).
    place: bool,
    /// ADTS after a seek: the bytes' offset in the file is known (`jump` before them);
    /// with SBR the frames before the one landed on were asked for, and are decoded up
    /// to its offset and dropped.
    located: bool,
    prerolled: bool,
    preroll: Option<u64>,
    /// MP4 of LC at a low rate: the track, waiting for its first sample to tell whether
    /// it carries SBR (signalled implicitly).
    probe: Option<(mp4::Track, Config)>,
    /// Decoded, interleaved stereo, read up to `taken`.
    pcm: Vec<f32>,
    taken: usize,
    frame: Vec<f32>,
    /// Bytes of frames decoded and frames decoded (the average bitrate); frames that
    /// could not be decoded.
    bytes: u64,
    frames: u64,
    /// ADTS: bytes and frames of the first frames' headers at the start (the bitrate
    /// before much is decoded: a page estimates the length by it).
    ahead: (u64, u64),
    pub errors: u64,
    done: bool,
    ended: bool,
}

impl AacPush {
    pub fn new() -> Self {
        Self::starting_at(0)
    }

    /// After a seek: frame `target` first. MP4 finds it in its sample table (it asks for
    /// the bytes, `want`); ADTS takes the bytes it is given to start there.
    pub fn starting_at(target: u64) -> Self {
        Self {
            target,
            frame: vec![0.0; 4096],
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The bytes pushed from now on start at file offset `offset` (the answer to `want`).
    pub fn jump(&mut self, offset: u64) {
        self.located = true;
        self.buf.clear();
        self.pos = 0;
        self.base = offset;
        self.want = None;
        self.finished = false;
    }

    /// The whole file (or what is left from the last jump) is in.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// The file offset the stream needs bytes from next, other than the ones that follow.
    pub fn want(&self) -> Option<u64> {
        self.want
    }

    pub fn config(&self) -> Option<Config> {
        self.dec.as_ref().map(|d| d.config())
    }

    /// The tools of HE-AAC found: 1 SBR, 2 parametric stereo (0 until decoded).
    pub fn tools(&self) -> u32 {
        self.dec.as_ref().map_or(0, |d| d.tools())
    }

    /// The output's rate (with SBR twice the core's); 0 until known.
    pub fn rate(&self) -> u32 {
        self.dec.as_ref().map_or(0, |d| d.rate())
    }

    /// The frames of the whole file (MP4); 0 if unknown (ADTS).
    pub fn samples(&self) -> u64 {
        self.total.unwrap_or(0)
    }

    pub fn audio_start(&self) -> Option<u64> {
        self.audio_start
    }

    pub fn first_sample(&self) -> Option<u64> {
        self.landed
    }

    /// The bitrate of what was decoded (ADTS, at the start: of the frames ahead), kbit/s.
    pub fn bitrate(&self) -> u32 {
        let rate = u64::from(self.config().map_or(0, |c| c.rate));
        let (bytes, frames) = if self.frames < self.ahead.1 {
            self.ahead
        } else {
            (self.bytes, self.frames)
        };
        if frames == 0 || rate == 0 {
            return 0;
        }
        u32::try_from(bytes * 8 * rate / (frames * 1024) / 1000).unwrap_or(0)
    }

    pub fn pending_bytes(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// The file offset just past the bytes pushed.
    fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    /// The bytes at file offset `at`, `len` of them, if pushed.
    fn bytes_at(&self, at: u64, len: u64) -> Option<&[u8]> {
        let from = usize::try_from(at.checked_sub(self.base)?).ok()?;
        let to = from.checked_add(usize::try_from(len).ok()?)?;
        self.buf.get(from..to)
    }

    /// Decodes one frame into `pcm` (the frames of the output kept); false: nothing
    /// to decode now (waiting for bytes, asking for others, or the end).
    fn step(&mut self) -> bool {
        if self.done || self.want.is_some() {
            return false;
        }
        if self.container == Container::Unknown {
            let Some(head) = self.buf.get(self.pos..self.pos + 8) else {
                if self.finished {
                    self.done = true;
                }
                return false;
            };
            self.container = if &head[4..8] == b"ftyp" && self.base == 0 {
                Container::Mp4
            } else {
                Container::Adts
            };
        }
        match self.container {
            Container::Mp4 => self.mp4(),
            _ => self.adts(),
        }
    }

    /// The decoded frame (`self.frame`) as output frames `self.at..`, from its frame
    /// `from`; the frames to skip (a seek's) dropped, the edit applied.
    fn keep(&mut self, mut from: usize) {
        let n = self.dec.as_ref().map_or(1024, |d| d.frames());
        let mut to = n;
        if let Some(total) = self.total {
            let left = total as i64 - self.at;
            to = to.min(left.clamp(0, n as i64) as usize);
        }
        if self.at < 0 {
            from = from.max((-self.at).min(n as i64) as usize);
        }
        let skip = (self.skip.min(n as u64) as usize).min(to.saturating_sub(from));
        if self.at + from as i64 >= 0 {
            self.skip -= skip as u64;
            from += skip;
        }
        if from < to {
            if self.landed.is_none() {
                self.landed = Some((self.at + from as i64).max(0) as u64);
            }
            self.pcm.extend_from_slice(&self.frame[2 * from..2 * to]);
        }
        self.at += n as i64;
        if self.total.is_some_and(|t| self.at >= t as i64) {
            self.done = true;
        }
    }

    fn adts(&mut self) -> bool {
        // an ID3v2 tag before the frames
        if self.base == 0 && self.pos == 0 && self.buf.starts_with(b"ID3") {
            let Some(h) = self.buf.get(..10) else {
                return self.wait();
            };
            let size = h[6..10]
                .iter()
                .fold(0usize, |s, &b| s << 7 | usize::from(b & 0x7F));
            let len = 10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 };
            if self.buf.len() < len {
                return self.wait();
            }
            self.pos = len;
        }
        loop {
            let rest = &self.buf[self.pos..];
            if rest.len() < 9 {
                return self.wait();
            }
            match adts(rest) {
                Some((len, head, blocks, cfg)) => {
                    if rest.len() < len {
                        return self.wait();
                    }
                    // a header found by searching: the next one must follow it
                    if self.frames == 0 && self.errors == 0 && self.audio_start.is_none() {
                        match rest.get(len..len + 2) {
                            Some(n) if n[0] == 0xFF && n[1] & 0xF6 == 0xF0 => {}
                            Some(_) => {
                                self.pos += 1;
                                continue;
                            }
                            None if !self.finished => return self.wait(),
                            None => {}
                        }
                        self.audio_start = Some(self.base + self.pos as u64);
                        let mut p = 0;
                        while self.ahead.1 < 64 {
                            match rest.get(p..).and_then(adts) {
                                Some((n, ..)) => {
                                    self.ahead.0 += n as u64;
                                    self.ahead.1 += 1;
                                    p += n;
                                }
                                None => break,
                            }
                        }
                        self.place = true;
                    }
                    if self.dec.as_ref().is_none_or(|d| d.config() != cfg) {
                        self.dec = Some(Box::new(Decoder::new(cfg)));
                    }
                    let frame = self.buf[self.pos + head..self.pos + len].to_vec();
                    let frame_at = self.base + self.pos as u64;
                    self.pos += len;
                    let mut at = 0;
                    for _ in 0..blocks {
                        let Some(dec) = self.dec.as_mut() else { break };
                        match dec.decode(&frame[at..], &mut self.frame) {
                            Some(n) => at += n,
                            None => {
                                self.errors += 1;
                                at = frame.len();
                            }
                        }
                        let (sbr, n) = (dec.sbr(), dec.frames() as u64);
                        if self.place {
                            if let Some(until) = self.preroll {
                                // the frames before the one landed on: decoded, dropped
                                if frame_at < until {
                                    self.frames += 1;
                                    continue;
                                }
                                self.preroll = None;
                            } else if sbr && self.target > 0 && self.located && !self.prerolled {
                                // SBR: its header and the envelopes come from frames before;
                                // the bytes of about PREROLL frames before are asked for
                                self.prerolled = true;
                                let per = self.ahead.0 / self.ahead.1.max(1);
                                let from = frame_at.saturating_sub(PREROLL as u64 * per);
                                if from < frame_at {
                                    self.preroll = Some(frame_at);
                                    self.want = Some(from);
                                    self.dec = None;
                                    self.audio_start = None;
                                    (self.frames, self.errors, self.bytes) = (0, 0, 0);
                                    return false;
                                }
                            }
                            // after a seek, the first frame lacks its overlap: dropped
                            self.place = false;
                            (self.at, self.skip) = if self.target >= n {
                                (self.target as i64 - n as i64, n)
                            } else {
                                (0, 0)
                            };
                        }
                        self.frames += 1;
                        self.keep(0);
                    }
                    self.bytes += len as u64;
                    return true;
                }
                None => self.pos += 1,
            }
        }
    }

    /// Nothing to do until more bytes come (or the end, if they won't).
    fn wait(&mut self) -> bool {
        if self.finished {
            self.done = true;
        }
        false
    }

    fn mp4(&mut self) -> bool {
        if let Some((t, cfg)) = self.probe.take() {
            return self.sniff(t, cfg);
        }
        if self.track.is_none() {
            return self.boxes();
        }
        let Some(track) = &self.track else {
            return false;
        };
        let Some((offset, size)) = track.sample(self.next) else {
            self.done = true;
            return false;
        };
        if offset < self.base || offset > self.end() + GAP {
            self.want = Some(offset);
            return false;
        }
        let Some(bytes) = self.bytes_at(offset, u64::from(size)) else {
            // waiting: let go of what is before it
            let keep = usize::try_from(offset.min(self.end()) - self.base).unwrap_or(0);
            self.pos = keep;
            return self.wait();
        };
        let bytes = bytes.to_vec();
        self.pos = usize::try_from(offset + u64::from(size) - self.base).unwrap_or(0);
        if self.audio_start.is_none() {
            self.audio_start = track.sample(0).map(|s| s.0);
        }
        let Some(dec) = self.dec.as_mut() else {
            return false;
        };
        if dec.decode(&bytes, &mut self.frame).is_none() {
            self.errors += 1;
        }
        self.next += 1;
        self.frames += 1;
        self.bytes += u64::from(size);
        self.keep(0);
        true
    }

    /// Decodes the first sample to see whether it carries SBR, then starts the track.
    fn sniff(&mut self, t: mp4::Track, mut cfg: Config) -> bool {
        if let Some((offset, size)) = t.sample(0) {
            if offset < self.base || offset > self.end() + GAP {
                self.want = Some(offset);
                self.probe = Some((t, cfg));
                return false;
            }
            let Some(bytes) = self.bytes_at(offset, u64::from(size)) else {
                if !self.finished {
                    self.probe = Some((t, cfg));
                }
                return self.wait();
            };
            let mut dec = Decoder::new(cfg);
            let mut out = vec![0f32; 4096];
            if dec.decode(bytes, &mut out).is_some() {
                cfg.sbr = dec.sbr();
            }
        }
        self.start(t, cfg);
        true
    }

    /// Reads the top-level boxes up to `moov`; asks for the bytes it needs.
    fn boxes(&mut self) -> bool {
        loop {
            if self.scan < self.base || self.scan > self.end() + GAP {
                self.want = Some(self.scan);
                return false;
            }
            let Some(h) = self.bytes_at(self.scan, 16.min(self.end().saturating_sub(self.scan)))
            else {
                return self.wait();
            };
            let Some((kind, _, len)) = mp4::header(h) else {
                if h.len() >= 16 || self.finished {
                    self.done = true;
                }
                return false;
            };
            if &kind == b"moov" {
                let Some(len) = len.filter(|&l| l <= MAX_MOOV) else {
                    self.done = true;
                    return false;
                };
                let Some(moov) = self.bytes_at(self.scan, len) else {
                    return self.wait();
                };
                let head = mp4::header(moov).map_or(8, |h| h.1);
                let track = mp4::track(&moov[head..]);
                let Some(cfg) = track.as_ref().and_then(|t| Config::parse(&t.config)) else {
                    self.done = true;
                    return false;
                };
                let Some(t) = track.filter(|t| t.timescale > 0 && t.movie_timescale > 0) else {
                    self.done = true;
                    return false;
                };
                // LC at up to 24 kHz may carry SBR without saying so: its first frame tells
                if cfg.object == 2 && !cfg.sbr && cfg.rate <= 24000 {
                    self.probe = Some((t, cfg));
                } else {
                    self.start(t, cfg);
                }
                return true;
            }
            let Some(len) = len else {
                // the last box: no `moov` after it
                self.done = true;
                return false;
            };
            self.scan += len;
            self.pos = usize::try_from(self.scan.min(self.end()) - self.base).unwrap_or(0);
        }
    }

    /// The track is known: where the output starts and ends, the first sample to decode.
    fn start(&mut self, t: mp4::Track, cfg: Config) {
        let rate = u64::from(cfg.rate) * if cfg.sbr { 2 } else { 1 };
        let ts = u64::from(t.timescale);
        let (delay, length) = match t.edit {
            Some((time, d)) if d > 0 => (time, d * ts / u64::from(t.movie_timescale)),
            Some((time, _)) => (time, t.duration().saturating_sub(time)),
            None => (0, t.duration()),
        };
        self.total = Some(length * rate / ts);
        // the target in media time, the sample holding it, one more before (the overlap)
        let target = self.target.min(self.total.unwrap_or(0));
        let media = delay + target * ts / rate;
        let (n, _) = t.sample_at(media);
        // one sample before (the overlap); with SBR more, to its next header
        self.next = n.saturating_sub(if cfg.sbr { 1 + PREROLL } else { 1 });
        let next_start = sample_start(&t, self.next);
        self.at = (next_start * rate / ts) as i64 - (delay * rate / ts) as i64;
        self.skip = (target as i64 - self.at.max(0)).max(0) as u64;
        self.dec = Some(Box::new(Decoder::new(cfg)));
        self.track = Some(t);
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst`; returns how many.
    /// Fewer than asked: waiting for bytes (or for `jump`), or the end (`ended`).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let want = dst.len() / 2 * 2;
        let mut n = 0;
        while n < want {
            let have = self.pcm.len() - self.taken;
            if have == 0 {
                self.pcm.clear();
                self.taken = 0;
                if !self.step() {
                    break;
                }
                continue;
            }
            let k = have.min(want - n);
            dst[n..n + k].copy_from_slice(&self.pcm[self.taken..self.taken + k]);
            self.taken += k;
            n += k;
        }
        if self.pos > 1 << 20 {
            self.buf.drain(..self.pos);
            self.base += self.pos as u64;
            self.pos = 0;
        }
        if self.done && self.pcm.len() == self.taken {
            self.ended = true;
        }
        n
    }
}

/// The media time sample `n` starts at.
fn sample_start(t: &mp4::Track, n: usize) -> u64 {
    let (mut left, mut at) = (n as u64, 0u64);
    for &(count, d) in &t.times {
        let c = u64::from(count).min(left);
        at += c * u64::from(d);
        left -= c;
        if left == 0 {
            break;
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codebooks_are_complete() {
        for book in BOOKS.iter().chain([&SCALEFACTORS[..]].iter()) {
            let kraft: f64 = book.iter().map(|e| 0.5f64.powi((e & 31) as i32)).sum();
            assert!((kraft - 1.0).abs() < 1e-12);
            // every code decodes to its own symbol
            let h = Huff::new(book);
            for (sym, &e) in book.iter().enumerate() {
                let (code, len) = (e >> 5, e & 31);
                let bytes = ((code as u64) << (64 - len)).to_be_bytes();
                let mut r = Bits::new(&bytes);
                assert_eq!(h.decode(&mut r), sym);
                assert_eq!(r.pos, len as usize);
            }
        }
    }

    #[test]
    fn imdct_matches_its_definition() {
        for n in [256usize, 2048] {
            let mut m = Imdct::new(n, 1.0);
            let x: Vec<f32> = (0..n / 2)
                .map(|k| ((k * 7919) % 97) as f32 / 50.0 - 1.0)
                .collect();
            let mut out = vec![0.0; n];
            m.run(&x, &mut out);
            let n0 = (n as f64 / 2.0 + 1.0) / 2.0;
            let mut worst = 0f64;
            for (i, &got) in out.iter().enumerate() {
                let want: f64 = (0..n / 2)
                    .map(|k| {
                        f64::from(x[k])
                            * (2.0 * PI / n as f64 * (i as f64 + n0) * (k as f64 + 0.5)).cos()
                    })
                    .sum();
                worst = worst.max((want - f64::from(got)).abs());
            }
            assert!(worst < 1e-3 * n as f64 / 256.0, "n {n}: off by {worst}");
        }
    }
}
