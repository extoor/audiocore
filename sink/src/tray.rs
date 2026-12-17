//! Windows: the service with an icon by the clock (`quasar-sink tray`, started without a
//! console window by `quasar-sink-tray.exe`, at sign-in and from the Start menu). The
//! icon's tip and menu say what it does (the DAC free, playing on it and how, an error);
//! the menu opens the log and the extension's folder, starts it at sign-in or not, and
//! quits. One per user (a named mutex): a second start does nothing.
#![allow(unsafe_code)] // the Win32 interface

use crate::status::{self, Status};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW, HICON, LR_DEFAULTCOLOR, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

/// The icon's messages to the window.
const CALLBACK: u32 = WM_APP + 1;
/// The menu's commands.
const LOG: usize = 1;
const EXTENSION: usize = 2;
const AT_SIGN_IN: usize = 3;
const QUIT: usize = 4;
const PAIR: usize = 5;
/// The key of programs started at sign-in, and our value in it.
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("quasar-sink");
/// The program that starts this one without a console (beside it).
pub const LAUNCHER: &str = "quasar-sink-tray.exe";

/// The words of the icon, by the language of Windows (Ukrainian, Russian, else English).
struct Words {
    idle: &'static str,
    playing: &'static str,
    error: &'static str,
    log: &'static str,
    extension: &'static str,
    /// Opens pairing again: the next browser — extension or page — gets the token.
    pair: &'static str,
    at_sign_in: &'static str,
    quit: &'static str,
}

fn words() -> &'static Words {
    // SAFETY: no arguments
    let lang = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
    match lang {
        0x22 => &Words {
            idle: "ЦАП вільний",
            playing: "Грає",
            error: "Помилка",
            log: "Відкрити журнал",
            extension: "Тека розширення браузера",
            pair: "Підключити браузер (10 хвилин)",
            at_sign_in: "Запускати під час входу в Windows",
            quit: "Вийти",
        },
        0x19 => &Words {
            idle: "ЦАП свободен",
            playing: "Играет",
            error: "Ошибка",
            log: "Открыть журнал",
            extension: "Папка расширения браузера",
            pair: "Подключить браузер (10 минут)",
            at_sign_in: "Запускать при входе в Windows",
            quit: "Выйти",
        },
        _ => &Words {
            idle: "The DAC is free",
            playing: "Playing",
            error: "Error",
            log: "Open the log",
            extension: "The browser extension's folder",
            pair: "Pair a browser (10 minutes)",
            at_sign_in: "Start at Windows sign-in",
            quit: "Quit",
        },
    }
}

/// What the icon says now (the tip; the menu's first line).
fn line(s: &Status) -> String {
    let w = words();
    match s {
        Status::Idle => w.idle.to_string(),
        Status::Playing { device, how } => format!("{}: {device}, {how}", w.playing),
        Status::Error(e) => format!("{}: {e}", w.error),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The log's file: beside the token (`%LOCALAPPDATA%\quasar-sink`); the launcher writes it.
pub fn log_file() -> PathBuf {
    let token = PathBuf::from(crate::defaults::token_file());
    token
        .parent()
        .unwrap_or(Path::new("."))
        .join("quasar-sink.log")
}

/// The folder of the extension (the installer puts it beside the program).
fn extension_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("extension");
    dir.is_dir().then_some(dir)
}

/// Started at sign-in: our value in the Run key.
fn at_sign_in() -> bool {
    let mut h = HKEY::default();
    // SAFETY: a key of the user's opened, queried for the size only and closed
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN, None, KEY_QUERY_VALUE, &mut h).is_err() {
            return false;
        }
        let r = RegQueryValueExW(h, RUN_VALUE, None, None, None, None);
        let _ = RegCloseKey(h);
        r.is_ok()
    }
}

/// Starts the launcher at sign-in (`on`) or not.
pub fn set_at_sign_in(on: bool) -> Result<()> {
    let mut h = HKEY::default();
    // SAFETY: a key of the user's, NUL-terminated strings outliving the calls, closed after
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN, None, KEY_SET_VALUE, &mut h)
            .ok()
            .context("реестр: Run")?;
        let r = if on {
            let exe = std::env::current_exe()?.with_file_name(LAUNCHER);
            let v = wide(&format!("\"{}\"", exe.display()));
            let bytes: Vec<u8> = v.iter().flat_map(|c| c.to_le_bytes()).collect();
            RegSetValueExW(h, RUN_VALUE, None, REG_SZ, Some(&bytes))
        } else {
            RegDeleteValueW(h, RUN_VALUE)
        };
        let _ = RegCloseKey(h);
        r.ok().context("реестр: Run")
    }
}

