//! The MP4 container (ISO base media file format, `.m4a`) as far as an audio track
//! needs it: the boxes at the top of the file, and of the `moov` box the first AAC
//! track's configuration (`esds`), its sample table (sizes, chunks, times) and its edit
//! list (the encoder's delay and the length: gapless play).

/// A box's header at the start of `b`: its type, the header's length and the box's
/// whole length (`None` for "to the end of the file"); `None` if `b` is too short.
pub fn header(b: &[u8]) -> Option<([u8; 4], usize, Option<u64>)> {
    let size = u32::from_be_bytes(b.get(0..4)?.try_into().ok()?);
    let kind: [u8; 4] = b.get(4..8)?.try_into().ok()?;
    match size {
        0 => Some((kind, 8, None)),
        1 => {
            let large = u64::from_be_bytes(b.get(8..16)?.try_into().ok()?);
            (large >= 16).then_some((kind, 16, Some(large)))
        }
        n if n >= 8 => Some((kind, 8, Some(u64::from(n)))),
        _ => None,
    }
}

/// The boxes in `b`, each as (type, body); stops at the first that does not fit.
fn boxes(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let (kind, head, len) = header(b.get(at..)?)?;
        let len = len.map_or(b.len() - at, |l| usize::try_from(l).unwrap_or(usize::MAX));
        let body = b.get(at + head..at.checked_add(len)?)?;
        at += len;
        Some((kind, body))
    })
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).find(|(k, _)| k == kind).map(|(_, body)| body)
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Big-endian numbers of `width` bytes (4 or 8), one after another.
fn words<T: From<u32> + TryFrom<u64>>(b: &[u8], width: usize) -> Vec<T> {
    b.chunks_exact(width)
        .filter_map(|c| {
            let v = c.iter().fold(0u64, |v, &x| v << 8 | u64::from(x));
            T::try_from(v).ok()
        })
        .collect()
}

/// The most samples a track may have (ten hours at 96 kHz is 3.4 million).
const MAX_SAMPLES: usize = 1 << 23;

/// An AAC track: what playing it needs.
#[derive(Debug, Default)]
pub struct Track {
    /// The AudioSpecificConfig.
    pub config: Vec<u8>,
    /// The media's time scale (units a second) and the movie's.
    pub timescale: u32,
    pub movie_timescale: u32,
    /// Each sample's size; each chunk's file offset; the runs of samples a chunk
    /// (first chunk, from 0, and samples in each chunk from it on).
    pub sizes: Vec<u32>,
    pub chunks: Vec<u64>,
    pub runs: Vec<(u32, u32)>,
    /// The runs of sample durations (count, duration), in the media's time scale.
    pub times: Vec<(u32, u32)>,
    /// The edit: where the media starts (its time) and how long it plays (the movie's
    /// time scale), if the file says.
    pub edit: Option<(u64, u64)>,
}

impl Track {
    /// The sample's file offset and size.
    pub fn sample(&self, n: usize) -> Option<(u64, u32)> {
        let size = *self.sizes.get(n)?;
        let mut first = 0usize;
        for (i, &(chunk, per)) in self.runs.iter().enumerate() {
            let end = self
                .runs
                .get(i + 1)
                .map_or(self.chunks.len(), |r| r.0 as usize);
            let chunks = end.checked_sub(chunk as usize)?;
            let in_run = chunks.checked_mul(per as usize)?;
            if n < first + in_run {
                let k = (n - first) / per as usize;
                let from = first + k * per as usize;
                let at = self.chunks.get(chunk as usize + k)?;
                let before: u64 = self.sizes.get(from..n)?.iter().map(|&s| u64::from(s)).sum();
                return Some((at + before, size));
            }
            first += in_run;
        }
        None
    }

    /// The sample that holds media time `t` (and that sample's start time).
    pub fn sample_at(&self, t: u64) -> (usize, u64) {
        let (mut n, mut at) = (0usize, 0u64);
        for &(count, d) in &self.times {
            let span = u64::from(count) * u64::from(d);
            if t < at + span && d > 0 {
                let k = (t - at) / u64::from(d);
                return (n + k as usize, at + k * u64::from(d));
            }
            n += count as usize;
            at += span;
        }
        (n, at)
    }

    /// The media's whole duration (its time scale).
    pub fn duration(&self) -> u64 {
        self.times
            .iter()
            .map(|&(c, d)| u64::from(c) * u64::from(d))
            .sum()
    }
}

/// The first AAC track of a `moov` box's body.
pub fn track(moov: &[u8]) -> Option<Track> {
    let movie_timescale = child(moov, b"mvhd").and_then(|m| {
        let v = *m.first()?;
        u32_at(m, if v == 1 { 20 } else { 12 })
    })?;
    for (kind, trak) in boxes(moov) {
        if &kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else {
            continue;
        };
        if child(mdia, b"hdlr").and_then(|h| h.get(8..12)) != Some(b"soun") {
            continue;
        }
        let Some(t) = audio(trak, mdia, movie_timescale) else {
            continue;
        };
        return Some(t);
    }
    None
}

