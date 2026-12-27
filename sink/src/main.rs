//! quasar-sink: the player's sound straight to an audio device, bit for bit.
//!
//! The engine (audiocore) decodes natively; PCM goes to the device at the source's own
//! rate and depth (no resampling, no volume in software), DSD as it is — native DSD
//! (`DSD_U32_BE` …) or DoP. Linux — ALSA `hw:` devices; macOS — CoreAudio in hog mode
//! (DSD as DoP); Windows — WASAPI exclusive (DSD as DoP). Always exclusive.
//!
//! `serve` plays what the site's player sends over the network (its worklet's protocol
//! on a WebSocket, see `serve`); `play` plays a local file, `caps` tells what a device
//! takes, `send` plays a local file through a `serve` (a check).
#![deny(unsafe_code)] // only the outputs allow it (ioctls, CoreAudio, COM), `ring`, `net`, `zone` and `alloc`

#[global_allocator]
static ALLOC: alloc::Alloc = alloc::Alloc;

mod alias;
mod alloc;

#[cfg(target_os = "linux")]
mod alsa;
#[cfg(windows)]
mod asio;
#[cfg(target_os = "macos")]
mod coreaudio;
#[cfg(windows)]
mod wasapi;
#[cfg(windows)]
mod win;
// the system's output, one interface (see `format`)
#[cfg(target_os = "linux")]
pub(crate) use alsa as hw;
#[cfg(target_os = "macos")]
pub(crate) use coreaudio as hw;
#[cfg(windows)]
pub(crate) use win as hw;

#[cfg(target_os = "macos")]
mod launchd;
#[cfg(target_os = "macos")]
mod menubar;

mod browser;
mod client;
mod device;
mod door;
mod dsdview;
mod fetch;
mod format;
mod keys;
#[cfg(unix)]
mod mdns;
#[cfg(unix)]
mod net;
mod out;
mod page;
mod players;
mod relay;
mod ring;
mod serve;
mod sites;
#[cfg(target_os = "linux")]
mod sni;
mod source;
mod starts;
mod status;
mod stream;
#[cfg(windows)]
mod tray;
mod vis;
mod watch;
mod zone;

use anyhow::{Context, Result, bail};
use device::{DsdMode, DsdWay};
use format::Format;
use source::Source;
use std::io::Write;
use stream::Kind;

/// Where things are by default on each system: the device, the address listened on (a
/// computer's own player: only itself; the Pi's: the home network), mDNS, the token.
#[cfg(target_os = "linux")]
pub(crate) mod defaults {
    pub fn listen() -> String {
        format!("[::]:{}", crate::serve::PORT)
    }
    pub const MDNS: bool = true;
    pub fn token_file() -> String {
        "/etc/quasar-sink/token".into()
    }
}
#[cfg(not(target_os = "linux"))]
pub(crate) mod defaults {
    pub fn listen() -> String {
        format!("127.0.0.1:{}", crate::serve::PORT)
    }
    pub const MDNS: bool = false;
    /// The user's own folder: `~/Library/Application Support/quasar-sink` (macOS),
    /// `%LOCALAPPDATA%\\quasar-sink` (Windows).
    pub fn token_file() -> String {
        #[cfg(target_os = "macos")]
        let dir = std::env::var("HOME").map(|h| format!("{h}/Library/Application Support"));
        #[cfg(windows)]
        let dir = std::env::var("LOCALAPPDATA");
        let dir = dir.unwrap_or_else(|_| ".".into());
        std::path::Path::new(&dir)
            .join("quasar-sink")
            .join("token")
            .to_string_lossy()
            .into_owned()
    }
}

