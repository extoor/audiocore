//! Tracker modules (MOD, XM, S3M, IT) played by xmrsplayer: the whole file is loaded at
//! once (modules are small), then rendered as interleaved stereo at the output's own
//! sample rate. One pass, no loops: the song ends, so the next track can follow it.

use crate::pattern::Patterns;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use xmrs::prelude::Module;
use xmrsplayer::prelude::{
    ChannelSnapshot, ChannelsContext, ChannelsObserver, PlayerObserver, RowContext, TickContext,
    XmrsPlayer,
};

/// Events for the page's tracker views, as words: a row start
/// `ROW | pattern << 10 | row`, then (on a row and on every tick) `CHANNELS | count`
/// followed by the channels' levels, four bytes to a word (low byte first): the peak of
/// the channel's sound since the last tick on a dB scale, 0..=127 for -48..0 dBFS,
/// `STRUCK` added on the tick a channel (re)starts its sample.
pub const ROW: u32 = 1 << 28;
pub const CHANNELS: u32 = 2 << 28;
pub const STRUCK: u8 = 0x80;

/// The lowest level the views show, dB.
const FLOOR_DB: f32 = -48.0;

/// The loudest sample of each channel since the last tick (what the channel really
/// sounds like: its volume column alone stays at the top while a sample fades out).
struct Peaks(Arc<Mutex<Vec<i32>>>);

impl ChannelsObserver for Peaks {
    fn on_channels(&mut self, ctx: &ChannelsContext<'_>) {
        let mut p = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if p.len() < ctx.channels.len() {
            p.resize(ctx.channels.len(), 0);
        }
        for (peak, &(l, r)) in p.iter_mut().zip(ctx.channels) {
            *peak = (*peak).max(i32::from(l).abs()).max(i32::from(r).abs());
        }
    }
}

/// A peak as a byte: 0..=127 for FLOOR_DB..0 dBFS.
fn level(peak: i32) -> u8 {
    if peak <= 0 {
        return 0;
    }
    #[allow(clippy::cast_precision_loss)] // i16 range
    let db = 20.0 * (peak as f32 / 32768.0).log10();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to 0..=127
    let v = ((db - FLOOR_DB) / -FLOOR_DB * 127.0)
        .round()
        .clamp(0.0, 127.0) as u8;
    v
}

/// Writes the player's rows and ticks into a shared list of event words.
struct Recorder {
    events: Arc<Mutex<Vec<u32>>>,
    peaks: Arc<Mutex<Vec<i32>>>,
    // rows started so far (the stream checks the timeline on each)
    rows: Arc<AtomicUsize>,
}

impl Recorder {
    fn push(&self, row: Option<(usize, usize)>, channels: &[ChannelSnapshot]) {
        // the channels' peaks since the last tick, taken (the next tick starts anew)
        let peaks: Vec<i32> = {
            let mut p = self.peaks.lock().unwrap_or_else(|e| e.into_inner());
            let out = p.clone();
            p.iter_mut().for_each(|x| *x = 0);
            out
        };
        let mut ev = self.events.lock().unwrap_or_else(|e| e.into_inner());
        // a page that stopped reading must not make this grow without end
        if ev.len() > 1 << 16 {
            ev.clear();
        }
        if let Some((pattern, row)) = row {
            #[allow(clippy::cast_possible_truncation)] // masked to their fields
            ev.push(ROW | ((pattern as u32 & 0x3_FFFF) << 10) | (row as u32 & 0x3FF));
        }
        ev.push(CHANNELS | u32::try_from(channels.len()).unwrap_or(0));
        for (i, four) in channels.chunks(4).enumerate() {
            let mut w = 0u32;
            for (k, c) in four.iter().enumerate() {
                let peak = peaks.get(i * 4 + k).copied().unwrap_or(0);
                let v = level(peak) | if c.struck { STRUCK } else { 0 };
                w |= u32::from(v) << (8 * k);
            }
            ev.push(w);
        }
    }
}

impl PlayerObserver for Recorder {
    fn on_row(&mut self, ctx: &RowContext<'_>) {
        self.rows.fetch_add(1, Ordering::Relaxed);
        self.push(Some((ctx.pattern, ctx.row)), ctx.channels);
    }
    fn on_tick(&mut self, ctx: &TickContext<'_>) {
        self.push(None, ctx.channels);
    }
    fn subscribes_to_ticks(&self) -> bool {
        true
    }
}

/// One module and its player. The player borrows the module, so the module is leaked
/// onto the heap for as long as the player lives and given back in `Drop`.
pub struct TrackerStream {
    // `player` borrows `module`: it must be dropped first (see `Drop`)
    player: Option<XmrsPlayer<'static>>,
    module: &'static Module,
    rate: u32,
    ended: bool,
    // the timeline entry of the last row started (None: none since the start or a
    // seek); a row starting at no later entry means the song came round again
    row: Option<usize>,
    rows: Arc<AtomicUsize>,
    seen: usize,
    // frames played since the start or the last seek, and how many may be at most
    frames: u64,
    limit: u64,
    // the rows and ticks played (see `ROW`), until taken
    events: Arc<Mutex<Vec<u32>>>,
    // the patterns as the tracker shows them (MOD, XM), in the page's byte form
    patterns: Option<Vec<u8>>,
}

