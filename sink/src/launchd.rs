//! `quasar-sink service` on macOS: `serve` as the user's launchd agent — started at login,
//! restarted if it stops, its log in `~/Library/Logs/quasar-sink.log`. A user's agent, not
//! a system daemon: CoreAudio's devices are the logged-in user's.
//!
//! The agent runs the program by its stable path: installed by Homebrew, the `bin` link
//! (`/opt/homebrew/bin/quasar-sink`), not the versioned one in the Caskroom — so an upgrade
//! needs only a restart (the cask's hook does `service restart`).

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const LABEL: &str = "io.github.extoor.quasar-sink";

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

fn log() -> Result<PathBuf> {
    Ok(home()?.join("Library/Logs/quasar-sink.log"))
}

/// `gui/<uid>`: the user's login session's launchd domain.
fn domain() -> String {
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

/// Installs the agent with `serve` and `args` (replacing one there was) and starts it.
pub fn start(args: &[String]) -> Result<()> {
    let token = crate::defaults::token_file();
    if std::fs::metadata(&token).is_err() {
        if let Some(dir) = Path::new(&token).parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::serve::write_token(&token)?;
        println!("токен спаривания создан: {token}");
    }
    let exe = program()?;
    let log = log()?;
    let mut argv = vec![exe.to_string_lossy().into_owned(), "serve".to_string()];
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
    if loaded()? {
        launchctl(&["bootout", &format!("{}/{LABEL}", domain())])?;
    }
    std::fs::write(&path, text).with_context(|| format!("{}: не пишется", path.display()))?;
    if !launchctl(&["bootstrap", &domain(), &path.to_string_lossy()])? {
        bail!("launchctl bootstrap {}: не загрузился", path.display());
    }
    println!(
        "служба запущена: {} {}\n  при входе в систему — сама; журнал — {}",
        exe.display(),
        argv[1..].join(" "),
        log.display()
    );
    Ok(())
}

/// Stops the agent and removes it.
pub fn stop() -> Result<()> {
    let path = plist()?;
    let was = loaded()?;
    if was {
        launchctl(&["bootout", &format!("{}/{LABEL}", domain())])?;
    }
    let had = path.exists();
    if had {
        std::fs::remove_file(&path)?;
    }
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

/// Restarts a running agent (after an upgrade); none — nothing.
pub fn restart() -> Result<()> {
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
