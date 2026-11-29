//! Tracker modules (MOD, XM, S3M, IT) played by xmrsplayer: the whole file is loaded at
//! once (modules are small), then rendered as interleaved stereo at the output's own
//! sample rate. One pass, no loops: the song ends, so the next track can follow it.

use xmrs::prelude::Module;
use xmrsplayer::prelude::XmrsPlayer;

/// One module and its player. The player borrows the module, so the module is leaked
/// onto the heap for as long as the player lives and given back in `Drop`.
pub struct TrackerStream {
    // `player` borrows `module`: it must be dropped first (see `Drop`)
    player: Option<XmrsPlayer<'static>>,
    module: &'static Module,
    rate: u32,
    ended: bool,
    // timeline row last seen: going back means the song wrapped around
    row: usize,
}

impl TrackerStream {
    /// Loads a module from its bytes; `None` if the format is unknown or the file
    /// broken. `rate`: the output's sample rate.
    pub fn new(bytes: &[u8], rate: u32) -> Option<Self> {
        let module: &'static Module = Box::leak(Box::new(Module::load(bytes).ok()?));
        let mut player = XmrsPlayer::new(module, rate.max(1), 0);
        player.set_max_loop_count(1);
        Some(Self {
            player: Some(player),
            module,
            rate,
            ended: false,
            row: 0,
        })
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst` (whole frames);
    /// returns how many. Fewer than asked means the song has ended.
    ///
    /// xmrsplayer ends a song when a row comes round again, and a seek forgets which
    /// rows were played: after one it would go on past the end, from the start up to
    /// the seek point. So the end is also where the timeline goes back.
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
            let row = player.timeline_index();
            if row < self.row {
                // this frame is already the song's start again
                self.ended = true;
                break;
            }
            self.row = row;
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
        self.ended = false;
        self.row = p.timeline_index();
        p.position_seconds()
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
