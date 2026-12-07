//! WAV through `WavPush` on real files: pushed in 64 KB chunks, every frame of the data
//! comes out and the stream ends; a seek the player's way (the head, then the bytes from
//! a frame) gives the same samples as reading straight through.
//!
//! Real files are not in the repository: set AUDIOCORE_WAV to paths separated by ':'.

use audiocore::wav::{WavPush, parse};

fn play(s: &mut WavPush, bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![0f32; 4096];
    for part in bytes.chunks(64 * 1024) {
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

#[test]
fn real_files() {
    let Ok(paths) = std::env::var("AUDIOCORE_WAV") else {
        return;
    };
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let info = parse(&bytes).unwrap_or_else(|| panic!("{path}: not a WAV it plays"));
        let mut s = WavPush::new();
        let all = play(&mut s, &bytes);
        assert!(s.ended(), "{path}");
        let frames = (all.len() / 2) as u64;
        if info.samples > 0 {
            assert_eq!(frames, info.samples, "{path}");
        }
        let at = frames / 3;
        let mut s = WavPush::starting_at(at);
        s.push(&bytes[..info.start]);
        let from = info.start + (at * u64::from(info.block)) as usize;
        let rest = play(&mut s, &bytes[from..]);
        assert_eq!(rest, all[2 * at as usize..], "{path}: from frame {at}");
        eprintln!(
            "{path}: {} Hz, {} ch, {} bit{}, {:.2} s",
            info.rate,
            info.channels,
            info.bits,
            if info.float { " float" } else { "" },
            frames as f64 / f64::from(info.rate)
        );
    }
}
