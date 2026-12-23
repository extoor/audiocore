//! A CoreAudio output device (macOS), bit for bit: hog mode (no other program, no mixer),
//! the device's physical format set to the stream's rate and an integer depth at least
//! the source's, no volume touched. The Mac's own outputs (built-in speakers and
//! headphones, Bluetooth, AirPlay, virtual and aggregate devices) are opened shared, without
//! hog mode (0.15.2): taken alone they silenced every other sound of the Mac, its alerts
//! too (the screen flashed instead), and they gain nothing from it — float only, no DoP.
//!
//! The IOProc is given float32 (the HAL's virtual format; integer mode is gone since
//! macOS 10.6): a sample of up to 24 bits left-aligned in an integer is exact in a float,
//! and the HAL makes the same integer of it for the device — so 24-bit PCM and DoP (24-bit
//! words with their markers) reach the DAC as they were. Native DSD: CoreAudio has no
//! format for it — DoP only.
//!
//! CoreAudio and CoreFoundation are opened at run time (`dlopen`): the program builds
//! without the macOS SDK (cross-built from Linux), the frameworks are on every Mac.
#![allow(unsafe_code)] // the C interface of CoreAudio

use crate::format::{Busy, Caps, Format, Listed, Stuck};
use crate::ring::Ring;
use anyhow::{Context, Result, anyhow, bail};
use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The output's name (for the log).
pub const NAME: &str = "CoreAudio";
/// The device when none is named: the system's default output.
pub const DEFAULT: &str = "default";

type ObjId = u32;
type OsStatus = i32;

const fn fourcc(s: &[u8; 4]) -> u32 {
    (s[0] as u32) << 24 | (s[1] as u32) << 16 | (s[2] as u32) << 8 | s[3] as u32
}

const SYSTEM: ObjId = 1;
const GLOBAL: u32 = fourcc(b"glob");
const OUTPUT: u32 = fourcc(b"outp");
const DEVICES: u32 = fourcc(b"dev#");
const DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
/// kAudioHardwarePropertyRunLoop
const RUN_LOOP: u32 = fourcc(b"rnlp");
const NAME_PROP: u32 = fourcc(b"lnam");
const UID: u32 = fourcc(b"uid ");
const STREAMS: u32 = fourcc(b"stm#");
const TRANSPORT: u32 = fourcc(b"tran");
const TRANSPORT_USB: u32 = fourcc(b"usb ");
/// Transports of the Mac's own outputs: opened shared ([`shared`]).
const TRANSPORT_SHARED: [u32; 6] = [
    fourcc(b"bltn"),
    fourcc(b"blue"),
    fourcc(b"blea"),
    fourcc(b"airp"),
    fourcc(b"virt"),
    fourcc(b"grup"),
];

/// A device opened without hog mode: one of the Mac's own outputs, not a DAC.
fn shared(dev: ObjId) -> bool {
    get::<u32>(dev, addr(TRANSPORT, GLOBAL)).is_ok_and(|t| TRANSPORT_SHARED.contains(&t))
}
const HOG: u32 = fourcc(b"oink");
const NOMINAL_RATE: u32 = fourcc(b"nsrt");
/// kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioDevicePropertyDeviceIsAlive
const RUNNING_SOMEWHERE: u32 = fourcc(b"gone");
const ALIVE: u32 = fourcc(b"livn");
const BUFFER_FRAMES: u32 = fourcc(b"fsiz");
const LATENCY: u32 = fourcc(b"ltnc");
const SAFETY: u32 = fourcc(b"saft");
/// kAudioStreamPropertyAvailablePhysicalFormats: `AudioStreamRangedDescription`s (`pft#` is
/// the deprecated list of bare descriptions, 40 bytes each — read as ranged ones, nothing matched)
const PHYSICAL_FORMATS: u32 = fourcc(b"pfta");
const PHYSICAL_FORMAT: u32 = fourcc(b"pft ");
const VIRTUAL_FORMAT: u32 = fourcc(b"sfmt");
const LPCM: u32 = fourcc(b"lpcm");
const FLAG_FLOAT: u32 = 1;
const FLAG_SIGNED: u32 = 4;
const UTF8: u32 = 0x0800_0100;