fn audio(trak: &[u8], mdia: &[u8], movie_timescale: u32) -> Option<Track> {
    let mdhd = child(mdia, b"mdhd")?;
    let timescale = u32_at(mdhd, if *mdhd.first()? == 1 { 20 } else { 12 })?;
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    let stsd = child(stbl, b"stsd")?;
    // the first sample entry: `mp4a`, its `esds` after the 28 bytes of an audio entry
    let (kind, entry) = boxes(stsd.get(8..)?).next()?;
    if &kind != b"mp4a" {
        return None;
    }
    let version = u16::from_be_bytes(entry.get(8..10)?.try_into().ok()?);
    let skip = match version {
        0 => 28,
        1 => 44,
        2 => 64,
        _ => return None,
    };
    let esds = child(entry.get(skip..)?, b"esds")?;
    let config = decoder_specific(esds.get(4..)?)?;
    let mut t = Track {
        config,
        timescale,
        movie_timescale,
        ..Track::default()
    };
    // sample sizes
    let stsz = child(stbl, b"stsz")?;
    let fixed = u32_at(stsz, 4)?;
    let count = u32_at(stsz, 8)? as usize;
    if count > MAX_SAMPLES {
        return None;
    }
    t.sizes = if fixed != 0 {
        vec![fixed; count]
    } else {
        words(stsz.get(12..12 + 4 * count)?, 4)
    };
    // chunk offsets
    let (table, width) = match child(stbl, b"stco") {
        Some(stco) => (stco, 4),
        None => (child(stbl, b"co64")?, 8),
    };
    let n = (u32_at(table, 4)? as usize).min(MAX_SAMPLES);
    t.chunks = words(table.get(8..8 + width * n)?, width);
    // samples to chunks
    let stsc = child(stbl, b"stsc")?;
    let n = (u32_at(stsc, 4)? as usize).min(MAX_SAMPLES);
    for i in 0..n {
        let first = u32_at(stsc, 8 + 12 * i)?;
        let per = u32_at(stsc, 12 + 12 * i)?;
        if first == 0 || per == 0 || t.runs.last().is_some_and(|r| r.0 >= first - 1) {
            return None;
        }
        t.runs.push((first - 1, per));
    }
    // times
    let stts = child(stbl, b"stts")?;
    let n = (u32_at(stts, 4)? as usize).min(MAX_SAMPLES);
    for i in 0..n {
        t.times
            .push((u32_at(stts, 8 + 8 * i)?, u32_at(stts, 12 + 8 * i)?));
    }
    // the edit list: the first edit that is not empty
    if let Some(elst) = child(trak, b"edts").and_then(|e| child(e, b"elst")) {
        let v = *elst.first()?;
        let n = u32_at(elst, 4)? as usize;
        for i in 0..n.min(16) {
            let (duration, time) = if v == 1 {
                (u64_at(elst, 8 + 20 * i)?, u64_at(elst, 16 + 20 * i)? as i64)
            } else {
                (
                    u64::from(u32_at(elst, 8 + 12 * i)?),
                    i64::from(u32_at(elst, 12 + 12 * i)? as i32),
                )
            };
            if time >= 0 {
                t.edit = Some((time as u64, duration));
                break;
            }
        }
    }
    Some(t)
}

/// A descriptor's tag and length (the length in up to four bytes of 7 bits).
fn descriptor(b: &[u8]) -> Option<(u8, usize, usize)> {
    let tag = *b.first()?;
    let mut len = 0usize;
    for i in 1..5 {
        let v = *b.get(i)?;
        len = len << 7 | usize::from(v & 0x7F);
        if v & 0x80 == 0 {
            return Some((tag, i + 1, len));
        }
    }
    None
}

/// The DecoderSpecificInfo (the AudioSpecificConfig) of an ES descriptor.
fn decoder_specific(b: &[u8]) -> Option<Vec<u8>> {
    let (tag, head, _) = descriptor(b)?;
    if tag != 3 {
        return None;
    }
    let es = b.get(head..)?;
    let flags = *es.get(2)?;
    let mut at = 3;
    if flags & 0x80 != 0 {
        at += 2;
    }
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*es.get(at)?);
    }
    if flags & 0x20 != 0 {
        at += 2;
    }
    let (tag, head, _) = descriptor(es.get(at..)?)?;
    // the DecoderConfigDescriptor: MPEG-4 audio (0x40) only
    if tag != 4 || *es.get(at + head)? != 0x40 {
        return None;
    }
    let dc = es.get(at + head + 13..)?;
    let (tag, head, len) = descriptor(dc)?;
    (tag == 5).then(|| dc.get(head..head + len).map(<[u8]>::to_vec))?
}
