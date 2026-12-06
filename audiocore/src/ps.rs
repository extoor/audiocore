//! Parametric stereo (ISO/IEC 14496-3 8.6.4), HE-AAC v2: the stereo picture of a mono
//! SBR channel put back from intensity and coherence differences sent per band.
//!
//! The baseline decoder: 20 stereo bands (parameters of 10 and 34 bands mapped onto
//! them), without phase (IPD/OPD, an extension, read through). The QMF bands 0–2 are
//! split by hybrid filters into 10 narrower ones; a decorrelated copy of the channel
//! comes from all-pass filters (and plain delays above), ducked at transients; each band
//! is mixed into left and right by a 2×2 matrix, interpolated over the envelopes.

use crate::aac::Bits;
use crate::sbr::huff;
use crate::sbr_tables::{ICC_F, ICC_T, IID_F, IID_FINE_F, IID_FINE_T, IID_T};
use std::f64::consts::{PI, SQRT_2};

type C = [f32; 2];

const SLOTS: usize = 32;
/// The hybrid bands: 10 from the QMF bands 0–2, then the QMF bands 3–63.
const BANDS: usize = 71;
/// The stereo bands.
const PARS: usize = 20;
/// Parameters of a band set read: up to 34.
const READ: usize = 34;
/// Envelopes: up to 4 read and one made up to the frame's end.
const MAX_ENV: usize = 5;
/// The bands decorrelated by all-pass filters; below `SHORT` the rest by a delay of 14
/// slots, above it by one slot.
const ALLPASS: usize = 30;
const SHORT: usize = 42;
const DELAY: usize = 14;
/// The all-pass filters' links: delays of 3, 4 and 5 slots.
const LINKS: usize = 3;
const AP: usize = SLOTS + 5;
/// The hybrid filters' history: the 13-tap filters reach 6 slots each way.
const HIST: usize = 6;

/// The stereo band of each hybrid band.
const K_TO_I: [u8; BANDS] = k_to_i();

