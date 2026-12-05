//! The AY registers of a piece, frame by frame, for comparing the replayers with other
//! players (ZXTune's `--convert mode=psg` gives the same): one line a frame, registers
//! 0..=13 in hex, 13 as `--` when the envelope's shape was not written.
//!
//! ```sh
//! cargo run --release -p audiocore --example ay_regs -- a.stp [frames] > a.regs
//! ```

use audiocore::ay::{Format, load};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("использование: ay_regs <файл> [кадров]");
        std::process::exit(2);
    };
    let limit: Option<u64> = args.next().and_then(|n| n.parse().ok());
    let bytes = std::fs::read(&path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        std::process::exit(1);
    });
    let format = path
        .rsplit_once('.')
        .and_then(|(_, e)| Format::from_extension(e))
        .unwrap_or(Format::Pt3);
    let Some((mut tunes, frames)) = load(&bytes, Format::Pt3).or_else(|| load(&bytes, format))
    else {
        eprintln!("{path}: не AY-музыка этого формата");
        std::process::exit(1);
    };
    eprintln!("кадров: {frames}");
    let mut out = String::new();
    for _ in 0..limit.unwrap_or(frames) {
        for (i, t) in tunes.iter_mut().enumerate() {
            t.tick();
            if i > 0 {
                out.push_str(" | ");
            }
            for (r, v) in t.regs().iter().enumerate() {
                if r > 0 {
                    out.push(' ');
                }
                if r == 13 && *v == 0xFF {
                    out.push_str("--");
                } else {
                    out.push_str(&format!("{v:02x}"));
                }
            }
        }
        out.push('\n');
    }
    print!("{out}");
}
