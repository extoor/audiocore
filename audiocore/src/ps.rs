//! Parametric stereo (ISO/IEC 14496-3 8.6.4), HE-AAC v2: the stereo picture of a mono
//! SBR channel put back from intensity, coherence and phase differences sent per band.
//!
//! Both band sets of the standard: 20 stereo bands (the QMF bands 0–2 split by hybrid
//! filters into 10 narrower ones) and 34 (the QMF bands 0–4 split into 32), whichever
//! the parameters come in; parameters of another count are mapped onto them. A
//! decorrelated copy of the channel comes from all-pass filters (and plain delays
//! above), ducked at transients; each band is mixed into left and right by a 2×2
//! matrix, interpolated over the envelopes, complex where phase differences (IPD/OPD,
//! smoothed over the last frames) are sent.

use crate::aac::Bits;
use crate::sbr::huff;
use crate::sbr_tables::{ICC_F, ICC_T, IID_F, IID_FINE_F, IID_FINE_T, IID_T};
use std::f64::consts::{PI, SQRT_2};

type C = [f32; 2];

const SLOTS: usize = 32;
/// The hybrid bands, at most: 32 from the QMF bands 0–4, then the QMF bands 5–63.
const BANDS: usize = 91;
/// Parameters of a band set read: up to 34.
const READ: usize = 34;
/// Envelopes: up to 4 read and one made up to the frame's end.
const MAX_ENV: usize = 5;
/// The bands decorrelated by all-pass filters, at most.
const ALLPASS: usize = 50;
/// The longest plain delay, slots.
const DELAY: usize = 14;
/// The all-pass filters' links: delays of 3, 4 and 5 slots.
const LINKS: usize = 3;
const AP: usize = SLOTS + 5;
/// The hybrid filters' history: the 13-tap filters reach 6 slots each way.
const HIST: usize = 6;
/// The QMF bands the hybrid filters may split.
pub const SPLIT: usize = 5;
/// The bands with phase differences, at most.
const PHASES: usize = 17;

/// A band set: 20 stereo bands or 34.
struct Mode {
    /// The hybrid bands.
    bands: usize,
    /// The stereo bands.
    pars: usize,
    /// The bands with all-pass filters; below `short` the rest are delayed by 14 slots,
    /// above it by one.
    allpass: usize,
    short: usize,
    /// Where the all-pass filters start to fade out.
    cutoff: f32,
    /// The stereo bands with phase differences.
    phases: usize,
    /// The QMF bands split by the hybrid filters.
    split: usize,
    /// The stereo band of each hybrid band.
    k_to_i: [u8; BANDS],
}

const MODES: [Mode; 2] = [
    Mode {
        bands: 71,
        pars: 20,
        allpass: 30,
        short: 42,
        cutoff: 10.0,
        phases: 11,
        split: 3,
        k_to_i: k_to_i_20(),
    },
    Mode {
        bands: 91,
        pars: 34,
        allpass: 50,
        short: 62,
        cutoff: 32.0,
        phases: 17,
        split: 5,
        k_to_i: K_TO_I_34,
    },
];

const fn k_to_i_20() -> [u8; BANDS] {
    let mut t = [0u8; BANDS];
    // the hybrid bands, by frequency: −3/8, −1/8 … 7/8 of QMF band 0, then of 1 and 2
    let hybrid = [1, 0, 0, 1, 2, 3, 4, 5, 6, 7];
    let mut k = 0;
    while k < 10 {
        t[k] = hybrid[k];
        k += 1;
    }
    // the QMF bands of the stereo bands 8–19
    let borders = [3, 4, 5, 6, 7, 8, 9, 11, 14, 18, 23, 35, 64];
    let mut g = 0;
    while g < 12 {
        let mut q = borders[g];
        while q < borders[g + 1] {
            t[q + 7] = 8 + g as u8;
            q += 1;
        }
        g += 1;
    }
    t
}

/// The 34-band set: the hybrid bands of QMF bands 0–4 (in the filters' order), then
/// the QMF bands 5–63.
const K_TO_I_34: [u8; BANDS] = [
    0, 1, 2, 3, 4, 5, 6, 6, 7, 2, 1, 0, 10, 10, 4, 5, 6, 7, 8, 9, 10, 11, 12, 9, 14, 11, 12, 13,
    14, 15, 16, 13, 16, 17, 18, 19, 20, 21, 22, 22, 23, 23, 24, 24, 25, 25, 26, 26, 27, 27, 27, 28,
    28, 28, 29, 29, 29, 30, 30, 30, 31, 31, 31, 31, 32, 32, 32, 32, 33, 33, 33, 33, 33, 33, 33, 33,
    33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33, 33,
];

/// The centre frequencies of the hybrid bands, in QMF bands: ×1/8 (20 bands) and
/// ×1/24 (34); above them a QMF band's middle.
const F_CENTER_20: [i8; 10] = [-3, -1, 1, 3, 5, 7, 10, 14, 18, 22];
const F_CENTER_34: [i8; 32] = [
    2, 6, 10, 14, 18, 22, 26, 30, 34, -10, -6, -2, 51, 57, 15, 21, 27, 33, 39, 45, 54, 66, 78, 42,
    102, 66, 78, 90, 102, 114, 126, 90,
];

/// The intensity differences, dB: coarse (−7…7) and fine (−15…15).
const IID_DB: [i8; 15] = [-25, -18, -14, -10, -7, -4, -2, 0, 2, 4, 7, 10, 14, 18, 25];
const IID_FINE_DB: [i8; 31] = [
    -50, -45, -40, -35, -30, -25, -22, -19, -16, -13, -10, -8, -6, -4, -2, 0, 2, 4, 6, 8, 10, 13,
    16, 19, 22, 25, 30, 35, 40, 45, 50,
];
/// The coherences.
const ICC: [f64; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];

