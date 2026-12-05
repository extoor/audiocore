//! Pro Tracker 3 (ZX Spectrum, AY-3-8910) modules, including TurboSound: the replayer
//! that turns a module into the AY's 14 registers, one set per frame (about 50 a second,
//! as the machine has it: see `ay::Machine`). No sound here: see `ay` for the chips.
//!
//! A port of Volutar's C version (MIT, github.com/Volutar/pt3player) of Sergey Bulba's
//! PT3 player (the one of Vortex Tracker II and Ay_Emul), with its note and volume
//! tables. Where the C version's operator precedence differs from Bulba's original (the
//! envelope offset of a sample, `((b0 >> 1) | 0xF0) + sliding`), the original is followed.
//!
//! TurboSound, two AY chips: two modules in one file with a `02TS` footer (three with
//! `03TS`), or Vortex Tracker's own form, one module whose second half of the patterns
//! is the second chip's (byte 98 of the header).
//!
//! The C version's notice, as its license asks:
//!
//! > Copyright (c) 2023 Volutar
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of
//! > this software and associated documentation files (the "Software"), to deal in the
//! > Software without restriction, including without limitation the rights to use,
//! > copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the
//! > Software, and to permit persons to whom the Software is furnished to do so, subject
//! > to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all
//! > copies or substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
//! > INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A
//! > PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
//! > HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION
//! > OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
//! > SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

/// The most frames a song may last: three hours at 50 a second (a module that never
/// comes round).
const MAX_FRAMES: u64 = 50 * 3 * 3600;

const VOLUME_33_34: [[u8; 16]; 16] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2],
    [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3],
    [0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4],
    [0, 0, 0, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5],
    [0, 0, 0, 1, 1, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 6],
    [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7],
    [0, 0, 1, 1, 2, 2, 3, 3, 4, 5, 5, 6, 6, 7, 7, 8],
    [0, 0, 1, 1, 2, 3, 3, 4, 5, 5, 6, 6, 7, 8, 8, 9],
    [0, 0, 1, 2, 2, 3, 4, 4, 5, 6, 6, 7, 8, 8, 9, 10],
    [0, 0, 1, 2, 3, 3, 4, 5, 6, 6, 7, 8, 9, 9, 10, 11],
    [0, 0, 1, 2, 3, 4, 4, 5, 6, 7, 8, 8, 9, 10, 11, 12],
    [0, 0, 1, 2, 3, 4, 5, 6, 7, 7, 8, 9, 10, 11, 12, 13],
    [0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
];

const VOLUME_35: [[u8; 16]; 16] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2],
    [0, 0, 0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3],
    [0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4],
    [0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5],
    [0, 0, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4, 5, 5, 6, 6],
    [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7],
    [0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8],
    [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 7, 7, 8, 8, 9],
    [0, 1, 1, 2, 3, 3, 4, 5, 5, 6, 7, 7, 8, 9, 9, 10],
    [0, 1, 1, 2, 3, 4, 4, 5, 6, 7, 7, 8, 9, 10, 10, 11],
    [0, 1, 2, 2, 3, 4, 5, 6, 6, 7, 8, 9, 10, 10, 11, 12],
    [0, 1, 2, 3, 3, 4, 5, 6, 7, 8, 9, 10, 10, 11, 12, 13],
    [0, 1, 2, 3, 4, 5, 6, 7, 7, 8, 9, 10, 11, 12, 13, 14],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
];

/// Table 0 of Pro Tracker 3.3x - 3.4r.
const NOTES_PT_33_34R: [u16; 96] = [
    0xC21, 0xB73, 0xACE, 0xA33, 0x9A0, 0x916, 0x893, 0x818, 0x7A4, 0x736, 0x6CE, 0x66D, //
    0x610, 0x5B9, 0x567, 0x519, 0x4D0, 0x48B, 0x449, 0x40C, 0x3D2, 0x39B, 0x367, 0x336, //
    0x308, 0x2DC, 0x2B3, 0x28C, 0x268, 0x245, 0x224, 0x206, 0x1E9, 0x1CD, 0x1B3, 0x19B, //
    0x184, 0x16E, 0x159, 0x146, 0x134, 0x122, 0x112, 0x103, 0x0F4, 0x0E6, 0x0D9, 0x0CD, //
    0x0C2, 0x0B7, 0x0AC, 0x0A3, 0x09A, 0x091, 0x089, 0x081, 0x07A, 0x073, 0x06C, 0x066, //
    0x061, 0x05B, 0x056, 0x051, 0x04D, 0x048, 0x044, 0x040, 0x03D, 0x039, 0x036, 0x033, //
    0x030, 0x02D, 0x02B, 0x028, 0x026, 0x024, 0x022, 0x020, 0x01E, 0x01C, 0x01B, 0x019, //
    0x018, 0x016, 0x015, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E, 0x00D, 0x00C,
];

