//! AY music through `AyStream`: PT3 (and TurboSound), PT2, STC and STP modules load, play one
//! pass to an end, seek, and their length matches what other players give.
//!
//! Real modules are not in the repository: set AUDIOCORE_AY to a list of paths
//! (separated by ':'), each optionally followed by '=' and the expected length in seconds
//! and, after '@', the machine it is timed for ("p" Pentagon, "s" Spectrum 128; as
//! zxart.ee plays it), or the test checks only that garbage is refused.

use audiocore::ay::{AyStream, Format, Machine, REGS, load};
use audiocore::tracker::{CHANNELS, ROW};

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
        events_of(&bytes, machine, format, s.chips(), name);
        rows_of(&bytes, format, name);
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

/// The events of a second of play: every AY frame a row, the channels' levels and the
/// chips' registers, each register in its range.
fn events_of(bytes: &[u8], machine: Machine, format: Format, chips: usize, name: &str) {
    let mut s = AyStream::with_format(bytes, RATE, machine, format).unwrap();
    let mut buf = vec![0f32; 2 * RATE as usize];
    s.read(&mut buf);
    let mut ev = Vec::new();
    s.take_events(&mut ev);
    let (mut i, mut frames, mut audible) = (0, 0, false);
    while i < ev.len() {
        assert_eq!(
            ev[i] >> 28,
            ROW >> 28,
            "{name}: a frame starts with its row"
        );
        assert_eq!(ev[i + 1], CHANNELS | (3 * chips) as u32, "{name}: channels");
        i += 2 + (3 * chips).div_ceil(4);
        assert_eq!(ev[i], REGS | chips as u32, "{name}: registers");
        let regs: Vec<u8> = ev[i + 1..i + 1 + (14 * chips).div_ceil(4)]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(14 * chips)
            .collect();
        for r in regs.chunks(14) {
            assert!(
                r[1] < 16 && r[3] < 16 && r[5] < 16 && r[6] < 32,
                "{name}: {r:?}"
            );
            assert!(r[8] < 32 && r[9] < 32 && r[10] < 32, "{name}: {r:?}");
            assert!(r[13] < 16 || r[13] == 0xFF, "{name}: {r:?}");
            audible |= r[8..11].iter().any(|&v| v > 0);
        }
        i += 1 + (14 * chips).div_ceil(4);
        frames += 1;
    }
    assert!(frames >= 45, "{name}: {frames} frames in a second");
    assert!(audible, "{name}: silent registers");
}

/// The pattern view's rows of each position are the rows the player plays there: as
/// many, and every played row one of them (but the last position: the song ends by the
/// first chip, a TurboSound second may be cut short).
fn rows_of(bytes: &[u8], format: Format, name: &str) {
    let (mut tunes, frames) = load(bytes, format).unwrap();
    for (chip, tune) in tunes.iter_mut().enumerate() {
        let view = tune.positions();
        let mut played = vec![0usize; view.len()];
        let mut last = usize::MAX;
        tune.restart();
        for _ in 0..frames {
            tune.tick();
            if let Some((p, r)) = tune.started() {
                assert!(
                    p < view.len(),
                    "{name} chip {chip}: position {p} of {}",
                    view.len()
                );
                played[p] = played[p].max(r + 1);
                last = p;
            }
        }
        for (p, (&n, rows)) in played.iter().zip(&view).enumerate() {
            // a position played (the loop may skip some before it)
            if n > 0 && p != last {
                assert_eq!(n, rows.len(), "{name} chip {chip}: rows at position {p}");
            }
        }
    }
}

/// Register masks: what the chip keeps of each register's byte.
const MASK: [u8; 14] = [
    0xFF, 0x0F, 0xFF, 0x0F, 0xFF, 0x0F, 0x1F, 0x3F, 0x1F, 0x1F, 0x1F, 0xFF, 0xFF, 0x0F,
];

