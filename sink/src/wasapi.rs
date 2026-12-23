//! A WASAPI output device (Windows) in exclusive mode, bit for bit: the stream's own
//! format goes to the driver as it is (no mixer, no resampling, no volume), the device's
//! buffer filled on its event by a thread of ours under MMCSS ("Pro Audio").
//!
//! PCM in 16, 24 (three bytes) or 32 bits (24-bit sources left-aligned in it), DSD as DoP
//! (native DSD on Windows is only through a DAC maker's ASIO driver: not here).
//!
//! COM lives on the render thread: it opens the device, says how it went, and fills the
//! buffer from the ring (see `ring`) until told to stop.
#![allow(unsafe_code)] // COM calls

use crate::format::{Busy, Caps, Format, Listed};
use crate::ring::Ring;
use anyhow::{Context, Result, anyhow, bail};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_IN_USE,
    AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_SHAREMODE_EXCLUSIVE,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole,
    IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, implement, w};

/// The device when none is named: the system's default output.
pub const DEFAULT: &str = "default";

const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const FRONT_LEFT_RIGHT: u32 = 3;
/// The device's enumerator ("USB" …): `DEVPKEY_Device_EnumeratorName`.
const ENUMERATOR: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 24,
};
/// Rates asked of a device for `caps`.
const RATES: [u32; 10] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
];

/// COM for this thread (multithreaded; a thread that has it already keeps its own).
fn com() {
    thread_local!(static ON: () = {
        // SAFETY: no pointers; once a thread
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    });
    ON.with(|_| {});
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    com();
    // SAFETY: a plain COM creation
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .context("WASAPI: нет списка устройств")
}

/// A string COM gave (freed here).
fn take(p: PWSTR) -> String {
    // SAFETY: a NUL-terminated string from COM's allocator, freed once
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn prop(dev: &IMMDevice, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: COM calls on a live device; the PROPVARIANT is dropped (cleared) by Rust
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let v = store.GetValue(key).ok()?;
        PropVariantToStringAlloc(&v).ok().map(take)
    }
}

fn id(dev: &IMMDevice) -> Option<String> {
    // SAFETY: a live device
    unsafe { dev.GetId() }.ok().map(take)
}

/// The active outputs: their endpoint ids (what `--device` names exactly), names, and
/// whether on USB.
pub fn list() -> Vec<Listed> {
    let Ok(e) = enumerator() else {
        return Vec::new();
    };
    // SAFETY: COM calls on live objects
    unsafe {
        let default = e
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| id(&d));
        let Ok(all) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        (0..all.GetCount().unwrap_or(0))
            .filter_map(|i| {
                let d = all.Item(i).ok()?;
                let spec = id(&d)?;
                Some(Listed {
                    name: prop(&d, &PKEY_Device_FriendlyName).unwrap_or_default(),
                    usb: prop(&d, &ENUMERATOR).is_some_and(|e| e.eq_ignore_ascii_case("USB")),
                    default: default.as_deref() == Some(spec.as_str()),
                    spec,
                })
            })
            .collect()
    }
}

/// The system's news of its endpoints.
#[implement(IMMNotificationClient)]
struct News(Box<dyn Fn() + Send + Sync>);

impl IMMNotificationClient_Impl for News_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        (self.0)();
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        (self.0)();
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        (self.0)();
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if (flow, role) == (eRender, eConsole) {
            (self.0)();
        }
        Ok(())
    }
    /// Volumes, names, formats: many, and none of them ours.
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Calls `f` when an endpoint comes or goes, or another becomes the default (often several
/// times for one), for the program's life: on a thread of the system's.
pub fn watch(f: impl Fn() + Send + Sync + 'static) -> Result<()> {
    let e = enumerator()?;
    let news: IMMNotificationClient = News(Box::new(f)).into();
    // SAFETY: COM calls on live objects
    unsafe { e.RegisterEndpointNotificationCallback(&news) }.context("WASAPI: новости выходов")?;
    // both live as long as the program: the news stop with the enumerator
    std::mem::forget((e, news));
    Ok(())
}

/// `default`, an endpoint id, or a part of a device's name (any case) → its endpoint id.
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

fn device(path: &str) -> Result<IMMDevice> {
    let e = enumerator()?;
    // SAFETY: a COM call with a valid string
    unsafe { e.GetDevice(&HSTRING::from(path)) }
        .with_context(|| format!("устройства {path} больше нет"))
}

fn client(dev: &IMMDevice) -> Result<IAudioClient> {
    // SAFETY: a live device
    unsafe { dev.Activate::<IAudioClient>(CLSCTX_ALL, None) }.context("WASAPI: Activate")
}

/// The exclusive formats for `format` at `rate`: 32-bit samples are offered as 32 valid
/// bits, then 24 (a 24-bit DAC's driver asks for that; the data is left-aligned either way).
fn waves(format: Format, rate: u32) -> Vec<WAVEFORMATEXTENSIBLE> {
    let Some(bits) = format.pcm_bits() else {
        return Vec::new();
    };
    let valid: &[u16] = if bits == 32 {
        &[32, 24]
    } else {
        &[bits as u16]
    };
    valid
        .iter()
        .map(|&v| {
            let block = 2 * format.bytes() as u16;
            WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                    nChannels: 2,
                    nSamplesPerSec: rate,
                    nAvgBytesPerSec: rate * u32::from(block),
                    nBlockAlign: block,
                    wBitsPerSample: bits as u16,
                    cbSize: 22,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: v,
                },
                dwChannelMask: FRONT_LEFT_RIGHT,
                SubFormat: SUBTYPE_PCM,
            }
        })
        .collect()
}

