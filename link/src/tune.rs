//! The melodies: a code as notes, and their sound.
//!
//! A code is 24 bits; 12 bits of a check are added, 36 bits are 12 notes of 3 bits. A note
//! is one of nine pitches of the chord that sounds in its bar, never the one just played: 8
//! choices, and a pitch still ringing in the room is never taken for a new note. Between a
//! fixed opening (the melody is known by it) and a closing chord.

use std::f32::consts::TAU;

pub const NOTES: usize = 12;
pub const CODE_BITS: u32 = 24;
const CHECK_BITS: u32 = 12;
const CHOICES: usize = 8;
/// MIDI: 523 … 2349 Hz, where any speaker and any phone are at ease.
const LOW: u8 = 72;
const HIGH: u8 = 98;
/// The rate `render` makes.
pub const RATE: u32 = 48_000;
/// Silence before (a DAC, an amplifier waking up) and what rings on after the last chord.
pub const LEAD: f32 = 1.0;
const TAIL: f32 = 1.6;
/// The peak of the sound: about −14 LUFS from both speakers, as loud as a usual track.
const PEAK: f32 = 0.55;
/// The opening comes in softly.
const SOFTLY: [f32; 4] = [0.65, 0.75, 0.85, 0.9];

/// A pitch (MIDI) in hertz.
pub fn hz(m: u8) -> f32 {
    440.0 * 2f32.powf((f32::from(m) - 69.0) / 12.0)
}

/// How a voice sounds: partials (times the pitch, the level, seconds to fall by e at 500
/// Hz), the strike in seconds, the tremolo in hertz (0: none).
struct Voice {
    partials: &'static [(f32, f32, f32)],
    attack: f32,
    tremolo: f32,
}

pub struct Tune {
    /// As the players name it.
    pub name: &'static str,
    /// Seconds in a beat; the times below are in beats.
    beat: f32,
    intro: [(f32, u8); 4],
    times: [f32; NOTES],
    /// The pitch classes of each bar, three notes in a bar.
    bars: [[u8; 4]; 4],
    end: &'static [(f32, u8)],
    /// The chords underneath, below what the phone listens to.
    backing: &'static [(f32, &'static [u8])],
    voice: Voice,
}

/// The first one is played when no other is asked for.
pub static TUNES: [Tune; 3] = [
    // a kalimba, slow, in minor, pushed off the beat
    Tune {
        name: "kalimba",
        beat: 0.52,
        intro: [(0.0, 74), (0.75, 81), (1.5, 77), (2.0, 84)],
        times: [
            3.0, 3.75, 4.5, 5.0, 5.75, 6.5, 7.0, 7.75, 8.5, 9.0, 9.75, 10.5,
        ],
        // Dm7, Bbmaj7, Fmaj7, C6/9
        bars: [[2, 5, 9, 0], [10, 2, 5, 9], [5, 9, 0, 4], [0, 4, 7, 2]],
        end: &[(11.0, 74), (11.0, 81)],
        backing: &[
            (0.0, &[38, 50, 57]),
            (3.0, &[38, 50, 57]),
            (5.0, &[46, 53]),
            (7.0, &[41, 53]),
            (9.0, &[48, 55]),
            (11.0, &[38, 50, 57]),
        ],
        voice: Voice {
            partials: &[(1.0, 1.0, 0.55), (2.76, 0.06, 0.12), (5.4, 0.10, 0.05)],
            attack: 0.003,
            tremolo: 0.0,
        },
    },
    // a music box, a waltz of even notes
    Tune {
        name: "musicbox",
        beat: 0.34,
        intro: [(0.0, 86), (1.0, 81), (2.0, 90), (3.0, 93)],
        times: [
            6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0,
        ],
        // Dadd9, Bm7, Gmaj7, Aadd9
        bars: [[2, 4, 6, 9], [11, 2, 6, 9], [7, 11, 2, 6], [9, 11, 1, 4]],
        end: &[(18.0, 86), (18.0, 90), (18.0, 93)],
        backing: &[
            (0.0, &[50, 57]),
            (3.0, &[50, 57]),
            (6.0, &[50, 57]),
            (9.0, &[47, 54]),
            (12.0, &[43, 55]),
            (15.0, &[45, 52]),
            (18.0, &[50, 57]),
        ],
        voice: Voice {
            partials: &[
                (1.0, 1.0, 0.8),
                (2.0, 0.10, 0.4),
                (5.4, 0.10, 0.12),
                (8.9, 0.03, 0.05),
            ],
            attack: 0.0015,
            tremolo: 0.0,
        },
    },
    // a vibraphone, a light swing
    Tune {
        name: "vibraphone",
        beat: 0.46,
        intro: [(0.0, 79), (0.66, 84), (1.0, 88), (2.0, 91)],
        times: [
            3.0, 3.66, 4.0, 5.0, 5.66, 6.0, 7.0, 7.66, 8.0, 9.0, 9.66, 10.0,
        ],
        // Cadd9, Am7, Fadd9, G(add9)
        bars: [[0, 2, 4, 7], [9, 0, 4, 7], [5, 7, 9, 0], [7, 9, 11, 2]],
        end: &[(11.0, 84), (11.0, 88)],
        backing: &[
            (0.0, &[48, 55, 64]),
            (3.0, &[48, 55, 64]),
            (5.0, &[45, 52, 60]),
            (7.0, &[41, 53, 60]),
            (9.0, &[43, 50, 59]),
            (11.0, &[48, 55, 64]),
        ],
        voice: Voice {
            partials: &[(1.0, 1.0, 1.1), (4.0, 0.10, 0.35), (10.0, 0.02, 0.08)],
            attack: 0.004,
            tremolo: 5.0,
        },
    },
];

