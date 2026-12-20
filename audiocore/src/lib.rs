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
//! - [`ogg::OggPush`]: Ogg Vorbis (lewton) and Opus (opus-pure), chained files too, gapless by
//!   the granule positions, as it downloads.
//! - [`aac::AacPush`]: AAC-LC (ADTS, MP4), our own decoder, gapless by the edit list.
//! - [`ay::AyStream`]: ZX Spectrum AY music (PT3 and SQT with TurboSound, PT2, PT1, STC and ST3, STP, ASC) on emulated
//!   AY-3-8910 / YM2149 chips (`psg`).
//!
//! Each format is a Cargo feature, all on by default: a smaller build takes only some
//! (`--no-default-features --features mp3,aac`).
//!
//! The WebAssembly interface is in
//! `wasm` (only on wasm32); everything else is plain Rust, tested on the host.

#![deny(unsafe_code)]

// Each format only in a build with its feature (Cargo.toml); the sample-rate converter
// and the views' event words always.
#[cfg(feature = "aac")]
pub mod aac;
#[cfg(feature = "aac")]
mod aac_tables;
#[cfg(feature = "ay")]
pub mod asc;
#[cfg(feature = "ay")]
pub mod ay;
#[cfg(feature = "ay")]
pub mod ayemul;
#[cfg(feature = "ay")]
pub mod aypattern;
#[cfg(feature = "dsd")]
pub mod dsd;
#[cfg(feature = "dsd")]
pub mod dst;
#[cfg(feature = "saa")]
pub mod etracker;
pub mod events;
#[cfg(feature = "flac")]
pub mod flac;
#[cfg(any(feature = "vgm", feature = "tfc"))]
pub mod fm;
#[cfg(feature = "ay")]
pub mod framedump;
#[cfg(feature = "aac")]
pub mod latm;
#[cfg(feature = "ay")]
pub mod lh5;
#[cfg(feature = "midi")]
pub mod midi;
#[cfg(feature = "mp3")]
pub mod mp3;
#[cfg(feature = "aac")]
pub mod mp4;
#[cfg(any(feature = "ogg", feature = "opus"))]
pub mod ogg;
#[cfg(feature = "modules")]
pub mod pattern;
#[cfg(feature = "aac")]
mod ps;
#[cfg(feature = "ay")]
pub mod psg;
#[cfg(feature = "ay")]
pub mod pt1;
#[cfg(feature = "ay")]
pub mod pt2;
#[cfg(feature = "ay")]
pub mod pt3;
pub mod push;
#[cfg(feature = "ay")]
pub mod regdump;
pub mod resample;
#[cfg(feature = "ay")]
pub mod rows;
#[cfg(feature = "saa")]
pub mod saa;
#[cfg(feature = "aac")]
mod sbr;
#[cfg(feature = "aac")]
mod sbr_tables;
#[cfg(feature = "midi")]
pub mod sf2;
#[cfg(feature = "ay")]
pub mod sqt;
#[cfg(feature = "ay")]
pub mod stc;
#[cfg(feature = "ay")]
pub mod stp;
#[cfg(feature = "tfc")]
pub mod tfc;
#[cfg(feature = "modules")]
pub mod tracker;
#[cfg(feature = "vgm")]
pub mod vgm;
#[cfg(feature = "wav")]
pub mod wav;
#[cfg(feature = "ay")]
pub mod z80;

/// The engine's version (its crate's).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(target_arch = "wasm32")]
mod wasm;
