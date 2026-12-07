//! The event words of the page's tracker views, shared by tracker modules and AY music:
//! a row start `ROW | pattern << 10 | row`, then (on a row and on every tick)
//! `CHANNELS | count` followed by the channels' levels, four bytes to a word (low byte
//! first): the peak of the channel's sound since the last tick on a dB scale, 0..=127
//! for -48..0 dBFS, `STRUCK` added on the tick a channel (re)starts its sample.

pub const ROW: u32 = 1 << 28;
pub const CHANNELS: u32 = 2 << 28;
pub const STRUCK: u8 = 0x80;
