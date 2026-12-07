//! The DSD decoder (`audiocore::dsd`) against an exact reference and against FFmpeg (the
//! decoder of VLC, mpv, Kodi and others) and the mpv player, file by file.
//!
//! The reference filters the bits themselves in f64: a Kaiser-windowed sinc of 140 dB,
//! flat to 19.8 kHz, stopped from 22.05 kHz, straight to 44.1 kHz (48 kHz for the 48 kHz
//! family). Each decoder's output is brought to that rate by the engine's own
//! sample-rate converter (the one the player runs it through, of the same band), so
//! what differs is only the decoders' own work in the audio band. FFmpeg and mpv give
//! the DSD rate / 8 with a delay of their own: it is found by trying the shifts around it.
//! For each: the length, the shift, the gain against the reference, the largest
//! difference and the signal-to-noise ratio of the difference, between 10% and 90% of
//! the file (at most 10 s). Then the decoder's speed, and a seek the player's way.
//!
//! cargo run --release -p audiocore --example dsd_compare -- <file.dsf|file.dff>...
//! (needs `ffmpeg` in PATH; `mpv` if there is one)

use audiocore::dsd::{DsdPush, Info, parse};
use audiocore::resample::Resampler;
use audiocore::wav::WavPush;
use std::process::{Command, ExitCode};
use std::time::Instant;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    for k in 1..80 {
        term *= q / (k * k) as f64;
        sum += term;
    }
    sum
}

/// Each channel's bytes in time order, the first bit the highest.
fn channel_bytes(file: &[u8], info: &Info) -> Vec<Vec<u8>> {
    let ch = info.channels as usize;
    let n = info.samples.div_ceil(8) as usize;
    let data = &file[info.start..];
    (0..ch.min(2))
        .map(|c| {
            (0..n)
                .map(|i| {
                    let b = if info.dff {
                        data[i * ch + c]
                    } else {
                        let block = info.block as usize;
                        data[(i / block) * block * ch + c * block + i % block]
                    };
                    if info.lsb_first { b.reverse_bits() } else { b }
                })
                .collect()
        })
        .collect()
}

