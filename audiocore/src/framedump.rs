//! Register dumps of whole frames: YM files (the ST-Sound project's `YM2!`, `YM3!`, `YM3b`,
//! `YM5!`, `YM6!`; usually inside an LHA archive), VTX files (the Vortex project's: a
//! header, then an `-lh5-` stream) and AYC files (the Amstrad CPC's: each register a
//! stream of its own, LZ-packed). Every frame sets all 14 registers; 0xFF in the shape's
//! register leaves the envelope as it is. The files name their chip's clock and the
//! frame rate (`Dump::clock`, `Dump::rate`). Played as the AY formats are (`ay::Tune`),
//! one chip, no patterns. YM5/YM6's effects (digidrums, SID voices, the sync buzzer) are
//! not played: their registers as they are.

/// The kind of a dump file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ym,
    Vtx,
    Ayc,
}

/// A dump being played.
pub struct Dump {
    frames: Vec<[u8; 14]>,
    /// The chip's clock (Hz) and frames a second.
    pub clock: f64,
    pub rate: f64,
    pub title: String,
    pub author: String,
    /// The frame to come.
    at: usize,
    pub regs: [u8; 14],
    struck: [bool; 3],
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A NUL-terminated string at `*at` (Latin-1, up to 254 bytes), `*at` past it.
fn cstring(b: &[u8], at: &mut usize) -> Option<String> {
    let s = b.get(*at..)?;
    let end = s.iter().position(|&c| c == 0)?;
    *at += end + 1;
    Some(
        s[..end.min(254)]
            .iter()
            .map(|&c| char::from(c))
            .collect::<String>()
            .trim()
            .to_owned(),
    )
}

/// What a file holds: the frames, the clock and the rate, the title and the author.
type Parsed = (Vec<[u8; 14]>, f64, f64, String, String);

/// Frames stored register by register (all of register 0's, then 1's …: `rows` frames of
/// `columns` registers) or frame by frame.
fn frames(data: &[u8], rows: usize, columns: usize, interleaved: bool) -> Vec<[u8; 14]> {
    (0..rows)
        .map(|row| {
            let mut f = [0u8; 14];
            for (col, v) in f.iter_mut().enumerate().take(columns) {
                let at = if interleaved {
                    row + col * rows
                } else {
                    row * columns + col
                };
                *v = data.get(at).copied().unwrap_or(0);
            }
            f
        })
        .collect()
}

/// The frames, the clock and the rate, the title and author of a YM file (unpacked).
fn ym(b: &[u8]) -> Option<Parsed> {
    match b.get(..4)? {
        // Atari ST: a YM2149 at 2 MHz, 50 Hz; register by register; 3b: the loop after
        id @ (b"YM2!" | b"YM3!" | b"YM3b") => {
            let end = b.len() - if id == b"YM3b" { 4 } else { 0 };
            let rows = end.checked_sub(4)? / 14;
            (rows > 0).then(|| {
                (
                    frames(&b[4..end], rows, 14, true),
                    2_000_000.0,
                    50.0,
                    String::new(),
                    String::new(),
                )
            })
        }
        b"YM5!" | b"YM6!" => {
            if b.get(4..12)? != b"LeOnArD!" {
                return None;
            }
            let rows = usize::try_from(be32(b, 12)?).ok()?;
            let interleaved = be32(b, 16)? & 1 != 0;
            let drums = u16::from_be_bytes(b.get(20..22)?.try_into().ok()?);
            let clock = f64::from(be32(b, 22)?);
            let rate = f64::from(u16::from_be_bytes(b.get(26..28)?.try_into().ok()?));
            let extra = usize::from(u16::from_be_bytes(b.get(32..34)?.try_into().ok()?));
            let mut at = 34 + extra;
            // the digidrums' samples: skipped
            for _ in 0..drums {
                at += 4 + usize::try_from(be32(b, at)?).ok()?;
            }
            let title = cstring(b, &mut at)?;
            let author = cstring(b, &mut at)?;
            let _comment = cstring(b, &mut at)?;
            let data = b.get(at..)?;
            let ok = rows > 0
                && (100_000.0..=10_000_000.0).contains(&clock)
                && (25.0..=100.0).contains(&rate)
                && rows.checked_mul(16)? <= data.len();
            ok.then(|| {
                (
                    frames(data, rows, 16, interleaved),
                    clock,
                    rate,
                    title,
                    author,
                )
            })
        }
        _ => None,
    }
}

/// A VTX file: its chip ("ay"/"ym"; in capitals the old header, without the year and
/// three of the strings), stereo, loop, clock, rate, size; strings; the `-lh5-` stream of
/// the registers, register by register.
fn vtx(b: &[u8]) -> Option<Parsed> {
    let new = match b.get(..2)? {
        b"ay" | b"ym" => true,
        b"AY" | b"YM" => false,
        _ => return None,
    };
    if *b.get(2)? & 7 > 6 {
        return None;
    }
    let clock = f64::from(le32(b, 5)?);
    let rate = f64::from(*b.get(9)?);
    let mut at = if new { 12 } else { 10 };
    let size = usize::try_from(le32(b, at)?).ok()?;
    at += 4;
    if !(100_000.0..=10_000_000.0).contains(&clock)
        || !(25.0..=100.0).contains(&rate)
        || size % 14 != 0
        || !(14 * 25..=14 * 100 * 30 * 60).contains(&size)
    {
        return None;
    }
    let title = cstring(b, &mut at)?;
    let author = cstring(b, &mut at)?;
    if new {
        for _ in 0..3 {
            cstring(b, &mut at)?;
        }
    }
    let data = crate::lh5::decode(b.get(at..)?, size)?;
    Some((
        frames(&data, size / 14, 14, true),
        clock,
        rate,
        title,
        author,
    ))
}

/// An AYC file: the frames, then for each register its buffer (1 or 4: 256 or 1024
/// bytes) and where its stream starts; each stream a byte a frame, LZ-packed: flags from
/// the top bit, 0 a byte as it is, 1 a run copied from the buffer (its length negated,
/// 0 for 256; where it starts in the buffer: a byte, two with the big buffer).
fn ayc(b: &[u8]) -> Option<Parsed> {
    let rows = usize::from(u16::from_le_bytes(b.get(0..2)?.try_into().ok()?));
    if rows == 0 || b.len() <= 50 {
        return None;
    }
    let mut out = vec![[0u8; 14]; rows];
    let mut min = 50;
    #[allow(clippy::needless_range_loop)] // the register is the column of every frame
    for reg in 0..14 {
        let d = 2 + 3 * reg;
        let size_hi = *b.get(d)?;
        if size_hi != 1 && size_hi != 4 {
            return None;
        }
        let start =
            usize::from(u16::from_le_bytes(b.get(d + 1..d + 3)?.try_into().ok()?)) + 3 * reg + 4;
        if start < min {
            return None;
        }
        min = start;
        let size = usize::from(size_hi) << 8;
        let mut buf = vec![0u8; size];
        let (mut cursor, mut at, mut flag, mut row) = (0usize, start, 0x40u32, 0usize);
        let mut next = || -> Option<u8> {
            let v = *b.get(at)?;
            at += 1;
            Some(v)
        };
        while row < rows {
            flag <<= 1;
            if flag & 0xFF == 0 {
                flag = (u32::from(next()?) << 1) | 1;
            }
            if flag & 0x100 != 0 {
                flag &= 0xFF;
                let count = match next()?.wrapping_neg() {
                    0 => 256,
                    n => usize::from(n),
                };
                let mut from = usize::from(next()?);
                if size_hi == 4 {
                    from |= usize::from(next()?) << 8;
                }
                if count > rows - row || from >= size {
                    return None;
                }
                for _ in 0..count {
                    buf[cursor] = buf[from];
                    out[row][reg] = buf[cursor];
                    row += 1;
                    cursor = (cursor + 1) % size;
                    from = (from + 1) % size;
                }
            } else {
                buf[cursor] = next()?;
                out[row][reg] = buf[cursor];
                row += 1;
                cursor = (cursor + 1) % size;
            }
        }
    }
    // the Amstrad CPC: an AY at 1 MHz, 50 Hz
    Some((out, 1_000_000.0, 50.0, String::new(), String::new()))
}

/// Whether the bytes are a YM file (bare or inside an LHA archive).
pub fn is_ym(b: &[u8]) -> bool {
    b.get(2..7) == Some(b"-lh5-")
        || (b.starts_with(b"YM") && matches!(b.get(2..4), Some(&[b'2'..=b'6', b'!' | b'b'])))
}

impl Dump {
    /// `None` if the bytes are not a dump of that kind.
    pub fn parse(bytes: &[u8], kind: Kind) -> Option<Self> {
        let (frames, clock, rate, title, author) = match kind {
            Kind::Ym if bytes.get(2..7) == Some(b"-lh5-") => {
                ym(&crate::lh5::unpack_archive(bytes)?)?
            }
            Kind::Ym => ym(bytes)?,
            Kind::Vtx => vtx(bytes)?,
            Kind::Ayc => ayc(bytes)?,
        };
        let mut d = Self {
            frames,
            clock,
            rate,
            title,
            author,
            at: 0,
            regs: [0; 14],
            struck: [false; 3],
        };
        d.restart();
        Some(d)
    }

