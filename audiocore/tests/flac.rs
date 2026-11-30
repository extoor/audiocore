//! FLAC through `FlacStream`, against the WAV the file was made from: every sample the
//! same, the length the same, and a seek lands on the sample asked for.
//!
//! Real files are not in the repository: set AUDIOCORE_FLAC to `a.flac=a.wav` pairs
//! (separated by ':'), the WAV being 16- or 24-bit PCM (e.g. `flac -d` of the file).

use audiocore::flac::{FlacPush, FlacStream, HeadRead, head};

/// A WAV file's samples (16 or 24 bits), per channel, as floats like the stream's.
fn wav(bytes: &[u8]) -> (u32, Vec<Vec<f32>>) {
    assert_eq!(&bytes[..4], b"RIFF");
    let (mut at, mut channels, mut bits, mut rate) = (12, 0usize, 0u32, 0u32);
    loop {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..at + 8 + len.min(bytes.len() - at - 8)];
        if id == b"fmt " {
            channels = usize::from(u16::from_le_bytes([body[2], body[3]]));
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            bits = u32::from(u16::from_le_bytes([body[14], body[15]]));
        } else if id == b"data" {
            let width = (bits / 8) as usize;
            let scale = 1.0 / (1u64 << (bits - 1)) as f32;
            let mut out = vec![Vec::new(); channels];
            for (k, s) in body.chunks_exact(width).enumerate() {
                let v = match width {
                    2 => i32::from(i16::from_le_bytes([s[0], s[1]])),
                    3 => i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8,
                    _ => panic!("{bits} bits"),
                };
                out[k % channels].push(v as f32 * scale);
            }
            return (rate, out);
        }
        at += 8 + len + (len & 1);
    }
}

#[test]
fn flac_matches_its_wav() {
    let Ok(list) = std::env::var("AUDIOCORE_FLAC") else {
        eprintln!("AUDIOCORE_FLAC not set: real files skipped");
        return;
    };
    for pair in list.split(':').filter(|p| !p.is_empty()) {
        let (flac, wav_path) = pair.split_once('=').expect("a.flac=a.wav");
        let name = flac.rsplit('/').next().unwrap();
        let (rate, pcm) = wav(&std::fs::read(wav_path).unwrap());
        let (left, right) = (&pcm[0], &pcm[if pcm.len() > 1 { 1 } else { 0 }]);
        let mut s = FlacStream::new(std::fs::read(flac).unwrap()).expect(name);
        assert_eq!(s.sample_rate(), rate, "{name}");
        assert_eq!(s.info().samples as usize, left.len(), "{name}: length");
        // the whole stream, sample for sample
        let mut buf = vec![0f32; 2 * 4096];
        let mut i = 0;
        loop {
            let n = s.read(&mut buf);
            for k in 0..n / 2 {
                assert_eq!(buf[2 * k], left[i], "{name}: left {i}");
                assert_eq!(buf[2 * k + 1], right[i], "{name}: right {i}");
                i += 1;
            }
            if n < buf.len() {
                break;
            }
        }
        assert_eq!(i, left.len(), "{name}: samples played");
        assert!(s.ended(), "{name}: no end");
        // seeks, each to its sample
        for f in [0.0, 0.13, 0.5, 0.77, 0.999] {
            let target = (f * s.duration() * f64::from(rate)) as usize;
            let landed = s.seek(target as f64 / f64::from(rate));
            assert!(
                (landed * f64::from(rate) - target as f64).abs() < 0.5,
                "{name}: seek {f} landed {landed}"
            );
            let n = s.read(&mut buf[..64]);
            assert!(n >= 2, "{name}: nothing after a seek to {f}");
            assert_eq!(buf[0], left[target], "{name}: after a seek to {f}");
        }
        streams_as_the_player_does(&std::fs::read(flac).unwrap(), left, right, name);
        eprintln!("{name}: {} samples at {rate} Hz, identical", left.len());
    }
}

/// The player's way: the file pushed in 64 KB chunks as it downloads, every sample the
/// same; a seek as the player makes it (the head, then the bytes from the last seek point
/// before the target, the samples between skipped) lands on the target sample.
fn streams_as_the_player_does(file: &[u8], left: &[f32], right: &[f32], name: &str) {
    let mut s = FlacPush::new();
    let mut buf = vec![0f32; 2 * 4096];
    let mut i = 0;
    let mut take = |s: &mut FlacPush, i: &mut usize| loop {
        let n = s.read(&mut buf);
        for k in 0..n / 2 {
            assert_eq!(buf[2 * k], left[*i], "{name}: streamed left {i}");
            assert_eq!(buf[2 * k + 1], right[*i], "{name}: streamed right {i}");
            *i += 1;
        }
        if n < buf.len() {
            break;
        }
    };
    for part in file.chunks(64 << 10) {
        s.push(part);
        take(&mut s, &mut i);
    }
    s.finish();
    take(&mut s, &mut i);
    assert_eq!(i, left.len(), "{name}: streamed samples");
    assert!(s.ended(), "{name}: streamed, no end");
    let HeadRead::Done(h) = head(file) else {
        panic!("{name}: no head")
    };
    for f in [0.1, 0.5, 0.9] {
        let target = (f * left.len() as f64) as u64;
        let (point, offset) = h
            .seek
            .iter()
            .copied()
            .rfind(|&(s, _)| s <= target)
            .unwrap_or((0, 0));
        let mut s = FlacPush::new();
        s.push(&file[..h.first]);
        s.push(&file[h.first + offset as usize..]);
        s.skip(target - point);
        s.finish();
        let mut out = [0f32; 2];
        assert_eq!(s.read(&mut out), 2, "{name}: after a seek to {f}");
        assert_eq!(s.first_sample(), Some(point), "{name}: seek point at {f}");
        assert_eq!(out[0], left[target as usize], "{name}: seek to {f}");
    }
}
