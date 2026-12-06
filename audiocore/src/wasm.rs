//! The WebAssembly interface, for the AudioWorklet (`web/textplayer`). Plain exported
//! functions, no generated glue: streams are numbered handles, bytes and samples pass
//! through two buffers in the module's memory whose addresses JS asks for before each
//! use (they move when they grow).
//!
//! Output is always stereo, interleaved f32: mono is doubled.

// Exports need #[unsafe(no_mangle)]; nothing else here is unsafe.
#![allow(unsafe_code)]

use crate::ay::{AyStream, Chip, Format, Machine, Stereo};
use crate::dsd::DsdPush;
use crate::etracker::{self, EtrackerStream};
use crate::flac::{FlacPush, FlacStream};
use crate::midi::MidiStream;
use crate::mp3::Mp3Stream;
use crate::ogg::OggPush;
use crate::resample::Resampler;
use crate::sf2::{Layout, Pdta};
use crate::tfc::TfcStream;

/// `ay_format`'s value for E-Tracker modules (after the AY formats of `ay::Format`).
const ETRACKER_FORMAT: u32 = 8;
use crate::tracker::TrackerStream;
use crate::vgm::VgmPush;
use crate::wav::WavPush;

/// A stream fed as it downloads, besides MP3: FLAC, WAV, DSD, Ogg Vorbis or VGM. The
/// `flac_*` functions serve them all (`flac_new`, `wav_new`, `dsd_new`, `ogg_new` or
/// `vgm_new` makes one).
enum Push {
    Flac(FlacPush),
    Wav(WavPush),
    Dsd(Box<DsdPush>),
    Ogg(Box<OggPush>),
    Vgm(Box<VgmPush>),
}

impl Push {
    fn push(&mut self, bytes: &[u8]) {
        match self {
            Self::Flac(s) => s.push(bytes),
            Self::Wav(s) => s.push(bytes),
            Self::Dsd(s) => s.push(bytes),
            Self::Ogg(s) => s.push(bytes),
            Self::Vgm(s) => s.push(bytes),
        }
    }
    fn finish(&mut self) {
        match self {
            Self::Flac(s) => s.finish(),
            Self::Wav(s) => s.finish(),
            Self::Dsd(s) => s.finish(),
            Self::Ogg(s) => s.finish(),
            Self::Vgm(s) => s.finish(),
        }
    }
    fn read(&mut self, dst: &mut [f32]) -> usize {
        match self {
            Self::Flac(s) => s.read(dst),
            Self::Wav(s) => s.read(dst),
            Self::Dsd(s) => s.read(dst),
            Self::Ogg(s) => s.read(dst),
            Self::Vgm(s) => s.read(dst),
        }
    }
    fn ended(&self) -> bool {
        match self {
            Self::Flac(s) => s.ended(),
            Self::Wav(s) => s.ended(),
            Self::Dsd(s) => s.ended(),
            Self::Ogg(s) => s.ended(),
            Self::Vgm(s) => s.ended(),
        }
    }
    fn pending_bytes(&self) -> usize {
        match self {
            Self::Flac(s) => s.pending_bytes(),
            Self::Wav(s) => s.pending_bytes(),
            Self::Dsd(s) => s.pending_bytes(),
            Self::Ogg(s) => s.pending_bytes(),
            Self::Vgm(s) => s.pending_bytes(),
        }
    }
    fn rate(&self) -> u32 {
        match self {
            Self::Flac(s) => s.info().map_or(0, |i| i.rate),
            Self::Wav(s) => s.info().map_or(0, |i| i.rate),
            Self::Dsd(s) => s.info().map_or(0, |i| i.rate()),
            Self::Ogg(s) => s.info().map_or(0, |i| i.rate),
            Self::Vgm(s) => s.rate(),
        }
    }
    fn bitrate(&self) -> u32 {
        match self {
            Self::Flac(s) => s.bitrate(),
            Self::Wav(s) => s.bitrate(),
            Self::Dsd(s) => s.info().map_or(0, |i| i.bitrate()),
            Self::Ogg(s) => s.bitrate(),
            Self::Vgm(s) => s.bitrate(),
        }
    }
    /// Frames in the whole file (0: unknown).
    fn samples(&self) -> u64 {
        match self {
            Self::Flac(s) => s.info().map_or(0, |i| i.samples),
            Self::Wav(s) => s.info().map_or(0, |i| i.samples),
            Self::Dsd(s) => s.info().map_or(0, |i| i.frames()),
            // Ogg: the last page says it (the page reads it from the file's tail)
            Self::Ogg(_) => 0,
            Self::Vgm(s) => s.samples(),
        }
    }
    /// Where the audio starts in the file (the head's length).
    fn audio_start(&self) -> Option<usize> {
        match self {
            Self::Flac(s) => s.audio_start(),
            Self::Wav(s) => s.info().map(|i| i.start),
            Self::Dsd(s) => s.info().map(|i| i.start),
            Self::Ogg(s) => s.audio_start(),
            Self::Vgm(s) => s.audio_start(),
        }
    }
    fn first_sample(&self) -> Option<u64> {
        match self {
            Self::Flac(s) => s.first_sample(),
            Self::Wav(s) => s.first_sample(),
            Self::Dsd(s) => s.first_sample(),
            Self::Ogg(s) => s.first_sample(),
            Self::Vgm(s) => s.first_sample(),
        }
    }
    fn seek_points(&self) -> &[(u64, u64)] {
        match self {
            Self::Flac(s) => s.seek_points(),
            Self::Wav(_) | Self::Dsd(_) | Self::Ogg(_) | Self::Vgm(_) => &[],
        }
    }
}