/// The first of `waves` the device takes exclusively.
fn supported(c: &IAudioClient, format: Format, rate: u32) -> Option<WAVEFORMATEXTENSIBLE> {
    waves(format, rate).into_iter().find(|w| {
        // SAFETY: a valid WAVEFORMATEXTENSIBLE; no closest match asked in exclusive mode
        unsafe {
            c.IsFormatSupported(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                (w as *const WAVEFORMATEXTENSIBLE).cast(),
                None,
            )
        }
        .is_ok()
    })
}

pub fn caps(path: &str) -> Result<Caps> {
    let c = client(&device(path)?)?;
    let mut caps = Caps {
        formats: Vec::new(),
        channels: (2, 2),
        rates: (u32::MAX, 0),
    };
    for f in [Format::S16Le, Format::S24_3Le, Format::S32Le] {
        for r in RATES {
            if supported(&c, f, r).is_some() {
                if !caps.formats.contains(&f) {
                    caps.formats.push(f);
                }
                caps.rates = (caps.rates.0.min(r), caps.rates.1.max(r));
            }
        }
    }
    Ok(caps)
}

pub fn takes(path: &str, format: Format, channels: u32, rate: u32) -> Result<bool> {
    if channels != 2 {
        return Ok(false);
    }
    Ok(supported(&client(&device(path)?)?, format, rate).is_some())
}

struct Shared {
    ring: Ring,
    stop: AtomicBool,
}

/// What the render thread tells once the device is open.
struct Opened {
    buffer_frames: u32,
    /// Frames the device holds after us (its buffer and latency).
    after: u64,
    what: String,
}

/// An open device.
pub struct Pcm {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub buffer: u64,
    pub period: u64,
    after: u64,
    rate: u32,
    what: String,
}

fn hr_error(e: windows::core::Error, name: &str) -> anyhow::Error {
    if e.code() == AUDCLNT_E_DEVICE_IN_USE {
        Busy(None).into()
    } else if e.code() == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
        anyhow!(
            "{name}: монопольный режим запрещён (Свойства устройства → Дополнительно → «Разрешить приложениям использовать устройство в монопольном режиме»)"
        )
    } else {
        anyhow!("{name}: {e}")
    }
}

/// Opens the client exclusively, event-driven, its buffer one device period (aligned as
/// the driver asks).
fn init(dev: &IMMDevice, wave: &WAVEFORMATEXTENSIBLE, name: &str) -> Result<IAudioClient> {
    let pf = (wave as *const WAVEFORMATEXTENSIBLE).cast::<WAVEFORMATEX>();
    let c = client(dev)?;
    let (mut def, mut min) = (0i64, 0i64);
    // SAFETY: COM calls on a live client, the format valid
    unsafe {
        c.GetDevicePeriod(Some(&mut def), Some(&mut min))
            .context("GetDevicePeriod")?;
        let period = def.max(min);
        match c.Initialize(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            period,
            period,
            pf,
            None,
        ) {
            Ok(()) => Ok(c),
            Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                // the period the driver can do: its buffer in 100-ns units, on a new client
                let frames = c.GetBufferSize().context("GetBufferSize")?;
                let rate = wave.Format.nSamplesPerSec;
                let period = (10_000_000.0 * f64::from(frames) / f64::from(rate)).round() as i64;
                // the first client holds the device: let go before the next one
                drop(c);
                let c = client(dev)?;
                c.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    period,
                    period,
                    pf,
                    None,
                )
                .map_err(|e| hr_error(e, name))?;
                Ok(c)
            }
            Err(e) => Err(hr_error(e, name)),
        }
    }
}