fn usage() -> String {
    let (dev, listen, token) = (device::AUTO, defaults::listen(), defaults::token_file());
    let mdns = if defaults::MDNS { "auto" } else { "off" };
    format!(
        "\
quasar-sink {version} — звук плеера прямо на ЦАП, бит в бит ({out})

  quasar-sink devices
      устройства вывода: что писать в --device (USB — с пометкой)
  quasar-sink caps [[--device] <устройство>]
      что принимает устройство: форматы, каналы, частоты (по умолчанию {dev})
  quasar-sink play <файл> [--device {dev}] [--dsd native|dop|pcm|auto] [--dsd-rate <кГц>|max]
                   [--dsd-filter <фильтр>] [--resample best|high|fast|never]
                   [--dump <файл>] [--dump-rate <Гц>] [--format <формат>]
      играет файл: PCM — на его частоте и разрядности, DSD — как есть (или DoP, или PCM:
      --dsd-rate 88.2 (по умолчанию), 176.4, 352.8, 705.6, 1411.2 или max — самая высокая,
      какую берёт ЦАП; у DSD семейства 48 кГц — 96 … 1536; --dsd-filter — фильтр, слова
      через «-»: sharp (по умолчанию: ровно до 40 кГц) или soft (мягкий спад: ровно до
      22 кГц, звон втрое короче), linear (по умолчанию) или minimum (без звона до звука),
      normal (по умолчанию) или wide (от 176,4 кГц и DSD128: полоса до 80 кГц, у DSD128 —
      до 50), например wide-soft-minimum);
      частоту PCM, которую ЦАП не берёт (Bluetooth — только 44,1 кГц), пересчитывает в
      ближайшую, какую берёт, — уже не бит в бит; --resample — качество: best (по умолчанию:
      170 дБ, полоса 95%), high (120 дБ, 90%: втрое дешевле), fast (90 дБ, 80%) или never
      (не играть, только бит в бит);
      --dump пишет то, что ушло бы в устройство, в файл (ЦАП не открывается; формат —
      --format, по умолчанию S32_LE или DSD_U32_BE; --dump-rate — частота, будто ЦАП
      берёт только её)
  quasar-sink serve [--listen {listen}] [--device {dev}] [--dsd native|dop|pcm|auto]
                    [--dsd-rate <кГц>|max] [--dsd-filter <фильтр>] [--token-file <файл>]
                    [--state <папка>] [--mdns <имя>|auto|off] [--alias <имя>] [--no-auto-token] [--resample best|high|fast|never]
                    [--dump <файл> [--realtime] [--dump-rate <Гц>]]
      служба: играет то, что шлёт плеер сайта (WebSocket); ЦАП занимает, только пока
      играет; --mdns — имя <имя>.local в сети (по умолчанию {mdns}); --alias — короткое имя
      в плеере («Pi»; или переменная QS_ALIAS; страница службы его меняет); --dump — звук в файл
      вместо ЦАП (проверка), --realtime — в темпе ЦАПа; токен по умолчанию — {token};
      токен сам получает расширение браузера или quasar-sink другого компьютера с адреса
      локальной сети (не адреса интернета) или страница сайта с этого же компьютера — один раз, час после запуска (сопряжение;
      снова на 10 минут — pair, меню значка, подключённый плеер); --no-auto-token — только вручную
      (общая или гостевая сеть); --state — папка своего ключа и известных плееров (рядом с
      токеном, у системной службы — /var/lib/quasar-sink)
  quasar-sink token --new [<файл>]
      новый токен спаривания в файл (только владельцу)
  quasar-sink pair [--token-file <файл>] [--port <порт>]
      подключить ещё один плеер (телефон, браузер): работающая служба этого компьютера 10 минут
      ждёт одного нового; то же — в подключённом плеере и на странице службы
  quasar-sink reset --yes [--token-file <файл>] [--port <порт>]
      забыть владельца, гостей, браузеры и сайты: новый ключ и новый токен, устройство ждёт
      нового владельца; настройки звука остаются. На Linux то же — пять включений питания
      подряд, каждое меньше минуты
  quasar-sink send ws://<хост>:7700 <файл> [--token-file <файл>] [--pause <с>,<с>] [--output <выход>]
      проверка: играет файл через работающий serve, как страница
  quasar-sink service start [ключи serve] | stop | restart | status
      macOS: tray службой пользователя (launchd) — при входе в систему, перезапуск,
      журнал ~/Library/Logs/quasar-sink.log; токена нет — создаётся
  quasar-sink tray [ключи serve]
      serve со значком: Windows — у часов (его запускает quasar-sink-tray.exe без окна;
      журнал %LOCALAPPDATA%\\quasar-sink\\quasar-sink.log), macOS — в строке меню, Linux —
      в трее рабочего стола (токен ~/.config/quasar-sink/token, журнал
      ~/.local/state/quasar-sink/quasar-sink.log, «Запускать при входе» — автозапуск XDG);
      без экрана — без значка; токена нет — создаётся
  quasar-sink browser install | remove
      расширение браузера само берёт адрес и токен службы этого компьютера (Chrome, Chromium,
      Edge, Brave; native messaging — только нашему расширению): манифест для браузеров
      этого пользователя (на macOS делает сам Homebrew)
  quasar-sink --version

  Устройство: {dev} — USB-ЦАП (выход системы по умолчанию, если он USB, иначе первый), а без него — {sys}; ищется
  заново при каждом открытии: ЦАП можно включить или подключить потом.
  Или {devices}
",
        version = env!("CARGO_PKG_VERSION"),
        out = hw::NAME,
        devices = DEVICE_HELP,
        sys = SYSTEM_OUTPUT,
    )
}

