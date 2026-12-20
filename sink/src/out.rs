//! The engine's sound in the device's sample format, bit for bit.
//!
//! PCM: the engine gives float32 in −1..1, a `bits`-bit integer sample divided by
//! 2^(bits−1) — exact up to 24 bits, so multiplying back gives the very integer; it goes
//! into the device's format left-aligned (the low bits zero), never narrower than it is.
//!
//! DSD: bytes of the left and right channel in turn, the first bit in time a byte's
//! highest. Native: grouped by the format's width (`DSD_U8`, `_U16`, `_U32`), a group's
//! first byte the most significant (`_BE` as is, `_LE` the group reversed). DoP (DSD over
//! PCM, v1.1): two bytes a channel in a 24-bit sample under a marker byte, 0x05 and 0xFA
//! in turn, at the DSD rate / 16.

use crate::format::Format;
use audiocore::resample::{Quality, Resampler};

/// PCM at a rate the device does not take, resampled to one it does (the engine's
/// resampler, `audiocore::resample`: windowed sinc at the ratio's exact phases, f64; the
/// best quality by default) — not bit for bit. The output goes to the device's integers
/// from f64 with TPDF dither (the difference of two uniform values of one LSB) at 16 and
/// 24 bits, none at 32. Output frame k is input time k × from / to: no delay to count.
pub struct Resampled {
    rs: Resampler,
    pub from: u32,
    pub to: u32,
    buf: Vec<f64>,
    /// The dither's generator (xorshift64*).
    seed: u64,
}

