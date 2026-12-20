//! A file decoded by the engine as its bytes come, the way the player's worklet does it
//! (the same streams, opened with the same numbers after a seek). PCM comes as the engine
//! gives it — stereo float32, exact for integer samples of up to 24 bits — and DSD as it is
//! (`DsdPush::raw`).

use anyhow::{Result, bail};
use audiocore::{
    aac::AacPush, dsd::DsdPush, flac::FlacPush, mp3::Mp3Stream, ogg::OggPush, push::Push,
    wav::WavPush,
};
use serde::Serialize;

/// What a stream gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// PCM at `rate`; `bits`: the source's integer samples (16, 24, 32), 0 for a lossy or
    /// floating-point source (the device's widest format serves it best).
    Pcm { rate: u32, bits: u32 },
    /// DSD at `rate` bits a second a channel; `decimation`: DSD bits in a frame of the
    /// stream's PCM rate (the unit of its frame numbers, as in the worklet).
    Dsd { rate: u32, decimation: u32 },
}

/// The numbers a stream opens with (the worklet's `open` message): after a seek, where
/// the bytes start and what to drop.
#[derive(Clone, Copy, Debug, Default)]
pub struct Start {
    /// WAV, DSD: the frame the bytes after the head start at.
    pub first: u64,
    /// FLAC: samples to drop from the seek point; DSD: frames to drop from `first`.
    pub skip: u64,
    /// Ogg, AAC: the frame to start at.
    pub target: u64,
    /// AAC (ADTS): the file offset of the bytes.
    pub at: u64,
    /// MP3: frames to drop at the end (the original's padding, after a seek).
    pub trim: u64,
}

enum Dec {
    Mp3(Box<Mp3Stream>),
    Push(Box<dyn Push + Send>),
    Dsd(Box<DsdPush>),
}

/// What a stream tells its player once it gives sound (the worklet's `format`, the same
/// numbers: -1 unknown).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Facts {
    /// Frames a second (DSD: of the PCM rate its frame numbers count in).
    pub rate: u32,
    /// Frames in the whole file.
    pub total: i64,
    /// kbit/s.
    pub bitrate: u32,
    /// The file offset the audio starts at (the head's length).
    pub start: i64,
    /// MP3: the end padding.
    pub padding: u64,
    /// FLAC: the seek points, [sample, offset from the first frame].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seek: Vec<[u64; 2]>,
    /// WAV: bytes a frame; DSD: a seek unit.
    pub block: u32,
    /// DSD: frames in a seek unit, frames a seek drops at least.
    pub granule: u64,
    pub warm: u64,
}

pub struct Stream {
    dec: Dec,
    /// FLAC: samples dropped after a seek (where it landed is the seek point and these).
    skip: u64,
    /// All its bytes are in.
    pub all: bool,
}

impl Stream {
    /// A stream of the worklet's `kind` (mp3, flac, wav, dsd, ogg, aac).
    pub fn new(kind: &str, s: Start) -> Result<Self> {
        let mut skip = 0;
        let dec = match kind {
            "mp3" => {
                let mut m = Mp3Stream::new();
                if s.trim > 0 {
                    m.trim_end(s.trim);
                }
                Dec::Mp3(Box::new(m))
            }
            "flac" => {
                let mut f = FlacPush::new();
                if s.skip > 0 {
                    f.skip(s.skip);
                    skip = s.skip;
                }
                Dec::Push(Box::new(f))
            }
            "wav" => Dec::Push(Box::new(WavPush::starting_at(s.first))),
            "ogg" => Dec::Push(Box::new(OggPush::starting_at(s.target))),
            "aac" => {
                let mut a = AacPush::starting_at(s.target);
                if s.at > 0 {
                    a.jump(s.at);
                }
                Dec::Push(Box::new(a))
            }
            "dsd" => Dec::Dsd(Box::new(DsdPush::raw_starting_at(s.first, s.skip))),
            _ => bail!("формат «{kind}» не поддерживается"),
        };
        Ok(Self {
            dec,
            skip,
            all: false,
        })
    }

