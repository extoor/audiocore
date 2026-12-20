//! The engine's streaming decoders (MP3, FLAC, WAV, Ogg Vorbis and Opus, AAC) against FFmpeg,
//! file by file.
//!
//! Each file is fed in chunks, as the player downloads it, and read as the worklet reads
//! it: stereo, a mono file doubled, of more channels the first two. FFmpeg decodes the
//! same file (`-f f32le`, the same channels taken); the two are aligned (a lag search
//! around the middle of the file) and compared: length, lag, largest difference, the
//! signal-to-noise ratio, how many samples are equal bit for bit, and how many times
//! faster than real time ours decoded the whole file (native, not WebAssembly). Lossless formats
//! should match exactly; MP3 decoders round differently, so there it is the noise level.
//!
//! Then the seeks, done the way the page does them (the bytes from an offset into a new
//! stream), against the engine's own whole decode: MP3 — the byte for the time at the
//! file's average bitrate, the end cut by the tag's padding; FLAC — its head, then the
//! bytes from the last seek point before the time, the samples up to it dropped; WAV —
//! its head, then the bytes from the very frame; AAC in MP4 — the stream asks for the
//! bytes of the sample before the time (`want`), ADTS and LOAS — the byte for the time. For MP3
//! and ADTS the place a seek lands is only as exact as the bitrate is constant: the line
//! gives how far it is from the time asked.
//!
//! With `$AUDIOCORE_REF_WAV` (a folder) the decoder's own reference output is compared
//! too, ours and FFmpeg's against it: `<name>.wav`, or of more channels the files of the
//! front left and right, `<name>_f01.wav` and `<name>_f02.wav` (the reference waveforms of
//! the MPEG-4 Audio conformance bitstreams, ISO/IEC 14496-26, are named so; another pair
//! with `$AUDIOCORE_REF_PAIR`, such as `f13,f14`).
//!
//! `$AUDIOCORE_DUMP` (a folder) keeps our output there, `<name>.f32` (stereo f32).
//!
//! cargo run --release -p audiocore --example ffmpeg_compare -- <file>...
//! (needs `ffmpeg` and `ffprobe` in PATH)

use audiocore::aac::AacPush;
use audiocore::flac::FlacPush;
use audiocore::mp3::Mp3Stream;
use audiocore::ogg::OggPush;
use audiocore::wav::WavPush;
use std::process::{Command, ExitCode};

/// The chunk the bytes arrive in (the page downloads in pieces of about this size).
const CHUNK: usize = 64 * 1024;

enum Dec {
    Mp3(Box<Mp3Stream>),
    Flac(FlacPush),
    Wav(WavPush),
    Ogg(Box<OggPush>),
    Aac(Box<AacPush>),
}

impl Dec {
    fn push(&mut self, b: &[u8]) {
        match self {
            Dec::Mp3(s) => s.push(b),
            Dec::Flac(s) => s.push(b),
            Dec::Wav(s) => s.push(b),
            Dec::Ogg(s) => s.push(b),
            Dec::Aac(s) => s.push(b),
        }
    }
    fn finish(&mut self) {
        match self {
            Dec::Mp3(s) => s.finish(),
            Dec::Flac(s) => s.finish(),
            Dec::Wav(s) => s.finish(),
            Dec::Ogg(s) => s.finish(),
            Dec::Aac(s) => s.finish(),
        }
    }
    /// Stereo frames into `out`, as `mp3_read`/`flac_read` give them; how many samples.
    fn read(&mut self, out: &mut Vec<f32>) -> usize {
        let mut buf = [0f32; 4096];
        match self {
            Dec::Mp3(s) => {
                let n = 2 * s.read_stereo(&mut buf);
                out.extend_from_slice(&buf[..n]);
                n
            }
            Dec::Flac(s) => {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                n
            }
            Dec::Wav(s) => {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                n
            }
            Dec::Ogg(s) => {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                n
            }
            Dec::Aac(s) => {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                n
            }
        }
    }
}

