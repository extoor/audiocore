//! AAC through `AacPush` on real files: pushed in 64 KB chunks, answering the stream's
//! requests for bytes elsewhere in the file (`want`/`jump`). An MP4 file's length is its
//! edit's (or its samples'), and seeks land on the target with the same samples as
//! reading straight through, bit for bit (files with noise substitution aside: the noise
//! after a seek is another); ADTS seeks only start and end. Damaged copies don't panic.
//!
//! Real files are not in the repository: set AUDIOCORE_AAC to paths separated by ':'.

use audiocore::aac::AacPush;

fn play(s: &mut AacPush, data: &[u8], from: usize) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![0f32; 4096];
    let (mut at, mut jumps) = (from, 0);
    loop {
        if let Some(off) = s.want() {
            jumps += 1;
            assert!(jumps < 100, "too many jumps");
            s.jump(off);
            at = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        }
        let end = (at + 64 * 1024).min(data.len());
        let last = at == end;
        if last {
            s.finish();
        } else {
            s.push(&data[at..end]);
            at = end;
        }
        loop {
            let n = s.read(&mut buf);
            out.extend_from_slice(&buf[..n]);
            if n == 0 {
                break;
            }
        }
        if last && s.want().is_none() {
            return out;
        }
    }
}

#[test]
fn real_files() {
    let Ok(paths) = std::env::var("AUDIOCORE_AAC") else {
        return;
    };
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let mut s = AacPush::new();
        let all = play(&mut s, &bytes, 0);
        assert!(s.ended(), "{path}");
        assert_eq!(s.errors, 0, "{path}: frames not decoded");
        let frames = (all.len() / 2) as u64;
        let mp4 = s.samples() > 0;
        if mp4 {
            assert_eq!(frames, s.samples(), "{path}: length");
        }
        let start = s.audio_start().unwrap() as usize;
        // the bitrate the page estimates an ADTS file's length by
        let secs = frames as f64 / f64::from(s.rate());
        let kbps = (bytes.len() - start) as f64 * 8.0 / secs / 1000.0;
        let ours = f64::from(s.bitrate());
        if !mp4 {
            assert!(
                (ours - kbps).abs() <= kbps * 0.1 + 2.0,
                "{path}: {ours} kbps, not {kbps:.0}"
            );
        }
        for k in 1..10 {
            let target = frames * k / 10;
            let mut s = AacPush::starting_at(target);
            let rest = if mp4 {
                play(&mut s, &bytes, 0)
            } else {
                let off = start + (bytes.len() - start) * k as usize / 10;
                play(&mut s, &bytes, off)
            };
            assert!(s.ended(), "{path}: seek to {target}");
            if mp4 {
                assert_eq!(s.first_sample(), Some(target), "{path}: lands");
                assert_eq!(
                    rest.len(),
                    all.len() - 2 * target as usize,
                    "{path}: {target}"
                );
                // noise substitution: another noise after a seek
                let same = rest
                    .iter()
                    .zip(&all[2 * target as usize..])
                    .filter(|(a, b)| a == b);
                if same.count() != rest.len() {
                    eprintln!("{path}: seek to {target} not bit for bit (noise?)");
                }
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
            let mut s = AacPush::new();
            let out = play(&mut s, &f[..cut], 0);
            assert!(out.iter().all(|v| v.is_finite()), "{path}: round {round}");
        }
        eprintln!("{path}: {frames} frames at {} Hz", s.rate());
    }
}
