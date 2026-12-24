//! Hearing a melody (`tune`) in what a microphone recorded: which, and its code.
//!
//! What counts is where a pitch grows louder, not where it is loud: rooms ring on. Each note
//! is weighed among the pitches it could have been, the best row of notes whose check agrees
//! is the code. Tried on recordings of a real room and corridor (24.12.2026) and on made
//! ones: distances to 5 m and out of sight, echo to 1.2 s, noise as loud as the melody.

use crate::tune::{CODE_BITS, NOTES, TUNES, Tune, hz};
use std::f64::consts::PI;

const _: () = assert!(CODE_BITS == 24);

/// What it listens at, a step of the search and the window of a level: 10 and 60 ms.
const RATE: u32 = 8000;
const HOP: usize = 80;
const BLOCKS: usize = 6;
/// A note's rise is looked at this far ahead (steps).
const AHEAD: usize = 14;
/// Starts looked at: neighbours too, 10 ms off lose a weak note.
const TRIES: usize = 16;
/// Rows of notes followed at once.
const BEAM: usize = 48;
/// A note's mean part of all that began with it: 0.5 and more in the worst rooms tried, up
/// to 0.36 in ordinary music.
const SURE: f64 = 0.45;
/// The same of the opening's notes, for a start to be looked at at all.
const OPENING: f64 = 0.12;
/// No longer recording is taken: a melody is 9 s.
const LONGEST: f32 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub tune: &'static str,
    pub code: u32,
    /// 0 … 1.
    pub sure: f32,
}

/// The melody and the code in a recording (mono); none: not heard, or not well enough.
pub fn hear(x: &[f32], rate: u32) -> Option<Heard> {
    if !(8000..=192_000).contains(&rate) || x.len() as f32 > LONGEST * rate as f32 {
        return None;
    }
    let x = lowered(x, rate);
    let mut pitches: Vec<u8> = TUNES
        .iter()
        .flat_map(|t| {
            (0..NOTES)
                .flat_map(|i| t.pool(i))
                .chain(t.opening().map(|(_, m)| m))
        })
        .collect();
    pitches.sort_unstable();
    pitches.dedup();
    let mut rose: Vec<Vec<f64>> = pitches
        .iter()
        .map(|&m| rises(&levels(&x, f64::from(hz(m)))))
        .collect();
    // as it is heard first; evened to the room only when that gives no code: on the
    // recordings each way read one the other did not
    best(&pitches, &rose).or_else(|| {
        even(&mut rose);
        best(&pitches, &rose)
    })
}

/// To `RATE`: a windowed sinc read at the new places (any ratio).
fn lowered(x: &[f32], rate: u32) -> Vec<f64> {
    if rate == RATE {
        return x.iter().map(|&v| f64::from(v)).collect();
    }
    const PHASES: usize = 32;
    let r = f64::from(rate) / f64::from(RATE);
    let half = (8.0 * r) as usize;
    let bank: Vec<Vec<f64>> = (0..PHASES)
        .map(|p| {
            (0..=2 * half)
                .map(|k| {
                    let t = (k as f64 - half as f64 - p as f64 / PHASES as f64) / r;
                    let a = PI * 0.9 * t;
                    let s = if a.abs() < 1e-12 { 1.0 } else { a.sin() / a };
                    0.9 * s * (0.5 + 0.5 * (PI * (t.abs() / 8.0).min(1.0)).cos()) / r
                })
                .collect()
        })
        .collect();
    let n = (x.len().saturating_sub(2 * half + 2) as f64 / r) as usize;
    (0..n)
        .map(|i| {
            let at = half as f64 + i as f64 * r;
            let j = at as usize;
            bank[((at - j as f64) * PHASES as f64) as usize]
                .iter()
                .zip(&x[j - half..])
                .map(|(b, &v)| b * f64::from(v))
                .sum()
        })
        .collect()
}

