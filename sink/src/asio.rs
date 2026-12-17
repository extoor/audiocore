// SPDX-License-Identifier: GPL-3.0-only
//
// This file is under the GNU General Public License, version 3 (not MIT as the rest of
// quasar-sink): it is a host of the ASIO interface as the Steinberg ASIO SDK defines it
// (`common/asio.h`, `common/iasiodrv.h` of ASIO SDK 2.3.5), which we use under the SDK's
// GPLv3 license. The Windows program that includes it is therefore distributed under
// GPLv3 (sink/LICENSE-GPL-3.0).
//
// ASIO is a registered trademark of Steinberg Media Technologies GmbH.

//! An ASIO driver (Windows): a DAC maker's driver, the one way to native DSD on Windows.
//! PCM goes in the driver's own sample type (16, 24, 32 bits — integers as they are,
//! float32 from left-aligned integers, exact up to 24 bits), DSD — after `kAsioSetIoFormat`
//! — as one bit a sample, eight to a byte.
//!
//! A driver is a COM object (its class id under `HKLM\SOFTWARE\ASIO\<name>`) living on a
//! thread of ours (single-threaded apartment, its messages pumped); it calls back on its own
//! thread (`bufferSwitch`) without a context — the open driver is a global (ASIO allows one
//! a process anyway). The callback fills its half of the double buffer from the ring.
#![allow(unsafe_code)] // the driver's C++ interface

use crate::format::{Busy, Caps, Format, Listed};
use crate::ring::Ring;
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::System::Com::{CLSIDFromString, COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetDesktopWindow, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};
use windows::core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR, w};

const PREFIX: &str = "asio:";

/// The driver's name in `asio:<name>`.
pub fn name_of(spec: &str) -> Option<&str> {
    let p = spec.get(..PREFIX.len())?;
    p.eq_ignore_ascii_case(PREFIX)
        .then(|| &spec[PREFIX.len()..])
}

// --- the interface (asio.h, iasiodrv.h; x64: one calling convention, `this` first) ---

const ASE_OK: i32 = 0;
const ASE_SUCCESS: i32 = 0x3f48_47a0;
const SET_IO_FORMAT: i32 = 0x2311_1961;
const CAN_DO_IO_FORMAT: i32 = 0x2311_2004;
const PCM_FORMAT: i32 = 0;
const DSD_FORMAT: i32 = 1;
const SELECTOR_SUPPORTED: i32 = 1;
const ENGINE_VERSION: i32 = 2;
const RESET_REQUEST: i32 = 3;
const RESYNC_REQUEST: i32 = 5;
const LATENCIES_CHANGED: i32 = 6;
const SUPPORTS_TIME_INFO: i32 = 7;

// sample types
const INT16_LSB: i32 = 16;
const INT24_LSB: i32 = 17;
const INT32_LSB: i32 = 18;
const FLOAT32_LSB: i32 = 19;
const INT32_LSB24: i32 = 27;
const DSD_LSB1: i32 = 32;
const DSD_MSB1: i32 = 33;

type This = *mut Iasio;