impl Resampled {
    pub fn new(from: u32, to: u32, quality: Quality) -> Self {
        Self {
            rs: Resampler::with(from, to, quality),
            from,
            to,
            buf: vec![0.0; 2 * 4096],
            seed: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn quality(&self) -> Quality {
        self.rs.quality()
    }

    /// Interleaved stereo frames in; what they let be made out, in `format`, onto `dst`
    /// (the filter waits for the input its taps reach ahead).
    pub fn put(&mut self, src: &[f32], format: Format, dst: &mut Vec<u8>) {
        self.rs.push(src);
        self.drain(format, dst);
    }

    /// No more input: the last frames.
    pub fn finish(&mut self, format: Format, dst: &mut Vec<u8>) {
        self.rs.finish();
        self.drain(format, dst);
    }

    fn drain(&mut self, format: Format, dst: &mut Vec<u8>) {
        let width = match format {
            Format::S16Le => 16,
            Format::S24Le | Format::S24_3Le => 24,
            _ => 32,
        };
        let full = (1i64 << (width - 1)) as f64;
        loop {
            let mut buf = std::mem::take(&mut self.buf);
            let n = self.rs.read64(&mut buf);
            for &x in &buf[..2 * n] {
                let d = if width < 32 { self.tpdf() } else { 0.0 };
                let v = (x * full + d).round().clamp(-full, full - 1.0) as i64 as i32;
                put_int(v, format, dst);
            }
            self.buf = buf;
            if n == 0 {
                break;
            }
        }
    }

    /// One LSB's TPDF dither.
    fn tpdf(&mut self) -> f64 {
        let mut next = || {
            self.seed ^= self.seed >> 12;
            self.seed ^= self.seed << 25;
            self.seed ^= self.seed >> 27;
            (self.seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
        };
        next() - next()
    }
}

/// A sample, left-aligned in the format's width already, as the device takes it.
fn put_int(v: i32, format: Format, dst: &mut Vec<u8>) {
    match format {
        Format::S16Le => dst.extend_from_slice(&(v as i16).to_le_bytes()),
        Format::S24_3Le => dst.extend_from_slice(&v.to_le_bytes()[..3]),
        // 24 bits in the low three bytes, sign-extended
        Format::S24Le | Format::S32Le => dst.extend_from_slice(&v.to_le_bytes()),
        _ => unreachable!("not a PCM format"),
    }
}

/// An integer sample of `bits` bits from the engine's float (exact up to 24 bits; clamped
/// at full scale).
fn int(x: f32, bits: u32) -> i32 {
    let full = (1i64 << (bits - 1)) as f64;
    let v = (f64::from(x) * full).round();
    v.clamp(-full, full - 1.0) as i32
}

/// Interleaved stereo float samples to the device's PCM format; `bits`: the source's
/// (0: lossy or floating point).
pub fn pcm(src: &[f32], bits: u32, format: Format, dst: &mut Vec<u8>) {
    let width = match format {
        Format::S16Le => 16,
        Format::S24Le | Format::S24_3Le => 24,
        _ => 32,
    };
    // the source's bits, left-aligned in the device's (a wider source is cut: the format
    // is picked so that it never is); a lossy or floating-point source (0): all the
    // device takes
    let keep = if bits == 0 { width } else { bits.min(width) };
    for &x in src {
        put_int(int(x, keep) << (width - keep), format, dst);
    }
}

/// DSD bytes (L, R in turn) to the device's format. `rest` keeps what does not make a
/// whole frame yet (put in front next time); `marker`: DoP's, carried on; `pcm`: the
/// filters making it PCM (for that DSD rate, PCM rate and filter), with their state.
pub struct Dsd {
    rest: Vec<u8>,
    marker: bool,
    pcm: Option<(u32, u32, audiocore::dsd::RawPcm)>,
    floats: Vec<f32>,
}

impl Dsd {
    pub fn new() -> Self {
        Self {
            rest: Vec::new(),
            marker: false,
            pcm: None,
            floats: Vec::new(),
        }
    }

    /// `src` (L, R bytes in turn) as `out` says: native, DoP or PCM (`out.dsd`).
    pub fn put(&mut self, src: &[u8], out: crate::device::Out, dst: &mut Vec<u8>) {
        if out.dsd == 0 {
            self.convert(src, out.format, out.dop, dst);
            return;
        }
        if self
            .pcm
            .as_ref()
            .is_none_or(|p| (p.0, p.1, p.2.filter()) != (out.dsd, out.rate, out.filter))
        {
            // the device's rate is one `device::pcm_rates` gave: always one the filters make
            let Some(p) = audiocore::dsd::RawPcm::with(out.dsd, out.rate, out.filter) else {
                return;
            };
            self.pcm = Some((out.dsd, out.rate, p));
        }
        let Some((.., p)) = &mut self.pcm else { return };
        self.floats.clear();
        p.push(src, &mut self.floats);
        // 24 bits: the filters' own noise is far below the last of them
        pcm(&self.floats, 24, out.format, dst);
    }

    /// Bytes of a channel a frame takes: the native format's width, 2 for DoP.
    pub fn group(format: Format, dop: bool) -> usize {
        if dop { 2 } else { format.bytes() }
    }

    /// `src` (L, R bytes in turn) to frames of `format` (native) or DoP in `format`
    /// (S32_LE, S24_LE, S24_3LE), appended to `dst`.
    pub fn convert(&mut self, src: &[u8], format: Format, dop: bool, dst: &mut Vec<u8>) {
        let g = Self::group(format, dop);
        self.rest.extend_from_slice(src);
        let whole = self.rest.len() / (2 * g) * (2 * g);
        for f in self.rest[..whole].chunks_exact(2 * g) {
            // a frame: g bytes of the left channel, g of the right (from L, R in turn)
            let ch = |c: usize, i: usize| f[2 * i + c];
            if dop {
                let m = if self.marker { 0xFA } else { 0x05 };
                self.marker = !self.marker;
                for c in 0..2 {
                    let (hi, lo) = (ch(c, 0), ch(c, 1));
                    match format {
                        Format::S24_3Le => dst.extend_from_slice(&[lo, hi, m]),
                        Format::S24Le => dst.extend_from_slice(&[
                            lo,
                            hi,
                            m,
                            if m & 0x80 != 0 { 0xFF } else { 0 },
                        ]),
                        _ => dst.extend_from_slice(&[0, lo, hi, m]),
                    }
                }
            } else {
                let le = matches!(format, Format::DsdU16Le | Format::DsdU32Le);
                for c in 0..2 {
                    if le {
                        dst.extend((0..g).rev().map(|i| ch(c, i)));
                    } else {
                        dst.extend((0..g).map(|i| ch(c, i)));
                    }
                }
            }
        }
        self.rest.drain(..whole);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone resampled to 16 and 24 bits: the error is the TPDF dither's and rounding's
    /// (a quarter of an LSB² in all: 87.3 dB below a half-scale sine at 16 bits, 135.4 at
    /// 24), not more and not less (no dither would be 4.8 dB less); silence stays within
    /// one LSB.
    #[test]
    fn resampled_with_tpdf_dither() {
        use std::f64::consts::PI;
        let frames = 48_000;
        let tone: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let v = (0.5 * (2.0 * PI * 1000.0 * f64::from(i) / 48_000.0).sin()) as f32;
                [v, v]
            })
            .collect();
        for (format, width, want) in [(Format::S16Le, 16, 87.3), (Format::S24Le, 24, 135.4)] {
            let mut r = Resampled::new(48_000, 44_100, Quality::Best);
            let mut b = Vec::new();
            r.put(&tone, format, &mut b);
            r.finish(format, &mut b);
            let step = format.bytes();
            let full = f64::from(1u32 << (width - 1));
            let got: Vec<f64> = b
                .chunks_exact(step)
                .map(|c| {
                    let v = match format {
                        Format::S16Le => i32::from(i16::from_le_bytes([c[0], c[1]])),
                        _ => i32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                    };
                    f64::from(v) / full
                })
                .collect();
            assert_eq!(got.len() / 2, 44_100);
            let (mut sig, mut err) = (0f64, 0f64);
            for i in 4410..39_690 {
                let want = 0.5 * (2.0 * PI * 1000.0 * i as f64 / 44_100.0).sin();
                sig += want * want;
                err += (got[2 * i] - want).powi(2);
            }
            let db = 10.0 * (sig / err).log10();
            assert!(
                (db - want).abs() < 0.5,
                "{width} bits: {db:.1} dB, want {want}"
            );

            let mut r = Resampled::new(48_000, 44_100, Quality::Best);
            let mut b = Vec::new();
            r.put(&vec![0.0; 2 * 4800], format, &mut b);
            r.finish(format, &mut b);
            let lsb = 1.0 / full;
            assert!(
                b.chunks_exact(step).all(|c| {
                    let v = match format {
                        Format::S16Le => i32::from(i16::from_le_bytes([c[0], c[1]])),
                        _ => i32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                    };
                    (f64::from(v) / full).abs() <= lsb
                }),
                "{width} bits: silence beyond one LSB"
            );
        }
    }

    /// Every 16- and 24-bit value comes back as it was.
    #[test]
    fn integers_come_back() {
        for bits in [16u32, 24] {
            let full = 1i32 << (bits - 1);
            for v in (-full..full)
                .step_by(if bits == 16 { 1 } else { 97 })
                .chain([-full, full - 1])
            {
                let x = v as f32 / full as f32;
                assert_eq!(int(x, bits), v, "{bits} bits");
                let mut out = Vec::new();
                pcm(&[x], bits, Format::S32Le, &mut out);
                assert_eq!(
                    i32::from_le_bytes(out[..4].try_into().unwrap()),
                    v << (32 - bits)
                );
                out.clear();
                pcm(&[x], bits, Format::S24_3Le, &mut out);
                let w = i32::from_le_bytes([
                    out[0],
                    out[1],
                    out[2],
                    if out[2] & 0x80 != 0 { 0xFF } else { 0 },
                ]);
                assert_eq!(w, v << (24 - bits));
            }
        }
    }

    #[test]
    fn dsd_frames() {
        // L: 1 2 3 4 5 6 7 8, R: 11 12 … 18
        let src: Vec<u8> = (1..=8).flat_map(|i| [i, i + 10]).collect();
        let run = |format, dop, split: usize| {
            let mut d = Dsd::new();
            let mut out = Vec::new();
            d.convert(&src[..split], format, dop, &mut out);
            d.convert(&src[split..], format, dop, &mut out);
            out
        };
        for split in [0, 3, 7, 16] {
            assert_eq!(run(Format::DsdU8, false, split), src);
            assert_eq!(
                run(Format::DsdU32Be, false, split),
                [1, 2, 3, 4, 11, 12, 13, 14, 5, 6, 7, 8, 15, 16, 17, 18]
            );
            assert_eq!(
                run(Format::DsdU32Le, false, split),
                [4, 3, 2, 1, 14, 13, 12, 11, 8, 7, 6, 5, 18, 17, 16, 15]
            );
            assert_eq!(
                run(Format::DsdU16Be, false, split)[..8],
                [1, 2, 11, 12, 3, 4, 13, 14]
            );
            assert_eq!(
                run(Format::DsdU16Le, false, split)[..8],
                [2, 1, 12, 11, 4, 3, 14, 13]
            );
            assert_eq!(
                run(Format::S32Le, true, split)[..16],
                [
                    0, 2, 1, 0x05, 0, 12, 11, 0x05, 0, 4, 3, 0xFA, 0, 14, 13, 0xFA
                ]
            );
            assert_eq!(
                run(Format::S24_3Le, true, split)[..6],
                [2, 1, 0x05, 12, 11, 0x05]
            );
        }
    }
}