/// Feeds `parts` (byte ranges of the file, in order) in chunks, reading in between.
fn run(mut d: Dec, parts: &[&[u8]]) -> (Vec<f32>, Dec) {
    let mut out = Vec::new();
    for part in parts {
        for c in part.chunks(CHUNK) {
            d.push(c);
            while d.read(&mut out) > 0 {}
        }
    }
    d.finish();
    while d.read(&mut out) > 0 {}
    (out, d)
}

/// An AAC stream fed the page's way: chunks from the file's start, and from wherever
/// the stream asks (`want`) when it does.
/// Plays an AAC file from byte `from` (a seek's, the page telling the stream where it
/// is), the bytes it asks for from where it asks.
fn run_aac(mut s: AacPush, data: &[u8], from: usize) -> (Vec<f32>, AacPush) {
    let mut out = Vec::new();
    let mut buf = [0f32; 4096];
    let mut drain = |s: &mut AacPush, out: &mut Vec<f32>| loop {
        let n = s.read(&mut buf);
        out.extend_from_slice(&buf[..n]);
        if n == 0 {
            break;
        }
    };
    if from > 0 {
        s.jump(from as u64);
    }
    let (mut at, mut jumps) = (from, 0);
    loop {
        if let Some(off) = s.want() {
            jumps += 1;
            if jumps > 100 {
                break;
            }
            s.jump(off);
            at = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        }
        if at >= data.len() {
            s.finish();
            drain(&mut s, &mut out);
            if s.want().is_some() {
                continue;
            }
            break;
        }
        let end = (at + CHUNK).min(data.len());
        s.push(&data[at..end]);
        at = end;
        drain(&mut s, &mut out);
    }
    (out, s)
}

fn kind(path: &str) -> Option<&'static str> {
    let l = path.to_ascii_lowercase();
    [
        "mp3", "flac", "wav", "ogg", "oga", "opus", "aac", "loas", "m4a", "mp4", "m4b",
    ]
    .into_iter()
    .find(|k| l.ends_with(&format!(".{k}")))
}

fn new_dec(kind: &str) -> Dec {
    match kind {
        "mp3" => Dec::Mp3(Box::new(Mp3Stream::new())),
        "flac" => Dec::Flac(FlacPush::new()),
        "ogg" | "oga" | "opus" => Dec::Ogg(Box::new(OggPush::new())),
        _ => Dec::Wav(WavPush::new()),
    }
}

/// FFmpeg's decode as the engine's stereo, and the sample rate; `codec`: a decoder of
/// FFmpeg's other than its own (`libvorbis`: Xiph's reference library).
fn ffmpeg(path: &str, codec: Option<&str>) -> Result<(Vec<f32>, u32), String> {
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
        .args(["stream=channels,sample_rate", "-of", "csv=p=0", path])
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    let text = String::from_utf8_lossy(&probe.stdout);
    let mut f = text.trim().split(',');
    let rate: u32 = f
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or("ffprobe: rate")?;
    let ch: usize = f
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or("ffprobe: channels")?;
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error"]);
    if let Some(c) = codec {
        cmd.args(["-c:a", c]);
    }
    let out = cmd
        .args(["-i", path, "-map", "0:a:0", "-f", "f32le"])
        .args(["-acodec", "pcm_f32le", "-"])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffmpeg: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let raw: Vec<f32> = out
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let mut st = Vec::with_capacity(raw.len() / ch * 2);
    for fr in raw.chunks_exact(ch) {
        st.extend_from_slice(&[fr[0], fr[usize::from(ch > 1)]]);
    }
    Ok((st, rate))
}

/// An MP4 track's length as its file gives it (ffprobe's `duration_ts`, the edit list
/// applied), in frames at `rate`.
fn edit_length(path: &str, rate: u32) -> Option<u64> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
        .args(["stream=duration_ts,time_base", "-of", "csv=p=0", path])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut f = text.trim().split(',');
    let tb = f.next()?;
    let ts: u64 = f.next()?.parse().ok()?;
    let (num, den) = tb.split_once('/')?;
    let (num, den): (u64, u64) = (num.parse().ok()?, den.parse().ok()?);
    Some(ts * num * u64::from(rate) / den)
}

