//! Ogg Vorbis and Opus through `OggPush` on real files: pushed in 64 KB chunks, the stream
//! ends and its length is the last page's granule position (of a chained file, the links'
//! together; Opus' pre-skip off); seeks the player's way (the head, then the bytes from
//! before the time; into a chained file's later link, from the start) land on the target
//! and give the same samples as reading straight through, bit for bit; damaged copies
//! don't panic.
//!
//! Real files are not in the repository: set AUDIOCORE_OGG to paths separated by ':'.

use audiocore::ogg::OggPush;

fn play(s: &mut OggPush, parts: &[&[u8]]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![0f32; 4096];
    for part in parts {
        for c in part.chunks(64 * 1024) {
            s.push(c);
            loop {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                if n < buf.len() {
                    break;
                }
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

/// The links' lengths: each stream's last granule position, less its Opus pre-skip.
fn links(b: &[u8]) -> Vec<u64> {
    let mut out: Vec<(u32, u64, u64)> = Vec::new();
    let mut at = 0;
    while let Some(i) = b[at..].windows(4).position(|w| w == b"OggS") {
        let p = at + i;
        at = p + 4;
        if p + 27 > b.len() {
            break;
        }
        let serial = u32::from_le_bytes(b[p + 14..p + 18].try_into().unwrap());
        let granule = u64::from_le_bytes(b[p + 6..p + 14].try_into().unwrap());
        let body = p + 27 + usize::from(b[p + 26]);
        if b[p + 5] & 2 != 0 {
            let skip = if b[body..].starts_with(b"OpusHead") {
                u64::from(u16::from_le_bytes([b[body + 10], b[body + 11]]))
            } else {
                0
            };
            out.push((serial, 0, skip));
        } else if let Some(l) = out.iter_mut().rfind(|l| l.0 == serial)
            && granule != u64::MAX
        {
            l.1 = granule;
        }
    }
    out.iter().map(|l| l.1 - l.2).collect()
}

#[test]
fn real_files() {
    let Ok(paths) = std::env::var("AUDIOCORE_OGG") else {
        return;
    };
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let mut s = OggPush::new();
        let all = play(&mut s, &[&bytes]);
        assert!(s.ended(), "{path}");
        let frames = (all.len() / 2) as u64;
        let links = links(&bytes);
        let opus = bytes.windows(8).take(1 << 12).any(|w| w == b"OpusHead");
        assert_eq!(frames, links.iter().sum::<u64>(), "{path}: length");
        let start = s.audio_start().unwrap();
        let rate = u64::from(s.info().unwrap().rate);
        for k in 1..10 {
            let target = frames * k / 10;
            // the bytes from four seconds before the time, at the average bitrate
            let guess = target.saturating_sub(4 * rate) as f64 / frames as f64;
            let off = if target < links[0] {
                start + (guess * (bytes.len() - start) as f64) as usize
            } else {
                start
            };
            let mut s = OggPush::starting_at(target);
            let rest = play(&mut s, &[&bytes[..start], &bytes[off..]]);
            let first = s.first_sample().unwrap();
            assert_eq!(first, target, "{path}: lands at {first}, not {target}");
            let want = &all[2 * target as usize..];
            assert_eq!(rest.len(), want.len(), "{path}: length from frame {target}");
            if opus {
                // Opus' decoder state after a seek is not the one of reading straight
                // through: it converges (RFC 7845 4.6) to within the decoder's precision
                let (sig, err) = rest.iter().zip(want).fold((0f64, 0f64), |(s, e), (a, b)| {
                    (s + f64::from(*b).powi(2), e + f64::from(a - b).powi(2))
                });
                let db = 10.0 * (sig / err.max(1e-30)).log10();
                assert!(db > 60.0, "{path}: from frame {target}: {db:.1} dB");
            } else {
                assert_eq!(rest, want, "{path}: from frame {target}");
            }
        }
        // damaged copies: bytes changed here and there, cut short
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for round in 0..200 {
            let mut f = bytes.clone();
            for _ in 0..1 + round % 20 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let at = (seed % f.len() as u64) as usize;
                f[at] = (seed >> 32) as u8;
            }
            let cut = f.len() - (seed as usize % (f.len() / 4));
            let mut s = OggPush::new();
            let out = play(&mut s, &[&f[..cut]]);
            assert!(s.ended(), "{path}: round {round}");
            assert!(out.iter().all(|v| v.is_finite()), "{path}: round {round}");
        }
        eprintln!("{path}: {frames} frames at {rate} Hz");
    }
}
