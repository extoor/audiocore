//! DST (Direct Stream Transfer, ISO/IEC 14496-3 subpart 10): the lossless compression of
//! DSD that SACDs and DSDIFF files (`CMPR` "DST ") use. Our own decoder, after the
//! standard's description of the frame: segments of the channels, each with its
//! prediction filter (a FIR of up to 128 taps over the last bits) and its probability
//! table, the residual bits arithmetic coded with the probability the prediction's size
//! picks. A frame (1/75 s) depends on no other: a seek starts at any frame.
//!
//! Checked against the reference outputs of the conformance streams of ISO/IEC 14496-26
//! (every one of them, bit for bit: `examples/dst_compare.rs`).

/// Frames a second (a DST frame is 588 bits a channel for each 44.1 kHz of the DSD rate).
pub const FRAMES_PER_SECOND: u32 = 75;
/// Channels a DST stream may have.
pub const MAX_CHANNELS: usize = 6;

const MAX_F_SEGMENTS: usize = 4;
const MAX_P_SEGMENTS: usize = 8;
const MIN_F_SEGMENT: usize = 1024;
/// Room for the segments of a channel: the lengths read, and the last one.
const SEGS: usize = MAX_P_SEGMENTS + 1;
const MIN_P_SEGMENT: usize = 32;
/// The arithmetic coder's register (12 bits) and the probabilities' bits (8).
const A_BITS: u32 = 12;
const P_BITS: u32 = 8;
/// A probability table's longest (64 entries), a filter's longest (128 taps).
const P_MAX: usize = 64;
const TAPS: usize = 128;

/// The ways the coefficients of filters and probability tables are predicted from the
/// last ones (eighths), per method.
const FILTER_METHODS: [&[i32]; 3] = [&[-8], &[-16, 8], &[-9, -5, 6]];
const TABLE_METHODS: [&[i32]; 3] = [&[-8], &[-16, 8], &[-24, 24, -8]];

/// What the bits of a frame said wrong (the frame is then silence).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bad;

type Result<T> = core::result::Result<T, Bad>;

struct Bits<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next bit; past the end, zeros (the arithmetic coder reads on into them).
    fn bit(&mut self) -> u32 {
        let v = self
            .b
            .get(self.at / 8)
            .map_or(0, |x| u32::from(x >> (7 - self.at % 8)) & 1);
        self.at += 1;
        v
    }

    /// `n` bits, the first the highest; past the end of the frame: wrong.
    fn get(&mut self, n: usize) -> Result<u32> {
        if self.at + n > self.b.len() * 8 {
            return Err(Bad);
        }
        Ok((0..n).fold(0, |v, _| v << 1 | self.bit()))
    }

    fn signed(&mut self, n: usize) -> Result<i32> {
        let v = self.get(n)? as i32;
        Ok(v - ((v >> (n - 1)) << n))
    }

    /// A Rice code: a unary run of zeros, `m` low bits, a sign if not zero.
    fn rice(&mut self, m: usize) -> Result<i32> {
        let mut run = 0i32;
        while self.get(1)? == 0 {
            run += 1;
            if run > 1 << 16 {
                return Err(Bad);
            }
        }
        let n = (run << m) + self.get(m)? as i32;
        Ok(if n != 0 && self.get(1)? == 1 { -n } else { n })
    }
}

/// Bits to write numbers up to `x`: the smallest `y` with `2^y > x`.
fn bits_for(x: usize) -> usize {
    (usize::BITS - x.leading_zeros()) as usize
}

/// How a frame's bits of each channel are split into segments and which table (filter
/// or probability table) each segment uses.
#[derive(Clone, Default)]
struct Segments {
    /// Per channel: the segments' ends in bits (the last one the frame's end) and tables.
    ends: [[usize; SEGS]; MAX_CHANNELS],
    tables: [[u8; SEGS]; MAX_CHANNELS],
    count: [usize; MAX_CHANNELS],
}

/// The arithmetic decoder (12-bit register, 8-bit probabilities), reading the frame's
/// bits from `at` on (past its end: zeros).
struct Arith<'a> {
    a: u32,
    c: u32,
    b: &'a [u8],
    /// The next bits, the first the highest, `left` of them.
    window: u64,
    left: u32,
    at: usize,
}