#[repr(C)]
#[derive(Clone, Copy)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Asbd {
    rate: f64,
    format_id: u32,
    flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Ranged {
    format: Asbd,
    min: f64,
    max: f64,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct BufferList {
    count: u32,
    buffers: [Buffer; 1],
}

const _: () = assert!(std::mem::size_of::<Asbd>() == 40);
const _: () = assert!(std::mem::size_of::<Ranged>() == 56);

type IoProc = unsafe extern "C" fn(
    ObjId,
    *const c_void,
    *const BufferList,
    *const c_void,
    *mut BufferList,
    *const c_void,
    *mut c_void,
) -> OsStatus;

/// AudioObjectPropertyListenerProc: the object, how many addresses changed, which; ours.
type Listener = unsafe extern "C" fn(ObjId, u32, *const Address, *mut c_void) -> OsStatus;

/// The functions taken from the frameworks.
struct Api {
    get_size: unsafe extern "C" fn(ObjId, *const Address, u32, *const c_void, *mut u32) -> OsStatus,
    get: unsafe extern "C" fn(
        ObjId,
        *const Address,
        u32,
        *const c_void,
        *mut u32,
        *mut c_void,
    ) -> OsStatus,
    set: unsafe extern "C" fn(
        ObjId,
        *const Address,
        u32,
        *const c_void,
        u32,
        *const c_void,
    ) -> OsStatus,
    create_proc: unsafe extern "C" fn(ObjId, IoProc, *mut c_void, *mut *mut c_void) -> OsStatus,
    destroy_proc: unsafe extern "C" fn(ObjId, *mut c_void) -> OsStatus,
    start: unsafe extern "C" fn(ObjId, *mut c_void) -> OsStatus,
    stop: unsafe extern "C" fn(ObjId, *mut c_void) -> OsStatus,
    listen: unsafe extern "C" fn(ObjId, *const Address, Listener, *mut c_void) -> OsStatus,
    cf_string: unsafe extern "C" fn(*const c_void, *mut c_char, isize, u32) -> u8,
    cf_release: unsafe extern "C" fn(*const c_void),
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    API.get_or_init(load).as_ref().map_err(|e| anyhow!("{e}"))
}

// the fields' types are the transmutes' annotations
#[allow(clippy::missing_transmute_annotations)]
fn load() -> std::result::Result<Api, String> {
    let open = |path: &CStr| {
        // SAFETY: a valid C string; the handle is kept for the program's life
        let h = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if h.is_null() {
            Err(format!("{}: не загружается", path.to_string_lossy()))
        } else {
            Ok(h)
        }
    };
    let ca = open(c"/System/Library/Frameworks/CoreAudio.framework/CoreAudio")?;
    let cf = open(c"/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")?;
    let sym = |h: *mut c_void, name: &CStr| {
        // SAFETY: an open handle and a valid C string
        let p = unsafe { libc::dlsym(h, name.as_ptr()) };
        if p.is_null() {
            Err(format!("нет функции {}", name.to_string_lossy()))
        } else {
            Ok(p)
        }
    };
    // SAFETY: each symbol is the C function of that signature (AudioHardware.h, CFString.h)
    unsafe {
        Ok(Api {
            get_size: std::mem::transmute(sym(ca, c"AudioObjectGetPropertyDataSize")?),
            get: std::mem::transmute(sym(ca, c"AudioObjectGetPropertyData")?),
            set: std::mem::transmute(sym(ca, c"AudioObjectSetPropertyData")?),
            create_proc: std::mem::transmute(sym(ca, c"AudioDeviceCreateIOProcID")?),
            destroy_proc: std::mem::transmute(sym(ca, c"AudioDeviceDestroyIOProcID")?),
            start: std::mem::transmute(sym(ca, c"AudioDeviceStart")?),
            stop: std::mem::transmute(sym(ca, c"AudioDeviceStop")?),
            listen: std::mem::transmute(sym(ca, c"AudioObjectAddPropertyListener")?),
            cf_string: std::mem::transmute(sym(cf, c"CFStringGetCString")?),
            cf_release: std::mem::transmute(sym(cf, c"CFRelease")?),
        })
    }
}

fn addr(selector: u32, scope: u32) -> Address {
    Address {
        selector,
        scope,
        element: 0,
    }
}

fn check(st: OsStatus, what: &str) -> Result<()> {
    if st == 0 {
        Ok(())
    } else {
        let b = st.to_be_bytes();
        let code = if b.iter().all(|c| c.is_ascii_graphic()) {
            format!("'{}'", String::from_utf8_lossy(&b))
        } else {
            st.to_string()
        };
        bail!("CoreAudio: {what}: ошибка {code}")
    }
}

/// A property of plain values (`T`: a C type without pointers to own).
fn get<T: Copy + Default>(obj: ObjId, a: Address) -> Result<T> {
    let api = api()?;
    let mut v = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `v` has room for `size` bytes
    let st = unsafe { (api.get)(obj, &a, 0, std::ptr::null(), &mut size, (&raw mut v).cast()) };
    check(st, "чтение свойства")?;
    Ok(v)
}

/// A property that is an array of `T`.
fn get_list<T: Copy + Default>(obj: ObjId, a: Address) -> Result<Vec<T>> {
    let api = api()?;
    let mut size = 0u32;
    // SAFETY: plain out parameters
    check(
        unsafe { (api.get_size)(obj, &a, 0, std::ptr::null(), &mut size) },
        "размер свойства",
    )?;
    let mut v = vec![T::default(); size as usize / std::mem::size_of::<T>()];
    // SAFETY: `v` has room for `size` bytes
    let st = unsafe {
        (api.get)(
            obj,
            &a,
            0,
            std::ptr::null(),
            &mut size,
            v.as_mut_ptr().cast(),
        )
    };
    check(st, "чтение свойства")?;
    v.truncate(size as usize / std::mem::size_of::<T>());
    Ok(v)
}

fn set<T: Copy>(obj: ObjId, a: Address, v: &T) -> Result<()> {
    let api = api()?;
    // SAFETY: `v` is `size_of::<T>()` bytes
    let st = unsafe {
        (api.set)(
            obj,
            &a,
            0,
            std::ptr::null(),
            std::mem::size_of::<T>() as u32,
            (v as *const T).cast(),
        )
    };
    check(st, "запись свойства")
}

/// A CFString property as text.
fn string(obj: ObjId, selector: u32) -> Option<String> {
    let api = api().ok()?;
    let s: usize = get(obj, addr(selector, GLOBAL)).ok()?;
    if s == 0 {
        return None;
    }
    let s = s as *const c_void;
    let mut buf = [0 as c_char; 512];
    // SAFETY: a CFString we own (the property's rule: the caller releases it), the
    // buffer's length given
    let ok = unsafe { (api.cf_string)(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) };
    // SAFETY: as above, released once
    unsafe { (api.cf_release)(s) };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString wrote a NUL-terminated string into `buf`
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn output_streams(dev: ObjId) -> Vec<ObjId> {
    get_list(dev, addr(STREAMS, OUTPUT)).unwrap_or_default()
}

fn outputs() -> Result<Vec<ObjId>> {
    Ok(get_list::<ObjId>(SYSTEM, addr(DEVICES, GLOBAL))?
        .into_iter()
        .filter(|&d| !output_streams(d).is_empty())
        .collect())
}

fn default_output() -> Option<ObjId> {
    get(SYSTEM, addr(DEFAULT_OUTPUT, GLOBAL)).ok()
}

/// The output devices: their UIDs (what `--device` names exactly), names, transport.
pub fn list() -> Vec<Listed> {
    let default = default_output();
    outputs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|d| {
            Some(Listed {
                spec: string(d, UID)?,
                name: string(d, NAME_PROP).unwrap_or_default(),
                usb: get::<u32>(d, addr(TRANSPORT, GLOBAL)).ok() == Some(TRANSPORT_USB),
                default: Some(d) == default,
            })
        })
        .collect()
}

/// Calls `f` when an output comes or goes, or another becomes the system's default (often
/// several times for one), for the program's life: on a thread of CoreAudio's own.
pub fn watch(f: impl Fn() + Send + Sync + 'static) -> Result<()> {
    type News = Box<dyn Fn() + Send + Sync>;
    unsafe extern "C" fn news(_: ObjId, _: u32, _: *const Address, f: *mut c_void) -> OsStatus {
        // SAFETY: the box below, never freed
        let f = unsafe { &*f.cast::<News>() };
        // a panic must not go through CoreAudio
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        0
    }
    let api = api()?;
    // else the news wait for a run loop of the main thread, which `serve` has only with the
    // menu bar's icon
    if let Err(e) = set(SYSTEM, addr(RUN_LOOP, GLOBAL), &std::ptr::null::<c_void>()) {
        qlog::debug!("CoreAudio: свой поток новостей: {e:#}");
    }
    let f: News = Box::new(f);
    let f: *mut News = Box::into_raw(Box::new(f));
    for (selector, what) in [
        (DEVICES, "список устройств"),
        (DEFAULT_OUTPUT, "выход по умолчанию"),
    ] {
        // SAFETY: a valid address (copied by the call); `f` lives as long as the program
        check(
            unsafe { (api.listen)(SYSTEM, &addr(selector, GLOBAL), news, f.cast()) },
            what,
        )?;
    }
    Ok(())
}

/// Whether the output at `path` leaves the system's default as it is while it plays, so
/// that `auto` may follow another default: one held in hog mode takes it away itself.
pub fn follows(path: &str) -> bool {
    find(path).is_ok_and(shared)
}

/// `default`, a device's UID, or a part of its name (any case) → its UID.
pub fn device_path(spec: &str) -> Result<String> {
    let all = list();
    let found = if spec == DEFAULT {
        all.iter().find(|l| l.default)
    } else {
        let low = spec.to_lowercase();
        all.iter()
            .find(|l| l.spec == spec)
            .or_else(|| all.iter().find(|l| l.name.to_lowercase().contains(&low)))
    };
    Ok(found
        .with_context(|| format!("нет устройства вывода «{spec}» (список — quasar-sink devices)"))?
        .spec
        .clone())
}

fn find(uid: &str) -> Result<ObjId> {
    outputs()?
        .into_iter()
        .find(|&d| string(d, UID).as_deref() == Some(uid))
        .with_context(|| format!("устройства {uid} больше нет"))
}

/// The device's first output stream and its physical formats.
fn stream(dev: ObjId) -> Result<(ObjId, Vec<Ranged>)> {
    let s = *output_streams(dev)
        .first()
        .context("у устройства нет выхода")?;
    Ok((s, get_list(s, addr(PHYSICAL_FORMATS, GLOBAL))?))
}

/// An integer linear PCM format of `bits` with two channels or more.
fn integer(f: &Asbd, bits: u32) -> bool {
    f.format_id == LPCM
        && f.flags & FLAG_FLOAT == 0
        && f.flags & FLAG_SIGNED != 0
        && f.bits == bits
        && f.channels >= 2
}

/// A 32-bit float linear PCM format with two channels or more.
fn float32(f: &Asbd) -> bool {
    f.format_id == LPCM && f.flags & FLAG_FLOAT != 0 && f.bits == 32 && f.channels >= 2
}

/// The physical format for `format` at `rate` (stereo first), if the device has one: an
/// integer one of its bits; for S32_LE, on a device with no integer format at all (the
/// built-in speakers), 32-bit float — the samples it gets are ours exactly (16 and 24 bits
/// fit a float's 24-bit mantissa), but not DoP (`exact`).
fn physical(formats: &[Ranged], format: Format, rate: u32) -> Option<Asbd> {
    let bits = format.pcm_bits()?;
    let r = f64::from(rate);
    let at = |f: &&Ranged| f.min <= r && r <= f.max;
    let floats =
        format == Format::S32Le && !formats.iter().any(|f| integer(&f.format, f.format.bits));
    formats
        .iter()
        .filter(|f| at(f) && integer(&f.format, bits))
        .min_by_key(|f| f.format.channels)
        .or_else(|| {
            formats
                .iter()
                .filter(|f| floats && at(f) && float32(&f.format))
                .min_by_key(|f| f.format.channels)
        })
        .map(|f| Asbd {
            rate: r,
            ..f.format
        })
}

pub fn caps(path: &str) -> Result<Caps> {
    let (_, formats) = stream(find(path)?)?;
    let mut c = Caps {
        formats: Vec::new(),
        channels: (u32::MAX, 0),
        rates: (u32::MAX, 0),
    };
    for f in &formats {
        c.channels = (
            c.channels.0.min(f.format.channels),
            c.channels.1.max(f.format.channels),
        );
        c.rates = (c.rates.0.min(f.min as u32), c.rates.1.max(f.max as u32));
        for t in [Format::S16Le, Format::S24_3Le, Format::S32Le] {
            if t.pcm_bits().is_some_and(|b| integer(&f.format, b)) && !c.formats.contains(&t) {
                c.formats.push(t);
            }
        }
    }
    // float only: played as S32_LE (`physical`)
    if c.formats.is_empty() && formats.iter().any(|f| float32(&f.format)) {
        c.formats.push(Format::S32Le);
    }
    Ok(c)
}

pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    if channels != 2 {
        return Ok(false);
    }
    let (_, formats) = stream(find(path)?)?;
    Ok(physical(&formats, format, rate).is_some())
}