#[cfg(target_os = "linux")]
const DEVICE_HELP: &str = "hw:<карта>,<устройство> или hw:CARD=<имя>,DEV=<n> (ALSA, монопольно)";
#[cfg(not(target_os = "linux"))]
const DEVICE_HELP: &str = "default (системное), id из devices или часть названия (монопольно, свои выходы Mac — в общем доступе; DSD — DoP)";
#[cfg(target_os = "linux")]
const SYSTEM_OUTPUT: &str = "hw:0,0";
#[cfg(not(target_os = "linux"))]
const SYSTEM_OUTPUT: &str = "выход системы по умолчанию";

fn main() {
    // a person's own computer: the log in its local time, with the offset
    qlog::local_with(zone::offset);
    if let Err(e) = run() {
        qlog::error!("{e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("devices") => {
            devices();
            Ok(())
        }
        Some("caps") => caps(&args[1..]),
        Some("play") => play(&args[1..]),
        Some("serve") => serve(&args[1..]),
        Some("send") => send(&args[1..]),
        Some(w @ ("pair" | "reset")) => tell_service(w, &args[1..]),
        Some("service") => service(&args[1..]),
        Some("tray") => tray(&args[1..]),
        // started by the browser for our extension (native messaging; see browser.rs)
        Some(o) if o.starts_with("chrome-extension://") => browser::host(o),
        Some("browser") => match args.get(1).map(String::as_str) {
            Some("install") => browser::install(),
            Some("remove") => browser::remove(),
            _ => bail!("quasar-sink browser install | remove"),
        },
        Some("token") => match args.get(1..).unwrap_or_default() {
            [flag, rest @ ..] if flag == "--new" && rest.len() <= 1 => {
                let file = rest.first().cloned().unwrap_or_else(defaults::token_file);
                if let Some(dir) = std::path::Path::new(&file).parent()
                    && !dir.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(dir)
                        .with_context(|| format!("{}: не создаётся", dir.display()))?;
                }
                // not printed: a terminal's history and logs keep what is shown
                serve::write_token(&file)?;
                println!("новый токен — в {file}");
                Ok(())
            }
            _ => bail!("quasar-sink token --new [<файл>]"),
        },
        Some("--version" | "version") => {
            println!("quasar-sink {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            print!("{}", usage());
            Ok(())
        }
    }
}

/// Rates asked of the device one by one (the range alone does not say which it takes).
const RATES: [u32; 14] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
    1_411_200, 1_536_000, 2_822_400, 3_072_000,
];

