//! An ALSA playback device by the kernel's own interface: the device file
//! (`/dev/snd/pcmC<card>D<device>p`) and its ioctls, no libasound. What is written goes to
//! the hardware as it is: no plugin converts the format, the rate or the volume (`hw:`).
//!
//! The structures are the kernel's (`include/uapi/sound/asound.h`), laid out for a 64-bit
//! `long` (aarch64, x86_64).
#![allow(unsafe_code)] // ioctls on the device file: the only unsafe module

use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::os::raw::{c_int, c_long, c_ulong, c_void};

/// Sample formats (`SNDRV_PCM_FORMAT_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    S16Le,
    /// 24 bits in the low three bytes of four.
    S24Le,
    S32Le,
    /// 24 bits in three bytes.
    S24_3Le,
    DsdU8,
    DsdU16Le,
    DsdU32Le,
    DsdU16Be,
    DsdU32Be,
}

impl Format {
    fn code(self) -> u32 {
        match self {
            Self::S16Le => 2,
            Self::S24Le => 6,
            Self::S32Le => 10,
            Self::S24_3Le => 32,
            Self::DsdU8 => 48,
            Self::DsdU16Le => 49,
            Self::DsdU32Le => 50,
            Self::DsdU16Be => 51,
            Self::DsdU32Be => 52,
        }
    }

    pub const ALL: [Self; 9] = [
        Self::S16Le,
        Self::S24Le,
        Self::S32Le,
        Self::S24_3Le,
        Self::DsdU8,
        Self::DsdU16Le,
        Self::DsdU32Le,
        Self::DsdU16Be,
        Self::DsdU32Be,
    ];

    /// Bytes of one channel's sample.
    pub fn bytes(self) -> usize {
        match self {
            Self::DsdU8 => 1,
            Self::S16Le | Self::DsdU16Le | Self::DsdU16Be => 2,
            Self::S24_3Le => 3,
            Self::S24Le | Self::S32Le | Self::DsdU32Le | Self::DsdU32Be => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::S16Le => "S16_LE",
            Self::S24Le => "S24_LE",
            Self::S32Le => "S32_LE",
            Self::S24_3Le => "S24_3LE",
            Self::DsdU8 => "DSD_U8",
            Self::DsdU16Le => "DSD_U16_LE",
            Self::DsdU32Le => "DSD_U32_LE",
            Self::DsdU16Be => "DSD_U16_BE",
            Self::DsdU32Be => "DSD_U32_BE",
        }
    }
}

// --- the kernel's structures -----------------------------------------------------------