/// `takes` with the samples reaching the device as integers (DoP needs it: a float-only
/// device is no DAC that would see its markers).
pub fn exact(path: &str, format: Format, rate: u32) -> Result<bool> {
    let (_, formats) = stream(find(path)?)?;
    Ok(physical(&formats, format, rate).is_some_and(|f| f.flags & FLAG_FLOAT == 0))
}

/// The IOProc's thread is CoreAudio's own, real-time: the writing thread needs no more.
pub fn realtime(_prio: i32) -> bool {
    true
}

/// What the IOProc reads; `calls` — how often it was called (the device really runs).
struct Shared {
    ring: Ring,
    format: Format,
    calls: std::sync::atomic::AtomicU64,
}

/// One channel's sample of `format` (little-endian, left-aligned) → float, exactly.
fn sample(s: &[u8]) -> f32 {
    let mut v = [0u8; 4];
    v[4 - s.len()..].copy_from_slice(s);
    i32::from_le_bytes(v) as f32 / 2_147_483_648.0
}

/// A buffer of the IOProc as floats.
fn floats<'a>(b: &Buffer) -> &'a mut [f32] {
    if b.data.is_null() {
        return &mut [];
    }
    // SAFETY: CoreAudio's buffer of `size` bytes of float32, ours for the IOProc's call
    // (the slice doesn't leave it)
    unsafe { std::slice::from_raw_parts_mut(b.data.cast::<f32>(), b.size as usize / 4) }
}