/// Table 0 of Pro Tracker 3.4x - 3.5x.
const NOTES_PT_34_35: [u16; 96] = [
    0xC22, 0xB73, 0xACF, 0xA33, 0x9A1, 0x917, 0x894, 0x819, 0x7A4, 0x737, 0x6CF, 0x66D, //
    0x611, 0x5BA, 0x567, 0x51A, 0x4D0, 0x48B, 0x44A, 0x40C, 0x3D2, 0x39B, 0x367, 0x337, //
    0x308, 0x2DD, 0x2B4, 0x28D, 0x268, 0x246, 0x225, 0x206, 0x1E9, 0x1CE, 0x1B4, 0x19B, //
    0x184, 0x16E, 0x15A, 0x146, 0x134, 0x123, 0x112, 0x103, 0x0F5, 0x0E7, 0x0DA, 0x0CE, //
    0x0C2, 0x0B7, 0x0AD, 0x0A3, 0x09A, 0x091, 0x089, 0x082, 0x07A, 0x073, 0x06D, 0x067, //
    0x061, 0x05C, 0x056, 0x052, 0x04D, 0x049, 0x045, 0x041, 0x03D, 0x03A, 0x036, 0x033, //
    0x031, 0x02E, 0x02B, 0x029, 0x027, 0x024, 0x022, 0x020, 0x01F, 0x01D, 0x01B, 0x01A, //
    0x018, 0x017, 0x016, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E, 0x00D, 0x00C,
];

/// Table 1 of Pro Tracker 3.3x - 3.5x (Sound Tracker).
const NOTES_ST: [u16; 96] = [
    0xEF8, 0xE10, 0xD60, 0xC80, 0xBD8, 0xB28, 0xA88, 0x9F0, 0x960, 0x8E0, 0x858, 0x7E0, //
    0x77C, 0x708, 0x6B0, 0x640, 0x5EC, 0x594, 0x544, 0x4F8, 0x4B0, 0x470, 0x42C, 0x3FD, //
    0x3BE, 0x384, 0x358, 0x320, 0x2F6, 0x2CA, 0x2A2, 0x27C, 0x258, 0x238, 0x216, 0x1F8, //
    0x1DF, 0x1C2, 0x1AC, 0x190, 0x17B, 0x165, 0x151, 0x13E, 0x12C, 0x11C, 0x10A, 0x0FC, //
    0x0EF, 0x0E1, 0x0D6, 0x0C8, 0x0BD, 0x0B2, 0x0A8, 0x09F, 0x096, 0x08E, 0x085, 0x07E, //
    0x077, 0x070, 0x06B, 0x064, 0x05E, 0x059, 0x054, 0x04F, 0x04B, 0x047, 0x042, 0x03F, //
    0x03B, 0x038, 0x035, 0x032, 0x02F, 0x02C, 0x02A, 0x027, 0x025, 0x023, 0x021, 0x01F, //
    0x01D, 0x01C, 0x01A, 0x019, 0x017, 0x016, 0x015, 0x013, 0x012, 0x011, 0x010, 0x00F,
];

/// Table 2 of Pro Tracker 3.4r (ASM).
const NOTES_ASM_34R: [u16; 96] = [
    0xD3E, 0xC80, 0xBCC, 0xB22, 0xA82, 0x9EC, 0x95C, 0x8D6, 0x858, 0x7E0, 0x76E, 0x704, //
    0x69F, 0x640, 0x5E6, 0x591, 0x541, 0x4F6, 0x4AE, 0x46B, 0x42C, 0x3F0, 0x3B7, 0x382, //
    0x34F, 0x320, 0x2F3, 0x2C8, 0x2A1, 0x27B, 0x257, 0x236, 0x216, 0x1F8, 0x1DC, 0x1C1, //
    0x1A8, 0x190, 0x179, 0x164, 0x150, 0x13D, 0x12C, 0x11B, 0x10B, 0x0FC, 0x0EE, 0x0E0, //
    0x0D4, 0x0C8, 0x0BD, 0x0B2, 0x0A8, 0x09F, 0x096, 0x08D, 0x085, 0x07E, 0x077, 0x070, //
    0x06A, 0x064, 0x05E, 0x059, 0x054, 0x050, 0x04B, 0x047, 0x043, 0x03F, 0x03C, 0x038, //
    0x035, 0x032, 0x02F, 0x02D, 0x02A, 0x028, 0x026, 0x024, 0x022, 0x020, 0x01E, 0x01D, //
    0x01B, 0x01A, 0x019, 0x018, 0x015, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E,
];

/// Table 2 of Pro Tracker 3.4x - 3.5x (ASM).
const NOTES_ASM_34_35: [u16; 96] = [
    0xD10, 0xC55, 0xBA4, 0xAFC, 0xA5F, 0x9CA, 0x93D, 0x8B8, 0x83B, 0x7C5, 0x755, 0x6EC, //
    0x688, 0x62A, 0x5D2, 0x57E, 0x52F, 0x4E5, 0x49E, 0x45C, 0x41D, 0x3E2, 0x3AB, 0x376, //
    0x344, 0x315, 0x2E9, 0x2BF, 0x298, 0x272, 0x24F, 0x22E, 0x20F, 0x1F1, 0x1D5, 0x1BB, //
    0x1A2, 0x18B, 0x174, 0x160, 0x14C, 0x139, 0x128, 0x117, 0x107, 0x0F9, 0x0EB, 0x0DD, //
    0x0D1, 0x0C5, 0x0BA, 0x0B0, 0x0A6, 0x09D, 0x094, 0x08C, 0x084, 0x07C, 0x075, 0x06F, //
    0x069, 0x063, 0x05D, 0x058, 0x053, 0x04E, 0x04A, 0x046, 0x042, 0x03E, 0x03B, 0x037, //
    0x034, 0x031, 0x02F, 0x02C, 0x029, 0x027, 0x025, 0x023, 0x021, 0x01F, 0x01D, 0x01C, //
    0x01A, 0x019, 0x017, 0x016, 0x015, 0x014, 0x012, 0x011, 0x010, 0x00F, 0x00E, 0x00D,
];

