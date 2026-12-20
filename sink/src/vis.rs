//! The sound as the DAC gets it, back to the controller for the player's analyzer and
//! MilkDrop (the page has no sound of its own when a device plays): at most 48 kHz,
//! 16-bit stereo, each piece with its place in the stream, so the page plays it silently
//! into its analysers when it is heard (`time` says where the hearing is).
//!
//! Made in a thread of its own at the ordinary priority: the audio thread only hands it
//! copies of what it wrote (and drops them if it lags behind). PCM above 48 kHz is
//! converted to its family's 44.1 or 48 kHz by the engine's sample-rate converter; DSD as
//! it is goes straight to 44.1 or 48 kHz by filters of its own, made for a view
//! (`dsdview`: a fifth of the engine's `dsd::RawPcm` with the converter — DSD512 takes
//! 2.8% of a core of the development server instead of 14 — the spectra the same but
//! 0.6 dB less at 20 kHz); a rate those don't take, by the engine's. Only while the page
//! asks for it (`vis`).
//!
//! A piece: a binary WebSocket frame, little-endian — `1` (a byte: the kind), `2` (the
//! channels), two zero bytes, the stream's id (u32), its frames a second (u32), the
//! piece's samples a second (u32), the stream frame its first sample is at (u64), then
//! the samples, i16, left and right.

use crate::dsdview::DsdView;
use audiocore::dsd::RawPcm;
use audiocore::resample::{Quality, Resampler};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

/// The pieces the audio thread may get ahead of this one by (a fiftieth of a second
/// each).
const QUEUE: usize = 32;
/// The highest rate sent.
const MAX_RATE: u32 = 48_000;
const HEADER: usize = 24;

/// What the audio thread wrote: its stream, where (stream frames, at `rate`), the sound.
pub struct Piece {
    pub id: u32,
    pub pos: u64,
    pub rate: u32,
    pub sound: Sound,
}

pub enum Sound {
    /// Interleaved stereo, at the stream's rate.
    Pcm(Vec<f32>),
    /// Byte pairs as the DAC gets them natively, at `dsd_rate` bits a second a channel.
    Dsd { dsd_rate: u32, bytes: Vec<u8> },
}

/// The thread; what it is handed goes in with `send` (dropped when it is behind).
pub struct Vis {
    tx: SyncSender<Piece>,
}

impl Vis {
    /// Starts the thread; `out` takes each frame (false: none wanted now).
    pub fn start(out: impl FnMut(Vec<u8>) -> bool + Send + 'static) -> Option<Self> {
        let (tx, rx) = sync_channel(QUEUE);
        std::thread::Builder::new()
            .name("vis".into())
            .spawn(move || run(&rx, out))
            .ok()?;
        Some(Self { tx })
    }

    pub fn send(&self, p: Piece) {
        if let Err(TrySendError::Disconnected(_)) = self.tx.try_send(p) {
            qlog::warn!("поток анализатора остановился");
        }
    }
}

/// One stream's conversion, from where it started.
struct Conv {
    id: u32,
    rate: u32,
    /// The stream frame the next piece should start at (another: a seek, a lost piece —
    /// started anew).
    next: u64,
    /// The stream frame of the first output, and the outputs made since.
    pos0: u64,
    made: u64,
    dsd: Option<Dsd>,
    /// To `out_rate` (none: the PCM's own rate).
    rs: Option<Resampler>,
    out_rate: u32,
}

/// DSD's way to PCM: the view's filters, or the engine's (a rate the view doesn't take).
enum Dsd {
    View(DsdView),
    Engine(RawPcm),
}

impl Dsd {
    fn new(dsd_rate: u32) -> Self {
        DsdView::new(dsd_rate).map_or_else(|| Self::Engine(RawPcm::new(dsd_rate)), Self::View)
    }

    fn rate(&self) -> u32 {
        match self {
            Self::View(v) => v.rate(),
            Self::Engine(e) => e.rate(),
        }
    }

    fn push(&mut self, pairs: &[u8], out: &mut Vec<f32>) {
        match self {
            Self::View(v) => v.push(pairs, out),
            Self::Engine(e) => e.push(pairs, out),
        }
    }
}

/// The rate a PCM rate is sent at: as it is up to 48 kHz, else its family's.
fn out_rate(rate: u32) -> u32 {
    if rate <= MAX_RATE {
        rate
    } else if rate.is_multiple_of(11_025) {
        44_100
    } else {
        MAX_RATE
    }
}