fn open(path: &Path) {
    let p = wide(&path.to_string_lossy());
    // SAFETY: NUL-terminated strings outliving the call
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(p.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// The icon: the extension's 32-pixel picture (a PNG Windows reads itself).
fn icon() -> HICON {
    static PNG: &[u8] = include_bytes!("../extension/icons/32.png");
    // SAFETY: the bytes of a PNG, read by the call
    unsafe { CreateIconFromResourceEx(PNG, true, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR) }
        .unwrap_or_default()
}

/// The icon's data: the window, our id, its picture and tip.
fn data(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon(),
        ..Default::default()
    };
    let t: Vec<u16> = format!("quasar-sink — {tip}").encode_utf16().collect();
    let n = t.len().min(d.szTip.len() - 1);
    d.szTip[..n].copy_from_slice(&t[..n]);
    d
}

/// The icon added (again, when Explorer starts anew), in the version that reports the
/// menu's key and click.
fn add(hwnd: HWND) {
    let mut d = data(hwnd, &line(&status::get()));
    // SAFETY: the data lives through the calls
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &d);
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
    }
}

fn menu(hwnd: HWND) {
    let w = words();
    // SAFETY: a menu made, shown and destroyed here; strings outlive the calls
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let head = wide(&line(&status::get()));
        let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, PCWSTR(head.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let log = wide(w.log);
        let _ = AppendMenuW(m, MF_STRING, LOG, PCWSTR(log.as_ptr()));
        let ext = wide(w.extension);
        if extension_dir().is_some() {
            let _ = AppendMenuW(m, MF_STRING, EXTENSION, PCWSTR(ext.as_ptr()));
        }
        let pair = wide(w.pair);
        let _ = AppendMenuW(m, MF_STRING, PAIR, PCWSTR(pair.as_ptr()));
        let start = wide(w.at_sign_in);
        let checked = if at_sign_in() { MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(m, MF_STRING | checked, AT_SIGN_IN, PCWSTR(start.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let quit = wide(w.quit);
        let _ = AppendMenuW(m, MF_STRING, QUIT, PCWSTR(quit.as_ptr()));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // the menu closes when clicked elsewhere only if its window is in front
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            m,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            p.x,
            p.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(m);
    }
}

/// The message sent to every window when Explorer (the taskbar) starts again.
static TASKBAR: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
/// The tip shown, not set again while it is the same.
static SHOWN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn quit(hwnd: HWND) -> ! {
    let d = data(hwnd, "");
    // SAFETY: the data lives through the call
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &d);
    }
    qlog::info!("значок: выход");
    std::process::exit(0)
}

extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        CALLBACK => {
            // version 4: the event in the low word of lParam
            let event = (lp.0 & 0xffff) as u32;
            if event == WM_CONTEXTMENU || event == WM_LBUTTONUP {
                menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xffff {
                LOG => open(&log_file()),
                EXTENSION => {
                    if let Some(d) = extension_dir() {
                        open(&d);
                    }
                }
                AT_SIGN_IN => {
                    if let Err(e) = set_at_sign_in(!at_sign_in()) {
                        qlog::warn!("{e:#}");
                    }
                }
                PAIR => {
                    crate::serve::pair_again();
                }
                QUIT => quit(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let now = line(&status::get());
            if let Ok(mut shown) = SHOWN.lock()
                && *shown != now
            {
                let d = data(hwnd, &now);
                // SAFETY: the data lives through the call
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
                }
                *shown = now;
            }
            LRESULT(0)
        }
        // Windows ending, or `taskkill` (the installer, before it replaces the program)
        WM_CLOSE | WM_ENDSESSION => quit(hwnd),
        WM_DESTROY => {
            // SAFETY: no arguments
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if Some(&m) == TASKBAR.get() => {
            add(hwnd);
            LRESULT(0)
        }
        // SAFETY: the window's own message, passed on
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub fn run(o: crate::serve::Options, token_file: &str) -> Result<()> {
    // one per user: the second start leaves the first alone
    // SAFETY: a NUL-terminated name; the handle kept until the process ends
    let mutex = unsafe { CreateMutexW(None, true, w!("Local\\quasar-sink-tray")) };
    // SAFETY: no arguments
    if mutex.is_err() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        qlog::info!("значок уже есть");
        return Ok(());
    }
    if std::fs::metadata(token_file).is_err() {
        if let Some(dir) = Path::new(token_file).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::serve::write_token(token_file)?;
        qlog::info!("токен спаривания создан: {token_file}");
    }
    let mut o = o;
    o.token = crate::serve::read_token(token_file)?;
    // the extension's way to this service: always the program here (an update moves it)
    if let Err(e) = crate::browser::install() {
        qlog::warn!("расширение браузера: {e:#}");
    }
    std::thread::Builder::new()
        .name("serve".into())
        .spawn(move || {
            if let Err(e) = crate::serve::serve(o) {
                qlog::error!("{e:#}");
                status::set(Status::Error(format!("{e:#}")));
            }
        })
        .context("поток службы")?;
    // SAFETY: a window class and a hidden window of this process, its messages handled by
    // `proc` on this thread until the process ends
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("quasar-sink-tray");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            bail!("значок: класс окна не регистрируется");
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("quasar-sink"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let _ = TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        add(hwnd);
        // the tip follows the service: once a second, set only when it changed
        SetTimer(Some(hwnd), 1, 1000, None);
        qlog::info!("значок у часов");
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
