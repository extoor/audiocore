//! What the service is doing, for whoever shows it (the tray icon on Windows): the DAC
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

#[cfg_attr(not(windows), allow(dead_code))] // read by the tray icon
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