/// A piece the `mod_*` functions play, the whole file loaded: a tracker module, AY music
/// (PT3, PT2, PT1, STC, STP, ST3, SQT, ASC), TFC (TurboFM), MIDI (on a SoundFont's parts,
/// see `midi_need`) or FLAC.
enum Piece {
    Mod(Box<TrackerStream>),
    Ay(AyStream),
    Flac(FlacStream),
    /// TurboFM music, at the chips' own rate.
    Tfc(Box<TfcStream>),
    /// E-Tracker music (SAA1099), at the chip's own rate.
    Saa(Box<EtrackerStream>),
    /// A MIDI piece and the SoundFont it plays on (`midi_font`).
    Midi(Box<MidiStream>, u32),
}

impl Piece {
    fn read(&mut self, dst: &mut [f32]) -> usize {
        match self {
            Self::Mod(t) => t.read(dst),
            Self::Ay(a) => a.read(dst),
            Self::Flac(f) => f.read(dst),
            Self::Tfc(t) => t.read(dst),
            Self::Saa(t) => t.read(dst),
            Self::Midi(m, _) => m.read(dst),
        }
    }
    fn duration(&self) -> f64 {
        match self {
            Self::Mod(t) => t.duration(),
            Self::Ay(a) => a.duration(),
            Self::Flac(f) => f.duration(),
            Self::Tfc(t) => t.duration(),
            Self::Saa(t) => t.duration(),
            Self::Midi(m, _) => m.duration(),
        }
    }
    fn seek(&mut self, seconds: f64) -> f64 {
        match self {
            Self::Mod(t) => t.seek(seconds),
            Self::Ay(a) => a.seek(seconds),
            Self::Flac(f) => f.seek(seconds),
            Self::Tfc(t) => t.seek(seconds),
            Self::Saa(t) => t.seek(seconds),
            Self::Midi(m, _) => m.seek(seconds),
        }
    }
    fn ended(&self) -> bool {
        match self {
            Self::Mod(t) => t.ended(),
            Self::Ay(a) => a.ended(),
            Self::Flac(f) => f.ended(),
            Self::Tfc(t) => t.ended(),
            Self::Saa(t) => t.ended(),
            Self::Midi(m, _) => m.ended(),
        }
    }
    fn take_events(&mut self, out: &mut Vec<u32>) {
        match self {
            Self::Mod(t) => t.take_events(out),
            Self::Ay(a) => a.take_events(out),
            Self::Flac(_) | Self::Tfc(_) | Self::Saa(_) | Self::Midi(..) => {}
        }
    }
    fn patterns(&self) -> Option<&[u8]> {
        match self {
            Self::Mod(t) => t.patterns(),
            Self::Ay(a) => Some(a.patterns()),
            Self::Flac(_) | Self::Tfc(_) | Self::Saa(_) | Self::Midi(..) => None,
        }
    }
    /// The rate it renders at: the one asked for, FLAC, TFC and E-Tracker their own.
    fn rate(&self, asked: u32) -> u32 {
        match self {
            Self::Flac(f) => f.sample_rate(),
            Self::Tfc(t) => t.sample_rate(),
            Self::Saa(t) => t.sample_rate(),
            _ => asked,
        }
    }
}
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

struct State {
    streams: Vec<Option<Mp3Stream>>,
    flacs: Vec<Option<Push>>,
    trackers: Vec<Option<Piece>>,
    // the machine AY music is loaded for (see `ay_machine`), its chip and stereo
    ay_machine: u32,
    ay_chip: u32,
    ay_stereo: u32,
    // the format of the next AY piece, by its name (see `ay_format`)
    ay_format: u32,
    // the SoundFont the next MIDI piece plays on, and the parts of each one in so far
    midi_font: u32,
    fonts: Vec<Font>,
    input: Vec<u8>,
    output: Vec<f32>,
    // sample-rate converters of the streams not at the output's rate (see `rs_new`)
    resamplers: Vec<Option<Resampler>>,
    // tracker views: a module's patterns, its events (see `mod_patterns`, `mod_events`)
    bytes: Vec<u8>,
    words: Vec<u32>,
}