/// Table 3 of Pro Tracker 3.4r (Real sound).
const NOTES_REAL_34R: [u16; 96] = [
    0xCDA, 0xC22, 0xB73, 0xACF, 0xA33, 0x9A1, 0x917, 0x894, 0x819, 0x7A4, 0x737, 0x6CF, //
    0x66D, 0x611, 0x5BA, 0x567, 0x51A, 0x4D0, 0x48B, 0x44A, 0x40C, 0x3D2, 0x39B, 0x367, //
    0x337, 0x308, 0x2DD, 0x2B4, 0x28D, 0x268, 0x246, 0x225, 0x206, 0x1E9, 0x1CE, 0x1B4, //
    0x19B, 0x184, 0x16E, 0x15A, 0x146, 0x134, 0x123, 0x113, 0x103, 0x0F5, 0x0E7, 0x0DA, //
    0x0CE, 0x0C2, 0x0B7, 0x0AD, 0x0A3, 0x09A, 0x091, 0x089, 0x082, 0x07A, 0x073, 0x06D, //
    0x067, 0x061, 0x05C, 0x056, 0x052, 0x04D, 0x049, 0x045, 0x041, 0x03D, 0x03A, 0x036, //
    0x033, 0x031, 0x02E, 0x02B, 0x029, 0x027, 0x024, 0x022, 0x020, 0x01F, 0x01D, 0x01B, //
    0x01A, 0x018, 0x017, 0x016, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E, 0x00D,
];

/// Table 3 of Pro Tracker 3.4x - 3.5x (Real sound).
const NOTES_REAL_34_35: [u16; 96] = [
    0xCDA, 0xC22, 0xB73, 0xACF, 0xA33, 0x9A1, 0x917, 0x894, 0x819, 0x7A4, 0x737, 0x6CF, //
    0x66D, 0x611, 0x5BA, 0x567, 0x51A, 0x4D0, 0x48B, 0x44A, 0x40C, 0x3D2, 0x39B, 0x367, //
    0x337, 0x308, 0x2DD, 0x2B4, 0x28D, 0x268, 0x246, 0x225, 0x206, 0x1E9, 0x1CE, 0x1B4, //
    0x19B, 0x184, 0x16E, 0x15A, 0x146, 0x134, 0x123, 0x112, 0x103, 0x0F5, 0x0E7, 0x0DA, //
    0x0CE, 0x0C2, 0x0B7, 0x0AD, 0x0A3, 0x09A, 0x091, 0x089, 0x082, 0x07A, 0x073, 0x06D, //
    0x067, 0x061, 0x05C, 0x056, 0x052, 0x04D, 0x049, 0x045, 0x041, 0x03D, 0x03A, 0x036, //
    0x033, 0x031, 0x02E, 0x02B, 0x029, 0x027, 0x024, 0x022, 0x020, 0x01F, 0x01D, 0x01B, //
    0x01A, 0x018, 0x017, 0x016, 0x014, 0x013, 0x012, 0x011, 0x010, 0x00F, 0x00E, 0x00D,
];

/// Header offsets.
const VERSION_AT: usize = 13;
const TS_AT: usize = 98;
const TONE_TABLE_AT: usize = 99;
const DELAY_AT: usize = 100;
const LOOP_AT: usize = 102;
const PATTERNS_AT: usize = 103;
const SAMPLES_AT: usize = 105;
const ORNAMENTS_AT: usize = 169;
const POSITIONS_AT: usize = 201;
/// "Not TurboSound" in byte 98 (a space of the name field).
const NO_TS: u8 = 0x20;

#[derive(Debug, Clone, Default)]
struct Channel {
    address: u16,
    ornament: u16,
    sample: u16,
    ton: u16,
    loop_ornament: u8,
    ornament_length: u8,
    in_ornament: u8,
    loop_sample: u8,
    sample_length: u8,
    in_sample: u8,
    volume: u8,
    notes_to_skip: u8,
    note: u8,
    slide_to_note: u8,
    amplitude: u8,
    envelope: bool,
    enabled: bool,
    simple_gliss: bool,
    amplitude_sliding: i16,
    noise_sliding: i16,
    envelope_sliding: i16,
    ton_slide_count: i16,
    on_off: i16,
    on_off_delay: i16,
    off_on_delay: i16,
    ton_slide_delay: i16,
    ton_sliding: i16,
    ton_accumulator: i16,
    ton_slide_step: i16,
    ton_delta: i16,
    skip_counter: i8,
    /// A note started on this frame (for the channels view).
    struck: bool,
}

/// One AY chip's song: a module (or the TurboSound half of one) and its player state.
#[derive(Debug, Clone)]
pub struct Song {
    /// The module, padded to 64 KB: it addresses itself with 16-bit pointers.
    ram: Vec<u8>,
    version: u8,
    /// `NO_TS`, or the pattern count of a Vortex TurboSound module whose second chip this
    /// song is.
    ts: u8,
    positions: u8,
    // the player
    env_base: u16,
    env_slide: i16,
    env_slide_add: i16,
    env_delay_counter: i8,
    env_delay: i8,
    noise_base: u8,
    delay: u8,
    add_to_noise: u8,
    delay_counter: u8,
    position: u8,
    channels: [Channel; 3],
    /// The registers of the last frame (13: 0xFF = the envelope shape unchanged).
    pub regs: [u8; 14],
    /// The song came round to its loop position (one pass played).
    pub looped: bool,
    /// The row playing in its position; the next row is the first of one.
    row: usize,
    fresh: bool,
    /// The position and row that started on the last frame, if one did.
    pub started: Option<(usize, usize)>,
}