fn devices() {
    let all = hw::list();
    if all.is_empty() {
        println!("устройств вывода нет");
    }
    for d in all {
        let mut tags = Vec::new();
        if d.usb {
            tags.push("USB");
        }
        if d.default {
            tags.push("по умолчанию");
        }
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", tags.join(", "))
        };
        println!("{}{tags}\n    --device {}", d.name, quote(&d.spec));
    }
}

/// `s` as one shell argument (quoted when it has more than letters and `:,.-_=`).
fn quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || ":,.-_=".contains(c))
    {
        s.to_string()
    } else {
        format!("\"{s}\"")
    }
}

/// `caps [--device] [<device>]` (the flag as `devices` prints it, or the bare name).
fn caps(args: &[String]) -> Result<()> {
    let spec = match args {
        [] => device::AUTO,
        [d] if d != "--device" => d.as_str(),
        [f, d] if f == "--device" => d.as_str(),
        _ => bail!("caps [--device] <устройство>"),
    };
    let path = device::path(spec)?;
    let c = hw::caps(&path)?;
    println!("{spec} ({path})");
    println!(
        "  каналы: {}–{}, частота: {}–{} Гц",
        c.channels.0, c.channels.1, c.rates.0, c.rates.1
    );
    for f in &c.formats {
        let rates: Vec<String> = RATES
            .iter()
            .filter(|&&r| hw::takes(&path, *f, 2, r).unwrap_or(false))
            .map(|r| r.to_string())
            .collect();
        println!("  {:<11} {}", f.name(), rates.join(" "));
    }
    Ok(())
}

/// Where the sound goes: the device, or a file (`--dump`).
enum Sink {
    Device(hw::Pcm, u32),
    Dump(std::io::BufWriter<std::fs::File>),
}

impl Sink {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        match self {
            Self::Device(pcm, underruns) => pcm.write(bytes, underruns),
            Self::Dump(f) => Ok(f.write_all(bytes)?),
        }
    }
}

/// `--dump-rate`: frames a second, 8000 … 768000.
fn parse_rate(s: &str) -> Result<u32> {
    s.parse::<u32>()
        .ok()
        .filter(|r| (8_000..=768_000).contains(r))
        .with_context(|| format!("частота: от 8000 до 768000 Гц, не «{s}»"))
}

