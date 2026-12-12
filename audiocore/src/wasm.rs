//! The WebAssembly interface, for the AudioWorklet (`web/textplayer`). Plain exported
//! functions, no generated glue: streams are numbered handles, bytes and samples pass
//! through two buffers in the module's memory whose addresses JS asks for before each
//! use (they move when they grow).
//!
//! Output is always stereo, interleaved f32: mono is doubled.

// Exports need #[unsafe(no_mangle)]; nothing else here is unsafe.
#![allow(unsafe_code)]

#[cfg(feature = "aac")]
use crate::aac::AacPush;
#[cfg(feature = "ay")]
use crate::ay::{AyStream, Chip, Format, Machine, Stereo};
#[cfg(feature = "dsd")]
use crate::dsd::DsdPush;
#[cfg(feature = "saa")]
use crate::etracker::{self, EtrackerStream};
#[cfg(feature = "flac")]
use crate::flac::{FlacPush, FlacStream};
#[cfg(any(feature = "ogg", feature = "opus"))]
use crate::ogg::OggPush;
use crate::resample::Resampler;
#[cfg(feature = "tfc")]
use crate::tfc::TfcStream;
#[cfg(feature = "modules")]
use crate::tracker::TrackerStream;
#[cfg(feature = "vgm")]
use crate::vgm::VgmPush;
#[cfg(feature = "wav")]
use crate::wav::WavPush;
use std::sync::Mutex;

/// `ay_format`'s value for E-Tracker modules (after the AY formats of `ay::Format`).
#[cfg(feature = "saa")]
const ETRACKER_FORMAT: u32 = 8;

/// A stream fed as it downloads, besides MP3: FLAC, WAV, DSD, Ogg (Vorbis, Opus), AAC or VGM.
/// The `flac_*` functions serve them all (`flac_new`, `wav_new`, `dsd_new`, `ogg_new`,
/// `aac_new` or `vgm_new` makes one; each only in a build with its format).
trait Push {
    fn push(&mut self, bytes: &[u8]);
    fn finish(&mut self);
    fn read(&mut self, dst: &mut [f32]) -> usize;
    fn ended(&self) -> bool;
    fn pending_bytes(&self) -> usize;
    fn first_sample(&self) -> Option<u64>;
    fn rate(&self) -> u32;
    fn bitrate(&self) -> u32;
    /// Frames in the whole file (0: unknown).
    fn samples(&self) -> u64;
    /// Where the audio starts in the file (the head's length).
    fn audio_start(&self) -> Option<usize>;
    /// FLAC: the seek points from its head.
    fn seek_points(&self) -> &[(u64, u64)] {
        &[]
    }
    /// FLAC: drops the first samples decoded.
    fn skip(&mut self, _samples: u64) {}
    /// AAC: the file offset it needs bytes from next; the bytes pushed from now on start
    /// at `offset`.
    #[cfg(feature = "aac")]
    fn want(&self) -> Option<u64> {
        None
    }
    #[cfg(feature = "aac")]
    fn jump(&mut self, _offset: u64) {}
    /// AAC: the tools of HE-AAC found (1 SBR, 2 parametric stereo).
    #[cfg(feature = "aac")]
    fn tools(&self) -> u32 {
        0
    }
    /// DSD: frames in a seek unit, frames a seek drops at least.
    #[cfg(feature = "dsd")]
    fn granule(&self) -> u64 {
        0
    }
    #[cfg(feature = "dsd")]
    fn warmup(&self) -> u64 {
        0
    }
    /// WAV: bytes per frame; DSD: per seek unit.
    fn block(&self) -> u32 {
        0
    }
}

/// The methods every pushed stream has under the same names.
#[allow(unused_macros)] // a build with none of them
macro_rules! common {
    ($t:ty) => {
        fn push(&mut self, bytes: &[u8]) {
            <$t>::push(self, bytes);
        }
        fn finish(&mut self) {
            <$t>::finish(self);
        }
        fn read(&mut self, dst: &mut [f32]) -> usize {
            <$t>::read(self, dst)
        }
        fn ended(&self) -> bool {
            <$t>::ended(self)
        }
        fn pending_bytes(&self) -> usize {
            <$t>::pending_bytes(self)
        }
        fn first_sample(&self) -> Option<u64> {
            <$t>::first_sample(self)
        }
    };
}

