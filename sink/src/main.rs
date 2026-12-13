//! quasar-sink: the player's sound straight to an audio device, bit for bit.
//!
//! The engine (audiocore) decodes natively; PCM goes to the device at the source's own
//! rate and depth (no resampling, no volume in software), DSD as it is — native DSD
//! (`DSD_U32_BE` …) or DoP. Linux, ALSA `hw:` devices (exclusive).
//!
//! This first version plays a local file (`play`) and tells what a device takes (`caps`);
//! the page's protocol over the network comes next (roadmap 18).
#![deny(unsafe_code)] // only `alsa` allows it, for the device's ioctls

#[global_allocator]
static ALLOC: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

mod alsa;
mod out;
mod source;

use alsa::Format;
use anyhow::{Context, Result, bail};
use source::{Kind, Source};
use std::io::Write;

const USAGE: &str = "\
quasar-sink — звук плеера прямо на ЦАП, бит в бит

  quasar-sink caps [устройство]
      что принимает устройство: форматы, каналы, частоты (по умолчанию hw:0,0)
  quasar-sink play <файл> [--device hw:CARD=DAC,DEV=0] [--dsd native|dop|auto]
                   [--dump <файл>] [--format <формат>]
      играет файл: PCM — на его частоте и разрядности, DSD — как есть;
      --dump пишет то, что ушло бы в устройство, в файл (ЦАП не открывается; формат —
      --format, по умолчанию S32_LE или DSD_U32_BE)
  quasar-sink --version
";

/// The device's buffer and its periods.
const BUFFER_US: u32 = 500_000;
const PERIOD_US: u32 = 10_000;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DsdMode {
    Native,
    Dop,
    Auto,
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
            "--dsd" => {
                mode = match value()?.as_str() {
                    "native" => DsdMode::Native,
                    "dop" => DsdMode::Dop,
                    "auto" => DsdMode::Auto,
                    m => bail!("--dsd: native, dop или auto, не «{m}»"),
                }
            }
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
    let first = if file_is_dsd(&file) {
        src.read_dsd(&mut dsd_buf)?
    } else {
        src.read_pcm(&mut pcm_buf)?
    };
    let kind = match src.kind() {
        Some(k) if first > 0 => k,
        _ => bail!("{file}: звука нет"),
    };

    // the device's format and rate
    let path = if dump.is_none() {
        Some(alsa::device_path(&device)?)
    } else {
        None
    };
    let (fmt, rate, dop) = match kind {
        Kind::Pcm { rate, bits, .. } => {
            let f = match (format, &path) {
                (Some(f), _) => f,
                (None, None) => Format::S32Le,
                (None, Some(p)) => pick(p, pcm_formats(bits), 2, |_| rate)?.0,
            };
            (f, rate, false)
        }
        Kind::Dsd { rate } => {
            let native = [
                Format::DsdU32Be,
                Format::DsdU32Le,
                Format::DsdU16Be,
                Format::DsdU16Le,
                Format::DsdU8,
            ];
            let dop_formats = [Format::S32Le, Format::S24Le, Format::S24_3Le];
            let device_rate = |f: Format, dop: bool| {
                if dop {
                    rate / 16
                } else {
                    rate / 8 / f.bytes() as u32
                }
            };
            match (format, &path) {
                (Some(f), _) => {
                    let dop = !f.name().starts_with("DSD");
                    (f, device_rate(f, dop), dop)
                }
                (None, None) => {
                    let dop = mode == DsdMode::Dop;
                    let f = if dop { Format::S32Le } else { Format::DsdU32Be };
                    (f, device_rate(f, dop), dop)
                }
                (None, Some(p)) => {
                    let try_native = mode != DsdMode::Dop;
                    let try_dop = mode != DsdMode::Native;
                    let found = try_native
                        .then(|| pick(p, native.to_vec(), 2, |f| device_rate(f, false)).ok())
                        .flatten()
                        .map(|(f, r)| (f, r, false))
                        .or_else(|| {
                            try_dop
                                .then(|| {
                                    pick(p, dop_formats.to_vec(), 2, |f| device_rate(f, true)).ok()
                                })
                                .flatten()
                                .map(|(f, r)| (f, r, true))
                        });
                    found.with_context(|| {
                        format!(
                            "{device}: не принимает DSD{} ни native, ни DoP",
                            rate / 44_100
                        )
                    })?
                }
            }
        }
    };

    let mut sink = match (&dump, &path) {
        (Some(d), _) => Sink::Dump(std::io::BufWriter::new(
            std::fs::File::create(d).with_context(|| format!("{d}: не создаётся"))?,
        )),
        (None, Some(p)) => Sink::Device(alsa::Pcm::open(p, fmt, 2, rate, BUFFER_US, PERIOD_US)?, 0),
        (None, None) => unreachable!(),
    };
    let what = match kind {
        Kind::Pcm {
            rate,
            bits,
            lossless,
        } => {
            format!(
                "{} {rate} Гц, {bits} бит{}",
                src.format,
                if lossless {
                    ""
                } else {
                    " (с потерями)"
                }
            )
        }
        Kind::Dsd { rate } => format!("DSD{} ({rate} Гц)", rate / 44_100),
    };
    let to = match &sink {
        Sink::Device(p, _) => format!(
            "{device}: {} {rate} Гц{}, буфер {} кадров, период {}, ALSA {}",
            fmt.name(),
            if dop { " DoP" } else { "" },
            p.buffer,
            p.period,
            p.protocol()
        ),
        Sink::Dump(_) => format!(
            "{}: {} {rate} Гц{}",
            dump.as_deref().unwrap_or(""),
            fmt.name(),
            if dop { " DoP" } else { "" }
        ),
    };
    qlog::info!("{what} → {to}");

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
        Kind::Dsd { rate } => frames_in as f64 * 8.0 / f64::from(rate),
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

fn file_is_dsd(file: &str) -> bool {
    let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ext == "dsf" || ext == "dff"
}

/// PCM formats for a source of `bits`, best first: never narrower than the source.
fn pcm_formats(bits: u32) -> Vec<Format> {
    let mut v = vec![Format::S32Le];
    if bits <= 24 {
        v.extend([Format::S24Le, Format::S24_3Le]);
    }
    if bits <= 16 {
        v.push(Format::S16Le);
    }
    v
}

/// The first of `formats` the device takes at its rate (`rate(format)`).
fn pick(
    path: &str,
    formats: Vec<Format>,
    channels: u32,
    rate: impl Fn(Format) -> u32,
) -> Result<(Format, u32)> {
    for f in &formats {
        let r = rate(*f);
        if alsa::takes(path, *f, channels, r)? {
            return Ok((*f, r));
        }
    }
    let names: Vec<&str> = formats.iter().map(|f| f.name()).collect();
    bail!(
        "{path}: не принимает ни один из {} на нужной частоте (без пересчёта не играем)",
        names.join(", ")
    )
}