impl<'a> Arith<'a> {
    fn new(b: &'a [u8], at: usize) -> Self {
        let mut ac = Self {
            a: (1 << A_BITS) - 1,
            c: 0,
            b,
            window: 0,
            left: 0,
            at: at / 8,
        };
        // the bits of the first byte already read
        ac.refill();
        let skip = (at % 8) as u32;
        ac.window <<= skip;
        ac.left -= skip;
        ac.c = ac.take(A_BITS);
        ac
    }

    fn resume(b: &'a [u8], s: Saved) -> Self {
        Self {
            a: s.a,
            c: s.c,
            b,
            window: s.window,
            left: s.left,
            at: s.at,
        }
    }

    fn save(&self) -> Saved {
        Saved {
            a: self.a,
            c: self.c,
            window: self.window,
            left: self.left,
            at: self.at,
        }
    }

    fn refill(&mut self) {
        // four bytes at once, if the frame has them
        if let Some(b) = self.b.get(self.at..self.at + 4) {
            let w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            self.window |= u64::from(w) << (32 - self.left);
            self.left += 32;
            self.at += 4;
            return;
        }
        while self.left <= 56 {
            let byte = self.b.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.window |= u64::from(byte) << (56 - self.left);
            self.left += 8;
        }
    }

    /// The next `n` bits (at most 12).
    #[inline]
    fn take(&mut self, n: u32) -> u32 {
        if self.left < 12 {
            self.refill();
        }
        let v = (self.window >> 52 >> (12 - n)) as u32 & ((1 << n) - 1);
        self.window <<= n;
        self.left -= n;
        v
    }

    /// One bit, `p` its chance (of 256) of being 0.
    #[inline]
    fn bit(&mut self, p: u32) -> u32 {
        let ap = ((self.a >> P_BITS) | ((self.a >> (P_BITS - 1)) & 1)) * p;
        let h = self.a - ap;
        if self.c >= h {
            self.c -= h;
            self.a = ap;
            if self.a < 1 << (A_BITS - 1) {
                self.renorm();
            }
            0
        } else {
            self.a = h;
            if self.a < 1 << (A_BITS - 1) {
                self.renorm();
            }
            1
        }
    }

    #[inline]
    fn renorm(&mut self) {
        // to 12 bits again: a is at least 1
        let n = self.a.leading_zeros() - (32 - A_BITS);
        self.a <<= n;
        self.c = self.c << n | self.take(n);
    }
}

/// The arithmetic decoder between calls.
#[derive(Clone, Copy, Default)]
struct Saved {
    a: u32,
    c: u32,
    window: u64,
    left: u32,
    at: usize,
}

/// What the frame being decoded is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// DST coded.
    Coded,
    /// DSD bytes as they are (after a byte of flags).
    Plain,
    /// Wrong bits: silence.
    Bad,
}

/// A DST decoder for one stream (its channels and rate).
pub struct Dst {
    channels: usize,
    /// Bytes of a channel in a frame (and bits: eight times).
    bytes: usize,
    f_seg: Segments,
    p_seg: Segments,
    /// The filters' taps and the lookup of 8 taps at a time: `[filter][tap / 8][8 bits]`.
    order: Vec<usize>,
    coefs: Vec<[i32; TAPS]>,
    lookup: Vec<[[i16; 256]; 16]>,
    p_len: Vec<usize>,
    probs: Vec<[u32; P_MAX]>,
    half: [bool; MAX_CHANNELS],
    /// The frame being decoded: its bytes, what it is, the bytes of a channel given; the
    /// coder, each channel's last 128 bits (the newest lowest) and segments.
    data: Vec<u8>,
    mode: Mode,
    given: usize,
    coder: Saved,
    status: [u128; MAX_CHANNELS],
    fs: [usize; MAX_CHANNELS],
    ps: [usize; MAX_CHANNELS],
}

