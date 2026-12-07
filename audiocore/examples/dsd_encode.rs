//! Test files for the DSD decoder (`audiocore::dsd`): PCM in, DSF or DSDIFF out, through
//! a fifth-order sigma-delta modulator (one bit, the noise pushed above the audio band
//! the way DSD recorders do it: a Butterworth-shaped noise transfer function of
//! out-of-band gain 1.5). Not a mastering tool: it makes realistic DSD from any music
//! to check decoders against each other (`examples/dsd_compare.rs`).
//!
//! The input is interleaved stereo f32 at the DSD rate, on stdin, for example:
//!
//! ffmpeg -i music.flac -t 20 -af aresample=2822400:resampler=soxr,volume=-6dB \
//!     -f f32le -ac 2 - | cargo run --release -p audiocore --example dsd_encode -- \
//!     2822400 out.dsf [title] [artist]
//!
//! The file's kind is its extension (`.dsf` or `.dff`); the title and artist go into
//! an ID3v2 tag at the end (DSF) or a DIIN chunk (DSDIFF).

use std::f64::consts::PI;
use std::io::{BufReader, Read, Write};
use std::process::ExitCode;

/// The modulator's order and its noise transfer function's largest gain.
const ORDER: usize = 5;
const H_INF: f64 = 1.5;

#[derive(Clone, Copy)]
struct C(f64, f64);

impl C {
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C(
            (self.0 * o.0 + self.1 * o.1) / d,
            (self.1 * o.0 - self.0 * o.1) / d,
        )
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}

/// The noise transfer function's poles: a Butterworth high-pass of cutoff `fc` (a
/// fraction of the rate), by the bilinear transform; its zeros are all at z = 1.
fn poles(fc: f64) -> Vec<C> {
    let wc = 2.0 * (PI * fc).tan();
    (0..ORDER)
        .map(|k| {
            let a = PI * (2 * k + ORDER + 1) as f64 / (2 * ORDER) as f64;
            // the low-pass prototype's pole, turned into a high-pass one (s -> wc / s)
            let s = C(wc, 0.0).div(C(a.cos(), a.sin()));
            C(1.0 + s.0 / 2.0, s.1 / 2.0).div(C(1.0 - s.0 / 2.0, -s.1 / 2.0))
        })
        .collect()
}

/// The polynomial in 1/z with these roots (monic), real parts.
fn poly(roots: &[C]) -> Vec<f64> {
    let mut p = vec![C(1.0, 0.0)];
    for &r in roots {
        let mut q = vec![C(0.0, 0.0); p.len() + 1];
        for (i, &c) in p.iter().enumerate() {
            q[i] = C(q[i].0 + c.0, q[i].1 + c.1);
            let m = c.mul(r);
            q[i + 1] = C(q[i + 1].0 - m.0, q[i + 1].1 - m.1);
        }
        p = q;
    }
    p.iter().map(|c| c.0).collect()
}

