//! The system's local time zone for the log (the owner's rule: a person sees local time,
//! and a log line says its zone): the offset from UTC at a time, as the system tells it —
//! its own rules, so a change to or from summer time is in it too. `qlog::local_with` takes
//! [`offset`].

#![allow(unsafe_code)] // localtime_r, GetTimeZoneInformation: the system's zone

/// The local zone's offset from UTC at `utc` (Unix seconds), seconds east; 0 if the system
/// does not say.
#[cfg(unix)]
pub fn offset(utc: u64) -> i32 {
    let Ok(t) = libc::time_t::try_from(utc) else {
        return 0;
    };
    // SAFETY: localtime_r writes only into `tm`, which lives here; it reads the zone (TZ,
    // else /etc/localtime) itself, thread-safely
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return 0;
    }
    i32::try_from(tm.tm_gmtoff).unwrap_or(0)
}

/// Windows: the zone's offset now (a log line's time is now), summer time included.
#[cfg(windows)]
pub fn offset(_utc: u64) -> i32 {
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    /// TIME_ZONE_ID_STANDARD, TIME_ZONE_ID_DAYLIGHT
    const STANDARD: u32 = 1;
    const DAYLIGHT: u32 = 2;
    let mut z = TIME_ZONE_INFORMATION::default();
    // SAFETY: it writes only into `z`
    let id = unsafe { GetTimeZoneInformation(&mut z) };
    let bias = z.Bias
        + match id {
            STANDARD => z.StandardBias,
            DAYLIGHT => z.DaylightBias,
            _ => 0,
        };
    // Bias: minutes to add to the local time for UTC (west is positive)
    -bias * 60
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_offset_is_a_zones() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let o = super::offset(now);
        assert!((-12 * 3600..=14 * 3600).contains(&o), "{o}");
        assert_eq!(o % 900, 0, "zones are quarter-hours: {o}");
    }
}
