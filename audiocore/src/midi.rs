//! MIDI (`.mid`, Standard MIDI File, formats 0 and 1) on a SoundFont, by rustysynth's
//! synthesizer. The file is read here: its tracks merged into one list of channel
//! messages timed in seconds (the tempo map applied), the notes it sounds found before
//! it plays (for the SoundFont's parts to download, [`crate::sf2`]), and a seek: the
//! controllers and programs up to the time, no notes.
//!
//! The file is loaded whole (a format 1 file's tracks follow each other: nothing plays
//! before the last is in; MIDI files are small).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::collections::BTreeSet;
use std::sync::Arc;

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

/// A channel message at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub time: f64,
    /// Status (with the channel), data 1, data 2.
    pub msg: [u8; 3],
}

/// A MIDI file read.
#[derive(Debug, Clone, Default)]
pub struct Song {
    pub events: Vec<Event>,
    /// The time of the last event, seconds.
    pub length: f64,
    /// The first track's name, the copyright notice (meta events 3 and 2).
    pub title: String,
    pub copyright: String,
}

/// A variable-length quantity at `*at`.
fn vlq(b: &[u8], at: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..4 {
        let c = *b.get(*at)?;
        *at += 1;
        v = (v << 7) | u32::from(c & 0x7f);
        if c & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn text(b: &[u8]) -> String {
    // Latin-1 or ASCII mostly; anything else as it decodes
    let s: String = b.iter().map(|&c| char::from(c)).collect();
    s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .to_string()
}

/// An event before the times: tick, track, its place in the file, and a channel message
/// (`Ok`) or a tempo (`Err`, microseconds a beat).
type Raw = (u64, u16, u32, Result<[u8; 3], u32>);

/// Reads a MIDI file; `None` if it is not one.
pub fn read(b: &[u8]) -> Option<Song> {
    if b.get(..4)? != b"MThd" {
        return None;
    }
    let hlen = u32::from_be_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    let ntracks = u16::from_be_bytes(b.get(10..12)?.try_into().ok()?);
    let division = u16::from_be_bytes(b.get(12..14)?.try_into().ok()?);
    // (tick, track, order, kind): kind Ok(msg) a channel message, Err(tempo) a tempo
    let mut raw: Vec<Raw> = Vec::new();
    let mut song = Song::default();
    let mut at = 8 + hlen;
    let mut order = 0u32;
    for track in 0..ntracks {
        if b.get(at..at + 4) != Some(b"MTrk") {
            break;
        }
        let len = u32::from_be_bytes(b.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let end = (at + 8 + len).min(b.len());
        let mut p = at + 8;
        let (mut tick, mut status) = (0u64, 0u8);
        while p < end {
            let Some(delta) = vlq(b, &mut p) else { break };
            tick += u64::from(delta);
            let Some(&first) = b.get(p) else { break };
            if first == 0xff {
                let kind = *b.get(p + 1)?;
                p += 2;
                let Some(n) = vlq(b, &mut p) else { break };
                let data = b.get(p..(p + n as usize).min(end)).unwrap_or(&[]);
                match kind {
                    0x51 if data.len() >= 3 => {
                        let t =
                            u32::from(data[0]) << 16 | u32::from(data[1]) << 8 | u32::from(data[2]);
                        raw.push((tick, track, order, Err(t)));
                    }
                    0x03 if song.title.is_empty() && track == 0 => song.title = text(data),
                    0x02 if song.copyright.is_empty() => song.copyright = text(data),
                    0x2f => break,
                    _ => {}
                }
                p += n as usize;
            } else if first == 0xf0 || first == 0xf7 {
                p += 1;
                let Some(n) = vlq(b, &mut p) else { break };
                p += n as usize;
            } else {
                if first & 0x80 != 0 {
                    status = first;
                    p += 1;
                } else if status == 0 {
                    break; // data without a status: broken
                }
                let n = match status & 0xf0 {
                    0xc0 | 0xd0 => 1,
                    _ => 2,
                };
                let d1 = b.get(p).copied().unwrap_or(0);
                let d2 = if n == 2 {
                    b.get(p + 1).copied().unwrap_or(0)
                } else {
                    0
                };
                p += n;
                raw.push((tick, track, order, Ok([status, d1, d2])));
            }
            order += 1;
        }
        at = end;
    }
    // all tracks by tick (a track's own order kept), then the times
    raw.sort_by_key(|e| (e.0, e.2));
    let (mut tempo, mut last_tick, mut time) = (500_000u32, 0u64, 0f64);
    let smpte = division & 0x8000 != 0;
    let secs_per_tick = |tempo: u32| {
        if smpte {
            let fps = f64::from(-((division >> 8) as i8));
            1.0 / (fps * f64::from(division & 0xff).max(1.0))
        } else {
            f64::from(tempo) / 1e6 / f64::from(division.max(1))
        }
    };
    for (tick, _, _, e) in raw {
        time += (tick - last_tick) as f64 * secs_per_tick(tempo);
        last_tick = tick;
        match e {
            Ok(msg) => song.events.push(Event { time, msg }),
            Err(t) => tempo = t.max(1),
        }
    }
    song.length = song.events.last().map_or(0.0, |e| e.time);
    Some(song)
}

impl Song {
    /// The notes it sounds: (bank, patch, key, velocity), as rustysynth picks a preset —
    /// bank select (`CC 0`), the program, channel 10 the drums (bank 128 and up).
    pub fn notes(&self) -> BTreeSet<(u32, u32, u8, u8)> {
        let mut bank = [0u32; 16];
        let mut patch = [0u32; 16];
        bank[9] = 128;
        let mut out = BTreeSet::new();
        for e in &self.events {
            let ch = usize::from(e.msg[0] & 15);
            match e.msg[0] & 0xf0 {
                0xb0 if e.msg[1] == 0 => {
                    bank[ch] = u32::from(e.msg[2]) + if ch == 9 { 128 } else { 0 };
                }
                0xc0 => patch[ch] = u32::from(e.msg[1]),
                0x90 if e.msg[2] > 0 => {
                    out.insert((bank[ch], patch[ch], e.msg[1], e.msg[2]));
                }
                _ => {}
            }
        }
        out
    }
}

/// The release after the last event, seconds: the notes ring out.
const TAIL: f64 = 1.0;

/// A MIDI piece playing.
pub struct MidiStream {
    song: Song,
    rate: u32,
    synth: Option<Synthesizer>,
    /// The next event; the output frames made.
    next: usize,
    frame: u64,
    total: u64,
}

impl MidiStream {
    /// A MIDI file to play at `rate`; `None` if it is not one. It plays once it has a
    /// SoundFont ([`Self::set_soundfont`]).
    pub fn new(bytes: &[u8], rate: u32) -> Option<Self> {
        let song = read(bytes)?;
        let total = ((song.length + TAIL) * f64::from(rate)) as u64;
        Some(Self {
            song,
            rate,
            synth: None,
            next: 0,
            frame: 0,
            total,
        })
    }

    pub fn song(&self) -> &Song {
        &self.song
    }

    /// The SoundFont to play on (made of the parts the notes need); false if the
    /// synthesizer refuses it.
    pub fn set_soundfont(&mut self, sf: &Arc<SoundFont>) -> bool {
        let settings = SynthesizerSettings::new(self.rate.clamp(16_000, 192_000) as i32);
        let Ok(synth) = Synthesizer::new(sf, &settings) else {
            return false;
        };
        self.synth = Some(synth);
        let at = self.frame as f64 / f64::from(self.rate);
        self.seek(at);
        true
    }

    pub fn ready(&self) -> bool {
        self.synth.is_some()
    }

    pub fn duration(&self) -> f64 {
        self.song.length + TAIL
    }

    pub fn ended(&self) -> bool {
        self.frame >= self.total
    }

    fn send(synth: &mut Synthesizer, [s, d1, d2]: [u8; 3]) {
        synth.process_midi_message(
            i32::from(s & 15),
            i32::from(s & 0xf0),
            i32::from(d1),
            i32::from(d2),
        );
    }

    /// Up to `dst.len() / 2` stereo frames; none until it has a SoundFont, fewer at the
    /// end. The events are applied before each block of 64 frames they fall in.
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        const BLOCK: usize = 64;
        let Some(synth) = self.synth.as_mut() else {
            return 0;
        };
        let (mut l, mut r) = ([0f32; BLOCK], [0f32; BLOCK]);
        let mut n = 0;
        while n + 2 <= dst.len() && self.frame < self.total {
            let k = BLOCK
                .min((dst.len() - n) / 2)
                .min((self.total - self.frame) as usize);
            let t = (self.frame + k as u64) as f64 / f64::from(self.rate);
            while let Some(e) = self.song.events.get(self.next).filter(|e| e.time < t) {
                Self::send(synth, e.msg);
                self.next += 1;
            }
            synth.render(&mut l[..k], &mut r[..k]);
            for i in 0..k {
                dst[n + 2 * i] = l[i];
                dst[n + 2 * i + 1] = r[i];
            }
            n += 2 * k;
            self.frame += k as u64;
        }
        n
    }

    /// Goes to `seconds`: the controllers, programs and pitch bends up to it applied,
    /// no notes (one held across the time starts with the next). Returns where it is.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        let at = seconds.clamp(0.0, self.duration());
        self.frame = (at * f64::from(self.rate)) as u64;
        self.next = 0;
        if let Some(synth) = self.synth.as_mut() {
            synth.reset();
            while let Some(e) = self.song.events.get(self.next).filter(|e| e.time < at) {
                if !matches!(e.msg[0] & 0xf0, 0x80 | 0x90) {
                    Self::send(synth, e.msg);
                }
                self.next += 1;
            }
        } else {
            self.next = self.song.events.partition_point(|e| e.time < at);
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format 1 file: a tempo track (120 then 60 bpm at beat 4) and a note track.
    fn file() -> Vec<u8> {
        let mut b = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec(); // 480 ticks a beat
        let track = |body: &[u8]| {
            let mut t = b"MTrk".to_vec();
            t.extend_from_slice(&(body.len() as u32).to_be_bytes());
            t.extend_from_slice(body);
            t
        };
        // tempo 500000 at 0, 1000000 at tick 1920 (beat 4: 2 s)
        b.extend(track(&[
            0x00, 0xff, 0x03, 0x04, b'S', b'o', b'n', b'g', //
            0x00, 0xff, 0x51, 0x03, 0x07, 0xa1, 0x20, //
            0x8f, 0x00, 0xff, 0x51, 0x03, 0x0f, 0x42, 0x40, //
            0x00, 0xff, 0x2f, 0x00,
        ]));
        // program 5, note 60 at 0, off at beat 2 (1 s), running status; drums: 36 at
        // beat 5 (2 + 1 s at 60 bpm = 3 s)
        b.extend(track(&[
            0x00, 0xc0, 0x05, //
            0x00, 0x90, 60, 100, //
            0x87, 0x40, 60, 0, //
            0x8b, 0x20, 0x99, 36, 90, //
            0x00, 0xff, 0x2f, 0x00,
        ]));
        b
    }

    #[test]
    fn reads_the_tempo_map_and_the_notes() {
        let s = read(&file()).unwrap();
        assert_eq!(s.title, "Song");
        let times: Vec<f64> = s.events.iter().map(|e| e.time).collect();
        assert_eq!(times, vec![0.0, 0.0, 1.0, 3.0]);
        assert_eq!(s.events[2].msg, [0x90, 60, 0]);
        assert!((s.length - 3.0).abs() < 1e-9);
        let notes: Vec<_> = s.notes().into_iter().collect();
        assert_eq!(notes, vec![(0, 5, 60, 100), (128, 0, 36, 90)]);
    }

    #[test]
    fn not_midi() {
        assert!(read(b"RIFF....").is_none());
        assert!(MidiStream::new(b"MThd", 44_100).is_none());
    }

    /// A real piece on a real SoundFont: AUDIOCORE_MIDI=a.mid, AUDIOCORE_SF2=b.sf2 (as
    /// in sf2's test, only the needed samples taken). It sounds, ends, seeks.
    #[test]
    fn plays_on_a_soundfont() {
        let (Ok(mid), Ok(sf)) = (
            std::env::var("AUDIOCORE_MIDI"),
            std::env::var("AUDIOCORE_SF2"),
        ) else {
            return;
        };
        let file = std::fs::read(sf).unwrap();
        let l = crate::sf2::layout(&file[..64 << 10]).unwrap();
        let p =
            crate::sf2::Pdta::new(file[l.pdta.0 as usize..(l.pdta.0 + l.pdta.1) as usize].to_vec())
                .unwrap();
        let mut s = MidiStream::new(&std::fs::read(&mid).unwrap(), 44_100).unwrap();
        let need = p.needed(s.song().notes());
        let mut data = std::collections::HashMap::new();
        for &i in &need {
            let (a, b) = p.span(i);
            let from = l.smpl.0 as usize + 2 * a as usize;
            let v: Vec<i16> = file[from..from + 2 * (b - a) as usize]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
            data.insert(i, v);
        }
        let bytes: u64 = crate::sf2::ranges(&l, need.iter().map(|&i| p.span(i)))
            .iter()
            .map(|r| r.1)
            .sum();
        eprintln!(
            "{mid}: {:.1} s, {} notes, {} samples, {} KB of {} MB",
            s.duration(),
            s.song().notes().len(),
            need.len(),
            bytes >> 10,
            file.len() >> 20
        );
        assert!(s.set_soundfont(&Arc::new(p.build(&data).unwrap())));
        let mut out = vec![0f32; 2 * 4096];
        let (mut frames, mut loud) = (0usize, 0f32);
        // AUDIOCORE_MIDI_OUT: the render, 32-bit float stereo (to compare with others)
        let mut keep = std::env::var("AUDIOCORE_MIDI_OUT")
            .ok()
            .map(|p| (p, Vec::new()));
        while !s.ended() {
            let n = s.read(&mut out) / 2;
            frames += n;
            loud = out[..2 * n].iter().fold(loud, |m, v| m.max(v.abs()));
            if let Some((_, k)) = keep.as_mut() {
                k.extend(out[..2 * n].iter().flat_map(|v| v.to_le_bytes()));
            }
        }
        if let Some((path, k)) = keep {
            std::fs::write(path, k).unwrap();
        }
        assert_eq!(frames as u64, s.total);
        assert!(loud > 0.05, "it sounds ({loud})");
        let half = s.duration() / 2.0;
        assert!((s.seek(half) - half).abs() < 1e-9);
        assert!(s.read(&mut out) > 0);
    }
}
