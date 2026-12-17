//! Windows: starts `quasar-sink tray` (beside this program) without a console window, its
//! log to `%LOCALAPPDATA%\quasar-sink\quasar-sink.log` (the old one kept as `.log.1` when
//! it outgrows 4 MB), and ends. What Windows starts at sign-in and the Start menu opens:
//! a program of the window subsystem, so no console shows even for a moment.
//! `--quit`: closes the running icon instead (the installers, before they replace the
//! program), waiting up to 5 s for it to end.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    /// CREATE_NO_WINDOW: a console program with no console at all
    const NO_WINDOW: u32 = 0x0800_0000;
    if std::env::args_os().nth(1).is_some_and(|a| a == "--quit") {
        quit();
        return;
    }
    let Ok(me) = std::env::current_exe() else {
        return;
    };
    let dir = std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = dir.join("quasar-sink");
    let _ = std::fs::create_dir_all(&dir);
    let log = dir.join("quasar-sink.log");
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 4 << 20) {
        let _ = std::fs::rename(&log, dir.join("quasar-sink.log.1"));
    }
    let err = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_or_else(|_| Stdio::null(), Stdio::from);
    let _ = Command::new(me.with_file_name("quasar-sink.exe"))
        .arg("tray")
        .args(std::env::args_os().skip(1))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .creation_flags(NO_WINDOW)
        .spawn();
}

/// The icon's hidden window told to close (as Windows does when it ends); then its window
/// gone, and a moment for the process to end and let go of its files.
#[cfg(windows)]
#[allow(unsafe_code)] // the Win32 interface
fn quit() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    use windows::core::w;
    // SAFETY: NUL-terminated names; a message posted to a window that may be gone
    unsafe {
        let Ok(hwnd) = FindWindowW(w!("quasar-sink-tray"), None) else {
            return;
        };
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if FindWindowW(w!("quasar-sink-tray"), None).is_err() {
                break;
            }
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
}

#[cfg(not(windows))]
fn main() {
    eprintln!("quasar-sink-tray — только для Windows");
    std::process::exit(1);
}
