//! FLAC (`.flac`): the whole file in memory, decoded a frame at a time as it plays, by
//! claxon (Apache-2.0; only its frame decoder: the metadata is read here, the input is a
//! plain cursor over the bytes). Output at the file's own rate (the worklet resamples
//! to the context's), stereo: mono doubled, more channels than two give their first two.
//! Seeking: a bisection over the frames' positions in the file, by the sample number
//! each frame header carries, then the samples before the target dropped.

use std::io::Cursor;

use claxon::frame::FrameReader;

/// The stream's format, from STREAMINFO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub rate: u32,
    pub channels: u32,
    pub bits: u32,
    /// Samples per channel in the whole stream (0: unknown).
    pub samples: u64,
    /// The block size when every block (but the last) has it, else 0.
    pub block: u32,
}

/// A FLAC file playing.
pub struct FlacStream {
    bytes: Vec<u8>,
    info: Info,
    /// Where the first frame starts (after the metadata), where the next one does.
    first: usize,
    pos: usize,
    /// Decoded, interleaved stereo, not taken yet (from `taken`).
    pcm: Vec<f32>,
    taken: usize,
    /// claxon's buffer, kept between frames.
    block: Vec<i32>,
    ended: bool,
}

/// STREAMINFO and where the frames start; `None` if the bytes are not FLAC.
pub fn parse(bytes: &[u8]) -> Option<(Info, usize)> {
    if !bytes.starts_with(b"fLaC") {
        return None;
    }
    let mut at = 4;
    let mut info = None;
    loop {
        let head = bytes.get(at..at + 4)?;
        let (last, kind) = (head[0] & 0x80 != 0, head[0] & 0x7F);
        let len = usize::from(head[1]) << 16 | usize::from(head[2]) << 8 | usize::from(head[3]);
        let body = bytes.get(at + 4..at + 4 + len)?;
        if kind == 0 && len >= 18 {
            let b = |i: usize| u64::from(body[i]);
            let rate = (b(10) << 12 | b(11) << 4 | b(12) >> 4) as u32;
            let channels = ((b(12) >> 1) & 7) as u32 + 1;
            let bits = ((b(12) & 1) << 4 | b(13) >> 4) as u32 + 1;
            let samples = (b(13) & 15) << 32 | b(14) << 24 | b(15) << 16 | b(16) << 8 | b(17);
            let (min, max) = ((b(0) << 8 | b(1)) as u32, (b(2) << 8 | b(3)) as u32);
            info = Some(Info {
                rate,
                channels,
                bits,
                samples,
                block: if min == max { max } else { 0 },
            });
        }
        at += 4 + len;
        if last {
            break;
        }
    }
    let info = info?;
    (info.rate > 0 && (4..=32).contains(&info.bits)).then_some((info, at))
}