const MASKS: usize = 3; // access, format, subformat
const INTERVALS: usize = 12; // sample bits … tick time
const P_ACCESS: usize = 0;
const P_FORMAT: usize = 1;
const P_SUBFORMAT: usize = 2;
const P_CHANNELS: usize = 10;
const P_RATE: usize = 11;
const P_PERIOD_TIME: usize = 12;
const P_PERIOD_SIZE: usize = 13;
const P_BUFFER_TIME: usize = 16;
const P_BUFFER_SIZE: usize = 17;
const FIRST_INTERVAL: usize = 8;
const ACCESS_RW_INTERLEAVED: u32 = 3;
const SUBFORMAT_STD: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct Mask {
    bits: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    /// Bit 0 open min, 1 open max, 2 integer, 3 empty.
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HwParams {
    flags: u32,
    masks: [Mask; MASKS],
    mres: [Mask; 5],
    intervals: [Interval; INTERVALS],
    ires: [Interval; 9],
    rmask: u32,
    cmask: u32,
    info: u32,
    msbits: u32,
    rate_num: u32,
    rate_den: u32,
    fifo_size: c_ulong,
    reserved: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SwParams {
    tstamp_mode: c_int,
    period_step: u32,
    sleep_min: u32,
    avail_min: c_ulong,
    xfer_align: c_ulong,
    start_threshold: c_ulong,
    stop_threshold: c_ulong,
    silence_threshold: c_ulong,
    silence_size: c_ulong,
    boundary: c_ulong,
    proto: u32,
    tstamp_type: u32,
    reserved: [u8; 56],
}

#[repr(C)]
struct XferI {
    result: c_long,
    buf: *mut c_void,
    frames: c_ulong,
}

const _: () = assert!(std::mem::size_of::<HwParams>() == 608);
const _: () = assert!(std::mem::size_of::<SwParams>() == 136);
const _: () = assert!(std::mem::size_of::<XferI>() == 24);

/// `_IOC(dir, 'A', nr, size)` of the generic Linux layout (aarch64, x86_64).
const fn ioc(dir: c_ulong, nr: c_ulong, size: usize) -> c_ulong {
    dir << 30 | (size as c_ulong) << 16 | (b'A' as c_ulong) << 8 | nr
}
const W: c_ulong = 1;
const R: c_ulong = 2;
const PVERSION: c_ulong = ioc(R, 0x00, 4);
const HW_REFINE: c_ulong = ioc(W | R, 0x10, std::mem::size_of::<HwParams>());
const HW_PARAMS: c_ulong = ioc(W | R, 0x11, std::mem::size_of::<HwParams>());
const SW_PARAMS: c_ulong = ioc(W | R, 0x13, std::mem::size_of::<SwParams>());
const DELAY: c_ulong = ioc(R, 0x21, 8);
const PREPARE: c_ulong = ioc(0, 0x40, 0);
const DROP: c_ulong = ioc(0, 0x43, 0);
const DRAIN: c_ulong = ioc(0, 0x44, 0);
const WRITEI_FRAMES: c_ulong = ioc(W, 0x50, std::mem::size_of::<XferI>());

impl HwParams {
    /// Everything allowed: the device narrows it.
    fn any() -> Self {
        let all = Mask { bits: [!0; 8] };
        let open = Interval {
            min: 0,
            max: u32::MAX,
            flags: 0,
        };
        Self {
            flags: 0,
            masks: [all; MASKS],
            mres: [Mask { bits: [0; 8] }; 5],
            intervals: [open; INTERVALS],
            ires: [Interval {
                min: 0,
                max: 0,
                flags: 0,
            }; 9],
            rmask: !0,
            cmask: 0,
            info: 0,
            msbits: 0,
            rate_num: 0,
            rate_den: 0,
            fifo_size: 0,
            reserved: [0; 64],
        }
    }

    fn set_mask(&mut self, p: usize, v: u32) {
        let mut m = Mask { bits: [0; 8] };
        m.bits[(v / 32) as usize] = 1 << (v % 32);
        self.masks[p] = m;
    }

    fn has(&self, p: usize, v: u32) -> bool {
        self.masks[p].bits[(v / 32) as usize] & 1 << (v % 32) != 0
    }

    fn interval(&mut self, p: usize) -> &mut Interval {
        &mut self.intervals[p - FIRST_INTERVAL]
    }

    fn set(&mut self, p: usize, min: u32, max: u32) {
        *self.interval(p) = Interval {
            min,
            max,
            flags: 1 << 2,
        };
    }

    fn range(&self, p: usize) -> (u32, u32) {
        let i = self.intervals[p - FIRST_INTERVAL];
        (i.min, i.max)
    }
}

/// What a device takes: its formats, channels and rates (the rate range, and of a list
/// of common rates those it takes for the format).
pub struct Caps {
    pub formats: Vec<Format>,
    pub channels: (u32, u32),
    pub rates: (u32, u32),
}

/// An open playback device.
pub struct Pcm {
    fd: c_int,
    pub format: Format,
    pub channels: u32,
    pub buffer: u64,
    pub period: u64,
    proto: u32,
}

/// `hw:<card>,<device>` or `hw:CARD=<id>,DEV=<device>` → the device file.
pub fn device_path(spec: &str) -> Result<String> {
    let rest = spec.strip_prefix("hw:").unwrap_or(spec);
    let (card, dev) = rest.split_once(',').unwrap_or((rest, "0"));
    let card = card.strip_prefix("CARD=").unwrap_or(card);
    let dev = dev.strip_prefix("DEV=").unwrap_or(dev);
    let card: u32 = match card.parse() {
        Ok(n) => n,
        // a card's id: its number from /proc/asound/card<n>/id
        Err(_) => (0..32)
            .find(|n| {
                std::fs::read_to_string(format!("/proc/asound/card{n}/id"))
                    .is_ok_and(|id| id.trim() == card)
            })
            .with_context(|| format!("нет звуковой карты {card}"))?,
    };
    let dev: u32 = dev
        .parse()
        .with_context(|| format!("не номер устройства: {dev}"))?;
    Ok(format!("/dev/snd/pcmC{card}D{dev}p"))
}

fn ioctl<T>(fd: c_int, req: c_ulong, arg: *mut T) -> std::io::Result<()> {
    // SAFETY: `arg` points to a value of the size the request encodes (checked above by
    // the size asserts), alive for the call
    let r = unsafe { libc::ioctl(fd, req as libc::Ioctl, arg) };
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Raises the calling thread to real-time scheduling (`SCHED_FIFO`, priority `prio`):
/// its writes to the device come in time on a busy machine. False: not allowed (its
/// `RLIMIT_RTPRIO` is lower; the service's sets it).
pub fn realtime(prio: i32) -> bool {
    // SAFETY: a plain C struct (some libcs have more fields: zero), then the calling
    // thread's own handle
    unsafe {
        let mut p: libc::sched_param = std::mem::zeroed();
        p.sched_priority = prio;
        libc::pthread_setschedparam(libc::pthread_self(), libc::SCHED_FIFO, &p) == 0
    }
}

/// The device is held by another program (its name and pid, when /proc tells).
#[derive(Debug)]
pub struct Busy(pub Option<String>);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match &self.0 {
            Some(who) => write!(f, "ЦАП занят: {who}"),
            None => write!(f, "ЦАП занят другой программой"),
        }
    }
}

impl std::error::Error for Busy {}

/// The program holding the device at `path` open, if any (its name and pid, from /proc).
pub fn owner(path: &str) -> Option<String> {
    // /dev/snd/pcmC<card>D<device>p → /proc/asound/card<card>/pcm<device>p/sub0/status
    let name = path.rsplit('/').next()?.strip_prefix("pcmC")?;
    let (card, dev) = name.strip_suffix('p')?.split_once('D')?;
    let status =
        std::fs::read_to_string(format!("/proc/asound/card{card}/pcm{dev}p/sub0/status")).ok()?;
    let pid: u32 = status.lines().find_map(|l| {
        l.strip_prefix("owner_pid")?
            .split(':')
            .nth(1)?
            .trim()
            .parse()
            .ok()
    })?;
    // the owner is the thread that opened it (mpd's output thread): its process is named
    let pid = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|st| {
            st.lines()
                .find_map(|l| l.strip_prefix("Tgid:")?.trim().parse::<u32>().ok())
        })
        .unwrap_or(pid);
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
    Some(format!("{} ({pid})", comm.trim()))
}

