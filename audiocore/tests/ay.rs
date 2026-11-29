//! AY music through `AyStream`: PT3 (and TurboSound), PT2 and STC modules load, play one
//! pass to an end, seek, and their length matches what other players give.
//!
//! Real modules are not in the repository: set AUDIOCORE_AY to a list of paths
//! (separated by ':'), each optionally followed by '=' and the expected length in seconds
//! and, after '@', the machine it is timed for ("p" Pentagon, "s" Spectrum 128; as
//! zxart.ee plays it), or the test checks only that garbage is refused.

use audiocore::ay::{AyStream, Format, Machine};

const RATE: u32 = 44_100;

#[test]
fn pt3_plays() {
    assert!(AyStream::new(&[0u8; 1000], RATE, Machine::Pentagon).is_none());
    assert!(AyStream::new(b"ProTracker 3.5 compilation of", RATE, Machine::Pentagon).is_none());
    let Ok(list) = std::env::var("AUDIOCORE_AY") else {
        eprintln!("AUDIOCORE_AY not set: real modules skipped");
        return;
    };
    let mut mismatches = Vec::new();
    for item in list.split(':').filter(|p| !p.is_empty()) {
        let (path, expected) = match item.split_once('=') {
            Some((p, t)) => (p, Some(t)),
            None => (item, None),
        };
        let (expected, machine) = match expected.map(|t| t.split_once('@').unwrap_or((t, "p"))) {
            Some((t, m)) => (
                Some(t.parse::<f64>().unwrap()),
                if m == "s" {
                    Machine::Spectrum128
                } else {
                    Machine::Pentagon
                },
            ),
            None => (None, Machine::Pentagon),
        };
        let name = path.rsplit('/').next().unwrap();
        let format = name
            .rsplit_once('.')
            .and_then(|(_, e)| Format::from_extension(e))
            .unwrap_or(Format::Pt3);
        let bytes = std::fs::read(path).unwrap();
        let mut s = AyStream::with_format(&bytes, RATE, machine, format)
            .unwrap_or_else(|| panic!("{name}: not loaded"));
        let duration = s.duration();
        let mut buf = vec![0f32; 8192];
        let (mut frames, mut peak) = (0usize, 0f32);
        loop {
            let n = s.read(&mut buf);
            frames += n / 2;
            peak = buf[..n].iter().fold(peak, |p, &x| p.max(x.abs()));
            if n < buf.len() {
                break;
            }
        }
        let played = frames as f64 / f64::from(RATE);
        assert!(s.ended(), "{name}: no end");
        assert!(
            (played - duration).abs() < 0.05,
            "{name}: {played} s played, {duration} s long"
        );
        assert!(peak > 0.05 && peak <= 1.0, "{name}: peak {peak}");
        if let Some(e) = expected
            && (duration - e).abs() >= 0.1
        {
            mismatches.push(format!("{name}: {duration:.2} s, zxart says {e:.2} s"));
        }
        // a seek half way, then the rest
        let at = s.seek(duration / 2.0);
        assert!(
            (at - duration / 2.0).abs() < 0.05,
            "{name}: seek landed at {at}"
        );
        let mut rest = 0usize;
        loop {
            let n = s.read(&mut buf);
            rest += n / 2;
            if n < buf.len() {
                break;
            }
        }
        let rest = rest as f64 / f64::from(RATE);
        assert!(
            (rest - (duration - at)).abs() < 0.05,
            "{name}: {rest} s after the seek"
        );
        eprintln!(
            "{name}: {} chip(s), {duration:.2} s{}, peak {peak:.2}",
            s.chips(),
            expected
                .map(|e| format!(" (zxart {e:.2})"))
                .unwrap_or_default()
        );
    }
    assert!(mismatches.is_empty(), "lengths:\n{}", mismatches.join("\n"));
}
