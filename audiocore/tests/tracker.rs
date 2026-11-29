//! Tracker modules through `TrackerStream`: they load, play to an end, know their
//! length, seek, and can be created and dropped over and over.
//!
//! Real modules are not in the repository: set AUDIOCORE_MODS to a list of paths
//! (separated by ':'), or the test checks only that garbage is refused.

use audiocore::tracker::TrackerStream;

const RATE: u32 = 44_100;

fn render_all(t: &mut TrackerStream) -> usize {
    let mut buf = vec![0f32; 4096];
    let mut frames = 0;
    loop {
        let n = t.read(&mut buf);
        frames += n / 2;
        if n < buf.len() {
            return frames;
        }
    }
}

#[test]
fn modules_play() {
    assert!(
        TrackerStream::new(&[0u8; 1000], RATE).is_none(),
        "garbage is not a module"
    );
    assert!(TrackerStream::new(&[], RATE).is_none());
    let Ok(list) = std::env::var("AUDIOCORE_MODS") else {
        eprintln!("AUDIOCORE_MODS not set: real modules skipped");
        return;
    };
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let name = path.rsplit('/').next().unwrap();
        let mut t =
            TrackerStream::new(&bytes, RATE).unwrap_or_else(|| panic!("{name}: not loaded"));
        let duration = t.duration();
        let frames = render_all(&mut t);
        assert!(t.ended(), "{name}: no end");
        let played = frames as f64 / f64::from(RATE);
        // the length estimate is row-granular: within a few percent of what plays
        assert!(
            (played - duration).abs() < duration * 0.05 + 1.0,
            "{name}: duration {duration:.1} s, played {played:.1} s"
        );
        // a seek lands on a row near the target and plays on from there
        let target = duration / 2.0;
        let at = t.seek(target);
        assert!(
            at <= target + 0.001 && target - at < 2.0,
            "{name}: seek to {target:.1} landed at {at:.1}"
        );
        assert!(!t.ended());
        let rest = render_all(&mut t) as f64 / f64::from(RATE);
        assert!(
            (rest - (played - at)).abs() < played * 0.05 + 1.0,
            "{name}: after the seek {rest:.1} s, expected about {:.1}",
            played - at
        );
        eprintln!(
            "{name}: {duration:.1} s ({played:.1} s played), seek to {target:.1} → {at:.1}, then {rest:.1} s"
        );
    }
    // memory: many modules made and dropped (the module is given back in Drop)
    if let Some(path) = list.split(':').find(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        for _ in 0..300 {
            let mut t = TrackerStream::new(&bytes, RATE).unwrap();
            let mut buf = vec![0f32; 256];
            t.read(&mut buf);
        }
    }
}

/// The pattern view's data: the player's rows are rows of the parsed patterns (the
/// same numbering), starting where the file's order list starts, with the channels'
/// volumes on every tick.
#[test]
fn rows_match_the_patterns() {
    use audiocore::tracker::{CHANNELS, ROW};
    let Ok(list) = std::env::var("AUDIOCORE_MODS") else {
        return;
    };
    for path in list.split(':').filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path).unwrap();
        let name = path.rsplit('/').next().unwrap();
        let mut t = TrackerStream::new(&bytes, RATE).unwrap();
        let Some(pat) = t.patterns().map(<[u8]>::to_vec) else {
            eprintln!("{name}: no pattern view (format)");
            continue;
        };
        // the byte form: kind, channels, count, the order list, then rows and cells per
        // pattern
        let channels = usize::from(pat[1]);
        let count = usize::from(u16::from_le_bytes([pat[2], pat[3]]));
        let orders = usize::from(u16::from_le_bytes([pat[4], pat[5]]));
        assert!(orders > 0, "{name}: an order list");
        assert!(
            pat[6..6 + orders].iter().all(|&o| usize::from(o) < count),
            "{name}: orders name existing patterns"
        );
        let mut rows = Vec::new();
        let mut at = 6 + orders;
        for _ in 0..count {
            let r = usize::from(u16::from_le_bytes([pat[at], pat[at + 1]]));
            rows.push(r);
            at += 2 + r * channels * 5;
        }
        assert_eq!(at, pat.len(), "{name}: byte form adds up");
        // the first order: MOD at 952 (31 samples), XM at 80
        let first = if bytes.starts_with(b"Extended Module: ") {
            bytes[80]
        } else {
            bytes[952]
        };

        let mut buf = vec![0f32; 2048];
        let (mut ev, mut seen, mut ticks) = (Vec::new(), 0usize, 0usize);
        let mut first_row = None;
        loop {
            let n = t.read(&mut buf);
            t.take_events(&mut ev);
            let mut i = 0;
            while i < ev.len() {
                let w = ev[i];
                match w & 0xF000_0000 {
                    ROW => {
                        let (p, r) = (((w >> 10) & 0x3_FFFF) as usize, (w & 0x3FF) as usize);
                        assert!(
                            p < count && r < rows[p],
                            "{name}: row {p}:{r} not in the patterns"
                        );
                        first_row.get_or_insert(p);
                        seen += 1;
                        i += 1;
                    }
                    CHANNELS => {
                        assert_eq!((w & 0xFFFF) as usize, channels, "{name}: channel count");
                        ticks += 1;
                        i += 1 + channels.div_ceil(4);
                    }
                    _ => panic!("{name}: unknown event word {w:#x}"),
                }
            }
            ev.clear();
            if n < buf.len() {
                break;
            }
        }
        assert_eq!(
            first_row,
            Some(usize::from(first)),
            "{name}: starts at the first order"
        );
        assert!(
            seen > 0 && ticks >= seen,
            "{name}: rows {seen}, ticks {ticks}"
        );
        eprintln!("{name}: {count} patterns, {channels} channels, {seen} rows, {ticks} ticks");
    }
}