#[cfg(feature = "flac")]
impl Push for FlacPush {
    common!(FlacPush);
    fn rate(&self) -> u32 {
        self.info().map_or(0, |i| i.rate)
    }
    fn bitrate(&self) -> u32 {
        FlacPush::bitrate(self)
    }
    fn samples(&self) -> u64 {
        self.info().map_or(0, |i| i.samples)
    }
    fn audio_start(&self) -> Option<usize> {
        FlacPush::audio_start(self)
    }
    fn seek_points(&self) -> &[(u64, u64)] {
        FlacPush::seek_points(self)
    }
    fn skip(&mut self, samples: u64) {
        FlacPush::skip(self, samples);
    }
}

#[cfg(feature = "wav")]
impl Push for WavPush {
    common!(WavPush);
    fn rate(&self) -> u32 {
        self.info().map_or(0, |i| i.rate)
    }
    fn bitrate(&self) -> u32 {
        WavPush::bitrate(self)
    }
    fn samples(&self) -> u64 {
        self.info().map_or(0, |i| i.samples)
    }
    fn audio_start(&self) -> Option<usize> {
        self.info().map(|i| i.start)
    }
    fn block(&self) -> u32 {
        self.info().map_or(0, |i| i.block)
    }
}

#[cfg(feature = "dsd")]
impl Push for DsdPush {
    common!(DsdPush);
    fn rate(&self) -> u32 {
        self.info().map_or(0, |i| i.rate())
    }
    fn bitrate(&self) -> u32 {
        self.info().map_or(0, |i| i.bitrate())
    }
    fn samples(&self) -> u64 {
        self.info().map_or(0, |i| i.frames())
    }
    fn audio_start(&self) -> Option<usize> {
        self.info().map(|i| i.start)
    }
    fn granule(&self) -> u64 {
        self.info().map_or(0, |i| i.granule())
    }
    fn warmup(&self) -> u64 {
        self.info().map_or(0, |i| i.warmup())
    }
    fn block(&self) -> u32 {
        self.info()
            .map_or(0, |i| u32::try_from(i.granule_bytes()).unwrap_or(0))
    }
}

#[cfg(any(feature = "ogg", feature = "opus"))]
impl Push for OggPush {
    common!(OggPush);
    fn rate(&self) -> u32 {
        self.info().map_or(0, |i| i.rate)
    }
    fn bitrate(&self) -> u32 {
        OggPush::bitrate(self)
    }
    // the last page says it (the page reads it from the file's tail)
    fn samples(&self) -> u64 {
        0
    }
    fn audio_start(&self) -> Option<usize> {
        OggPush::audio_start(self)
    }
}

#[cfg(feature = "aac")]
impl Push for AacPush {
    common!(AacPush);
    fn rate(&self) -> u32 {
        AacPush::rate(self)
    }
    fn bitrate(&self) -> u32 {
        AacPush::bitrate(self)
    }
    fn samples(&self) -> u64 {
        AacPush::samples(self)
    }
    fn audio_start(&self) -> Option<usize> {
        AacPush::audio_start(self).and_then(|a| usize::try_from(a).ok())
    }
    fn want(&self) -> Option<u64> {
        AacPush::want(self)
    }
    fn jump(&mut self, offset: u64) {
        AacPush::jump(self, offset);
    }
    fn tools(&self) -> u32 {
        AacPush::tools(self)
    }
}

#[cfg(feature = "vgm")]
impl Push for VgmPush {
    common!(VgmPush);
    fn rate(&self) -> u32 {
        VgmPush::rate(self)
    }
    fn bitrate(&self) -> u32 {
        VgmPush::bitrate(self)
    }
    fn samples(&self) -> u64 {
        VgmPush::samples(self)
    }
    fn audio_start(&self) -> Option<usize> {
        VgmPush::audio_start(self)
    }
}

