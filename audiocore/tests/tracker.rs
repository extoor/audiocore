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
