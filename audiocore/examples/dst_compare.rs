//! DST against the reference outputs of the MPEG-4 conformance streams (ISO/IEC 14496-26):
//! each compressed stream (an MP4 of DST frames) decoded frame by frame and compared with
//! its reference (an MP4 of the same frames as plain DSD), byte for byte; and the speed.
//!
//!   cargo run --release -p audiocore --example dst_compare -- <compressed dir> <reference dir> [<out dir>]
//!
//! Then the same frames as DSDIFF files, DST (`FRTE`, `DSTF` chunks, the `DSTI` index)
//! and plain (the reference's), are played through the engine's DSD stream: their PCM
//! must be the same, bit for bit, from the start and after seeks (from the index, and
//! from a place guessed by the average frame size, which finds the next frame). With an
//! out dir, both files are written there (`<name>.dst.dff`, `<name>.dsd.dff`), for other
//! players.
//!
//! The rate is from the name (`DST_<n>_<m>_064.mp4`: DSD64, `_128`, `_256`), the channels
//! from the reference frames' size.

use audiocore::dsd::{DsdPush, parse};
use audiocore::dst::Dst;
use std::process::ExitCode;
use std::time::Instant;

/// A box's body inside `b[from..to]` by its path of types.
fn find<'a>(b: &'a [u8], mut at: usize, to: usize, path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    while at + 8 <= to {
        let n = u32::from_be_bytes(b[at..at + 4].try_into().ok()?) as usize;
        if n < 8 || at + n > to {
            return None;
        }
        if &b[at + 4..at + 8] == path[0] {
            if path.len() == 1 {
                return Some(&b[at + 8..at + n]);
            }
            if let Some(r) = find(b, at + 8, at + n, &path[1..]) {
                return Some(r);
            }
        }
        at += n;
    }
    None
}

/// The samples of the file's first track.
fn samples(b: &[u8]) -> Option<Vec<&[u8]>> {
    let stbl = find(
        b,
        0,
        b.len(),
        &[b"moov", b"trak", b"mdia", b"minf", b"stbl"],
    )?;
    let u = |x: &[u8], i: usize| u32::from_be_bytes(x[i..i + 4].try_into().unwrap()) as usize;
    let stsz = find(stbl, 0, stbl.len(), &[b"stsz"])?;
    let (fixed, count) = (u(stsz, 4), u(stsz, 8));
    let sizes: Vec<usize> = (0..count)
        .map(|i| {
            if fixed > 0 {
                fixed
            } else {
                u(stsz, 12 + 4 * i)
            }
        })
        .collect();
    let stco = find(stbl, 0, stbl.len(), &[b"stco"])?;
    let offsets: Vec<usize> = (0..u(stco, 4)).map(|i| u(stco, 8 + 4 * i)).collect();
    let stsc = find(stbl, 0, stbl.len(), &[b"stsc"])?;
    let runs: Vec<(usize, usize)> = (0..u(stsc, 4))
        .map(|i| (u(stsc, 8 + 12 * i), u(stsc, 12 + 12 * i)))
        .collect();
    let (mut out, mut s) = (Vec::new(), 0);
    for (c, &off) in offsets.iter().enumerate() {
        let per = runs.iter().rev().find(|r| r.0 <= c + 1)?.1;
        let mut at = off;
        for _ in 0..per {
            if s >= count {
                break;
            }
            out.push(b.get(at..at + sizes[s])?);
            at += sizes[s];
            s += 1;
        }
    }
    Some(out)
}

fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut c = id.to_vec();
    c.extend_from_slice(&(body.len() as u64).to_be_bytes());
    c.extend_from_slice(body);
    if body.len() % 2 == 1 {
        c.push(0);
    }
    c
}

/// A DSDIFF file of the frames: DST (`dst`) or plain DSD; and where its frames' chunks
/// start (DST).
fn dff(frames: &[&[u8]], ch: usize, rate: u32, dst: bool) -> (Vec<u8>, Vec<usize>) {
    let mut prop = b"SND ".to_vec();
    prop.extend(chunk(b"FS  ", &rate.to_be_bytes()));
    let mut chnl = (ch as u16).to_be_bytes().to_vec();
    for id in [b"SLFT", b"SRGT", b"C   ", b"LFE ", b"LS  ", b"RS  "]
        .iter()
        .take(ch)
    {
        chnl.extend_from_slice(*id);
    }
    prop.extend(chunk(b"CHNL", &chnl));
    prop.extend(chunk(
        b"CMPR",
        if dst {
            b"DST \x0bDST Encoded\0"
        } else {
            b"DSD \x0enot compressed\0"
        },
    ));
    let mut form = b"DSD ".to_vec();
    form.extend(chunk(b"FVER", &0x0105_0000u32.to_be_bytes()));
    form.extend(chunk(b"PROP", &prop));
    let mut at = Vec::new();
    if dst {
        let mut frte = (frames.len() as u32).to_be_bytes().to_vec();
        frte.extend_from_slice(&75u16.to_be_bytes());
        let mut body = chunk(b"FRTE", &frte);
        // the chunks' places in the file: FRM8 head (16), the form so far, DST head (12)
        let base = 16 + form.len() - 4 + 12;
        let mut index = Vec::new();
        for f in frames {
            at.push(base + body.len());
            index.extend_from_slice(&((base + body.len()) as u64).to_be_bytes());
            index.extend_from_slice(&(f.len() as u32).to_be_bytes());
            body.extend(chunk(b"DSTF", f));
        }
        form.extend(chunk(b"DST ", &body));
        form.extend(chunk(b"DSTI", &index));
    } else {
        form.extend(chunk(b"DSD ", &frames.concat()));
    }
    form.extend(chunk(b"DIIN", &chunk(b"DITI", b"\0\0\0\x05title")));
    (chunk(b"FRM8", &form), at)
}

