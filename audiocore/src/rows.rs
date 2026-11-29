//! The row machinery shared by the older ZX Spectrum trackers (Pro Tracker 2, Sound
//! Tracker): their patterns are channel streams of commands with a "skip" count each
//! (how many rows to the next event), read once into rows of cells here; then a
//! sequencer walks the positions, the rows and the frames of each row (the tempo).
//! The formats bring their cells and the sound of a frame (`Synth`).

/// A channel's event on a row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cell {
    /// `Some(true)`: a note starts (with `note`); `Some(false)`: the channel stops.
    pub enabled: Option<bool>,
    pub note: Option<u8>,
    pub sample: Option<u8>,
    pub ornament: Option<u8>,
    pub volume: Option<u8>,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// The envelope's shape and period.
    Envelope(u8, u16),
    EnvelopeOff,
    /// Pitch slide by this much a frame.
    Glide(i8),
    /// Slide to the cell's note by this much a frame.
    GlideToNote(i8),
    GlideOff,
    /// Added to the samples' noise.
    NoiseAdd(i8),
    /// Frames a row from now on.
    Tempo(u8),
}

/// A row: a cell for each of the three channels that has one.
pub type Row = [Option<Cell>; 3];

/// One position of the song: a pattern and the transposition of its notes.
#[derive(Debug, Clone, Copy)]
pub struct Position {
    pub pattern: usize,
    pub transposition: i8,
}

/// A song read into rows.
#[derive(Debug, Clone)]
pub struct Song {
    pub tempo: u8,
    pub positions: Vec<Position>,
    pub loop_position: usize,
    pub patterns: Vec<Vec<Row>>,
}

