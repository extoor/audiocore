//! An ALSA playback device by the kernel's own interface: the device file
//! (`/dev/snd/pcmC<card>D<device>p`) and its ioctls, no libasound. What is written goes to
//! the hardware as it is: no plugin converts the format, the rate or the volume (`hw:`).
//!
//! The structures are the kernel's (`include/uapi/sound/asound.h`), laid out for a 64-bit
//! `long` (aarch64, x86_64).
#![allow(unsafe_code)] // ioctls on the device file: the only unsafe module

use crate::format::{Busy, Caps, Format, Listed};
use crate::ring::Ring;
use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::os::raw::{c_int, c_long, c_ulong, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The writer thread's priority (`SCHED_FIFO`): above the audio thread's (45) — it only
/// copies, and the device's buffer may be short — below the kernel's interrupt threads (50).
const WRITER_PRIO: i32 = 47;
/// What the writer thread is asked to do (`Shared::ask`), between two of its writes.
const ASK_NONE: u8 = 0;
const ASK_CUT: u8 = 1;
const ASK_DRAIN: u8 = 2;
const ASK_STOP: u8 = 3;
/// A writer thread that doesn't answer this long: the device is gone.
const ASK_WAIT: Duration = Duration::from_secs(3);

/// A format's number (`SNDRV_PCM_FORMAT_*`).
fn code(f: Format) -> u32 {
    match f {
        Format::S16Le => 2,
        Format::S24Le => 6,
        Format::S32Le => 10,
        Format::S24_3Le => 32,
        Format::DsdU8 => 48,
        Format::DsdU16Le => 49,
        Format::DsdU32Le => 50,
        Format::DsdU16Be => 51,
        Format::DsdU32Be => 52,
    }
}

/// The output's name (for the log).
pub const NAME: &str = "ALSA";
/// The device when none is named.
pub const DEFAULT: &str = "hw:0,0";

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

/// An open playback device: its own buffer, and ours before it — some drivers give a short
/// one (the I2S DAC of a Raspberry Pi: about 450 KB, 40 ms at 1411.2 kHz DoP), too short for
/// the audio thread, which also takes the network's messages, reads and decodes. So it
/// writes into a ring (`buffer` in all, as `open` was asked), and a thread of our own at a
/// higher priority copies from it into the device, a period at a time.
pub struct Pcm {
    shared: Arc<Shared>,
    writer: Option<std::thread::JoinHandle<()>>,
    /// Frames held in all (ours and the device's), and the device's period.
    pub buffer: u64,
    pub period: u64,
    /// The device's own buffer, the most it would give, and the rate.
    device: u64,
    device_max: u64,
    rate: u32,
    proto: u32,
}

/// What the audio thread and the writer thread share.
struct Shared {
    fd: c_int,
    ring: Ring,
    frame: usize,
    period_bytes: usize,
    rate: u32,
    ask: AtomicU8,
    underruns: AtomicU32,
    /// The writer's error (it stops writing): the next write tells it.
    failed: std::sync::Mutex<Option<String>>,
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

/// The playback devices (`/proc/asound`): `hw:CARD=<id>,DEV=<n>`, the card's name and
/// the device's.
pub fn list() -> Vec<Listed> {
    let mut v = Vec::new();
    for card in 0..32 {
        let dir = format!("/proc/asound/card{card}");
        let Ok(id) = std::fs::read_to_string(format!("{dir}/id")) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut devs: Vec<u32> = entries
            .filter_map(|e| {
                let n = e.ok()?.file_name().into_string().ok()?;
                n.strip_prefix("pcm")?.strip_suffix('p')?.parse().ok()
            })
            .collect();
        devs.sort_unstable();
        for dev in devs {
            let info = std::fs::read_to_string(format!("{dir}/pcm{dev}p/info")).unwrap_or_default();
            let field = |k: &str| {
                info.lines()
                    .find_map(|l| Some(l.strip_prefix(k)?.trim().to_string()))
                    .unwrap_or_default()
            };
            let name = field("name:");
            v.push(Listed {
                spec: format!("hw:CARD={},DEV={dev}", id.trim()),
                name: if name.is_empty() {
                    id.trim().to_string()
                } else {
                    format!("{}: {name}", id.trim())
                },
                usb: std::fs::metadata(format!("{dir}/usbid")).is_ok(),
                default: card == 0 && dev == 0,
            });
        }
    }
    v
}

/// Calls `f` when a sound card comes or goes (often several times for one: its files are
/// made one by one, then given their rights), for the program's life: a thread asleep on
/// the kernel's notices of `/dev/snd` (no udev needed), and of `/dev`, where that folder is
/// made with the first card.
pub fn watch(f: impl Fn() + Send + 'static) -> Result<()> {
    // SAFETY: no pointers
    let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("inotify");
    }
    let add = move |dir: &std::ffi::CStr| {
        let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB | libc::IN_ONLYDIR;
        // SAFETY: an open descriptor and a valid C string
        unsafe { libc::inotify_add_watch(fd, dir.as_ptr(), mask) }
    };
    let dev = add(c"/dev");
    let mut snd = add(c"/dev/snd");
    if dev < 0 && snd < 0 {
        return Err(std::io::Error::last_os_error()).context("inotify: /dev");
    }
    std::thread::Builder::new()
        .name("outputs".into())
        .spawn(move || {
            const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
            let mut b = [0u8; 4096];
            loop {
                // SAFETY: the buffer's own length; the call sleeps until there is news
                let n = unsafe { libc::read(fd, b.as_mut_ptr().cast(), b.len()) };
                let Ok(n) = usize::try_from(n) else {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    qlog::warn!(
                        "новые выходы больше не замечаются: {}",
                        std::io::Error::last_os_error()
                    );
                    return;
                };
                let (mut at, mut ours) = (0, false);
                while at + HEAD <= n {
                    // wd, mask, cookie, len: four numbers of 32 bits, then the name with zeros
                    let word = |k: usize| {
                        u32::from_ne_bytes([b[at + k], b[at + k + 1], b[at + k + 2], b[at + k + 3]])
                    };
                    let (wd, len) = (word(0) as i32, word(12) as usize);
                    let name = b.get(at + HEAD..at + HEAD + len).unwrap_or_default();
                    let is = |s: &[u8]| name.split(|c| *c == 0).next() == Some(s);
                    if wd == dev && is(b"snd") {
                        snd = add(c"/dev/snd");
                        ours = true;
                    }
                    ours |= wd == snd && name.starts_with(b"pcm");
                    at += HEAD + len;
                }
                if ours {
                    f();
                }
            }
        })?;
    Ok(())
}

/// Whether the output at `path` leaves the system's default as it is while it plays, so
/// that `auto` may follow another default: ALSA's is always the first card.
pub fn follows(_path: &str) -> bool {
    false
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
            .filter(|&f| p.has(P_FORMAT, code(f)))
            .collect(),
        channels: p.range(P_CHANNELS),
        rates: p.range(P_RATE),
    })
}