const fn k_to_i() -> [u8; BANDS] {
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

/// The intensity differences, dB: coarse (−7…7) and fine (−15…15).
const IID_DB: [i8; 15] = [-25, -18, -14, -10, -7, -4, -2, 0, 2, 4, 7, 10, 14, 18, 25];
const IID_FINE_DB: [i8; 31] = [
    -50, -45, -40, -35, -30, -25, -22, -19, -16, -13, -10, -8, -6, -4, -2, 0, 2, 4, 6, 8, 10, 13,
    16, 19, 22, 25, 30, 35, 40, 45, 50,
];
/// The coherences.
const ICC: [f64; 8] = [1.0, 0.937, 0.84118, 0.60092, 0.36764, 0.0, -0.589, -1.0];

/// The prototypes of the hybrid filters (13 taps, symmetric: the first 7): 8 bands and 2.
const PROTO8: [f64; 7] = [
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

/// The all-pass filters: the gains of the links, the fractional delays (QMF bands) of
/// the links and of the whole.
const AP_GAIN: [f32; LINKS] = [0.651_439_1, 0.564_718_1, 0.489_541_7];
const AP_FRACT: [f64; LINKS] = [0.43, 0.75, 0.347];
const FRACT: f64 = 0.39;

/// The parametric stereo of a mono SBR channel.
pub struct Ps {
    /// A header came, and no error since: the parameters hold.
    pub start: bool,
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
    envs: usize,
    border: [i32; MAX_ENV + 1],
    iid: [[i8; READ]; MAX_ENV],
    icc: [[i8; READ]; MAX_ENV],
    // the processing
    /// The last frame's last slots of the QMF bands 0–2 (the hybrid filters' history).
    hist: [[C; HIST]; 3],
    /// The mixing matrix the last frame ended with (h11, h12, h21, h22 by stereo band).
    h: [[f32; 4]; PARS],
    peak: [f32; PARS],
    smooth: [f32; PARS],
    diff: [f32; PARS],
    delay: Box<[[C; DELAY + SLOTS]; BANDS]>,
    ap: Box<[[[C; AP]; LINKS]; ALLPASS]>,
    phi: [C; ALLPASS],
    fract: [[C; LINKS]; ALLPASS],
    /// The 8-band hybrid filters: [band][tap].
    f8: [[C; 7]; 8],
    /// The mixing matrices by intensity (coarse, then fine) and coherence: R_A and R_B.
    ha: Box<[[[f32; 4]; 8]; 46]>,
    hb: Box<[[[f32; 4]; 8]; 46]>,
    /// The channel and its decorrelated copy in the hybrid bands: [band][slot].
    s: Box<[[C; SLOTS]; BANDS]>,
    d: Box<[[C; SLOTS]; BANDS]>,
}

impl Ps {
    pub fn new() -> Self {
        let cis = |a: f64| [a.cos() as f32, a.sin() as f32];
        let mut phi = [[0f32; 2]; ALLPASS];
        let mut fract = [[[0f32; 2]; LINKS]; ALLPASS];
        for k in 0..ALLPASS {
            let f = if k < 10 {
                [-3.0, -1.0, 1.0, 3.0, 5.0, 7.0, 10.0, 14.0, 18.0, 22.0][k] / 8.0
            } else {
                k as f64 - 6.5
            };
            phi[k] = cis(-PI * FRACT * f);
            for m in 0..LINKS {
                fract[k][m] = cis(-PI * AP_FRACT[m] * f);
            }
        }
        let mut f8 = [[[0f32; 2]; 7]; 8];
        for (q, f) in f8.iter_mut().enumerate() {
            for (n, t) in f.iter_mut().enumerate() {
                let a = 2.0 * PI * (q as f64 + 0.5) * (n as f64 - 6.0) / 8.0;
                *t = [(PROTO8[n] * a.cos()) as f32, (-PROTO8[n] * a.sin()) as f32];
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
        Self {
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
            envs: 0,
            border: [0; MAX_ENV + 1],
            iid: [[0; READ]; MAX_ENV],
            icc: [[0; READ]; MAX_ENV],
            hist: [[[0.0; 2]; HIST]; 3],
            h: [[0.0; 4]; PARS],
            peak: [0.0; PARS],
            smooth: [0.0; PARS],
            diff: [0.0; PARS],
            delay: Box::new([[[0.0; 2]; DELAY + SLOTS]; BANDS]),
            ap: Box::new([[[[0.0; 2]; AP]; LINKS]; ALLPASS]),
            phi,
            fract,
            f8,
            ha,
            hb,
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
        let envs = [[0, 1, 2, 4], [1, 2, 3, 4]][class as usize][r.read(2) as usize];
        self.envs = envs;
        self.border[0] = -1;
        for e in 1..=envs {
            self.border[e] = if class {
                r.read(5) as i32
            } else {
                ((e * SLOTS) >> envs.trailing_zeros()) as i32 - 1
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
            // the phase differences (IPD/OPD) and the rest: not used by the baseline
            let mut count = r.read(4);
            if count == 15 {
                count += r.read(8);
            }
            r.skip(8 * count);
        }
        // an envelope more to the frame's end: the last one's values (or the last frame's)
        if envs == 0 || self.border[envs] < SLOTS as i32 - 1 {
            let source = if envs > 0 { envs } else { old };
            if source > 0 && source - 1 != envs {
                self.iid[envs] = self.iid[source - 1];
                self.icc[envs] = self.icc[source - 1];
            }
            self.envs = envs + 1;
            self.border[envs + 1] = SLOTS as i32 - 1;
        }
        if header {
            self.start = true;
        }
        Ok(())
    }

    /// Puts the stereo back on a frame: `x` is the channel's 32 QMF slots (out: the
    /// left side), `tail` the next 6 slots of its QMF bands 0–2, `top` the top of the
    /// SBR range (kx + M); `y` gets the right side.
    pub fn apply(
        &mut self,
        x: &mut [[C; 64]; SLOTS],
        tail: &[[C; HIST]; 3],
        top: usize,
        y: &mut [[C; 64]; SLOTS],
    ) {
        let top = (top + 7).min(BANDS);
        for d in &mut self.delay[top..] {
            *d = [[0.0; 2]; DELAY + SLOTS];
        }
        if top < ALLPASS {
            for a in &mut self.ap[top..] {
                *a = [[[0.0; 2]; AP]; LINKS];
            }
        }
        self.analysis(x, tail);
        self.decorrelate();
        self.mix();
        synthesis(&self.s, x);
        synthesis(&self.d, y);
    }

    /// The hybrid analysis: QMF band 0 into 8 bands (6 kept: the outer pairs added),
    /// bands 1 and 2 into 2 each.
    fn analysis(&mut self, x: &[[C; 64]; SLOTS], tail: &[[C; HIST]; 3]) {
        let s = &mut self.s;
        for b in 0..3 {
            let mut v = [[0f32; 2]; HIST + SLOTS + HIST];
            v[..HIST].copy_from_slice(&self.hist[b]);
            for l in 0..SLOTS {
                v[HIST + l] = x[l][b];
            }
            v[HIST + SLOTS..].copy_from_slice(&tail[b]);
            self.hist[b].copy_from_slice(&v[SLOTS..SLOTS + HIST]);
            for l in 0..SLOTS {
                let w = &v[l..l + 13];
                if b == 0 {
                    let mut t = [[0f32; 2]; 8];
                    for (q, f) in self.f8.iter().enumerate() {
                        let mut re = f[6][0] * w[6][0];
                        let mut im = f[6][0] * w[6][1];
                        for j in 0..6 {
                            let (a, c) = (w[j], w[12 - j]);
                            re += f[j][0] * (a[0] + c[0]) - f[j][1] * (a[1] - c[1]);
                            im += f[j][0] * (a[1] + c[1]) + f[j][1] * (a[0] - c[0]);
                        }
                        t[q] = [re, im];
                    }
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
        for k in 3..64 {
            for l in 0..SLOTS {
                s[k + 7][l] = x[l][k];
            }
        }
    }

    /// The decorrelated copy: transient detection by stereo band, then the all-pass
    /// filters or the delays.
    fn decorrelate(&mut self) {
        let mut power = [[0f32; SLOTS]; PARS];
        for k in 0..BANDS {
            let p = &mut power[K_TO_I[k] as usize];
            for (p, v) in p.iter_mut().zip(&self.s[k]) {
                *p += v[0] * v[0] + v[1] * v[1];
            }
        }
        let mut gain = [[0f32; SLOTS]; PARS];
        for i in 0..PARS {
            for n in 0..SLOTS {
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
        for k in 0..BANDS {
            let g = &gain[K_TO_I[k] as usize];
            let delay = &mut self.delay[k];
            delay.copy_within(SLOTS..SLOTS + DELAY, 0);
            delay[DELAY..].copy_from_slice(&self.s[k]);
            let out = &mut self.d[k];
            if k < ALLPASS {
                let slope = (1.0 - 0.05 * (k as f32 - 10.0)).clamp(0.0, 1.0);
                let ag = AP_GAIN.map(|a| a * slope);
                let (phi, fract) = (self.phi[k], self.fract[k]);
                let ap = &mut self.ap[k];
                for a in ap.iter_mut() {
                    a.copy_within(SLOTS..AP, 0);
                }
                for n in 0..SLOTS {
                    let v = delay[DELAY - 2 + n];
                    let mut re = v[0] * phi[0] - v[1] * phi[1];
                    let mut im = v[0] * phi[1] + v[1] * phi[0];
                    for m in 0..LINKS {
                        let (a_re, a_im) = (ag[m] * re, ag[m] * im);
                        let link = ap[m][n + 2 - m];
                        let q = fract[m];
                        let (apd_re, apd_im) = (re, im);
                        re = link[0] * q[0] - link[1] * q[1] - a_re;
                        im = link[0] * q[1] + link[1] * q[0] - a_im;
                        ap[m][n + 5] = [apd_re + ag[m] * re, apd_im + ag[m] * im];
                    }
                    out[n] = [g[n] * re, g[n] * im];
                }
            } else {
                let at = if k < SHORT { 0 } else { DELAY - 1 };
                for n in 0..SLOTS {
                    let v = delay[at + n];
                    out[n] = [g[n] * v[0], g[n] * v[1]];
                }
            }
        }
    }

    /// Mixes the channel and its copy into left (`s`) and right (`d`), the matrix moving
    /// over each envelope from the last one's to its own.
    fn mix(&mut self) {
        let table = if self.icc_mode < 3 {
            &self.ha
        } else {
            &self.hb
        };
        let fine = usize::from(self.fine);
        for e in 0..self.envs {
            let iid = map20(&self.iid[e], self.nr_iid);
            let icc = map20(&self.icc[e], self.nr_icc);
            let mut h = [[0f32; 4]; PARS];
            for b in 0..PARS {
                let i = (i32::from(iid[b]) + 7 + 23 * fine as i32).clamp(0, 45) as usize;
                h[b] = table[i][icc[b].clamp(0, 7) as usize];
            }
            let (start, stop) = (self.border[e], self.border[e + 1]);
            let width = 1.0 / (stop - start).max(1) as f32;
            let slots = (start + 1).max(0) as usize..(stop + 1).clamp(0, SLOTS as i32) as usize;
            for k in 0..BANDS {
                let b = K_TO_I[k] as usize;
                let mut v = self.h[b];
                let step: [f32; 4] = std::array::from_fn(|j| (h[b][j] - v[j]) * width);
                for n in slots.clone() {
                    for j in 0..4 {
                        v[j] += step[j];
                    }
                    let (l, r) = (self.s[k][n], self.d[k][n]);
                    self.s[k][n] = [v[0] * l[0] + v[2] * r[0], v[0] * l[1] + v[2] * r[1]];
                    self.d[k][n] = [v[1] * l[0] + v[3] * r[0], v[1] * l[1] + v[3] * r[1]];
                }
            }
            self.h = h;
        }
    }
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

/// Parameters of 10, 20 or 34 bands as 20.
fn map20(p: &[i8; READ], n: usize) -> [i8; PARS] {
    let mut m = [0i8; PARS];
    match n {
        10 => {
            for b in 0..PARS {
                m[b] = p[b / 2];
            }
        }
        34 => {
            let p = p.map(i32::from);
            let v = [
                (2 * p[0] + p[1]) / 3,
                (p[1] + 2 * p[2]) / 3,
                (2 * p[3] + p[4]) / 3,
                (p[4] + 2 * p[5]) / 3,
                (p[6] + p[7]) / 2,
                (p[8] + p[9]) / 2,
                p[10],
                p[11],
                (p[12] + p[13]) / 2,
                (p[14] + p[15]) / 2,
                p[16],
                p[17],
                p[18],
                p[19],
                (p[20] + p[21]) / 2,
                (p[22] + p[23]) / 2,
                (p[24] + p[25]) / 2,
                (p[26] + p[27]) / 2,
                (p[28] + p[29] + p[30] + p[31]) / 4,
                (p[32] + p[33]) / 2,
            ];
            for b in 0..PARS {
                m[b] = v[b] as i8;
            }
        }
        _ => m.copy_from_slice(&p[..PARS]),
    }
    m
}

/// The hybrid synthesis: the subbands of QMF bands 0–2 added back.
fn synthesis(s: &[[C; SLOTS]; BANDS], x: &mut [[C; 64]; SLOTS]) {
    for (l, x) in x.iter_mut().enumerate() {
        for c in 0..2 {
            x[0][c] = s[0][l][c] + s[1][l][c] + s[2][l][c] + s[3][l][c] + s[4][l][c] + s[5][l][c];
            x[1][c] = s[6][l][c] + s[7][l][c];
            x[2][c] = s[8][l][c] + s[9][l][c];
        }
        for k in 3..64 {
            x[k] = s[k + 7][l];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trees_are_complete() {
        for tree in [&IID_T[..], &IID_F, &IID_FINE_T, &IID_FINE_F, &ICC_T, &ICC_F] {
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
    fn the_bands_map_in_order() {
        assert_eq!(K_TO_I[10], 8);
        assert_eq!(K_TO_I[BANDS - 1], 19);
        assert!(
            K_TO_I[10..]
                .windows(2)
                .all(|w| w[1] == w[0] || w[1] == w[0] + 1)
        );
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
        assert!(near(ps.phi[2], q15(0x7E80_EC79)));
        assert!(near(ps.phi[0], q15(0x72BA_38C3)));
        assert!(near(ps.phi[10], q15(0xCB54_74A9)));
        for (m, w) in [0x0203_7FFC, 0xCF04_89BE, 0x9BFB_4FE0]
            .into_iter()
            .enumerate()
        {
            assert!(near(ps.fract[10][m], q15(w)));
        }
    }
}
