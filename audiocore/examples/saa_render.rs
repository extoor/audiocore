//! Renders an E-Tracker module (SAA1099) to a 16-bit stereo WAV at the chip's rate (a check against a
//! reference render): `saa_render in.saa out.wav`.
use std::io::Write;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1])?;
    let mut s = audiocore::etracker::EtrackerStream::new(&bytes).expect("not an E-Tracker module");
    eprintln!("{} s, {} Hz", s.duration(), s.sample_rate());
    let mut pcm = Vec::new();
    let mut buf = vec![0f32; 8192];
    loop {
        let n = s.read(&mut buf);
        for v in &buf[..n] {
            pcm.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        if n < buf.len() {
            break;
        }
    }
    let rate = s.sample_rate();
    let mut f = std::fs::File::create(&args[2])?;
    let len = pcm.len() as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&len.to_le_bytes())?;
    f.write_all(&pcm)
}