/// Whether the device at `path` takes `format` at `rate` with `channels` (opened for a
/// moment).
/// `takes` with the samples reaching the device as integers: here always so.
pub fn exact(path: &str, format: Format, rate: u32) -> Result<bool> {
    takes(path, format, 2, rate)
}

pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    let fd = open(path)?;
    let mut p = HwParams::any();
    p.set_mask(P_ACCESS, ACCESS_RW_INTERLEAVED);
    p.set_mask(P_FORMAT, code(format));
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
            p.set_mask(P_FORMAT, code(format));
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
        // the most the device would hold in this format and rate
        let device_max = u64::from(p.range(P_BUFFER_SIZE).1);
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
        // ours: up to `buffer_us` in all, at least four of the device's periods
        let frame = format.bytes() * channels as usize;
        let total = u64::from(rate) * u64::from(buffer_us) / 1_000_000;
        let ours = total.saturating_sub(buffer).max(period * 4);
        let shared = Arc::new(Shared {
            fd,
            // its memory touched now (zeros): no page faults while playing
            ring: Ring::new(usize::try_from(ours).unwrap_or(usize::MAX), frame),
            frame,
            period_bytes: usize::try_from(period).unwrap_or(1).max(1) * frame,
            rate,
            ask: AtomicU8::new(ASK_NONE),
            underruns: AtomicU32::new(0),
            failed: std::sync::Mutex::new(None),
        });
        let writer = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("alsa".into())
                .spawn(move || shared.run())
        };
        let writer = match writer {
            Ok(w) => w,
            Err(e) => {
                close(fd);
                bail!("поток записи в ЦАП: {e}");
            }
        };
        Ok(Self {
            shared,
            writer: Some(writer),
            buffer: buffer + ours,
            period,
            device: buffer,
            device_max,
            rate,
            proto,
        })
    }

    /// Writes whole frames into our buffer (blocks while it is full: the device's pace);
    /// underruns of the device since the last write are added to `underruns`.
    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        self.check()?;
        let nap = Duration::from_micros(
            (self.period * 500_000 / u64::from(self.rate.max(1))).clamp(500, 20_000),
        );
        // what the device said, if it is why nothing is taken
        if let Err(e) = self.shared.ring.write(bytes, nap) {
            self.check()?;
            return Err(e);
        }
        *underruns += self.shared.underruns.swap(0, Ordering::Relaxed);
        Ok(())
    }

    /// The writer's error, if it stopped.
    fn check(&self) -> Result<()> {
        let failed = self
            .shared
            .failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &*failed {
            Some(e) => bail!("{e}"),
            None => Ok(()),
        }
    }

    /// Frames written and not played yet (ours and the device's).
    pub fn delay(&self) -> u64 {
        let mut d: c_long = 0;
        let device = if ioctl(self.shared.fd, DELAY, &mut d).is_ok() {
            u64::try_from(d).unwrap_or(0)
        } else {
            0
        };
        self.shared.ring.frames() + device
    }

    /// Stops at once, what is written and not played thrown away; ready for new frames.
    pub fn cut(&mut self) -> Result<()> {
        self.shared.ring.cut();
        self.ask(ASK_CUT)
    }

    /// Plays what is written to its end.
    pub fn drain(&mut self) -> Result<()> {
        let nap = Duration::from_millis(2);
        self.shared.ring.drain(Duration::ZERO, nap)?;
        self.ask(ASK_DRAIN)
    }

    /// Asks the writer thread and waits until it is done.
    fn ask(&self, what: u8) -> Result<()> {
        self.check()?;
        self.shared.ask.store(what, Ordering::Release);
        let since = Instant::now();
        while self.shared.ask.load(Ordering::Acquire) != ASK_NONE {
            if since.elapsed() > ASK_WAIT {
                bail!("ЦАП не отвечает");
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        self.check()
    }

    /// The output's own words for the log: its buffer (and whether it could hold more),
    /// ours before it.
    pub fn describe(&self) -> String {
        let ms = |frames: u64| frames * 1000 / u64::from(self.rate.max(1));
        format!(
            "ALSA {}.{}.{}; у ЦАПа буфер {} кадров ({} мс{}), запас {} мс",
            self.proto >> 16,
            self.proto >> 8 & 0xFF,
            self.proto & 0xFF,
            self.device,
            ms(self.device),
            if self.device >= self.device_max {
                ", больше не даёт"
            } else {
                ""
            },
            ms(self.buffer - self.device)
        )
    }
}

impl Shared {
    /// The writer thread: our buffer into the device, a period at a time.
    fn run(&self) {
        if !realtime(WRITER_PRIO) {
            qlog::warn!(
                "запись в ЦАП — без приоритета реального времени (нужен RLIMIT_RTPRIO {WRITER_PRIO})"
            );
        }
        let nap = Duration::from_micros(
            (self.period_bytes as u64 / self.frame as u64 * 500_000 / u64::from(self.rate.max(1)))
                .clamp(500, 20_000),
        );
        loop {
            match self.ask.load(Ordering::Acquire) {
                ASK_NONE => {}
                ASK_CUT => {
                    let r = ioctl::<()>(self.fd, DROP, std::ptr::null_mut())
                        .and_then(|()| ioctl::<()>(self.fd, PREPARE, std::ptr::null_mut()));
                    if let Err(e) = r {
                        self.fail(format!("DROP: {e}"));
                    }
                    self.ask.store(ASK_NONE, Ordering::Release);
                }
                ASK_DRAIN => {
                    if let Err(e) = ioctl::<()>(self.fd, DRAIN, std::ptr::null_mut()) {
                        self.fail(format!("DRAIN: {e}"));
                    }
                    self.ask.store(ASK_NONE, Ordering::Release);
                }
                _ => return,
            }
            if self.failed() {
                std::thread::sleep(nap);
                continue;
            }
            let n = self.ring.take(self.period_bytes, |b| self.put(b));
            if n == 0 {
                std::thread::sleep(nap);
            }
        }
    }

    /// Whole frames into the device (blocks until it has room); an underrun is restarted,
    /// counted and told with how full our buffer was then (empty: the sound came late —
    /// decoding, the network; not empty: this thread did).
    fn put(&self, bytes: &[u8]) {
        let mut at = 0;
        while at + self.frame <= bytes.len() && !self.failed() {
            let mut x = XferI {
                result: 0,
                buf: bytes[at..].as_ptr().cast_mut().cast(),
                frames: ((bytes.len() - at) / self.frame) as c_ulong,
            };
            match ioctl(self.fd, WRITEI_FRAMES, &mut x) {
                Ok(()) => at += x.result as usize * self.frame,
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {
                    self.underruns.fetch_add(1, Ordering::Relaxed);
                    qlog::warn!(
                        "ЦАП опустел; запас был {} мс",
                        self.ring.frames() * 1000 / u64::from(self.rate.max(1))
                    );
                    if let Err(e) = ioctl::<()>(self.fd, PREPARE, std::ptr::null_mut()) {
                        self.fail(format!("PREPARE: {e}"));
                    }
                }
                Err(e) if e.raw_os_error() == Some(libc::EINTR) => {}
                // stopped by a cut (DROP) from the other thread: this piece is not wanted
                Err(e) if e.raw_os_error() == Some(libc::EBADFD) => return,
                Err(e) => self.fail(format!("WRITEI: {e}")),
            }
        }
    }

    fn fail(&self, e: String) {
        let mut failed = self
            .failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failed.is_none() {
            qlog::error!("ЦАП: {e}");
            *failed = Some(e);
        }
        // nobody waits for it any more
        self.ring.die();
    }

    fn failed(&self) -> bool {
        self.failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        self.shared.ask.store(ASK_STOP, Ordering::Release);
        // a write waiting for room ends with this
        let _ = ioctl::<()>(self.shared.fd, DROP, std::ptr::null_mut());
        if let Some(w) = self.writer.take() {
            let _ = w.join();
        }
        close(self.shared.fd);
    }
}