impl Song {
    /// A song from module bytes; `ts`: `NO_TS`, or the second chip of a Vortex
    /// TurboSound module (its byte 98). `None` if it is not a PT3 module.
    fn new(bytes: &[u8], ts: u8) -> Option<Self> {
        if bytes.len() <= POSITIONS_AT || bytes.len() > 65536 {
            return None;
        }
        let mut ram = bytes.to_vec();
        ram.resize(65536, 0);
        let version = match ram[VERSION_AT] {
            d @ b'0'..=b'9' => d - b'0',
            _ => 6,
        };
        // the positions up to their end marker (the header's count is not trusted)
        let positions = ram[POSITIONS_AT..bytes.len()]
            .iter()
            .position(|&p| p == 0xFF)?;
        if positions == 0 {
            return None;
        }
        let mut song = Self {
            ram,
            version,
            ts,
            positions: u8::try_from(positions.min(255)).unwrap_or(255),
            env_base: 0,
            env_slide: 0,
            env_slide_add: 0,
            env_delay_counter: 0,
            env_delay: 0,
            noise_base: 0,
            delay: 0,
            add_to_noise: 0,
            delay_counter: 0,
            position: 0,
            channels: Default::default(),
            regs: [0; 14],
            looped: false,
            row: 0,
            fresh: true,
            started: None,
        };
        song.restart();
        Some(song)
    }

