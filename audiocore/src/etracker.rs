//! E-Tracker (ESI, 1992): SAM Coupé music on the SAA1099, compiled modules (`.saa`,
//! `.cop`). Written from how the compiled module's player works (Stefan Drissen's
//! disassembly of it, github.com/stefandrissen/e-tracker-player), keeping its quirks: an
//! envelope command of channel 3 goes to the first envelope generator, a row with an
//! instrument and no note starts the instrument again.
//!
//! The module: five offsets (song table, patterns, instruments, ornaments, the volume
//! delay table), then the data. The song table lists positions (multiples of 3; a
//! position is six tracks), `0xfe` marks the loop, `0xff` ends, `0x60..` sets a
//! transposition. A track is commands per row up to a delay to the next row; an
//! instrument is a stream of pitch entries (with the tone and noise switches and the
//! noise generator) and volume entries, each with its delay; an ornament adds notes.
//! Played at 50 Hz, one row every `tempo` frames (6 at first).

use crate::saa::Saa1099;

/// Frames a second (the SAM's interrupt).
pub const FRAME_RATE: f64 = 50.0;
/// A song is let go after this many frames (3 hours).
const MAX_FRAMES: u64 = 50 * 3 * 3600;
/// Commands one channel reads at most for a row (a track without a delay would loop).
const MAX_COMMANDS: usize = 256;

/// The note table: an octave's offsets, from B (of the octave below) to A#.
const NOTES: [u8; 12] = [
    0x05, 0x21, 0x3c, 0x55, 0x6d, 0x84, 0x99, 0xad, 0xc0, 0xd2, 0xe3, 0xf3,
];

/// The envelope register's values by the envelope command's parameter.
const ENVELOPES: [u8; 13] = [
    0x00, // zero, reset
    0x96, 0x9e, 0x9a, // 3-bit: repetitive decay, attack, triangle
    0x86, 0x8e, 0x8a, // 4-bit
    0x97, 0x9f, 0x9b, // 3-bit, right inverted
    0x87, 0x8f, 0x8b, // 4-bit, right inverted
];

/// The silent instrument and the empty ornament the player starts with, appended to the
/// module's bytes.
const NO_INSTRUMENT: [u8; 5] = [0xfe, 0x01, 0x00, 0x00, 0xfc];
const NO_ORNAMENT: [u8; 3] = [0xfe, 0x00, 0xff];

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    track: usize,
    instrument: usize,
    instrument_loop: usize,
    ornament: usize,
    ornament_loop: usize,
    pitch: u16,
    volume: u8,
    ornament_note: u8,
    note: u8,
    instrument_start: usize,
    ornament_start: usize,
    next_note: u8,
    next_ornament: u8,
    next_instrument: u8,
    next_volume: u8,
    inversion: u8,
    reduction: u8,
}

/// A compiled E-Tracker module being played: the registers it sets each frame.
#[derive(Debug, Clone)]
pub struct Song {
    /// The module's bytes, then the silent instrument and the empty ornament.
    bytes: Vec<u8>,
    no_instrument: usize,
    no_ornament: usize,
    song_table: usize,
    patterns: usize,
    instruments: usize,
    ornaments: usize,
    volume_delays: usize,
    default_volume_delay: u8,
    channels: [Channel; 6],
    /// The registers 0x00..0x19 as the player keeps them.
    out: [u8; 0x1a],
    /// The extended noise (a variable noise generator) commands set, generators 0 and 1.
    extended: [u8; 2],
    /// Both, as the noise register's bits; taken when a row is read.
    extended_bits: u8,
    position: usize,
    loop_at: usize,
    height: u8,
    delay: u8,
    tempo: u8,
    /// The song table came to its end (and went to the loop).
    pub looped: bool,
}

