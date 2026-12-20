//! Log lines of the site's programs (podscan, sitegen, siteapp, gopherd), one format:
//!
//! ```text
//! 2026-12-07 21:15:03 UTC  ·  скан media: /media
//! 2026-12-07 21:15:04 UTC  !  media/KissFM: пропущено не-аудио: 1
//! 2026-12-07 21:15:19 UTC  ✗  Audius: тренды: таймаут
//! ```
//!
//! Time in UTC (said: ` UTC` after it), `·` — news, `!` — a warning, `✗` — an error, `-` — detail (`debug!`, only
//! when the level is `debug`: `set_level`). To stderr, one write per line (lines of
//! different threads don't mix). Coloured with ANSI codes (the time dim,
//! the sign and a warning's or an error's text in their colour); `NO_COLOR` set to
//! anything not empty turns the colours off (<https://no-color.org>).

#![forbid(unsafe_code)]

use std::fmt;
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// What a line is, the least important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl std::str::FromStr for Level {
    type Err = String;

    /// `debug`, `info`, `warn` or `error`.
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "debug" => Ok(Level::Debug),
            "info" => Ok(Level::Info),
            "warn" | "warning" => Ok(Level::Warn),
            "error" => Ok(Level::Error),
            _ => Err(format!(
                "уровень журнала {s:?}: debug, info, warn или error"
            )),
        }
    }
}

/// The least important level written (`Info` unless set).
static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

/// Lines below `level` are not written.
pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

/// Whether a line of `level` is written.
pub fn enabled(level: Level) -> bool {
    level as u8 >= LEVEL.load(Ordering::Relaxed)
}

impl Level {
    fn sign(self) -> char {
        match self {
            Level::Debug => '-',
            Level::Info => '·',
            Level::Warn => '!',
            Level::Error => '✗',
        }
    }

    /// The sign's colour, and the text's (none: the terminal's own).
    fn colours(self) -> (&'static str, Option<&'static str>) {
        match self {
            Level::Debug => (DIM, Some(DIM)),
            Level::Info => ("\x1b[36m", None),
            Level::Warn => ("\x1b[1;33m", Some("\x1b[33m")),
            Level::Error => ("\x1b[1;31m", Some("\x1b[31m")),
        }
    }
}

const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar
/// (H. Hinnant's `civil_from_days`).
pub fn civil_date(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(m <= 2), m, d)
}

/// Unix seconds → `YYYY-MM-DD HH:MM:SS UTC`: the zone said, so the time is not read as
/// someone's local one.
pub fn stamp(secs: u64) -> String {
    let (y, m, d) = civil_date(secs / 86_400);
    let t = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

/// One line, without the newline.
pub fn line(level: Level, secs: u64, msg: &str, colour: bool) -> String {
    let (time, sign) = (stamp(secs), level.sign());
    if !colour {
        return format!("{time}  {sign}  {msg}");
    }
    let (sc, tc) = level.colours();
    match tc {
        Some(tc) => format!("{DIM}{time}{RESET}  {sc}{sign}{RESET}  {tc}{msg}{RESET}"),
        None => format!("{DIM}{time}{RESET}  {sc}{sign}{RESET}  {msg}"),
    }
}

fn colour() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()))
}

/// Writes a line to stderr (the macros call it).
pub fn write(level: Level, args: fmt::Arguments<'_>) {
    if !enabled(level) {
        return;
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut text = line(level, secs, &args.to_string(), colour());
    text.push('\n');
    // nowhere to report a failed log write
    let _ = std::io::stderr().lock().write_all(text.as_bytes());
}

/// Detail: `- …`, only at the `debug` level (the message is not even formatted otherwise).
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => {
        if $crate::enabled($crate::Level::Debug) {
            $crate::write($crate::Level::Debug, format_args!($($arg)*))
        }
    };
}

/// News: `· …`.
#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::write($crate::Level::Info, format_args!($($arg)*)) };
}

/// A warning: `! …`.
#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => { $crate::write($crate::Level::Warn, format_args!($($arg)*)) };
}

/// An error: `✗ …`.
#[macro_export]
macro_rules! error {
    ($($arg:tt)*) => { $crate::write($crate::Level::Error, format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_in_utc() {
        assert_eq!(stamp(0), "1970-01-01 00:00:00 UTC");
        // 2026-12-07 21:15:03 UTC
        assert_eq!(stamp(1_796_678_103), "2026-12-07 21:15:03 UTC");
        // a leap day
        assert_eq!(stamp(951_782_400), "2000-02-29 00:00:00 UTC");
    }

    #[test]
    fn levels() {
        assert_eq!("Debug".parse(), Ok(Level::Debug));
        assert_eq!(" warn ".parse(), Ok(Level::Warn));
        assert!("loud".parse::<Level>().is_err());
        assert!(enabled(Level::Info) && !enabled(Level::Debug));
        assert!(Level::Debug < Level::Info && Level::Warn < Level::Error);
    }

    #[test]
    fn plain_and_coloured() {
        assert_eq!(
            line(Level::Warn, 0, "нет", false),
            "1970-01-01 00:00:00 UTC  !  нет"
        );
        let c = line(Level::Error, 0, "сбой", true);
        assert!(c.contains("\x1b[1;31m✗\x1b[0m") && c.ends_with("\x1b[31mсбой\x1b[0m"));
        assert!(!line(Level::Info, 0, "x", true).ends_with("x\x1b[0m"));
    }
}