/// A piece the `mod_*` functions play, the whole file loaded: a tracker module, AY music
/// (PT3, PT2, PT1, STC, STP, ST3, SQT, ASC), TFC (TurboFM), E-Tracker (SAA1099), MIDI (on
/// a SoundFont's parts, see `midi_need`) or FLAC; each only in a build with its format.
trait Piece {
    fn read(&mut self, dst: &mut [f32]) -> usize;
    fn duration(&self) -> f64;
    fn seek(&mut self, seconds: f64) -> f64;
    fn ended(&self) -> bool;
    /// Tracker modules and AY music: the rows and ticks played, the patterns.
    fn take_events(&mut self, _out: &mut Vec<u32>) {}
    fn patterns(&self) -> Option<&[u8]> {
        None
    }
    /// The rate it renders at: the one asked for, FLAC, TFC and E-Tracker their own.
    fn rate(&self, asked: u32) -> u32 {
        asked
    }
    /// AY music: the chip and the stereo (see `ay_chip`, `ay_stereo`).
    fn set_chip(&mut self, _chip: u32) {}
    fn set_stereo(&mut self, _stereo: u32) {}
    #[cfg(feature = "midi")]
    fn midi(&mut self) -> Option<&mut midi_api::Midi> {
        None
    }
}

/// The methods every piece has under the same names.
#[allow(unused_macros)] // a build with none of them
macro_rules! piece {
    ($t:ty) => {
        fn read(&mut self, dst: &mut [f32]) -> usize {
            <$t>::read(self, dst)
        }
        fn duration(&self) -> f64 {
            <$t>::duration(self)
        }
        fn seek(&mut self, seconds: f64) -> f64 {
            <$t>::seek(self, seconds)
        }
        fn ended(&self) -> bool {
            <$t>::ended(self)
        }
    };
}

#[cfg(feature = "modules")]
impl Piece for TrackerStream {
    piece!(TrackerStream);
    fn take_events(&mut self, out: &mut Vec<u32>) {
        TrackerStream::take_events(self, out);
    }
    fn patterns(&self) -> Option<&[u8]> {
        TrackerStream::patterns(self)
    }
}

#[cfg(feature = "ay")]
impl Piece for AyStream {
    piece!(AyStream);
    fn take_events(&mut self, out: &mut Vec<u32>) {
        AyStream::take_events(self, out);
    }
    fn patterns(&self) -> Option<&[u8]> {
        Some(AyStream::patterns(self))
    }
    fn set_chip(&mut self, chip: u32) {
        AyStream::set_chip(self, Chip::from_index(chip));
    }
    fn set_stereo(&mut self, stereo: u32) {
        AyStream::set_stereo(self, Stereo::from_index(stereo));
    }
}

#[cfg(feature = "flac")]
impl Piece for FlacStream {
    piece!(FlacStream);
    fn rate(&self, _asked: u32) -> u32 {
        self.sample_rate()
    }
}

/// TurboFM music, at the chips' own rate.
#[cfg(feature = "tfc")]
impl Piece for TfcStream {
    piece!(TfcStream);
    fn rate(&self, _asked: u32) -> u32 {
        self.sample_rate()
    }
}

/// E-Tracker music (SAA1099), at the chip's own rate.
#[cfg(feature = "saa")]
impl Piece for EtrackerStream {
    piece!(EtrackerStream);
    fn rate(&self, _asked: u32) -> u32 {
        self.sample_rate()
    }
}

struct State {
    #[cfg(feature = "mp3")]
    streams: Vec<Option<crate::mp3::Mp3Stream>>,
    flacs: Vec<Option<Box<dyn Push + Send>>>,
    trackers: Vec<Option<Box<dyn Piece + Send>>>,
    // the machine AY music is loaded for (see `ay_machine`), its chip and stereo
    ay_machine: u32,
    ay_chip: u32,
    ay_stereo: u32,
    // the format of the next AY piece, by its name (see `ay_format`)
    ay_format: u32,
    // the SoundFont the next MIDI piece plays on, and the parts of each one in so far
    midi_font: u32,
    #[cfg(feature = "midi")]
    fonts: Vec<midi_api::Font>,
    input: Vec<u8>,
    output: Vec<f32>,
    // sample-rate converters of the streams not at the output's rate (see `rs_new`)
    resamplers: Vec<Option<Resampler>>,
    // tracker views: a module's patterns, its events (see `mod_patterns`, `mod_events`)
    bytes: Vec<u8>,
    words: Vec<u32>,
}

