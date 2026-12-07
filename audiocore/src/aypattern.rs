//! The patterns of AY music for the player's pattern view, as Vortex Tracker shows them:
//! per channel the note, sample, envelope shape, ornament, volume and an effect; per row
//! the envelope period and the noise. Every format (PT3, PT2, PT1, STC, STP, ST3, SQT, ASC) gives them per
//! position of its song (`ay::Tune::positions`); the stream puts the chips side by side
//! and sends the page their byte form (`to_bytes`).

/// A channel's cell; 0 is "nothing" in every field.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Cell {
    /// 1..=96: the note number + 1 (1 is C-1, as the trackers name it); `OFF`: a rest.
    pub note: u8,
    /// The sample's number + 1.
    pub sample: u8,
    /// 1..=15: the envelope's shape set; `ENV_OFF`: the envelope off.
    pub envelope: u8,
    /// The ornament's number + 1.
    pub ornament: u8,
    /// 1..=15.
    pub volume: u8,
    /// The effect as Vortex Tracker numbers them (1, 2 slides, 3 portamento, 4 sample
    /// offset, 5 ornament offset, 6 on/off, 9, 0xA envelope slides, 0xB speed), its delay
    /// and parameter.
    pub fx: u8,
    pub delay: u8,
    pub param: u8,
}

pub const OFF: u8 = 255;
pub const ENV_OFF: u8 = 16;

/// A row of one chip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Row {
    /// The envelope period set on this row.
    pub env: Option<u16>,
    /// The noise set on this row.
    pub noise: Option<u8>,
    pub cells: [Cell; 3],
}

/// The rows of each position of one chip's song.
pub type Positions = Vec<Vec<Row>>;

/// The view's patterns: the chips side by side, each different combination of their
/// rows once (`patterns`), and which plays at each position (`orders`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Patterns {
    pub chips: usize,
    pub orders: Vec<u8>,
    /// Per pattern its rows, each the chips' rows.
    pub patterns: Vec<Vec<Vec<Row>>>,
}

impl Patterns {
    /// From each chip's positions (TurboSound: the first chip's count of positions; a
    /// chip with fewer shows nothing there).
    pub fn new(chips: &[Positions]) -> Self {
        let mut out = Self {
            chips: chips.len(),
            ..Self::default()
        };
        let Some(first) = chips.first() else {
            return out;
        };
        let mut seen = std::collections::HashMap::new();
        for p in 0..first.len().min(255) {
            let rows = (0..chips
                .iter()
                .map(|c| c.get(p).map_or(0, Vec::len))
                .max()
                .unwrap_or(0))
                .map(|r| {
                    chips
                        .iter()
                        .map(|c| {
                            c.get(p)
                                .and_then(|rows| rows.get(r))
                                .copied()
                                .unwrap_or_default()
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let next = out.patterns.len();
            let id = *seen.entry(rows.clone()).or_insert(next);
            if id == next {
                out.patterns.push(rows);
            }
            out.orders.push(u8::try_from(id).unwrap_or(u8::MAX));
        }
        out
    }

    /// The byte form for the page: `kind u8 (3), channels u8, patterns u16 (LE)`, the
    /// order list (`orders u16`, then a byte each), then per pattern `rows u16` and per
    /// row, per chip, 4 bytes (flags: 1 the envelope period set, 2 the noise; the period
    /// LE; the noise) and its 3 cells of 8 bytes (note, sample, envelope, ornament,
    /// volume, effect, delay, parameter).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![3, u8::try_from(3 * self.chips).unwrap_or(0)];
        out.extend_from_slice(
            &u16::try_from(self.patterns.len())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        out.extend_from_slice(&u16::try_from(self.orders.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(&self.orders);
        for p in &self.patterns {
            out.extend_from_slice(&u16::try_from(p.len()).unwrap_or(0).to_le_bytes());
            for row in p {
                for chip in row {
                    let env = chip.env.unwrap_or(0).to_le_bytes();
                    let flags =
                        u8::from(chip.env.is_some()) | (u8::from(chip.noise.is_some()) << 1);
                    out.extend_from_slice(&[flags, env[0], env[1], chip.noise.unwrap_or(0)]);
                    for c in &chip.cells {
                        out.extend_from_slice(&[
                            c.note, c.sample, c.envelope, c.ornament, c.volume, c.fx, c.delay,
                            c.param,
                        ]);
                    }
                }
            }
        }
        out
    }
}

/// A slide's step as an effect: up (2) when negative (a lower tone period), down (1)
/// otherwise; the size to a byte.
pub fn slide(step: i32) -> (u8, u8) {
    let size = u8::try_from(step.unsigned_abs().min(255)).unwrap_or(255);
    (if step < 0 { 2 } else { 1 }, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(note: u8) -> Row {
        Row {
            cells: [
                Cell {
                    note,
                    ..Cell::default()
                },
                Cell::default(),
                Cell::default(),
            ],
            ..Row::default()
        }
    }

    #[test]
    fn same_rows_once() {
        let a = vec![vec![row(1), row(2)], vec![row(3)], vec![row(1), row(2)]];
        let p = Patterns::new(&[a]);
        assert_eq!(p.orders, [0, 1, 0]);
        assert_eq!(p.patterns.len(), 2);
        let b = p.to_bytes();
        assert_eq!(&b[..4], &[3, 3, 2, 0]);
        assert_eq!(&b[4..9], &[3, 0, 0, 1, 0]);
        // pattern 0: 2 rows, a row is 4 + 3 × 8 bytes
        assert_eq!(&b[9..11], &[2, 0]);
        assert_eq!(b.len(), 9 + 2 + 2 * 28 + 2 + 28);
        assert_eq!(b[11 + 4], 1); // the first row's note
    }

    #[test]
    fn chips_side_by_side() {
        let a = vec![vec![row(1)]];
        let b = vec![vec![row(5), row(6)]];
        let p = Patterns::new(&[a, b]);
        assert_eq!(p.patterns[0].len(), 2);
        assert_eq!(p.patterns[0][1][0], Row::default());
        assert_eq!(p.patterns[0][1][1].cells[0].note, 6);
        assert_eq!(p.to_bytes()[1], 6);
    }
}