/// The prototypes of the hybrid filters (13 taps, symmetric: the first 7): 8 bands of
/// QMF band 0 and 2 of bands 1–2 (20 stereo bands); 12, 8 and 4 (34).
#[allow(clippy::excessive_precision)]
const PROTO8: [f32; 7] = [
    0.00746082949812,
    0.02270420949825,
    0.04546865930473,
    0.07266113929591,
    0.09885108575264,
    0.11793710567217,
    0.125,
];
const PROTO2: [f32; 7] = [
    0.0,
    0.018_994_875,
    0.0,
    -0.072_931_39,
    0.0,
    0.305_966_3,
    0.5,
];
#[allow(clippy::excessive_precision)]
const PROTO12: [f32; 7] = [
    0.04081179924692,
    0.03812810994926,
    0.05144908135699,
    0.06399831151592,
    0.07428313801106,
    0.08100347892914,
    0.08333333333333,
];
#[allow(clippy::excessive_precision)]
const PROTO8B: [f32; 7] = [
    0.01565675600122,
    0.03752716391991,
    0.05417891378782,
    0.08417044116767,
    0.10307344158036,
    0.12222452249753,
    0.125,
];
#[allow(clippy::excessive_precision)]
const PROTO4: [f32; 7] = [
    -0.05908211155639,
    -0.04871498374946,
    0.0,
    0.07778723915851,
    0.16486303567403,
    0.23279856662996,
    0.25,
];

/// The all-pass filters: the gains of the links, the fractional delays (QMF bands) of
/// the links and of the whole.
const AP_GAIN: [f32; LINKS] = [0.651_439_1, 0.564_718_1, 0.489_541_7];
const AP_FRACT: [f32; LINKS] = [0.43, 0.75, 0.347];
const FRACT: f32 = 0.39;

/// The phase differences' Huffman trees (as `ICC_T` and the others; the leaf is the
/// value): IPD over frequency and over time, then OPD.
const IPD_DF: [[i8; 2]; 7] = [
    [1, -64],
    [2, 3],
    [-63, 6],
    [5, 4],
    [-62, -57],
    [-61, -58],
    [-60, -59],
];
const IPD_DT: [[i8; 2]; 7] = [
    [1, -64],
    [3, 2],
    [-63, -57],
    [5, 4],
    [-62, -58],
    [-59, 6],
    [-60, -61],
];
const OPD_DF: [[i8; 2]; 7] = [
    [1, -64],
    [2, 3],
    [-57, -63],
    [5, 4],
    [-62, 6],
    [-61, -58],
    [-59, -60],
];
const OPD_DT: [[i8; 2]; 7] = [
    [1, -64],
    [3, 2],
    [-63, -57],
    [4, 5],
    [-59, -62],
    [-58, 6],
    [-60, -61],
];