/// Reads the three channel streams of a pattern into rows. `read` reads one event of a
/// channel at `at` (a byte offset), returning the cell, the offset after it and a new
/// skip count, if the event sets one; `ended` says whether channel A's stream ends at an
/// offset. Rows without events are empty. At most 64 rows (a pattern's limit); at least 5.
pub fn read_pattern(
    starts: [usize; 3],
    mut read: impl FnMut(usize) -> Option<(Cell, usize, Option<u8>)>,
    ended: impl Fn(usize) -> bool,
) -> Option<Vec<Row>> {
    const MAX_ROWS: usize = 64;
    let mut at = starts;
    let mut skip = [0u8; 3];
    let mut wait = [0u8; 3];
    let mut rows: Vec<Row> = Vec::new();
    while rows.len() < MAX_ROWS {
        // the pattern ends where channel A's next event would be the end marker
        if wait[0] == 0 && ended(at[0]) {
            break;
        }
        let mut row: Row = Default::default();
        for c in 0..3 {
            if wait[c] > 0 {
                wait[c] -= 1;
                continue;
            }
            let (cell, next, new_skip) = read(at[c])?;
            at[c] = next;
            if let Some(s) = new_skip {
                skip[c] = s;
            }
            row[c] = Some(cell);
            wait[c] = skip[c];
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return None;
    }
    while rows.len() < 5 {
        rows.push(Default::default());
    }
    Some(rows)
}

/// What a format does with its cells and frames.
pub trait Synth {
    /// Takes a row's cell of channel `c` (0..3).
    fn cell(&mut self, c: usize, cell: &Cell, regs: &mut [u8; 14]);
    /// The registers of a frame (tone, level, mixer, noise, envelope); `transposition`:
    /// of the position playing.
    fn frame(&mut self, transposition: i8, regs: &mut [u8; 14]);
    /// Back to the start.
    fn reset(&mut self);
}

/// A song playing: where it is and the registers of the last frame.
#[derive(Debug, Clone)]
pub struct Player<S> {
    pub song: Song,
    pub synth: S,
    position: usize,
    row: usize,
    frame_in_row: u8,
    tempo: u8,
    /// The registers (13 = 0xFF: the envelope shape not set this frame).
    pub regs: [u8; 14],
    /// One pass played: the song came round to its loop position.
    pub looped: bool,
    /// The channels that started a note this frame.
    pub struck: [bool; 3],
    /// The position and row that started this frame, if one did.
    pub started: Option<(usize, usize)>,
}

impl<S: Synth> Player<S> {
    pub fn new(song: Song, synth: S) -> Self {
        let tempo = song.tempo.max(1);
        Self {
            song,
            synth,
            position: 0,
            row: 0,
            frame_in_row: 0,
            tempo,
            regs: [0; 14],
            looped: false,
            struck: [false; 3],
            started: None,
        }
    }

    pub fn restart(&mut self) {
        self.position = 0;
        self.row = 0;
        self.frame_in_row = 0;
        self.tempo = self.song.tempo.max(1);
        self.looped = false;
        self.regs = [0; 14];
        self.synth.reset();
    }

    fn pattern(&self) -> &[Row] {
        let p = self
            .song
            .positions
            .get(self.position)
            .map_or(0, |p| p.pattern);
        self.song.patterns.get(p).map_or(&[], Vec::as_slice)
    }

    /// One frame.
    pub fn tick(&mut self) {
        self.regs[13] = 0xFF;
        self.struck = [false; 3];
        self.started = None;
        if self.frame_in_row == 0 {
            self.started = Some((self.position, self.row));
            let row = self.pattern().get(self.row).cloned().unwrap_or_default();
            for (c, cell) in row.iter().enumerate() {
                if let Some(cell) = cell {
                    for cmd in &cell.commands {
                        if let Command::Tempo(t) = cmd
                            && *t > 0
                        {
                            self.tempo = *t;
                        }
                    }
                    if cell.note.is_some() {
                        self.struck[c] = true;
                    }
                    self.synth.cell(c, cell, &mut self.regs);
                }
            }
        }
        let transposition = self
            .song
            .positions
            .get(self.position)
            .map_or(0, |p| p.transposition);
        self.synth.frame(transposition, &mut self.regs);
        // on to the next frame, row, position
        self.frame_in_row += 1;
        if self.frame_in_row >= self.tempo {
            self.frame_in_row = 0;
            self.row += 1;
            if self.row >= self.pattern().len() {
                self.row = 0;
                self.position += 1;
                if self.position >= self.song.positions.len() {
                    self.position = self
                        .song
                        .loop_position
                        .min(self.song.positions.len().saturating_sub(1));
                    self.looped = true;
                }
            }
        }
    }

    /// Frames of one pass (from the start; the player is back at the start after).
    pub fn frames(&mut self) -> u64 {
        const MAX_FRAMES: u64 = 50 * 3 * 3600;
        self.restart();
        let mut n = 0;
        while !self.looped && n < MAX_FRAMES {
            self.tick();
            n += 1;
        }
        self.restart();
        n
    }
}

impl<S> Player<S> {
    /// The rows of every position, for the pattern view.
    pub fn positions(&self) -> crate::aypattern::Positions {
        self.song
            .positions
            .iter()
            .map(|p| {
                self.song
                    .patterns
                    .get(p.pattern)
                    .map(|rows| rows.iter().map(view_row).collect())
                    .unwrap_or_default()
            })
            .collect()
    }
}

/// A row as the pattern view shows it.
fn view_row(row: &Row) -> crate::aypattern::Row {
    use crate::aypattern::{self as ap, ENV_OFF, OFF};
    let mut out = ap::Row::default();
    for (c, cell) in row.iter().enumerate() {
        let Some(cell) = cell else { continue };
        let v = &mut out.cells[c];
        v.note = if cell.enabled == Some(false) {
            OFF
        } else {
            cell.note.map_or(0, |n| n.saturating_add(1))
        };
        v.sample = cell.sample.map_or(0, |n| n.saturating_add(1));
        v.ornament = cell.ornament.map_or(0, |n| n.saturating_add(1));
        v.volume = cell.volume.unwrap_or(0) & 15;
        for cmd in &cell.commands {
            match *cmd {
                Command::Envelope(shape, period) => {
                    v.envelope = shape & 15;
                    out.env = Some(period);
                }
                Command::EnvelopeOff => v.envelope = ENV_OFF,
                Command::Glide(step) => (v.fx, v.param) = ap::slide(i32::from(step)),
                Command::GlideToNote(step) => {
                    v.fx = 3;
                    v.param = step.unsigned_abs();
                }
                Command::NoiseAdd(n) => out.noise = Some(n.cast_unsigned()),
                Command::Tempo(t) => {
                    v.fx = 0xB;
                    v.param = t;
                }
                Command::GlideOff => {}
            }
        }
    }
    out
}

/// Tone register value of a note (clamped to the table) plus an offset, 12 bits.
pub fn tone(table: &[u16; 96], note: i32, offset: i32) -> u16 {
    let n = usize::try_from(note.clamp(0, 95)).unwrap_or(0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // masked to 12 bits
    let t = ((i32::from(table[n]) + offset) & 0xFFF) as u16;
    t
}

/// Writes a channel's tone into the registers.
pub fn set_tone(regs: &mut [u8; 14], c: usize, tone: u16) {
    regs[2 * c] = (tone & 0xFF) as u8;
    regs[2 * c + 1] = (tone >> 8) as u8;
}