/// The melody of that name; one not known here (a newer player's): the first.
pub fn named(name: &str) -> &'static Tune {
    TUNES.iter().find(|t| t.name == name).unwrap_or(&TUNES[0])
}

/// CRC-12 (0x80F) of the 24 bits.
fn check(code: u32) -> u32 {
    let mut r = 0xABC;
    for i in (0..CODE_BITS).rev() {
        let top = (r >> 11) ^ (code >> i) & 1;
        r = (r << 1) & 0xFFF;
        if top != 0 {
            r ^= 0x80F;
        }
    }
    r
}

impl Tune {
    /// The pitches a note may have.
    pub(crate) fn pool(&self, note: usize) -> impl Iterator<Item = u8> + '_ {
        let bar = &self.bars[note / 3];
        (LOW..=HIGH)
            .filter(|m| bar.contains(&(m % 12)))
            .take(CHOICES + 1)
    }

    /// The opening, in seconds.
    pub(crate) fn opening(&self) -> impl Iterator<Item = (f32, u8)> + '_ {
        self.intro.iter().map(|&(t, m)| (t * self.beat, m))
    }

    /// When the code's notes come, in seconds.
    pub(crate) fn times(&self) -> impl Iterator<Item = f32> + '_ {
        self.times.iter().map(|t| t * self.beat)
    }

    /// The note before the code's first.
    pub(crate) fn before(&self) -> u8 {
        self.intro[self.intro.len() - 1].1
    }

    /// Seconds of the whole sound, the silence before it too.
    pub fn seconds(&self) -> f32 {
        LEAD + self.end[0].0 * self.beat + TAIL
    }

    pub fn notes(&self, code: u32) -> [u8; NOTES] {
        let bits = u64::from(code) << CHECK_BITS | u64::from(check(code));
        let mut last = self.before();
        std::array::from_fn(|i| {
            let v = (bits >> (3 * (NOTES - 1 - i)) & 7) as usize;
            last = self.pool(i).filter(|&m| m != last).nth(v).unwrap_or(last);
            last
        })
    }

    /// The code of the notes; none: a wrong check, or a note that can't be there.
    pub fn code(&self, notes: &[u8]) -> Option<u32> {
        if notes.len() != NOTES {
            return None;
        }
        let (mut bits, mut last) = (0u64, self.before());
        for (i, &m) in notes.iter().enumerate() {
            let v = self
                .pool(i)
                .filter(|&x| x != last)
                .take(CHOICES)
                .position(|x| x == m)?;
            bits = bits << 3 | v as u64;
            last = m;
        }
        let code = (bits >> CHECK_BITS) as u32;
        (u64::from(check(code)) == bits & 0xFFF).then_some(code)
    }

    /// How unlike a tune it is: wide leaps, long runs one way.
    fn roughness(&self, code: u32) -> f32 {
        let mut n = vec![self.before()];
        n.extend(self.notes(code));
        n.push(self.end[0].1);
        let leaps: Vec<i32> = n
            .windows(2)
            .map(|w| i32::from(w[1]) - i32::from(w[0]))
            .collect();
        let wide: f32 = leaps
            .iter()
            .map(|l| ((l.abs() - 4).max(0) as f32).powf(1.5))
            .sum();
        let runs = leaps
            .windows(2)
            .filter(|w| w[0] * w[1] > 0 && (w[0] + w[1]).abs() > 12)
            .count();
        wide + 4.0 * runs as f32
    }

    /// A code by chance, the most tuneful of 64: of its 24 bits 18 stay unknown to a
    /// stranger, who has one guess (`claim`).
    pub fn pick(&self) -> Result<u32, getrandom::Error> {
        let mut b = [0u8; 64 * 3];
        getrandom::fill(&mut b)?;
        let mut best = (f32::INFINITY, 0);
        for c in b.as_chunks::<3>().0 {
            let code = u32::from_be_bytes([0, c[0], c[1], c[2]]);
            let r = self.roughness(code);
            if r < best.0 {
                best = (r, code);
            }
        }
        Ok(best.1)
    }

    /// The sound of the melody with the code: mono, `RATE`.
    pub fn render(&self, code: u32) -> Vec<f32> {
        let mut strikes: Vec<(f32, u8, f32, f32)> = self
            .opening()
            .zip(SOFTLY)
            .map(|((t, m), level)| (t, m, 2.2, level))
            .chain(
                self.times()
                    .zip(self.notes(code))
                    .map(|(t, m)| (t, m, 2.2, 1.0)),
            )
            .collect();
        for (k, &(t, m)) in self.end.iter().enumerate() {
            strikes.push((t * self.beat + 0.03 * k as f32, m, TAIL, 0.75));
        }
        let mut x = vec![0f32; samples(self.seconds())];
        for &(at, m, secs, level) in &strikes {
            // a bar struck again stops ringing first, as a real one does (else the two
            // strikes may cancel out, and the note is not heard)
            let again = strikes
                .iter()
                .filter(|s| s.1 == m && s.0 > at + 0.01)
                .map(|s| s.0 - at)
                .fold(secs, f32::min);
            self.voice.strike(&mut x, LEAD + at, m, again, level);
        }
        let close = self.end[0].0 * self.beat + TAIL;
        for (i, &(t, chord)) in self.backing.iter().enumerate() {
            let at = t * self.beat;
            let next = self.backing.get(i + 1).map_or(close, |n| n.0 * self.beat);
            for &m in chord {
                pad(&mut x, LEAD + at, m, (next - at + 0.3).min(close - at));
            }
        }
        finish(&mut x);
        x
    }
}