/// A PSG register dump (as `zxtune123 --convert mode=psg` writes it): each frame's
/// registers 0..=13, 13 as 0xFF when the envelope's shape was not written that frame.
fn psg_frames(b: &[u8]) -> Vec<[u8; 14]> {
    assert_eq!(&b[..3], b"PSG", "not a PSG dump");
    let (mut regs, mut frames, mut current) = ([0u8; 14], Vec::new(), None::<[u8; 14]>);
    let mut i = 16;
    while i < b.len() {
        let c = b[i];
        i += 1;
        match c {
            0xFD => break,
            0xFE | 0xFF => {
                if let Some(f) = current {
                    frames.push(f);
                }
                let n = if c == 0xFF { 1 } else { 4 * usize::from(b[i]) };
                if c == 0xFE {
                    i += 1;
                }
                let mut idle = regs;
                idle[13] = 0xFF;
                frames.extend(std::iter::repeat_n(idle, n - 1));
                current = Some(idle);
            }
            r => {
                let v = b[i];
                i += 1;
                if r < 14 {
                    let mut idle = regs;
                    idle[13] = 0xFF;
                    let f = current.get_or_insert(idle);
                    regs[usize::from(r)] = v;
                    f[usize::from(r)] = v;
                }
            }
        }
    }
    frames.extend(current);
    frames
}

/// The registers that differ where they are heard: a channel's tone only when it has a
/// level, the envelope's period only when a channel takes the envelope.
fn heard_differences(a: &[u8; 14], b: &[u8; 14]) -> Vec<usize> {
    let m = |f: &[u8; 14], r: usize| {
        if r == 13 && f[13] == 0xFF {
            0xFF
        } else {
            f[r] & MASK[r]
        }
    };
    let envelope = |f: &[u8; 14]| f[8..11].iter().any(|&v| v & 0x10 != 0);
    (0..14)
        .filter(|&r| m(a, r) != m(b, r))
        .filter(|&r| r > 5 || m(a, 8 + r / 2) != 0 || m(b, 8 + r / 2) != 0)
        .filter(|&r| !(r == 11 || r == 12) || envelope(a) || envelope(b))
        .collect()
}

/// The replayers' registers, frame by frame, are another player's: set AUDIOCORE_AY_PSG
/// to a list of `module=dump.psg` or folders (separated by ':'; in a folder, every AY
/// module with its dump beside it, `a.stp.psg`; AUDIOCORE_AY_PSG_EXT keeps one
/// extension), the dumps made by ZXTune
/// (`zxtune123 --convert mode=psg,filename=a.psg a.stp`). Its dump ends a frame short of
/// the song and, on its last frame, may already read the loop's first row: that frame is
/// not compared.
#[test]
fn matches_psg_dumps() {
    let Ok(list) = std::env::var("AUDIOCORE_AY_PSG") else {
        eprintln!("AUDIOCORE_AY_PSG not set: dumps skipped");
        return;
    };
    // a folder: every module in it with its dump beside it (`a.stp.psg`)
    let mut items: Vec<(String, String)> = Vec::new();
    for item in list.split(':').filter(|p| !p.is_empty()) {
        if let Some((path, dump)) = item.split_once('=') {
            items.push((path.to_owned(), dump.to_owned()));
        } else {
            let mut dir: Vec<_> = std::fs::read_dir(item)
                .unwrap()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect();
            dir.sort();
            for p in dir {
                let dump = format!("{}.psg", p.display());
                let ay = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(Format::from_extension)
                    .is_some();
                if ay && std::path::Path::new(&dump).exists() {
                    items.push((p.display().to_string(), dump));
                }
            }
        }
    }
    let only = std::env::var("AUDIOCORE_AY_PSG_EXT").ok();
    let mut failures = Vec::new();
    for (path, dump) in &items {
        if let Some(ext) = &only
            && !path.to_ascii_lowercase().ends_with(&format!(".{ext}"))
        {
            continue;
        }
        let (path, dump) = (path.as_str(), dump.as_str());
        let name = path.rsplit('/').next().unwrap();
        let format = name
            .rsplit_once('.')
            .and_then(|(_, e)| Format::from_extension(e))
            .unwrap_or(Format::Pt3);
        let (mut tunes, frames) = load(&std::fs::read(path).unwrap(), format)
            .or_else(|| load(&std::fs::read(path).unwrap(), Format::Pt3))
            .unwrap_or_else(|| panic!("{name}: not loaded"));
        let reference = psg_frames(&std::fs::read(dump).unwrap());
        let tune = &mut tunes[0];
        let n = reference.len().saturating_sub(1).min(frames as usize);
        let mut first = None;
        let mut differing = 0;
        for (k, want) in reference.iter().take(n).enumerate() {
            tune.tick();
            let diff = heard_differences(want, &tune.regs());
            if !diff.is_empty() {
                differing += 1;
                first.get_or_insert((k, diff));
            }
        }
        eprintln!("{name}: {n} frames, {differing} differ");
        if let Some((k, diff)) = first {
            failures.push(format!(
                "{name}: {differing} of {n} frames differ, first {k} (registers {diff:?})"
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