/// Parameters of one band set as another's: the bands each is the mean of.
type Map = [&'static [u8]];
const MAP_34_20: [&[u8]; 20] = [
    &[0, 0, 1],
    &[2, 2, 1],
    &[3, 3, 4],
    &[5, 5, 4],
    &[6, 7],
    &[8, 9],
    &[10],
    &[11],
    &[12, 13],
    &[14, 15],
    &[16],
    &[17],
    &[18],
    &[19],
    &[20, 21],
    &[22, 23],
    &[24, 25],
    &[26, 27],
    &[28, 29, 30, 31],
    &[32, 33],
];
const MAP_10_20: [&[u8]; 20] = [
    &[0],
    &[0],
    &[1],
    &[1],
    &[2],
    &[2],
    &[3],
    &[3],
    &[4],
    &[4],
    &[5],
    &[5],
    &[6],
    &[6],
    &[7],
    &[7],
    &[8],
    &[8],
    &[9],
    &[9],
];
const MAP_20_34: [&[u8]; 34] = [
    &[0],
    &[0, 1],
    &[1],
    &[2],
    &[2, 3],
    &[3],
    &[4],
    &[4],
    &[5],
    &[5],
    &[6],
    &[7],
    &[8],
    &[8],
    &[9],
    &[9],
    &[10],
    &[11],
    &[12],
    &[13],
    &[14],
    &[14],
    &[15],
    &[15],
    &[16],
    &[16],
    &[17],
    &[17],
    &[18],
    &[18],
    &[18],
    &[18],
    &[19],
    &[19],
];
const MAP_10_34: [&[u8]; 34] = [
    &[0],
    &[0],
    &[0],
    &[1],
    &[1],
    &[1],
    &[2],
    &[2],
    &[2],
    &[2],
    &[3],
    &[3],
    &[4],
    &[4],
    &[4],
    &[4],
    &[5],
    &[5],
    &[6],
    &[6],
    &[7],
    &[7],
    &[7],
    &[7],
    &[8],
    &[8],
    &[8],
    &[8],
    &[9],
    &[9],
    &[9],
    &[9],
    &[9],
    &[9],
];

/// The parametric stereo of a mono SBR channel.
pub struct Ps {
    /// A header came, and no error since: the parameters hold.
    pub start: bool,
    /// The QMF slots of a frame: 32, or 30 (960-sample frames).
    pub slots: usize,
    /// The right side's synthesis bank, in step with the left one's when it starts.
    pub syn: Box<[f32; 1280]>,
    pub running: bool,
    iid_on: bool,
    fine: bool,
    nr_iid: usize,
    icc_on: bool,
    icc_mode: usize,
    nr_icc: usize,
    ext: bool,
    ipd_on: bool,
    nr_ipd: usize,
    envs: usize,
    /// The last frame's envelopes, with the made-up one.
    envs_old: usize,
    border: [i32; MAX_ENV + 1],
    iid: [[i8; READ]; MAX_ENV],
    icc: [[i8; READ]; MAX_ENV],
    ipd: [[i8; READ]; MAX_ENV],
    opd: [[i8; READ]; MAX_ENV],
    /// 34 stereo bands, this frame and the last one.
    is34: bool,
    is34_old: bool,
    // the processing
    /// The last frame's last slots of the QMF bands 0–4 (the hybrid filters' history).
    hist: [[C; HIST]; SPLIT],
    /// The mixing matrices (h11, h12, h21, h22: real, then imaginary parts) at the
    /// envelopes' ends, the last frame's last one first: [part][entry][envelope][band].
    hh: Box<[[[[f32; READ]; MAX_ENV + 1]; 4]; 2]>,
    /// The last two phase differences of each band (two 3-bit values).
    ipd_hist: [u8; PHASES],
    opd_hist: [u8; PHASES],
    peak: [f32; READ],
    smooth: [f32; READ],
    diff: [f32; READ],
    delay: Box<[[C; DELAY + SLOTS]; BANDS]>,
    ap: Box<[[[C; AP]; LINKS]; ALLPASS]>,
    /// The fractional delays of the whole all-pass filter and of its links, by mode.
    phi: Box<[[C; ALLPASS]; 2]>,
    fract: Box<[[[C; LINKS]; ALLPASS]; 2]>,
    /// The complex hybrid filters: [band][tap]: 8 bands (20 stereo bands), 12, 8, 4 (34).
    f8: [[C; 7]; 8],
    f12: [[C; 7]; 12],
    f8b: [[C; 7]; 8],
    f4: [[C; 7]; 4],
    /// The mixing matrices by intensity (coarse, then fine) and coherence: R_A and R_B.
    ha: Box<[[[f32; 4]; 8]; 46]>,
    hb: Box<[[[f32; 4]; 8]; 46]>,
    /// The phase smoothing: the unit vector of 3 phase differences (oldest first, 3 bits
    /// each) weighted ¼, ½, 1.
    pd: Box<[C; 512]>,
    /// The channel and its decorrelated copy in the hybrid bands: [band][slot].
    s: Box<[[C; SLOTS]; BANDS]>,
    d: Box<[[C; SLOTS]; BANDS]>,
}

/// The complex filters of a hybrid filter bank from its prototype.
fn bank<const N: usize>(proto: &[f32; 7]) -> [[C; 7]; N] {
    std::array::from_fn(|q| {
        std::array::from_fn(|n| {
            let a = 2.0 * PI * (q as f64 + 0.5) * (n as f64 - 6.0) / N as f64;
            let p = f64::from(proto[n]);
            [(p * a.cos()) as f32, (-p * a.sin()) as f32]
        })
    })
}

impl Ps {
    pub fn new() -> Self {
        let cis = |a: f64| [a.cos() as f32, a.sin() as f32];
        let mut phi = Box::new([[[0f32; 2]; ALLPASS]; 2]);
        let mut fract = Box::new([[[[0f32; 2]; LINKS]; ALLPASS]; 2]);
        for m in 0..2 {
            for k in 0..ALLPASS {
                let f = match (m, k) {
                    (0, 0..10) => f64::from(F_CENTER_20[k]) * 0.125,
                    (0, _) => f64::from(k as f32 - 6.5),
                    (_, 0..32) => f64::from(F_CENTER_34[k]) / 24.0,
                    _ => f64::from(k as f32 - 26.5),
                };
                phi[m][k] = cis(-PI * f64::from(FRACT) * f);
                for l in 0..LINKS {
                    fract[m][k][l] = cis(-PI * f64::from(AP_FRACT[l]) * f);
                }
            }
        }
        let mut ha = Box::new([[[0f32; 4]; 8]; 46]);
        let mut hb = Box::new([[[0f32; 4]; 8]; 46]);
        for i in 0..46 {
            let db = if i < 15 {
                IID_DB[i]
            } else {
                IID_FINE_DB[i - 15]
            };
            let c = 10f64.powf(f64::from(db) / 20.0);
            let c1 = SQRT_2 / (1.0 + c * c).sqrt();
            let c2 = c * c1;
            for (j, &rho) in ICC.iter().enumerate() {
                let alpha = 0.5 * rho.acos();
                let beta = alpha * (c1 - c2) / SQRT_2;
                ha[i][j] = [
                    (c2 * (beta + alpha).cos()) as f32,
                    (c1 * (beta - alpha).cos()) as f32,
                    (c2 * (beta + alpha).sin()) as f32,
                    (c1 * (beta - alpha).sin()) as f32,
                ];
                let rho = rho.max(0.05);
                let mut alpha = 0.5 * (2.0 * c * rho).atan2(c * c - 1.0);
                let mu = c + 1.0 / c;
                let mu = (1.0 + (4.0 * rho * rho - 4.0) / (mu * mu)).sqrt();
                let gamma = ((1.0 - mu) / (1.0 + mu)).sqrt().atan();
                if alpha < 0.0 {
                    alpha += PI / 2.0;
                }
                let (ac, as_, gc, gs) = (alpha.cos(), alpha.sin(), gamma.cos(), gamma.sin());
                hb[i][j] = [
                    (SQRT_2 * ac * gc) as f32,
                    (SQRT_2 * as_ * gc) as f32,
                    (-SQRT_2 * as_ * gs) as f32,
                    (SQRT_2 * ac * gs) as f32,
                ];
            }
        }
        let r = std::f32::consts::FRAC_1_SQRT_2;
        let cos = [1.0, r, 0.0, -r, -1.0, -r, 0.0, r];
        let sin = [0.0, r, 1.0, r, 0.0, -r, -1.0, -r];
        let mut pd = Box::new([[0f32; 2]; 512]);
        for (i, p) in pd.iter_mut().enumerate() {
            let (a, b, c) = (i >> 6, i >> 3 & 7, i & 7);
            let re = 0.25 * cos[a] + 0.5 * cos[b] + cos[c];
            let im = 0.25 * sin[a] + 0.5 * sin[b] + sin[c];
            let mag = 1.0 / f64::from(im).hypot(f64::from(re));
            *p = [(f64::from(re) * mag) as f32, (f64::from(im) * mag) as f32];
        }
        Self {
            slots: SLOTS,
            start: false,
            syn: Box::new([0.0; 1280]),
            running: false,
            iid_on: false,
            fine: false,
            nr_iid: 10,
            icc_on: false,
            icc_mode: 0,
            nr_icc: 10,
            ext: false,
            ipd_on: false,
            nr_ipd: 5,
            envs: 0,
            envs_old: 0,
            border: [0; MAX_ENV + 1],
            iid: [[0; READ]; MAX_ENV],
            icc: [[0; READ]; MAX_ENV],
            ipd: [[0; READ]; MAX_ENV],
            opd: [[0; READ]; MAX_ENV],
            is34: false,
            is34_old: false,
            hist: [[[0.0; 2]; HIST]; SPLIT],
            hh: Box::new([[[[0.0; READ]; MAX_ENV + 1]; 4]; 2]),
            ipd_hist: [0; PHASES],
            opd_hist: [0; PHASES],
            peak: [0.0; READ],
            smooth: [0.0; READ],
            diff: [0.0; READ],
            delay: Box::new([[[0.0; 2]; DELAY + SLOTS]; BANDS]),
            ap: Box::new([[[[0.0; 2]; AP]; LINKS]; ALLPASS]),
            phi,
            fract,
            f8: bank(&PROTO8),
            f12: bank(&PROTO12),
            f8b: bank(&PROTO8B),
            f4: bank(&PROTO4),
            ha,
            hb,
            pd,
            s: Box::new([[[0.0; 2]; SLOTS]; BANDS]),
            d: Box::new([[[0.0; 2]; SLOTS]; BANDS]),
        }
    }

    /// Reads the parametric stereo data of a frame, at most `bits` bits: on an error the
    /// rest of them are skipped and the stereo stops until the next header.
    pub fn read(&mut self, r: &mut Bits, bits: usize) {
        let at = r.pos;
        if self.data(r).is_err() || r.over || r.pos > at + bits {
            self.start = false;
            self.iid = [[0; READ]; MAX_ENV];
            self.icc = [[0; READ]; MAX_ENV];
            self.ipd = [[0; READ]; MAX_ENV];
            self.opd = [[0; READ]; MAX_ENV];
            r.seek(at + bits);
        }
    }

    fn data(&mut self, r: &mut Bits) -> Result<(), ()> {
        let header = r.bit();
        if header {
            self.iid_on = r.bit();
            if self.iid_on {
                let mode = r.read(3) as usize;
                if mode > 5 {
                    return Err(());
                }
                self.nr_iid = [10, 20, 34][mode % 3];
                self.nr_ipd = [5, 11, 17][mode % 3];
                self.fine = mode > 2;
            }
            self.icc_on = r.bit();
            if self.icc_on {
                let mode = r.read(3) as usize;
                if mode > 5 {
                    return Err(());
                }
                self.nr_icc = [10, 20, 34][mode % 3];
                self.icc_mode = mode;
            }
            self.ext = r.bit();
        }
        let class = r.bit();
        let old = self.envs;
        self.envs_old = old;
        let envs = [[0, 1, 2, 4], [1, 2, 3, 4]][class as usize][r.read(2) as usize];
        self.envs = envs;
        self.border[0] = -1;
        for e in 1..=envs {
            self.border[e] = if class {
                r.read(5) as i32
            } else {
                ((e * self.slots) >> envs.trailing_zeros()) as i32 - 1
            };
            if self.border[e] < self.border[e - 1] {
                return Err(());
            }
        }
        let prev = |e: usize| if e > 0 { e - 1 } else { old.max(1) - 1 };
        if self.iid_on {
            let max = if self.fine { 15 } else { 7 };
            for e in 0..envs {
                let dt = r.bit();
                let tree: &[[i8; 2]] = match (dt, self.fine) {
                    (false, false) => &IID_F,
                    (true, false) => &IID_T,
                    (false, true) => &IID_FINE_F,
                    (true, true) => &IID_FINE_T,
                };
                par(
                    r,
                    &mut self.iid,
                    e,
                    prev(e),
                    self.nr_iid,
                    dt,
                    tree,
                    -max,
                    max,
                )?;
            }
        } else {
            self.iid = [[0; READ]; MAX_ENV];
        }
        if self.icc_on {
            for e in 0..envs {
                let dt = r.bit();
                let tree: &[[i8; 2]] = if dt { &ICC_T } else { &ICC_F };
                par(r, &mut self.icc, e, prev(e), self.nr_icc, dt, tree, 0, 7)?;
            }
        } else {
            self.icc = [[0; READ]; MAX_ENV];
        }
        if self.ext {
            let mut count = i64::from(r.read(4));
            if count == 15 {
                count += i64::from(r.read(8));
            }
            count *= 8;
            while count > 7 {
                let id = r.read(2);
                let at = r.pos;
                if id == 0 {
                    // the phase differences
                    self.ipd_on = r.bit();
                    if self.ipd_on {
                        for e in 0..envs {
                            let dt = r.bit();
                            let tree: &[[i8; 2]] = if dt { &IPD_DT } else { &IPD_DF };
                            phases(r, &mut self.ipd, e, prev(e), self.nr_ipd, dt, tree)?;
                            let dt = r.bit();
                            let tree: &[[i8; 2]] = if dt { &OPD_DT } else { &OPD_DF };
                            phases(r, &mut self.opd, e, prev(e), self.nr_ipd, dt, tree)?;
                        }
                    }
                    r.skip(1);
                }
                count -= 2 + (r.pos - at) as i64;
                if r.over {
                    return Err(());
                }
            }
            if count < 0 {
                return Err(());
            }
            r.skip(count as u32);
        }
        // an envelope more to the frame's end: the last one's values (or the last frame's)
        if envs == 0 || self.border[envs] < self.slots as i32 - 1 {
            let source = if envs > 0 { envs } else { old };
            if source > 0 && source - 1 != envs {
                if self.iid_on {
                    self.iid[envs] = self.iid[source - 1];
                }
                if self.icc_on {
                    self.icc[envs] = self.icc[source - 1];
                }
                if self.ipd_on {
                    self.ipd[envs] = self.ipd[source - 1];
                    self.opd[envs] = self.opd[source - 1];
                }
            }
            self.envs = envs + 1;
            self.border[envs + 1] = self.slots as i32 - 1;
        }
        self.is34_old = self.is34;
        if self.iid_on || self.icc_on {
            self.is34 = (self.iid_on && self.nr_iid == 34) || (self.icc_on && self.nr_icc == 34);
        }
        if !self.ipd_on {
            self.ipd = [[0; READ]; MAX_ENV];
            self.opd = [[0; READ]; MAX_ENV];
        }
        if header {
            self.start = true;
        }
        Ok(())
    }

    /// Puts the stereo back on a frame: `x` is the channel's 32 QMF slots (out: the
    /// left side), `tail` the next 6 slots of its QMF bands 0–4, `top` the top of the
    /// SBR range (kx + M); `y` gets the right side.
    pub fn apply(
        &mut self,
        x: &mut [[C; 64]; SLOTS],
        tail: &[[C; HIST]; SPLIT],
        top: usize,
        y: &mut [[C; 64]; SLOTS],
    ) {
        let mode = &MODES[usize::from(self.is34)];
        let top = (top + mode.bands - 64).min(mode.bands);
        for d in &mut self.delay[top..mode.bands] {
            *d = [[0.0; 2]; DELAY + SLOTS];
        }
        if top < mode.allpass {
            for a in &mut self.ap[top..mode.allpass] {
                *a = [[[0.0; 2]; AP]; LINKS];
            }
        }
        self.analysis(x, tail);
        self.decorrelate();
        self.mix();
        synthesis(&self.s, x, self.is34, self.slots);
        synthesis(&self.d, y, self.is34, self.slots);
    }

    /// The hybrid analysis. 20 stereo bands: QMF band 0 into 8 bands (6 kept: the outer
    /// pairs added), bands 1 and 2 into 2 each; 34: bands 0–4 into 12, 8, 4, 4 and 4.
    #[inline(never)]
    fn analysis(&mut self, x: &[[C; 64]; SLOTS], tail: &[[C; HIST]; SPLIT]) {
        let mode = &MODES[usize::from(self.is34)];
        let n = self.slots;
        let s = &mut self.s;
        for b in 0..SPLIT {
            let mut v = [[0f32; 2]; HIST + SLOTS + HIST];
            v[..HIST].copy_from_slice(&self.hist[b]);
            for l in 0..n {
                v[HIST + l] = x[l][b];
            }
            v[HIST + n..HIST + n + HIST].copy_from_slice(&tail[b]);
            self.hist[b].copy_from_slice(&v[n..n + HIST]);
            if b >= mode.split {
                continue;
            }
            for l in 0..n {
                let w = &v[l..l + 13];
                if self.is34 {
                    let (f, at): (&[[C; 7]], usize) = match b {
                        0 => (&self.f12, 0),
                        1 => (&self.f8b, 12),
                        _ => (&self.f4, 20 + 4 * (b - 2)),
                    };
                    for (q, f) in f.iter().enumerate() {
                        s[at + q][l] = filter(w, f);
                    }
                } else if b == 0 {
                    let t: [C; 8] = std::array::from_fn(|q| filter(w, &self.f8[q]));
                    s[0][l] = t[6];
                    s[1][l] = t[7];
                    s[2][l] = t[0];
                    s[3][l] = t[1];
                    s[4][l] = [t[2][0] + t[5][0], t[2][1] + t[5][1]];
                    s[5][l] = [t[3][0] + t[4][0], t[3][1] + t[4][1]];
                } else {
                    let f = &PROTO2;
                    let (re_in, im_in) = (f[6] * w[6][0], f[6] * w[6][1]);
                    let (mut re_op, mut im_op) = (0f32, 0f32);
                    for j in [1, 3, 5] {
                        re_op += f[j] * (w[j][0] + w[12 - j][0]);
                        im_op += f[j] * (w[j][1] + w[12 - j][1]);
                    }
                    // band 1 is mirrored (odd QMF bands are)
                    let (hi, lo) = if b == 1 { (7, 6) } else { (8, 9) };
                    s[hi][l] = [re_in + re_op, im_in + im_op];
                    s[lo][l] = [re_in - re_op, im_in - im_op];
                }
            }
        }
        let off = mode.bands - 64;
        for k in mode.split..64 {
            for l in 0..n {
                s[k + off][l] = x[l][k];
            }
        }
    }

    /// The decorrelated copy: transient detection by stereo band, then the all-pass
    /// filters or the delays. A change of the band set starts them over.
    fn decorrelate(&mut self) {
        let m = usize::from(self.is34);
        let mode = &MODES[m];
        if self.is34 != self.is34_old {
            self.peak = [0.0; READ];
            self.smooth = [0.0; READ];
            self.diff = [0.0; READ];
            *self.delay = [[[0.0; 2]; DELAY + SLOTS]; BANDS];
            *self.ap = [[[[0.0; 2]; AP]; LINKS]; ALLPASS];
        }
        let slots = self.slots;
        let mut power = [[0f32; SLOTS]; READ];
        for k in 0..mode.bands {
            let p = &mut power[mode.k_to_i[k] as usize];
            for (p, v) in p.iter_mut().zip(&self.s[k][..slots]) {
                *p += v[0] * v[0] + v[1] * v[1];
            }
        }
        let mut gain = [[0f32; SLOTS]; READ];
        for i in 0..mode.pars {
            for n in 0..slots {
                let p = power[i][n];
                self.peak[i] = (0.765_928_3 * self.peak[i]).max(p);
                self.smooth[i] += 0.25 * (p - self.smooth[i]);
                self.diff[i] += 0.25 * (self.peak[i] - p - self.diff[i]);
                let denom = 1.5 * self.diff[i];
                gain[i][n] = if denom > self.smooth[i] {
                    self.smooth[i] / denom
                } else {
                    1.0
                };
            }
        }
        for k in 0..mode.bands {
            let g = &gain[mode.k_to_i[k] as usize];
            let delay = &mut self.delay[k];
            delay.copy_within(slots..slots + DELAY, 0);
            delay[DELAY..DELAY + slots].copy_from_slice(&self.s[k][..slots]);
            let out = &mut self.d[k];
            if k < mode.allpass {
                let slope = (1.0 - 0.05 * (k as f32 - mode.cutoff)).clamp(0.0, 1.0);
                let ag = AP_GAIN.map(|a| a * slope);
                let (phi, fract) = (self.phi[m][k], self.fract[m][k]);
                let ap = &mut self.ap[k];
                for a in ap.iter_mut() {
                    a.copy_within(slots..slots + AP - SLOTS, 0);
                }
                for n in 0..slots {
                    let v = delay[DELAY - 2 + n];
                    let mut re = v[0] * phi[0] - v[1] * phi[1];
                    let mut im = v[0] * phi[1] + v[1] * phi[0];
                    for l in 0..LINKS {
                        let (a_re, a_im) = (ag[l] * re, ag[l] * im);
                        let link = ap[l][n + 2 - l];
                        let q = fract[l];
                        let (apd_re, apd_im) = (re, im);
                        re = link[0] * q[0] - link[1] * q[1] - a_re;
                        im = link[0] * q[1] + link[1] * q[0] - a_im;
                        ap[l][n + 5] = [apd_re + ag[l] * re, apd_im + ag[l] * im];
                    }
                    out[n] = [g[n] * re, g[n] * im];
                }
            } else {
                let at = if k < mode.short { 0 } else { DELAY - 1 };
                for n in 0..slots {
                    let v = delay[at + n];
                    out[n] = [g[n] * v[0], g[n] * v[1]];
                }
            }
        }
    }

    /// Mixes the channel and its copy into left (`s`) and right (`d`), the matrix moving
    /// over each envelope from the last one's to its own.
    fn mix(&mut self) {
        let is34 = self.is34;
        let mode = &MODES[usize::from(is34)];
        let table = if self.icc_mode < 3 {
            &self.ha
        } else {
            &self.hb
        };
        let hh = &mut self.hh;
        let old = self.envs_old.min(MAX_ENV);
        if old > 0 {
            for c in hh.iter_mut().flatten() {
                c[0] = c[old];
            }
        }
        let mut iid = [[0i8; READ]; MAX_ENV];
        let mut icc = iid;
        let mut ipd = iid;
        let mut opd = iid;
        for e in 0..self.envs.min(MAX_ENV) {
            iid[e] = remap(&self.iid[e], self.nr_iid, is34, true);
            icc[e] = remap(&self.icc[e], self.nr_icc, is34, true);
            ipd[e] = remap(&self.ipd[e], self.nr_ipd, is34, false);
            opd[e] = remap(&self.opd[e], self.nr_ipd, is34, false);
        }
        if is34 != self.is34_old {
            let map: &Map = if is34 { &MAP_20_34 } else { &MAP_34_20 };
            for c in hh.iter_mut().flatten() {
                remap_values(&mut c[0], map);
            }
            self.ipd_hist = [0; PHASES];
            self.opd_hist = [0; PHASES];
        }
        let fine = 23 * i32::from(self.fine);
        for e in 0..self.envs {
            for b in 0..mode.pars {
                let i = (i32::from(iid[e][b]) + 7 + fine).clamp(0, 45) as usize;
                let mut h = table[i][icc[e][b].clamp(0, 7) as usize];
                if self.ipd_on && b < mode.phases {
                    let o = usize::from(self.opd_hist[b]) * 8 + (opd[e][b] & 7) as usize;
                    let i = usize::from(self.ipd_hist[b]) * 8 + (ipd[e][b] & 7) as usize;
                    let (op, ip) = (self.pd[o], self.pd[i]);
                    self.opd_hist[b] = (o & 63) as u8;
                    self.ipd_hist[b] = (i & 63) as u8;
                    let adj = [op[0] * ip[0] + op[1] * ip[1], op[1] * ip[0] - op[0] * ip[1]];
                    let im = [h[0] * op[1], h[1] * adj[1], h[2] * op[1], h[3] * adj[1]];
                    h = [h[0] * op[0], h[1] * adj[0], h[2] * op[0], h[3] * adj[0]];
                    for (c, v) in im.into_iter().enumerate() {
                        hh[1][c][e + 1][b] = v;
                    }
                }
                for (c, v) in h.into_iter().enumerate() {
                    hh[0][c][e + 1][b] = v;
                }
            }
            let (start, stop) = (self.border[e], self.border[e + 1]);
            let width = 1.0 / (stop - start).max(1) as f32;
            let slots =
                (start + 1).max(0) as usize..(stop + 1).clamp(0, self.slots as i32) as usize;
            for k in 0..mode.bands {
                let b = mode.k_to_i[k] as usize;
                let mut v: [f32; 4] = std::array::from_fn(|c| hh[0][c][e][b]);
                let step: [f32; 4] = std::array::from_fn(|c| (hh[0][c][e + 1][b] - v[c]) * width);
                if !self.ipd_on {
                    for n in slots.clone() {
                        for c in 0..4 {
                            v[c] += step[c];
                        }
                        let (l, r) = (self.s[k][n], self.d[k][n]);
                        self.s[k][n] = [v[0] * l[0] + v[2] * r[0], v[0] * l[1] + v[2] * r[1]];
                        self.d[k][n] = [v[1] * l[0] + v[3] * r[0], v[1] * l[1] + v[3] * r[1]];
                    }
                    continue;
                }
                // the imaginary parts: the bands below 0 (mirrored) turn the other way
                let neg = if is34 { (9..=13).contains(&k) } else { k <= 1 };
                let mut w: [f32; 4] =
                    std::array::from_fn(|c| if neg { -hh[1][c][e][b] } else { hh[1][c][e][b] });
                let wstep: [f32; 4] = std::array::from_fn(|c| (hh[1][c][e + 1][b] - w[c]) * width);
                for n in slots.clone() {
                    for c in 0..4 {
                        v[c] += step[c];
                        w[c] += wstep[c];
                    }
                    let (l, r) = (self.s[k][n], self.d[k][n]);
                    self.s[k][n] = [
                        v[0] * l[0] + v[2] * r[0] - w[0] * l[1] - w[2] * r[1],
                        v[0] * l[1] + v[2] * r[1] + w[0] * l[0] + w[2] * r[0],
                    ];
                    self.d[k][n] = [
                        v[1] * l[0] + v[3] * r[0] - w[1] * l[1] - w[3] * r[1],
                        v[1] * l[1] + v[3] * r[1] + w[1] * l[0] + w[3] * r[0],
                    ];
                }
            }
        }
    }
}

/// A complex hybrid filter over a 13-slot window.
fn filter(w: &[C], f: &[C; 7]) -> C {
    let mut re = f[6][0] * w[6][0];
    let mut im = f[6][0] * w[6][1];
    for j in 0..6 {
        let (a, c) = (w[j], w[12 - j]);
        re += f[j][0] * (a[0] + c[0]) - f[j][1] * (a[1] - c[1]);
        im += f[j][0] * (a[1] + c[1]) + f[j][1] * (a[0] - c[0]);
    }
    [re, im]
}

/// Reads an envelope's parameters (`n` bands, deltas over time from envelope `prev` or
/// over frequency), each within `lo..=hi`.
#[allow(clippy::too_many_arguments)]
fn par(
    r: &mut Bits,
    p: &mut [[i8; READ]; MAX_ENV],
    e: usize,
    prev: usize,
    n: usize,
    dt: bool,
    tree: &[[i8; 2]],
    lo: i32,
    hi: i32,
) -> Result<(), ()> {
    let mut v = 0;
    for b in 0..n {
        let delta = huff(r, tree)?;
        v = if dt {
            i32::from(p[prev][b]) + delta
        } else {
            v + delta
        };
        if !(lo..=hi).contains(&v) {
            return Err(());
        }
        p[e][b] = v as i8;
    }
    Ok(())
}

/// Reads an envelope's phase differences: as `par`, the values modulo 8.
fn phases(
    r: &mut Bits,
    p: &mut [[i8; READ]; MAX_ENV],
    e: usize,
    prev: usize,
    n: usize,
    dt: bool,
    tree: &[[i8; 2]],
) -> Result<(), ()> {
    let mut v = 0;
    for b in 0..n {
        let delta = huff(r, tree)? as i8;
        v = if dt { p[prev][b] + delta } else { v + delta } & 7;
        p[e][b] = v;
    }
    Ok(())
}

/// Parameters of `n` bands for the band set (34 or 20 stereo bands): all of them
/// (`full`), or those with phase differences.
#[inline(never)]
fn remap(p: &[i8; READ], n: usize, is34: bool, full: bool) -> [i8; READ] {
    let (map, part): (&Map, usize) = match (is34, n) {
        (true, 20 | 11) => (&MAP_20_34, 17),
        (true, 10 | 5) => (&MAP_10_34, 16),
        (false, 34 | 17) => (&MAP_34_20, 11),
        (false, 10 | 5) => (&MAP_10_20, 10),
        _ => return *p,
    };
    let mut m = [0i8; READ];
    let take = if full { map.len() } else { part };
    for (m, s) in m.iter_mut().zip(map).take(take) {
        let sum: i32 = s.iter().map(|&i| i32::from(p[usize::from(i)])).sum();
        *m = (sum / s.len() as i32) as i8;
    }
    m
}

/// The mixing matrix's entries by stereo band for the other band set.
fn remap_values(h: &mut [f32; READ], map: &Map) {
    let o = *h;
    for (h, s) in h.iter_mut().zip(map) {
        let sum = s
            .iter()
            .map(|&i| o[usize::from(i)])
            .reduce(|a, b| a + b)
            .unwrap_or(0.0);
        *h = match s.len() {
            1 => sum,
            2 => sum * 0.5,
            3 => sum * 0.333_333_33,
            _ => sum * 0.25,
        };
    }
}

/// The hybrid synthesis: the subbands of the split QMF bands added back.
fn synthesis(s: &[[C; SLOTS]; BANDS], x: &mut [[C; 64]; SLOTS], is34: bool, slots: usize) {
    const G20: [std::ops::Range<usize>; 3] = [0..6, 6..8, 8..10];
    const G34: [std::ops::Range<usize>; 5] = [0..12, 12..20, 20..24, 24..28, 28..32];
    let groups: &[std::ops::Range<usize>] = if is34 { &G34 } else { &G20 };
    let off = groups.last().map_or(0, |g| g.end) - groups.len();
    for (l, x) in x.iter_mut().enumerate().take(slots) {
        for (q, g) in groups.iter().enumerate() {
            let mut v = s[g.start][l];
            for b in &s[g.start + 1..g.end] {
                v[0] += b[l][0];
                v[1] += b[l][1];
            }
            x[q] = v;
        }
        for k in groups.len()..64 {
            x[k] = s[k + off][l];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trees_are_complete() {
        for tree in [
            &IID_T[..],
            &IID_F,
            &IID_FINE_T,
            &IID_FINE_F,
            &ICC_T,
            &ICC_F,
            &IPD_DF,
            &IPD_DT,
            &OPD_DF,
            &OPD_DT,
        ] {
            let mut leaves = 0;
            let mut stack = vec![0usize];
            let mut seen = vec![false; tree.len()];
            while let Some(i) = stack.pop() {
                assert!(!seen[i]);
                seen[i] = true;
                for &n in &tree[i] {
                    if n < 0 {
                        leaves += 1;
                    } else {
                        stack.push(n as usize);
                    }
                }
            }
            assert!(seen.iter().all(|&s| s));
            assert_eq!(leaves, tree.len() + 1);
        }
    }

    #[test]
    fn the_phase_trees_give_the_codes() {
        // the standard's codes (lengths, codes; the value is the symbol)
        let codes = [
            (
                &IPD_DF,
                [1u8, 3, 4, 4, 4, 4, 4, 4],
                [1u8, 0, 6, 4, 2, 3, 5, 7],
            ),
            (&IPD_DT, [1, 3, 4, 5, 5, 4, 4, 3], [1, 2, 2, 3, 2, 0, 3, 3]),
            (
                &OPD_DF,
                [1, 3, 4, 4, 5, 5, 4, 3],
                [1, 1, 6, 4, 15, 14, 5, 0],
            ),
            (&OPD_DT, [1, 3, 4, 5, 5, 4, 4, 3], [1, 2, 1, 7, 6, 0, 2, 3]),
        ];
        for (tree, lens, codes) in codes {
            for v in 0..8 {
                let b = [codes[v] << (8 - lens[v])];
                let mut r = Bits::new(&b);
                assert_eq!(huff(&mut r, tree), Ok(v as i32));
                assert_eq!(r.pos, usize::from(lens[v]));
            }
        }
    }

    #[test]
    fn the_bands_map_in_order() {
        // the first QMF band not split, and its stereo band
        for (mode, (first, i)) in MODES.iter().zip([(10, 8), (32, 16)]) {
            let k = &mode.k_to_i[..mode.bands];
            assert_eq!(k[first], i);
            assert_eq!(k[mode.bands - 1] as usize, mode.pars - 1);
            assert!(
                k[first..]
                    .windows(2)
                    .all(|w| w[1] == w[0] || w[1] == w[0] + 1)
            );
            assert!(k.iter().all(|&i| usize::from(i) < mode.pars));
        }
    }

    #[test]
    fn the_maps_keep_the_bands() {
        for (map, from, to) in [
            (&MAP_34_20[..], 34, 20),
            (&MAP_10_20, 10, 20),
            (&MAP_20_34, 20, 34),
            (&MAP_10_34, 10, 34),
        ] {
            assert_eq!(map.len(), to);
            assert!(
                map.iter()
                    .flat_map(|s| s.iter())
                    .all(|&i| usize::from(i) < from)
            );
            // a constant stays the same
            let p = [3i8; READ];
            assert!(
                remap(&p, from, to == 34, true)[..to]
                    .iter()
                    .all(|&v| v == 3)
            );
        }
    }

    #[test]
    fn the_phases_match_the_tables() {
        // PacketVideo's fractional delays (Q15) of the hybrid bands 0 and 4 (its order),
        // of QMF band 3, and the links' of QMF band 3
        let ps = Ps::new();
        let q15 = |w: u32| -> C {
            let h = (w >> 16) as u16 as i16;
            let l = w as u16 as i16;
            [f32::from(h) / 32768.0, f32::from(l) / 32768.0]
        };
        let near = |a: C, b: C| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4;
        assert!(near(ps.phi[0][2], q15(0x7E80_EC79)));
        assert!(near(ps.phi[0][0], q15(0x72BA_38C3)));
        assert!(near(ps.phi[0][10], q15(0xCB54_74A9)));
        for (m, w) in [0x0203_7FFC, 0xCF04_89BE, 0x9BFB_4FE0]
            .into_iter()
            .enumerate()
        {
            assert!(near(ps.fract[0][10][m], q15(w)));
        }
    }

    #[test]
    fn the_hybrid_banks_add_up() {
        // each bank's bands add up to the prototype's middle tap times the band count:
        // an impulse comes back whole
        let ps = Ps::new();
        for (f, n) in [
            (&ps.f12[..], 12.0),
            (&ps.f8b, 8.0),
            (&ps.f4, 4.0),
            (&ps.f8, 8.0),
        ] {
            let mid: f32 = f.iter().map(|f| f[6][0]).sum();
            assert!((mid - 1.0).abs() < 1e-5, "{n}: {mid}");
        }
    }
}
