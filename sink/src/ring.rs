//! The device's buffer of the outputs that take their sound from a thread of the system
//! (CoreAudio's IOProc, WASAPI's event): the audio thread writes into it and waits while
//! it is full — as into ALSA, its blocking writes are the clock; the system's thread takes
//! from it and never waits (no lock: one writer, one reader, the positions atomic). On
//! ALSA it is the stage before the device's own buffer, which some drivers keep small
//! (40 ms at 1411.2 kHz): our writer thread takes from it (`take`) into the device.
//!
//! As ALSA with our parameters: the sound starts once the buffer is full (or drained, at
//! the end); emptied before its end (an underrun) the device plays silence, counted, until
//! it is full again; `cut` throws away what is not played.
#![cfg_attr(target_os = "linux", allow(dead_code))] // ALSA: `take`, not `read`
#![allow(unsafe_code)] // the bytes shared by the two threads

use anyhow::Result;
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A writer waiting on a full buffer that the reader leaves untouched this long: the
/// device is gone (unplugged, taken away).
const STALLED: Duration = Duration::from_secs(3);
/// The same in the first seconds after the device was opened ([`WAKING_FOR`]): one that
/// slept wakes slowly (a Bluetooth speaker in standby took its first half a second at
/// once, then nothing for more than three; a Mac, 20.12.2026).
const WAKING: Duration = Duration::from_secs(10);
const WAKING_FOR: Duration = Duration::from_secs(15);

/// Whether the device is still there: asked while the reader takes nothing.
type Alive = Box<dyn Fn() -> bool + Send + Sync>;
/// How often.
const ASKED: Duration = Duration::from_millis(200);

pub struct Ring {
    buf: Box<[UnsafeCell<u8>]>,
    /// Bytes of a frame: positions move by whole frames.
    frame: usize,
    /// Bytes written and read since the start (the writer's and the reader's own).
    written: AtomicU64,
    read: AtomicU64,
    /// Where `cut` asks the reader to go on from (the writer's position then).
    skip: AtomicU64,
    playing: AtomicBool,
    draining: AtomicBool,
    underruns: AtomicU32,
    /// The reader is no more (`die`), and what tells it of a reader that cannot say so
    /// itself (`watched`).
    dead: AtomicBool,
    alive: Option<Alive>,
    /// When it was made: the device opened ([`WAKING`]).
    born: Instant,
}

// SAFETY: the writer only touches bytes between `written` and `read + len` (not the
// reader's), the reader only those between `read` and `written`; the positions are
// published with Release after the bytes and taken with Acquire before them
unsafe impl Sync for Ring {}

impl Ring {
    /// A buffer of `frames` frames of `frame` bytes.
    pub fn new(frames: usize, frame: usize) -> Self {
        let frame = frame.max(1);
        Self {
            buf: (0..frames.max(1) * frame)
                .map(|_| UnsafeCell::new(0))
                .collect(),
            frame,
            written: AtomicU64::new(0),
            read: AtomicU64::new(0),
            skip: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            underruns: AtomicU32::new(0),
            dead: AtomicBool::new(false),
            alive: None,
            born: Instant::now(),
        }
    }