impl Dst {
    /// For `channels` (1 to 6) at `dsd_rate` (a multiple of 44.1 kHz × 8, at least DSD64);
    /// `None` otherwise.
    pub fn new(channels: usize, dsd_rate: u32) -> Option<Self> {
        if !(1..=MAX_CHANNELS).contains(&channels)
            || !dsd_rate.is_multiple_of(352_800)
            || !(2_822_400..=45_158_400).contains(&dsd_rate)
        {
            return None;
        }
        let bytes = (dsd_rate / FRAMES_PER_SECOND / 8) as usize;
        let tables = 2 * channels;
        Some(Self {
            channels,
            bytes,
            f_seg: Segments::default(),
            p_seg: Segments::default(),
            order: vec![0; tables],
            coefs: vec![[0; TAPS]; tables],
            lookup: vec![[[0; 256]; 16]; tables],
            p_len: vec![0; tables],
            probs: vec![[0; P_MAX]; tables],
            half: [false; MAX_CHANNELS],
            data: Vec::new(),
            mode: Mode::Bad,
            given: bytes,
            coder: Saved::default(),
            status: [0; MAX_CHANNELS],
            fs: [0; MAX_CHANNELS],
            ps: [0; MAX_CHANNELS],
        })
    }

    /// Bytes of a channel in a decoded frame.
    pub fn frame_bytes(&self) -> usize {
        self.bytes
    }

    /// One frame into `out` (`frame_bytes` × channels, bytes interleaved by channel, the
    /// first bit in time a byte's highest, as DSDIFF's). Wrong bits: the frame is DSD
    /// silence, `Err`.
    pub fn decode(&mut self, frame: &[u8], out: &mut [u8]) -> Result<()> {
        let n = self.bytes * self.channels;
        let out = out.get_mut(..n).ok_or(Bad)?;
        let r = self.start(frame);
        self.next(out);
        r
    }

    /// A frame to decode, with `next` (its head is read now: wrong bits, `Err`, and the
    /// frame is DSD silence).
    pub fn start(&mut self, frame: &[u8]) -> Result<()> {
        self.data.clear();
        self.data.extend_from_slice(frame);
        self.given = 0;
        self.mode = Mode::Bad;
        let mut r = Bits { b: frame, at: 0 };
        if r.get(1)? == 0 {
            // not coded: one bit not used, six of stuffing (zero), then the DSD bytes (a
            // short frame ends in silence)
            r.get(1)?;
            if r.get(6)? != 0 {
                return Err(Bad);
            }
            self.mode = Mode::Plain;
            return Ok(());
        }
        self.header(&mut r)?;
        self.build();
        // the coded bits start with a 0 (a frame may end before: all zeros then)
        if r.bit() != 0 {
            return Err(Bad);
        }
        let mut ac = Arith::new(frame, r.at);
        // a first bit, coded with a chance from the first filter's first tap: not used
        ac.bit(reverse7(self.coefs[0][0]));
        self.coder = ac.save();
        self.status = [0xAAAA_AAAA_AAAA_AAAA_AAAA_AAAA_AAAA_AAAAu128; MAX_CHANNELS];
        self.fs = [0; MAX_CHANNELS];
        self.ps = [0; MAX_CHANNELS];
        self.mode = Mode::Coded;
        Ok(())
    }

    /// Bytes of a channel of the frame not decoded yet.
    pub fn left(&self) -> usize {
        self.bytes - self.given
    }

    /// The frame's next bytes into `out` (interleaved, as many whole bytes of each
    /// channel as fit, at most `left`); returns the bytes of a channel.
    pub fn next(&mut self, out: &mut [u8]) -> usize {
        let ch = self.channels;
        let n = (out.len() / ch).min(self.left());
        let out = &mut out[..n * ch];
        match self.mode {
            Mode::Plain => {
                let raw = self.data.get(1 + self.given * ch..).unwrap_or(&[]);
                let k = raw.len().min(out.len());
                out[..k].copy_from_slice(&raw[..k]);
                out[k..].fill(0x69);
            }
            Mode::Bad => out.fill(0x69),
            Mode::Coded => match ch {
                1 => self.run::<1>(out, n),
                2 => self.run::<2>(out, n),
                3 => self.run::<3>(out, n),
                4 => self.run::<4>(out, n),
                5 => self.run::<5>(out, n),
                _ => self.run::<6>(out, n),
            },
        }
        self.given += n;
        n
    }