/// The lag (frames) of `b` against `a` that fits best in a window around the middle.
fn lag(a: &[f32], b: &[f32], max: i64) -> i64 {
    let frames = (a.len().min(b.len()) / 2) as i64;
    let win = 8192.min(frames / 4);
    let mid = frames / 2;
    let mut best = (f64::MAX, 0);
    for l in -max..=max {
        let mut e = 0f64;
        for i in mid..mid + win {
            let j = i + l;
            if j < 0 || j >= (b.len() / 2) as i64 {
                e = f64::MAX;
                break;
            }
            for c in 0..2 {
                let d = f64::from(a[(2 * i) as usize + c]) - f64::from(b[(2 * j) as usize + c]);
                e += d * d;
            }
        }
        if e < best.0 {
            best = (e, l);
        }
    }
    best.1
}

struct Diff {
    frames: usize,
    max: f32,
    snr: f64,
    exact: f64,
}

/// `b` from frame `lag` against `a`, over what both have.
fn diff(a: &[f32], b: &[f32], lag: i64) -> Diff {
    let (a, b) = if lag >= 0 {
        (a, &b[(2 * lag) as usize..])
    } else {
        (&a[(-2 * lag) as usize..], b)
    };
    let n = a.len().min(b.len());
    let (mut sig, mut err, mut max, mut same) = (0f64, 0f64, 0f32, 0usize);
    for (x, y) in a[..n].iter().zip(&b[..n]) {
        let d = x - y;
        sig += f64::from(*x) * f64::from(*x);
        err += f64::from(d) * f64::from(d);
        max = max.max(d.abs());
        same += usize::from(x.to_bits() == y.to_bits());
    }
    Diff {
        frames: n / 2,
        max,
        snr: if err == 0.0 {
            f64::INFINITY
        } else {
            10.0 * (sig / err).log10()
        },
        exact: if n == 0 {
            0.0
        } else {
            same as f64 / n as f64 * 100.0
        },
    }
}

fn db(v: f64) -> String {
    if v.is_infinite() {
        "exact".into()
    } else {
        format!("{v:.1} dB")
    }
}