fn play(args: &[String]) -> Result<()> {
    let mut file = None;
    let mut device = device::AUTO.to_string();
    let mut way = DsdWay {
        mode: DsdMode::Auto,
        up: 1,
        filter: device::Filter::default(),
    };
    let mut dump = None;
    let mut dump_rate = None;
    let mut resample = device::Resample::default();
    let mut format = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--device" => device = value()?.clone(),
            "--dsd" => way.mode = DsdMode::parse(value()?)?,
            "--dsd-rate" => way.up = DsdWay::parse_up(value()?)?,
            "--dsd-filter" => way.filter = DsdWay::parse_filter(value()?)?,
            "--resample" => resample = device::Resample::parse(value()?)?,
            "--dump" => dump = Some(value()?.clone()),
            "--dump-rate" => dump_rate = Some(parse_rate(value()?)?),
            "--format" => {
                let v = value()?;
                format = Some(
                    Format::ALL
                        .into_iter()
                        .find(|f| f.name().eq_ignore_ascii_case(v))
                        .with_context(|| format!("--format: нет формата {v}"))?,
                );
            }
            f if file.is_none() && !f.starts_with("--") => file = Some(f.to_string()),
            f => bail!("лишний аргумент: {f}"),
        }
    }
    let file = file.context("нужен файл")?;
    let mut src = Source::open(&file)?;

    // the first sound: then the decoder knows the stream's kind
    let mut pcm_buf = vec![0f32; 16_384];
    let mut dsd_buf = vec![0u8; 65_536];
    let first = if src.is_dsd() {
        src.read_dsd(&mut dsd_buf)?
    } else {
        src.read_pcm(&mut pcm_buf)?
    };
    let kind = match src.kind() {
        Some(k) if first > 0 => k,
        _ => bail!("{file}: звука нет"),
    };

    if dump_rate.is_some() && dump.is_none() {
        bail!("--dump-rate — только вместе с --dump");
    }
    // the device's format and rate
    let out = match (&dump, format) {
        (_, Some(f)) => device::forced(kind, f),
        (Some(_), None) => device::assume(kind, way, dump_rate, resample)?,
        (None, None) => device::choose(&device::path(&device)?, kind, way, resample)?,
    };
    let mut sink = match &dump {
        Some(d) => Sink::Dump(std::io::BufWriter::new(
            std::fs::File::create(d).with_context(|| format!("{d}: не создаётся"))?,
        )),
        None => Sink::Device(device::open(&device::path(&device)?, out)?, 0),
    };
    let what = match kind {
        Kind::Pcm { rate, bits } => format!(
            "{} {rate} Гц, {}",
            src.format.to_uppercase(),
            if bits > 0 {
                format!("{bits} бит")
            } else {
                "с потерями".to_string()
            }
        ),
        Kind::Dsd { rate, .. } => format!("DSD{} ({rate} Гц)", rate / 44_100),
    };
    let to = match &sink {
        Sink::Device(p, _) => format!(
            "{}, буфер {} кадров, период {}, {}",
            out.describe(),
            p.buffer,
            p.period,
            p.describe()
        ),
        Sink::Dump(_) => format!("{}: {}", dump.as_deref().unwrap_or(""), out.describe()),
    };
    qlog::info!("{what} → {to}");
    let fmt = out.format;

    let start = std::time::Instant::now();
    let mut bytes = Vec::with_capacity(1 << 18);
    let mut frames_in = 0u64;
    match kind {
        Kind::Pcm { bits, .. } => {
            let mut rs = out
                .from
                .map(|(from, q)| out::Resampled::new(from, out.rate, q));
            let mut n = first;
            loop {
                if n == 0 {
                    break;
                }
                bytes.clear();
                match &mut rs {
                    Some(r) => r.put(&pcm_buf[..n], fmt, &mut bytes),
                    None => out::pcm(&pcm_buf[..n], bits, fmt, &mut bytes),
                }
                sink.write(&bytes)?;
                frames_in += n as u64 / 2;
                n = src.read_pcm(&mut pcm_buf)?;
            }
            if let Some(r) = &mut rs {
                bytes.clear();
                r.finish(fmt, &mut bytes);
                sink.write(&bytes)?;
            }
        }
        Kind::Dsd { .. } => {
            let mut conv = out::Dsd::new();
            let mut n = first;
            loop {
                if n == 0 {
                    break;
                }
                bytes.clear();
                conv.put(&dsd_buf[..n], out, &mut bytes);
                sink.write(&bytes)?;
                frames_in += n as u64 / 2;
                n = src.read_dsd(&mut dsd_buf)?;
            }
        }
    }
    let underruns = match &mut sink {
        Sink::Device(p, u) => {
            p.drain()?;
            *u
        }
        Sink::Dump(f) => {
            f.flush()?;
            0
        }
    };
    let secs = match kind {
        Kind::Pcm { rate, .. } => frames_in as f64 / f64::from(rate),
        Kind::Dsd { rate, .. } => frames_in as f64 * 8.0 / f64::from(rate),
    };
    qlog::info!(
        "конец: {secs:.2} с звука за {:.2} с{}",
        start.elapsed().as_secs_f64(),
        if underruns > 0 {
            format!(", опустошений буфера: {underruns}")
        } else {
            String::new()
        }
    );
    Ok(())
}