impl TrackerStream {
    /// Loads a module from its bytes; `None` if the format is unknown or the file
    /// broken. `rate`: the output's sample rate.
    pub fn new(bytes: &[u8], rate: u32) -> Option<Self> {
        let module: &'static Module = Box::leak(Box::new(Module::load(bytes).ok()?));
        let mut player = XmrsPlayer::new(module, rate.max(1), 0);
        // no loop count: xmrsplayer counts a row played twice as the song's second pass,
        // and its timeline repeats a row for a pattern delay (EEx), which would end the
        // song there; the end is found in `read` instead
        player.set_max_loop_count(0);
        let events = Arc::new(Mutex::new(Vec::new()));
        let peaks = Arc::new(Mutex::new(Vec::new()));
        player.add_audio_channels_observer(Box::new(Peaks(Arc::clone(&peaks))));
        let rows = Arc::new(AtomicUsize::new(0));
        player.add_observer(Box::new(Recorder {
            events: Arc::clone(&events),
            peaks,
            rows: Arc::clone(&rows),
        }));
        let patterns = Patterns::parse(bytes, module.get_num_channels()).map(|p| p.to_bytes());
        let limit = Self::limit(player.duration_seconds(), rate);
        Some(Self {
            player: Some(player),
            module,
            rate,
            ended: false,
            row: None,
            rows,
            seen: 0,
            frames: 0,
            limit,
            events,
            patterns,
        })
    }

    /// The most frames `seconds` of the song may take: the length is row-granular (and
    /// a timeline xmrs cut short is shorter than what plays), so with some room.
    fn limit(seconds: f64, rate: u32) -> u64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        // positive, hours at most
        let frames = ((seconds.max(0.0) * 1.1 + 2.0) * f64::from(rate)) as u64;
        frames
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst` (whole frames);
    /// returns how many. Fewer than asked means the song has ended.
    ///
    /// The song ends where a row starts at no later timeline entry than the last one (it
    /// came round to its start or its loop point, which may be that very row), where
    /// xmrsplayer has nothing more to play, or, at the latest, a little after its
    /// length. (A pattern delay repeats a row as entries of their own, so it goes on.)
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let Some(player) = self.player.as_mut() else {
            return 0;
        };
        if self.ended {
            return 0;
        }
        let mut n = 0;
        while n + 2 <= dst.len() {
            let (Some(l), Some(r)) = (player.next(), player.next()) else {
                self.ended = true;
                break;
            };
            let started = self.rows.load(Ordering::Relaxed);
            if started != self.seen {
                self.seen = started;
                let at = player.timeline_index();
                if self.row.is_some_and(|last| at <= last) {
                    // this frame is already the song coming round again
                    self.ended = true;
                    break;
                }
                self.row = Some(at);
            }
            if self.frames >= self.limit {
                self.ended = true;
                break;
            }
            self.frames += 1;
            dst[n] = f32::from(l) / 32768.0;
            dst[n + 1] = f32::from(r) / 32768.0;
            n += 2;
        }
        n
    }

    /// Length of the song in seconds (row-granular, as xmrsplayer estimates it).
    pub fn duration(&self) -> f64 {
        self.player.as_ref().map_or(0.0, |p| p.duration_seconds())
    }

    /// Jumps to `seconds` (snapped down to a row start); returns where it landed.
    pub fn seek(&mut self, seconds: f64) -> f64 {
        let Some(p) = self.player.as_mut() else {
            return 0.0;
        };
        p.seek_seconds(seconds);
        // what was played before the seek is of no use to the page any more
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.ended = false;
        // the landing row starts at its own entry again: not a repeat
        self.row = None;
        let at = p.position_seconds();
        self.frames = 0;
        self.limit = Self::limit(p.duration_seconds() - at, self.rate);
        at
    }

    /// Moves the events since the last call to the end of `out` (see `ROW`).
    pub fn take_events(&mut self, out: &mut Vec<u32>) {
        out.append(&mut self.events.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// The patterns in the page's byte form ([`Patterns::to_bytes`]); `None` for a
    /// format without a pattern view.
    pub fn patterns(&self) -> Option<&[u8]> {
        self.patterns.as_deref()
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn ended(&self) -> bool {
        self.ended
    }
}

impl Drop for TrackerStream {
    fn drop(&mut self) {
        // the borrower first, then what it borrowed
        self.player = None;
        let module = self.module as *const Module as *mut Module;
        // SAFETY: `module` is the `Box::leak` of `new`, given back only here, and its
        // only borrower (the player) is gone; nothing else holds a reference to it.
        #[allow(unsafe_code)]
        drop(unsafe { Box::from_raw(module) });
    }
}

#[cfg(test)]
mod tests {
    use super::level;

    #[test]
    fn levels_on_a_db_scale() {
        assert_eq!(level(0), 0);
        assert_eq!(level(32767), 127);
        // -24 dBFS: half way
        assert!(level(2063).abs_diff(64) <= 1);
        // under the floor
        assert_eq!(level(50), 0);
    }
}