#[repr(C)]
struct Vtbl {
    query_interface: unsafe extern "system" fn(This, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(This) -> u32,
    release: unsafe extern "system" fn(This) -> u32,
    init: unsafe extern "system" fn(This, *mut c_void) -> i32,
    get_driver_name: unsafe extern "system" fn(This, *mut c_char),
    get_driver_version: unsafe extern "system" fn(This) -> i32,
    get_error_message: unsafe extern "system" fn(This, *mut c_char),
    start: unsafe extern "system" fn(This) -> i32,
    stop: unsafe extern "system" fn(This) -> i32,
    get_channels: unsafe extern "system" fn(This, *mut i32, *mut i32) -> i32,
    get_latencies: unsafe extern "system" fn(This, *mut i32, *mut i32) -> i32,
    get_buffer_size: unsafe extern "system" fn(This, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    can_sample_rate: unsafe extern "system" fn(This, f64) -> i32,
    get_sample_rate: unsafe extern "system" fn(This, *mut f64) -> i32,
    set_sample_rate: unsafe extern "system" fn(This, f64) -> i32,
    get_clock_sources: unsafe extern "system" fn(This, *mut c_void, *mut i32) -> i32,
    set_clock_source: unsafe extern "system" fn(This, i32) -> i32,
    get_sample_position: unsafe extern "system" fn(This, *mut c_void, *mut c_void) -> i32,
    get_channel_info: unsafe extern "system" fn(This, *mut ChannelInfo) -> i32,
    create_buffers:
        unsafe extern "system" fn(This, *mut BufferInfo, i32, i32, *const Callbacks) -> i32,
    dispose_buffers: unsafe extern "system" fn(This) -> i32,
    control_panel: unsafe extern "system" fn(This) -> i32,
    future: unsafe extern "system" fn(This, i32, *mut c_void) -> i32,
    output_ready: unsafe extern "system" fn(This) -> i32,
}

#[repr(C)]
struct Iasio {
    vtbl: *const Vtbl,
}

// asio.h packs to 4 bytes: these layouts have no padding either way
#[repr(C)]
struct ChannelInfo {
    channel: i32,
    is_input: i32,
    is_active: i32,
    group: i32,
    kind: i32,
    name: [c_char; 32],
}

#[repr(C)]
struct BufferInfo {
    is_input: i32,
    channel: i32,
    buffers: [*mut c_void; 2],
}

#[repr(C)]
struct Callbacks {
    buffer_switch: unsafe extern "C" fn(i32, i32),
    rate_changed: unsafe extern "C" fn(f64),
    message: unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    buffer_switch_time_info: unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
}

#[repr(C)]
struct IoFormat {
    kind: i32,
    future: [u8; 508],
}

const _: () = assert!(std::mem::size_of::<BufferInfo>() == 24);
const _: () = assert!(std::mem::size_of::<ChannelInfo>() == 52);
const _: () = assert!(std::mem::size_of::<IoFormat>() == 512);

#[link(name = "ole32")]
unsafe extern "system" {
    /// An ASIO driver is made with its class id as the interface's id too.
    fn CoCreateInstance(
        clsid: *const GUID,
        outer: *mut c_void,
        context: u32,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT;
}
const CLSCTX_INPROC_SERVER: u32 = 1;

/// A loaded driver (released when dropped).
struct Driver(This);

impl Driver {
    fn v(&self) -> &Vtbl {
        // SAFETY: a live COM object's vtable
        unsafe { &*(*self.0).vtbl }
    }

    /// Loads the driver of `clsid` and inits it.
    fn load(clsid: &GUID, name: &str) -> Result<Self> {
        let mut p = std::ptr::null_mut();
        // SAFETY: plain out parameter; the class id is the interface id (ASIO's rule)
        let hr = unsafe {
            CoCreateInstance(
                clsid,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                clsid,
                &mut p,
            )
        };
        if hr.is_err() || p.is_null() {
            bail!("ASIO {name}: драйвер не загружается ({hr:?})");
        }
        let d = Self(p.cast());
        // SAFETY: the driver's own call; the desktop window as its owner
        let ok = unsafe { (d.v().init)(d.0, GetDesktopWindow().0) };
        if ok == 0 {
            let msg = d.error();
            // a driver held by another program says so here (in its own words)
            return Err(Busy(Some(format!("ASIO {name}: {msg}"))).into());
        }
        Ok(d)
    }

    fn error(&self) -> String {
        let mut b = [0 as c_char; 124];
        // SAFETY: a buffer of the length the interface says (124)
        unsafe {
            (self.v().get_error_message)(self.0, b.as_mut_ptr());
            CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
        }
    }

    fn future(&self, selector: i32, arg: *mut c_void) -> i32 {
        // SAFETY: the selector's argument
        unsafe { (self.v().future)(self.0, selector, arg) }
    }

    /// PCM or DSD (`kAsioSetIoFormat`); a driver that doesn't know the selector is PCM.
    fn io_format(&self, dsd: bool) -> bool {
        let mut f = IoFormat {
            kind: if dsd { DSD_FORMAT } else { PCM_FORMAT },
            future: [0; 508],
        };
        let p = (&raw mut f).cast();
        if self.future(CAN_DO_IO_FORMAT, p) != ASE_SUCCESS {
            return !dsd;
        }
        self.future(SET_IO_FORMAT, p) == ASE_SUCCESS
    }

    fn can_rate(&self, rate: f64) -> bool {
        // SAFETY: the driver's own call
        unsafe { (self.v().can_sample_rate)(self.0, rate) == ASE_OK }
    }

    /// The first output channel's sample type.
    fn out_type(&self) -> Option<i32> {
        let mut c = ChannelInfo {
            channel: 0,
            is_input: 0,
            is_active: 0,
            group: 0,
            kind: 0,
            name: [0; 32],
        };
        // SAFETY: as above
        (unsafe { (self.v().get_channel_info)(self.0, &mut c) } == ASE_OK).then_some(c.kind)
    }

    fn outputs(&self) -> i32 {
        let (mut i, mut o) = (0, 0);
        // SAFETY: as above
        unsafe { (self.v().get_channels)(self.0, &mut i, &mut o) };
        o
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: our reference, released once
        unsafe { (self.v().release)(self.0) };
    }
}

/// How a sample type is fed: the format of our bytes, and how they go into the buffer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Feed {
    /// As they are (the type is the format's bytes).
    Copy,
    /// A left-aligned 32-bit integer to float32.
    Float,
    /// DSD bytes with the bits reversed (the first in time the lowest).
    Reversed,
}

/// The format our bytes are in for a sample type, and how they go in.
fn feed(kind: i32) -> Option<(Format, Feed)> {
    Some(match kind {
        INT16_LSB => (Format::S16Le, Feed::Copy),
        INT24_LSB => (Format::S24_3Le, Feed::Copy),
        INT32_LSB => (Format::S32Le, Feed::Copy),
        INT32_LSB24 => (Format::S24Le, Feed::Copy),
        FLOAT32_LSB => (Format::S32Le, Feed::Float),
        DSD_MSB1 => (Format::DsdU8, Feed::Copy),
        DSD_LSB1 => (Format::DsdU8, Feed::Reversed),
        _ => return None,
    })
}

// --- the drivers in the registry ---

fn reg_string(key: HKEY, sub: &HSTRING, value: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: a buffer of `size` bytes
    let r = unsafe {
        RegGetValueW(
            key,
            sub,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// The installed drivers: their names and class ids.
fn drivers() -> Vec<(String, GUID)> {
    let mut key = HKEY::default();
    // SAFETY: plain parameters, the key closed below
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\ASIO"),
            None,
            KEY_READ,
            &mut key,
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    let mut v = Vec::new();
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: a buffer of `len` characters
        let r = unsafe {
            RegEnumKeyExW(
                key,
                i,
                Some(PWSTR(name.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if r.is_err() {
            break;
        }
        let name = String::from_utf16_lossy(&name[..len as usize]);
        let sub = HSTRING::from(name.as_str());
        let Some(clsid) = reg_string(key, &sub, w!("CLSID")) else {
            continue;
        };
        // SAFETY: a valid string
        if let Ok(g) = unsafe { CLSIDFromString(&HSTRING::from(clsid.as_str())) } {
            v.push((name, g));
        }
    }
    // SAFETY: opened above
    let _ = unsafe { RegCloseKey(key) };
    v
}

pub fn list() -> Vec<Listed> {
    drivers()
        .into_iter()
        .map(|(name, _)| Listed {
            spec: format!("{PREFIX}{name}"),
            name: format!("ASIO: {name}"),
            usb: false,
            default: false,
        })
        .collect()
}

fn find(name: &str) -> Result<(String, GUID)> {
    let all = drivers();
    let low = name.to_lowercase();
    all.iter()
        .find(|(n, _)| n == name)
        .or_else(|| all.iter().find(|(n, _)| n.to_lowercase().contains(&low)))
        .cloned()
        .with_context(|| format!("нет драйвера ASIO «{name}» (список — quasar-sink devices)"))
}

pub fn device_path(spec: &str) -> Result<String> {
    let name = name_of(spec).unwrap_or(spec);
    Ok(format!("{PREFIX}{}", find(name)?.0))
}

// --- asking a driver (on a thread of its own: a driver wants its apartment) ---

/// What a driver plays at a rate: the format of our bytes, or none. Remembered (loading a
/// driver takes a while); forgotten when an opening fails.
static PROBED: Mutex<Option<Probed>> = Mutex::new(None);
/// (driver, DSD, rate) → the format of our bytes, if it plays there.
type Probed = HashMap<(String, bool, u32), Option<Format>>;

fn on_thread<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    std::thread::Builder::new()
        .name("asio-ask".into())
        .spawn(move || {
            // SAFETY: this thread's own apartment
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            f()
        })?
        .join()
        .map_err(|_| anyhow!("ASIO: драйвер упал"))?
}

/// The PCM rates and DSD bit rates a driver is asked about at once (with the one asked).
const PCM_RATES: [u32; 10] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
];
const DSD_RATES: [u32; 4] = [2_822_400, 5_644_800, 11_289_600, 22_579_200];

/// The format a driver takes at `rate` (DSD: bits a second) in PCM or DSD. A driver not
/// asked yet is loaded once and asked about every rate of both lists: loading is what
/// takes the time (a network driver — Diretta — about 2 s each time), and the player's
/// Output page asks about several rates of each output.
fn probe(path: &str, dsd: bool, rate: u32) -> Result<Option<Format>> {
    let key = (path.to_string(), dsd, rate);
    if let Some(&f) = PROBED.lock().unwrap().get_or_insert_default().get(&key) {
        return Ok(f);
    }
    let (name, clsid) = find(name_of(path).unwrap_or(path))?;
    let asked: Vec<(bool, u32)> = PCM_RATES
        .iter()
        .map(|&r| (false, r))
        .chain(DSD_RATES.iter().map(|&r| (true, r)))
        .chain(
            (!(if dsd { &DSD_RATES[..] } else { &PCM_RATES[..] }).contains(&rate))
                .then_some((dsd, rate)),
        )
        .collect();
    let answers = on_thread(move || {
        let d = Driver::load(&clsid, &name)?;
        let two = d.outputs() >= 2;
        let mut v = Vec::with_capacity(asked.len());
        for is_dsd in [false, true] {
            // the sample type is the format's, not the rate's
            let ty = (two && d.io_format(is_dsd))
                .then(|| d.out_type().and_then(feed).map(|(f, _)| f))
                .flatten();
            for &(k, r) in asked.iter().filter(|a| a.0 == is_dsd) {
                v.push(((k, r), ty.filter(|_| d.can_rate(f64::from(r)))));
            }
        }
        Ok(v)
    })?;
    let mut probed = PROBED.lock().unwrap();
    let probed = probed.get_or_insert_default();
    let mut f = None;
    for ((k, r), a) in answers {
        if (k, r) == (dsd, rate) {
            f = a;
        }
        probed.insert((path.to_string(), k, r), a);
    }
    Ok(f)
}

/// The ASIO rate for our device rate: DSD's is in bits (one byte a channel a frame here).
fn asio_rate(format: Format, rate: u32) -> (bool, u32) {
    if format == Format::DsdU8 {
        (true, rate * 8)
    } else {
        (false, rate)
    }
}

pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    let known = format == Format::DsdU8 || format == Format::S24Le || format.pcm_bits().is_some();
    if channels != 2 || !known {
        return Ok(false);
    }
    let (dsd, r) = asio_rate(format, rate);
    Ok(probe(path, dsd, r)? == Some(format))
}

pub fn caps(path: &str) -> Result<Caps> {
    let mut c = Caps {
        formats: Vec::new(),
        channels: (2, 2),
        rates: (u32::MAX, 0),
    };
    for (is_dsd, rates) in [(false, &PCM_RATES[..]), (true, &DSD_RATES[..])] {
        for &r in rates {
            if let Some(f) = probe(path, is_dsd, r)? {
                if !c.formats.contains(&f) {
                    c.formats.push(f);
                }
                let r = if is_dsd { r / 8 } else { r };
                c.rates = (c.rates.0.min(r), c.rates.1.max(r));
            }
        }
    }
    Ok(c)
}

// --- playing ---

/// What the callback works with (the one open driver).
struct Active {
    ring: Arc<Ring>,
    /// Each channel's two halves.
    bufs: [[*mut u8; 2]; 2],
    /// Frames of a half.
    frames: usize,
    format: Format,
    feed: Feed,
    driver: This,
    output_ready: bool,
}

static ACTIVE: AtomicPtr<Active> = AtomicPtr::new(std::ptr::null_mut());

/// Fills half `index` from the ring: each channel's samples de-interleaved, the rest
/// silence (DSD's: 0x69, its idle pattern).
fn fill(a: &Active, index: usize) {
    let w = a.format.bytes();
    let bpf = 2 * w;
    let size = a.frames * if a.feed == Feed::Float { 4 } else { w };
    // SAFETY: the driver's half buffers of `frames` samples of its type, ours until it
    // takes them
    let (l, r) = unsafe {
        (
            std::slice::from_raw_parts_mut(a.bufs[0][index], size),
            std::slice::from_raw_parts_mut(a.bufs[1][index], size),
        )
    };
    let mut f = 0;
    a.ring.read(a.frames * bpf, |bytes| {
        for p in bytes.chunks_exact(bpf) {
            for (c, o) in [(0, &mut *l), (1, &mut *r)] {
                let s = &p[c * w..(c + 1) * w];
                match a.feed {
                    Feed::Copy => o[f * w..(f + 1) * w].copy_from_slice(s),
                    Feed::Reversed => o[f] = s[0].reverse_bits(),
                    Feed::Float => {
                        let v = i32::from_le_bytes(s.try_into().unwrap_or([0; 4])) as f32
                            / 2_147_483_648.0;
                        o[f * 4..f * 4 + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
            }
            f += 1;
        }
    });
    let (silence, size) = match a.feed {
        Feed::Copy if a.format == Format::DsdU8 => (0x69, 1),
        Feed::Reversed => (0x96, 1),
        Feed::Float => (0, 4),
        Feed::Copy => (0, w),
    };
    l[f * size..].fill(silence);
    r[f * size..].fill(silence);
}

unsafe extern "C" fn buffer_switch(index: i32, _direct: i32) {
    let p = ACTIVE.load(Ordering::Acquire);
    if p.is_null() {
        return;
    }
    // SAFETY: set before the driver starts, taken away after it stops
    let a = unsafe { &*p };
    fill(a, (index & 1) as usize);
    if a.output_ready {
        // SAFETY: the open driver
        unsafe { ((*(*a.driver).vtbl).output_ready)(a.driver) };
    }
}

unsafe extern "C" fn rate_changed(_rate: f64) {}

unsafe extern "C" fn message(selector: i32, value: i32, _m: *mut c_void, _o: *mut f64) -> i32 {
    match selector {
        SELECTOR_SUPPORTED => i32::from(matches!(
            value,
            ENGINE_VERSION | RESET_REQUEST | RESYNC_REQUEST | LATENCIES_CHANGED
        )),
        ENGINE_VERSION => 2,
        // the next opening starts it anew (a track or a pause away)
        RESET_REQUEST | RESYNC_REQUEST | LATENCIES_CHANGED => 1,
        SUPPORTS_TIME_INFO => 0,
        _ => 0,
    }
}

unsafe extern "C" fn buffer_switch_time_info(
    p: *mut c_void,
    index: i32,
    direct: i32,
) -> *mut c_void {
    // SAFETY: as `buffer_switch`
    unsafe { buffer_switch(index, direct) };
    p
}

static CALLBACKS: Callbacks = Callbacks {
    buffer_switch,
    rate_changed,
    message,
    buffer_switch_time_info,
};

struct Opened {
    frames: u64,
    after: u64,
    what: String,
}

/// An open driver.
pub struct Pcm {
    ring: Arc<Ring>,
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub buffer: u64,
    pub period: u64,
    after: u64,
    rate: u32,
    what: String,
}

/// The driver's thread: loads and starts it, tells `ready`, pumps its messages until
/// `stop`, then stops and lets it go.
fn run(
    name: String,
    clsid: GUID,
    format: Format,
    rate: u32,
    ring: Arc<Ring>,
    ready: mpsc::Sender<Result<Opened>>,
    stop: mpsc::Receiver<()>,
) {
    // SAFETY: this thread's own apartment
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let (dsd, arate) = asio_rate(format, rate);
    let started = (|| -> Result<(Driver, Opened)> {
        let d = Driver::load(&clsid, &name)?;
        if d.outputs() < 2 {
            bail!("ASIO {name}: меньше двух выходов");
        }
        if !d.io_format(dsd) {
            bail!(
                "ASIO {name}: драйвер не переключается в {}",
                if dsd { "DSD" } else { "PCM" }
            );
        }
        if !d.can_rate(f64::from(arate)) {
            bail!("ASIO {name}: не играет на {arate} Гц");
        }
        // SAFETY: the driver's own calls
        unsafe {
            if (d.v().set_sample_rate)(d.0, f64::from(arate)) != ASE_OK {
                bail!("ASIO {name}: частота {arate} Гц не ставится: {}", d.error());
            }
        }
        let kind = d.out_type().context("ASIO: нет сведений о выходе")?;
        let (ours, feed) =
            feed(kind).with_context(|| format!("ASIO {name}: тип отсчётов {kind} не поддержан"))?;
        if ours != format {
            bail!(
                "ASIO {name}: драйвер ждёт {}, а не {}",
                ours.name(),
                format.name()
            );
        }
        let (mut min, mut max, mut pref, mut gran) = (0, 0, 0, 0);
        let mut infos = [
            BufferInfo {
                is_input: 0,
                channel: 0,
                buffers: [std::ptr::null_mut(); 2],
            },
            BufferInfo {
                is_input: 0,
                channel: 1,
                buffers: [std::ptr::null_mut(); 2],
            },
        ];
        let (mut lin, mut lout) = (0, 0);
        // SAFETY: as above; the callbacks are static
        unsafe {
            (d.v().get_buffer_size)(d.0, &mut min, &mut max, &mut pref, &mut gran);
            let size = if pref > 0 { pref } else { max.max(min) };
            if (d.v().create_buffers)(d.0, infos.as_mut_ptr(), 2, size, &CALLBACKS) != ASE_OK {
                bail!("ASIO {name}: буферы не создаются: {}", d.error());
            }
            (d.v().get_latencies)(d.0, &mut lin, &mut lout);
            let frames = if dsd {
                size as usize / 8
            } else {
                size as usize
            };
            let output_ready = (d.v().output_ready)(d.0) == ASE_OK;
            let a = Box::new(Active {
                ring: ring.clone(),
                bufs: [
                    [infos[0].buffers[0].cast(), infos[0].buffers[1].cast()],
                    [infos[1].buffers[0].cast(), infos[1].buffers[1].cast()],
                ],
                frames,
                format,
                feed,
                driver: d.0,
                output_ready,
            });
            fill(&a, 0);
            fill(&a, 1);
            ACTIVE.store(Box::into_raw(a), Ordering::Release);
            if (d.v().start)(d.0) != ASE_OK {
                let a = ACTIVE.swap(std::ptr::null_mut(), Ordering::AcqRel);
                drop(Box::from_raw(a));
                (d.v().dispose_buffers)(d.0);
                bail!("ASIO {name}: не стартует: {}", d.error());
            }
            let lout = if dsd {
                lout.max(0) as u64 / 8
            } else {
                lout.max(0) as u64
            };
            Ok((
                d,
                Opened {
                    frames: frames as u64,
                    after: lout + 2 * frames as u64,
                    what: format!(
                        "ASIO {name}: {} {arate} Гц, буфер {size}",
                        if dsd {
                            "DSD native".to_string()
                        } else {
                            format!("{feed:?} {}", ours.name())
                        }
                    ),
                },
            ))
        }
    })();
    let d = match started {
        Ok((d, o)) => {
            let _ = ready.send(Ok(o));
            d
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut msg = MSG::default();
    loop {
        // SAFETY: this thread's own messages (some drivers talk to their window)
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        match stop.recv_timeout(Duration::from_millis(10)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    // SAFETY: stopped before the callback's data goes, the buffers disposed once
    unsafe {
        (d.v().stop)(d.0);
        let a = ACTIVE.swap(std::ptr::null_mut(), Ordering::AcqRel);
        if !a.is_null() {
            drop(Box::from_raw(a));
        }
        (d.v().dispose_buffers)(d.0);
    }
}

impl Pcm {
    pub fn open(
        path: &str,
        format: Format,
        channels: u32,
        rate: u32,
        buffer_us: u32,
    ) -> Result<Self> {
        if channels != 2 {
            bail!("только стерео");
        }
        let (name, clsid) = find(name_of(path).unwrap_or(path))?;
        let buffer = u64::from(rate) * u64::from(buffer_us) / 1_000_000;
        let ring = Arc::new(Ring::new(buffer as usize, format.bytes() * 2));
        let (tx, rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel();
        let thread = {
            let ring = ring.clone();
            std::thread::Builder::new()
                .name("asio".into())
                .spawn(move || run(name, clsid, format, rate, ring, tx, stop_rx))?
        };
        let opened = match rx.recv() {
            Ok(Ok(o)) => o,
            other => {
                let _ = thread.join();
                PROBED.lock().unwrap().take();
                return Err(match other {
                    Ok(Err(e)) => e,
                    _ => anyhow!("ASIO: поток драйвера остановился"),
                });
            }
        };
        Ok(Self {
            ring,
            stop: Some(stop_tx),
            thread: Some(thread),
            buffer,
            period: opened.frames,
            after: opened.after,
            rate,
            what: opened.what,
        })
    }

    fn nap(&self) -> Duration {
        Duration::from_micros((self.period * 500_000 / u64::from(self.rate.max(1))).max(500))
    }

    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        let r = self.ring.write(bytes, self.nap());
        *underruns += self.ring.underruns();
        r
    }

    pub fn delay(&self) -> u64 {
        self.ring.frames() + self.after
    }

    pub fn cut(&mut self) -> Result<()> {
        self.ring.cut();
        Ok(())
    }

    pub fn drain(&mut self) -> Result<()> {
        let then = Duration::from_micros(self.after * 1_000_000 / u64::from(self.rate.max(1)));
        self.ring.drain(then, self.nap())
    }

    pub fn describe(&self) -> String {
        self.what.clone()
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