fn serve(args: &[String]) -> Result<()> {
    // macOS: the agent of `service` is the icon's, also when its file still says `serve`
    // (written before 0.15.0, and not rewritten: an upgrade's hook may not run)
    #[cfg(target_os = "macos")]
    if std::env::var("XPC_SERVICE_NAME").as_deref() == Ok(launchd::LABEL) {
        return tray(args);
    }
    let (mut o, token_file) = serve_options(args)?;
    o.token = serve::read_token(&token_file)?;
    // switched off and on again and again: a device with no screen
    o.starts = cfg!(target_os = "linux");
    // the browser extension's way to this service (see browser::ensure)
    #[cfg(target_os = "macos")]
    browser::ensure();
    serve::serve(o)
}

/// `serve`'s keys → its options (the token not read yet) and the token's file.
fn serve_options(args: &[String]) -> Result<(serve::Options, String)> {
    let mut o = serve::Options {
        listen: defaults::listen(),
        device: device::AUTO.into(),
        dsd: DsdWay {
            mode: DsdMode::Auto,
            up: 1,
            filter: device::Filter::default(),
        },
        token: String::new(),
        dump: None,
        realtime: false,
        mdns: defaults::MDNS.then(serve::default_label),
        auto_token: true,
        devices: None,
        sites: None,
        resample: device::Resample::default(),
        dump_rate: None,
        alias: None,
        state: None,
        starts: false,
    };
    let mut token_file = defaults::token_file();
    let mut state = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--state" => state = Some(std::path::PathBuf::from(value()?)),
            "--listen" => o.listen = value()?.clone(),
            "--device" => o.device = value()?.clone(),
            "--dsd" => o.dsd.mode = DsdMode::parse(value()?)?,
            "--dsd-rate" => o.dsd.up = DsdWay::parse_up(value()?)?,
            "--dsd-filter" => o.dsd.filter = DsdWay::parse_filter(value()?)?,
            "--token-file" => token_file = value()?.clone(),
            "--no-auto-token" => o.auto_token = false,
            "--dump" => o.dump = Some(value()?.clone()),
            "--realtime" => o.realtime = true,
            "--resample" => o.resample = device::Resample::parse(value()?)?,
            "--dump-rate" => o.dump_rate = Some(parse_rate(value()?)?),
            "--alias" => {
                let v = value()?;
                o.alias = Some(alias::clean(v).with_context(|| {
                    format!(
                        "--alias: от 1 до {} знаков, без <>\"&\\, не «{v}»",
                        alias::MAX
                    )
                })?);
            }
            "--mdns" => {
                o.mdns = match value()?.as_str() {
                    "off" => None,
                    "auto" => Some(serve::default_label()),
                    l if serve::valid_label(l) => Some(l.to_string()),
                    l => bail!("--mdns: имя из a–z, 0–9 и «-» (до 63), не «{l}»"),
                }
            }
            f => bail!("лишний аргумент: {f}"),
        }
    }
    // the service's settings on Linux (install.sh): the alias in QS_ALIAS, if the key is not given
    // (a bad one is said and left out: the service still starts)
    if o.alias.is_none()
        && let Some(v) = std::env::var("QS_ALIAS")
            .ok()
            .filter(|v| !v.trim().is_empty())
    {
        o.alias = alias::clean(&v);
        if o.alias.is_none() {
            qlog::warn!(
                "QS_ALIAS: от 1 до {} знаков, без <>\"&\\, не «{v}» — без псевдонима",
                alias::MAX
            );
        }
    }
    if o.realtime && o.dump.is_none() {
        bail!("--realtime — только вместе с --dump");
    }
    if o.dump_rate.is_some() && o.dump.is_none() {
        bail!("--dump-rate — только вместе с --dump");
    }
    // the devices in the network a page is carried to: beside the token
    o.devices = Some(std::path::Path::new(&token_file).with_file_name("devices.json"));
    // the sites allowed without the extension (`page`, `sites`): beside it too
    o.sites = Some(std::path::Path::new(&token_file).with_file_name("sites.json"));
    // the service's own key and the players it knows
    o.state = state.or_else(|| Some(door::state_dir(&token_file)));
    Ok((o, token_file))
}

