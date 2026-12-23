//! What a device is opened with for a stream: PCM at the source's own rate and never
//! narrower than its samples — bit for bit; a rate the device does not take at all is
//! resampled (`Resample::Auto`: not bit for bit, and said so) or refused (`Never`); DSD
//! native, as DoP, or (the device takes neither at the stream's rate, or the listener said
//! so) made PCM by the engine's filters.

use crate::format::{Format, Listed};
use crate::hw;
use crate::stream::Kind;
use anyhow::{Context, Result, bail};
pub use audiocore::dsd::Filter;
pub use audiocore::resample::Quality;

/// `--device` when none is named: found anew at each opening — a USB output (a DAC
/// plugged in later is taken), else the system's default.
pub const AUTO: &str = "auto";

/// `--device` → the device's path: `auto` — a USB output (`auto_of`), else the system's
/// default; anything else — as the output names it (`hw::device_path`).
pub fn path(spec: &str) -> Result<String> {
    if spec != AUTO {
        return hw::device_path(spec);
    }
    auto(None)
}

/// The path `auto` finds, but never `skip` (a device that does not run).
pub fn auto(skip: Option<&str>) -> Result<String> {
    let mut list = hw::list();
    if let Some(skip) = skip {
        list.retain(|l| !is(l, skip));
        // the system's default may be the very one
        if !list.iter().any(|l| l.usb || l.default) {
            return list
                .first()
                .context("другого выхода нет")
                .and_then(|l| hw::device_path(&l.spec));
        }
    }
    let found = match auto_of(&list) {
        Some(l) => hw::device_path(&l.spec),
        // the system's default: none while we hold it (CoreAudio's hog mode leaves the
        // system without a default output) — then the one auto took before, if it is there
        None => hw::device_path(hw::DEFAULT).or_else(|e| {
            last_auto()
                .filter(|p| list.iter().any(|l| is(l, p)))
                .ok_or(e)
        }),
    };
    if let Ok(p) = &found {
        *LAST_AUTO
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(p.clone());
    }
    found
}

/// What `auto` was last found to be (see `path`).
static LAST_AUTO: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn last_auto() -> Option<String> {
    LAST_AUTO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// What `auto` plays on: the system's default output if it is USB (a computer with a
/// DAC and another USB audio device — a headset, a USB S/PDIF of the board — has the DAC
/// as its default), else the first USB output; none — `None` (then the system's default).
pub fn auto_of(list: &[Listed]) -> Option<&Listed> {
    list.iter()
        .find(|l| l.usb && l.default)
        .or_else(|| list.iter().find(|l| l.usb))
}

/// Whether `l` is what the output at `path` is listed as.
pub fn is(l: &Listed, path: &str) -> bool {
    hw::device_path(&l.spec).is_ok_and(|p| p == path)
}

/// The output `auto` plays on now (its path), while it is open: `auto_of` may say another
/// one meanwhile.
static AUTO_NOW: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn auto_plays(path: Option<String>) {
    *AUTO_NOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = path;
}

pub fn auto_now() -> Option<String> {
    AUTO_NOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The device's buffer and its periods.
pub const BUFFER_US: u32 = 500_000;
pub const PERIOD_US: u32 = 10_000;

/// How DSD goes out. Native and DoP fall back to PCM for a rate the device does not take
/// that way: DSD always plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DsdMode {
    Native,
    Dop,
    /// PCM (88.2 or 96 kHz, 44.1 or 48 if the device takes no more): not bit for bit.
    Pcm,
    /// Native when the device takes it, else DoP, else PCM.
    Auto,
}

impl DsdMode {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "native" => Self::Native,
            "dop" => Self::Dop,
            "pcm" | "off" => Self::Pcm,
            "auto" => Self::Auto,
            m => bail!("--dsd: native, dop, pcm или auto, не «{m}»"),
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Dop => "dop",
            Self::Pcm => "pcm",
            Self::Auto => "auto",
        }
    }
}

/// How DSD goes out: the mode, and the rate DSD made PCM is made at — the stream's (88.2
/// or 96 kHz) times `up` (1, 2, 4, 8, 16), 0: the highest of them the device takes — and
/// the filter making it (the top of the band: sharp or soft, linear or minimum phase,
/// normal or wide — `audiocore::dsd::Filter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DsdWay {
    pub mode: DsdMode,
    pub up: u32,
    pub filter: Filter,
}