impl Song {
    /// Reads a compiled module; `None` if it isn't one.
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 16 || b.len() > 0x10000 {
            return None;
        }
        let word = |i: usize| usize::from(u16::from_le_bytes([b[i], b[i + 1]]));
        let (song_table, patterns, instruments, ornaments, volume_delays) =
            (word(0), word(2), word(4), word(6), word(8));
        if [song_table, patterns, instruments, ornaments, volume_delays]
            .iter()
            .any(|&o| o < 10 || o >= b.len())
        {
            return None;
        }
        // the song table: positions (multiples of 3 whose tracks are in the file),
        // transpositions, a loop mark, then its end
        let mut at = song_table;
        let mut positions = 0;
        loop {
            match *b.get(at)? {
                0xff => break,
                0x60..=0xfe => {}
                p if p % 3 == 0 => {
                    let at = patterns + 4 * usize::from(p);
                    if at + 12 > b.len() || (0..6).any(|k| word(at + 2 * k) >= b.len()) {
                        return None;
                    }
                    positions += 1;
                }
                _ => return None,
            }
            at += 1;
        }
        if positions == 0 {
            return None;
        }
        let mut bytes = b.to_vec();
        let no_instrument = bytes.len();
        bytes.extend_from_slice(&NO_INSTRUMENT);
        let no_ornament = bytes.len();
        bytes.extend_from_slice(&NO_ORNAMENT);
        let mut song = Self {
            bytes,
            no_instrument,
            no_ornament,
            song_table,
            patterns,
            instruments,
            ornaments,
            volume_delays: volume_delays + 1,
            default_volume_delay: b[volume_delays],
            channels: [Channel::default(); 6],
            out: [0; 0x1a],
            extended: [0; 2],
            extended_bits: 0,
            position: song_table,
            loop_at: song_table,
            height: 0,
            delay: 1,
            tempo: 6,
            looped: false,
        };
        song.restart();
        Some(song)
    }

    /// Back to the start.
    pub fn restart(&mut self) {
        let ch = Channel {
            next_ornament: 1,
            next_instrument: 1,
            next_volume: 1,
            instrument: self.no_instrument,
            instrument_start: self.no_instrument,
            instrument_loop: self.no_instrument,
            ornament: self.no_ornament,
            ornament_start: self.no_ornament,
            ornament_loop: self.no_ornament,
            ..Channel::default()
        };
        self.channels = [ch; 6];
        self.out = [0; 0x1a];
        self.extended = [0; 2];
        self.extended_bits = 0;
        self.position = self.song_table;
        self.loop_at = self.song_table;
        self.height = 0;
        self.delay = 1;
        self.tempo = 6;
        self.looped = false;
        self.next_position();
    }

    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0xff)
    }

    /// A pointer of a table: the module's offset at `at`.
    fn pointer(&self, at: usize) -> usize {
        usize::from(u16::from_le_bytes([self.byte(at), self.byte(at + 1)]))
    }

    /// Reads the song table up to the next position: its six tracks.
    fn next_position(&mut self) {
        for _ in 0..0x200 {
            let c = self.byte(self.position);
            self.position += 1;
            match c {
                0xff => {
                    self.looped = true;
                    self.position = self.loop_at;
                }
                0xfe => self.loop_at = self.position,
                0x60.. => self.height = c - 0x60,
                _ => {
                    let at = self.patterns + 4 * usize::from(c);
                    for k in 0..6 {
                        self.channels[k].track = self.pointer(at + 2 * k);
                    }
                    return;
                }
            }
        }
    }

    /// The registers of the next frame, in the order the player writes them: the sound
    /// enable (0x1c), then 0x19 down to 0x00.
    pub fn frame(&mut self, out: &mut Vec<(u8, u8)>) {
        self.delay = self.delay.wrapping_sub(1);
        if self.delay == 0 {
            for k in 0..6 {
                self.row(k);
            }
            self.extended_bits = self.extended[1] << 4 | self.extended[0];
            self.delay = self.tempo;
        }
        let mut octaves = [0u8; 6];
        let (mut tone_on, mut noise_on) = (0u8, 0u8);
        let (mut gen0, mut gen1) = (0u8, 0u8);
        for k in 0..6 {
            let (amp, tone, octave, switches) = self.update(k);
            self.out[k] = amp;
            self.out[8 + k] = tone;
            octaves[k] = octave;
            tone_on |= (switches & 1) << k;
            noise_on |= (switches >> 1 & 1) << k;
            // the noise generator: the first channel of a half sets it, the others only
            // when they play noise
            let generator = switches >> 2;
            let noisy = switches & 2 != 0;
            match k {
                0 => gen0 = generator,
                1 | 2 if noisy => gen0 = generator,
                3 => gen1 = generator,
                4 | 5 if noisy => gen1 = generator,
                _ => {}
            }
        }
        self.out[0x10] = octaves[1] << 4 | octaves[0];
        self.out[0x11] = octaves[3] << 4 | octaves[2];
        self.out[0x12] = octaves[5] << 4 | octaves[4];
        self.out[0x14] = tone_on;
        self.out[0x15] = noise_on;
        self.out[0x16] = gen1 << 4 | gen0 | self.extended_bits;
        out.push((0x1c, 1));
        for reg in (0..0x1a).rev() {
            out.push((reg as u8, self.out[reg]));
        }
    }

    /// Reads channel `k`'s row, when its delay is over.
    fn row(&mut self, k: usize) {
        let ch = &mut self.channels[k];
        ch.next_note = ch.next_note.wrapping_sub(1);
        if ch.next_note < 0x80 {
            return;
        }
        // the player's slip: channels 0..3 set the first envelope generator
        let generator = usize::from(k > 3);
        let mut at = self.channels[k].track;
        let mut ends = 0;
        for _ in 0..MAX_COMMANDS {
            let c = self.byte(at);
            at += 1;
            match c {
                0xd2.. => {
                    let ch = &mut self.channels[k];
                    ch.next_note = c - 0xd2;
                    ch.track = at;
                    return;
                }
                0x72..=0xd1 => {
                    let ch = &mut self.channels[k];
                    ch.note = c - 0x72;
                    ch.instrument = ch.instrument_start;
                    self.start_ornament(k);
                }
                0x52..=0x71 => {
                    let start = self.pointer(self.instruments + 2 * usize::from(c - 0x52));
                    let ch = &mut self.channels[k];
                    ch.instrument_start = start;
                    ch.instrument_loop = self.no_instrument;
                    ch.instrument = start;
                    self.start_ornament(k);
                }
                0x51 => {
                    // the track's end: the next position, then this channel's new track
                    ends += 1;
                    if ends > 2 {
                        break;
                    }
                    self.next_position();
                    at = self.channels[k].track;
                }
                0x50 => {
                    self.channels[k].instrument = self.no_instrument;
                    self.start_ornament(k);
                }
                0x30..=0x4f => {
                    let start = self.pointer(self.ornaments + 2 * usize::from(c - 0x30));
                    let ch = &mut self.channels[k];
                    ch.ornament_start = start;
                    ch.ornament_loop = self.no_ornament;
                    ch.ornament = start;
                    ch.next_ornament = 1;
                    ch.next_instrument = 1;
                    ch.next_volume = 1;
                }
                0x2e | 0x2f => self.channels[k].inversion = c - 0x2e,
                0x21..=0x2d => self.out[0x18 + generator] = ENVELOPES[usize::from(c - 0x21)],
                0x11..=0x20 => self.channels[k].reduction = c - 0x11,
                0x0f | 0x10 => self.extended[generator] = if c == 0x10 { 3 } else { 0 },
                0x00..=0x0e => self.tempo = c + 1,
            }
        }
        // a track that never waits: the channel is let be
        let ch = &mut self.channels[k];
        ch.next_note = 0x7f;
        ch.track = at;
    }

    /// The ornament from its start, and the instrument's and ornament's delays over.
    fn start_ornament(&mut self, k: usize) {
        let ch = &mut self.channels[k];
        ch.ornament = ch.ornament_start;
        ch.next_ornament = 1;
        ch.next_instrument = 1;
        ch.next_volume = 1;
    }

    /// Channel `k`'s frame: its amplitude, tone offset and octave, and its switches (bit
    /// 0 tone, 1 noise, 2-3 the noise generator).
    fn update(&mut self, k: usize) -> (u8, u8, u8, u8) {
        let mut ch = self.channels[k];
        // the instrument's pitch
        ch.next_instrument = ch.next_instrument.wrapping_sub(1);
        let mut at = ch.instrument;
        if ch.next_instrument == 0 {
            let mut delay = 1u8;
            for _ in 0..MAX_COMMANDS {
                let b = self.byte(at);
                at += 1;
                if b & 1 != 0 {
                    ch.next_instrument = delay;
                    ch.pitch = u16::from(b >> 1 | 0x80) << 8 | u16::from(self.byte(at));
                    at += 1;
                    break;
                }
                match b {
                    0xfe => ch.instrument_loop = at,
                    0xfc => at = ch.instrument_loop,
                    _ => delay = (b >> 1).wrapping_add(2),
                }
            }
        }
        // the ornament's note
        ch.next_ornament = ch.next_ornament.wrapping_sub(1);
        if ch.next_ornament == 0 {
            let mut delay = 1u8;
            let mut o = ch.ornament;
            for _ in 0..MAX_COMMANDS {
                let b = self.byte(o);
                o += 1;
                match b {
                    0..=95 => {
                        ch.next_ornament = delay;
                        ch.ornament_note = b;
                        ch.ornament = o;
                        break;
                    }
                    0xff => o = ch.ornament_loop,
                    0xfe => ch.ornament_loop = o,
                    _ => delay = b - 94,
                }
            }
        }
        let n = ch.ornament_note.wrapping_add(ch.note);
        let tone = if n == 95 {
            0x07ff_u16
        } else {
            let (mut n, carry) = n.overflowing_add(self.height);
            if carry {
                n = n.wrapping_sub(96);
            }
            u16::from(n / 12) << 8 | u16::from(NOTES[usize::from(n % 12)])
        };
        let tone = tone.wrapping_add(ch.pitch);
        let switches = (ch.pitch >> 11) as u8 & 0x0f;
        // the volume
        ch.next_volume = ch.next_volume.wrapping_sub(1);
        if ch.next_volume == 0 {
            let b = self.byte(at);
            at += 1;
            let (delay, volume) = if b == self.default_volume_delay {
                let d = self.byte(at);
                at += 2;
                (d, self.byte(at - 1))
            } else {
                match self.volume_delay(b) {
                    Some(d) => {
                        at += 1;
                        (d, self.byte(at - 1))
                    }
                    None => (1, b),
                }
            };
            ch.next_volume = delay;
            ch.volume = volume;
        }
        ch.instrument = at;
        let r = ch.reduction;
        let lo = (ch.volume & 15).saturating_sub(r);
        let hi = (ch.volume >> 4).saturating_sub(r);
        let amp = if ch.inversion != 0 {
            lo << 4 | hi
        } else {
            hi << 4 | lo
        };
        self.channels[k] = ch;
        (amp, tone as u8, (tone >> 8) as u8 & 7, switches)
    }

    /// The delay the volume delay table gives a code, if it has it.
    fn volume_delay(&self, code: u8) -> Option<u8> {
        let mut at = self.volume_delays;
        for _ in 0..256 {
            let key = self.byte(at);
            if key == 0 {
                return None;
            }
            if key == code {
                return Some(self.byte(at + 1));
            }
            at += 2;
        }
        None
    }

    /// Frames of one pass of the song (up to its loop).
    pub fn frames(&self) -> u64 {
        let mut s = self.clone();
        s.restart();
        let mut out = Vec::new();
        let mut n = 0;
        while !s.looped && n < MAX_FRAMES {
            out.clear();
            s.frame(&mut out);
            n += 1;
        }
        // the frame that went to the loop plays the loop's first row: the next pass
        n.saturating_sub(1)
    }
}