#[cfg(target_os = "macos")]
fn service(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("start") => {
            // the keys are serve's: checked as serve would, before the agent has them
            serve_options(&args[1..])?;
            launchd::start(&args[1..])
        }
        Some("stop") if args.len() == 1 => launchd::stop(),
        Some("restart") if args.len() == 1 => launchd::restart(),
        Some("status") | None if args.len() <= 1 => launchd::status(),
        _ => bail!("quasar-sink service start [ключи serve] | stop | restart | status"),
    }
}

#[cfg(not(target_os = "macos"))]
fn service(_args: &[String]) -> Result<()> {
    #[cfg(target_os = "linux")]
    bail!("на Linux служба ставится install.sh (OpenRC или systemd), см. README");
    #[cfg(windows)]
    bail!("на Windows служба — значок у часов: quasar-sink-tray.exe (ставит установщик)");
}

/// Windows: the service with an icon by the clock, `serve`'s keys (see tray.rs).
#[cfg(windows)]
fn tray(args: &[String]) -> Result<()> {
    let (o, token_file) = serve_options(args)?;
    tray::run(o, &token_file)
}

/// macOS: the service with an icon in the menu bar (see menubar.rs).
#[cfg(target_os = "macos")]
fn tray(args: &[String]) -> Result<()> {
    let (o, token_file) = serve_options(args)?;
    menubar::run(o, &token_file)
}

/// Linux with a desktop: the service with an icon in the tray (see sni.rs); the token —
/// the user's own, unless named.
#[cfg(target_os = "linux")]
fn tray(args: &[String]) -> Result<()> {
    let mut args = args.to_vec();
    if !args.iter().any(|a| a == "--token-file") {
        args.extend(["--token-file".to_string(), sni::token_file()]);
    }
    let (o, token_file) = serve_options(&args)?;
    sni::run(o, &token_file)
}

/// `pair`: the running service of this computer lets one more player in; `reset`: it
/// forgets everybody.
fn tell_service(what: &str, args: &[String]) -> Result<()> {
    let mut token_file = defaults::token_file();
    let mut port = serve::PORT;
    let mut sure = what != "reset";
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--token-file" => token_file = value()?.clone(),
            "--port" => port = value()?.parse().context("--port: число")?,
            "--yes" if !sure => sure = true,
            f => bail!("лишний аргумент: {f}"),
        }
    }
    if !sure {
        bail!(
            "сброс забудет владельца, гостей, браузеры и сайты: подключать их придётся заново. Выполнить: quasar-sink reset --yes"
        );
    }
    let token = door::token(&token_file)?;
    let url = format!("ws://127.0.0.1:{port}");
    if what == "reset" {
        client::reset(&url, &token)?;
        println!("Сброшено: устройство ждёт нового владельца.");
        return Ok(());
    }
    let secs = client::pair(&url, &token)?;
    println!(
        "Подключение открыто на {} мин: на новом плеере нажмите «найти» или «подключить».",
        secs / 60
    );
    Ok(())
}

fn send(args: &[String]) -> Result<()> {
    let mut url = None;
    let mut file = None;
    let mut token_file = defaults::token_file();
    let (mut pause, mut output) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--token-file" => token_file = value()?.clone(),
            "--output" => output = Some(value()?.clone()),
            "--pause" => {
                let v = value()?;
                let (at, len) = v.split_once(',').context("--pause <с>,<с>")?;
                pause = Some((at.parse()?, len.parse()?));
            }
            u if url.is_none() && u.starts_with("ws://") => url = Some(u.to_string()),
            f if file.is_none() && !f.starts_with("--") => file = Some(f.to_string()),
            f => bail!("лишний аргумент: {f}"),
        }
    }
    client::send(&client::Options {
        url: url.context("нужен адрес ws://<хост>:<порт>")?,
        file: file.context("нужен файл")?,
        token: serve::read_token(&token_file)?,
        pause,
        output,
    })
}
