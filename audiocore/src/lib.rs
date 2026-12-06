//! Audio engine of the text player (`web/textplayer`), built to WebAssembly and run in an
//! AudioWorklet. It turns bytes, fed as they download, into PCM:
//!
//! - [`mp3::Mp3Stream`]: MP3 with the encoder delay and padding cut off (gapless), so the
//!   next track can start on the very next sample.
//! - [`tracker::TrackerStream`]: tracker modules (MOD, XM, S3M, IT) by xmrsplayer.
//!
//! - [`flac::FlacStream`]: FLAC, the whole file decoded a frame at a time as it plays.
//! - [`wav::WavPush`]: WAV (integer PCM, float), decoded as it downloads.
//! - [`dsd::DsdPush`]: DSD (DSF, DSDIFF), turned into PCM at 88.2 or 96 kHz as it downloads.
//! - [`ogg::OggPush`]: Ogg Vorbis (lewton), gapless by the granule positions, as it downloads.
//! - [`ay::AyStream`]: ZX Spectrum AY music (PT3 and SQT with TurboSound, PT2, PT1, STC and ST3, STP, ASC) on emulated
//!   AY-3-8910 / YM2149 chips (`psg`).
//!
//! The WebAssembly interface is in
//! `wasm` (only on wasm32); everything else is plain Rust, tested on the host.

#![deny(unsafe_code)]

pub mod asc;
pub mod ay;
pub mod aypattern;
pub mod dsd;
pub mod etracker;
pub mod flac;
pub mod fm;
pub mod midi;
pub mod mp3;
pub mod ogg;
pub mod pattern;
pub mod psg;
pub mod pt1;
pub mod pt2;
pub mod pt3;
pub mod resample;
pub mod rows;
pub mod saa;
pub mod sf2;
pub mod sqt;
pub mod stc;
pub mod stp;
pub mod tfc;
pub mod tracker;
pub mod vgm;
pub mod wav;

#[cfg(target_arch = "wasm32")]
mod wasm;
