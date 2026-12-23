//! The outputs of Windows: WASAPI exclusive (every device, DSD as DoP) and ASIO (a DAC
//! maker's driver; native DSD when the driver has it). A device named `asio:<driver>` is
//! an ASIO driver, any other a WASAPI endpoint.

use crate::format::{Caps, Format, Listed};
use crate::{asio, wasapi};
use anyhow::Result;

/// The output's name (for the log).
pub const NAME: &str = "WASAPI, ASIO";
/// The device when none is named: the system's default output (WASAPI).
pub const DEFAULT: &str = wasapi::DEFAULT;

pub fn list() -> Vec<Listed> {
    let mut v = wasapi::list();
    v.extend(asio::list());
    v
}

pub fn device_path(spec: &str) -> Result<String> {
    match asio::name_of(spec) {
        Some(_) => asio::device_path(spec),
        None => wasapi::device_path(spec),
    }
}

pub fn caps(path: &str) -> Result<Caps> {
    match asio::name_of(path) {
        Some(_) => asio::caps(path),
        None => wasapi::caps(path),
    }
}

/// `takes` with the samples reaching the device as integers: here always so.
pub fn exact(path: &str, format: Format, rate: u32) -> Result<bool> {
    takes(path, format, 2, rate)
}

pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    match asio::name_of(path) {
        Some(_) => asio::takes(path, format, channels, rate),
        None => wasapi::takes(path, format, channels, rate),
    }
}

/// Calls `f` when an endpoint comes or goes, or another becomes the default. An ASIO
/// driver is no device: it is there whether its DAC is or not.
pub fn watch(f: impl Fn() + Send + Sync + 'static) -> Result<()> {
    wasapi::watch(f)
}

/// Whether the output at `path` leaves the system's default as it is while it plays, so
/// that `auto` may follow another default.
pub fn follows(_path: &str) -> bool {
    true
}

/// The outputs' own threads have their priority (MMCSS, the driver's).
pub fn realtime(_prio: i32) -> bool {
    true
}

enum Inner {
    Wasapi(wasapi::Pcm),
    Asio(asio::Pcm),
}

/// An open device of either output.
pub struct Pcm {
    inner: Inner,
    pub buffer: u64,
    pub period: u64,
}

impl Pcm {
    pub fn open(
        path: &str,
        format: Format,
        channels: u32,
        rate: u32,
        buffer_us: u32,
        period_us: u32,
    ) -> Result<Self> {
        Ok(match asio::name_of(path) {
            Some(_) => {
                let p = asio::Pcm::open(path, format, channels, rate, buffer_us)?;
                Self {
                    buffer: p.buffer,
                    period: p.period,
                    inner: Inner::Asio(p),
                }
            }
            None => {
                let p = wasapi::Pcm::open(path, format, channels, rate, buffer_us, period_us)?;
                Self {
                    buffer: p.buffer,
                    period: p.period,
                    inner: Inner::Wasapi(p),
                }
            }
        })
    }

    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        match &mut self.inner {
            Inner::Wasapi(p) => p.write(bytes, underruns),
            Inner::Asio(p) => p.write(bytes, underruns),
        }
    }

    pub fn delay(&self) -> u64 {
        match &self.inner {
            Inner::Wasapi(p) => p.delay(),
            Inner::Asio(p) => p.delay(),
        }
    }

    pub fn cut(&mut self) -> Result<()> {
        match &mut self.inner {
            Inner::Wasapi(p) => p.cut(),
            Inner::Asio(p) => p.cut(),
        }
    }

    pub fn drain(&mut self) -> Result<()> {
        match &mut self.inner {
            Inner::Wasapi(p) => p.drain(),
            Inner::Asio(p) => p.drain(),
        }
    }

    pub fn describe(&self) -> String {
        match &self.inner {
            Inner::Wasapi(p) => p.describe(),
            Inner::Asio(p) => p.describe(),
        }
    }
}