fn open(path: &str) -> Result<c_int> {
    let c = CString::new(path)?;
    // non-blocking open: a busy device answers EBUSY at once, not when it is let go
    // SAFETY: a valid C string
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EBUSY) {
            return Err(Busy(owner(path)).into());
        }
        return Err(e).with_context(|| format!("{path}: не открывается"));
    }
    // blocking writes from here on
    // SAFETY: fd is ours
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, fl & !libc::O_NONBLOCK);
    }
    Ok(fd)
}

fn close(fd: c_int) {
    // SAFETY: fd is ours, closed once
    unsafe { libc::close(fd) };
}

/// What the device at `path` takes (it is opened for a moment, nothing is played).
pub fn caps(path: &str) -> Result<Caps> {
    let fd = open(path)?;
    let mut p = HwParams::any();
    let r = ioctl(fd, HW_REFINE, &mut p);
    close(fd);
    r.context("HW_REFINE")?;
    Ok(Caps {
        formats: Format::ALL
            .into_iter()
            .filter(|f| p.has(P_FORMAT, f.code()))
            .collect(),
        channels: p.range(P_CHANNELS),
        rates: p.range(P_RATE),
    })
}

/// Whether the device at `path` takes `format` at `rate` with `channels` (opened for a
/// moment).
pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    let fd = open(path)?;
    let mut p = HwParams::any();
    p.set_mask(P_ACCESS, ACCESS_RW_INTERLEAVED);
    p.set_mask(P_FORMAT, format.code());
    p.set_mask(P_SUBFORMAT, SUBFORMAT_STD);
    p.set(P_CHANNELS, channels, channels);
    p.set(P_RATE, rate, rate);
    let ok = ioctl(fd, HW_REFINE, &mut p).is_ok();
    close(fd);
    Ok(ok)
}