/// `n` notes going up: how many times the device was switched on in a row (at the last one
/// the player it knew is forgotten), and that it was heard.
pub fn chime(n: usize) -> Vec<f32> {
    let t = &TUNES[0];
    const UP: [u8; 6] = [74, 77, 81, 84, 86, 89];
    let n = n.clamp(1, UP.len());
    let mut x = vec![0f32; samples(LEAD + 0.22 * n as f32 + 1.2)];
    for (i, &m) in UP.iter().take(n).enumerate() {
        t.voice.strike(&mut x, LEAD + 0.22 * i as f32, m, 1.2, 1.0);
    }
    finish(&mut x);
    x
}

fn samples(seconds: f32) -> usize {
    (seconds * RATE as f32) as usize
}

/// The end faded out, the loudest at `PEAK`.
fn finish(x: &mut [f32]) {
    let n = samples(0.25).min(x.len());
    let from = x.len() - n;
    for (i, v) in x[from..].iter_mut().enumerate() {
        *v *= 0.5 + 0.5 * (std::f32::consts::PI * i as f32 / n as f32).cos();
    }
    let top = x.iter().fold(1e-9f32, |a, v| a.max(v.abs()));
    x.iter_mut().for_each(|v| *v *= PEAK / top);
}

impl Voice {
    fn strike(&self, x: &mut [f32], at: f32, m: u8, secs: f32, level: f32) {
        let f = hz(m);
        let from = samples(at).min(x.len());
        let n = samples(secs).min(x.len() - from);
        let (attack, fade) = (samples(self.attack).max(1), samples(0.03).min(n));
        for &(k, a, d) in self.partials {
            if f * k > 16_000.0 {
                continue;
            }
            // a turning phasor: no sine a sample, no phase lost in f32
            let fall = (-1.0 / (d * (500.0 / f).sqrt() * RATE as f32)).exp();
            let (s, c) = (TAU * f * k / RATE as f32).sin_cos();
            let (mut re, mut im) = (a * level, 0f32);
            for (i, v) in x[from..from + n].iter_mut().enumerate() {
                let mut y = im;
                if i < attack {
                    y *= 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / attack as f32).cos();
                }
                if i + fade > n {
                    y *= (n - i) as f32 / fade as f32;
                }
                if self.tremolo > 0.0 {
                    let t = i as f32 / RATE as f32;
                    y *= 1.0 - 0.05 * (1.0 - (TAU * self.tremolo * t).cos());
                }
                *v += y;
                (re, im) = ((re * c - im * s) * fall, (re * s + im * c) * fall);
            }
        }
    }
}

