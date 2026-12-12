//! Renders AY music (any format of `ay::Format`, `.ay` files with their Z80 player
//! too) to a 16-bit stereo WAV at 44.1 kHz on the Spectrum 128, for a check against a
//! reference render: `ay_render in.ay out.wav [reference.wav]` — with a reference (16-bit
//! PCM at 44.1 kHz) it prints the lengths, the loudness against it, how the loudness
//! follows it frame by frame (the correlation of 20 ms RMS) and the waveforms'
//! correlation at the best lag (up to 5 ms, the first 30 s). `AY_CHIP=ym`: on a YM2149.
use std::io::Write;

use audiocore::ay::{AyStream, Chip, Format, Machine};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("использование: ay_render <файл> <выход.wav>");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input)?;
    let format = input
        .rsplit_once('.')
        .and_then(|(_, e)| Format::from_extension(e))
        .unwrap_or(Format::Pt3);
    let rate = 44_100;
    let Some(mut s) = AyStream::with_format(&bytes, rate, Machine::Spectrum128, format) else {
        eprintln!("{input}: не AY-музыка");
        std::process::exit(1);
    };
    // `AY_CHIP=ym`: the YM2149
    if std::env::var("AY_CHIP").is_ok_and(|c| c == "ym") {
        s.set_chip(Chip::Ym);
    }
    eprintln!("{:.2} с", s.duration());
    let mut pcm = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = s.read(&mut buf);
        for v in &buf[..n] {
            #[allow(clippy::cast_possible_truncation)] // clamped
            pcm.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        if n < buf.len() {
            break;
        }
    }
    if let Some(r) = args.get(3) {
        let ours: Vec<f64> = pcm
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                f64::from(
                    i32::from(i16::from_le_bytes([c[0], c[1]]))
                        + i32::from(i16::from_le_bytes([c[2], c[3]])),
                ) / 65536.0
            })
            .collect();
        compare(&ours, &reference(&std::fs::read(r)?), rate);
    }
    let len = u32::try_from(pcm.len()).unwrap_or(u32::MAX);
    let mut f = std::fs::File::create(output)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&len.to_le_bytes())?;
    f.write_all(&pcm)
}

/// A 16-bit PCM WAV's samples, the channels averaged.
fn reference(b: &[u8]) -> Vec<f64> {
    let mut at = 12;
    let mut channels = 2usize;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
        let body = &b[at + 8..(at + 8 + len).min(b.len())];
        if id == b"fmt " {
            channels = usize::from(u16::from_le_bytes([body[2], body[3]]));
        } else if id == b"data" {
            return body
                .chunks_exact(2 * channels)
                .map(|f| {
                    f.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|s| f64::from(i16::from_le_bytes(*s)))
                        .sum::<f64>()
                        / (32768.0 * channels as f64)
                })
                .collect();
        }
        at += 8 + len + (len & 1);
    }
    Vec::new()
}

#[allow(clippy::cast_precision_loss)]
fn compare(ours: &[f64], theirs: &[f64], rate: u32) {
    let n = ours.len().min(theirs.len());
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len().max(1) as f64;
    let (ma, mb) = (mean(&theirs[..n]), mean(&ours[..n]));
    let a: Vec<f64> = theirs[..n].iter().map(|v| v - ma).collect();
    let b: Vec<f64> = ours[..n].iter().map(|v| v - mb).collect();
    let rms = |x: &[f64]| (x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64).sqrt();
    let corr = |x: &[f64], y: &[f64]| {
        let (mx, my) = (mean(x), mean(y));
        let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
        for (p, q) in x.iter().zip(y) {
            sxy += (p - mx) * (q - my);
            sxx += (p - mx) * (p - mx);
            syy += (q - my) * (q - my);
        }
        sxy / (sxx * syy).sqrt().max(1e-30)
    };
    let block = rate as usize / 50;
    let env = |x: &[f64]| x.chunks_exact(block).map(rms).collect::<Vec<_>>();
    let seg = n.min(rate as usize * 30);
    let (mut best, mut lag) = (-2.0, 0i64);
    for l in -220i64..=220 {
        let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
        for i in 220..seg.saturating_sub(220) {
            let (p, q) = (a[i], b[(i as i64 + l) as usize]);
            sxy += p * q;
            sxx += p * p;
            syy += q * q;
        }
        let c = sxy / (sxx * syy).sqrt().max(1e-30);
        if c > best {
            (best, lag) = (c, l);
        }
    }
    println!(
        "length {:.2} / {:.2} s, loudness {:.3} of the reference, loudness follows it {:.4}, waveform {:.4} at lag {lag}",
        ours.len() as f64 / f64::from(rate),
        theirs.len() as f64 / f64::from(rate),
        rms(&b) / rms(&a).max(1e-30),
        corr(&env(&a), &env(&b)),
        best
    );
}