    /// Segmentation, mapping, the half probabilities, the filters and the tables.
    fn header(&mut self, r: &mut Bits) -> Result<()> {
        let (ch, len) = (self.channels, self.bytes);
        let p_same_seg = r.get(1)? == 1;
        self.f_seg = segments(r, ch, len, MAX_F_SEGMENTS, MIN_F_SEGMENT)?;
        self.p_seg = if p_same_seg {
            let s = self.f_seg.clone();
            for c in 0..ch {
                // the probability segments as the filters', each long enough for theirs
                let mut from = 0;
                for &end in &s.ends[c][..s.count[c]] {
                    if end - from < MIN_P_SEGMENT {
                        return Err(Bad);
                    }
                    from = end;
                }
            }
            s
        } else {
            segments(r, ch, len, MAX_P_SEGMENTS, MIN_P_SEGMENT)?
        };
        let p_same_map = r.get(1)? == 1;
        let filters = mapping(r, &mut self.f_seg, ch)?;
        let tables = if p_same_map {
            if (0..ch).any(|c| self.p_seg.count[c] != self.f_seg.count[c]) {
                return Err(Bad);
            }
            self.p_seg.tables = self.f_seg.tables;
            filters
        } else {
            mapping(r, &mut self.p_seg, ch)?
        };
        if filters > 2 * ch || tables > 2 * ch {
            return Err(Bad);
        }
        for h in &mut self.half[..ch] {
            *h = r.get(1)? == 1;
        }
        for f in 0..filters {
            let order = r.get(7)? as usize + 1;
            self.order[f] = order;
            let coefs = &mut self.coefs[f];
            coefs.fill(0);
            if r.get(1)? == 0 {
                for c in coefs.iter_mut().take(order) {
                    *c = r.signed(9)?;
                }
            } else {
                let method = r.get(2)? as usize;
                let pred = FILTER_METHODS.get(method).ok_or(Bad)?;
                if pred.len() >= order {
                    return Err(Bad);
                }
                for c in coefs.iter_mut().take(pred.len()) {
                    *c = r.signed(9)?;
                }
                let m = r.get(3)? as usize;
                for i in pred.len()..order {
                    let x: i32 = pred
                        .iter()
                        .enumerate()
                        .map(|(k, &p)| p * coefs[i - k - 1])
                        .sum();
                    let v = unpredict(r.rice(m)?, x);
                    if !(-256..256).contains(&v) {
                        return Err(Bad);
                    }
                    coefs[i] = v;
                }
            }
        }
        for t in 0..tables {
            let len = r.get(6)? as usize + 1;
            self.p_len[t] = len;
            let p = &mut self.probs[t];
            if len == 1 {
                p[0] = 128;
                continue;
            }
            if r.get(1)? == 0 {
                for v in p.iter_mut().take(len) {
                    *v = r.get(7)? + 1;
                }
            } else {
                let method = r.get(2)? as usize;
                let pred = TABLE_METHODS.get(method).ok_or(Bad)?;
                if pred.len() >= len {
                    return Err(Bad);
                }
                for v in p.iter_mut().take(pred.len()) {
                    *v = r.get(7)? + 1;
                }
                let m = r.get(3)? as usize;
                for i in pred.len()..len {
                    let x: i32 = pred
                        .iter()
                        .enumerate()
                        .map(|(k, &c)| c * p[i - k - 1] as i32)
                        .sum();
                    let v = unpredict(r.rice(m)?, x);
                    if !(1..=128).contains(&v) {
                        return Err(Bad);
                    }
                    p[i] = v as u32;
                }
            }
        }
        self.lookup.truncate(filters.max(1));
        self.lookup.resize(filters.max(1), [[0; 256]; 16]);
        Ok(())
    }

    /// The filters' lookups: for 8 taps, the sum of ± each tap by the 8 bits (1: +).
    fn build(&mut self) {
        for (f, table) in self.lookup.iter_mut().enumerate() {
            let (order, coefs) = (self.order[f], &self.coefs[f]);
            for (j, t) in table.iter_mut().enumerate() {
                let taps = order.saturating_sub(j * 8).min(8);
                let c = &coefs[j * 8..j * 8 + 8];
                // all bits 0: minus every tap; each bit set adds twice its tap
                t[0] = -c[..taps].iter().sum::<i32>() as i16;
                for k in 1..256usize {
                    let low = k.trailing_zeros() as usize;
                    let add = if low < taps { 2 * c[low] } else { 0 };
                    t[k] = (i32::from(t[k & (k - 1)]) + add) as i16;
                }
            }
        }
    }