/// The IOProc: the device's buffers filled from the ring (other channels silent, the rest
/// silence when it is empty).
unsafe extern "C" fn io_proc(
    _dev: ObjId,
    _now: *const c_void,
    _input: *const BufferList,
    _input_time: *const c_void,
    output: *mut BufferList,
    _output_time: *const c_void,
    data: *mut c_void,
) -> OsStatus {
    // SAFETY: `data` is the Shared the Pcm keeps alive until the IOProc is destroyed;
    // `output` is CoreAudio's list of `count` buffers of float32
    let (sh, list) = unsafe { (&*data.cast::<Shared>(), &mut *output) };
    sh.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let count = list.count as usize;
    if count == 0 {
        return 0;
    }
    // SAFETY: as above
    let bufs = unsafe { std::slice::from_raw_parts(list.buffers.as_ptr(), count) };
    // the buffers as floats: one interleaved buffer of all channels, or one a channel
    let out = |i: usize| floats(&bufs[i]);
    let width = sh.format.bytes();
    let bpf = width * 2;
    if count == 1 {
        let ch = (bufs[0].channels as usize).max(1);
        let o = out(0);
        let frames = o.len() / ch;
        let mut f = 0;
        // pieces of whole frames (the ring's size and positions are)
        sh.ring.read(frames * bpf, |bytes| {
            for p in bytes.chunks_exact(bpf) {
                let at = f * ch;
                o[at] = sample(&p[..width]);
                if ch > 1 {
                    o[at + 1] = sample(&p[width..]);
                }
                o[at + 2.min(ch)..at + ch].fill(0.0);
                f += 1;
            }
        });
        o[f * ch..].fill(0.0);
    } else {
        let frames = bufs.iter().map(|b| b.size as usize / 4).min().unwrap_or(0);
        let (l, r) = (out(0), out(1));
        let mut f = 0;
        sh.ring.read(frames * bpf, |bytes| {
            for p in bytes.chunks_exact(bpf) {
                l[f] = sample(&p[..width]);
                r[f] = sample(&p[width..]);
                f += 1;
            }
        });
        l[f..].fill(0.0);
        r[f..].fill(0.0);
        for i in 2..count {
            out(i).fill(0.0);
        }
    }
    0
}

