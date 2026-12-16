//! WAV (`.wav`, RIFF WAVE): uncompressed samples, decoded as the bytes download (the
//! player's MP3 and FLAC way). Integer PCM of 8 (unsigned), 16, 24 and 32 bits, IEEE
//! float of 32 and 64 bits, also in a WAVE_FORMAT_EXTENSIBLE head. Output at the file's
//! own rate (the worklet resamples to the context's), stereo: mono doubled, more
//! channels than two give their first two.
//!
//! Seeking needs no index: a sample's byte is the data's start plus its number times the
//! block size. After a seek the page sends the head (up to the data) and then the bytes
//! from that sample on, and says which sample they start at (`WavPush::starting_at`).

/// The stream's format, from the `fmt ` chunk, and the `data` chunk's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub rate: u32,
    pub channels: u32,
    /// Bits a sample holds (the container's: 24 for 20-bit samples in 3 bytes).
    pub bits: u32,
    pub float: bool,
    /// Bytes per frame, all channels.
    pub block: u32,
    /// Frames in the whole stream (0: unknown, the data runs to the file's end).
    pub samples: u64,
    /// Where the samples start in the file.
    pub start: usize,
}

/// The head as far as the bytes go.
enum Head {
    Done(Info),
    More,
    NotWav,
}

const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The `fmt ` chunk's body: the format, if this engine plays it.
fn format(body: &[u8]) -> Option<(u32, u32, u32, bool, u32)> {
    if body.len() < 16 {
        return None;
    }
    let mut tag = u16le(body, 0);
    let channels = u32::from(u16le(body, 2));
    let rate = u32le(body, 4);
    let block = u32::from(u16le(body, 12));
    let bits = u32::from(u16le(body, 14));
    // WAVE_FORMAT_EXTENSIBLE: the real format is the subformat GUID's first two bytes
    if tag == EXTENSIBLE {
        tag = if body.len() >= 26 { u16le(body, 24) } else { 0 };
    }
    let float = match (tag, bits) {
        (PCM, 8 | 16 | 24 | 32) => false,
        (FLOAT, 32 | 64) => true,
        _ => return None,
    };
    let ok = rate > 0 && channels > 0 && block == channels * bits / 8;
    ok.then_some((rate, channels, bits, float, block))
}

/// Reads the head: RIFF, WAVE, the chunks up to `data` (with `fmt ` among them).
fn head(bytes: &[u8]) -> Head {
    if bytes.len() < 12 {
        let n = bytes.len();
        return if b"RIFF"[..n.min(4)] == bytes[..n.min(4)] {
            Head::More
        } else {
            Head::NotWav
        };
    }
    if &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Head::NotWav;
    }
    let mut fmt = None;
    let mut at = 12;
    loop {
        let Some(chunk) = bytes.get(at..at + 8) else {
            return Head::More;
        };
        let len = u32le(chunk, 4) as usize;
        if &chunk[..4] == b"data" {
            let Some((rate, channels, bits, float, block)) = fmt else {
                return Head::NotWav;
            };
            // a length of 0 or 0xFFFFFFFF: written as it streamed, it runs to the end
            let samples = if len == 0 || len == u32::MAX as usize {
                0
            } else {
                (len / block as usize) as u64
            };
            return Head::Done(Info {
                rate,
                channels,
                bits,
                float,
                block,
                samples,
                start: at + 8,
            });
        }
        // a chunk body is padded to an even length
        let end = at + 8 + len + (len & 1);
        if &chunk[..4] == b"fmt " {
            let Some(body) = bytes.get(at + 8..at + 8 + len) else {
                return Head::More;
            };
            match format(body) {
                Some(f) => fmt = Some(f),
                None => return Head::NotWav,
            }
        }
        at = end;
    }
}

/// The head of a WAV file from its first bytes: `None` if they are not WAV (one this
/// engine plays) or don't reach the samples.
pub fn parse(bytes: &[u8]) -> Option<Info> {
    match head(bytes) {
        Head::Done(info) => Some(info),
        _ => None,
    }
}