/// An E-Tracker module playing on an SAA1099, as stereo samples at the chip's rate.
pub struct EtrackerStream {
    song: Song,
    chip: Saa1099,
    rate: u32,
    frames: u64,
    frame_no: u64,
    /// Samples left of the frame being played.
    phase: f64,
    per_frame: f64,
    writes: Vec<(u8, u8)>,
    /// The high-pass's state: the constant part, left and right.
    dc: [f32; 2],
}

/// The output scale: the chip's sum of six channels (up to 2880) to ±1, the level of a
/// reference render.
const GAIN: f32 = 9.1 / 32768.0;
/// The chip's output is never negative: a high-pass at 5 Hz takes the constant part
/// away (as SAASound does), so playback starts and stops without a click.
const DC_POLE: f32 = 0.998_995;

impl EtrackerStream {
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let song = Song::parse(bytes)?;
        let frames = song.frames();
        let rate = Saa1099::sample_rate();
        let mut chip = Saa1099::new();
        // the player's start: the generators reset
        chip.write(0x1c, 2);
        Some(Self {
            song,
            chip,
            rate,
            frames,
            frame_no: 0,
            phase: 0.0,
            per_frame: f64::from(rate) / FRAME_RATE,
            writes: Vec::new(),
            dc: [0.0; 2],
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn duration(&self) -> f64 {
        self.frames as f64 / FRAME_RATE
    }

    pub fn ended(&self) -> bool {
        self.frame_no >= self.frames && self.phase < 1.0
    }

    fn next_frame(&mut self) {
        self.writes.clear();
        self.song.frame(&mut self.writes);
        for &(reg, value) in &self.writes {
            self.chip.write(reg, value);
        }
        self.frame_no += 1;
        self.phase += self.per_frame;
    }

    /// Fills `dst` with interleaved stereo samples; returns how many it wrote (fewer at
    /// the end).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let mut n = 0;
        while n + 1 < dst.len() {
            if self.phase < 1.0 {
                if self.frame_no >= self.frames {
                    break;
                }
                self.next_frame();
            }
            let (l, r) = self.chip.generate();
            for (k, v) in [l, r].into_iter().enumerate() {
                let v = v as f32 * GAIN;
                self.dc[k] = v + (self.dc[k] - v) * DC_POLE;
                dst[n + k] = v - self.dc[k];
            }
            n += 2;
            self.phase -= 1.0;
        }
        n
    }

    /// Plays the song from its start to `seconds` without sound; where it landed.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        let target = ((seconds.max(0.0) * FRAME_RATE) as u64).min(self.frames);
        self.song.restart();
        self.chip = Saa1099::new();
        self.chip.write(0x1c, 2);
        self.frame_no = 0;
        self.phase = 0.0;
        self.dc = [0.0; 2];
        while self.frame_no < target {
            self.next_frame();
            self.phase = 0.0;
        }
        target as f64 / FRAME_RATE
    }
}