    fn byte(&self, at: u16) -> u8 {
        self.ram[usize::from(at)]
    }

    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.ram[at & 0xFFFF], self.ram[(at + 1) & 0xFFFF]])
    }

    fn sample_ptr(&self, n: u8) -> u16 {
        self.word(SAMPLES_AT + 2 * usize::from(n & 31))
    }

    fn ornament_ptr(&self, n: u8) -> u16 {
        self.word(ORNAMENTS_AT + 2 * usize::from(n & 15))
    }

    /// The first pattern of position `at` (a Vortex TurboSound second chip counts its
    /// patterns from the other end).
    fn pattern_of(&self, at: u8) -> usize {
        let i = usize::from(self.ram[POSITIONS_AT + usize::from(at)]);
        if self.ts == NO_TS {
            i
        } else {
            (usize::from(self.ts) * 3).wrapping_sub(3).wrapping_sub(i)
        }
    }

    fn start_position(&mut self, at: u8) {
        let i = self.pattern_of(at);
        let base = usize::from(self.word(PATTERNS_AT));
        for (k, ch) in self.channels.iter_mut().enumerate() {
            let p = base.wrapping_add((i + k) * 2);
            ch.address = u16::from_le_bytes([self.ram[p & 0xFFFF], self.ram[(p + 1) & 0xFFFF]]);
        }
    }

    /// Back to the start of the song.
    pub fn restart(&mut self) {
        self.delay_counter = 1;
        self.delay = self.ram[DELAY_AT];
        self.noise_base = 0;
        self.add_to_noise = 0;
        self.env_slide = 0;
        self.env_delay_counter = 0;
        self.env_base = 0;
        self.position = 0;
        self.looped = false;
        self.row = 0;
        self.fresh = true;
        self.started = None;
        self.channels = Default::default();
        self.start_position(0);
        let (orn, smp) = (self.ornament_ptr(0), self.sample_ptr(1));
        let (orn_loop, orn_len) = (self.byte(orn), self.byte(orn.wrapping_add(1)));
        let (smp_loop, smp_len) = (self.byte(smp), self.byte(smp.wrapping_add(1)));
        for ch in &mut self.channels {
            ch.ornament = orn.wrapping_add(2);
            ch.loop_ornament = orn_loop;
            ch.ornament_length = orn_len;
            ch.sample = smp.wrapping_add(2);
            ch.loop_sample = smp_loop;
            ch.sample_length = smp_len;
            ch.volume = 15;
            ch.skip_counter = 1;
        }
    }

    fn note_freq(&self, j: u8) -> u16 {
        let j = usize::from(j.min(95));
        let old = self.version <= 3;
        match self.ram[TONE_TABLE_AT] {
            0 if old => NOTES_PT_33_34R[j],
            0 => NOTES_PT_34_35[j],
            1 => NOTES_ST[j],
            2 if old => NOTES_ASM_34R[j],
            2 => NOTES_ASM_34_35[j],
            _ if old => NOTES_REAL_34R[j],
            _ => NOTES_REAL_34_35[j],
        }
    }

    fn set_sample(&self, ch: &mut Channel, n: u8) {
        let p = self.sample_ptr(n);
        ch.loop_sample = self.byte(p);
        ch.sample_length = self.byte(p.wrapping_add(1));
        ch.sample = p.wrapping_add(2);
    }

    fn set_ornament(&self, ch: &mut Channel, n: u8) {
        let p = self.ornament_ptr(n);
        ch.loop_ornament = self.byte(p);
        ch.ornament_length = self.byte(p.wrapping_add(1));
        ch.ornament = p.wrapping_add(2);
        ch.in_ornament = 0;
    }

    /// Reads a channel's next row of the pattern.
    #[allow(clippy::too_many_lines)] // one command table, as the original
    fn interpret(&mut self, c: usize) {
        let mut ch = std::mem::take(&mut self.channels[c]);
        let (mut f1, mut f2, mut f3, mut f4, mut f5, mut f8, mut f9) =
            (0u8, 0u8, 0u8, 0u8, 0u8, 0u8, 0u8);
        let mut counter = 0u8;
        let pr_note = ch.note;
        let pr_sliding = ch.ton_sliding;
        // a malformed module must not loop for ever: a row is never this long
        for _ in 0..512 {
            let op = self.byte(ch.address);
            let mut quit = false;
            match op {
                0xF0..=0xFF => {
                    self.set_ornament(&mut ch, op - 0xF0);
                    ch.address = ch.address.wrapping_add(1);
                    let s = self.byte(ch.address) / 2;
                    self.set_sample(&mut ch, s);
                    ch.envelope = false;
                }
                0xD1..=0xEF => self.set_sample(&mut ch, op - 0xD0),
                0xD0 => quit = true,
                0xC1..=0xCF => ch.volume = op - 0xC0,
                0xC0 => {
                    ch.in_sample = 0;
                    ch.amplitude_sliding = 0;
                    ch.noise_sliding = 0;
                    ch.envelope_sliding = 0;
                    ch.in_ornament = 0;
                    ch.ton_slide_count = 0;
                    ch.ton_sliding = 0;
                    ch.ton_accumulator = 0;
                    ch.on_off = 0;
                    ch.enabled = false;
                    quit = true;
                }
                0xB2..=0xBF => {
                    ch.envelope = true;
                    self.regs[13] = op - 0xB1;
                    let hi = self.byte(ch.address.wrapping_add(1));
                    let lo = self.byte(ch.address.wrapping_add(2));
                    ch.address = ch.address.wrapping_add(2);
                    self.env_base = u16::from_be_bytes([hi, lo]);
                    ch.in_ornament = 0;
                    self.env_slide = 0;
                    self.env_delay_counter = 0;
                }
                0xB1 => {
                    ch.address = ch.address.wrapping_add(1);
                    ch.notes_to_skip = self.byte(ch.address);
                }
                0xB0 => {
                    ch.envelope = false;
                    ch.in_ornament = 0;
                }
                0x50..=0xAF => {
                    ch.note = op - 0x50;
                    ch.in_sample = 0;
                    ch.amplitude_sliding = 0;
                    ch.noise_sliding = 0;
                    ch.envelope_sliding = 0;
                    ch.in_ornament = 0;
                    ch.ton_slide_count = 0;
                    ch.ton_sliding = 0;
                    ch.ton_accumulator = 0;
                    ch.on_off = 0;
                    ch.enabled = true;
                    ch.struck = true;
                    quit = true;
                }
                0x40..=0x4F => self.set_ornament(&mut ch, op - 0x40),
                0x20..=0x3F => self.noise_base = op - 0x20,
                0x11..=0x1F => {
                    self.regs[13] = op - 0x10;
                    let hi = self.byte(ch.address.wrapping_add(1));
                    let lo = self.byte(ch.address.wrapping_add(2));
                    ch.address = ch.address.wrapping_add(3);
                    self.env_base = u16::from_be_bytes([hi, lo]);
                    self.env_slide = 0;
                    self.env_delay_counter = 0;
                    ch.envelope = true;
                    let s = self.byte(ch.address) / 2;
                    self.set_sample(&mut ch, s);
                    ch.in_ornament = 0;
                }
                0x10 => {
                    ch.envelope = false;
                    ch.address = ch.address.wrapping_add(1);
                    let s = self.byte(ch.address) / 2;
                    self.set_sample(&mut ch, s);
                    ch.in_ornament = 0;
                }
                9 => {
                    counter += 1;
                    f9 = counter;
                }
                8 => {
                    counter += 1;
                    f8 = counter;
                }
                5 => {
                    counter += 1;
                    f5 = counter;
                }
                4 => {
                    counter += 1;
                    f4 = counter;
                }
                3 => {
                    counter += 1;
                    f3 = counter;
                }
                2 => {
                    counter += 1;
                    f2 = counter;
                }
                1 => {
                    counter += 1;
                    f1 = counter;
                }
                _ => {}
            }
            ch.address = ch.address.wrapping_add(1);
            if quit {
                break;
            }
        }
        // the effects' parameters follow the row, the last command's first
        while counter > 0 {
            let at = ch.address;
            if counter == f1 {
                // glissando: delay, step
                ch.ton_slide_delay = i16::from(self.byte(at));
                ch.ton_slide_count = ch.ton_slide_delay;
                ch.ton_slide_step = self.word(usize::from(at.wrapping_add(1))).cast_signed();
                ch.simple_gliss = true;
                ch.on_off = 0;
                if ch.ton_slide_count == 0 && self.version >= 7 {
                    ch.ton_slide_count += 1;
                }
                ch.address = at.wrapping_add(3);
            } else if counter == f2 {
                // portamento: delay, (max, unused), step
                ch.simple_gliss = false;
                ch.on_off = 0;
                ch.ton_slide_delay = i16::from(self.byte(at));
                ch.ton_slide_count = ch.ton_slide_delay;
                ch.ton_slide_step = self
                    .word(usize::from(at.wrapping_add(3)))
                    .cast_signed()
                    .wrapping_abs();
                ch.ton_delta = self
                    .note_freq(ch.note)
                    .wrapping_sub(self.note_freq(pr_note))
                    .cast_signed();
                ch.slide_to_note = ch.note;
                ch.note = pr_note;
                if self.version >= 6 {
                    ch.ton_sliding = pr_sliding;
                }
                if ch.ton_delta.wrapping_sub(ch.ton_sliding) < 0 {
                    ch.ton_slide_step = ch.ton_slide_step.wrapping_neg();
                }
                ch.address = at.wrapping_add(5);
            } else if counter == f3 {
                ch.in_sample = self.byte(at);
                ch.address = at.wrapping_add(1);
            } else if counter == f4 {
                ch.in_ornament = self.byte(at);
                ch.address = at.wrapping_add(1);
            } else if counter == f5 {
                // on / off: on time, off time
                ch.on_off_delay = i16::from(self.byte(at));
                ch.off_on_delay = i16::from(self.byte(at.wrapping_add(1)));
                ch.on_off = ch.on_off_delay;
                ch.ton_slide_count = 0;
                ch.ton_sliding = 0;
                ch.address = at.wrapping_add(2);
            } else if counter == f8 {
                // envelope slide: delay, step
                self.env_delay = self.byte(at).cast_signed();
                self.env_delay_counter = self.env_delay;
                self.env_slide_add = self.word(usize::from(at.wrapping_add(1))).cast_signed();
                ch.address = at.wrapping_add(3);
            } else if counter == f9 {
                self.delay = self.byte(at);
                ch.address = at.wrapping_add(1);
            }
            counter -= 1;
        }
        ch.skip_counter = ch.notes_to_skip.cast_signed();
        self.channels[c] = ch;
    }

    /// A channel's registers for this frame: its tone, amplitude, mixer bits; adds to the
    /// envelope offset and sets the noise offset.
    fn change_registers(&mut self, c: usize, add_to_env: &mut i16, mixer: &mut u8) {
        let mut ch = std::mem::take(&mut self.channels[c]);
        if ch.enabled {
            let at = ch.sample.wrapping_add(u16::from(ch.in_sample) * 4);
            ch.ton = self
                .word(usize::from(at.wrapping_add(2)))
                .wrapping_add(ch.ton_accumulator.cast_unsigned());
            let b0 = self.byte(at);
            let b1 = self.byte(at.wrapping_add(1));
            if b1 & 0x40 != 0 {
                ch.ton_accumulator = ch.ton.cast_signed();
            }
            let offset = self
                .byte(ch.ornament.wrapping_add(u16::from(ch.in_ornament)))
                .cast_signed();
            let j = (i16::from(ch.note) + i16::from(offset)).clamp(0, 95);
            let w = self.note_freq(u8::try_from(j).unwrap_or(0));
            ch.ton = ch
                .ton
                .wrapping_add(ch.ton_sliding.cast_unsigned())
                .wrapping_add(w)
                & 0xFFF;
            if ch.ton_slide_count > 0 {
                ch.ton_slide_count -= 1;
                if ch.ton_slide_count == 0 {
                    ch.ton_sliding = ch.ton_sliding.wrapping_add(ch.ton_slide_step);
                    ch.ton_slide_count = ch.ton_slide_delay;
                    if !ch.simple_gliss
                        && ((ch.ton_slide_step < 0 && ch.ton_sliding <= ch.ton_delta)
                            || (ch.ton_slide_step >= 0 && ch.ton_sliding >= ch.ton_delta))
                    {
                        ch.note = ch.slide_to_note;
                        ch.ton_slide_count = 0;
                        ch.ton_sliding = 0;
                    }
                }
            }
            if b0 & 0x80 != 0 {
                if b0 & 0x40 != 0 {
                    if ch.amplitude_sliding < 15 {
                        ch.amplitude_sliding += 1;
                    }
                } else if ch.amplitude_sliding > -15 {
                    ch.amplitude_sliding -= 1;
                }
            }
            let amp = (i16::from(b1 & 15) + ch.amplitude_sliding).clamp(0, 15);
            let (v, a) = (
                usize::from(ch.volume & 15),
                usize::try_from(amp).unwrap_or(0),
            );
            ch.amplitude = if self.version <= 4 {
                VOLUME_33_34[v][a]
            } else {
                VOLUME_35[v][a]
            };
            if b0 & 1 == 0 && ch.envelope {
                ch.amplitude |= 0x10;
            }
            if b1 & 0x80 != 0 {
                // the envelope offset: 5 bits and a sign (Bulba's original, not the C
                // version's precedence)
                let base = if b0 & 0x20 != 0 {
                    ((b0 >> 1) | 0xF0).cast_signed()
                } else {
                    ((b0 >> 1) & 0x0F).cast_signed()
                };
                // the accumulation in 16 bits, as ZXTune (8 bits wrapped from -128 to 127)
                let j = i16::from(base).wrapping_add(ch.envelope_sliding);
                if b1 & 0x20 != 0 {
                    ch.envelope_sliding = j;
                }
                *add_to_env = add_to_env.wrapping_add(j);
            } else {
                self.add_to_noise = (b0 >> 1).wrapping_add(ch.noise_sliding as u8);
                if b1 & 0x20 != 0 {
                    ch.noise_sliding = i16::from(self.add_to_noise);
                }
            }
            *mixer |= (b1 >> 1) & 0x48;
            ch.in_sample = ch.in_sample.wrapping_add(1);
            if ch.in_sample >= ch.sample_length {
                ch.in_sample = ch.loop_sample;
            }
            ch.in_ornament = ch.in_ornament.wrapping_add(1);
            if ch.in_ornament >= ch.ornament_length {
                ch.in_ornament = ch.loop_ornament;
            }
        } else {
            ch.amplitude = 0;
        }
        *mixer >>= 1;
        if ch.on_off > 0 {
            ch.on_off -= 1;
            if ch.on_off == 0 {
                ch.enabled = !ch.enabled;
                ch.on_off = if ch.enabled {
                    ch.on_off_delay
                } else {
                    ch.off_on_delay
                };
            }
        }
        self.channels[c] = ch;
    }

    /// One frame: the registers (`regs`) for the next 1/50 s.
    pub fn tick(&mut self) {
        self.regs[13] = 0xFF;
        for ch in &mut self.channels {
            ch.struck = false;
        }
        self.started = None;
        self.delay_counter = self.delay_counter.wrapping_sub(1);
        if self.delay_counter == 0 {
            let a = &mut self.channels[0];
            a.skip_counter = a.skip_counter.wrapping_sub(1);
            if a.skip_counter == 0 {
                if self.byte(self.channels[0].address) == 0 {
                    self.fresh = true;
                    self.position = self.position.wrapping_add(1);
                    if self.position >= self.positions {
                        self.position = self.ram[LOOP_AT].min(self.positions - 1);
                        self.looped = true;
                    }
                    self.start_position(self.position);
                    self.noise_base = 0;
                }
                self.interpret(0);
            }
            // a new row: the first of a position, or the next
            self.row = if self.fresh { 0 } else { self.row + 1 };
            self.fresh = false;
            self.started = Some((usize::from(self.position), self.row));
            for c in 1..3 {
                let ch = &mut self.channels[c];
                ch.skip_counter = ch.skip_counter.wrapping_sub(1);
                if ch.skip_counter == 0 {
                    self.interpret(c);
                }
            }
            self.delay_counter = self.delay;
        }
        let (mut add_to_env, mut mixer) = (0i16, 0u8);
        for c in 0..3 {
            self.change_registers(c, &mut add_to_env, &mut mixer);
        }
        let [a, b, c] = [&self.channels[0], &self.channels[1], &self.channels[2]].map(|ch| ch.ton);
        self.regs[0..6].copy_from_slice(&[
            a as u8,
            (a >> 8) as u8,
            b as u8,
            (b >> 8) as u8,
            c as u8,
            (c >> 8) as u8,
        ]);
        self.regs[6] = self.noise_base.wrapping_add(self.add_to_noise) & 0x1F;
        self.regs[7] = mixer;
        for k in 0..3 {
            self.regs[8 + k] = self.channels[k].amplitude;
        }
        let env = self
            .env_base
            .wrapping_add(add_to_env.cast_unsigned())
            .wrapping_add(self.env_slide.cast_unsigned());
        self.regs[11] = env as u8;
        self.regs[12] = (env >> 8) as u8;
        if self.env_delay_counter > 0 {
            self.env_delay_counter -= 1;
            if self.env_delay_counter == 0 {
                self.env_delay_counter = self.env_delay;
                self.env_slide = self.env_slide.wrapping_add(self.env_slide_add);
            }
        }
    }

    /// The rows of every position as the pattern view shows them. The channels' streams
    /// are read as the player reads them (a skip count carried from one position to the
    /// next), only into cells instead of sound.
    pub fn positions(&self) -> crate::aypattern::Positions {
        use crate::aypattern::Row;
        let mut skip = [0u8; 3];
        let mut out = Vec::with_capacity(usize::from(self.positions));
        for p in 0..self.positions {
            let i = self.pattern_of(p);
            let base = usize::from(self.word(PATTERNS_AT));
            let mut at = [0u16; 3];
            for (k, a) in at.iter_mut().enumerate() {
                *a = self.word(base.wrapping_add((i + k) * 2));
            }
            let mut wait = [1u8; 3];
            let mut rows = Vec::new();
            'rows: while rows.len() < 256 {
                let mut row = Row::default();
                for c in 0..3 {
                    wait[c] = wait[c].wrapping_sub(1);
                    if wait[c] != 0 {
                        continue;
                    }
                    if c == 0 && self.byte(at[0]) == 0 {
                        break 'rows;
                    }
                    at[c] = self.view_event(at[c], &mut row, c, &mut skip[c]);
                    wait[c] = skip[c];
                }
                rows.push(row);
            }
            out.push(rows);
        }
        out
    }

    /// One event of a channel's stream (from `at`) into a row of the view; where the next
    /// begins. The commands as `interpret` takes them.
    fn view_event(
        &self,
        mut at: u16,
        row: &mut crate::aypattern::Row,
        c: usize,
        skip: &mut u8,
    ) -> u16 {
        use crate::aypattern::{ENV_OFF, OFF, slide};
        let period = |at: u16| u16::from_be_bytes([self.byte(at), self.byte(at.wrapping_add(1))]);
        let mut effects = Vec::new();
        for _ in 0..512 {
            let op = self.byte(at);
            let cell = &mut row.cells[c];
            let mut quit = false;
            match op {
                0xF0..=0xFF => {
                    cell.ornament = op - 0xF0 + 1;
                    at = at.wrapping_add(1);
                    cell.sample = self.byte(at) / 2 + 1;
                    cell.envelope = ENV_OFF;
                }
                0xD1..=0xEF => cell.sample = op - 0xD0 + 1,
                0xD0 => quit = true,
                0xC1..=0xCF => cell.volume = op - 0xC0,
                0xC0 => {
                    cell.note = OFF;
                    quit = true;
                }
                0xB2..=0xBF => {
                    cell.envelope = op - 0xB1;
                    row.env = Some(period(at.wrapping_add(1)));
                    at = at.wrapping_add(2);
                }
                0xB1 => {
                    at = at.wrapping_add(1);
                    *skip = self.byte(at);
                }
                0xB0 => cell.envelope = ENV_OFF,
                0x50..=0xAF => {
                    cell.note = op - 0x50 + 1;
                    quit = true;
                }
                0x40..=0x4F => cell.ornament = op - 0x40 + 1,
                0x20..=0x3F => row.noise = Some(op - 0x20),
                0x11..=0x1F => {
                    cell.envelope = op - 0x10;
                    row.env = Some(period(at.wrapping_add(1)));
                    at = at.wrapping_add(3);
                    cell.sample = self.byte(at) / 2 + 1;
                }
                0x10 => {
                    cell.envelope = ENV_OFF;
                    at = at.wrapping_add(1);
                    cell.sample = self.byte(at) / 2 + 1;
                }
                1..=5 | 8 | 9 => effects.push(op),
                _ => {}
            }
            at = at.wrapping_add(1);
            if quit {
                break;
            }
        }
        // the effects' parameters follow the row, the last command's first
        let cell = &mut row.cells[c];
        let word = |at: u16| i32::from(self.word(usize::from(at)).cast_signed());
        for &f in effects.iter().rev() {
            match f {
                1 => {
                    cell.delay = self.byte(at);
                    (cell.fx, cell.param) = slide(word(at.wrapping_add(1)));
                    at = at.wrapping_add(3);
                }
                2 => {
                    cell.fx = 3;
                    cell.delay = self.byte(at);
                    cell.param = slide(word(at.wrapping_add(3))).1;
                    at = at.wrapping_add(5);
                }
                3 | 4 => {
                    cell.fx = f + 1;
                    cell.param = self.byte(at);
                    at = at.wrapping_add(1);
                }
                5 => {
                    cell.fx = 6;
                    let (on, off) = (self.byte(at).min(15), self.byte(at.wrapping_add(1)).min(15));
                    cell.param = (on << 4) | off;
                    at = at.wrapping_add(2);
                }
                8 => {
                    cell.delay = self.byte(at);
                    let step = word(at.wrapping_add(1));
                    cell.fx = if step < 0 { 9 } else { 0xA };
                    cell.param = slide(step).1;
                    at = at.wrapping_add(3);
                }
                _ => {
                    cell.fx = 0xB;
                    cell.param = self.byte(at);
                    at = at.wrapping_add(1);
                }
            }
        }
        at
    }

    /// Whether a note started on channel `c` (0..3) on the last frame.
    pub fn struck(&self, c: usize) -> bool {
        self.channels.get(c).is_some_and(|ch| ch.struck)
    }
}