/// A WAV file as it downloads: bytes pushed as they come, whole frames decoded at once.
/// From the file's start, or (after a seek) its head and then the bytes from a frame.
#[derive(Default)]
pub struct WavPush {
    buf: Vec<u8>,
    /// Where the samples not read yet start in `buf` (once the head is read).
    pos: usize,
    finished: bool,
    info: Option<Info>,
    /// The frame the samples after the head start at (0, or where a seek landed).
    first: u64,
    /// Frames read so far, from `first`.
    read: u64,
    ended: bool,
}

impl WavPush {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes after the head start at frame `first` (after a seek).
    pub fn starting_at(first: u64) -> Self {
        Self {
            first,
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The whole file (or the rest after a seek) is in.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    pub fn info(&self) -> Option<Info> {
        self.info
    }

    /// The first frame of what was pushed after the head: 0, or where a seek landed;
    /// `None` until the head is read.
    pub fn first_sample(&self) -> Option<u64> {
        self.info.map(|_| self.first)
    }

    /// The bitrate, kbit/s (0 until the head is read).
    pub fn bitrate(&self) -> u32 {
        self.info.map_or(0, |i| {
            u32::try_from(u64::from(i.rate) * u64::from(i.block) * 8 / 1000).unwrap_or(u32::MAX)
        })
    }

    /// Bytes pushed and not decoded yet.
    pub fn pending_bytes(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst`; returns how many.
    /// Fewer than asked: waiting for bytes, or the end (`ended`).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let info = match self.info {
            Some(i) => i,
            None => match head(&self.buf) {
                Head::Done(i) => {
                    self.info = Some(i);
                    self.pos = i.start;
                    i
                }
                Head::More => {
                    self.ended = self.finished;
                    return 0;
                }
                Head::NotWav => {
                    self.ended = true;
                    return 0;
                }
            },
        };
        let block = info.block as usize;
        let mut frames = (self.buf.len() - self.pos) / block;
        // the data's end: chunks after it (LIST, id3) are not samples
        if info.samples > 0 {
            let left = info.samples.saturating_sub(self.first + self.read);
            frames = frames.min(usize::try_from(left).unwrap_or(usize::MAX));
        }
        let frames = frames.min(dst.len() / 2);
        let bytes = info.bits as usize / 8;
        let second = if info.channels > 1 { bytes } else { 0 };
        for (i, out) in dst
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .take(frames)
            .enumerate()
        {
            let at = self.pos + i * block;
            out[0] = sample(&self.buf[at..at + bytes], info.float);
            out[1] = sample(&self.buf[at + second..at + second + bytes], info.float);
        }
        self.pos += frames * block;
        self.read += frames as u64;
        let at_end = info.samples > 0 && self.first + self.read >= info.samples;
        let short = (self.buf.len() - self.pos) < block;
        if at_end || (self.finished && short) {
            self.ended = true;
        }
        // let go of what is read, now and then
        if self.pos > (1 << 20).max(self.buf.len() / 2) {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        frames * 2
    }
}

/// One sample, -1..1, from its little-endian bytes.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // into f32
fn sample(b: &[u8], float: bool) -> f32 {
    match (b.len(), float) {
        (1, _) => (f32::from(b[0]) - 128.0) / 128.0,
        (2, _) => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
        (3, _) => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        (4, false) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        (4, true) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        (8, true) => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file: `fmt ` (tag, channels, rate, bits), a LIST chunk of odd length before
    /// the data (padded), the samples' bytes, then a chunk after the data.
    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let block = channels * bits / 8;
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        fmt.extend_from_slice(&block.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        if tag == EXTENSIBLE {
            fmt.extend_from_slice(&22u16.to_le_bytes());
            fmt.extend_from_slice(&bits.to_le_bytes());
            fmt.extend_from_slice(&3u32.to_le_bytes());
            fmt.extend_from_slice(&PCM.to_le_bytes());
            fmt.extend_from_slice(&[0; 14]);
        }
        let mut body = b"WAVE".to_vec();
        for (id, chunk) in [
            (b"fmt ", fmt.as_slice()),
            (b"LIST", b"INFOx"),
            (b"data", data),
            (b"id3 ", b"tail"),
        ] {
            body.extend_from_slice(id);
            body.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            body.extend_from_slice(chunk);
            if chunk.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Everything pushed in chunks of `chunk` bytes, read out.
    fn play(s: &mut WavPush, file: &[u8], chunk: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0f32; 254];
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
        out
    }

    fn signal(n: usize) -> Vec<i16> {
        (0..n).map(|i| ((i * 37) % 20000) as i16 - 10000).collect()
    }

    #[test]
    fn sixteen_bit_stereo_in_any_chunks() {
        let s16 = signal(2 * 3000);
        let data: Vec<u8> = s16.iter().flat_map(|s| s.to_le_bytes()).collect();
        let file = wav(PCM, 2, 44_100, 16, &data);
        for chunk in [1, 3, 100, 65_536] {
            let mut s = WavPush::new();
            let out = play(&mut s, &file, chunk);
            assert!(s.ended(), "chunk {chunk}");
            assert_eq!(
                out.len(),
                s16.len(),
                "chunk {chunk}: the tail chunk is no sample"
            );
            for (i, (&o, &x)) in out.iter().zip(&s16).enumerate() {
                assert_eq!(o, f32::from(x) / 32_768.0, "chunk {chunk}, sample {i}");
            }
        }
    }

    #[test]
    fn every_sample_format() {
        // 8-bit unsigned mono: doubled
        let mut s = WavPush::new();
        let out = play(&mut s, &wav(PCM, 1, 8_000, 8, &[0, 128, 255]), 7);
        assert_eq!(out, [-1.0, -1.0, 0.0, 0.0, 127.0 / 128.0, 127.0 / 128.0]);
        assert_eq!(s.info().unwrap().rate, 8_000);
        // 24-bit mono: the sign kept
        let mut s = WavPush::new();
        let out = play(
            &mut s,
            &wav(PCM, 1, 48_000, 24, &[0, 0, 0x80, 0xFF, 0xFF, 0x7F]),
            5,
        );
        assert_eq!(
            out,
            [
                -1.0,
                -1.0,
                8_388_607.0 / 8_388_608.0,
                8_388_607.0 / 8_388_608.0
            ]
        );
        // 32-bit float stereo
        let data: Vec<u8> = [0.5f32, -0.25]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let out = play(&mut WavPush::new(), &wav(FLOAT, 2, 44_100, 32, &data), 9);
        assert_eq!(out, [0.5, -0.25]);
        // 64-bit float mono
        let out = play(
            &mut WavPush::new(),
            &wav(FLOAT, 1, 44_100, 64, &0.75f64.to_le_bytes()),
            4,
        );
        assert_eq!(out, [0.75, 0.75]);
        // 32-bit integer in an extensible head; 4 channels give their first two
        let data: Vec<u8> = [i32::MIN, 0, 7, 9]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let out = play(
            &mut WavPush::new(),
            &wav(EXTENSIBLE, 4, 44_100, 32, &data),
            11,
        );
        assert_eq!(out, [-1.0, 0.0]);
    }

    /// A seek the player's way: the head, then the bytes from a frame, which it names.
    #[test]
    fn starts_at_a_frame_after_its_head() {
        let s16 = signal(2 * 5000);
        let data: Vec<u8> = s16.iter().flat_map(|s| s.to_le_bytes()).collect();
        let file = wav(PCM, 2, 44_100, 16, &data);
        let info = parse(&file).unwrap();
        assert_eq!((info.samples, info.block), (5000, 4));
        let at = 1234;
        let mut s = WavPush::starting_at(at);
        s.push(&file[..info.start]);
        let out = play(&mut s, &file[info.start + at as usize * 4..], 333);
        assert_eq!(s.first_sample(), Some(at));
        assert_eq!(out.len(), 2 * (5000 - 1234));
        assert_eq!(out[0], f32::from(s16[2 * 1234]) / 32_768.0);
        assert!(s.ended());
    }

    #[test]
    fn not_wav() {
        let mut s = WavPush::new();
        s.push(b"ID3 whatever, long enough");
        assert_eq!(s.read(&mut [0.0; 8]), 0);
        assert!(s.ended());
        // a format it doesn't play (A-law)
        assert!(parse(&wav(6, 1, 8_000, 8, &[1, 2])).is_none());
    }
}