/// A note of the chord underneath: soft, nothing of it above 460 Hz.
fn pad(x: &mut [f32], at: f32, m: u8, secs: f32) {
    let f = hz(m);
    let from = samples(at).min(x.len());
    let n = samples(secs).min(x.len() - from);
    for (k, a) in [(1.0, 0.16), (2.0, 0.029)] {
        if f * k >= 460.0 {
            continue;
        }
        for (i, v) in x[from..from + n].iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            let env = (t / 0.12).min(1.0) * ((secs - t) / 0.35).clamp(0.0, 1.0);
            *v += a * env * (-t / 2.5).exp() * (TAU * f * k * t).sin();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_to_notes_and_back() {
        for t in &TUNES {
            for bar in 0..NOTES {
                assert_eq!(t.pool(bar).count(), CHOICES + 1, "{} {bar}", t.name);
            }
            let mut code = 0x00_0001u32;
            for _ in 0..5000 {
                code = code.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) & 0xFF_FFFF;
                let n = t.notes(code);
                assert_eq!(t.code(&n), Some(code));
                assert!(n.windows(2).all(|w| w[0] != w[1]));
                assert_ne!(n[0], t.before());
            }
        }
        // the trial's codes (build/melody-trial), as they were played in a room
        assert_eq!(
            named("kalimba").notes(0xDD_A961),
            [93, 96, 81, 82, 89, 93, 84, 76, 81, 84, 88, 86]
        );
        assert_eq!(named("nobody").name, "kalimba");
    }

    #[test]
    fn a_wrong_note_is_no_code() {
        let t = &TUNES[1];
        let good = t.notes(0x05_452C);
        let mut other = 0;
        for i in 0..NOTES {
            for m in t.pool(i) {
                let mut n = good;
                n[i] = m;
                if m != good[i] && t.code(&n).is_some() {
                    other += 1;
                }
            }
        }
        assert_eq!(other, 0);
        assert_eq!(t.code(&good[..11]), None);
    }

    #[test]
    fn sound_in_its_bounds() {
        for t in &TUNES {
            let x = t.render(t.pick().unwrap());
            assert_eq!(x.len(), samples(t.seconds()));
            let top = x.iter().fold(0f32, |a, v| a.max(v.abs()));
            assert!((top - PEAK).abs() < 1e-3);
            assert!(x[..samples(LEAD) - 1].iter().all(|v| *v == 0.0));
            assert!(x[x.len() - 1].abs() < 1e-3);
        }
        assert!(chime(5).len() > chime(2).len());
    }
}