/// The level of a frequency at each step, a Hann window of `BLOCKS` steps: the window is
/// three plain ones (its two neighbours at a quarter, against), each a sum of blocks.
fn levels(x: &[f64], f: f64) -> Vec<f64> {
    let win = (BLOCKS * HOP) as f64;
    let blocks = x.len() / HOP;
    let Some(n) = (blocks + 1).checked_sub(BLOCKS) else {
        return Vec::new();
    };
    let mut out = vec![(0.0, 0.0); n];
    for (off, k) in [(0.0, 0.5), (1.0 / win, -0.25), (-1.0 / win, -0.25)] {
        let w = -2.0 * PI * (f / f64::from(RATE) + off);
        let turn: Vec<(f64, f64)> = (0..HOP)
            .map(|i| {
                let (s, c) = (w * i as f64).sin_cos();
                (c, s)
            })
            .collect();
        let sums: Vec<(f64, f64)> = (0..blocks)
            .map(|b| {
                let (re, im) = x[b * HOP..(b + 1) * HOP]
                    .iter()
                    .zip(&turn)
                    .fold((0.0, 0.0), |(re, im), (v, t)| (re + v * t.0, im + v * t.1));
                let (s, c) = (w * (b * HOP) as f64).sin_cos();
                (re * c - im * s, re * s + im * c)
            })
            .collect();
        for (b, o) in out.iter_mut().enumerate() {
            let (re, im) = sums[b..b + BLOCKS]
                .iter()
                .fold((0.0, 0.0), |a, v| (a.0 + v.0, a.1 + v.1));
            let (s, c) = (2.0 * PI * off * (b * HOP) as f64).sin_cos();
            o.0 += k * (re * c - im * s);
            o.1 += k * (re * s + im * c);
        }
    }
    out.iter()
        .map(|(re, im)| re.hypot(*im) * 2.0 / win)
        .collect()
}

/// How much louder a pitch became: after the moment less before it, over its own noise.
fn rises(row: &[f64]) -> Vec<f64> {
    let n = row.len();
    let mut sorted = row.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);
    let noise = sorted.get(n / 10).copied().unwrap_or(0.0) + 1e-9;
    let mut out = vec![0.0; n];
    for t in BLOCKS..n.saturating_sub(AHEAD) {
        let after = row[t + 1..t + AHEAD].iter().sum::<f64>() / (AHEAD - 1) as f64;
        let before = row[t - BLOCKS].max(if t > BLOCKS { row[t - BLOCKS - 1] } else { 0.0 });
        if after > 1.5 * noise {
            out[t] = (after - before).max(0.0);
        }
    }
    out
}

/// A room swallows some pitches (15 dB less in a far corridor): each by its own loudest, so
/// that a note is judged against what that pitch gives here. Up to 12 dB: past that it is
/// noise that would grow.
fn even(rose: &mut [Vec<f64>]) {
    let loud: Vec<f64> = rose
        .iter()
        .map(|r| {
            let mut s = r.clone();
            s.sort_unstable_by(|a, b| b.total_cmp(a));
            s.get(2).copied().unwrap_or(0.0)
        })
        .collect();
    let top = loud.iter().copied().fold(0.0, f64::max);
    for (r, g) in rose.iter_mut().zip(loud) {
        let g = g.max(top / 4.0).max(1e-12);
        r.iter_mut().for_each(|v| *v /= g);
    }
}

fn best(pitches: &[u8], rose: &[Vec<f64>]) -> Option<Heard> {
    let at = |m: u8| pitches.binary_search(&m).unwrap_or(0);
    let steps = rose.first()?.len();
    let step = |t: f32| (t * RATE as f32 / HOP as f32).round() as usize;
    // how much of a pitch began at a step, 10 ms either way
    let began = |p: usize, t: usize| {
        let r = &rose[p];
        r[t.saturating_sub(1).min(r.len())..(t + 2).min(r.len())]
            .iter()
            .copied()
            .fold(0.0, f64::max)
    };
    let part = |v: f64, all: f64| (v / (all + 1e-12) + 0.003).ln();
    // what began at each step in all
    let all: Vec<f64> = (0..steps)
        .map(|t| (0..pitches.len()).map(|p| began(p, t)).sum())
        .collect();
    let mut found: Option<(f64, Heard)> = None;
    for tune in &TUNES {
        let intro: Vec<(usize, usize)> = tune.opening().map(|(t, m)| (step(t), at(m))).collect();
        let times: Vec<usize> = tune.times().map(step).collect();
        let Some(last) = steps.checked_sub(times[NOTES - 1] + AHEAD) else {
            continue;
        };
        let mut starts: Vec<(f64, usize)> = (0..last)
            .map(|b| {
                let s = intro
                    .iter()
                    .map(|&(t, p)| part(began(p, b + t), all[b + t]))
                    .sum();
                (s, b)
            })
            .filter(|(s, _)| *s >= intro.len() as f64 * OPENING.ln())
            .collect();
        starts.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        for &(_, b) in starts.iter().take(TRIES) {
            let notes: Vec<Vec<(u8, f64)>> = times
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let w: Vec<(u8, f64)> =
                        tune.pool(i).map(|m| (m, began(at(m), b + t))).collect();
                    let sum = w.iter().map(|v| v.1).sum();
                    w.into_iter().map(|(m, v)| (m, part(v, sum))).collect()
                })
                .collect();
            if let Some((s, code)) = row(tune, &notes)
                && found.as_ref().is_none_or(|f| s > f.0)
            {
                let sure = (s / NOTES as f64).exp().min(1.0) as f32;
                let tune = tune.name;
                found = Some((s, Heard { tune, code, sure }));
            }
        }
    }
    found.map(|f| f.1)
}