    /// `n` bytes of each channel of the arithmetic coded bits: each channel's bit by its
    /// prediction.
    fn run<const CH: usize>(&mut self, out: &mut [u8], n: usize) {
        let first = self.given * 8;
        let bits = first + n * 8;
        let mut ac = Arith::resume(&self.data, self.coder);
        let mut status: [u128; CH] = core::array::from_fn(|c| self.status[c]);
        let mut acc = [0u8; CH];
        // per channel: the segment the bit is in (filter, table)
        let (mut fs, mut ps): ([usize; CH], [usize; CH]) = (
            core::array::from_fn(|c| self.fs[c]),
            core::array::from_fn(|c| self.ps[c]),
        );
        let mut filter = [&self.lookup[0]; CH];
        let mut table: [&[u32]; CH] = [&self.probs[0][..1]; CH];
        // the bits with the half probability (all 128) first
        let half: [usize; CH] = core::array::from_fn(|c| {
            if self.half[c] {
                self.order[usize::from(self.f_seg.tables[c][0])]
            } else {
                0
            }
        });
        const HALF: [u32; 1] = [128];
        let mut i = first;
        while i < bits {
            // a run of bits in which no channel changes its filter or table
            let mut end = bits;
            for c in 0..CH {
                while i >= self.f_seg.ends[c][fs[c]] {
                    fs[c] += 1;
                }
                while i >= self.p_seg.ends[c][ps[c]] {
                    ps[c] += 1;
                }
                filter[c] = &self.lookup[usize::from(self.f_seg.tables[c][fs[c]])];
                let t = usize::from(self.p_seg.tables[c][ps[c]]);
                table[c] = if i < half[c] {
                    &HALF
                } else {
                    &self.probs[t][..self.p_len[t]]
                };
                end = end
                    .min(self.f_seg.ends[c][fs[c]])
                    .min(self.p_seg.ends[c][ps[c]]);
                if i < half[c] {
                    end = end.min(half[c]);
                }
            }
            for i in i..end {
                for c in 0..CH {
                    let s = status[c].to_le_bytes();
                    let f = filter[c];
                    let mut sum = [0i16; 4];
                    for k in 0..16 {
                        sum[k & 3] = sum[k & 3].wrapping_add(f[k][usize::from(s[k])]);
                    }
                    let predict = sum[0]
                        .wrapping_add(sum[1])
                        .wrapping_add(sum[2].wrapping_add(sum[3]));
                    let t = table[c];
                    let p = t[usize::from(predict.unsigned_abs() >> 3).min(t.len() - 1)];
                    let v = (u32::from(predict as u16 >> 15) ^ ac.bit(p)) & 1;
                    acc[c] = acc[c] << 1 | v as u8;
                    status[c] = status[c] << 1 | u128::from(v);
                }
                if i % 8 == 7 {
                    out[(i - first) / 8 * CH..][..CH].copy_from_slice(&acc);
                }
            }
            i = end;
        }
        self.coder = ac.save();
        self.status[..CH].copy_from_slice(&status);
        self.fs[..CH].copy_from_slice(&fs);
        self.ps[..CH].copy_from_slice(&ps);
    }
}

/// A coefficient from its Rice-coded residual and the prediction `x` (eighths).
fn unpredict(r: i32, x: i32) -> i32 {
    if x >= 0 {
        r - (x + 4) / 8
    } else {
        r + (-x + 3) / 8
    }
}

/// The chance of the first bit: the 7 low bits of a tap, reversed, plus one.
fn reverse7(c: i32) -> u32 {
    let v = (c & 127) as u32;
    (v.reverse_bits() >> 25) + 1
}