/// One seek, done as the page does it; the result against the whole decode `full`.
fn seek(kind: &str, data: &[u8], full: &[f32], whole: &Dec, rate: u32, at: f64) -> String {
    let target = (at * f64::from(rate)) as u64;
    match (kind, whole) {
        ("mp3", Dec::Mp3(w)) => {
            let start = w.audio_start().unwrap_or(0) as f64;
            let frames = w.total_frames().unwrap_or((full.len() / 2) as u64);
            let size = data.len() as f64;
            let offset = (start + at / (frames as f64 / f64::from(rate)) * (size - start)) as usize;
            let mut s = Mp3Stream::new();
            s.trim_end(w.end_padding());
            let (out, _) = run(Dec::Mp3(Box::new(s)), &[&data[offset..]]);
            // the first frames after a cut lack their bit reservoir: compare after them
            let skip = 4 * 1152 * 2;
            if out.len() <= skip {
                return "too short".into();
            }
            let tail = &out[skip..];
            // where it really is: around the time asked
            let guess = target as i64 + 4 * 1152;
            let l = lag_at(full, tail, guess, (f64::from(rate) * 2.0) as i64);
            let d = diff(&full[(2 * l) as usize..], tail, 0);
            let off_ms = (l - guess) as f64 * 1000.0 / f64::from(rate);
            let end_ok = full.len() - 2 * l as usize == tail.len();
            format!(
                "{at:.0}s: lands {off_ms:+.0} ms, {} , end {}",
                db(d.snr),
                if end_ok { "exact" } else { "differs" }
            )
        }
        ("flac", Dec::Flac(w)) => {
            let start = w.audio_start().unwrap_or(0);
            let p = w.seek_points().iter().rfind(|(s, _)| *s <= target).copied();
            let Some((ps, po)) = p else {
                // no SEEKTABLE: the byte for the time at the average bitrate; the stream
                // finds the next frame and says where it is
                let frames = full.len() as f64 / 2.0;
                let off = start
                    + (at / (frames / f64::from(rate)) * (data.len() - start) as f64) as usize;
                let (out, d) = run(Dec::Flac(FlacPush::new()), &[&data[..start], &data[off..]]);
                let Dec::Flac(d) = d else { unreachable!() };
                let Some(first) = d.first_sample() else {
                    return format!("{at:.0}s: no frame found");
                };
                let want = &full[2 * first as usize..];
                let dd = diff(want, &out, 0);
                let ms = (first as f64 - target as f64) * 1000.0 / f64::from(rate);
                return format!(
                    "{at:.0}s (no seek table): lands {ms:+.0} ms, {}, length {}",
                    db(dd.snr),
                    if out.len() == want.len() {
                        "exact"
                    } else {
                        "differs"
                    }
                );
            };
            let mut s = FlacPush::new();
            s.skip(target - ps);
            let (out, _) = run(
                Dec::Flac(s),
                &[&data[..start], &data[start + po as usize..]],
            );
            let want = &full[2 * target as usize..];
            let d = diff(want, &out, 0);
            format!(
                "{at:.0}s: {}, length {}",
                db(d.snr),
                if out.len() == want.len() {
                    "exact"
                } else {
                    "differs"
                }
            )
        }
        ("wav", Dec::Wav(w)) => {
            let Some(info) = w.info() else {
                return "no head".into();
            };
            let off = info.start + target as usize * info.block as usize;
            let (out, _) = run(
                Dec::Wav(WavPush::starting_at(target)),
                &[&data[..info.start], &data[off..]],
            );
            let want = &full[2 * target as usize..];
            let d = diff(want, &out, 0);
            format!(
                "{at:.0}s: {}, length {}",
                db(d.snr),
                if out.len() == want.len() {
                    "exact"
                } else {
                    "differs"
                }
            )
        }
        ("aac" | "loas", Dec::Aac(w)) => {
            // the byte for the time at the average bitrate; the first frame dropped
            let start = w.audio_start().unwrap_or(0) as f64;
            let frames = (full.len() / 2) as f64;
            let offset =
                (start + at / (frames / f64::from(rate)) * (data.len() as f64 - start)) as usize;
            let (out, _) = run_aac(AacPush::starting_at(target), data, offset);
            if out.len() < 4096 {
                return "too short".into();
            }
            let guess = target as i64;
            let l = lag_at(full, &out, guess, (f64::from(rate) * 2.0) as i64);
            let d = diff(&full[(2 * l) as usize..], &out, 0);
            let off_ms = (l - guess) as f64 * 1000.0 / f64::from(rate);
            let end_ok = full.len() - 2 * l as usize == out.len();
            format!(
                "{at:.0}s: lands {off_ms:+.0} ms, {}, end {}",
                db(d.snr),
                if end_ok { "exact" } else { "differs" }
            )
        }
        ("m4a" | "mp4" | "m4b", Dec::Aac(_)) => {
            let (out, d) = run_aac(AacPush::starting_at(target), data, 0);
            let Some(first) = d.first_sample() else {
                return format!("{at:.0}s: nothing");
            };
            let want = &full[(2 * first as usize).min(full.len())..];
            let dd = diff(want, &out, 0);
            let ms = (first as f64 - target as f64) * 1000.0 / f64::from(rate);
            format!(
                "{at:.0}s: lands {ms:+.0} ms, {}, length {}",
                db(dd.snr),
                if out.len() == want.len() {
                    "exact"
                } else {
                    "differs"
                }
            )
        }
        ("ogg" | "oga" | "opus", Dec::Ogg(w)) => {
            // the page's way: the head, then the bytes from the time at the average
            // bitrate, four seconds early; the stream finds a page and drops to the target
            let Some(start) = w.audio_start() else {
                return "no head".into();
            };
            let frames = full.len() as f64 / 2.0;
            let guess = (at - 4.0).max(0.0) / (frames / f64::from(rate));
            let off = start + (guess * (data.len() - start) as f64) as usize;
            let (out, d) = run(
                Dec::Ogg(Box::new(OggPush::starting_at(target))),
                &[&data[..start], &data[off..]],
            );
            let Dec::Ogg(d) = d else { unreachable!() };
            let Some(first) = d.first_sample() else {
                return format!("{at:.0}s: no page found");
            };
            let want = &full[2 * first as usize..];
            let dd = diff(want, &out, 0);
            let ms = (first as f64 - target as f64) * 1000.0 / f64::from(rate);
            format!(
                "{at:.0}s: lands {ms:+.0} ms, {}, length {}",
                db(dd.snr),
                if out.len() == want.len() {
                    "exact"
                } else {
                    "differs"
                }
            )
        }
        _ => String::new(),
    }
}