    /// `alive` is asked while the reader takes nothing: a writer waiting for a device that
    /// is no more goes on at once.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn watched(mut self, alive: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.alive = Some(Box::new(alive));
        self
    }

    /// The reader stops for good: nobody is to wait for it.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn die(&self) {
        self.dead.store(true, Ordering::Release);
    }

    /// The reader is gone, `asked` last at that time.
    fn gone(&self, asked: &mut Instant) -> bool {
        if self.dead.load(Ordering::Acquire) {
            return true;
        }
        match &self.alive {
            Some(alive) if asked.elapsed() >= ASKED => {
                *asked = Instant::now();
                !alive()
            }
            _ => false,
        }
    }

    fn len(&self) -> u64 {
        self.buf.len() as u64
    }

    /// How long the reader may leave the buffer untouched before the device counts as gone:
    /// longer in its first seconds (waking up).
    fn patience(&self) -> Duration {
        Self::patience_at(self.born.elapsed())
    }

    fn patience_at(age: Duration) -> Duration {
        if age < WAKING_FOR { WAKING } else { STALLED }
    }

    fn stalled(&self, waited: Duration) -> anyhow::Error {
        anyhow::anyhow!(
            "устройство не брало звук {} с: отключено, занято другой программой или сменило режим (Bluetooth: кто-то открыл его микрофон)",
            waited.as_secs()
        )
    }

    /// Frames written and not taken yet.
    pub fn frames(&self) -> u64 {
        let w = self.written.load(Ordering::Acquire);
        let r = self
            .read
            .load(Ordering::Acquire)
            .max(self.skip.load(Ordering::Acquire));
        w.saturating_sub(r) / self.frame as u64
    }

    /// Underruns since the last call.
    pub fn underruns(&self) -> u32 {
        self.underruns.swap(0, Ordering::Relaxed)
    }

    /// Writes whole frames of `bytes`, waiting while the buffer is full (`nap`: how long
    /// a wait sleeps — about half the device's period).
    pub fn write(&self, bytes: &[u8], nap: Duration) -> Result<()> {
        let mut bytes = &bytes[..bytes.len() / self.frame * self.frame];
        let mut stalled = None::<(u64, Instant)>;
        let mut asked = Instant::now();
        while !bytes.is_empty() {
            let w = self.written.load(Ordering::Relaxed);
            let r = self.read.load(Ordering::Acquire);
            // a cut not taken by the reader yet: its bytes are free already
            let r = r.max(self.skip.load(Ordering::Relaxed));
            let free = (self.len() - (w - r)) as usize / self.frame * self.frame;
            if free == 0 {
                // full (started when it filled up): we wait for the reader
                match stalled {
                    Some((at, since)) if at == r => {
                        let wait = self.patience();
                        if since.elapsed() > wait {
                            return Err(self.stalled(wait));
                        }
                    }
                    _ => {
                        asked = Instant::now();
                        stalled = Some((r, asked));
                    }
                }
                if self.gone(&mut asked) {
                    anyhow::bail!("устройство отключено");
                }
                std::thread::sleep(nap);
                continue;
            }
            let n = free.min(bytes.len());
            let at = (w % self.len()) as usize;
            let first = n.min(self.buf.len() - at);
            // SAFETY: bytes the reader doesn't read (see `Sync`)
            unsafe {
                let base = UnsafeCell::raw_get(self.buf.as_ptr());
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(at), first);
                std::ptr::copy_nonoverlapping(bytes[first..].as_ptr(), base, n - first);
            }
            self.written.store(w + n as u64, Ordering::Release);
            // full now: it starts (as ALSA's start threshold)
            if n == free {
                self.playing.store(true, Ordering::Release);
            }
            bytes = &bytes[n..];
        }
        Ok(())
    }

    /// The reader's side: up to `max` bytes (whole frames) handed to `take` (in one or
    /// two pieces); returns the bytes taken. Before the start, or empty, nothing: the
    /// caller plays silence for the rest.
    pub fn read(&self, max: usize, mut take: impl FnMut(&[u8])) -> usize {
        let mut r = self.read.load(Ordering::Relaxed);
        let skip = self.skip.load(Ordering::Acquire);
        if skip > r {
            r = skip;
            self.read.store(r, Ordering::Release);
        }
        if !self.playing.load(Ordering::Acquire) && !self.draining.load(Ordering::Acquire) {
            return 0;
        }
        let w = self.written.load(Ordering::Acquire);
        let n = ((w - r) as usize).min(max) / self.frame * self.frame;
        if n < max / self.frame * self.frame {
            if !self.draining.load(Ordering::Acquire) {
                // emptied while playing: silence until it is full again
                self.underruns.fetch_add(1, Ordering::Relaxed);
            }
            self.playing.store(false, Ordering::Release);
        }
        if n == 0 {
            return 0;
        }
        let at = (r % self.len()) as usize;
        let first = n.min(self.buf.len() - at);
        // SAFETY: bytes the writer has published and doesn't touch (see `Sync`)
        unsafe {
            let base = UnsafeCell::raw_get(self.buf.as_ptr()).cast_const();
            take(std::slice::from_raw_parts(base.add(at), first));
            if n > first {
                take(std::slice::from_raw_parts(base, n - first));
            }
        }
        self.read.store(r + n as u64, Ordering::Release);
        n
    }

    /// The reader's side for a device with its own buffer (ALSA): as `read`, but running
    /// empty is no underrun here — the device still plays what it holds, and it says when
    /// it runs empty itself; what comes next goes on at once.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn take(&self, max: usize, mut take: impl FnMut(&[u8])) -> usize {
        let mut r = self.read.load(Ordering::Relaxed);
        let skip = self.skip.load(Ordering::Acquire);
        if skip > r {
            r = skip;
            self.read.store(r, Ordering::Release);
        }
        if !self.playing.load(Ordering::Acquire) && !self.draining.load(Ordering::Acquire) {
            return 0;
        }
        let w = self.written.load(Ordering::Acquire);
        let n = ((w - r) as usize).min(max) / self.frame * self.frame;
        if n == 0 {
            return 0;
        }
        let at = (r % self.len()) as usize;
        let first = n.min(self.buf.len() - at);
        // SAFETY: bytes the writer has published and doesn't touch (see `Sync`)
        unsafe {
            let base = UnsafeCell::raw_get(self.buf.as_ptr()).cast_const();
            take(std::slice::from_raw_parts(base.add(at), first));
            if n > first {
                take(std::slice::from_raw_parts(base, n - first));
            }
        }
        self.read.store(r + n as u64, Ordering::Release);
        n
    }

    /// What is written and not played is thrown away; the next sound starts when the
    /// buffer is full again.
    pub fn cut(&self) {
        self.playing.store(false, Ordering::Release);
        self.skip
            .store(self.written.load(Ordering::Relaxed), Ordering::Release);
    }

    /// Waits until all written is taken (it plays even if the buffer isn't full), then
    /// `then` more (what the device holds after us).
    pub fn drain(&self, then: Duration, nap: Duration) -> Result<()> {
        self.draining.store(true, Ordering::Release);
        let mut last = (u64::MAX, Instant::now());
        let mut asked = Instant::now();
        while self.frames() > 0 {
            let r = self.read.load(Ordering::Acquire);
            if r != last.0 {
                last = (r, Instant::now());
                asked = last.1;
            } else if self.gone(&mut asked) {
                self.draining.store(false, Ordering::Release);
                anyhow::bail!("устройство отключено");
            } else if last.1.elapsed() > self.patience() {
                self.draining.store(false, Ordering::Release);
                return Err(self.stalled(self.patience()));
            }
            std::thread::sleep(nap);
        }
        std::thread::sleep(then);
        self.draining.store(false, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A writer and a reader on two threads: every byte comes out once, in order, the
    /// sound starting only once the buffer was full.
    #[test]
    fn nobody_waits_for_a_device_that_is_gone() {
        let nap = Duration::from_millis(1);
        for told in [false, true] {
            let there = Arc::new(AtomicBool::new(true));
            let t = there.clone();
            let ring = Arc::new(Ring::new(8, 1).watched(move || t.load(Ordering::Relaxed)));
            let writer = ring.clone();
            let w = std::thread::spawn(move || writer.write(&[1; 20], nap));
            std::thread::sleep(Duration::from_millis(20));
            assert!(!w.is_finished());
            let since = Instant::now();
            if told {
                ring.die();
            } else {
                there.store(false, Ordering::Relaxed);
            }
            assert!(w.join().unwrap().is_err());
            assert!(ring.drain(nap, nap).is_err());
            assert!(since.elapsed() < Duration::from_secs(1));
        }
    }

    #[test]
    fn a_waking_device_gets_longer() {
        assert_eq!(Ring::patience_at(Duration::ZERO), WAKING);
        assert_eq!(Ring::patience_at(Duration::from_secs(14)), WAKING);
        assert_eq!(Ring::patience_at(WAKING_FOR), STALLED);
        assert_eq!(Ring::new(4, 1).patience(), WAKING);
    }

    #[test]
    fn bytes_go_through_in_order() {
        let ring = Arc::new(Ring::new(1000, 4));
        let total = 4 * 50_000usize;
        let data: Vec<u8> = (0..total).map(|i| (i * 7 % 251) as u8).collect();
        let reader = {
            let ring = ring.clone();
            std::thread::spawn(move || {
                let mut got = Vec::with_capacity(total);
                let mut first = None;
                while got.len() < total {
                    let n = ring.read(4 * 137, |b| got.extend_from_slice(b));
                    if n > 0 && first.is_none() {
                        first = Some(ring.frames() + n as u64 / 4);
                    }
                    if n == 0 {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                }
                (got, first)
            })
        };
        for piece in data.chunks(4 * 333) {
            ring.write(piece, Duration::from_micros(300)).unwrap();
        }
        ring.drain(Duration::ZERO, Duration::from_micros(300))
            .unwrap();
        let (got, first) = reader.join().unwrap();
        assert_eq!(got, data);
        // the first read came from a full buffer
        assert!(first.unwrap() >= 1000 - 137, "{first:?}");
    }

    /// A cut throws away what is not read; what is written after it comes out.
    #[test]
    fn cut_skips_the_rest() {
        let ring = Ring::new(4, 1);
        ring.write(&[1, 2, 3, 4], Duration::ZERO).unwrap();
        let mut got = Vec::new();
        ring.read(2, |b| got.extend_from_slice(b));
        assert_eq!(got, [1, 2]);
        ring.cut();
        assert_eq!(ring.frames(), 0);
        ring.write(&[5, 6, 7, 8], Duration::ZERO).unwrap();
        got.clear();
        ring.read(8, |b| got.extend_from_slice(b));
        assert_eq!(got, [5, 6, 7, 8]);
    }

    /// `take`: nothing before the start; running empty is no underrun, and what comes
    /// next is taken at once.
    #[test]
    fn take_goes_on_after_running_empty() {
        let ring = Ring::new(4, 1);
        ring.write(&[1, 2], Duration::ZERO).unwrap();
        assert_eq!(ring.take(8, |_| {}), 0, "not full yet");
        ring.write(&[3, 4], Duration::ZERO).unwrap();
        let mut got = Vec::new();
        assert_eq!(ring.take(8, |b| got.extend_from_slice(b)), 4);
        assert_eq!(ring.take(8, |_| {}), 0);
        assert_eq!(ring.underruns(), 0);
        ring.write(&[5], Duration::ZERO).unwrap();
        assert_eq!(ring.take(8, |b| got.extend_from_slice(b)), 1);
        assert_eq!(got, [1, 2, 3, 4, 5]);
    }

    /// Emptied while playing: an underrun, and silence until full again.
    #[test]
    fn underrun_waits_for_a_full_buffer() {
        let ring = Ring::new(4, 1);
        ring.write(&[1, 2, 3, 4], Duration::ZERO).unwrap();
        assert_eq!(ring.read(8, |_| {}), 4);
        assert_eq!(ring.underruns(), 1);
        ring.write(&[5, 6], Duration::ZERO).unwrap();
        assert_eq!(ring.read(8, |_| {}), 0, "not full yet");
    }
}
