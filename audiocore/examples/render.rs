//! Renders a piece of a synthesised format — tracker modules (MOD, XM, S3M, IT), AY music
//! (every `ay::Format`, `.ay` files too), VGM (OPL), TFC, E-Tracker (SAA1099), MIDI on a
//! SoundFont — to a 16-bit stereo WAV at 44.1 kHz (the engine's own resampler from the
//! format's rate), and with a reference render compares the two the way the formats'
//! checks do: lengths, the loudness against the reference (20 ms blocks, each about its
//! own mean), how the loudness follows it
//! (the correlation of 20 ms RMS, and of 200 ms: the piece's course) and the waveforms'
//! correlation at the best lag (up to 10 ms, the first 30 s).
//!
//! ```sh
//! cargo run --release -p audiocore --example render -- a.xm a.wav [reference.wav]
//! AUDIOCORE_SF2=b.sf2 cargo run --release -p audiocore --example render -- a.mid a.wav
//! ```
//!
//! The format is the file's extension; an AY file on the Spectrum 128, the AY-3-8910
//! (`AY_CHIP=ym`: the YM2149). The reference: a WAV of 16-bit PCM or 32-bit float at
//! 44.1 kHz. The first line of the output (`length … loudness …`) is what the full run of
//! the formats' checks (`utils/audiocore-results.sh`) collects.

use std::io::Write;
use std::sync::Arc;

use audiocore::ay::{AyStream, Chip, Format, Machine};
use audiocore::resample::Resampler;

const RATE: u32 = 44_100;

/// A stream of a whole-file format: interleaved stereo samples, fewer than asked at the end.
trait Source {
    fn rate(&self) -> u32;
    fn fill(&mut self, dst: &mut [f32]) -> usize;
}

struct Tracker(audiocore::tracker::TrackerStream);
impl Source for Tracker {
    fn rate(&self) -> u32 {
        self.0.sample_rate()
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        self.0.read(dst)
    }
}

struct Ay(AyStream);
impl Source for Ay {
    fn rate(&self) -> u32 {
        RATE
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        self.0.read(dst)
    }
}

struct Tfc(audiocore::tfc::TfcStream);
impl Source for Tfc {
    fn rate(&self) -> u32 {
        self.0.sample_rate()
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        self.0.read(dst)
    }
}

struct Saa(audiocore::etracker::EtrackerStream);
impl Source for Saa {
    fn rate(&self) -> u32 {
        self.0.sample_rate()
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        self.0.read(dst)
    }
}

struct Vgm(audiocore::vgm::VgmPush);
impl Source for Vgm {
    fn rate(&self) -> u32 {
        self.0.rate()
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        // the whole file was pushed: a short read is the end
        self.0.read(dst)
    }
}

struct Midi(audiocore::midi::MidiStream);
impl Source for Midi {
    fn rate(&self) -> u32 {
        RATE
    }
    fn fill(&mut self, dst: &mut [f32]) -> usize {
        if self.0.ended() {
            return 0;
        }
        let mut n = 0;
        while n < dst.len() && !self.0.ended() {
            let got = self.0.read(&mut dst[n..]);
            if got == 0 {
                break;
            }
            n += got;
        }
        n
    }
}

fn open(path: &str, bytes: &[u8]) -> Option<Box<dyn Source>> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    match ext.as_str() {
        "mod" | "xm" | "s3m" | "it" => {
            audiocore::tracker::TrackerStream::new(bytes, RATE).map(|s| Box::new(Tracker(s)) as _)
        }
        "tfc" => audiocore::tfc::TfcStream::new(bytes).map(|s| Box::new(Tfc(s)) as _),
        "saa" | "cop" => {
            audiocore::etracker::EtrackerStream::new(bytes).map(|s| Box::new(Saa(s)) as _)
        }
        "vgm" => {
            let mut s = audiocore::vgm::VgmPush::new(0.0);
            s.push(bytes);
            s.finish();
            Some(Box::new(Vgm(s)))
        }
        "mid" | "midi" | "kar" => {
            let mut s = audiocore::midi::MidiStream::new(bytes, RATE)?;
            let Ok(sf) = std::env::var("AUDIOCORE_SF2") else {
                eprintln!("MIDI: нужен SoundFont, AUDIOCORE_SF2=<файл.sf2>");
                std::process::exit(2);
            };
            let raw = std::fs::read(&sf).ok()?;
            let font = rustysynth::SoundFont::new(&mut raw.as_slice()).ok()?;
            s.set_soundfont(&Arc::new(font)).then_some(())?;
            Some(Box::new(Midi(s)))
        }
        e => {
            let format = Format::from_extension(e)?;
            let mut s = AyStream::with_format(bytes, RATE, Machine::Spectrum128, format)?;
            if std::env::var("AY_CHIP").is_ok_and(|c| c == "ym") {
                s.set_chip(Chip::Ym);
            }
            Some(Box::new(Ay(s)))
        }
    }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("использование: render <файл> <выход.wav> [эталон.wav]");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input)?;
    let Some(mut src) = open(input, &bytes) else {
        eprintln!("{input}: формат не узнан или файл не читается");
        std::process::exit(1);
    };
    let started = std::time::Instant::now();
    let mut raw = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = src.fill(&mut buf);
        raw.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            break;
        }
    }
    let rate = src.rate();
    if rate == 0 || raw.is_empty() {
        eprintln!("{input}: не играется (VGM — только чипы OPL)");
        std::process::exit(1);
    }
    let seconds = raw.len() as f64 / 2.0 / f64::from(rate);
    let speed = seconds / started.elapsed().as_secs_f64().max(1e-9);
    // to 44.1 kHz, as the player brings a stream to the device's rate
    let pcm: Vec<f32> = if rate == RATE {
        raw
    } else {
        let mut r = Resampler::new(rate, RATE);
        r.push(&raw);
        r.finish();
        let mut out = Vec::new();
        while !r.ended() {
            let n = r.read(&mut buf);
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..2 * n]);
        }
        out
    };
    eprintln!("{seconds:.2} с, {rate} Гц, {speed:.0}× реального времени (натив)");
    if let Some(r) = args.get(3) {
        let ours: Vec<f64> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| (f64::from(c[0]) + f64::from(c[1])) / 2.0)
            .collect();
        compare(&ours, &reference(&std::fs::read(r)?), speed);
    }
    write_wav(output, &pcm)
}