/// An open device.
pub struct Pcm {
    dev: ObjId,
    stream: ObjId,
    proc_id: *mut c_void,
    shared: Arc<Shared>,
    /// The stream's physical format before, given back when closed.
    before: Asbd,
    pub buffer: u64,
    pub period: u64,
    /// Frames the device holds after the IOProc (its latencies and buffer).
    after: u64,
    rate: u32,
    what: String,
}

// SAFETY: the IOProc's id is an opaque handle CoreAudio takes from any thread
unsafe impl Send for Pcm {}

fn hog_owner(dev: ObjId) -> Result<i32> {
    get(dev, addr(HOG, GLOBAL))
}

/// Takes the device for this process alone (hog mode); `Busy` if another holds it.
fn hog(dev: ObjId) -> Result<()> {
    // SAFETY: no arguments
    let me = unsafe { libc::getpid() };
    match hog_owner(dev)? {
        -1 => {
            // setting toggles: free → ours
            let mut v: i32 = me;
            set(dev, addr(HOG, GLOBAL), &v)?;
            v = hog_owner(dev)?;
            if v != me {
                return Err(Busy(Some(format!("pid {v}"))).into());
            }
            Ok(())
        }
        p if p == me => Ok(()),
        p => Err(Busy(Some(format!("pid {p}"))).into()),
    }
}