/// The render thread: opens the device, tells `ready`, then fills its buffer on each
/// event until `stop`.
fn render(
    path: String,
    format: Format,
    rate: u32,
    sh: Arc<Shared>,
    ready: mpsc::Sender<Result<Opened>>,
) {
    com();
    let event = match (|| -> Result<_> {
        let dev = device(&path)?;
        let name = prop(&dev, &PKEY_Device_FriendlyName).unwrap_or_else(|| path.clone());
        let wave = {
            let probe = client(&dev)?;
            supported(&probe, format, rate)
                .with_context(|| format!("{name}: не принимает {} на {rate} Гц", format.name()))?
        };
        let c = init(&dev, &wave, &name)?;
        // SAFETY: COM calls on the client just initialized; the event is ours
        unsafe {
            let event = CreateEventW(None, false, false, None).context("CreateEvent")?;
            c.SetEventHandle(event).context("SetEventHandle")?;
            let frames = c.GetBufferSize().context("GetBufferSize")?;
            let rc: IAudioRenderClient = c.GetService().context("IAudioRenderClient")?;
            // silence first, so the device has something on its start
            rc.GetBuffer(frames).context("GetBuffer")?;
            rc.ReleaseBuffer(frames, 2 /* AUDCLNT_BUFFERFLAGS_SILENT */)
                .context("ReleaseBuffer")?;
            let latency = c.GetStreamLatency().unwrap_or(0);
            c.Start().map_err(|e| hr_error(e, &name))?;
            let (valid, bits) = (wave.Samples.wValidBitsPerSample, wave.Format.wBitsPerSample);
            Ok((
                event,
                c,
                rc,
                Opened {
                    buffer_frames: frames,
                    after: u64::from(frames)
                        + (latency.max(0) as u64 * u64::from(rate) / 10_000_000),
                    what: format!("{name}: {bits} бит ({valid} значащих) {rate} Гц, монопольно"),
                },
            ))
        }
    })() {
        Ok((event, c, rc, opened)) => {
            let frames = opened.buffer_frames;
            let _ = ready.send(Ok(opened));
            (event, c, rc, frames)
        }
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let (event, c, rc, frames): (HANDLE, IAudioClient, IAudioRenderClient, u32) = event;
    let mut task = 0u32;
    // SAFETY: the calling thread's own MMCSS registration
    let mm = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) }.ok();
    let bpf = format.bytes() * 2;
    let want = frames as usize * bpf;
    while !sh.stop.load(Ordering::Acquire) {
        // SAFETY: our event
        if unsafe { WaitForSingleObject(event, 500) } != WAIT_OBJECT_0 {
            // an endpoint that is gone sends no events: it is asked
            // SAFETY: a COM call on our client
            if unsafe { c.GetCurrentPadding() }.is_err() {
                break;
            }
            continue;
        }
        // SAFETY: a buffer of `frames` frames, ours until released
        let Ok(p) = (unsafe { rc.GetBuffer(frames) }) else {
            // the device is gone (unplugged, invalidated)
            break;
        };
        // SAFETY: as above, `want` bytes
        let out = unsafe { std::slice::from_raw_parts_mut(p, want) };
        let mut at = 0;
        sh.ring.read(want, |b| {
            out[at..at + b.len()].copy_from_slice(b);
            at += b.len();
        });
        out[at..].fill(0);
        // SAFETY: the buffer taken above
        if unsafe { rc.ReleaseBuffer(frames, 0) }.is_err() {
            break;
        }
    }
    sh.ring.die();
    // SAFETY: our client, event and MMCSS registration, each let go once
    unsafe {
        let _ = c.Stop();
        let _ = CloseHandle(event);
        if let Some(h) = mm {
            let _ = AvRevertMmThreadCharacteristics(h);
        }
    }
}

impl Pcm {
    /// Opens the device (`path`: its endpoint id) for `format` at `rate` exactly, in
    /// exclusive mode; the ring about `buffer_us` long (the device's own buffer — one of
    /// its periods — after it).
    pub fn open(
        path: &str,
        format: Format,
        channels: u32,
        rate: u32,
        buffer_us: u32,
        _period_us: u32,
    ) -> Result<Self> {
        if channels != 2 {
            bail!("только стерео");
        }
        if format.pcm_bits().is_none() {
            bail!("WASAPI: только PCM (DSD — как DoP)");
        }
        let buffer = u64::from(rate) * u64::from(buffer_us) / 1_000_000;
        let shared = Arc::new(Shared {
            ring: Ring::new(buffer as usize, format.bytes() * 2),
            stop: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        let thread = {
            let (sh, path) = (shared.clone(), path.to_string());
            std::thread::Builder::new()
                .name("wasapi".into())
                .spawn(move || render(path, format, rate, sh, tx))?
        };
        let opened = match rx.recv() {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                let _ = thread.join();
                bail!("WASAPI: поток вывода остановился");
            }
        };
        Ok(Self {
            shared,
            thread: Some(thread),
            buffer,
            period: u64::from(opened.buffer_frames),
            after: opened.after,
            rate,
            what: opened.what,
        })
    }

    fn nap(&self) -> Duration {
        Duration::from_micros((self.period * 500_000 / u64::from(self.rate.max(1))).max(500))
    }

    pub fn write(&mut self, bytes: &[u8], underruns: &mut u32) -> Result<()> {
        let r = self.shared.ring.write(bytes, self.nap());
        *underruns += self.shared.ring.underruns();
        r
    }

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
        format!("WASAPI, {}", self.what)
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