/// The likeliest row of notes whose check agrees.
fn row(tune: &Tune, notes: &[Vec<(u8, f64)>]) -> Option<(f64, u32)> {
    let mut beam: Vec<(f64, Vec<u8>)> = vec![(0.0, Vec::with_capacity(NOTES))];
    for choices in notes {
        let mut next: Vec<(f64, usize, u8)> = Vec::with_capacity(beam.len() * choices.len());
        for (i, (s, n)) in beam.iter().enumerate() {
            let last = n.last().copied().unwrap_or_else(|| tune.before());
            next.extend(
                choices
                    .iter()
                    .filter(|c| c.0 != last)
                    .take(8)
                    .map(|&(m, v)| (s + v, i, m)),
            );
        }
        next.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        next.truncate(BEAM);
        beam = next
            .into_iter()
            .map(|(s, i, m)| {
                let mut n = beam[i].1.clone();
                n.push(m);
                (s, n)
            })
            .collect();
    }
    beam.iter()
        .take_while(|(s, _)| *s > NOTES as f64 * SURE.ln())
        .find_map(|(s, n)| tune.code(n).map(|c| (*s, c)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tune::{self, named};

    /// Numbers by chance, the same each run.
    struct Rand(u64);
    impl Rand {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        }
    }

    /// A room: an echo of `rt` seconds as loud as `wet` of the sound itself, noise.
    fn room(x: &[f32], rt: f32, wet: f32, noise: f32, r: &mut Rand) -> Vec<f32> {
        // sparse echoes stand for the dense tail: enough to blur, cheap to add
        let mut y = x.to_vec();
        let n = 160;
        for _ in 0..n {
            let t = (r.next() * 0.5 + 0.5) * rt;
            let g = wet * 10f32.powf(-3.0 * t / rt) * r.next() * 3.0 / (n as f32).sqrt();
            let d = (t * tune::RATE as f32) as usize;
            for i in d..x.len() {
                y[i] += g * x[i - d];
            }
        }
        y.iter().map(|v| v + noise * r.next()).collect()
    }

    #[test]
    fn heard_clean_and_at_any_rate() {
        for t in &TUNES {
            let code = t.pick().unwrap();
            let x = t.render(code);
            let h = hear(&x, tune::RATE).unwrap();
            assert_eq!((h.tune, h.code), (t.name, code));
            assert!(h.sure > 0.9, "{h:?}");
            // every third sample: 16 kHz (the melody has little above 8)
            let x: Vec<f32> = x.iter().step_by(3).copied().collect();
            assert_eq!(hear(&x, 16_000).unwrap().code, code);
        }
    }

    #[test]
    fn heard_in_a_room() {
        let mut r = Rand(0x1234_5678_9ABC);
        let mut heard = 0;
        for t in &TUNES {
            for i in 0..4 {
                let code = t.pick().unwrap();
                let quiet: Vec<f32> = t.render(code).iter().map(|v| v * 0.01).collect();
                let y = room(&quiet, 0.6, 1.0 + 0.3 * i as f32, 0.003, &mut r);
                if let Some(h) = hear(&y, tune::RATE) {
                    assert_eq!((h.tune, h.code), (t.name, code));
                    heard += 1;
                }
            }
        }
        assert!(heard >= 10, "{heard} of 12");
    }

    #[test]
    fn nothing_where_nothing_is() {
        let mut r = Rand(77);
        let noise: Vec<f32> = (0..48_000 * 10).map(|_| r.next()).collect();
        assert_eq!(hear(&noise, 48_000), None);
        assert_eq!(hear(&[], 48_000), None);
        assert_eq!(hear(&[0.0; 100], 48_000), None);
        assert_eq!(hear(&vec![0.0; 480_000], 48_000), None);
        assert_eq!(hear(&noise, 1), None);
        // cut short: no code
        let x = named("kalimba").render(0xDD_A961);
        assert_eq!(hear(&x[..48_000 * 5], 48_000), None);
    }

    /// The recordings of the trial: `MELODY_WAVS` — files `<tune>_<n>_….wav` (16-bit mono),
    /// `:` between; says what was heard in each.
    #[test]
    fn recordings() {
        let Ok(list) = std::env::var("MELODY_WAVS") else {
            return;
        };
        for p in list.split(':').filter(|p| !p.is_empty()) {
            let b = std::fs::read(p).unwrap();
            let rate = u32::from_le_bytes(b[24..28].try_into().unwrap());
            let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            let x: Vec<f32> = b[at..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
                .collect();
            let t = std::time::Instant::now();
            let h = hear(&x, rate);
            println!("{p}\t{h:06X?}\t{:?}", t.elapsed());
        }
    }
}