static STATE: Mutex<State> = Mutex::new(State {
    streams: Vec::new(),
    flacs: Vec::new(),
    trackers: Vec::new(),
    ay_machine: 1, // the Spectrum 128, `Machine::default()`
    ay_chip: 0,
    ay_stereo: 0,
    ay_format: 0,
    midi_font: 0,
    fonts: Vec::new(),
    input: Vec::new(),
    output: Vec::new(),
    resamplers: Vec::new(),
    bytes: Vec::new(),
    words: Vec::new(),
});

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(&mut STATE.lock().unwrap_or_else(|e| e.into_inner()))
}

fn stream<R>(h: u32, default: R, f: impl FnOnce(&mut Mp3Stream) -> R) -> R {
    with(|st| match st.streams.get_mut(h as usize) {
        Some(Some(s)) => f(s),
        _ => default,
    })
}

/// A new MP3 stream; returns its handle.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_new() -> u32 {
    with(|st| {
        let s = Some(Mp3Stream::new());
        match st.streams.iter().position(Option::is_none) {
            Some(i) => {
                st.streams[i] = s;
                i as u32
            }
            None => {
                st.streams.push(s);
                (st.streams.len() - 1) as u32
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mp3_free(h: u32) {
    with(|st| {
        if let Some(slot) = st.streams.get_mut(h as usize) {
            *slot = None;
        }
    });
}

/// Address of a buffer for `len` input bytes: write them there, then call `mp3_push`.
#[unsafe(no_mangle)]
pub extern "C" fn input_buffer(len: u32) -> *mut u8 {
    with(|st| {
        st.input.resize(len as usize, 0);
        st.input.as_mut_ptr()
    })
}

/// Feeds the first `len` bytes of the input buffer to stream `h`.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_push(h: u32, len: u32) {
    with(|st| {
        let State { streams, input, .. } = st;
        if let Some(Some(s)) = streams.get_mut(h as usize) {
            s.push(&input[..(len as usize).min(input.len())]);
        }
    });
}

/// The file is complete.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_finish(h: u32) {
    stream(h, (), Mp3Stream::finish);
}

/// Address of the output buffer, room for `frames` stereo frames.
#[unsafe(no_mangle)]
pub extern "C" fn output_buffer(frames: u32) -> *mut f32 {
    with(|st| {
        st.output.resize(frames as usize * 2, 0.0);
        st.output.as_mut_ptr()
    })
}

/// A sample-rate converter from `in_rate` to `out_rate` (stereo); returns its handle.
/// A stream at another rate than the output plays through one: push what the stream
/// gives, read what the output takes.
#[unsafe(no_mangle)]
pub extern "C" fn rs_new(in_rate: u32, out_rate: u32) -> u32 {
    with(|st| {
        let r = Some(Resampler::new(in_rate, out_rate));
        match st.resamplers.iter().position(Option::is_none) {
            Some(i) => {
                st.resamplers[i] = r;
                i as u32
            }
            None => {
                st.resamplers.push(r);
                (st.resamplers.len() - 1) as u32
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_free(h: u32) {
    with(|st| {
        if let Some(slot) = st.resamplers.get_mut(h as usize) {
            *slot = None;
        }
    });
}

fn resampler<R>(h: u32, default: R, f: impl FnOnce(&mut Resampler) -> R) -> R {
    with(|st| match st.resamplers.get_mut(h as usize) {
        Some(Some(r)) => f(r),
        _ => default,
    })
}

/// Input frames converter `h` still needs before it can give `frames` more.
#[unsafe(no_mangle)]
pub extern "C" fn rs_need(h: u32, frames: u32) -> u32 {
    resampler(h, 0, |r| r.need(frames as usize) as u32)
}

/// Pushes the first `frames` stereo frames of the output buffer (what a stream's read
/// just gave) into converter `h`.
#[unsafe(no_mangle)]
pub extern "C" fn rs_push(h: u32, frames: u32) {
    with(|st| {
        let State {
            resamplers, output, ..
        } = st;
        if let Some(Some(r)) = resamplers.get_mut(h as usize) {
            r.push(&output[..(frames as usize * 2).min(output.len())]);
        }
    });
}

/// The stream has no more frames.
#[unsafe(no_mangle)]
pub extern "C" fn rs_finish(h: u32) {
    resampler(h, (), Resampler::finish);
}

/// Reads up to `frames` converted stereo frames into the output buffer (sized by
/// `output_buffer` first); returns how many.
#[unsafe(no_mangle)]
pub extern "C" fn rs_read(h: u32, frames: u32) -> u32 {
    with(|st| {
        let State {
            resamplers, output, ..
        } = st;
        let Some(Some(r)) = resamplers.get_mut(h as usize) else {
            return 0;
        };
        let frames = (frames as usize).min(output.len() / 2);
        r.read(&mut output[..frames * 2]) as u32
    })
}

/// 1 once converter `h` is finished and everything has been read.
#[unsafe(no_mangle)]
pub extern "C" fn rs_ended(h: u32) -> u32 {
    resampler(h, 1, |r| u32::from(r.ended()))
}

/// Reads up to `frames` stereo frames of stream `h` into the output buffer (sized by
/// `output_buffer` first); returns how many were written.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_read(h: u32, frames: u32) -> u32 {
    with(|st| {
        let State {
            streams, output, ..
        } = st;
        let Some(Some(s)) = streams.get_mut(h as usize) else {
            return 0;
        };
        let frames = (frames as usize).min(output.len() / 2);
        s.read_stereo(&mut output[..frames * 2]) as u32
    })
}

/// Bytes received by stream `h` and not decoded yet (for download pacing).
#[unsafe(no_mangle)]
pub extern "C" fn mp3_pending_bytes(h: u32) -> u32 {
    stream(h, 0, |s| s.pending_bytes() as u32)
}

/// Stream `h` drops its last `frames` frames: after a seek, the original's end padding
/// (`mp3_end_padding`), so the gapless end cut stays exact.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_trim_end(h: u32, frames: u32) {
    stream(h, (), |s| s.trim_end(u64::from(frames)));
}

/// The end padding from stream `h`'s tag, frames (0 without one).
#[unsafe(no_mangle)]
pub extern "C" fn mp3_end_padding(h: u32) -> u32 {
    stream(h, 0, |s| s.end_padding() as u32)
}

/// Bitrate of the first audio frame, kbps (0 until decoded).
#[unsafe(no_mangle)]
pub extern "C" fn mp3_bitrate(h: u32) -> u32 {
    stream(h, 0, |s| s.bitrate())
}

/// File offset of the first audio frame; -1 until found.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_audio_start(h: u32) -> f64 {
    stream(h, -1.0, |s| s.audio_start().map_or(-1.0, |o| o as f64))
}

/// Sample rate (0 until the first frame is decoded).
#[unsafe(no_mangle)]
pub extern "C" fn mp3_sample_rate(h: u32) -> u32 {
    stream(h, 0, |s| s.format().map_or(0, |(_, r)| r))
}

/// Length in frames after gapless trimming, from the stream's tag; -1 if unknown.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_total_frames(h: u32) -> f64 {
    stream(h, -1.0, |s| s.total_frames().map_or(-1.0, |t| t as f64))
}

/// 1 once everything is decoded and read.
#[unsafe(no_mangle)]
pub extern "C" fn mp3_ended(h: u32) -> u32 {
    stream(h, 1, |s| u32::from(s.ended()))
}

// --- tracker modules -----------------------------------------------------------------

fn tracker<R>(h: u32, default: R, f: impl FnOnce(&mut Piece) -> R) -> R {
    with(|st| match st.trackers.get_mut(h as usize) {
        Some(Some(t)) => f(t),
        _ => default,
    })
}

/// Loads a module from the first `len` bytes of the input buffer, to play at `rate`:
/// FLAC, TFC or E-Tracker (at its own rate: see `mod_rate`), a tracker module (MOD, XM, S3M, IT) or AY music
/// (PT3, also TurboSound; PT2, PT1, STC, STP, ST3, SQT (TurboSound too) and ASC when `ay_format` says so; as on the machine of
/// `ay_machine`); returns its handle, or u32::MAX if it is none of them.
#[unsafe(no_mangle)]
pub extern "C" fn mod_new(len: u32, rate: u32) -> u32 {
    with(|st| {
        let bytes = &st.input[..(len as usize).min(st.input.len())];
        let machine = Machine::from_index(st.ay_machine);
        let (chip, stereo) = (
            Chip::from_index(st.ay_chip),
            Stereo::from_index(st.ay_stereo),
        );
        let format = Format::from_index(st.ay_format);
        // FLAC, TFC and MIDI say what they are; then AY music: xmrs takes almost anything
        // for a MOD
        let flac = bytes
            .starts_with(b"fLaC")
            .then(|| FlacStream::new(bytes.to_vec()))
            .flatten()
            .map(Piece::Flac)
            .or_else(|| TfcStream::new(bytes).map(|t| Piece::Tfc(Box::new(t))))
            .or_else(|| {
                // E-Tracker: by the compiler's note, or by the file's name (`ay_format`)
                (etracker::signed(bytes) || st.ay_format == ETRACKER_FORMAT)
                    .then(|| EtrackerStream::new(bytes))
                    .flatten()
                    .map(|t| Piece::Saa(Box::new(t)))
            });
        let font = st.midi_font;
        let Some(t) = flac
            .or_else(|| MidiStream::new(bytes, rate).map(|m| Piece::Midi(Box::new(m), font)))
            .or_else(|| {
                AyStream::with_format(bytes, rate, machine, format).map(|mut a| {
                    a.set_chip(chip);
                    a.set_stereo(stereo);
                    Piece::Ay(a)
                })
            })
            .or_else(|| TrackerStream::new(bytes, rate).map(|t| Piece::Mod(Box::new(t))))
        else {
            return u32::MAX;
        };
        match st.trackers.iter().position(Option::is_none) {
            Some(i) => {
                st.trackers[i] = Some(t);
                i as u32
            }
            None => {
                st.trackers.push(Some(t));
                (st.trackers.len() - 1) as u32
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mod_free(h: u32) {
    with(|st| {
        if let Some(slot) = st.trackers.get_mut(h as usize) {
            *slot = None;
        }
    });
}

/// Renders up to `frames` stereo frames of module `h` into the output buffer (sized by
/// `output_buffer` first); returns how many. Fewer: the song has ended.
#[unsafe(no_mangle)]
pub extern "C" fn mod_read(h: u32, frames: u32) -> u32 {
    with(|st| {
        let State {
            trackers, output, ..
        } = st;
        let Some(Some(t)) = trackers.get_mut(h as usize) else {
            return 0;
        };
        let n = (frames as usize * 2).min(output.len());
        (t.read(&mut output[..n]) / 2) as u32
    })
}

/// Length of module `h`'s song, seconds.
#[unsafe(no_mangle)]
pub extern "C" fn mod_duration(h: u32) -> f64 {
    tracker(h, 0.0, |t| t.duration())
}

/// The engine's version (Cargo.toml): `major << 16 | minor << 8 | patch`.
#[unsafe(no_mangle)]
pub extern "C" fn audiocore_version() -> u32 {
    env!("CARGO_PKG_VERSION")
        .split('.')
        .take(3)
        .map(|p| p.parse::<u32>().unwrap_or(0).min(255))
        .fold(0, |v, p| v << 8 | p)
}

/// The rate module `h` renders at, given the `rate` it was loaded for: that one, but a
/// FLAC file's own (the worklet resamples it to the context's).
#[unsafe(no_mangle)]
pub extern "C" fn mod_rate(h: u32, rate: u32) -> u32 {
    tracker(h, rate, |t| t.rate(rate))
}

/// Jumps module `h` to `seconds` (snapped to a row start); returns where it landed.
#[unsafe(no_mangle)]
pub extern "C" fn mod_seek(h: u32, seconds: f64) -> f64 {
    tracker(h, 0.0, |t| t.seek(seconds))
}

/// 1 once module `h`'s song has ended.
#[unsafe(no_mangle)]
pub extern "C" fn mod_ended(h: u32) -> u32 {
    tracker(h, 1, |t| u32::from(t.ended()))
}

/// Module `h`'s patterns as the tracker shows them, in the byte form of
/// `pattern::Patterns::to_bytes`, put at `bytes_buffer()`; returns the length, 0 for a
/// format without a pattern view.
#[unsafe(no_mangle)]
pub extern "C" fn mod_patterns(h: u32) -> u32 {
    with(|st| {
        let State {
            trackers, bytes, ..
        } = st;
        bytes.clear();
        if let Some(Some(t)) = trackers.get(h as usize)
            && let Some(p) = t.patterns()
        {
            bytes.extend_from_slice(p);
        }
        u32::try_from(bytes.len()).unwrap_or(0)
    })
}

/// Where `mod_patterns` put the bytes (valid until the next call into the module).
#[unsafe(no_mangle)]
pub extern "C" fn bytes_buffer() -> *const u8 {
    with(|st| st.bytes.as_ptr())
}

/// The rows and ticks module `h` played since the last call, as event words (see
/// `tracker::ROW`), put at `words_buffer()`; returns how many words.
#[unsafe(no_mangle)]
pub extern "C" fn mod_events(h: u32) -> u32 {
    with(|st| {
        let State {
            trackers, words, ..
        } = st;
        words.clear();
        if let Some(Some(t)) = trackers.get_mut(h as usize) {
            t.take_events(words);
        }
        u32::try_from(words.len()).unwrap_or(0)
    })
}

/// Where `mod_events` put the words (valid until the next call into the module).
#[unsafe(no_mangle)]
pub extern "C" fn words_buffer() -> *const u32 {
    with(|st| st.words.as_ptr())
}

/// A SoundFont's parts in so far: its head (until its layout is known), its preset
/// tables, the samples (their spans) downloaded; kept for the next MIDI pieces.
#[derive(Default)]
struct Font {
    head: Vec<u8>,
    layout: Option<Layout>,
    pdta: Option<Pdta>,
    samples: HashMap<usize, Vec<i16>>,
    /// The last SoundFont made, and of which samples.
    built: Option<(BTreeSet<usize>, Arc<rustysynth::SoundFont>)>,
}

/// The SoundFont MIDI pieces loaded from now on play on: its number (the page's list).
#[unsafe(no_mangle)]
pub extern "C" fn midi_font(n: u32) {
    with(|st| st.midi_font = n.min(255));
}

/// What MIDI piece `h` still needs of its SoundFont: the count of byte ranges written to
/// the words buffer, an (offset, length) pair each; 0: nothing, it plays (or is no
/// MIDI). The page downloads them, hands each over (`midi_give`) and asks again.
#[unsafe(no_mangle)]
pub extern "C" fn midi_need(h: u32) -> u32 {
    with(|st| {
        let State {
            trackers,
            fonts,
            words,
            ..
        } = st;
        let Some(Some(Piece::Midi(m, n))) = trackers.get_mut(h as usize) else {
            return 0;
        };
        if m.ready() {
            return 0;
        }
        let n = *n as usize;
        if fonts.len() <= n {
            fonts.resize_with(n + 1, Font::default);
        }
        let font = &mut fonts[n];
        let ranges: Vec<(u64, u64)> = match (&font.layout, &font.pdta) {
            (None, _) => match crate::sf2::layout(&font.head) {
                Err(0) => return 0, // not a SoundFont: it stays silent
                Err(len) => vec![(0, (len as u64).max(64 << 10))],
                Ok(_) => unreachable!("the layout is kept once known"),
            },
            (Some(l), None) => vec![l.pdta],
            (Some(l), Some(p)) => {
                let need = p.needed(m.song().notes());
                let missing = need.iter().filter(|s| !font.samples.contains_key(s));
                let ranges = crate::sf2::ranges(l, missing.map(|&s| p.span(s)));
                if ranges.is_empty() {
                    // all in: a SoundFont of them (the last one again if the same)
                    let sf = match &font.built {
                        Some((had, sf)) if *had == need => Arc::clone(sf),
                        _ => {
                            let data = need
                                .iter()
                                .filter_map(|s| font.samples.get(s).map(|d| (*s, d.clone())))
                                .collect();
                            let Some(sf) = p.build(&data) else { return 0 };
                            let sf = Arc::new(sf);
                            font.built = Some((need, Arc::clone(&sf)));
                            sf
                        }
                    };
                    m.set_soundfont(&sf);
                    return 0;
                }
                ranges
            }
        };
        words.clear();
        for (at, len) in &ranges {
            words.push(u32::try_from(*at).unwrap_or(u32::MAX));
            words.push(u32::try_from(*len).unwrap_or(u32::MAX));
        }
        ranges.len() as u32
    })
}

/// The first `len` bytes of the input buffer: the SoundFont of MIDI piece `h` from byte
/// `at` (a range `midi_need` asked for).
#[unsafe(no_mangle)]
pub extern "C" fn midi_give(h: u32, at: f64, len: u32) {
    with(|st| {
        let State {
            trackers,
            fonts,
            input,
            ..
        } = st;
        let Some(Some(Piece::Midi(m, n))) = trackers.get(h as usize) else {
            return;
        };
        let Some(font) = fonts.get_mut(*n as usize) else {
            return;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // bytes
        let at = at.max(0.0) as u64;
        let bytes = &input[..(len as usize).min(input.len())];
        let Some(l) = font.layout else {
            if at == 0 {
                font.head = bytes.to_vec();
                if let Ok(l) = crate::sf2::layout(&font.head) {
                    font.layout = Some(l);
                    font.head = Vec::new();
                }
            }
            return;
        };
        let Some(p) = &font.pdta else {
            if at == l.pdta.0 {
                font.pdta = Pdta::new(bytes.to_vec());
            }
            return;
        };
        // the samples in the range
        let end = at + bytes.len() as u64;
        for s in p.needed(m.song().notes()) {
            let (a, b) = p.span(s);
            let (from, to) = (l.smpl.0 + 2 * u64::from(a), l.smpl.0 + 2 * u64::from(b));
            if from >= at && to <= end && !font.samples.contains_key(&s) {
                #[allow(clippy::cast_possible_truncation)] // within the range
                let d = &bytes[(from - at) as usize..(to - at) as usize];
                let v = d
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes(*c))
                    .collect();
                font.samples.insert(s, v);
            }
        }
    });
}

/// The machine AY music loaded from now on plays as: 0 the Pentagon, 1 the ZX Spectrum
/// 128 (the default; see `ay::Machine`).
#[unsafe(no_mangle)]
pub extern "C" fn ay_machine(m: u32) {
    with(|st| st.ay_machine = m);
}

/// The chip AY music plays on, 0 the AY-3-8910 (the default), 1 the YM2149: for what is
/// playing at once, and what is loaded from now on.
#[unsafe(no_mangle)]
pub extern "C" fn ay_chip(c: u32) {
    with(|st| {
        st.ay_chip = c;
        for p in st.trackers.iter_mut().flatten() {
            if let Piece::Ay(a) = p {
                a.set_chip(Chip::from_index(c));
            }
        }
    });
}

/// The stereo layout of AY music, 0 ABC (the default), 1 ACB, 2 mono: for what is
/// playing at once, and what is loaded from now on.
#[unsafe(no_mangle)]
pub extern "C" fn ay_stereo(s: u32) {
    with(|st| {
        st.ay_stereo = s;
        for p in st.trackers.iter_mut().flatten() {
            if let Piece::Ay(a) = p {
                a.set_stereo(Stereo::from_index(s));
            }
        }
    });
}

/// The format of the next AY piece loaded, as its file's name says (Pro Tracker 2 and
/// Sound Tracker (Pro) don't say so themselves): 0 PT3 (or not AY), 1 PT2, 2 STC, 3 STP, 4 ST3, 5 PT1, 6 SQT, 7 ASC;
/// 8 an E-Tracker module (SAA1099), which isn't AY music but doesn't always say what it is either.
#[unsafe(no_mangle)]
pub extern "C" fn ay_format(f: u32) {
    with(|st| st.ay_format = f);
}

// --- FLAC and WAV as they download (the MP3 way): `flac_*` as `mp3_*` -----------------

fn flac<R>(h: u32, default: R, f: impl FnOnce(&mut Push) -> R) -> R {
    with(|st| match st.flacs.get_mut(h as usize) {
        Some(Some(s)) => f(s),
        _ => default,
    })
}

/// A new FLAC stream: its bytes come with `flac_push`, from the file's start (or, after a
/// seek, its head and then the bytes from a seek point or anywhere).
#[unsafe(no_mangle)]
pub extern "C" fn flac_new() -> u32 {
    new_push(Push::Flac(FlacPush::new()))
}

/// A new WAV stream, played with the `flac_*` functions: its bytes come with `flac_push`,
/// from the file's start, or (after a seek) its head and then the bytes from frame
/// `first` on.
#[unsafe(no_mangle)]
pub extern "C" fn wav_new(first: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a frame number
    new_push(Push::Wav(WavPush::starting_at(first.max(0.0) as u64)))
}

/// A DSD stream (DSF or DSDIFF), played with the `flac_*` functions: its bytes come
/// with `flac_push`, from the file's start, or (after a seek) its head and then the bytes
/// from the seek unit that holds frame `first` (see `dsd_granule`); the first `skip`
/// frames decoded are dropped (at least `dsd_warmup`: the filters' reach).
#[unsafe(no_mangle)]
pub extern "C" fn dsd_new(first: f64, skip: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // frame numbers
    new_push(Push::Dsd(Box::new(DsdPush::starting_at(
        first.max(0.0) as u64,
        skip.max(0.0) as u64,
    ))))
}

/// An Ogg Vorbis stream, played with the `flac_*` functions: its bytes come with
/// `flac_push`, from the file's start, or (after a seek) its head (up to
/// `flac_audio_start`) and then bytes from anywhere before frame `target`: the stream
/// finds a page, learns where it is from its granule position and drops the frames up to
/// the target (`flac_first_sample` says where it landed).
#[unsafe(no_mangle)]
pub extern "C" fn ogg_new(target: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a frame number
    new_push(Push::Ogg(Box::new(OggPush::starting_at(
        target.max(0.0) as u64
    ))))
}

/// A DSD stream's frames in a seek unit (0 until its head is read, or no seeking; other
/// streams: 0); `wav_block` gives its bytes.
#[unsafe(no_mangle)]
pub extern "C" fn dsd_granule(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // frames
    flac(h, 0.0, |s| match s {
        Push::Dsd(d) => d.info().map_or(0.0, |i| i.granule() as f64),
        _ => 0.0,
    })
}

/// The frames a seek of a DSD stream drops at least (0 until its head is read).
#[unsafe(no_mangle)]
pub extern "C" fn dsd_warmup(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // frames
    flac(h, 0.0, |s| match s {
        Push::Dsd(d) => d.info().map_or(0.0, |i| i.warmup() as f64),
        _ => 0.0,
    })
}

/// A VGM stream (OPL chips) the `flac_*` functions play, at the chip's rate; from
/// `seconds` (a seek: the bytes still come from the file's start, the commands before
/// the time run without sound; `flac_first_sample` says where it landed).
#[unsafe(no_mangle)]
pub extern "C" fn vgm_new(seconds: f64) -> u32 {
    new_push(Push::Vgm(Box::new(VgmPush::new(seconds))))
}

/// A WAV stream's bytes per frame, a DSD stream's per seek unit (0 until its head is
/// read; FLAC, VGM: 0).
#[unsafe(no_mangle)]
pub extern "C" fn wav_block(h: u32) -> u32 {
    flac(h, 0, |s| match s {
        Push::Wav(w) => w.info().map_or(0, |i| i.block),
        Push::Dsd(d) => d
            .info()
            .map_or(0, |i| u32::try_from(i.granule_bytes()).unwrap_or(0)),
        Push::Flac(_) | Push::Ogg(_) | Push::Vgm(_) => 0,
    })
}

fn new_push(s: Push) -> u32 {
    with(|st| {
        let s = Some(s);
        match st.flacs.iter().position(Option::is_none) {
            Some(i) => {
                st.flacs[i] = s;
                i as u32
            }
            None => {
                st.flacs.push(s);
                (st.flacs.len() - 1) as u32
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn flac_free(h: u32) {
    with(|st| {
        if let Some(slot) = st.flacs.get_mut(h as usize) {
            *slot = None;
        }
    });
}

/// The first `len` bytes of the input buffer, as they downloaded.
#[unsafe(no_mangle)]
pub extern "C" fn flac_push(h: u32, len: u32) {
    with(|st| {
        let State { flacs, input, .. } = st;
        if let Some(Some(s)) = flacs.get_mut(h as usize) {
            s.push(&input[..(len as usize).min(input.len())]);
        }
    });
}

/// All the bytes are in.
#[unsafe(no_mangle)]
pub extern "C" fn flac_finish(h: u32) {
    flac(h, (), Push::finish);
}

/// Up to `frames` stereo frames into the output buffer; fewer: waiting for bytes or ended.
#[unsafe(no_mangle)]
pub extern "C" fn flac_read(h: u32, frames: u32) -> u32 {
    with(|st| {
        let State { flacs, output, .. } = st;
        let Some(Some(s)) = flacs.get_mut(h as usize) else {
            return 0;
        };
        let frames = (frames as usize).min(output.len() / 2);
        (s.read(&mut output[..frames * 2]) / 2) as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn flac_ended(h: u32) -> u32 {
    flac(h, 1, |s| u32::from(s.ended()))
}

#[unsafe(no_mangle)]
pub extern "C" fn flac_pending_bytes(h: u32) -> u32 {
    flac(h, 0, |s| {
        u32::try_from(s.pending_bytes()).unwrap_or(u32::MAX)
    })
}

/// The stream's rate (0 until its head is read).
#[unsafe(no_mangle)]
pub extern "C" fn flac_sample_rate(h: u32) -> u32 {
    flac(h, 0, |s| s.rate())
}

/// The average bitrate of what was decoded, kbit/s (0 before a frame).
#[unsafe(no_mangle)]
pub extern "C" fn flac_bitrate(h: u32) -> u32 {
    flac(h, 0, |s| s.bitrate())
}

/// The whole file's length in frames; -1 if unknown.
#[unsafe(no_mangle)]
pub extern "C" fn flac_total_frames(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // samples
    flac(h, -1.0, |s| {
        let n = s.samples();
        if n > 0 { n as f64 } else { -1.0 }
    })
}

/// Where the first frame starts in the file (the head's length); -1 until read.
#[unsafe(no_mangle)]
pub extern "C" fn flac_audio_start(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // bytes
    flac(h, -1.0, |s| s.audio_start().map_or(-1.0, |a| a as f64))
}

/// Drops the first `samples` decoded: after a seek, the way from the seek point to the
/// target.
#[unsafe(no_mangle)]
pub extern "C" fn flac_skip(h: u32, samples: f64) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples
    flac(h, (), |s| {
        if let Push::Flac(f) = s {
            f.skip(samples.max(0.0) as u64);
        }
    });
}

/// The first sample of the first frame decoded (after a seek: where it landed); -1 until.
#[unsafe(no_mangle)]
pub extern "C" fn flac_first_sample(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // samples
    flac(h, -1.0, |s| s.first_sample().map_or(-1.0, |v| v as f64))
}

/// The seek points from the head (SEEKTABLE): their count, then each one's sample and
/// offset from the first frame.
#[unsafe(no_mangle)]
pub extern "C" fn flac_seek_count(h: u32) -> u32 {
    flac(h, 0, |s| u32::try_from(s.seek_points().len()).unwrap_or(0))
}

#[unsafe(no_mangle)]
pub extern "C" fn flac_seek_sample(h: u32, i: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // samples
    flac(h, -1.0, |s| {
        s.seek_points().get(i as usize).map_or(-1.0, |p| p.0 as f64)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn flac_seek_offset(h: u32, i: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // bytes
    flac(h, -1.0, |s| {
        s.seek_points().get(i as usize).map_or(-1.0, |p| p.1 as f64)
    })
}
