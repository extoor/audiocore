//! DSD (DSF, DSDIFF) through `DsdPush` on real files: pushed in 64 KB chunks, every frame
//! comes out and the stream ends; a seek the player's way (the head, then the bytes from
//! a seek unit before the time, the warm-up dropped) gives the same samples as reading
//! straight through, bit for bit.
//!
//! Real files are not in the repository: set AUDIOCORE_DSD to paths separated by ':'
//! (`examples/dsd_encode.rs` makes some from any music).

use audiocore::dsd::{DsdPush, parse};

fn play(s: &mut DsdPush, parts: &[&[u8]]) -> Vec<f32> {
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

#[test]
fn real_files() {
    let Ok(paths) = std::env::var("AUDIOCORE_DSD") else {
        return;
    };
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let info = parse(&bytes).unwrap_or_else(|| panic!("{path}: not a DSD file it plays"));
        let mut s = DsdPush::new();
        let all = play(&mut s, &[&bytes]);
        assert!(s.ended(), "{path}");
        assert_eq!((all.len() / 2) as u64, info.frames(), "{path}");
        assert!(all.iter().all(|v| v.is_finite() && v.abs() < 2.0), "{path}");
        let g = info.granule();
        for target in [info.warmup(), info.frames() / 3, info.frames() - 1] {
            let first = (target - info.warmup()) / g * g;
            let mut s = DsdPush::starting_at(first, target - first);
            let from = info.start + (first / g * info.granule_bytes()) as usize;
            let rest = play(&mut s, &[&bytes[..info.start], &bytes[from..]]);
            assert_eq!(
                rest,
                all[2 * target as usize..],
                "{path}: from frame {target}"
            );
        }
        eprintln!(
            "{path}: {} Hz, {} ch -> {} Hz, {:.2} s",
            info.dsd_rate,
            info.channels,
            info.rate(),
            info.samples as f64 / f64::from(info.dsd_rate)
        );
    }
}