fn run(rx: &Receiver<Piece>, mut out: impl FnMut(Vec<u8>) -> bool) {
    let mut conv: Option<Conv> = None;
    let (mut pcm, mut res) = (Vec::new(), Vec::new());
    while let Ok(p) = rx.recv() {
        let frames = match &p.sound {
            Sound::Pcm(s) => (s.len() / 2) as u64,
            Sound::Dsd { dsd_rate, bytes } => {
                // byte pairs to stream frames (DSD bits in a frame of the stream's rate)
                let bits_per_frame = u64::from(dsd_rate / p.rate.max(1)).max(8);
                (bytes.len() / 2) as u64 * 8 / bits_per_frame
            }
        };
        let fresh = conv
            .as_ref()
            .is_none_or(|c| c.id != p.id || c.rate != p.rate || c.next != p.pos);
        if fresh {
            let dsd = match &p.sound {
                Sound::Dsd { dsd_rate, .. } => Some(Dsd::new(*dsd_rate)),
                Sound::Pcm(_) => None,
            };
            let pcm_rate = dsd.as_ref().map_or(p.rate, Dsd::rate);
            let to = out_rate(pcm_rate);
            conv = Some(Conv {
                id: p.id,
                rate: p.rate,
                next: p.pos,
                pos0: p.pos,
                made: 0,
                dsd,
                // for the analyzer's eyes: the cheapest (90 dB) is plenty
                rs: (to != pcm_rate).then(|| Resampler::with(pcm_rate, to, Quality::Fast)),
                out_rate: to,
            });
        }
        let Some(c) = conv.as_mut() else { continue };
        c.next = p.pos + frames;
        // the PCM of the piece
        pcm.clear();
        let input: &[f32] = match (&p.sound, c.dsd.as_mut()) {
            (Sound::Pcm(s), _) => s,
            (Sound::Dsd { bytes, .. }, Some(d)) => {
                d.push(bytes, &mut pcm);
                &pcm
            }
            (Sound::Dsd { .. }, None) => continue,
        };
        let samples: &[f32] = match c.rs.as_mut() {
            None => input,
            Some(rs) => {
                rs.push(input);
                res.clear();
                let mut chunk = [0f32; 2048];
                loop {
                    let n = rs.read(&mut chunk);
                    if n == 0 {
                        break;
                    }
                    // frames
                    res.extend_from_slice(&chunk[..2 * n]);
                }
                &res
            }
        };
        if samples.len() < 2 {
            continue;
        }
        let at = c.pos0 + c.made * u64::from(c.rate) / u64::from(c.out_rate.max(1));
        c.made += (samples.len() / 2) as u64;
        let mut f = Vec::with_capacity(HEADER + samples.len() * 2);
        f.extend([1, 2, 0, 0]);
        f.extend(c.id.to_le_bytes());
        f.extend(c.rate.to_le_bytes());
        f.extend(c.out_rate.to_le_bytes());
        f.extend(at.to_le_bytes());
        for &s in samples {
            f.extend(((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        }
        if !out(f) {
            conv = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn pieces_in_place() {
        let (tx, rx) = mpsc::channel();
        let v = Vis::start(move |f| tx.send(f).is_ok()).unwrap();
        // 96 kHz PCM: sent at 48, its place in the stream's frames, half as many
        for k in 0..20u64 {
            v.send(Piece {
                id: 7,
                pos: 1920 * k,
                rate: 96_000,
                sound: Sound::Pcm(vec![0.5; 2 * 1920]),
            });
            // the queue drops what it cannot hold
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut got = Vec::new();
        let mut made = 0;
        // the converter's reach is still to come: all but a little of the 19 200
        let wait = std::time::Duration::from_secs(10);
        while made < 18_500 {
            let f = rx.recv_timeout(wait).unwrap();
            made += (f.len() - HEADER) / 4;
            got.push(f);
        }
        assert!(made <= 19_200);
        let f = &got[1];
        assert_eq!(&f[..4], &[1, 2, 0, 0]);
        assert_eq!(u32::from_le_bytes(f[4..8].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(f[8..12].try_into().unwrap()), 96_000);
        assert_eq!(u32::from_le_bytes(f[12..16].try_into().unwrap()), 48_000);
        let first = u64::from_le_bytes(got[0][16..24].try_into().unwrap());
        let second = u64::from_le_bytes(f[16..24].try_into().unwrap());
        assert_eq!(first, 0);
        assert_eq!(second, ((got[0].len() - HEADER) / 4 * 2) as u64);
        // DSD64 as it is: through the DSD filters, at 44.1 kHz
        v.send(Piece {
            id: 8,
            pos: 0,
            rate: 88_200,
            sound: Sound::Dsd {
                dsd_rate: 2_822_400,
                bytes: vec![0x69; 2 * 7056],
            },
        });
        let f = loop {
            let f = rx.recv_timeout(wait).unwrap();
            if u32::from_le_bytes(f[4..8].try_into().unwrap()) == 8 {
                break f;
            }
        };
        assert_eq!(u32::from_le_bytes(f[12..16].try_into().unwrap()), 44_100);
        // 0x69 is as many ones as zeros: silence
        assert!(
            f[HEADER..]
                .chunks(2)
                .all(|s| i16::from_le_bytes([s[0], s[1]]).abs() < 100)
        );
    }
}