    pub fn restart(&mut self) {
        self.at = 0;
        self.regs = [0; 14];
        self.regs[13] = 0xFF;
        self.struck = [false; 3];
    }

    /// One frame: its registers (after the last, nothing more is written).
    pub fn tick(&mut self) {
        let before = self.regs;
        self.regs[13] = 0xFF;
        if let Some(f) = self.frames.get(self.at) {
            self.regs = *f;
            self.at += 1;
        }
        for c in 0..3 {
            let (old, new) = (before[8 + c] & 0x1F, self.regs[8 + c] & 0x1F);
            self.struck[c] = (old == 0 && new != 0) || (new & 0x10 != 0 && self.regs[13] != 0xFF);
        }
    }

    pub fn struck(&self, c: usize) -> bool {
        self.struck.get(c).copied().unwrap_or(false)
    }

    /// Frames in the dump.
    pub fn frames(&self) -> u64 {
        self.frames.len() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ym3_and_its_shape_register() {
        // 50 frames, register r of frame f = f + r, the shape 0xFF but in frame 7
        let mut b = b"YM3!".to_vec();
        for r in 0..14u8 {
            for f in 0..50u8 {
                b.push(if r == 13 && f != 7 { 0xFF } else { f + r });
            }
        }
        let mut d = Dump::parse(&b, Kind::Ym).unwrap();
        assert_eq!((d.frames(), d.clock, d.rate), (50, 2_000_000.0, 50.0));
        for f in 0..50u8 {
            d.tick();
            assert_eq!(d.regs[1], f + 1);
            assert_eq!(d.regs[13], if f == 7 { 20 } else { 0xFF });
        }
        assert!(is_ym(&b));
        assert!(Dump::parse(b"YM3!", Kind::Ym).is_none());
    }

    #[test]
    fn ayc_runs_and_literals() {
        // two frames; every register: a literal, then a run of 1 copying it (at buffer 0)
        let mut b = vec![2, 0];
        for reg in 0..14u16 {
            // its stream at 50 + 4 bytes a register; the offset counts from the
            // descriptor's place + 4
            b.push(1);
            b.extend_from_slice(&(50 + 4 * reg - 3 * reg - 4).to_le_bytes());
        }
        b.extend_from_slice(&[0xFF; 6]);
        for reg in 0..14u8 {
            // the first item needs no flag byte (a literal); then a flag byte, 1: a run
            // of -0xFF = 1 from buffer 0
            b.extend_from_slice(&[reg + 1, 0x80, 0xFF, 0]);
        }
        let mut d = Dump::parse(&b, Kind::Ayc).unwrap();
        assert_eq!((d.frames(), d.clock), (2, 1_000_000.0));
        d.tick();
        assert_eq!(d.regs[0], 1);
        d.tick();
        assert_eq!((d.regs[0], d.regs[13]), (1, 14));
    }
}
