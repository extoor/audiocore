//! Ogg Vorbis through `OggPush` on real files: pushed in 64 KB chunks, the stream ends
//! and its length is the last page's granule position; seeks the player's way (the head,
//! then the bytes from before the time) land on the target and give the same samples as
//! reading straight through, bit for bit; damaged copies don't panic.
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

/// The granule position of the file's last page.
fn last_granule(b: &[u8]) -> u64 {
    let at = b.windows(4).rposition(|w| w == b"OggS").unwrap();
    u64::from_le_bytes(b[at + 6..at + 14].try_into().unwrap())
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
        assert_eq!(frames, last_granule(&bytes), "{path}: length");
        let start = s.audio_start().unwrap();
        let rate = u64::from(s.info().unwrap().rate);
        for k in 1..10 {
            let target = frames * k / 10;
            // the bytes from two seconds before the time, at the average bitrate
            let guess = target.saturating_sub(2 * rate) as f64 / frames as f64;
            let off = start + (guess * (bytes.len() - start) as f64) as usize;
            let mut s = OggPush::starting_at(target);
            let rest = play(&mut s, &[&bytes[..start], &bytes[off..]]);
            let first = s.first_sample().unwrap();
            assert_eq!(first, target, "{path}: lands at {first}, not {target}");
            assert_eq!(
                rest,
                all[2 * target as usize..],
                "{path}: from frame {target}"
            );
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