impl FlacStream {
    /// A FLAC file's bytes; `None` if they are not FLAC.
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        let (info, first) = parse(&bytes)?;
        Some(Self {
            bytes,
            info,
            first,
            pos: first,
            pcm: Vec::new(),
            taken: 0,
            block: Vec::new(),
            ended: false,
        })
    }

    pub fn info(&self) -> Info {
        self.info
    }

    /// The rate it plays at: the file's.
    pub fn sample_rate(&self) -> u32 {
        self.info.rate
    }

    /// Length, seconds (0 if STREAMINFO doesn't say).
    pub fn duration(&self) -> f64 {
        #[allow(clippy::cast_precision_loss)] // hours at most
        let s = self.info.samples as f64 / f64::from(self.info.rate);
        s
    }

    pub fn ended(&self) -> bool {
        self.ended && self.taken >= self.pcm.len()
    }

    /// The frame at `at`: its first sample's number and where the next frame starts;
    /// its samples into `self.pcm` when `keep`. `None` if no frame starts there.
    fn frame(&mut self, at: usize, keep: bool) -> Option<(u64, usize)> {
        let mut cursor = Cursor::new(self.bytes.get(at..)?);
        let block = std::mem::take(&mut self.block);
        let decoded = FrameReader::new(&mut cursor).read_next_or_eof(block);
        let block = match decoded {
            Ok(Some(b)) => b,
            _ => return None,
        };
        let next = at + usize::try_from(cursor.position()).ok()?;
        // A fixed-blocksize frame is numbered: its first sample is that number times the
        // stream's block size. claxon multiplies by the frame's own, wrong for the last,
        // shorter frame; the number is its time over its length.
        let mut time = block.time();
        if self.info.block > 0 && self.bytes.get(at + 1) == Some(&0xF8) && block.duration() > 0 {
            time = time / u64::from(block.duration()) * u64::from(self.info.block);
        }
        if keep {
            #[allow(clippy::cast_precision_loss)] // the scale of a sample of `bits`
            let scale = 1.0 / (1u64 << (self.info.bits - 1)) as f32;
            let two = block.channels() > 1;
            let (l, r) = (block.channel(0), block.channel(u32::from(two)));
            self.pcm.clear();
            self.taken = 0;
            for (&a, &b) in l.iter().zip(r) {
                #[allow(clippy::cast_precision_loss)] // up to 32 bits into a float
                self.pcm
                    .extend_from_slice(&[a as f32 * scale, b as f32 * scale]);
            }
        }
        self.block = block.into_buffer();
        Some((time, next))
    }

    /// The next frame start at or after `at`: a sync code (0xFFF8 or 0xFFF9) that a frame
    /// decodes from. Its first sample and its offset.
    fn frame_at_or_after(&mut self, mut at: usize) -> Option<(u64, usize)> {
        while at + 1 < self.bytes.len() {
            if self.bytes[at] == 0xFF
                && self.bytes[at + 1] & 0xFE == 0xF8
                && let Some((time, _)) = self.frame(at, false)
            {
                return Some((time, at));
            }
            at += 1;
        }
        None
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst` (whole frames);
    /// returns how many. Fewer than asked: the stream has ended.
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut n = 0;
        while n + 2 <= dst.len() {
            if self.taken >= self.pcm.len() {
                if self.ended {
                    break;
                }
                match self.frame(self.pos, true) {
                    Some((_, next)) => self.pos = next,
                    // a damaged frame: on from the next one, if there is one
                    None => match self.frame_at_or_after(self.pos + 1) {
                        Some((_, at)) => {
                            self.pos = at;
                            continue;
                        }
                        None => {
                            self.ended = true;
                            break;
                        }
                    },
                }
                if self.pos >= self.bytes.len() {
                    self.ended = true;
                }
            }
            let k = (dst.len() - n).min(self.pcm.len() - self.taken) & !1;
            dst[n..n + k].copy_from_slice(&self.pcm[self.taken..self.taken + k]);
            n += k;
            self.taken += k;
        }
        n
    }

    /// Jumps to `seconds` (to the sample); returns where it landed, seconds.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
        // to the sample, past a rounding error (n / rate * rate may come out a hair under n)
        let target = (seconds.max(0.0) * f64::from(self.info.rate) + 1e-6) as u64;
        let target = if self.info.samples > 0 {
            target.min(self.info.samples.saturating_sub(1))
        } else {
            target
        };
        // the last frame starting at or before the target, by bisection over offsets
        let (mut lo, mut hi) = (self.first, self.bytes.len());
        let mut best = (0, self.first);
        for _ in 0..64 {
            if hi <= lo + 1 {
                break;
            }
            let mid = lo + (hi - lo) / 2;
            match self.frame_at_or_after(mid) {
                Some((time, at)) if time <= target => {
                    best = (time, at);
                    lo = at + 1;
                }
                _ => hi = mid,
            }
        }
        self.ended = false;
        self.pos = best.1;
        self.pcm.clear();
        self.taken = 0;
        // from that frame on, the samples before the target dropped
        let mut time = best.0;
        while let Some((t, next)) = self.frame(self.pos, true) {
            self.pos = next;
            time = t;
            let len = (self.pcm.len() / 2) as u64;
            if t + len > target {
                #[allow(clippy::cast_possible_truncation)] // within one frame
                {
                    self.taken = 2 * (target.saturating_sub(t)) as usize;
                }
                time = target.max(t);
                break;
            }
        }
        if self.pos >= self.bytes.len() && self.taken >= self.pcm.len() {
            self.ended = true;
        }
        #[allow(clippy::cast_precision_loss)] // samples
        let s = time as f64 / f64::from(self.info.rate);
        s
    }
}

/// What a FLAC head (`fLaC` and the metadata blocks) gives: the stream's format, where
/// the first frame starts, and the seek points (sample, offset from the first frame).
pub struct Head {
    pub info: Info,
    pub first: usize,
    pub seek: Vec<(u64, u64)>,
}

/// The head read from the start of some bytes.
pub enum HeadRead {
    /// Not all there yet.
    More,
    NotFlac,
    Done(Head),
}

/// Reads the head from the start of `bytes`.
pub fn head(bytes: &[u8]) -> HeadRead {
    if bytes.len() < 4 {
        return if b"fLaC".starts_with(bytes) {
            HeadRead::More
        } else {
            HeadRead::NotFlac
        };
    }
    if !bytes.starts_with(b"fLaC") {
        return HeadRead::NotFlac;
    }
    let mut at = 4;
    let mut seek = Vec::new();
    loop {
        let Some(h) = bytes.get(at..at + 4) else {
            return HeadRead::More;
        };
        let (last, kind) = (h[0] & 0x80 != 0, h[0] & 0x7F);
        let len = usize::from(h[1]) << 16 | usize::from(h[2]) << 8 | usize::from(h[3]);
        let Some(body) = bytes.get(at + 4..at + 4 + len) else {
            return HeadRead::More;
        };
        if kind == 3 {
            // 18 bytes a point: sample, offset (from the first frame), samples; a
            // placeholder's sample is all ones
            for p in body.as_chunks::<18>().0 {
                let be = |r: &[u8]| r.iter().fold(0u64, |v, &b| v << 8 | u64::from(b));
                let (sample, offset) = (be(&p[..8]), be(&p[8..16]));
                if sample != u64::MAX {
                    seek.push((sample, offset));
                }
            }
        }
        at += 4 + len;
        if last {
            break;
        }
    }
    match parse(&bytes[..at]) {
        Some((info, first)) => HeadRead::Done(Head { info, first, seek }),
        None => HeadRead::NotFlac,
    }
}

/// One frame decoded from the start of `bytes`.
enum Frame {
    /// Its first sample (as the stream counts it), its length in bytes, the block.
    Ok(u64, usize, claxon::Block),
    /// Not all there yet.
    More,
    /// Not a frame (or a damaged one).
    Bad,
}

fn decode(bytes: &[u8], info: &Info, buffer: Vec<i32>) -> (Frame, Option<Vec<i32>>) {
    let mut cursor = Cursor::new(bytes);
    match FrameReader::new(&mut cursor).read_next_or_eof(buffer) {
        Ok(Some(block)) => {
            let Ok(len) = usize::try_from(cursor.position()) else {
                return (Frame::Bad, None);
            };
            // claxon's time of a fixed-blocksize frame is wrong for the last, shorter
            // one: the frame number times the stream's block size (see `frame`)
            let mut time = block.time();
            if info.block > 0 && bytes.get(1) == Some(&0xF8) && block.duration() > 0 {
                time = time / u64::from(block.duration()) * u64::from(info.block);
            }
            (Frame::Ok(time, len, block), None)
        }
        Ok(None) => (Frame::More, None),
        Err(claxon::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            (Frame::More, None)
        }
        Err(_) => (Frame::Bad, None),
    }
}

/// A FLAC file as it downloads (the player's MP3 way): bytes pushed as they come, frames
/// decoded once they are all in. From the file's start, or (after a seek) its head and
/// then the bytes from a frame (a seek point) or anywhere (the next frame is found); the
/// samples before the target dropped (`skip`). FLAC has no encoder delay or padding: the
/// next file follows on the very next sample.
#[derive(Default)]
pub struct FlacPush {
    /// Compressed bytes, decoded up to `pos`.
    buf: Vec<u8>,
    pos: usize,
    finished: bool,
    head: Option<Head>,
    /// Decoded, interleaved stereo, not taken yet (from `taken`).
    pcm: Vec<f32>,
    taken: usize,
    block: Vec<i32>,
    /// Samples still to drop; the first decoded frame's first sample.
    skip: u64,
    first: Option<u64>,
    /// Bytes of the frames decoded and their samples (the average bitrate).
    bytes: u64,
    samples: u64,
    ended: bool,
}

impl FlacPush {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The whole file (or the rest after a seek) is in.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// Drops the first `samples` decoded (the way from a seek point to the target).
    pub fn skip(&mut self, samples: u64) {
        self.skip = samples;
    }

    pub fn info(&self) -> Option<Info> {
        self.head.as_ref().map(|h| h.info)
    }

    /// Where the first frame starts in the file (the head's length).
    pub fn audio_start(&self) -> Option<usize> {
        self.head.as_ref().map(|h| h.first)
    }

    pub fn seek_points(&self) -> &[(u64, u64)] {
        self.head.as_ref().map_or(&[], |h| h.seek.as_slice())
    }

    /// The first sample of the first frame decoded (after a seek: where it landed).
    pub fn first_sample(&self) -> Option<u64> {
        self.first
    }

    /// The average bitrate of what was decoded, kbit/s (0 before a frame).
    pub fn bitrate(&self) -> u32 {
        let Some(info) = self.info() else { return 0 };
        if self.samples == 0 {
            return 0;
        }
        let bps = self.bytes * 8 * u64::from(info.rate) / self.samples;
        u32::try_from(bps / 1000).unwrap_or(u32::MAX)
    }

    /// Compressed bytes not decoded yet.
    pub fn pending_bytes(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn ended(&self) -> bool {
        self.ended && self.taken >= self.pcm.len()
    }

    /// Decodes the next frame into `pcm`; false when it has to wait for more bytes or
    /// the stream has ended.
    fn next_frame(&mut self) -> bool {
        let Some(info) = self.info() else {
            match head(&self.buf) {
                HeadRead::NotFlac => self.ended = true,
                HeadRead::More => self.ended = self.finished,
                HeadRead::Done(h) => {
                    self.pos = h.first;
                    self.head = Some(h);
                    return self.next_frame();
                }
            }
            return false;
        };
        let mut at = self.pos;
        loop {
            if at + 2 > self.buf.len() {
                self.ended = self.finished;
                return false;
            }
            // a frame starts with a sync code: 0xFFF8 (fixed blocksize) or 0xFFF9
            let sync = self.buf[at] == 0xFF && self.buf[at + 1] & 0xFE == 0xF8;
            let (frame, _) = if sync {
                decode(&self.buf[at..], &info, std::mem::take(&mut self.block))
            } else {
                (Frame::Bad, None)
            };
            match frame {
                Frame::Ok(time, len, block) => {
                    self.pos = at + len;
                    self.bytes += len as u64;
                    let frames = block.duration();
                    self.samples += u64::from(frames);
                    self.first.get_or_insert(time);
                    #[allow(clippy::cast_precision_loss)] // the scale of a sample of `bits`
                    let scale = 1.0 / (1u64 << (info.bits - 1)) as f32;
                    let two = block.channels() > 1;
                    let (l, r) = (block.channel(0), block.channel(u32::from(two)));
                    self.pcm.clear();
                    for (&a, &b) in l.iter().zip(r) {
                        #[allow(clippy::cast_precision_loss)] // up to 32 bits into a float
                        self.pcm
                            .extend_from_slice(&[a as f32 * scale, b as f32 * scale]);
                    }
                    // the samples before a seek's target
                    let drop = self.skip.min(u64::from(frames));
                    self.skip -= drop;
                    #[allow(clippy::cast_possible_truncation)] // within one frame
                    {
                        self.taken = 2 * drop as usize;
                    }
                    self.block = block.into_buffer();
                    // let go of what is decoded, now and then
                    if self.pos > (1 << 20).max(self.buf.len() / 2) {
                        self.buf.drain(..self.pos);
                        self.pos = 0;
                    }
                    return true;
                }
                // a frame not all in yet: wait for it (at its end, the stream's end)
                Frame::More if !self.finished => {
                    self.pos = at;
                    return false;
                }
                // not a frame (after a seek into the middle, or damage): on to the next
                Frame::More | Frame::Bad => at += 1,
            }
        }
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst`; returns how many.
    /// Fewer than asked: waiting for bytes, or the end (`ended`).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut n = 0;
        while n + 2 <= dst.len() {
            if self.taken >= self.pcm.len() && !self.next_frame() {
                break;
            }
            let k = (dst.len() - n).min(self.pcm.len() - self.taken) & !1;
            dst[n..n + k].copy_from_slice(&self.pcm[self.taken..self.taken + k]);
            n += k;
            self.taken += k;
        }
        n
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// CRC-8 (x^8 + x^2 + x + 1) of a frame header, as FLAC wants it.
    fn crc8(b: &[u8]) -> u8 {
        b.iter().fold(0u8, |mut c, &x| {
            c ^= x;
            for _ in 0..8 {
                c = if c & 0x80 != 0 { c << 1 ^ 0x07 } else { c << 1 };
            }
            c
        })
    }

    /// CRC-16 (x^16 + x^15 + x^2 + 1) of a frame.
    fn crc16(b: &[u8]) -> u16 {
        b.iter().fold(0u16, |mut c, &x| {
            c ^= u16::from(x) << 8;
            for _ in 0..8 {
                c = if c & 0x8000 != 0 {
                    c << 1 ^ 0x8005
                } else {
                    c << 1
                };
            }
            c
        })
    }

    /// A FLAC file with VERBATIM subframes: 16-bit stereo at `rate`, blocks of 1152
    /// samples (the last one shorter), the samples given per channel.
    pub(crate) fn encode(rate: u32, left: &[i16], right: &[i16]) -> Vec<u8> {
        const BLOCK: usize = 1152;
        let n = left.len();
        let mut out = b"fLaC".to_vec();
        // STREAMINFO, the last metadata block
        out.extend_from_slice(&[0x80, 0, 0, 34]);
        out.extend_from_slice(&(BLOCK as u16).to_be_bytes());
        out.extend_from_slice(&(BLOCK as u16).to_be_bytes());
        out.extend_from_slice(&[0; 6]);
        let samples = n as u64;
        let packed: u64 = u64::from(rate) << 44 | 1 << 41 | 15 << 36 | (samples & 0xF_FFFF_FFFF);
        out.extend_from_slice(&packed.to_be_bytes());
        out.extend_from_slice(&[0; 16]); // MD5 unset
        for (k, start) in (0..n).step_by(BLOCK).enumerate() {
            let len = BLOCK.min(n - start);
            let mut f = vec![0xFF, 0xF8];
            // block size: 0111 (16-bit length-1 at the end), rate: from STREAMINFO (0000)
            f.push(0x70);
            // independent stereo (0001), 16 bits (100), reserved 0
            f.push(0x18);
            // the frame number, UTF-8 coded (frames here stay under 2048 in tests)
            let num = k as u32;
            if num < 0x80 {
                f.push(num as u8);
            } else {
                f.push(0xC0 | (num >> 6) as u8);
                f.push(0x80 | (num & 0x3F) as u8);
            }
            f.extend_from_slice(&((len - 1) as u16).to_be_bytes());
            f.push(crc8(&f));
            for ch in [left, right] {
                f.push(0x02); // VERBATIM, no wasted bits
                for &s in &ch[start..start + len] {
                    f.extend_from_slice(&s.to_be_bytes());
                }
            }
            let crc = crc16(&f);
            f.extend_from_slice(&crc.to_be_bytes());
            out.extend_from_slice(&f);
        }
        out
    }

    fn signal(n: usize) -> (Vec<i16>, Vec<i16>) {
        let l = (0..n).map(|i| ((i * 37) % 20000) as i16 - 10000).collect();
        let r = (0..n).map(|i| ((i * 11) % 30000) as i16 - 15000).collect();
        (l, r)
    }

    #[test]
    fn decodes_bit_for_bit() {
        let (l, r) = signal(5000);
        let mut s = FlacStream::new(encode(44_100, &l, &r)).unwrap();
        assert_eq!(s.info().samples, 5000);
        assert_eq!(s.info().bits, 16);
        let mut out = vec![0f32; 2 * 6000];
        let got = s.read(&mut out);
        assert_eq!(got, 2 * 5000);
        assert!(s.ended());
        for i in 0..5000 {
            assert_eq!(out[2 * i], f32::from(l[i]) / 32768.0, "left {i}");
            assert_eq!(out[2 * i + 1], f32::from(r[i]) / 32768.0, "right {i}");
        }
    }

    #[test]
    fn seeks_to_the_sample() {
        let (l, r) = signal(44_100 * 3);
        let mut s = FlacStream::new(encode(44_100, &l, &r)).unwrap();
        for at in [0.0, 0.5, 1.234, 2.999, 1.0] {
            let landed = s.seek(at);
            let i = (at * 44_100.0) as usize;
            assert!(
                (landed - i as f64 / 44_100.0).abs() < 1e-9,
                "{at}: landed {landed}"
            );
            let mut out = [0f32; 2];
            assert_eq!(s.read(&mut out), 2);
            assert_eq!(out[0], f32::from(l[i]) / 32768.0, "{at}");
        }
        // past the end: the last sample, then the end
        s.seek(10.0);
        let mut out = vec![0f32; 64];
        assert_eq!(s.read(&mut out), 2);
        assert!(s.ended());
    }

    /// Pushed a few bytes at a time, the stream gives the same samples as the file.
    #[test]
    fn streams_as_it_downloads() {
        let (l, r) = signal(7000);
        let file = encode(44_100, &l, &r);
        for chunk in [1, 7, 100, 4096] {
            let mut s = FlacPush::new();
            let mut out = Vec::new();
            let mut buf = vec![0f32; 256];
            for part in file.chunks(chunk) {
                s.push(part);
                loop {
                    let n = s.read(&mut buf);
                    out.extend_from_slice(&buf[..n]);
                    if n < buf.len() {
                        break;
                    }
                }
            }
            s.finish();
            loop {
                let n = s.read(&mut buf);
                out.extend_from_slice(&buf[..n]);
                if n == 0 {
                    break;
                }
            }
            assert!(s.ended(), "chunk {chunk}");
            assert_eq!(out.len(), 2 * 7000, "chunk {chunk}");
            assert_eq!(out[2 * 6999], f32::from(l[6999]) / 32768.0, "chunk {chunk}");
            assert_eq!(s.info().unwrap().samples, 7000);
        }
    }

    /// After a seek: the head, then bytes from the middle of a frame; the next frame is
    /// found, its first sample known, the skip dropped.
    #[test]
    fn starts_anywhere_after_its_head() {
        let (l, r) = signal(10_000);
        let file = encode(44_100, &l, &r);
        let first = parse(&file).unwrap().1;
        let mut s = FlacPush::new();
        s.push(&file[..first]);
        s.push(&file[first + 5000..]);
        s.skip(10);
        s.finish();
        let mut out = vec![0f32; 2];
        assert_eq!(s.read(&mut out), 2);
        let at = s.first_sample().unwrap() as usize;
        assert!(at > 0 && at.is_multiple_of(1152), "landed on frame {at}");
        assert_eq!(out[0], f32::from(l[at + 10]) / 32768.0);
    }

    #[test]
    fn not_flac() {
        assert!(FlacStream::new(b"ID3 whatever".to_vec()).is_none());
        assert!(FlacStream::new(b"fLaC".to_vec()).is_none());
    }
}
