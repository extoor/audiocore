//! A file decoded by the engine, as the player's worklet does it: bytes pushed in pieces
//! as they are read, sound read out. PCM comes as the engine gives it (stereo float32:
//! exact for integer samples of up to 24 bits), DSD as it is (`DsdPush::raw`).

use anyhow::{Context, Result, bail};
use audiocore::{
    aac::AacPush, dsd::DsdPush, flac::FlacPush, mp3::Mp3Stream, ogg::OggPush, wav::WavPush,
};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// Bytes read from the file at once.
const PIECE: usize = 256 << 10;

/// What the stream gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// PCM at `rate`; `bits`: the source's integer samples (16, 24, 32), or 24 for a
    /// lossy or floating-point source (what is decoded has no more).
    Pcm {
        rate: u32,
        bits: u32,
        lossless: bool,
    },
    /// DSD at `rate` bits a second a channel.
    Dsd { rate: u32 },
}

enum Dec {
    Flac(FlacPush),
    Wav(WavPush),
    Mp3(Box<Mp3Stream>),
    Ogg(OggPush),
    Aac(AacPush),
    Dsd(DsdPush),
}

pub struct Source {
    dec: Dec,
    file: File,
    eof: bool,
    /// Reads after the file's end that gave nothing.
    idle: u32,
    piece: Vec<u8>,
    pub format: &'static str,
}

impl Source {
    pub fn open(path: &str) -> Result<Self> {
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let (dec, format) = match ext.as_str() {
            "flac" => (Dec::Flac(FlacPush::new()), "FLAC"),
            "wav" => (Dec::Wav(WavPush::new()), "WAV"),
            "mp3" => (Dec::Mp3(Box::new(Mp3Stream::new())), "MP3"),
            "ogg" | "oga" | "opus" => (Dec::Ogg(OggPush::new()), "Ogg"),
            "aac" | "m4a" | "m4b" | "mp4" => (Dec::Aac(AacPush::new()), "AAC"),
            "dsf" | "dff" => (Dec::Dsd(DsdPush::raw()), "DSD"),
            _ => bail!("{path}: формат не поддерживается (расширение «{ext}»)"),
        };
        let file = File::open(path).with_context(|| format!("{path}: не открывается"))?;
        Ok(Self {
            dec,
            file,
            eof: false,
            idle: 0,
            piece: vec![0; PIECE],
            format,
        })
    }

    /// The next piece of the file to the decoder (from where it asks, for MP4); false at
    /// the file's end (the decoder told).
    fn feed(&mut self) -> Result<bool> {
        // MP4 asks for bytes elsewhere (its `moov` after the samples, then the samples)
        if let Dec::Aac(a) = &mut self.dec
            && let Some(at) = a.want()
        {
            self.file.seek(SeekFrom::Start(at))?;
            a.jump(at);
            self.eof = false;
        }
        if self.eof {
            return Ok(false);
        }
        let n = self.file.read(&mut self.piece)?;
        let bytes = &self.piece[..n];
        if n == 0 {
            self.eof = true;
            match &mut self.dec {
                Dec::Flac(d) => d.finish(),
                Dec::Wav(d) => d.finish(),
                Dec::Mp3(d) => d.finish(),
                Dec::Ogg(d) => d.finish(),
                Dec::Aac(d) => d.finish(),
                Dec::Dsd(d) => d.finish(),
            }
            return Ok(false);
        }
        match &mut self.dec {
            Dec::Flac(d) => d.push(bytes),
            Dec::Wav(d) => d.push(bytes),
            Dec::Mp3(d) => d.push(bytes),
            Dec::Ogg(d) => d.push(bytes),
            Dec::Aac(d) => d.push(bytes),
            Dec::Dsd(d) => d.push(bytes),
        }
        Ok(true)
    }

    /// What it gives, once the decoder knows (`None` before the first sound is read).
    pub fn kind(&self) -> Option<Kind> {
        let pcm = |rate: u32, bits: u32, lossless: bool| {
            (rate > 0).then_some(Kind::Pcm {
                rate,
                bits,
                lossless,
            })
        };
        match &self.dec {
            Dec::Flac(d) => d.info().and_then(|i| pcm(i.rate, i.bits, true)),
            Dec::Wav(d) => d.info().and_then(|i| {
                if i.float {
                    pcm(i.rate, 24, false)
                } else {
                    pcm(i.rate, i.bits, true)
                }
            }),
            Dec::Mp3(d) => d.format().and_then(|(_, r)| pcm(r, 24, false)),
            Dec::Ogg(d) => d.info().and_then(|i| pcm(i.rate, 24, false)),
            Dec::Aac(d) => pcm(d.rate(), 24, false),
            Dec::Dsd(d) => d.info().map(|i| Kind::Dsd { rate: i.dsd_rate }),
        }
    }

    /// PCM: up to `dst.len()` samples (stereo, interleaved); 0 at the end.
    pub fn read_pcm(&mut self, dst: &mut [f32]) -> Result<usize> {
        loop {
            let n = match &mut self.dec {
                Dec::Flac(d) => d.read(dst),
                Dec::Wav(d) => d.read(dst),
                Dec::Mp3(d) => 2 * d.read_stereo(dst),
                Dec::Ogg(d) => d.read(dst),
                Dec::Aac(d) => d.read(dst),
                Dec::Dsd(_) => bail!("DSD читается как есть"),
            };
            if n > 0 || self.ended() || self.after_end()? {
                return Ok(n);
            }
        }
    }

    /// Feeds the next piece; true when there is nothing left to wait for (the file's end
    /// told and read past twice: a decoder that does not say it ended is not waited on).
    fn after_end(&mut self) -> Result<bool> {
        if self.feed()? {
            return Ok(false);
        }
        self.idle += 1;
        Ok(self.idle > 2)
    }

    /// DSD: up to `dst.len()` bytes (left and right in turn, the first bit the highest).
    pub fn read_dsd(&mut self, dst: &mut [u8]) -> Result<usize> {
        loop {
            let Dec::Dsd(d) = &mut self.dec else {
                bail!("не DSD")
            };
            let n = d.read_raw(dst);
            if n > 0 || d.ended() || self.after_end()? {
                return Ok(n);
            }
        }
    }

    pub fn ended(&self) -> bool {
        match &self.dec {
            Dec::Flac(d) => d.ended(),
            Dec::Wav(d) => d.ended(),
            Dec::Mp3(d) => d.ended(),
            Dec::Ogg(d) => d.ended(),
            Dec::Aac(d) => d.ended(),
            Dec::Dsd(d) => d.ended(),
        }
    }
}
