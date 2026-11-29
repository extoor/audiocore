//! The patterns of a module as its tracker shows them: note, instrument, volume column
//! and the effect with its original code (`A0F`, `C20`). xmrs keeps effects only in its
//! own typed form, so for the player's pattern view the patterns are read from the file
//! once more, here. MOD and XM; other formats have no pattern view (yet).
//!
//! The result is a compact byte form for the page (see [`Patterns::to_bytes`]); the page
//! formats the cells itself, as wide as its window allows.

/// One cell of a pattern.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cell {
    /// 0: none; 1..=120: a note, 1 = C-0; [`KEY_OFF`].
    pub note: u8,
    /// 0: none; else the instrument (sample) number.
    pub instr: u8,
    /// The XM volume column byte (0: empty); always 0 in MOD.
    pub vol: u8,
    /// Effect number: 0..=15 in MOD (`0`..`F`), up to 35 in XM (`G`..`Z` above `F`).
    pub fx: u8,
    pub param: u8,
}

/// The note value of a key-off (XM note 97, shown `===`).
pub const KEY_OFF: u8 = 0xFF;

/// The format the patterns came from: how the page names the notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mod = 1,
    Xm = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub rows: usize,
    /// `rows × channels` cells, a row after another.
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patterns {
    pub kind: Kind,
    pub channels: usize,
    /// The song's order list: the patterns in the order they play (jumps aside).
    pub orders: Vec<u8>,
    pub patterns: Vec<Pattern>,
}

impl Patterns {
    /// Reads the patterns of a MOD or XM file; `None` for other formats or a file that
    /// doesn't add up. `channels`: as the module loader counted them (MOD's magic is
    /// not always telling).
    pub fn parse(bytes: &[u8], channels: usize) -> Option<Self> {
        if bytes.starts_with(b"Extended Module: ") {
            xm(bytes)
        } else {
            amiga(bytes, channels)
        }
    }

    /// The byte form for the page: `kind u8, channels u8, patterns u16 (LE)`, the order
    /// list (`orders u16`, then a byte each), then per pattern `rows u16` and its cells,
    /// 5 bytes each (note, instr, vol, fx, param).
    pub fn to_bytes(&self) -> Vec<u8> {
        let cells: usize = self.patterns.iter().map(|p| p.cells.len()).sum();
        let mut out = Vec::with_capacity(4 + 2 * self.patterns.len() + 5 * cells);
        out.push(self.kind as u8);
        out.push(u8::try_from(self.channels).unwrap_or(u8::MAX));
        out.extend_from_slice(
            &u16::try_from(self.patterns.len())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        out.extend_from_slice(&u16::try_from(self.orders.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&self.orders);
        for p in &self.patterns {
            out.extend_from_slice(&u16::try_from(p.rows).unwrap_or(0).to_le_bytes());
            for c in &p.cells {
                out.extend_from_slice(&[c.note, c.instr, c.vol, c.fx, c.param]);
            }
        }
        out
    }
}

/// Amiga period of C-1 (ProTracker's lowest standard note) and its note number.
const C1_PERIOD: f64 = 856.0;
const C1_NOTE: f64 = 13.0;

/// The note nearest to an Amiga period (0 for none); C-1 is 856, as ProTracker names it.
fn period_note(period: u16) -> u8 {
    if period == 0 {
        return 0;
    }
    let n = C1_NOTE + 12.0 * (C1_PERIOD / f64::from(period)).log2();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to 1..=120
    let n = n.round().clamp(1.0, 120.0) as u8;
    n
}

/// ProTracker MOD (and its 15-sample ancestor): 64 rows per pattern, 4 bytes per cell.
fn amiga(b: &[u8], channels: usize) -> Option<Patterns> {
    if channels == 0 || channels > 32 {
        return None;
    }
    // 31 samples and a 4-byte tag at 1080, or 15 samples and no tag
    let magic = b.get(1080..1084)?;
    let tagged = magic.iter().all(|c| c.is_ascii_graphic() || *c == b' ');
    let (orders_at, data_at) = if tagged { (952, 1084) } else { (472, 600) };
    let orders = b.get(orders_at..orders_at + 128)?;
    let count = usize::from(*orders.iter().max()?) + 1;
    // the song's length is the byte before the list
    let length = usize::from(*b.get(orders_at - 2)?).clamp(1, 128);
    let size = 64 * channels * 4;
    let mut patterns = Vec::with_capacity(count);
    for p in 0..count {
        let data = b.get(data_at + p * size..data_at + (p + 1) * size)?;
        let cells = data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| Cell {
                note: period_note((u16::from(c[0] & 0x0F) << 8) | u16::from(c[1])),
                instr: (c[0] & 0xF0) | (c[2] >> 4),
                vol: 0,
                fx: c[2] & 0x0F,
                param: c[3],
            })
            .collect();
        patterns.push(Pattern { rows: 64, cells });
    }
    Some(Patterns {
        kind: Kind::Mod,
        channels,
        orders: orders[..length].to_vec(),
        patterns,
    })
}

fn u16_at(b: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?)).ok()
}