impl DsdWay {
    /// `--dsd-filter`: words with `-` between — `sharp` or `soft`, `linear` or `minimum`,
    /// `normal` or `wide` (`wide-soft-minimum`).
    pub fn parse_filter(s: &str) -> Result<Filter> {
        Filter::parse(s).with_context(|| {
            format!(
                "--dsd-filter: слова через «-» — sharp или soft, linear или minimum, normal или wide \
                 (например wide-soft-minimum), не «{s}»"
            )
        })
    }

    /// `--dsd-rate`: 88.2, 176.4, 352.8, 705.6, 1411.2 (kHz; the 48 kHz family's DSD at the
    /// same multiple: 96 … 1536) or max.
    pub fn parse_up(s: &str) -> Result<u32> {
        Ok(match s {
            "max" => 0,
            "88.2" => 1,
            "176.4" => 2,
            "352.8" => 4,
            "705.6" => 8,
            "1411.2" => 16,
            r => bail!("--dsd-rate: 88.2, 176.4, 352.8, 705.6, 1411.2 или max, не «{r}»"),
        })
    }

    /// `up` as the controller says it (`rate` of `dsd`): 1, 2, 4, 8, 16 or 0.
    pub fn up_ok(up: u32) -> bool {
        matches!(up, 0 | 1 | 2 | 4 | 8 | 16)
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
    /// DSD made PCM: its rate (bits a second a channel); 0 — not.
    pub dsd: u32,
    /// The filter making it PCM (sharp when it is not made PCM).
    pub filter: Filter,
    /// PCM resampled: the stream's own rate (`rate` is the device's) and how well; `None`
    /// — not.
    pub from: Option<(u32, Quality)>,
}

/// A PCM rate the device does not take: resampled to one it takes (a Bluetooth speaker
/// takes 44.1 kHz alone) with the engine's resampler at this quality (the best by
/// default), or not played (`Never`: bit for bit only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resample {
    With(Quality),
    Never,
}

impl Default for Resample {
    fn default() -> Self {
        Self::With(Quality::Best)
    }
}

impl Resample {
    /// `best`, `high`, `fast` or `never`.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "never" | "off" => Ok(Self::Never),
            q => Quality::parse(q)
                .map(Self::With)
                .with_context(|| format!("--resample: best, high, fast или never, не «{q}»")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::With(q) => q.name(),
            Self::Never => "never",
        }
    }
}

/// What a quality is, for the log and the tray's menu: "170 дБ, полоса 95%".
pub fn quality_words(q: Quality) -> String {
    let (db, pass) = q.figures();
    format!("{db:.0} дБ, полоса {:.0}%", pass * 100.0)
}

/// The rates a resampled stream may go out at.
const RESAMPLE_RATES: [u32; 10] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 32_000, 24_000, 22_050, 16_000,
];

/// The rates to resample `rate` to, best first: the nearest above it (nothing of the band
/// lost), then the nearest below.
fn resample_rates(rate: u32) -> Vec<u32> {
    let mut up: Vec<u32> = RESAMPLE_RATES.into_iter().filter(|&r| r > rate).collect();
    up.sort_unstable();
    let mut down: Vec<u32> = RESAMPLE_RATES.into_iter().filter(|&r| r < rate).collect();
    down.sort_unstable_by(|a, b| b.cmp(a));
    up.extend(down);
    up
}