fn write_wav(path: &str, pcm: &[f32]) -> std::io::Result<()> {
    let mut data = Vec::with_capacity(pcm.len() * 2);
    for v in pcm {
        #[allow(clippy::cast_possible_truncation)] // clamped
        data.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let mut f = std::fs::File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&RATE.to_le_bytes())?;
    f.write_all(&(RATE * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&len.to_le_bytes())?;
    f.write_all(&data)
}

/// A WAV's samples (16-bit PCM or 32-bit float), the channels averaged.
fn reference(b: &[u8]) -> Vec<f64> {
    let mut at = 12;
    let (mut channels, mut float) = (2usize, false);
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let len = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
        let body = &b[at + 8..(at + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            let tag = u16::from_le_bytes([body[0], body[1]]);
            channels = usize::from(u16::from_le_bytes([body[2], body[3]])).max(1);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            float = tag == 3 || (tag == 0xFFFE && bits == 32);
        } else if id == b"data" {
            let width = if float { 4 } else { 2 };
            return body
                .chunks_exact(width * channels)
                .map(|f| {
                    let sum: f64 = if float {
                        f.as_chunks::<4>()
                            .0
                            .iter()
                            .map(|s| f64::from(f32::from_le_bytes(*s)))
                            .sum()
                    } else {
                        f.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|s| f64::from(i16::from_le_bytes(*s)) / 32768.0)
                            .sum()
                    };
                    sum / channels as f64
                })
                .collect();
        }
        at += 8 + len + (len & 1);
    }
    Vec::new()
}

#[allow(clippy::cast_precision_loss)]
fn compare(ours: &[f64], theirs: &[f64], speed: f64) {
    let n = ours.len().min(theirs.len());
    if n < RATE as usize / 10 {
        println!(
            "too short to compare: {} / {} samples",
            ours.len(),
            theirs.len()
        );
        return;
    }
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len().max(1) as f64;
    let (ma, mb) = (mean(&theirs[..n]), mean(&ours[..n]));
    let a: Vec<f64> = theirs[..n].iter().map(|v| v - ma).collect();
    let b: Vec<f64> = ours[..n].iter().map(|v| v - mb).collect();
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
    // the loudness 20 ms by 20 ms (notes, ticks), and 200 ms by 200 ms (the piece's course),
    // each block about its own mean: a chip's DC wanders with its volume (SAA1099, AY), and
    // a renderer may filter it out or not
    let env = |x: &[f64], block: usize| {
        x.chunks_exact(block)
            .map(|c| {
                let m = mean(c);
                (c.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / c.len() as f64).sqrt()
            })
            .collect::<Vec<_>>()
    };
    let (fine, coarse) = (RATE as usize / 50, RATE as usize / 5);
    const LAG: i64 = 441;
    let seg = n.min(RATE as usize * 30);
    let (mut best, mut lag) = (-2.0, 0i64);
    for l in -LAG..=LAG {
        let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
        for i in LAG as usize..seg.saturating_sub(LAG as usize) {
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
        "length {:.2} / {:.2} s, loudness {:.3} of the reference, loudness follows it {:.4} (200 ms: {:.4}), waveform {:.4} at lag {lag}, speed {speed:.0}x",
        ours.len() as f64 / f64::from(RATE),
        theirs.len() as f64 / f64::from(RATE),
        mean(&env(&b, fine)) / mean(&env(&a, fine)).max(1e-30),
        corr(&env(&a, fine), &env(&b, fine)),
        corr(&env(&a, coarse), &env(&b, coarse)),
        best
    );
}
