//! What the service is doing, for whoever shows it (the icon: by the clock on Windows, in
//! the menu bar on macOS): the DAC
//! taken and how, free, or the last error; changed where the service logs it.

use std::sync::Mutex;

#[derive(Clone, PartialEq, Eq, Default)]
pub enum Status {
    /// Listening, the DAC free (nothing playing, or paused).
    #[default]
    Idle,
    /// The DAC taken: its name and how it plays, in words of no language ("96 kHz",
    /// "DSD128 DoP", "DSD512 → PCM 352.8 kHz", "DSD256 native", "48 → 44.1 kHz best"), and
    /// whether that is PCM resampled (not bit for bit: said before the rest, which a short
    /// line may cut).
    Playing {
        device: String,
        how: String,
        resampled: bool,
    },
    /// The DAC would not open or write, or the service would not start.
    Error(String),
}

static NOW: Mutex<Status> = Mutex::new(Status::Idle);

pub fn set(s: Status) {
    if let Ok(mut now) = NOW.lock() {
        *now = s;
    }
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))] // read by the icon
pub fn get() -> Status {
    NOW.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Playing: the device's name from what it was opened as (`[API, ]<name>: <format>…`) and
/// how it plays from its output.
pub fn playing(opened: &str, out: &crate::device::Out) -> Status {
    let before = opened.split_once(": ").map_or(opened, |(a, _)| a);
    let device = before
        .rsplit_once(", ")
        .map_or(before, |(_, b)| b)
        .to_string();
    let khz = |r: u32| {
        let k = format!("{:.1}", f64::from(r) / 1000.0);
        k.strip_suffix(".0").map(str::to_string).unwrap_or(k)
    };
    let how = if out.dop {
        format!("DSD{} DoP", u64::from(out.rate) * 16 / 44_100)
    } else if out.dsd > 0 {
        format!("DSD{} → PCM {} kHz", out.dsd / 44_100, khz(out.rate))
    } else if out.format.name().starts_with("DSD") {
        let bits = out.format.bytes() as u64 * 8;
        format!("DSD{} native", u64::from(out.rate) * bits / 44_100)
    } else if let Some((from, q)) = out.from {
        format!("{} → {} kHz {}", khz(from), khz(out.rate), q.name())
    } else {
        format!("{} kHz", khz(out.rate))
    };
    Status::Playing {
        device,
        how,
        resampled: out.from.is_some(),
    }
}

/// "Start at login", by system.
#[cfg(target_os = "macos")]
const AT: [&str; 3] = [
    "Запускати під час входу в macOS",
    "Запускать при входе в macOS",
    "Start at macOS login",
];
#[cfg(windows)]
const AT: [&str; 3] = [
    "Запускати під час входу в Windows",
    "Запускать при входе в Windows",
    "Start at Windows sign-in",
];
#[cfg(not(any(windows, target_os = "macos")))]
const AT: [&str; 3] = [
    "Запускати під час входу в систему",
    "Запускать при входе в систему",
    "Start at login",
];

/// The words of the icon, by language (`uk`, `ru`, else English).
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub struct Words {
    pub idle: &'static str,
    pub playing: &'static str,
    /// After "playing" when PCM is resampled.
    pub resampled: &'static str,
    pub error: &'static str,
    pub log: &'static str,
    #[cfg_attr(not(windows), allow(dead_code))] // the folder is the installer's, on Windows
    pub extension: &'static str,
    /// Opens pairing again: the next browser extension gets the token.
    pub pair: &'static str,
    /// Opens the service's page (`page`): the sites allowed, the devices in the network.
    pub page: &'static str,
    pub at_sign_in: &'static str,
    pub quit: &'static str,
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub fn words(lang: &str) -> &'static Words {
    match lang {
        "uk" => &Words {
            idle: "ЦАП вільний",
            playing: "Грає",
            resampled: "перерахунок частоти, не біт у біт",
            error: "Помилка",
            log: "Відкрити журнал",
            extension: "Тека розширення браузера",
            pair: "Підключити розширення браузера (10 хвилин)",
            page: "Сайти та пристрої…",
            at_sign_in: AT[0],
            quit: "Вийти",
        },
        "ru" => &Words {
            idle: "ЦАП свободен",
            playing: "Играет",
            resampled: "пересчёт частоты, не бит в бит",
            error: "Ошибка",
            log: "Открыть журнал",
            extension: "Папка расширения браузера",
            pair: "Подключить расширение браузера (10 минут)",
            page: "Сайты и устройства…",
            at_sign_in: AT[1],
            quit: "Выйти",
        },
        _ => &Words {
            idle: "The DAC is free",
            playing: "Playing",
            resampled: "resampled, not bit-perfect",
            error: "Error",
            log: "Open the log",
            extension: "The browser extension's folder",
            pair: "Pair the browser extension (10 minutes)",
            page: "Sites and devices…",
            at_sign_in: AT[2],
            quit: "Quit",
        },
    }
}

/// What the icon says now (its tip; the menu's line under the version).
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub fn line(s: &Status, w: &Words) -> String {
    let full = match s {
        Status::Idle => w.idle.to_string(),
        Status::Playing {
            device,
            how,
            resampled: false,
        } => format!("{}: {device}, {how}", w.playing),
        Status::Playing {
            device,
            how,
            resampled: true,
        } => format!("{} ({}): {how}, {device}", w.playing, w.resampled),
        Status::Error(e) => format!("{}: {e}", w.error),
    };
    // a menu's line: the whole of it is in the log
    if full.chars().count() > LINE {
        let cut: String = full.chars().take(LINE - 1).collect();
        format!("{cut}…")
    } else {
        full
    }
}

/// The longest line the icon shows.
const LINE: usize = 80;

/// The menu's first line.
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub fn version() -> String {
    concat!("quasar-sink ", env!("CARGO_PKG_VERSION")).to_string()
}

/// One icon per user: a lock on a file beside the token, held while the process lives;
/// `false` — another process holds it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn alone(token_file: &str) -> anyhow::Result<bool> {
    use anyhow::Context;
    use std::os::fd::AsRawFd;
    let dir = std::path::Path::new(token_file)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(dir)?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("tray.lock"))
        .context("tray.lock")?;
    #[allow(unsafe_code)]
    // SAFETY: an open file's descriptor
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(false);
    }
    // the lock goes with the process
    std::mem::forget(f);
    Ok(true)
}