/// The cutoff that gives the noise transfer function its gain `H_INF` at z = -1.
fn design() -> (Vec<f64>, Vec<f64>) {
    let (mut lo, mut hi) = (1e-4, 0.4);
    for _ in 0..100 {
        let mid = (lo + hi) / 2.0;
        let den = poles(mid)
            .iter()
            .fold(C(1.0, 0.0), |acc, &z| acc.mul(C(1.0 + z.0, z.1)));
        let gain = 2f64.powi(ORDER as i32) / den.abs();
        if gain > H_INF {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let a = poly(&poles(lo));
    let b = poly(&[C(1.0, 0.0); ORDER]);
    (a, b)
}

/// One channel's modulator: error feedback through G = NTF - 1.
struct Modulator {
    a: Vec<f64>,
    g: Vec<f64>,
    e: [f64; ORDER],
    w: [f64; ORDER],
    resets: u32,
}

impl Modulator {
    fn new(a: &[f64], b: &[f64]) -> Self {
        Self {
            a: a.to_vec(),
            g: b.iter().zip(a).map(|(b, a)| b - a).collect(),
            e: [0.0; ORDER],
            w: [0.0; ORDER],
            resets: 0,
        }
    }

    fn bit(&mut self, x: f64) -> bool {
        let mut w = 0.0;
        for k in 0..ORDER {
            w += self.g[k + 1] * self.e[k] - self.a[k + 1] * self.w[k];
        }
        let v = x + w;
        let y = if v >= 0.0 { 1.0 } else { -1.0 };
        self.e.rotate_right(1);
        self.w.rotate_right(1);
        self.e[0] = y - v;
        self.w[0] = w;
        // overloaded (too loud an input): start again rather than oscillate
        if v.abs() > 20.0 {
            self.e = [0.0; ORDER];
            self.w = [0.0; ORDER];
            self.resets += 1;
        }
        y > 0.0
    }
}

fn id3(title: &str, artist: &str) -> Vec<u8> {
    let mut frames = Vec::new();
    for (id, text) in [(b"TIT2", title), (b"TPE1", artist)] {
        if text.is_empty() {
            continue;
        }
        frames.extend_from_slice(id);
        frames.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
        frames.extend_from_slice(&[0, 0, 3]);
        frames.extend_from_slice(text.as_bytes());
    }
    let n = frames.len() as u32;
    let mut out = b"ID3\x03\x00\x00".to_vec();
    out.extend([(n >> 21) & 127, (n >> 14) & 127, (n >> 7) & 127, n & 127].map(|v| v as u8));
    out.extend(frames);
    out
}

fn dsf(bytes: &[Vec<u8>], bits: u64, rate: u32, tag: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 4096;
    let groups = bytes[0].len().div_ceil(BLOCK);
    let mut data = Vec::new();
    for g in 0..groups {
        for c in bytes {
            let mut b = c[g * BLOCK..c.len().min((g + 1) * BLOCK)].to_vec();
            b.resize(BLOCK, 0);
            data.extend(b.iter().map(|v| v.reverse_bits()));
        }
    }
    let size = 92 + data.len() + tag.len();
    let mut out = b"DSD ".to_vec();
    out.extend(28u64.to_le_bytes());
    out.extend((size as u64).to_le_bytes());
    out.extend((if tag.is_empty() { 0 } else { 92 + data.len() } as u64).to_le_bytes());
    out.extend(b"fmt ");
    out.extend(52u64.to_le_bytes());
    for v in [1u32, 0, 2, bytes.len() as u32, rate, 1] {
        out.extend(v.to_le_bytes());
    }
    out.extend(bits.to_le_bytes());
    out.extend((BLOCK as u32).to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(b"data");
    out.extend(((12 + data.len()) as u64).to_le_bytes());
    out.extend(data);
    out.extend(tag);
    out
}

fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut c = id.to_vec();
    c.extend((body.len() as u64).to_be_bytes());
    c.extend(body);
    if body.len() % 2 == 1 {
        c.push(0);
    }
    c
}

fn dff(bytes: &[Vec<u8>], rate: u32, title: &str, artist: &str) -> Vec<u8> {
    let mut data = Vec::with_capacity(bytes[0].len() * bytes.len());
    for i in 0..bytes[0].len() {
        for c in bytes {
            data.push(c[i]);
        }
    }
    let mut prop = b"SND ".to_vec();
    prop.extend(chunk(b"FS  ", &rate.to_be_bytes()));
    let mut chnl = (bytes.len() as u16).to_be_bytes().to_vec();
    chnl.extend(b"SLFTSRGT");
    prop.extend(chunk(b"CHNL", &chnl));
    prop.extend(chunk(b"CMPR", b"DSD \x0enot compressed\0"));
    let mut form = b"DSD ".to_vec();
    form.extend(chunk(b"FVER", &0x0105_0000u32.to_be_bytes()));
    form.extend(chunk(b"PROP", &prop));
    form.extend(chunk(b"DSD ", &data));
    let mut diin = Vec::new();
    for (id, text) in [(b"DITI", title), (b"DIAR", artist)] {
        if !text.is_empty() {
            let mut b = (text.len() as u32).to_be_bytes().to_vec();
            b.extend(text.as_bytes());
            diin.extend(chunk(id, &b));
        }
    }
    if !diin.is_empty() {
        form.extend(chunk(b"DIIN", &diin));
    }
    chunk(b"FRM8", &form)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(rate), Some(path)) = (
        args.first().and_then(|r| r.parse::<u32>().ok()),
        args.get(1),
    ) else {
        eprintln!(
            "использование: dsd_encode <частота DSD> <файл.dsf|файл.dff> [название] [исполнитель] < f32le-стерео"
        );
        return ExitCode::FAILURE;
    };
    let title = args.get(2).map_or("", String::as_str);
    let artist = args.get(3).map_or("", String::as_str);
    let (a, b) = design();
    let mut mods = [Modulator::new(&a, &b), Modulator::new(&a, &b)];
    let mut bytes = [Vec::new(), Vec::new()];
    let mut cur = [0u8; 2];
    let mut bits = 0u64;
    let mut input = BufReader::with_capacity(1 << 20, std::io::stdin().lock());
    let mut frame = [0u8; 8];
    while input.read_exact(&mut frame).is_ok() {
        for c in 0..2 {
            let x = f32::from_le_bytes(frame[4 * c..4 * c + 4].try_into().unwrap());
            cur[c] = cur[c] << 1 | u8::from(mods[c].bit(f64::from(x)));
        }
        bits += 1;
        if bits.is_multiple_of(8) {
            bytes[0].push(cur[0]);
            bytes[1].push(cur[1]);
        }
    }
    let tail = (8 - bits % 8) % 8;
    if tail > 0 {
        // the last byte filled up with an idle pattern
        for c in 0..2 {
            bytes[c].push(cur[c] << tail | (0x69 >> (8 - tail)));
        }
    }
    let out = if path.ends_with(".dff") {
        dff(&bytes, rate, title, artist)
    } else {
        dsf(&bytes, bits, rate, &id3(title, artist))
    };
    if let Err(e) = std::fs::File::create(path).and_then(|mut f| f.write_all(&out)) {
        eprintln!("{path}: {e}");
        return ExitCode::FAILURE;
    }
    eprintln!(
        "{path}: {bits} бит на канал ({:.2} с), перезапусков модулятора: {}",
        bits as f64 / f64::from(rate),
        mods[0].resets + mods[1].resets
    );
    ExitCode::SUCCESS
}