impl Pcm {
    /// Opens the device at `path` for `format`, `channels` and `rate` exactly; the buffer
    /// about `buffer_us` long, periods of about `period_us`.
    pub fn open(
        path: &str,
        format: Format,
        channels: u32,
        rate: u32,
        buffer_us: u32,
        period_us: u32,
    ) -> Result<Self> {
        let fd = open(path)?;
        let mut proto = 0u32;
        let _ = ioctl(fd, PVERSION, &mut proto);
        let base = {
            let mut p = HwParams::any();
            p.set_mask(P_ACCESS, ACCESS_RW_INTERLEAVED);
            p.set_mask(P_FORMAT, format.code());
            p.set_mask(P_SUBFORMAT, SUBFORMAT_STD);
            p.set(P_CHANNELS, channels, channels);
            p.set(P_RATE, rate, rate);
            p
        };
        let mut p = base;
        if let Err(e) = ioctl(fd, HW_REFINE, &mut p) {
            close(fd);
            bail!(
                "{path}: не принимает {} {channels} кан. {rate} Гц ({e})",
                format.name()
            );
        }
        // the buffer at most `buffer_us`, the periods at least `period_us` (the kernel
        // then takes the largest buffer and the smallest period left); too tight for the
        // device: its own choice
        let mut q = base;
        *q.interval(P_BUFFER_TIME) = Interval {
            min: 0,
            max: buffer_us,
            flags: 0,
        };
        *q.interval(P_PERIOD_TIME) = Interval {
            min: period_us,
            max: u32::MAX,
            flags: 0,
        };
        let mut p = if ioctl(fd, HW_REFINE, &mut q).is_ok() {
            q
        } else {
            base
        };
        p.rmask = !0;
        if let Err(e) = ioctl(fd, HW_PARAMS, &mut p) {
            close(fd);
            bail!("{path}: HW_PARAMS: {e}");
        }
        let buffer = u64::from(p.range(P_BUFFER_SIZE).0);
        let period = u64::from(p.range(P_PERIOD_SIZE).0);
        // start once the buffer is full; an underrun stops it (and is told)
        let mut boundary = buffer as c_ulong;
        while boundary * 2 <= c_long::MAX as c_ulong - buffer as c_ulong {
            boundary *= 2;
        }
        let mut sw = SwParams {
            tstamp_mode: 0,
            period_step: 1,
            sleep_min: 0,
            avail_min: period as c_ulong,
            xfer_align: 1,
            start_threshold: buffer as c_ulong,
            stop_threshold: buffer as c_ulong,
            silence_threshold: 0,
            silence_size: 0,
            boundary,
            proto,
            tstamp_type: 0,
            reserved: [0; 56],
        };
        if let Err(e) = ioctl(fd, SW_PARAMS, &mut sw) {
            close(fd);
            bail!("{path}: SW_PARAMS: {e}");
        }
        if let Err(e) = ioctl::<()>(fd, PREPARE, std::ptr::null_mut()) {
            close(fd);
            bail!("{path}: PREPARE: {e}");
        }
        Ok(Self {
            fd,
            format,
            channels,
            buffer,
            period,
            proto,
        })
    }

    /// Bytes of a frame (all channels).
    pub fn frame_bytes(&self) -> usize {
        self.format.bytes() * self.channels as usize
    }

    /// Writes whole frames (blocks until the device has room); an underrun is restarted
    /// and counted.
    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        let fb = self.frame_bytes();
        let mut at = 0;
        while at + fb <= bytes.len() {
            let mut x = XferI {
                result: 0,
                buf: bytes[at..].as_ptr().cast_mut().cast(),
                frames: ((bytes.len() - at) / fb) as c_ulong,
            };
            match ioctl(self.fd, WRITEI_FRAMES, &mut x) {
                Ok(()) => at += x.result as usize * fb,
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {
                    *underruns += 1;
                    ioctl::<()>(self.fd, PREPARE, std::ptr::null_mut()).context("PREPARE")?;
                }
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => {}
                Err(e) => return Err(e).context("WRITEI"),
            }
        }
        Ok(())
    }

    /// Frames written and not played yet.
    pub fn delay(&self) -> u64 {
        let mut d: c_long = 0;
        if ioctl(self.fd, DELAY, &mut d).is_ok() {
            u64::try_from(d).unwrap_or(0)
        } else {
            0
        }
    }

    /// Stops at once, what is written and not played thrown away; ready for new frames.
    pub fn cut(&mut self) -> Result<()> {
        ioctl::<()>(self.fd, DROP, std::ptr::null_mut()).context("DROP")?;
        ioctl::<()>(self.fd, PREPARE, std::ptr::null_mut()).context("PREPARE")?;
        Ok(())
    }

    /// Plays what is written to its end.
    pub fn drain(&mut self) -> Result<()> {
        ioctl::<()>(self.fd, DRAIN, std::ptr::null_mut()).context("DRAIN")?;
        Ok(())
    }

    pub fn protocol(&self) -> String {
        format!(
            "{}.{}.{}",
            self.proto >> 16,
            self.proto >> 8 & 0xFF,
            self.proto & 0xFF
        )
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        let _ = ioctl::<()>(self.fd, DROP, std::ptr::null_mut());
        close(self.fd);
    }
}