static STATE: Mutex<State> = Mutex::new(State {
    #[cfg(feature = "mp3")]
    streams: Vec::new(),
    flacs: Vec::new(),
    trackers: Vec::new(),
    ay_machine: 1, // the Spectrum 128, `Machine::default()`
    ay_chip: 0,
    ay_stereo: 0,
    ay_format: 0,
    midi_font: 0,
    #[cfg(feature = "midi")]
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

/// MP3 (`mp3_*`), only in a build with it.
#[cfg(feature = "mp3")]
mod mp3_api {
    use super::{State, with};
    use crate::mp3::Mp3Stream;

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
}

/// Address of a buffer for `len` input bytes: write them there, then call `mp3_push`.
#[unsafe(no_mangle)]
pub extern "C" fn input_buffer(len: u32) -> *mut u8 {
    with(|st| {
        st.input.resize(len as usize, 0);
        st.input.as_mut_ptr()
    })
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

// --- whole pieces: tracker modules, AY music, chips, MIDI ---------------------------

fn tracker<R>(h: u32, default: R, f: impl FnOnce(&mut dyn Piece) -> R) -> R {
    with(|st| match st.trackers.get_mut(h as usize) {
        Some(Some(t)) => f(t.as_mut()),
        _ => default,
    })
}

/// Loads a module from the first `len` bytes of the input buffer, to play at `rate`:
/// FLAC, TFC or E-Tracker (at its own rate: see `mod_rate`), a tracker module (MOD, XM,
/// S3M, IT) or AY music (PT3, also TurboSound; PT2, PT1, STC, STP, ST3, SQT (TurboSound
/// too) and ASC when `ay_format` says so; as on the machine of `ay_machine`); returns its
/// handle, or u32::MAX if it is none of them (or one this build is without).
#[unsafe(no_mangle)]
pub extern "C" fn mod_new(len: u32, rate: u32) -> u32 {
    with(|st| {
        let bytes = &st.input[..(len as usize).min(st.input.len())];
        // FLAC, TFC and MIDI say what they are; then AY music: xmrs takes almost anything
        // for a MOD
        #[allow(unused_mut)] // a build with none of them
        let mut piece: Option<Box<dyn Piece + Send>> = None;
        #[cfg(feature = "flac")]
        if bytes.starts_with(b"fLaC") {
            piece = FlacStream::new(bytes.to_vec()).map(|f| Box::new(f) as _);
        }
        #[cfg(feature = "tfc")]
        if piece.is_none() {
            piece = TfcStream::new(bytes).map(|t| Box::new(t) as _);
        }
        // E-Tracker: by the compiler's note, or by the file's name (`ay_format`)
        #[cfg(feature = "saa")]
        if piece.is_none() && (etracker::signed(bytes) || st.ay_format == ETRACKER_FORMAT) {
            piece = EtrackerStream::new(bytes).map(|t| Box::new(t) as _);
        }
        #[cfg(feature = "midi")]
        if piece.is_none() {
            piece = midi_api::Midi::new(bytes, rate, st.midi_font).map(|m| Box::new(m) as _);
        }
        #[cfg(feature = "ay")]
        if piece.is_none() {
            let machine = Machine::from_index(st.ay_machine);
            let format = Format::from_index(st.ay_format);
            piece = AyStream::with_format(bytes, rate, machine, format).map(|mut a| {
                a.set_chip(Chip::from_index(st.ay_chip));
                a.set_stereo(Stereo::from_index(st.ay_stereo));
                Box::new(a) as _
            });
        }
        #[cfg(feature = "modules")]
        if piece.is_none() {
            piece = TrackerStream::new(bytes, rate).map(|t| Box::new(t) as _);
        }
        let _ = (bytes, rate);
        let Some(t) = piece else {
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

/// The SoundFont MIDI pieces loaded from now on play on: its number (the page's list).
#[unsafe(no_mangle)]
pub extern "C" fn midi_font(n: u32) {
    with(|st| st.midi_font = n.min(255));
}

/// MIDI (`midi_need`, `midi_give`), only in a build with it.
#[cfg(feature = "midi")]
mod midi_api {
    use super::{Piece, State, with};
    use crate::midi::MidiStream;
    use crate::sf2::{self, Layout, Pdta};
    use std::collections::{BTreeSet, HashMap};
    use std::sync::Arc;

    /// A MIDI piece and the SoundFont it plays on (`midi_font`).
    pub(super) struct Midi {
        pub(super) stream: MidiStream,
        pub(super) font: u32,
    }

    impl Midi {
        pub(super) fn new(bytes: &[u8], rate: u32, font: u32) -> Option<Self> {
            MidiStream::new(bytes, rate).map(|stream| Self { stream, font })
        }
    }

    impl Piece for Midi {
        fn read(&mut self, dst: &mut [f32]) -> usize {
            self.stream.read(dst)
        }
        fn duration(&self) -> f64 {
            self.stream.duration()
        }
        fn seek(&mut self, seconds: f64) -> f64 {
            self.stream.seek(seconds)
        }
        fn ended(&self) -> bool {
            self.stream.ended()
        }
        fn midi(&mut self) -> Option<&mut Midi> {
            Some(self)
        }
    }

    /// A SoundFont's parts in so far: its head (until its layout is known), its preset
    /// tables, the samples (their spans) downloaded; kept for the next MIDI pieces.
    #[derive(Default)]
    pub(super) struct Font {
        head: Vec<u8>,
        layout: Option<Layout>,
        pdta: Option<Pdta>,
        samples: HashMap<usize, Vec<i16>>,
        /// The last SoundFont made, and of which samples.
        built: Option<(BTreeSet<usize>, Arc<rustysynth::SoundFont>)>,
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
            let Some(Some(p)) = trackers.get_mut(h as usize) else {
                return 0;
            };
            let Some(Midi { stream: m, font: n }) = p.midi() else {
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
                (None, _) => match sf2::layout(&font.head) {
                    Err(0) => return 0, // not a SoundFont: it stays silent
                    Err(len) => vec![(0, (len as u64).max(64 << 10))],
                    Ok(_) => unreachable!("the layout is kept once known"),
                },
                (Some(l), None) => vec![l.pdta],
                (Some(l), Some(p)) => {
                    let need = p.needed(m.song().notes());
                    let missing = need.iter().filter(|s| !font.samples.contains_key(s));
                    let ranges = sf2::ranges(l, missing.map(|&s| p.span(s)));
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
            let Some(Some(p)) = trackers.get_mut(h as usize) else {
                return;
            };
            let Some(Midi { stream: m, font: n }) = p.midi() else {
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
                    if let Ok(l) = sf2::layout(&font.head) {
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
            p.set_chip(c);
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
            p.set_stereo(s);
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

fn flac<R>(h: u32, default: R, f: impl FnOnce(&mut dyn Push) -> R) -> R {
    with(|st| match st.flacs.get_mut(h as usize) {
        Some(Some(s)) => f(s.as_mut()),
        _ => default,
    })
}

/// A new FLAC stream: its bytes come with `flac_push`, from the file's start (or, after a
/// seek, its head and then the bytes from a seek point or anywhere).
#[cfg(feature = "flac")]
#[unsafe(no_mangle)]
pub extern "C" fn flac_new() -> u32 {
    new_push(Box::new(FlacPush::new()))
}

/// A new WAV stream, played with the `flac_*` functions: its bytes come with `flac_push`,
/// from the file's start, or (after a seek) its head and then the bytes from frame
/// `first` on.
#[cfg(feature = "wav")]
#[unsafe(no_mangle)]
pub extern "C" fn wav_new(first: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a frame number
    new_push(Box::new(WavPush::starting_at(first.max(0.0) as u64)))
}

/// A DSD stream (DSF or DSDIFF), played with the `flac_*` functions: its bytes come
/// with `flac_push`, from the file's start, or (after a seek) its head and then the bytes
/// from the seek unit that holds frame `first` (see `dsd_granule`); the first `skip`
/// frames decoded are dropped (at least `dsd_warmup`: the filters' reach).
#[cfg(feature = "dsd")]
#[unsafe(no_mangle)]
pub extern "C" fn dsd_new(first: f64, skip: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // frame numbers
    new_push(Box::new(DsdPush::starting_at(
        first.max(0.0) as u64,
        skip.max(0.0) as u64,
    )))
}

/// An Ogg Vorbis or Opus stream, played with the `flac_*` functions: its bytes come with
/// `flac_push`, from the file's start, or (after a seek) its head (up to
/// `flac_audio_start`) and then bytes from anywhere before frame `target`: the stream
/// finds a page, learns where it is from its granule position and drops the frames up to
/// the target (`flac_first_sample` says where it landed).
#[cfg(any(feature = "ogg", feature = "opus"))]
#[unsafe(no_mangle)]
pub extern "C" fn ogg_new(target: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a frame number
    new_push(Box::new(OggPush::starting_at(target.max(0.0) as u64)))
}

/// An AAC stream (ADTS or MP4), played with the `flac_*` functions, from frame `target`.
/// ADTS: its bytes from the file's start, or (a seek) from about the time, the first
/// frame dropped (it lacks its overlap). MP4: from the file's start; the stream says
/// where it needs bytes from (`aac_want`: its `moov` after the samples, the sample
/// before the target) and the page sends them after `aac_jump`.
#[cfg(feature = "aac")]
#[unsafe(no_mangle)]
pub extern "C" fn aac_new(target: f64) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a frame number
    new_push(Box::new(AacPush::starting_at(target.max(0.0) as u64)))
}

/// The file offset an AAC stream needs bytes from next, other than those that follow;
/// -1 if none (other streams: -1).
#[cfg(feature = "aac")]
#[unsafe(no_mangle)]
pub extern "C" fn aac_want(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // a file offset
    flac(h, -1.0, |s| s.want().map_or(-1.0, |o| o as f64))
}

/// The bytes pushed to an AAC stream from now on start at file offset `offset`.
#[cfg(feature = "aac")]
#[unsafe(no_mangle)]
pub extern "C" fn aac_jump(h: u32, offset: f64) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a file offset
    flac(h, (), |s| s.jump(offset.max(0.0) as u64));
}

/// The tools of HE-AAC an AAC stream uses, once it plays: 1 SBR (the rate is twice the
/// core's), 2 parametric stereo (a mono core played as stereo); 0 for AAC-LC and the
/// other streams.
#[cfg(feature = "aac")]
#[unsafe(no_mangle)]
pub extern "C" fn aac_tools(h: u32) -> u32 {
    flac(h, 0, |s| s.tools())
}

/// A DSD stream's frames in a seek unit (0 until its head is read, or no seeking; other
/// streams: 0); `wav_block` gives its bytes.
#[cfg(feature = "dsd")]
#[unsafe(no_mangle)]
pub extern "C" fn dsd_granule(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // frames
    flac(h, 0.0, |s| s.granule() as f64)
}

/// The frames a seek of a DSD stream drops at least (0 until its head is read).
#[cfg(feature = "dsd")]
#[unsafe(no_mangle)]
pub extern "C" fn dsd_warmup(h: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)] // frames
    flac(h, 0.0, |s| s.warmup() as f64)
}

/// A VGM stream (OPL chips) the `flac_*` functions play, at the chip's rate; from
/// `seconds` (a seek: the bytes still come from the file's start, the commands before
/// the time run without sound; `flac_first_sample` says where it landed).
#[cfg(feature = "vgm")]
#[unsafe(no_mangle)]
pub extern "C" fn vgm_new(seconds: f64) -> u32 {
    new_push(Box::new(VgmPush::new(seconds)))
}

/// A WAV stream's bytes per frame, a DSD stream's per seek unit (0 until its head is
/// read; FLAC, VGM: 0).
#[unsafe(no_mangle)]
pub extern "C" fn wav_block(h: u32) -> u32 {
    flac(h, 0, |s| s.block())
}

#[allow(dead_code)] // a build with none of them
fn new_push(s: Box<dyn Push + Send>) -> u32 {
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
    flac(h, (), |s| s.finish());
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
    flac(h, (), |s| s.skip(samples.max(0.0) as u64));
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