/// The frame of `full` where `part` starts, searched within `range` frames of `guess`.
fn lag_at(full: &[f32], part: &[f32], guess: i64, range: i64) -> i64 {
    let win = 4096usize.min(part.len() / 2);
    let mut best = (f64::MAX, guess);
    let frames = (full.len() / 2) as i64;
    for f in (guess - range).max(0)..=(guess + range).min(frames - win as i64) {
        let mut e = 0f64;
        for i in 0..win {
            for c in 0..2 {
                let d = f64::from(full[2 * (f as usize + i) + c]) - f64::from(part[2 * i + c]);
                e += d * d;
            }
            if e >= best.0 {
                break;
            }
        }
        if e < best.0 {
            best = (e, f);
        }
    }
    best.1
}

/// A WAV file as f32 frames of `channels` (FFmpeg converts).
fn wav_f32(path: &std::path::Path, channels: u32) -> Option<Vec<f32>> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "f32le", "-ac", &channels.to_string(), "-"])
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

/// The reference waveform of `path` from `$AUDIOCORE_REF_WAV`, as stereo frames.
fn reference(path: &str) -> Option<Vec<f32>> {
    let dir = std::path::PathBuf::from(std::env::var_os("AUDIOCORE_REF_WAV")?);
    let stem = std::path::Path::new(path)
        .file_stem()?
        .to_string_lossy()
        .into_owned();
    let one = dir.join(format!("{stem}.wav"));
    if one.exists() {
        // a mono file doubled, as the engine plays it
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=channels",
                "-of",
                "csv=p=0",
            ])
            .arg(&one)
            .output()
            .ok()?;
        let ch: u32 = String::from_utf8_lossy(&probe.stdout).trim().parse().ok()?;
        let v = wav_f32(&one, ch.min(2))?;
        return Some(if ch == 1 {
            v.iter().flat_map(|&x| [x, x]).collect()
        } else {
            v
        });
    }
    // `$AUDIOCORE_REF_PAIR`: other channels' files ("f13,f14")
    let pair = std::env::var("AUDIOCORE_REF_PAIR").unwrap_or_else(|_| "f01,f02".into());
    let (a, b) = pair.split_once(',')?;
    let l = wav_f32(&dir.join(format!("{stem}_{a}.wav")), 1)?;
    let r = wav_f32(&dir.join(format!("{stem}_{b}.wav")), 1)?;
    Some(l.iter().zip(&r).flat_map(|(&a, &b)| [a, b]).collect())
}

