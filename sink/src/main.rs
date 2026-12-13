//! quasar-sink: the player's sound straight to an audio device, bit for bit.
//!
//! The engine (audiocore) decodes natively; PCM goes to the device at the source's own
//! rate and depth (no resampling, no volume in software), DSD as it is — native DSD
//! (`DSD_U32_BE` …) or DoP. Linux, ALSA `hw:` devices (exclusive).
//!
//! `serve` plays what the site's player sends over the network (its worklet's protocol
//! on a WebSocket, see `serve`); `play` plays a local file, `caps` tells what a device
//! takes, `send` plays a local file through a `serve` (a check).
#![deny(unsafe_code)] // only `alsa` allows it, for the device's ioctls

#[global_allocator]
static ALLOC: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

mod alsa;
mod client;
mod device;
mod fetch;
mod mdns;
mod net;
mod out;
mod serve;
mod source;
mod stream;
mod vis;

use alsa::Format;
use anyhow::{Context, Result, bail};
use device::DsdMode;
use source::Source;
use std::io::Write;
use stream::Kind;

const USAGE: &str = "\
quasar-sink — звук плеера прямо на ЦАП, бит в бит

  quasar-sink caps [устройство]
      что принимает устройство: форматы, каналы, частоты (по умолчанию hw:0,0)
  quasar-sink play <файл> [--device hw:CARD=DAC,DEV=0] [--dsd native|dop|auto]
                   [--dump <файл>] [--format <формат>]
      играет файл: PCM — на его частоте и разрядности, DSD — как есть;
      --dump пишет то, что ушло бы в устройство, в файл (ЦАП не открывается; формат —
      --format, по умолчанию S32_LE или DSD_U32_BE)
  quasar-sink serve [--listen [::]:7700] [--device hw:0,0] [--dsd native|dop|auto]
                    [--token-file /etc/quasar-sink/token] [--mdns <имя>|auto|off] [--dump <файл> [--realtime]]
      служба: играет то, что шлёт плеер сайта по сети (WebSocket, IPv6 и IPv4); ЦАП
      занимает, только пока играет; по mDNS отвечает как <имя>.local (по умолчанию
      quasar-<хост>); --dump — звук в файл вместо ЦАП (проверка), --realtime —
      в темпе ЦАПа (с ним проверяются позиция и звук анализатора)
  quasar-sink token --new <файл>
      новый токен спаривания в файл (только владельцу, 0600)
  quasar-sink send ws://<хост>:7700 <файл> [--token-file <файл>] [--pause <с>,<с>]
      проверка: играет файл через работающий serve, как страница
  quasar-sink --version
";

