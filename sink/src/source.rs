//! A local file fed to a [`Stream`] in pieces as it is read, the way the page feeds the
//! network one (`play`).

use crate::stream::{Kind, Start, Stream};
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// Bytes read from the file at once.
const PIECE: usize = 256 << 10;

pub struct Source {
    stream: Stream,
    file: File,
    eof: bool,
    /// Reads after the file's end that gave nothing.
    idle: u32,
    piece: Vec<u8>,
    /// The kind of file (mp3, flac, wav, dsd, ogg, aac).
    pub format: &'static str,
}

impl Source {
    pub fn open(path: &str) -> Result<Self> {
        let Some(format) = Stream::kind_of(path) else {
            bail!("{path}: формат не поддерживается");
        };
        let file = File::open(path).with_context(|| format!("{path}: не открывается"))?;
        Ok(Self {
            stream: Stream::new(format, Start::default())?,
            file,
            eof: false,
            idle: 0,
            piece: vec![0; PIECE],
            format,
        })
    }

    pub fn is_dsd(&self) -> bool {
        self.format == "dsd"
    }

    pub fn kind(&self) -> Option<Kind> {
        self.stream.kind()
    }

    /// The next piece of the file to the decoder (from where it asks, for MP4); false at
    /// the file's end.
    fn feed(&mut self) -> Result<bool> {
        // MP4 asks for bytes elsewhere (its `moov` after the samples, then the samples)
        if let Some(at) = self.stream.want() {
            self.file.seek(SeekFrom::Start(at))?;
            self.stream.jump(at);
            self.eof = false;
        }
        if self.eof {
            return Ok(false);
        }
        let n = self.file.read(&mut self.piece)?;
        if n == 0 {
            self.eof = true;
            self.stream.finish();
            return Ok(false);
        }
        self.stream.push(&self.piece[..n]);
        Ok(true)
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

    /// PCM: up to `dst.len()` samples (stereo, interleaved); 0 at the end.
    pub fn read_pcm(&mut self, dst: &mut [f32]) -> Result<usize> {
        loop {
            let n = self.stream.read_pcm(dst);
            if n > 0 || self.stream.ended() || self.after_end()? {
                return Ok(n);
            }
        }
    }

    /// DSD: up to `dst.len()` bytes (left and right in turn, the first bit the highest).
    pub fn read_dsd(&mut self, dst: &mut [u8]) -> Result<usize> {
        loop {
            let n = self.stream.read_dsd(dst);
            if n > 0 || self.stream.ended() || self.after_end()? {
                return Ok(n);
            }
        }
    }
}
