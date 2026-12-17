//! The browser extension finds the quasar-sink of its own computer with its token, through
//! the browser's native messaging: the browser starts this program (`quasar-sink
//! chrome-extension://<ID>/`) for our extension alone — the host's manifest names its ID
//! (`allowed_origins`), and no web page can reach a native host. One message in,
//! `{ "t": "token" }`, one out: `{ "t": "token", "token", "url" }` (the service's address
//! on this computer), or `{ "t": "error", "message" }`. The service itself still lets no
//! one in without the token.
//!
//! `quasar-sink browser install | remove`: the host's manifest for Chrome, Chromium, Edge
//! and Brave of this user (macOS, Linux: a file in each browser's folder that is there;
//! Windows: the file, and a registry key of Chrome and Edge naming it).

use anyhow::{Context, Result, bail};
use serde_json::json;
use std::io::{Read, Write};
use std::path::PathBuf;

/// The host's name, as the extension asks for it.
pub const HOST: &str = "io.github.extoor.quasar_sink";
/// Our extension (its ID fixed by the `key` in its manifest), as the browser names it.
pub const EXTENSION: &str = "chrome-extension://ajngffnmdhhhbogkmhlchcmkbdhnlimi/";
/// A message of the protocol is small: more is not ours.
const MAX_MESSAGE: usize = 64 * 1024;

/// Started by the browser: answers the extension, while it sends.
pub fn host(origin: &str) -> Result<()> {
    if origin != EXTENSION {
        bail!("не наше расширение: {origin}");
    }
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    loop {
        let mut len = [0u8; 4];
        match stdin.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e.into()),
        }
        let len = u32::from_ne_bytes(len) as usize;
        if len > MAX_MESSAGE {
            bail!("сообщение браузера в {len} байт");
        }
        let mut body = vec![0; len];
        stdin.read_exact(&mut body)?;
        let asked: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let answer = match asked.get("t").and_then(|t| t.as_str()) {
            Some("token") => match token() {
                Ok(token) => json!({
                    "t": "token",
                    "token": token,
                    "url": format!("ws://127.0.0.1:{}", crate::serve::PORT),
                }),
                Err(e) => json!({ "t": "error", "message": format!("{e:#}") }),
            },
            _ => json!({ "t": "error", "message": "не понял" }),
        };
        let out = answer.to_string();
        stdout.write_all(&(out.len() as u32).to_ne_bytes())?;
        stdout.write_all(out.as_bytes())?;
        stdout.flush()?;
    }
}

/// The service's token: the default file (what `service start` and `token --new` write);
/// on Linux first the user's own (`~/.config/quasar-sink/token`: a service run by the user
/// on a desktop — the system's one, `/etc/quasar-sink/token`, is its user's alone).
fn token() -> Result<String> {
    #[cfg(target_os = "linux")]
    let own = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|dir| dir.join("quasar-sink/token"));
    #[cfg(not(target_os = "linux"))]
    let own = None;
    let files = own
        .into_iter()
        .chain([PathBuf::from(crate::defaults::token_file())]);
    let mut why = None;
    for file in files {
        match std::fs::read_to_string(&file) {
            Ok(t) if !t.trim().is_empty() => return Ok(t.trim().to_string()),
            Ok(_) => why = Some(format!("{}: пусто", file.display())),
            Err(e) => why = Some(format!("{}: не читается ({e})", file.display())),
        }
    }
    bail!("{}", why.unwrap_or_default())
}

/// The program's path the browser starts: on macOS Homebrew's `bin` link (an upgrade keeps
/// it), else the program itself.
fn program() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    return crate::launchd::program();
    #[cfg(not(target_os = "macos"))]
    std::env::current_exe().context("путь программы")
}

fn manifest() -> Result<String> {
    let path = program()?;
    Ok(serde_json::to_string_pretty(&json!({
        "name": HOST,
        "description": "quasar-sink: the token for the browser extension",
        "path": path.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [EXTENSION],
    }))?)
}

/// The browsers' folders of this user: (the browser's own folder, where its hosts go).
#[cfg(unix)]
fn places() -> Result<Vec<(PathBuf, PathBuf)>> {
    let home = PathBuf::from(std::env::var("HOME").context("нет HOME")?);
    #[cfg(target_os = "macos")]
    let (base, dirs) = (
        home.join("Library/Application Support"),
        [
            "Google/Chrome",
            "Chromium",
            "Microsoft Edge",
            "BraveSoftware/Brave-Browser",
        ],
    );
    #[cfg(not(target_os = "macos"))]
    let (base, dirs) = (
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join(".config")),
        [
            "google-chrome",
            "chromium",
            "microsoft-edge",
            "BraveSoftware/Brave-Browser",
        ],
    );
    Ok(dirs
        .iter()
        .map(|d| {
            let b = base.join(d);
            let hosts = b.join("NativeMessagingHosts");
            (b, hosts)
        })
        .collect())
}

