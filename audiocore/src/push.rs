//! A stream fed as it downloads, besides MP3 — FLAC, WAV, DSD, Ogg (Vorbis, Opus), AAC or
//! VGM — behind one trait: what the player's worklet (through `wasm`'s `flac_*` functions)
//! and a native output (quasar-sink) both ask of it.

#[cfg(feature = "aac")]
use crate::aac::AacPush;
#[cfg(feature = "dsd")]
use crate::dsd::DsdPush;
#[cfg(feature = "flac")]
use crate::flac::FlacPush;
#[cfg(any(feature = "ogg", feature = "opus"))]
use crate::ogg::OggPush;
#[cfg(feature = "vgm")]
use crate::vgm::VgmPush;
#[cfg(feature = "wav")]
use crate::wav::WavPush;

/// A stream fed as it downloads, besides MP3: FLAC, WAV, DSD, Ogg (Vorbis, Opus), AAC or VGM.
/// The `flac_*` functions serve them all (`flac_new`, `wav_new`, `dsd_new`, `ogg_new`,
/// `aac_new` or `vgm_new` makes one; each only in a build with its format).
pub trait Push {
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
    /// The bits of the source's integer samples (FLAC, PCM WAV); 0: not integer, or not
    /// known yet (lossy, floating point). A native output picks its format by it.
    fn bits(&self) -> u32 {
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
    fn bits(&self) -> u32 {
        self.info().map_or(0, |i| i.bits)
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
    fn bits(&self) -> u32 {
        self.info().filter(|i| !i.float).map_or(0, |i| i.bits)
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