/// Whether bytes look like a compiled E-Tracker module that says so (the compiler's
/// note after the offsets).
pub fn signed(b: &[u8]) -> bool {
    b.get(10..18) == Some(b"ETracker")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module of one position: channel 0 plays a note on instrument 0 for two rows
    /// of four, the others wait.
    fn module() -> Vec<u8> {
        let mut m = vec![0u8; 10];
        let mut put =
            |at: usize, v: usize| m[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
        put(0, 12); // song table
        put(2, 14); // patterns
        put(4, 26); // instruments
        put(6, 28); // ornaments
        put(8, 10); // volume delays
        m.extend_from_slice(&[0x01, 0x00]); // 10: code 1 = "a delay follows"; no table
        m.extend_from_slice(&[0x00, 0xff]); // 12: position 0, the end
        let tracks = 44;
        for k in 0..6 {
            m.extend_from_slice(&((tracks + 6 * k) as u16).to_le_bytes()); // 14..26
        }
        m.extend_from_slice(&80u16.to_le_bytes()); // 26: instrument 0
        m.extend_from_slice(&90u16.to_le_bytes()); // 28: ornament 0
        m.resize(tracks, 0);
        // channel 0: instrument 0, note C-4, wait 3 rows, then the end
        m.extend_from_slice(&[0x52, 0x72 + 37, 0xd2 + 3, 0x51, 0, 0]);
        for _ in 1..6 {
            m.extend_from_slice(&[0xd2 + 3, 0xd2 + 3, 0, 0, 0, 0]);
        }
        m.resize(80, 0);
        // pitch 0 with the tone on, then volume 0xff for 16 frames; again from the loop
        m.extend_from_slice(&[0xfe, 0x11, 0x00, 0x01, 0x10, 0xff, 0xfc]);
        m.resize(90, 0);
        m.extend_from_slice(&[0xfe, 0x00, 0xff]);
        m
    }

    #[test]
    fn plays() {
        let m = module();
        let song = Song::parse(&m).expect("a module");
        // four rows of six frames
        assert_eq!(song.frames(), 24);
        let mut s = EtrackerStream::new(&m).expect("a stream");
        let mut buf = vec![0f32; 2 * 31250];
        let n = s.read(&mut buf);
        assert_eq!(n / 2, 24 * 625);
        assert!(buf[..n].iter().any(|v| v.abs() > 0.05));
        assert!(s.ended());
        // a seek lands on the frame
        assert!((s.seek(0.2) - 0.2).abs() < 1e-9);
    }

    #[test]
    fn hostile_bytes_do_not_panic() {
        let m = module();
        for i in 10..m.len() {
            for v in [0x00, 0x51, 0x7f, 0xd2, 0xfc, 0xfe, 0xff] {
                let mut b = m.clone();
                b[i] = v;
                if let Some(mut s) = EtrackerStream::new(&b) {
                    let mut buf = vec![0f32; 4096];
                    s.read(&mut buf);
                    s.seek(1.0);
                }
            }
        }
        assert!(Song::parse(&[0xff; 64]).is_none());
        assert!(Song::parse(b"ETracker").is_none());
    }
}
