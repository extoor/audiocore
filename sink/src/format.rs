//! What every output speaks of: the samples' formats, what a device takes, a device
//! listed, a busy device. The outputs themselves — `alsa` (Linux), `coreaudio` (macOS),
//! `wasapi` (Windows) — are the module `hw`, one of them for the system built for.

/// Sample formats of the bytes the device is given (ALSA's names; macOS and Windows take
/// the PCM ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    S16Le,
    /// 24 bits in the low three bytes of four.
    S24Le,
    S32Le,
    /// 24 bits in three bytes.
    S24_3Le,
    DsdU8,
    DsdU16Le,
    DsdU32Le,
    DsdU16Be,
    DsdU32Be,
}

impl Format {
    pub const ALL: [Self; 9] = [
        Self::S16Le,
        Self::S24Le,
        Self::S32Le,
        Self::S24_3Le,
        Self::DsdU8,
        Self::DsdU16Le,
        Self::DsdU32Le,
        Self::DsdU16Be,
        Self::DsdU32Be,
    ];

    /// Bytes of one channel's sample.
    pub fn bytes(self) -> usize {
        match self {
            Self::DsdU8 => 1,
            Self::S16Le | Self::DsdU16Le | Self::DsdU16Be => 2,
            Self::S24_3Le => 3,
            Self::S24Le | Self::S32Le | Self::DsdU32Le | Self::DsdU32Be => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::S16Le => "S16_LE",
            Self::S24Le => "S24_LE",
            Self::S32Le => "S32_LE",
            Self::S24_3Le => "S24_3LE",
            Self::DsdU8 => "DSD_U8",
            Self::DsdU16Le => "DSD_U16_LE",
            Self::DsdU32Le => "DSD_U32_LE",
            Self::DsdU16Be => "DSD_U16_BE",
            Self::DsdU32Be => "DSD_U32_BE",
        }
    }

    /// An integer PCM format's bits (`None`: DSD), left-aligned in its bytes (S24_LE is
    /// not: it is ALSA's only, the other outputs don't take it).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn pcm_bits(self) -> Option<u32> {
        match self {
            Self::S16Le => Some(16),
            Self::S24_3Le => Some(24),
            Self::S32Le => Some(32),
            _ => None,
        }
    }
}

/// What a device takes: its formats, channels and rates (the rate range, and of a list
/// of common rates those it takes for the format).
pub struct Caps {
    pub formats: Vec<Format>,
    pub channels: (u32, u32),
    pub rates: (u32, u32),
}

/// A playback device of the system.
pub struct Listed {
    /// What `--device` takes to name it exactly.
    pub spec: String,
    /// Its name for people.
    pub name: String,
    /// On USB.
    pub usb: bool,
    /// The system's default output.
    pub default: bool,
}

/// The device is held by another program (its name and pid, when the system tells).
#[derive(Debug)]
pub struct Busy(pub Option<String>);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match &self.0 {
            Some(who) => write!(f, "ЦАП занят: {who}"),
            None => write!(f, "ЦАП занят другой программой"),
        }
    }
}

impl std::error::Error for Busy {}

/// The device is there and taken, and does not run: only its plug helps as a rule.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug)]
pub struct Stuck(pub String);

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Stuck {}