/// The PCM of a file's bytes from `from` on (the head first if not 0), a stream starting
/// at frame `first` and dropping `skip`.
fn play(file: &[u8], from: usize, first: u64, skip: u64) -> Vec<f32> {
    let mut s = DsdPush::starting_at(first, skip);
    let start = parse(file).map_or(0, |i| i.start);
    if from > 0 {
        s.push(&file[..start]);
    }
    let (mut out, mut buf) = (Vec::new(), vec![0f32; 4096]);
    for part in file[from..].chunks(65_536) {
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

/// The DST and plain files of the frames play the same, and seek the same (and what was
/// seen).
fn same_files(
    c: &[&[u8]],
    r: &[&[u8]],
    ch: usize,
    rate: u32,
    out: Option<&str>,
    name: &str,
) -> (bool, String) {
    let (dst, at) = dff(c, ch, rate, true);
    let (plain, _) = dff(r, ch, rate, false);
    if let Some(dir) = out {
        let base = name.trim_end_matches(".mp4");
        std::fs::write(format!("{dir}/{base}.dst.dff"), &dst).unwrap();
        std::fs::write(format!("{dir}/{base}.dsd.dff"), &plain).unwrap();
    }
    let info = parse(&dst).unwrap();
    let pinfo = parse(&plain).unwrap();
    let (a, b) = (play(&dst, 0, 0, 0), play(&plain, 0, 0, 0));
    let mut ok = a == b && a.len() as u64 == 2 * info.frames();
    let mut note = format!("{} frames out", a.len() / 2);
    // seeks: to a DST frame from the index (exact) and from a guess (a little early,
    // the stream finds the next frame); the plain file from its seek unit
    let g = info.granule();
    for unit in [1u64, c.len() as u64 / 3, c.len() as u64 - 2] {
        let first = unit * g;
        let skip = info.warmup() + 17;
        let want = play(
            &plain,
            pinfo.start + (first / pinfo.granule()) as usize * pinfo.granule_bytes() as usize,
            first,
            skip,
        );
        let exact = play(&dst, at[unit as usize], first, skip);
        let early = play(&dst, at[unit as usize] - 100, first, skip);
        let guess = info.start + (unit * info.granule_bytes()) as usize;
        let guessed = play(&dst, guess.min(dst.len() - 1), first, skip);
        ok &= exact == want && early == want && !want.is_empty();
        note += &format!(
            "; seek {unit}: {} {} (guess {})",
            if exact == want { "=" } else { "≠" },
            if early == want { "=" } else { "≠" },
            if guessed == want { "=" } else { "near" },
        );
    }
    (ok, note)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dir, refs, dest) = match &args[..] {
        [d, r] => (d, r, None),
        [d, r, o] => (d, r, Some(o.as_str())),
        _ => {
            eprintln!("нужно: <папка сжатых> <папка эталонов> [<папка для файлов DFF>]");
            return ExitCode::FAILURE;
        }
    };
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("папка")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("DST_") && n.ends_with(".mp4"))
        .collect();
    names.sort();
    let mut bad = 0;
    for name in &names {
        let Ok(r) = std::fs::read(format!("{refs}/{name}")) else {
            continue;
        };
        let c = std::fs::read(format!("{dir}/{name}")).unwrap();
        let fs: u32 = name[name.len() - 7..name.len() - 4].parse().unwrap_or(64);
        let rate = fs * 44_100;
        let (cs, rs) = (samples(&c).unwrap(), samples(&r).unwrap());
        let per_ch = (rate / 75 / 8) as usize;
        let ch = rs[0].len() / per_ch;
        let mut d = Dst::new(ch, rate).unwrap();
        let mut out = vec![0u8; per_ch * ch];
        let (mut same, mut errors, mut bytes_off) = (0, 0, 0usize);
        let t = Instant::now();
        for (f, want) in cs.iter().zip(&rs) {
            if d.decode(f, &mut out).is_err() {
                errors += 1;
            }
            let diff = out.iter().zip(want.iter()).filter(|(a, b)| a != b).count();
            if diff == 0 && want.len() == out.len() {
                same += 1;
            }
            bytes_off += diff;
        }
        let secs = cs.len() as f64 / 75.0;
        let speed = secs / t.elapsed().as_secs_f64();
        let files = same_files(&cs, &rs, ch, rate, dest, name);
        let ok = same == cs.len() && cs.len() == rs.len() && files.0;
        if !ok {
            bad += 1;
        }
        println!(
            "{} {name}: {ch} ch, DSD{fs}, {} frames ({} reference), {same} the same, {errors} errors, {bytes_off} bytes differ, ×{speed:.0} real time",
            if ok { "ok  " } else { "DIFF" },
            cs.len(),
            rs.len()
        );
        println!("     {}", files.1);
    }
    println!("{} streams, {bad} differ", names.len());
    if bad == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