/// The reference: frames `from..to` at `rate`, straight from the bits.
fn reference(bytes: &[Vec<u8>], info: &Info, rate: u32, from: usize, to: usize) -> Vec<f64> {
    let f = f64::from(info.dsd_rate);
    let (pass, stop, att) = (0.9 * f64::from(rate) / 2.0, f64::from(rate) / 2.0, 140.0);
    let taps = ((att - 7.95) / (14.36 * (stop - pass) / f)).ceil() as usize;
    let m = taps.div_ceil(16) * 2;
    let len = 8 * m;
    let fc = (pass + stop) / 2.0 / f;
    let beta = 0.1102 * (att - 8.7);
    let half = len as f64 / 2.0;
    let mut h: Vec<f64> = (0..len)
        .map(|i| {
            let t = i as f64 + 0.5 - half;
            let x = 2.0 * fc * t;
            let sinc = if x.abs() < 1e-12 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            let u = t / half;
            2.0 * fc * sinc * bessel_i0(beta * (1.0 - u * u).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let s: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= s);
    let mut tables = vec![0f64; m * 257];
    for g in 0..m {
        for b in 0..256 {
            tables[g * 257 + b] = (0..8)
                .map(|i| {
                    if b & (0x80 >> i) != 0 {
                        h[8 * g + i]
                    } else {
                        -h[8 * g + i]
                    }
                })
                .sum();
        }
    }
    // bytes of the stream per output frame
    let q = (info.dsd_rate / rate / 8) as i64;
    let n = bytes[0].len() as i64;
    let mut out = Vec::with_capacity(2 * (to - from));
    for k in from..to {
        let j0 = q * k as i64 - m as i64 / 2;
        for c in 0..2 {
            let src = &bytes[c.min(bytes.len() - 1)];
            let mut v = 0.0;
            for g in 0..m {
                let j = j0 + g as i64;
                if (0..n).contains(&j) {
                    v += tables[g * 257 + src[j as usize] as usize];
                }
            }
            out.push(v);
        }
    }
    out
}

/// Frames `from..to` at `rate` of `x` (interleaved stereo at `x_rate`), through the
/// engine's converter, `shift` frames of `x` dropped first.
fn to_rate(x: &[f32], x_rate: u32, rate: u32, shift: usize, from: usize, to: usize) -> Vec<f64> {
    let step = (x_rate / rate) as usize;
    let margin = 4000;
    let start = from.saturating_sub(margin);
    let a = shift + start * step;
    let b = (shift + (to + margin) * step).min(x.len() / 2);
    let mut r = Resampler::new(x_rate, rate);
    r.push(&x[2 * a..2 * b]);
    r.finish();
    let mut out = vec![0f32; 2 * (to - start + margin)];
    let n = r.read(&mut out);
    out[2 * (from - start)..2 * n.min(to - start)]
        .iter()
        .map(|&v| f64::from(v))
        .collect()
}

/// Gain, largest difference and SNR of `x` against `r`.
fn stats(x: &[f64], r: &[f64]) -> (f64, f64, f64) {
    let n = x.len().min(r.len());
    let (mut sr, mut sx, mut se, mut mx) = (0.0, 0.0, 0.0, 0f64);
    for i in 0..n {
        let d = x[i] - r[i];
        sr += r[i] * r[i];
        sx += x[i] * x[i];
        se += d * d;
        mx = mx.max(d.abs());
    }
    ((sx / sr).sqrt(), mx, 10.0 * (sr / se).log10())
}

fn decode(file: &[u8], chunk: usize) -> Vec<f32> {
    let mut s = DsdPush::new();
    let mut out = Vec::new();
    let mut buf = vec![0f32; 2 * 4096];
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

fn ffmpeg(path: &str) -> Option<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i", path, "-f", "f32le", "-ac", "2", "-"])
        .output()
        .ok()?;
    out.status.success().then(|| {
        out.stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect()
    })
}

/// mpv, its own way to its PCM output (a WAV file); its rate.
fn mpv(path: &str) -> Option<(Vec<f32>, u32)> {
    let wav = std::env::temp_dir().join(format!("dsd_compare_{}.wav", std::process::id()));
    let ok = Command::new("mpv")
        .args([
            "--no-config",
            "--really-quiet",
            "--no-video",
            "--ao=pcm",
            "--audio-format=float",
        ])
        .arg(format!("--ao-pcm-file={}", wav.display()))
        .arg(path)
        .status()
        .ok()?
        .success();
    let bytes = std::fs::read(&wav).ok();
    let _ = std::fs::remove_file(&wav);
    let bytes = bytes.filter(|_| ok)?;
    let mut s = WavPush::new();
    s.push(&bytes);
    s.finish();
    let mut out = vec![0f32; bytes.len()];
    let n = s.read(&mut out);
    out.truncate(n);
    Some((out, s.info()?.rate))
}

fn main() -> ExitCode {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("использование: dsd_compare <файл.dsf|файл.dff>...");
        return ExitCode::FAILURE;
    }
    for path in &paths {
        let file = match std::fs::read(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("{path}: {e}");
                return ExitCode::FAILURE;
            }
        };
        let Some(info) = parse(&file) else {
            eprintln!("{path}: не DSD (или DST)");
            return ExitCode::FAILURE;
        };
        let secs = info.samples as f64 / f64::from(info.dsd_rate);
        println!(
            "{path}: {} {} ({} Hz), {} ch, {:.2} s -> {} Hz",
            if info.dff { "DFF" } else { "DSF" },
            if info.dsd_rate % 44_100 == 0 {
                format!("DSD{}", info.dsd_rate / 44_100)
            } else {
                format!("DSD{} (48 kHz)", info.dsd_rate / 48_000)
            },
            info.dsd_rate,
            info.channels,
            secs,
            info.rate()
        );
        let t = Instant::now();
        let ours = decode(&file, 512 * 1024);
        let took = t.elapsed().as_secs_f64();
        println!(
            "  ours:   {} frames (want {}), {:.0}x real time",
            ours.len() / 2,
            info.frames(),
            secs / took
        );
        let rate = info.rate() / 2;
        let total = (secs * f64::from(rate)) as usize;
        let from = total / 10;
        let to = (total * 9 / 10).min(from + 10 * rate as usize);
        let bytes = channel_bytes(&file, &info);
        let t = Instant::now();
        let r = reference(&bytes, &info, rate, from, to);
        eprintln!("  (reference: {:.1} s)", t.elapsed().as_secs_f64());
        let o = to_rate(&ours, info.rate(), rate, 0, from, to);
        let (g, mx, snr) = stats(&o, &r);
        println!("  ours vs reference:   gain {g:.6}, max diff {mx:.2e}, SNR {snr:.1} dB");
        let mut others = vec![("ffmpeg", ffmpeg(path).map(|x| (x, info.dsd_rate / 8)))];
        others.push(("mpv", mpv(path)));
        for (name, got) in others {
            let Some((x, x_rate)) = got else {
                println!("  {name}: no output");
                continue;
            };
            println!(
                "  {name}: {} frames at {x_rate} Hz ({:.4} s)",
                x.len() / 2,
                (x.len() / 2) as f64 / f64::from(x_rate)
            );
            if x_rate % rate != 0 {
                println!("  {name}: rate {x_rate} not a multiple of {rate}: not compared");
                continue;
            }
            // the shift: the best over a second, then the whole window
            let probe = (from, (from + rate as usize).min(to));
            let rp = &r[..2 * (probe.1 - probe.0)];
            let best = (0..24)
                .map(|s| {
                    (
                        s,
                        stats(&to_rate(&x, x_rate, rate, s, probe.0, probe.1), rp).2,
                    )
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            let y = to_rate(&x, x_rate, rate, best.0, from, to);
            let (g, mx, snr) = stats(&y, &r);
            println!(
                "  {name} vs reference: shift {} frames, gain {g:.6}, max diff {mx:.2e}, SNR {snr:.1} dB",
                best.0
            );
            let (_, mx, snr) = stats(&y, &o);
            println!("  {name} vs ours:      max diff {mx:.2e}, SNR {snr:.1} dB");
        }
        // a seek the player's way, against the decode from the start
        let g = info.granule();
        let target = info.frames() / 3;
        let first = (target - info.warmup()) / g * g;
        let mut s = DsdPush::starting_at(first, target - first);
        s.push(&file[..info.start]);
        let at = info.start + (first / g * info.granule_bytes()) as usize;
        s.push(&file[at..]);
        s.finish();
        let mut rest = vec![0f32; ours.len()];
        let n = s.read(&mut rest);
        let same = rest[..n] == ours[2 * target as usize..];
        println!(
            "  seek to frame {target} (from {first}, {} dropped): {}",
            target - first,
            if same {
                "the same bit for bit"
            } else {
                "DIFFERENT"
            }
        );
    }
    ExitCode::SUCCESS
}