fn main() {
    if let Err(e) = run() {
        qlog::error!("{e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("caps") => caps(args.get(1).map_or("hw:0,0", String::as_str)),
        Some("play") => play(&args[1..]),
        Some("serve") => serve(&args[1..]),
        Some("send") => send(&args[1..]),
        Some("token") => match args.get(1..).unwrap_or_default() {
            [flag, file] if flag == "--new" => {
                // not printed: a terminal's history and logs keep what is shown
                serve::write_token(file)?;
                println!("новый токен — в {file} (показать: cat {file})");
                Ok(())
            }
            _ => bail!("quasar-sink token --new <файл>"),
        },
        Some("--version" | "version") => {
            println!("quasar-sink {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            print!("{USAGE}");
            Ok(())
        }
    }
}

/// Rates asked of the device one by one (the range alone does not say which it takes).
const RATES: [u32; 14] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
    1_411_200, 1_536_000, 2_822_400, 3_072_000,
];

fn caps(spec: &str) -> Result<()> {
    let path = alsa::device_path(spec)?;
    let c = alsa::caps(&path)?;
    println!("{spec} ({path})");
    println!(
        "  каналы: {}–{}, частота: {}–{} Гц",
        c.channels.0, c.channels.1, c.rates.0, c.rates.1
    );
    for f in &c.formats {
        let rates: Vec<String> = RATES
            .iter()
            .filter(|&&r| alsa::takes(&path, *f, 2, r).unwrap_or(false))
            .map(|r| r.to_string())
            .collect();
        println!("  {:<11} {}", f.name(), rates.join(" "));
    }
    Ok(())
}

/// Where the sound goes: the device, or a file (`--dump`).
enum Sink {
    Device(alsa::Pcm, u32),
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

fn play(args: &[String]) -> Result<()> {
    let mut file = None;
    let mut device = "hw:0,0".to_string();
    let mut mode = DsdMode::Auto;
    let mut dump = None;
    let mut format = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--device" => device = value()?.clone(),
            "--dsd" => mode = DsdMode::parse(value()?)?,
            "--dump" => dump = Some(value()?.clone()),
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

    // the device's format and rate
    let out = match (&dump, format) {
        (_, Some(f)) => device::forced(kind, f),
        (Some(_), None) => device::assume(kind, mode),
        (None, None) => device::choose(&alsa::device_path(&device)?, kind, mode)?,
    };
    let mut sink = match &dump {
        Some(d) => Sink::Dump(std::io::BufWriter::new(
            std::fs::File::create(d).with_context(|| format!("{d}: не создаётся"))?,
        )),
        None => Sink::Device(device::open(&alsa::device_path(&device)?, out)?, 0),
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
            "{device}: {}, буфер {} кадров, период {}, ALSA {}",
            out.describe(),
            p.buffer,
            p.period,
            p.protocol()
        ),
        Sink::Dump(_) => format!("{}: {}", dump.as_deref().unwrap_or(""), out.describe()),
    };
    qlog::info!("{what} → {to}");
    let (fmt, dop) = (out.format, out.dop);

    let start = std::time::Instant::now();
    let mut bytes = Vec::with_capacity(1 << 18);
    let mut frames_in = 0u64;
    match kind {
        Kind::Pcm { bits, .. } => {
            let mut n = first;
            loop {
                if n == 0 {
                    break;
                }
                bytes.clear();
                out::pcm(&pcm_buf[..n], bits, fmt, &mut bytes);
                sink.write(&bytes)?;
                frames_in += n as u64 / 2;
                n = src.read_pcm(&mut pcm_buf)?;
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
                conv.convert(&dsd_buf[..n], fmt, dop, &mut bytes);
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

/// The default token file of the service.
const TOKEN_FILE: &str = "/etc/quasar-sink/token";

fn serve(args: &[String]) -> Result<()> {
    let mut o = serve::Options {
        listen: format!("[::]:{}", serve::PORT),
        device: "hw:0,0".into(),
        mode: DsdMode::Auto,
        token: String::new(),
        dump: None,
        realtime: false,
        mdns: Some(mdns::default_label()),
    };
    let mut token_file = TOKEN_FILE.to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--listen" => o.listen = value()?.clone(),
            "--device" => o.device = value()?.clone(),
            "--dsd" => o.mode = DsdMode::parse(value()?)?,
            "--token-file" => token_file = value()?.clone(),
            "--dump" => o.dump = Some(value()?.clone()),
            "--realtime" => o.realtime = true,
            "--mdns" => {
                o.mdns = match value()?.as_str() {
                    "off" => None,
                    "auto" => Some(mdns::default_label()),
                    l if mdns::valid_label(l) => Some(l.to_string()),
                    l => bail!("--mdns: имя из a–z, 0–9 и «-» (до 63), не «{l}»"),
                }
            }
            f => bail!("лишний аргумент: {f}"),
        }
    }
    if o.realtime && o.dump.is_none() {
        bail!("--realtime — только вместе с --dump");
    }
    o.token = serve::read_token(&token_file)?;
    serve::serve(o)
}

fn send(args: &[String]) -> Result<()> {
    let mut url = None;
    let mut file = None;
    let mut token_file = TOKEN_FILE.to_string();
    let mut pause = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().with_context(|| format!("{a}: нужно значение"));
        match a.as_str() {
            "--token-file" => token_file = value()?.clone(),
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
    })
}