    /// The kind of a file by its name's extension.
    pub fn kind_of(name: &str) -> Option<&'static str> {
        let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        Some(match ext.as_str() {
            "mp3" => "mp3",
            "flac" => "flac",
            "wav" => "wav",
            "ogg" | "oga" | "opus" => "ogg",
            "aac" | "m4a" | "m4b" | "mp4" | "loas" | "latm" => "aac",
            "dsf" | "dff" => "dsd",
            _ => return None,
        })
    }

    pub fn push(&mut self, bytes: &[u8]) {
        match &mut self.dec {
            Dec::Mp3(d) => d.push(bytes),
            Dec::Push(d) => d.push(bytes),
            Dec::Dsd(d) => d.push(bytes),
        }
    }

    pub fn finish(&mut self) {
        self.all = true;
        match &mut self.dec {
            Dec::Mp3(d) => d.finish(),
            Dec::Push(d) => d.finish(),
            Dec::Dsd(d) => d.finish(),
        }
    }

    /// AAC in MP4: the file offset it needs bytes from, other than those that follow.
    pub fn want(&self) -> Option<u64> {
        match &self.dec {
            Dec::Push(d) => d.want(),
            _ => None,
        }
    }

    /// The bytes pushed from now on start at file offset `at` (the answer to `want`).
    pub fn jump(&mut self, at: u64) {
        if let Dec::Push(d) = &mut self.dec {
            d.jump(at);
            self.all = false;
        }
    }

    /// DSD (read as it is), not PCM.
    pub fn is_dsd(&self) -> bool {
        matches!(self.dec, Dec::Dsd(_))
    }

    /// AAC: the HE-AAC tools seen so far (1 SBR, 2 parametric stereo).
    pub fn tools(&self) -> u32 {
        match &self.dec {
            Dec::Push(d) => d.tools(),
            _ => 0,
        }
    }

    /// What it gives, once the decoder knows.
    pub fn kind(&self) -> Option<Kind> {
        let pcm = |rate: u32, bits: u32| (rate > 0).then_some(Kind::Pcm { rate, bits });
        match &self.dec {
            Dec::Mp3(d) => d.format().and_then(|(_, r)| pcm(r, 0)),
            Dec::Push(d) => pcm(d.rate(), d.bits()),
            Dec::Dsd(d) => d.info().map(|i| Kind::Dsd {
                rate: i.dsd_rate,
                decimation: i.decimation(),
            }),
        }
    }

    /// The numbers for the player (`None` before the decoder knows the rate).
    pub fn facts(&self) -> Option<Facts> {
        match &self.dec {
            Dec::Mp3(d) => Some(Facts {
                rate: d.format()?.1,
                total: d.total_frames().map_or(-1, |t| t as i64),
                bitrate: d.bitrate(),
                start: d.audio_start().map_or(-1, |a| a as i64),
                padding: d.end_padding(),
                ..Facts::default()
            }),
            Dec::Push(d) => Self::pushed(&**d),
            Dec::Dsd(d) => Self::pushed(&**d),
        }
    }

    fn pushed(d: &dyn Push) -> Option<Facts> {
        let rate = d.rate();
        (rate > 0).then(|| Facts {
            rate,
            total: match d.samples() {
                0 => -1,
                n => n as i64,
            },
            bitrate: d.bitrate(),
            start: d.audio_start().map_or(-1, |a| a as i64),
            seek: d.seek_points().iter().map(|&(s, o)| [s, o]).collect(),
            block: d.block(),
            granule: d.granule(),
            warm: d.warmup(),
            ..Facts::default()
        })
    }

    /// Where a stream opened after a seek landed, in frames (`seeked`); `None` until known.
    pub fn landed(&self) -> Option<u64> {
        match &self.dec {
            Dec::Mp3(_) => None,
            Dec::Push(d) => d.first_sample().map(|f| f + self.skip),
            Dec::Dsd(d) => d.first_sample(),
        }
    }

    /// Bytes pushed and not decoded yet.
    pub fn pending(&self) -> usize {
        match &self.dec {
            Dec::Mp3(d) => d.pending_bytes(),
            Dec::Push(d) => d.pending_bytes(),
            Dec::Dsd(d) => d.pending_bytes(),
        }
    }

    /// kbit/s once known (0 before).
    pub fn bitrate(&self) -> u32 {
        match &self.dec {
            Dec::Mp3(d) => d.bitrate(),
            Dec::Push(d) => d.bitrate(),
            Dec::Dsd(d) => Push::bitrate(&**d),
        }
    }

    /// PCM: up to `dst.len()` samples (stereo, interleaved); fewer: waiting for bytes, or
    /// the end (`ended`).
    pub fn read_pcm(&mut self, dst: &mut [f32]) -> usize {
        match &mut self.dec {
            Dec::Mp3(d) => 2 * d.read_stereo(dst),
            Dec::Push(d) => d.read(dst),
            Dec::Dsd(_) => 0,
        }
    }

    /// DSD: up to `dst.len()` bytes (left and right in turn, the first bit the highest).
    pub fn read_dsd(&mut self, dst: &mut [u8]) -> usize {
        match &mut self.dec {
            Dec::Dsd(d) => d.read_raw(dst),
            _ => 0,
        }
    }

    pub fn ended(&self) -> bool {
        match &self.dec {
            Dec::Mp3(d) => d.ended(),
            Dec::Push(d) => d.ended(),
            Dec::Dsd(d) => d.ended(),
        }
    }
}