fn main() -> ExitCode {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: ffmpeg_compare <file.mp3|.flac|.wav|.ogg|.aac|.loas|.m4a>...");
        return ExitCode::FAILURE;
    }
    let mut bad = 0;
    for path in &files {
        let Some(kind) = kind(path) else { continue };
        let name = std::path::Path::new(path)
            .file_name()
            .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                println!("{name}: {e}");
                bad += 1;
                continue;
            }
        };
        let started = std::time::Instant::now();
        let (ours, dec) = if matches!(kind, "aac" | "loas" | "m4a" | "mp4" | "m4b") {
            let (o, s) = run_aac(AacPush::new(), &data, 0);
            if s.errors > 0 {
                println!("     {name}: {} frames not decoded", s.errors);
            }
            (o, Dec::Aac(Box::new(s)))
        } else {
            run(new_dec(kind), &[&data])
        };
        let took = started.elapsed().as_secs_f64();
        // `$AUDIOCORE_DUMP` (a folder): our output there, `<name>.f32` (stereo f32)
        if let Some(dir) = std::env::var_os("AUDIOCORE_DUMP") {
            let bytes: Vec<u8> = ours.iter().flat_map(|x| x.to_le_bytes()).collect();
            let _ = std::fs::write(
                std::path::Path::new(&dir).join(format!("{name}.f32")),
                bytes,
            );
        }
        let (theirs, rate) = match ffmpeg(path, None) {
            Ok(v) => v,
            Err(e) => {
                println!("{name}: {e}");
                bad += 1;
                continue;
            }
        };
        // MP4: the length the file gives (its edit list), which FFmpeg does not cut to
        let edit = matches!(kind, "m4a" | "mp4" | "m4b")
            .then(|| edit_length(path, rate))
            .flatten();
        let l = lag(&theirs, &ours, 3000);
        let d = diff(&theirs, &ours, l);
        let (lo, lt) = (ours.len() / 2, theirs.len() / 2);
        let lossless = kind == "flac" || kind == "wav";
        let length_ok = match edit {
            Some(e) => lo as u64 == e && lt >= lo,
            None => lo == lt,
        };
        let ok = if lossless {
            d.snr.is_infinite() && l == 0 && length_ok
        } else {
            d.snr > 90.0 && l == 0 && length_ok
        };
        bad += usize::from(!ok);
        let secs = lo as f64 / f64::from(rate);
        let seeks: Vec<String> = [0.25, 0.5, 0.8]
            .iter()
            .map(|f| seek(kind, &data, &ours, &dec, rate, (secs * f).floor()))
            .collect();
        println!(
            "{} {name} [{kind} {rate} Hz {secs:.1}s] length {lo} vs {lt} ({:+}){}, lag {l}, \
             max {:.2e}, {}, bit-exact {:.2}% ({} frames), ours ×{:.0} real time | seeks: {}",
            if ok { "ok  " } else { "DIFF" },
            lo as i64 - lt as i64,
            edit.map_or(String::new(), |e| format!(", the file's {e}")),
            d.max,
            db(d.snr),
            d.exact,
            d.frames,
            secs / took.max(1e-9),
            seeks.join("; ")
        );
        // Vorbis: Xiph's reference decoder too: a program of `$VORBIS_REF` (libvorbisfile's
        // ov_read_float, interleaved stereo f32 on stdout, as the engine gives it), else
        // FFmpeg's wrapper of libvorbis (16-bit, its 5.1 channels not in our order)
        if let Some(reference) = reference(path) {
            for (who, x) in [("ours", &ours), ("FFmpeg", &theirs)] {
                let l = lag(&reference, x, 4096);
                let d = diff(&reference, x, l);
                println!(
                    "     {name}: {who} against the reference: length {} vs {}, lag {l}, max {:.2e}, {}",
                    x.len() / 2,
                    reference.len() / 2,
                    d.max,
                    db(d.snr)
                );
            }
        }
        // Opus: libopus, Xiph's reference library, through FFmpeg
        let opus = data.windows(8).take(1 << 12).any(|w| w == b"OpusHead");
        let lib = if opus { "libopus" } else { "libvorbis" };
        if matches!(kind, "ogg" | "oga" | "opus") {
            let reference = match std::env::var("VORBIS_REF").ok().filter(|_| !opus) {
                Some(prog) => Command::new(prog)
                    .arg(path)
                    .output()
                    .map_err(|e| e.to_string())
                    .map(|o| {
                        let v: Vec<f32> = o
                            .stdout
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|b| f32::from_le_bytes(*b))
                            .collect();
                        (v, rate)
                    }),
                None => ffmpeg(path, Some(lib)),
            };
            match reference {
                Ok((reference, _)) => {
                    for (who, x) in [("ours", &ours), ("FFmpeg's own", &theirs)] {
                        let l = lag(&reference, x, 3000);
                        let d = diff(&reference, x, l);
                        let n = reference.len() / 2;
                        println!(
                            "     {name}: {who} against {lib}: length {} vs {n}, lag {l}, max {:.2e}, {}",
                            x.len() / 2,
                            d.max,
                            db(d.snr)
                        );
                    }
                }
                Err(e) => println!("     {name}: {lib}: {e}"),
            }
        }
    }
    println!("{} files, {bad} differ", files.len());
    if bad == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