/// The segments of each channel (a frame of `len` bytes a channel): their lengths, in a
/// resolution read once, the last running to the frame's end.
fn segments(r: &mut Bits, ch: usize, len: usize, max: usize, min: usize) -> Result<Segments> {
    let mut s = Segments::default();
    let bits = len * 8;
    let mut resolution = 0usize;
    let all = r.get(1)? == 1;
    for c in 0..if all { 1 } else { ch } {
        let (mut n, mut defined, mut room) = (0usize, 0usize, len - min / 8);
        while r.get(1)? == 0 {
            if n >= max {
                return Err(Bad);
            }
            if resolution == 0 {
                resolution = r.get(bits_for(len - min / 8))? as usize;
                if resolution == 0 || resolution > len - min / 8 {
                    return Err(Bad);
                }
            }
            let l = r.get(bits_for(room / resolution))? as usize * resolution;
            if l * 8 < min || l * 8 + defined + min > bits {
                return Err(Bad);
            }
            defined += l * 8;
            room -= l;
            s.ends[c][n] = defined;
            n += 1;
        }
        s.ends[c][n] = bits;
        s.count[c] = n + 1;
    }
    if all {
        for c in 1..ch {
            s.ends[c] = s.ends[0];
            s.count[c] = s.count[0];
        }
    }
    Ok(s)
}

/// Which table each segment uses (numbered in order of first use); the tables' count.
fn mapping(r: &mut Bits, s: &mut Segments, ch: usize) -> Result<usize> {
    let mut count = 1usize;
    let mut next = |r: &mut Bits| -> Result<u8> {
        let v = r.get(bits_for(count))? as usize;
        if v == count {
            count += 1;
        } else if v > count {
            return Err(Bad);
        }
        Ok(v as u8)
    };
    s.tables[0][0] = 0;
    if r.get(1)? == 1 {
        for seg in 1..s.count[0] {
            s.tables[0][seg] = next(r)?;
        }
        for c in 1..ch {
            if s.count[c] != s.count[0] {
                return Err(Bad);
            }
            s.tables[c] = s.tables[0];
        }
    } else {
        for c in 0..ch {
            for seg in 0..s.count[c] {
                if c > 0 || seg > 0 {
                    s.tables[c][seg] = next(r)?;
                }
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_of_seven_bits() {
        assert_eq!(reverse7(0), 1);
        assert_eq!(reverse7(1), 65);
        assert_eq!(reverse7(127), 128);
        assert_eq!(reverse7(-1), 128);
        assert_eq!(reverse7(64), 2);
    }

    #[test]
    fn widths() {
        assert_eq!(
            (bits_for(0), bits_for(1), bits_for(2), bits_for(4095)),
            (0, 1, 2, 12)
        );
    }

    #[test]
    fn lookup_is_the_sum_of_signed_taps() {
        let mut d = Dst::new(2, 2_822_400).unwrap();
        d.order[0] = 11;
        for (i, c) in d.coefs[0].iter_mut().enumerate() {
            *c = if i < 11 { i as i32 * 7 - 30 } else { 99 };
        }
        d.build();
        for j in 0..2 {
            for k in 0..256 {
                let want: i32 = (0..8)
                    .filter(|l| j * 8 + l < 11)
                    .map(|l| if k >> l & 1 == 1 { 1 } else { -1 } * d.coefs[0][j * 8 + l])
                    .sum();
                assert_eq!(i32::from(d.lookup[0][j][k]), want);
            }
        }
        assert!(d.lookup[0][5].iter().all(|&v| v == 0));
    }

    /// Damaged frames: silence and an error, never a panic.
    #[test]
    fn damaged_frames() {
        let mut d = Dst::new(2, 2_822_400).unwrap();
        let mut out = vec![0u8; d.frame_bytes() * 2];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for len in [0usize, 1, 2, 7, 100, 3000, 9000] {
            for _ in 0..50 {
                let f: Vec<u8> = (0..len)
                    .map(|i| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        if i == 0 {
                            seed as u8 | 0x80
                        } else {
                            seed as u8
                        }
                    })
                    .collect();
                if d.decode(&f, &mut out).is_err() {
                    assert!(out.iter().all(|&b| b == 0x69));
                }
            }
        }
        assert!(Dst::new(7, 2_822_400).is_none() && Dst::new(2, 44_100).is_none());
    }
}