impl Out {
    /// For the log and the player's "Out:" line.
    pub fn describe(&self) -> String {
        let how = if self.dop {
            " DoP".to_string()
        } else if self.dsd > 0 {
            format!(
                " из DSD{}, фильтр {}",
                self.dsd / 44_100,
                self.filter.name()
            )
        } else {
            String::new()
        };
        let how = match self.from {
            Some((from, q)) => format!(
                "{how}, пересчёт из {from} Гц ({}, {}) — не бит в бит",
                q.name(),
                quality_words(q)
            ),
            None => how,
        };
        format!("{} {} Гц{how}", self.format.name(), self.rate)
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
pub fn choose(path: &str, kind: Kind, way: DsdWay, resample: Resample) -> Result<Out> {
    let mode = way.mode;
    match kind {
        Kind::Pcm { rate, bits } => {
            let formats = pcm_formats(bits);
            let Some((format, rate)) = pick(path, &formats, |_| rate)? else {
                let names: Vec<&str> = formats.iter().map(|f| f.name()).collect();
                let Resample::With(quality) = resample else {
                    bail!(
                        "{path}: не принимает ни один из {} на {rate} Гц (пересчёт частоты выключен)",
                        names.join(", ")
                    );
                };
                // resampled: any width the device takes (the engine's float is no source's
                // integers any more)
                let all = pcm_formats(0);
                for to in resample_rates(rate) {
                    if let Some((format, to)) = pick(path, &all, |_| to)? {
                        return Ok(Out {
                            format,
                            rate: to,
                            dop: false,
                            dsd: 0,
                            from: Some((rate, quality)),
                            filter: Filter::default(),
                        });
                    }
                }
                bail!(
                    "{path}: не принимает ни один из {} на {rate} Гц, и ни одну частоту для пересчёта",
                    names.join(", ")
                );
            };
            Ok(Out {
                format,
                rate,
                dop: false,
                dsd: 0,
                from: None,
                filter: Filter::default(),
            })
        }
        Kind::Dsd { rate, .. } => {
            if matches!(mode, DsdMode::Native | DsdMode::Auto)
                && let Some((format, r)) = pick(path, &NATIVE, |f| dsd_device_rate(rate, f, false))?
            {
                return Ok(Out {
                    format,
                    rate: r,
                    dop: false,
                    dsd: 0,
                    from: None,
                    filter: Filter::default(),
                });
            }
            if matches!(mode, DsdMode::Dop | DsdMode::Auto)
                && let Some((format, r)) = pick_dop(path, |f| dsd_device_rate(rate, f, true))?
            {
                return Ok(Out {
                    format,
                    rate: r,
                    dop: true,
                    dsd: 0,
                    from: None,
                    filter: Filter::default(),
                });
            }
            for r in pcm_rates(rate, way.up) {
                if let Some((format, r)) = pick(path, &DSD_PCM, |_| r)? {
                    return Ok(Out {
                        format,
                        rate: r,
                        dop: false,
                        dsd: rate,
                        from: None,
                        filter: way.filter.at(rate, r),
                    });
                }
            }
            bail!(
                "{path}: не принимает DSD{} ни native, ни DoP, ни PCM 24 бит на {} Гц",
                rate / 44_100,
                pcm_rates(rate, 1)[0]
            )
        }
    }
}

/// DSD made PCM: 24 bits (the filters' noise is far below), never 16.
const DSD_PCM: [Format; 3] = [Format::S32Le, Format::S24Le, Format::S24_3Le];

/// The stream's own PCM rate for DSD at `dsd_rate`: 88.2 kHz (96 for the 48 kHz family).
pub fn pcm_base(dsd_rate: u32) -> u32 {
    let mut r = dsd_rate / 8;
    while r > 100_000 && r.is_multiple_of(2) {
        r /= 2;
    }
    r
}

/// The rates DSD at `dsd_rate` is made PCM at, best first (`audiocore::dsd::RawPcm::at`):
/// the stream's own times `up` (0: times 16), then each lower multiple down to the stream's,
/// then that halved — a device that does not take the rate asked gets the next below.
pub fn pcm_rates(dsd_rate: u32, up: u32) -> Vec<u32> {
    let base = pcm_base(dsd_rate);
    let top = if up == 0 { 16 } else { up.min(16) };
    let mut v: Vec<u32> = [16, 8, 4, 2, 1]
        .into_iter()
        .filter(|&k| k <= top)
        .map(|k| base * k)
        .collect();
    v.push(base / 2);
    v
}

/// The multiples of the 44.1 kHz family's 88.2 kHz (1, 2, 4, 8, 16) the output at `path`
/// takes in 24 bits or more: what DSD made PCM can be made at there, for the player to offer.
pub fn pcm_ups(path: &str) -> Result<Vec<u32>> {
    let mut v = Vec::new();
    for k in [1u32, 2, 4, 8, 16] {
        if pick(path, &DSD_PCM, |_| 88_200 * k)?.is_some() {
            v.push(k);
        }
    }
    Ok(v)
}

/// The DSD modes the output at `path` can do, for the player to offer: `native` (a DSD
/// format at DSD64's rate), `dop` (24 bits in PCM at 176.4 kHz) and `pcm` (always; DSD
/// becomes PCM anyway when a rate is not taken). An error: it could not be asked (busy).
pub fn modes(path: &str) -> Result<Vec<DsdMode>> {
    const DSD64: u32 = 2_822_400;
    let mut v = Vec::new();
    if pick(path, &NATIVE, |f| dsd_device_rate(DSD64, f, false))?.is_some() {
        v.push(DsdMode::Native);
    }
    if pick_dop(path, |f| dsd_device_rate(DSD64, f, true))?.is_some() {
        v.push(DsdMode::Dop);
    }
    v.push(DsdMode::Pcm);
    Ok(v)
}

/// Without a device (a dump): the widest PCM format, DSD_U32_BE or S32_LE DoP; PCM at
/// `dump_rate` if one is named and it is not the stream's (resampled, as for a device that
/// takes that rate alone — `--dump-rate`, a check).
pub fn assume(kind: Kind, way: DsdWay, dump_rate: Option<u32>, resample: Resample) -> Result<Out> {
    let mode = way.mode;
    Ok(match kind {
        Kind::Pcm { rate, .. } => Out {
            format: Format::S32Le,
            rate: dump_rate.unwrap_or(rate),
            dop: false,
            dsd: 0,
            from: match (resample, dump_rate) {
                (_, None) => None,
                (_, Some(r)) if r == rate => None,
                (Resample::With(q), Some(_)) => Some((rate, q)),
                (Resample::Never, Some(r)) => {
                    bail!("файл — {r} Гц, звук — {rate} Гц (пересчёт частоты выключен)")
                }
            },
            filter: Filter::default(),
        },
        Kind::Dsd { rate, .. } if mode == DsdMode::Pcm => Out {
            format: Format::S32Le,
            rate: pcm_rates(rate, way.up.max(1))[0],
            dop: false,
            dsd: rate,
            from: None,
            filter: way.filter.at(rate, pcm_rates(rate, way.up.max(1))[0]),
        },
        Kind::Dsd { rate, .. } => {
            let dop = mode == DsdMode::Dop;
            let format = if dop { Format::S32Le } else { Format::DsdU32Be };
            Out {
                format,
                rate: dsd_device_rate(rate, format, dop),
                dop,
                dsd: 0,
                from: None,
                filter: Filter::default(),
            }
        }
    })
}

/// `format` named by the user, for `kind`.
pub fn forced(kind: Kind, format: Format) -> Out {
    match kind {
        Kind::Pcm { rate, .. } => Out {
            format,
            rate,
            dop: false,
            dsd: 0,
            from: None,
            filter: Filter::default(),
        },
        Kind::Dsd { rate, .. } => {
            let dop = !format.name().starts_with("DSD");
            Out {
                format,
                rate: dsd_device_rate(rate, format, dop),
                dop,
                dsd: 0,
                from: None,
                filter: Filter::default(),
            }
        }
    }
}

/// Opens the device for `out`.
pub fn open(path: &str, out: Out) -> Result<hw::Pcm> {
    hw::Pcm::open(path, out.format, 2, out.rate, BUFFER_US, PERIOD_US)
}

/// `pick` of a DoP format: only one whose samples reach the device as integers.
fn pick_dop(path: &str, rate: impl Fn(Format) -> u32) -> Result<Option<(Format, u32)>> {
    for f in DOP {
        let r = rate(f);
        if hw::exact(path, f, r)? {
            return Ok(Some((f, r)));
        }
    }
    Ok(None)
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

#[cfg(test)]
mod resample_tests {
    use super::resample_rates;

    #[test]
    fn nearest_above_first() {
        assert_eq!(&resample_rates(48_000)[..3], &[88_200, 96_000, 176_400]);
        assert_eq!(resample_rates(48_000)[4..6], [44_100, 32_000]);
        assert_eq!(resample_rates(44_100)[0], 48_000);
        assert_eq!(resample_rates(384_000)[0], 192_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(spec: &str, usb: bool, default: bool) -> Listed {
        Listed {
            spec: spec.into(),
            name: spec.into(),
            usb,
            default,
        }
    }

    #[test]
    fn auto_takes_the_default_usb_output_first() {
        // a board's USB S/PDIF listed before the DAC that is the system's default
        let list = [
            out("hdmi", false, false),
            out("spdif", true, false),
            out("dac", true, true),
        ];
        assert_eq!(auto_of(&list).map(|l| l.spec.as_str()), Some("dac"));
        // the default not USB: the first USB output
        let list = [
            out("speakers", false, true),
            out("spdif", true, false),
            out("dac", true, false),
        ];
        assert_eq!(auto_of(&list).map(|l| l.spec.as_str()), Some("spdif"));
        // no USB: none (the system's default)
        assert!(auto_of(&[out("speakers", false, true)]).is_none());
    }
}