/// Another rate and back: a USB DAC that would not start is told its rate anew.
fn nudge(dev: ObjId, stream: ObjId, formats: &[Ranged], want: &Asbd) {
    let other = [44_100, 48_000].into_iter().find_map(|r| {
        physical(formats, Format::S32Le, r)
            .or_else(|| physical(formats, Format::S16Le, r))
            .filter(|f| f.rate != want.rate)
    });
    for f in other.iter().chain([want]) {
        settle(dev, stream, f);
        std::thread::sleep(RATE_SETTLES);
    }
}

/// A DAC whose rate has just changed says so before it runs at it (its clock starts):
/// this long, then it is started.
const RATE_SETTLES: Duration = Duration::from_millis(250);

/// The stream's physical format back to `before` (what the mixer had), waited for: the
/// device changes it on its own time, and a change still landing when the device is opened
/// again (hog released, then taken at once) left the next AudioDeviceStart blocking for
/// seconds and failing with 35, then running without calling the IOProc (a USB DAC on
/// macOS, 15.12.2026). The Mac's own outputs only: a DAC keeps the rate it played at (the
/// mixer takes any) — given back at each pause, it changed its rate twice for nothing, and
/// one stopped running on the way (35 at each start until it was plugged in anew; a
/// Savitech, 48 kHz → 352.8 → 48, 23.12.2026).
fn restore(dev: ObjId, stream: ObjId, before: &Asbd) {
    if before.format_id != 0 && shared(dev) {
        settle(dev, stream, before);
    }
}