/// FastTracker 2 XM: packed patterns of 1..=256 rows.
fn xm(b: &[u8]) -> Option<Patterns> {
    let header = u32_at(b, 60)?;
    let channels = u16_at(b, 68)?;
    let count = u16_at(b, 70)?;
    if channels == 0 || channels > 64 || count > 256 {
        return None;
    }
    let length = u16_at(b, 64)?.clamp(1, 256);
    let orders = b.get(80..80 + length)?.to_vec();
    let mut at = 60usize.checked_add(header)?;
    let mut patterns = Vec::with_capacity(count);
    for _ in 0..count {
        let hlen = u32_at(b, at)?;
        let rows = u16_at(b, at + 5)?;
        let packed = u16_at(b, at + 7)?;
        if rows == 0 || rows > 256 {
            return None;
        }
        let start = at.checked_add(hlen)?;
        let data = b.get(start..start.checked_add(packed)?)?;
        let mut cells = vec![Cell::default(); rows * channels];
        // an empty pattern has no data at all
        if packed > 0 {
            let mut i = 0;
            for cell in &mut cells {
                let first = *data.get(i)?;
                // note, instrument, volume, effect, parameter: all five, or with the 0x80
                // flag only those whose bit is set
                let mut v = [0u8; 5];
                if first & 0x80 == 0 {
                    v.copy_from_slice(data.get(i..i + 5)?);
                    i += 5;
                } else {
                    i += 1;
                    for (k, x) in v.iter_mut().enumerate() {
                        if first & (1 << k) != 0 {
                            *x = *data.get(i)?;
                            i += 1;
                        }
                    }
                }
                *cell = Cell {
                    note: match v[0] {
                        97 => KEY_OFF,
                        1..=96 => v[0],
                        _ => 0,
                    },
                    instr: v[1],
                    vol: v[2],
                    fx: v[3],
                    param: v[4],
                };
            }
        }
        patterns.push(Pattern { rows, cells });
        at = start.checked_add(packed)?;
    }
    Some(Patterns {
        kind: Kind::Xm,
        channels,
        orders,
        patterns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_name_notes_like_protracker() {
        assert_eq!(period_note(856), 13); // C-1
        assert_eq!(period_note(428), 25); // C-2
        assert_eq!(period_note(214), 37); // C-3
        assert_eq!(period_note(113), 48); // B-3
        assert_eq!(period_note(0), 0);
    }

    /// A minimal MOD: 31-sample header, one pattern, 4 channels.
    fn tiny_mod() -> Vec<u8> {
        let mut b = vec![0u8; 1084 + 1024];
        b[950] = 1; // song length
        b[1080..1084].copy_from_slice(b"M.K.");
        // row 0, channel 1: sample 0x12, period 428 (C-2), effect A0F
        let c = 1084 + 4;
        b[c] = 0x10 | (428 >> 8) as u8;
        b[c + 1] = (428 & 0xFF) as u8;
        b[c + 2] = 0x20 | 0x0A;
        b[c + 3] = 0x0F;
        b
    }

    #[test]
    fn mod_cells() {
        let p = Patterns::parse(&tiny_mod(), 4).unwrap();
        assert_eq!(p.kind, Kind::Mod);
        assert_eq!(p.patterns.len(), 1);
        assert_eq!(p.orders, [0]);
        assert_eq!(p.patterns[0].rows, 64);
        assert_eq!(
            p.patterns[0].cells[1],
            Cell {
                note: 25,
                instr: 0x12,
                vol: 0,
                fx: 0x0A,
                param: 0x0F
            }
        );
        assert_eq!(p.patterns[0].cells[0], Cell::default());
    }

    /// A minimal XM with one 2-row, 2-channel pattern, packed and unpacked cells.
    fn tiny_xm() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"Extended Module: ");
        b.resize(60, 0);
        b.extend_from_slice(&276u32.to_le_bytes()); // header size (from offset 60)
        b.extend_from_slice(&1u16.to_le_bytes()); // song length
        b.extend_from_slice(&0u16.to_le_bytes()); // restart
        b.extend_from_slice(&2u16.to_le_bytes()); // channels
        b.extend_from_slice(&1u16.to_le_bytes()); // patterns
        b.resize(60 + 276, 0);
        let data: Vec<u8> = vec![
            49,
            1,
            0x40,
            0x0C,
            0x20, // row 0 ch 0: unpacked C-4 01 vol 40 C20
            0x80 | 0x01,
            97,   // row 0 ch 1: key off
            0x80, // row 1 ch 0: empty
            0x80 | 0x08 | 0x10,
            0x0F,
            0x06, // row 1 ch 1: F06
        ];
        b.extend_from_slice(&9u32.to_le_bytes()); // pattern header length
        b.push(0); // packing
        b.extend_from_slice(&2u16.to_le_bytes()); // rows
        b.extend_from_slice(&u16::try_from(data.len()).unwrap().to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    #[test]
    fn xm_cells() {
        let p = Patterns::parse(&tiny_xm(), 2).unwrap();
        assert_eq!(p.kind, Kind::Xm);
        assert_eq!(p.channels, 2);
        let c = &p.patterns[0].cells;
        assert_eq!(
            c[0],
            Cell {
                note: 49,
                instr: 1,
                vol: 0x40,
                fx: 0x0C,
                param: 0x20
            }
        );
        assert_eq!(c[1].note, KEY_OFF);
        assert_eq!(c[2], Cell::default());
        assert_eq!(
            c[3],
            Cell {
                note: 0,
                instr: 0,
                vol: 0,
                fx: 0x0F,
                param: 0x06
            }
        );
        assert_eq!(p.orders, [0]);
        let bytes = p.to_bytes();
        // header, the order list (1: pattern 0), the pattern's rows (2)
        assert_eq!(&bytes[..9], &[2, 2, 1, 0, 1, 0, 0, 2, 0]);
        assert_eq!(bytes.len(), 4 + 3 + 2 + 4 * 5);
    }

    #[test]
    fn junk_is_none() {
        assert!(Patterns::parse(b"", 4).is_none());
        assert!(Patterns::parse(b"Extended Module: ", 4).is_none());
        let mut x = tiny_xm();
        x.truncate(x.len() - 3);
        assert!(Patterns::parse(&x, 2).is_none());
    }
}
