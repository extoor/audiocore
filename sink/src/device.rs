//! What a device is opened with for a stream: PCM at the source's own rate and never
//! narrower than its samples, DSD native or as DoP — never resampled.

use crate::format::Format;
use crate::hw;
use crate::stream::Kind;
use anyhow::{Result, bail};

/// `--device` when none is named: found anew at each opening — a USB output (a DAC
/// plugged in later is taken), else the system's default.
pub const AUTO: &str = "auto";

/// `--device` → the device's path: `auto` — the first USB output, else the system's
/// default; anything else — as the output names it (`hw::device_path`).
pub fn path(spec: &str) -> Result<String> {
    if spec != AUTO {
        return hw::device_path(spec);
    }
    match hw::list().into_iter().find(|l| l.usb) {
        Some(l) => hw::device_path(&l.spec),
        None => hw::device_path(hw::DEFAULT),
    }
}

/// The device's buffer and its periods.
pub const BUFFER_US: u32 = 500_000;
pub const PERIOD_US: u32 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DsdMode {
    Native,
    Dop,
    /// Native when the device takes it, else DoP.
    Auto,
}

impl DsdMode {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "native" => Self::Native,
            "dop" => Self::Dop,
            "auto" => Self::Auto,
            m => bail!("--dsd: native, dop или auto, не «{m}»"),
        })
    }
}

/// How the device is opened (two channels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Out {
    pub format: Format,
    /// Frames a second of the device.
    pub rate: u32,
    /// DSD in PCM frames (DoP).
    pub dop: bool,
}

impl Out {
    /// For the log and the player's "Out:" line.
    pub fn describe(&self) -> String {
        format!(
            "{} {} Гц{}",
            self.format.name(),
            self.rate,
            if self.dop { " DoP" } else { "" }
        )
    }
}

const NATIVE: [Format; 5] = [
    Format::DsdU32Be,
    Format::DsdU32Le,
    Format::DsdU16Be,
    Format::DsdU16Le,
    Format::DsdU8,
];
const DOP: [Format; 3] = [Format::S32Le, Format::S24Le, Format::S24_3Le];

/// The device's frame rate for DSD at `dsd_rate` in `format`.
pub fn dsd_device_rate(dsd_rate: u32, format: Format, dop: bool) -> u32 {
    if dop {
        dsd_rate / 16
    } else {
        dsd_rate / 8 / format.bytes() as u32
    }
}

/// PCM formats for a source of `bits` (0: lossy or floating point), best first: never
/// narrower than the source.
pub fn pcm_formats(bits: u32) -> Vec<Format> {
    let mut v = vec![Format::S32Le];
    if bits <= 24 {
        v.extend([Format::S24Le, Format::S24_3Le]);
    }
    if bits <= 16 {
        v.push(Format::S16Le);
    }
    v
}

/// What the device at `path` is opened with for `kind` (it is asked: it must be free).
pub fn choose(path: &str, kind: Kind, mode: DsdMode) -> Result<Out> {
    match kind {
        Kind::Pcm { rate, bits } => {
            let formats = pcm_formats(bits);
            let Some((format, rate)) = pick(path, &formats, |_| rate)? else {
                let names: Vec<&str> = formats.iter().map(|f| f.name()).collect();
                bail!(
                    "{path}: не принимает ни один из {} на {rate} Гц (без пересчёта не играем)",
                    names.join(", ")
                );
            };
            Ok(Out {
                format,
                rate,
                dop: false,
            })
        }
        Kind::Dsd { rate, .. } => {
            if mode != DsdMode::Dop
                && let Some((format, r)) = pick(path, &NATIVE, |f| dsd_device_rate(rate, f, false))?
            {
                return Ok(Out {
                    format,
                    rate: r,
                    dop: false,
                });
            }
            if mode != DsdMode::Native
                && let Some((format, r)) = pick(path, &DOP, |f| dsd_device_rate(rate, f, true))?
            {
                return Ok(Out {
                    format,
                    rate: r,
                    dop: true,
                });
            }
            bail!(
                "{path}: не принимает DSD{} ни native, ни DoP",
                rate / 44_100
            )
        }
    }
}

/// Without a device (a dump): the widest PCM format, DSD_U32_BE or S32_LE DoP.
pub fn assume(kind: Kind, mode: DsdMode) -> Out {
    match kind {
        Kind::Pcm { rate, .. } => Out {
            format: Format::S32Le,
            rate,
            dop: false,
        },
        Kind::Dsd { rate, .. } => {
            let dop = mode == DsdMode::Dop;
            let format = if dop { Format::S32Le } else { Format::DsdU32Be };
            Out {
                format,
                rate: dsd_device_rate(rate, format, dop),
                dop,
            }
        }
    }
}

/// `format` named by the user, for `kind`.
pub fn forced(kind: Kind, format: Format) -> Out {
    match kind {
        Kind::Pcm { rate, .. } => Out {
            format,
            rate,
            dop: false,
        },
        Kind::Dsd { rate, .. } => {
            let dop = !format.name().starts_with("DSD");
            Out {
                format,
                rate: dsd_device_rate(rate, format, dop),
                dop,
            }
        }
    }
}

/// Opens the device for `out`.
pub fn open(path: &str, out: Out) -> Result<hw::Pcm> {
    hw::Pcm::open(path, out.format, 2, out.rate, BUFFER_US, PERIOD_US)
}

/// The first of `formats` the device takes at its rate (`rate(format)`); an error: the
/// device could not be asked (busy, gone).
fn pick(
    path: &str,
    formats: &[Format],
    rate: impl Fn(Format) -> u32,
) -> Result<Option<(Format, u32)>> {
    for &f in formats {
        let r = rate(f);
        if hw::takes(path, f, 2, r)? {
            return Ok(Some((f, r)));
        }
    }
    Ok(None)
}