/// A PT3 file: one song per AY chip (two or three with TurboSound).
#[derive(Debug, Clone)]
pub struct Pt3 {
    pub songs: Vec<Song>,
}

fn is_pt3(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ProTracker 3") || bytes.starts_with(b"Vortex Tracker II")
}

impl Pt3 {
    /// Reads a PT3 module (with TurboSound if it has it); `None` if it is not one.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // TurboSound in one file: the modules one after another, their sizes in a footer
        // ".. type size type size 02TS" (16 bytes; 22 for three with 03TS)
        let footer = |at: usize| -> Option<usize> {
            let i = bytes.len().checked_sub(at)?;
            Some(usize::from(u16::from_le_bytes([
                *bytes.get(i)?,
                *bytes.get(i + 1)?,
            ])))
        };
        let parts: Vec<&[u8]> = if bytes.ends_with(b"02TS") {
            let (s1, s2) = (footer(12)?, footer(6)?);
            vec![bytes.get(..s1)?, bytes.get(s1..s1 + s2)?]
        } else if bytes.ends_with(b"03TS") {
            let (s0, s1, s2) = (footer(18)?, footer(12)?, footer(6)?);
            vec![
                bytes.get(..s0)?,
                bytes.get(s0..s0 + s1)?,
                bytes.get(s0 + s1..s0 + s1 + s2)?,
            ]
        } else {
            vec![bytes]
        };
        let mut songs = Vec::new();
        for part in parts {
            if !is_pt3(part) {
                return None;
            }
            songs.push(Song::new(part, NO_TS)?);
            // Vortex Tracker's TurboSound: the same module again for the second chip
            let ts = part.get(TS_AT).copied().unwrap_or(NO_TS);
            if ts != NO_TS && songs.len() < 3 {
                songs.push(Song::new(part, ts)?);
            }
        }
        Some(Self { songs })
    }

    /// The song's title and author from the first module's header, as written (spaces
    /// trimmed): "<title>" at 30..62, "<author>" at 66..98.
    pub fn title_author(bytes: &[u8]) -> (String, String) {
        let text = |r: std::ops::Range<usize>| {
            bytes
                .get(r)
                .map(|b| {
                    b.iter()
                        .map(|&c| {
                            if (0x20..0x7F).contains(&c) {
                                char::from(c)
                            } else {
                                ' '
                            }
                        })
                        .collect::<String>()
                        .trim()
                        .to_owned()
                })
                .unwrap_or_default()
        };
        (text(30..62), text(66..98))
    }

    /// Frames of one pass of the song (the first chip's: the others follow it).
    pub fn frames(&self) -> u64 {
        let Some(first) = self.songs.first() else {
            return 0;
        };
        let mut s = first.clone();
        s.restart();
        let mut n = 0u64;
        while !s.looped && n < MAX_FRAMES {
            s.tick();
            n += 1;
        }
        // the frame that came round is the next pass's first
        n.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junk_is_not_pt3() {
        assert!(Pt3::parse(b"").is_none());
        assert!(Pt3::parse(&[0u8; 1000]).is_none());
        // a header without a position list end
        let mut b = b"ProTracker 3.5 compilation of ".to_vec();
        b.resize(400, 0);
        assert!(Pt3::parse(&b).is_none());
    }

    #[test]
    fn titles() {
        let mut b = b"ProTracker 3.5 compilation of ".to_vec();
        b.extend_from_slice(format!("{:<32} by {:<32}", "Song", "Author").as_bytes());
        let (t, a) = Pt3::title_author(&b);
        assert_eq!((t.as_str(), a.as_str()), ("Song", "Author"));
    }
}