#[cfg(unix)]
pub fn install() -> Result<()> {
    let text = manifest()?;
    let mut n = 0;
    for (browser, hosts) in places()? {
        if !browser.is_dir() {
            continue;
        }
        std::fs::create_dir_all(&hosts)
            .with_context(|| format!("{}: не создаётся", hosts.display()))?;
        let file = hosts.join(format!("{HOST}.json"));
        std::fs::write(&file, &text).with_context(|| format!("{}: не пишется", file.display()))?;
        println!("{}", file.display());
        n += 1;
    }
    if n == 0 {
        println!("браузеров Chrome, Chromium, Edge, Brave у этого пользователя нет");
    }
    Ok(())
}

/// macOS: at the service's start, the manifest where a browser is and it is not as it
/// should be — the cask's own install step is not run by every Homebrew (7.0 ran none of
/// it, silently). Quiet; written — one log line; failing — a warning, the service goes on.
#[cfg(target_os = "macos")]
pub fn ensure() {
    let go = || -> Result<()> {
        let text = manifest()?;
        for (browser, hosts) in places()? {
            let file = hosts.join(format!("{HOST}.json"));
            if !browser.is_dir() || std::fs::read_to_string(&file).is_ok_and(|t| t == text) {
                continue;
            }
            std::fs::create_dir_all(&hosts)
                .with_context(|| format!("{}: не создаётся", hosts.display()))?;
            std::fs::write(&file, &text)
                .with_context(|| format!("{}: не пишется", file.display()))?;
            qlog::info!("расширение браузера: {}", file.display());
        }
        Ok(())
    };
    if let Err(e) = go() {
        qlog::warn!("расширение браузера: {e:#}");
    }
}

#[cfg(unix)]
pub fn remove() -> Result<()> {
    for (_, hosts) in places()? {
        let file = hosts.join(format!("{HOST}.json"));
        if file.exists() {
            std::fs::remove_file(&file)
                .with_context(|| format!("{}: не удаляется", file.display()))?;
            println!("убран {}", file.display());
        }
    }
    Ok(())
}

/// Windows: the manifest beside the token, named by a key of each browser.
#[cfg(windows)]
const KEYS: [&str; 4] = [
    "Software\\Google\\Chrome\\NativeMessagingHosts\\",
    "Software\\Microsoft\\Edge\\NativeMessagingHosts\\",
    "Software\\Chromium\\NativeMessagingHosts\\",
    "Software\\BraveSoftware\\Brave-Browser\\NativeMessagingHosts\\",
];

#[cfg(windows)]
fn manifest_file() -> Result<PathBuf> {
    let token = PathBuf::from(crate::defaults::token_file());
    let dir = token.parent().context("папка токена")?.to_path_buf();
    Ok(dir.join(format!("{HOST}.json")))
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
#[allow(unsafe_code)] // the registry's C interface
pub fn install() -> Result<()> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegSetValueExW,
    };
    use windows::core::PCWSTR;
    let file = manifest_file()?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("{}: не создаётся", dir.display()))?;
    }
    std::fs::write(&file, manifest()?)
        .with_context(|| format!("{}: не пишется", file.display()))?;
    let value = wide(&file.to_string_lossy());
    // REG_SZ: the bytes of the UTF-16 string, its NUL included
    let bytes: Vec<u8> = value.iter().flat_map(|c| c.to_le_bytes()).collect();
    for k in KEYS {
        let key = wide(&format!("{k}{HOST}"));
        let mut h = HKEY::default();
        // SAFETY: NUL-terminated strings that outlive the calls; the key closed after
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut h,
                None,
            )
            .ok()
            .with_context(|| format!("реестр: HKCU\\{k}{HOST}"))?;
            let r = RegSetValueExW(h, PCWSTR::null(), None, REG_SZ, Some(&bytes));
            let _ = RegCloseKey(h);
            r.ok().with_context(|| format!("реестр: HKCU\\{k}{HOST}"))?;
        }
        println!("HKCU\\{k}{HOST}");
    }
    println!("{}", file.display());
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)] // the registry's C interface
pub fn remove() -> Result<()> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
    use windows::core::PCWSTR;
    for k in KEYS {
        let key = wide(&format!("{k}{HOST}"));
        // SAFETY: a NUL-terminated string that outlives the call
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
    }
    let file = manifest_file()?;
    if file.exists() {
        std::fs::remove_file(&file)?;
    }
    println!("убрано");
    Ok(())
}
