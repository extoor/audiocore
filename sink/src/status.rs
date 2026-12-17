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
    /// "DSD128 DoP", "DSD512 → PCM 352.8 kHz", "DSD256 native").
    Playing { device: String, how: String },
    /// The DAC would not open or write, or the service would not start.
    Error(String),
}

static NOW: Mutex<Status> = Mutex::new(Status::Idle);

pub fn set(s: Status) {
    if let Ok(mut now) = NOW.lock() {
        *now = s;
    }
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))] // read by the icon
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
    } else {
        format!("{} kHz", khz(out.rate))
    };
    Status::Playing { device, how }
}

const MAC: bool = cfg!(target_os = "macos");
const AT_UK: &str = if MAC {
    "Запускати під час входу в macOS"
} else {
    "Запускати під час входу в Windows"
};
const AT_RU: &str = if MAC {
    "Запускать при входе в macOS"
} else {
    "Запускать при входе в Windows"
};
const AT_EN: &str = if MAC {
    "Start at macOS login"
} else {
    "Start at Windows sign-in"
};

/// The words of the icon, by language (`uk`, `ru`, else English).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub struct Words {
    pub idle: &'static str,
    pub playing: &'static str,
    pub error: &'static str,
    pub log: &'static str,
    #[cfg_attr(not(windows), allow(dead_code))] // the folder is the installer's, on Windows
    pub extension: &'static str,
    /// Opens pairing again: the next browser — extension or page — gets the token.
    pub pair: &'static str,
    pub at_sign_in: &'static str,
    pub quit: &'static str,
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn words(lang: &str) -> &'static Words {
    match lang {
        "uk" => &Words {
            idle: "ЦАП вільний",
            playing: "Грає",
            error: "Помилка",
            log: "Відкрити журнал",
            extension: "Тека розширення браузера",
            pair: "Підключити браузер (10 хвилин)",
            at_sign_in: AT_UK,
            quit: "Вийти",
        },
        "ru" => &Words {
            idle: "ЦАП свободен",
            playing: "Играет",
            error: "Ошибка",
            log: "Открыть журнал",
            extension: "Папка расширения браузера",
            pair: "Подключить браузер (10 минут)",
            at_sign_in: AT_RU,
            quit: "Выйти",
        },
        _ => &Words {
            idle: "The DAC is free",
            playing: "Playing",
            error: "Error",
            log: "Open the log",
            extension: "The browser extension's folder",
            pair: "Pair a browser (10 minutes)",
            at_sign_in: AT_EN,
            quit: "Quit",
        },
    }
}

/// What the icon says now (its tip; the menu's line under the version).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn line(s: &Status, w: &Words) -> String {
    match s {
        Status::Idle => w.idle.to_string(),
        Status::Playing { device, how } => format!("{}: {device}, {how}", w.playing),
        Status::Error(e) => format!("{}: {e}", w.error),
    }
}

/// The menu's first line.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn version() -> String {
    concat!("quasar-sink ", env!("CARGO_PKG_VERSION")).to_string()
}
