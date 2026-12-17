//! `quasar-sink service` on macOS: the service with its menu-bar icon (`tray`, 0.15.0; before,
//! `serve`) as the user's launchd agent — started at login, restarted if it stops, its log in
//! `~/Library/Logs/quasar-sink.log`. A user's agent, not a system daemon: CoreAudio's devices
//! are the logged-in user's. The icon's "Start at login" keeps the agent's file aside
//! (`<file>.off`) or puts it back.
//!
//! The agent runs the program by its stable path: installed by Homebrew, the `bin` link
//! (`/opt/homebrew/bin/quasar-sink`), not the versioned one in the Caskroom — so an upgrade
//! needs only a restart (the cask's hook does `service restart`).

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const LABEL: &str = "io.github.extoor.quasar-sink";

fn home() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("HOME").context("нет переменной HOME")?,
    ))
}

fn plist() -> Result<PathBuf> {
    Ok(home()?
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist")))
}

pub(crate) fn log() -> Result<PathBuf> {
    Ok(home()?.join("Library/Logs/quasar-sink.log"))
}

/// `gui/<uid>`: the user's login session's launchd domain.
pub(crate) fn domain() -> String {
    // SAFETY: no arguments
    #[allow(unsafe_code)]
    let uid = unsafe { libc::getuid() };
    format!("gui/{uid}")
}

/// The program's path for the agent: Homebrew's `bin` link when it is a cask's, else the
/// program itself.
pub(crate) fn program() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("путь программы")?;
    let s = exe.to_string_lossy();
    if let Some(at) = s.find("/Caskroom/") {
        let link = Path::new(&s[..at]).join("bin/quasar-sink");
        if link.exists() {
            return Ok(link);
        }
    }
    Ok(exe)
}

fn launchctl(args: &[&str]) -> Result<bool> {
    let st = Command::new("/bin/launchctl")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("launchctl не запускается")?;
    Ok(st.success())
}

fn loaded() -> Result<bool> {
    launchctl(&["print", &format!("{}/{LABEL}", domain())])
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The agent's file kept aside: not started at login.
fn off() -> Result<PathBuf> {
    Ok(plist()?.with_extension("plist.off"))
}

/// Started at login: the agent's file in its place.
pub(crate) fn at_login() -> bool {
    plist().is_ok_and(|p| p.exists())
}

/// The agent started at login (`on`: its file put back, or written for `tray` without keys)
/// or not (kept aside); the one running now is left as it is.
pub(crate) fn set_at_login(on: bool) -> Result<()> {
    let (path, aside) = (plist()?, off()?);
    if on {
        if aside.exists() {
            std::fs::rename(&aside, &path)?;
        } else if !path.exists() {
            write(&[])?;
        }
    } else if path.exists() {
        std::fs::rename(&path, &aside)?;
    }
    Ok(())
}

/// Installs the agent with `tray` and `args` (replacing one there was) and starts it.
pub fn start(args: &[String]) -> Result<()> {
    let token = crate::defaults::token_file();
    if std::fs::metadata(&token).is_err() {
        if let Some(dir) = Path::new(&token).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::serve::write_token(&token)?;
        println!("токен спаривания создан: {token}");
    }
    let (path, argv) = write(args)?;
    if loaded()? {
        launchctl(&["bootout", &format!("{}/{LABEL}", domain())])?;
    }
    if !launchctl(&["bootstrap", &domain(), &path.to_string_lossy()])? {
        bail!("launchctl bootstrap {}: не загрузился", path.display());
    }
    println!(
        "служба запущена: {}\n  при входе в систему — сама; журнал — {}",
        argv.join(" "),
        log()?.display()
    );
    Ok(())
}

/// Writes the agent's file for `tray` with `args`: its path and the command.
fn write(args: &[String]) -> Result<(PathBuf, Vec<String>)> {
    let exe = program()?;
    let log = log()?;
    let mut argv = vec![exe.to_string_lossy().into_owned(), "tray".to_string()];
    argv.extend(args.iter().cloned());
    let items: String = argv
        .iter()
        .map(|a| format!("\n        <string>{}</string>", xml(a)))
        .collect();
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>{items}
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>NO_COLOR</key>
        <string>1</string>
    </dict>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        log = xml(&log.to_string_lossy()),
    );
    let path = plist()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(off()?);
    std::fs::write(&path, text).with_context(|| format!("{}: не пишется", path.display()))?;
    Ok((path, argv))
}

/// Stops the agent and removes it.
pub fn stop() -> Result<()> {
    let path = plist()?;
    let was = loaded()?;
    if was {
        launchctl(&["bootout", &format!("{}/{LABEL}", domain())])?;
    }
    let had = path.exists() || off()?.exists();
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(off()?);
    println!(
        "{}",
        if was || had {
            "служба остановлена и убрана"
        } else {
            "службы нет"
        }
    );
    Ok(())
}

/// Restarts a running agent (after an upgrade); none — nothing. An agent of `serve` (before
/// 0.15.0) becomes one of `tray`, its keys kept: the icon comes with the upgrade.
pub fn restart() -> Result<()> {
    let path = plist()?;
    if loaded()?
        && let Ok(text) = std::fs::read_to_string(&path)
        && let Some(at) = text.find("<string>serve</string>")
    {
        let text = format!("{}<string>tray</string>{}", &text[..at], &text[at + 22..]);
        std::fs::write(&path, text).with_context(|| format!("{}: не пишется", path.display()))?;
        let job = format!("{}/{LABEL}", domain());
        launchctl(&["bootout", &job])?;
        // launchd lets the old process go before it takes the job again
        for _ in 0..50 {
            if launchctl(&["bootstrap", &domain(), &path.to_string_lossy()])? {
                println!("служба перезапущена, теперь со значком в строке меню");
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        bail!("launchctl bootstrap {}: не загрузился", path.display());
    }
    if loaded()? {
        launchctl(&["kickstart", "-k", &format!("{}/{LABEL}", domain())])?;
        println!("служба перезапущена");
    }
    Ok(())
}

pub fn status() -> Result<()> {
    let path = plist()?;
    println!(
        "служба: {}{}\n  журнал: {}",
        if loaded()? {
            "работает"
        } else {
            "не запущена"
        },
        if path.exists() {
            format!(" ({})", path.display())
        } else {
            String::new()
        },
        log()?.display()
    );
    Ok(())
}