/// Sets the stream's physical format and waits until the device has it.
fn settle(dev: ObjId, stream: ObjId, before: &Asbd) {
    if set(stream, addr(PHYSICAL_FORMAT, GLOBAL), before).is_err() {
        return;
    }
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(2) {
        let now: Asbd = get(stream, addr(PHYSICAL_FORMAT, GLOBAL)).unwrap_or_default();
        let nominal: f64 = get(dev, addr(NOMINAL_RATE, GLOBAL)).unwrap_or(0.0);
        if now.rate == before.rate && now.bits == before.bits && nominal == before.rate {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    qlog::warn!("CoreAudio: {} Гц не установились за 2 с", before.rate);
}

/// How often the device is started before giving up, and the pause between ([`Pcm::open`]).
const START_TRIES: u32 = 3;
const START_PAUSE: Duration = Duration::from_millis(500);

/// The IOProc made and the device started, the IOProc seen called (a device that said 0 and
/// never calls it is not running); on failure nothing is left of it.
fn start(api: &Api, dev: ObjId, shared: &Arc<Shared>, proc_id: &mut *mut c_void) -> Result<()> {
    *proc_id = std::ptr::null_mut();
    // SAFETY: the Shared outlives the IOProc (destroyed in Drop, or below, before it goes)
    check(
        unsafe { (api.create_proc)(dev, io_proc, Arc::as_ptr(shared).cast_mut().cast(), proc_id) },
        "IOProc",
    )?;
    // SAFETY: the IOProc just made
    let mut started = check(unsafe { (api.start)(dev, *proc_id) }, "старт");
    if started.is_ok() {
        let since = Instant::now();
        while shared.calls.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            if since.elapsed() > Duration::from_secs(2) {
                started = Err(anyhow!("CoreAudio: нет вызовов за 2 с"));
                // SAFETY: the IOProc started above
                unsafe { (api.stop)(dev, *proc_id) };
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    if started.is_err() {
        // SAFETY: as above, stopped (or never started)
        unsafe { (api.destroy_proc)(dev, *proc_id) };
    }
    started
}

fn unhog(dev: ObjId) {
    // SAFETY: no arguments
    let me = unsafe { libc::getpid() };
    if hog_owner(dev).ok() == Some(me) {
        let _ = set(dev, addr(HOG, GLOBAL), &me);
    }
}

impl Pcm {
    /// Opens the device (`path`: its UID) for `format` at `rate` exactly, hogged (shared:
    /// the Mac's own outputs, see [`shared`]); the
    /// buffer about `buffer_us` long, the IOProc called every `period_us` or so.
    pub fn open(
        path: &str,
        format: Format,
        channels: u32,
        rate: u32,
        buffer_us: u32,
        period_us: u32,
    ) -> Result<Self> {
        if channels != 2 {
            bail!("только стерео");
        }
        let dev = find(path)?;
        let name = string(dev, NAME_PROP).unwrap_or_else(|| path.to_string());
        let (stream, formats) = stream(dev)?;
        let want = physical(&formats, format, rate)
            .with_context(|| format!("{name}: не принимает {} на {rate} Гц", format.name()))?;
        let t0 = Instant::now();
        let alone = !shared(dev);
        if alone {
            hog(dev)?;
        }
        let before: Asbd = get(stream, addr(PHYSICAL_FORMAT, GLOBAL)).unwrap_or_default();
        let opened = (|| -> Result<Self> {
            let t_hog = t0.elapsed();
            set(stream, addr(PHYSICAL_FORMAT, GLOBAL), &want)?;
            // the rate changes on the device's own time
            let since = Instant::now();
            loop {
                let now: Asbd = get(stream, addr(PHYSICAL_FORMAT, GLOBAL))?;
                let nominal: f64 = get(dev, addr(NOMINAL_RATE, GLOBAL))?;
                if now.rate == want.rate && now.bits == want.bits && nominal == want.rate {
                    break;
                }
                if since.elapsed() > Duration::from_secs(2) {
                    bail!(
                        "{name}: формат не установился ({} бит {} Гц вместо {} бит {rate} Гц)",
                        now.bits,
                        now.rate,
                        want.bits
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if alone && before.rate != want.rate {
                std::thread::sleep(RATE_SETTLES);
            }
            let t_format = t0.elapsed() - t_hog;
            let virt: Asbd = get(stream, addr(VIRTUAL_FORMAT, GLOBAL))?;
            if virt.format_id != LPCM || virt.flags & FLAG_FLOAT == 0 || virt.bits != 32 {
                bail!("{name}: IOProc ждёт не float32 ({} бит)", virt.bits);
            }
            let period = (u64::from(rate) * u64::from(period_us) / 1_000_000).max(64) as u32;
            let _ = set(dev, addr(BUFFER_FRAMES, GLOBAL), &period);
            let period = get::<u32>(dev, addr(BUFFER_FRAMES, GLOBAL)).unwrap_or(period);
            let lat = |obj, sel, scope| u64::from(get::<u32>(obj, addr(sel, scope)).unwrap_or(0));
            let after = lat(dev, LATENCY, OUTPUT)
                + lat(dev, SAFETY, OUTPUT)
                + lat(stream, LATENCY, GLOBAL)
                + u64::from(period);
            let buffer = u64::from(rate) * u64::from(buffer_us) / 1_000_000;
            let shared = Arc::new(Shared {
                // one pulled out calls the IOProc no more, and says nothing
                ring: Ring::new(buffer as usize, format.bytes() * 2)
                    .watched(move || get::<u32>(dev, addr(ALIVE, GLOBAL)).is_ok_and(|a| a != 0)),
                format,
                calls: std::sync::atomic::AtomicU64::new(0),
            });
            let api = api()?;
            // started: the IOProc called. A USB DAC that has just said its new rate may not run
            // at it yet: AudioDeviceStart then blocks for seconds and fails (35), or says 0 and
            // never calls the IOProc (macOS, 15–16.12.2026: 44.1 kHz, then 352.8 kHz at once);
            // again after a pause, a few times
            let mut proc_id = std::ptr::null_mut();
            let mut tries = 0;
            let t_start = Instant::now();
            loop {
                tries += 1;
                let tried = Instant::now();
                match start(api, dev, &shared, &mut proc_id) {
                    Ok(()) => break,
                    Err(e) if tries < START_TRIES => {
                        qlog::warn!(
                            "{name}: {} {rate} Гц не запустился за {:.1} с ({e:#}), повтор {}",
                            format.name(),
                            tried.elapsed().as_secs_f64(),
                            tries + 1
                        );
                        std::thread::sleep(START_PAUSE);
                        if alone {
                            nudge(dev, stream, &formats, &want);
                        }
                    }
                    Err(e) => {
                        return Err(Stuck(format!(
                            "{name}: {} {rate} Гц не запустился ({tries} раза, {:.1} с): {e:#}",
                            format.name(),
                            t_start.elapsed().as_secs_f64()
                        ))
                        .into());
                    }
                }
            }
            let took = t0.elapsed();
            if took > Duration::from_secs(1) {
                qlog::warn!(
                    "{name}: открытие на {rate} Гц — {:.1} с (захват {:.2}, формат {:.2}, старт {:.2}, попыток {tries})",
                    took.as_secs_f64(),
                    t_hog.as_secs_f64(),
                    t_format.as_secs_f64(),
                    t_start.elapsed().as_secs_f64()
                );
            }
            Ok(Self {
                dev,
                stream,
                proc_id,
                shared,
                before,
                buffer,
                period: u64::from(period),
                after,
                rate,
                what: format!(
                    "{name}: {} бит{} {} Гц, {}",
                    want.bits,
                    if want.flags & FLAG_FLOAT != 0 {
                        " float"
                    } else {
                        ""
                    },
                    want.rate as u32,
                    if alone {
                        "монопольно"
                    } else {
                        "общий доступ"
                    }
                ),
            })
        })();
        if let Err(e) = &opened {
            // what the device says of itself, for the log: a DAC that would not start
            let now: Asbd = get(stream, addr(PHYSICAL_FORMAT, GLOBAL)).unwrap_or_default();
            qlog::warn!(
                "{name}: {e:#}; устройство: формат {} бит {} Гц, частота {} Гц, живо {}, работает где-то {}, захват у pid {}, было {} бит {} Гц",
                now.bits,
                now.rate,
                get::<f64>(dev, addr(NOMINAL_RATE, GLOBAL)).unwrap_or(0.0),
                get::<u32>(dev, addr(ALIVE, GLOBAL)).map_or(-1, i64::from),
                get::<u32>(dev, addr(RUNNING_SOMEWHERE, GLOBAL)).map_or(-1, i64::from),
                hog_owner(dev).unwrap_or(0),
                before.bits,
                before.rate
            );
            restore(dev, stream, &before);
            unhog(dev);
        }
        opened
    }

    fn nap(&self) -> Duration {
        Duration::from_micros((self.period * 500_000 / u64::from(self.rate.max(1))).max(500))
    }

    /// Writes whole frames (blocks until the buffer has room).
    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        let r = self.shared.ring.write(bytes, self.nap());
        *underruns += self.shared.ring.underruns();
        r
    }

    /// Frames written and not played yet.
    pub fn delay(&self) -> u64 {
        self.shared.ring.frames() + self.after
    }

    pub fn cut(&mut self) -> Result<()> {
        self.shared.ring.cut();
        Ok(())
    }

    pub fn drain(&mut self) -> Result<()> {
        let then = Duration::from_micros(self.after * 1_000_000 / u64::from(self.rate.max(1)));
        self.shared.ring.drain(then, self.nap())
    }

    pub fn describe(&self) -> String {
        format!("CoreAudio, {}", self.what)
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            // SAFETY: our IOProc on our device, stopped and destroyed once; after this
            // CoreAudio no longer calls it, and the Shared may go
            unsafe {
                (api.stop)(self.dev, self.proc_id);
                (api.destroy_proc)(self.dev, self.proc_id);
            }
        }
        restore(self.dev, self.stream, &self.before);
        unhog(self.dev);
    }
}
