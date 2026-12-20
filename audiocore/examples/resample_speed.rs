//! How fast each quality of the resampler is: seconds of stereo sound converted a second
//! (×realtime) and the share of one core real time takes, for the conversions a player
//! meets (a stream to the device's rate; DSD made 88.2 kHz to 48 kHz).
//!
//!   cargo run --release -p audiocore --example resample_speed

use audiocore::resample::{Quality, Resampler};
use std::time::Instant;

fn main() {
    let secs = 20.0;
    for (fin, fout) in [
        (44_100, 48_000),
        (48_000, 44_100),
        (88_200, 48_000),
        (96_000, 44_100),
    ] {
        let n = (f64::from(fin) * secs) as usize;
        let input: Vec<f32> = (0..n)
            .flat_map(|i| {
                let v = 0.5 * (i as f32 * 0.013).sin();
                [v, -v]
            })
            .collect();
        for q in [Quality::Best, Quality::High, Quality::Fast] {
            let t = Instant::now();
            let mut r = Resampler::with(fin, fout, q);
            let made = t.elapsed().as_secs_f64();
            let mut buf = vec![0f32; 2 * 4096];
            let mut frames = 0;
            for c in input.chunks(2 * 4096) {
                r.push(c);
                loop {
                    let g = r.read(&mut buf);
                    if g == 0 {
                        break;
                    }
                    frames += g;
                }
            }
            let took = t.elapsed().as_secs_f64();
            let (k, rows) = r.shape();
            println!(
                "{fin} → {fout} {:<4}: {:6.0}× реального времени, {:5.2}% ядра; таблица {k}×{rows} ({:.0} мс), кадров {frames}",
                q.name(),
                secs / took,
                100.0 * took / secs,
                made * 1000.0
            );
        }
    }
}
