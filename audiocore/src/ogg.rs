//! Ogg Vorbis (`.ogg`, `.oga`) and Opus (`.opus`; RFC 7845), decoded as the bytes download
//! (the player's FLAC way). The Ogg pages are read here (capture pattern, CRC, lacing, the
//! packets they carry); the Vorbis packets are decoded by lewton, the Opus ones by
//! opus-pure (always at 48 kHz). Output at the stream's own rate, stereo: mono doubled,
//! more channels give the front left and right (Vorbis' channel order, Opus' too).
//!
//! Positions come from the pages' granule positions (the sample after the last packet
//! that ends on the page), as the Vorbis specification has them: the first page's
//! granule cuts off what the encoder put before the start, the last page's (end of
//! stream) what it padded the end with; so a track is gapless. Opus' pre-skip (the
//! decoder's lead-in) is cut off the same way.
//!
//! A chained file (streams one after another, RFC 3533) plays through: after a stream's
//! last page the next stream's first page starts a new link, its positions counted on
//! from where the last one ended (gapless too); a link at another rate ends the track.
//! A seek into a later link is made from the file's start (the player knows a chained
//! file by its last page).
//!
//! Seeking: the page sends the head (the pages up to the first audio page) and then the
//! bytes from somewhere before the time; the stream finds the next page (its CRC checked),
//! decodes from the first packet that starts on it, learns where it is at the first
//! granule position, and drops the samples up to the target. Where it landed:
//! `first_sample` (the target, or later if the bytes started after it). An Opus decoder
//! starts from a state of its own and converges to that of reading straight through
//! (RFC 7845 4.6), so the page sends the bytes from 4 s before the time (a page may last
//! 2 s): then the samples are the same, or within 60 dB (SILK).

#[cfg(feature = "ogg")]
use lewton::audio::{PreviousWindowRight, read_audio_packet_generic};
#[cfg(feature = "ogg")]
use lewton::header::{IdentHeader, SetupHeader, read_header_ident, read_header_setup};

/// The stream's format, from the identification header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    pub rate: u32,
    pub channels: u32,
    /// The encoder's nominal bitrate, bit/s (0: not given).
    pub nominal: u32,
}

/// The CRC of Ogg pages: polynomial 0x04C11DB7, not reflected, from 0.
const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            r = if r & 0x8000_0000 != 0 {
                (r << 1) ^ 0x04C1_1DB7
            } else {
                r << 1
            };
            k += 1;
        }
        t[i] = r;
        i += 1;
    }
    t
}
const CRC: [u32; 256] = crc_table();

/// One page, as found in the bytes.
struct Page {
    /// Its length, head and body.
    len: usize,
    flags: u8,
    granule: i64,
    serial: u32,
    /// The lacing values (segment lengths) and where the body starts (from the page's start).
    lacing: std::ops::Range<usize>,
    body: usize,
}

const CONTINUED: u8 = 1;
const FIRST: u8 = 2;
const LAST: u8 = 4;

enum Found {
    Page(Page),
    /// Not enough bytes for it yet.
    More,
    /// No page at this byte.
    Bad,
}

/// The page at the start of `b`, its CRC checked.
fn page(b: &[u8]) -> Found {
    if b.len() < 27 {
        return if b"OggS".starts_with(&b[..b.len().min(4)]) {
            Found::More
        } else {
            Found::Bad
        };
    }
    if &b[..4] != b"OggS" || b[4] != 0 {
        return Found::Bad;
    }
    let n = usize::from(b[26]);
    if b.len() < 27 + n {
        return Found::More;
    }
    let body: usize = b[27..27 + n].iter().map(|&v| usize::from(v)).sum();
    let len = 27 + n + body;
    if b.len() < len {
        return Found::More;
    }
    let mut c = 0u32;
    for (i, &v) in b[..len].iter().enumerate() {
        let v = if (22..26).contains(&i) { 0 } else { v };
        c = (c << 8) ^ CRC[((c >> 24) as u8 ^ v) as usize];
    }
    if c != u32::from_le_bytes([b[22], b[23], b[24], b[25]]) {
        return Found::Bad;
    }
    Found::Page(Page {
        len,
        flags: b[5],
        granule: i64::from_le_bytes(b[6..14].try_into().unwrap_or([0xFF; 8])),
        serial: u32::from_le_bytes([b[14], b[15], b[16], b[17]]),
        lacing: 27..27 + n,
        body: 27 + n,
    })
}

/// The decoder once its headers are read.
#[cfg(feature = "ogg")]
struct Vorbis {
    ident: IdentHeader,
    setup: Box<SetupHeader>,
    pwr: PreviousWindowRight,
    /// Each mode's block flag (long blocks), from the setup header.
    modes: Vec<bool>,
}

/// The modes' block flags of a setup header, read from its end backwards (they are its
/// last fields: block flag, window type, transform type, mapping, then the framing bit),
/// as lewton keeps them to itself; the count is the one the 6 bits before them confirm.
#[cfg(feature = "ogg")]
fn modes(p: &[u8]) -> Option<Vec<bool>> {
    let bit = |i: usize| p[i / 8] >> (i % 8) & 1;
    let mut at = p.len() * 8;
    // the framing bit: the last one set
    loop {
        if at <= 97 {
            return None;
        }
        at -= 1;
        if bit(at) == 1 {
            break;
        }
    }
    // a field of `w` bits that ends at `at`, read backwards (its highest bit first)
    let back = |at: &mut usize, w: usize| -> u32 {
        let mut v = 0;
        for _ in 0..w {
            *at -= 1;
            v = v << 1 | u32::from(bit(*at));
        }
        v
    };
    let (mut flags, mut count) = (Vec::new(), 0);
    while at >= 97 {
        let mut a = at;
        if back(&mut a, 8) > 63 || back(&mut a, 16) != 0 || back(&mut a, 16) != 0 {
            break;
        }
        flags.push(back(&mut a, 1) == 1);
        at = a;
        if flags.len() > 64 {
            break;
        }
        let mut c = at;
        if back(&mut c, 6) as usize + 1 == flags.len() {
            count = flags.len();
        }
    }
    (count > 0).then(|| flags[..count].iter().rev().copied().collect())
}

/// How far lewton's output of a packet runs past the packet's centre (where its granule
/// position is): a long block followed by a short one is given up to its short window's
/// start, `(long - short) / 4` frames on.
#[cfg(feature = "ogg")]
fn lead(p: &[u8], modes: &[bool], ident: &IdentHeader) -> u64 {
    let bit = |i: usize| p.get(i / 8).map_or(0, |b| b >> (i % 8) & 1);
    let bits = usize::BITS - (modes.len().saturating_sub(1)).leading_zeros();
    let mode = (0..bits as usize).fold(0usize, |m, i| m | usize::from(bit(1 + i)) << i);
    if !modes.get(mode).copied().unwrap_or(false) {
        return 0;
    }
    // a long block: its previous and next window flags follow the mode
    let next = bit(2 + bits as usize);
    if next == 1 {
        0
    } else {
        ((1u64 << ident.blocksize_1) - (1u64 << ident.blocksize_0)) / 4
    }
}

/// An Opus stream's decoder (RFC 7845), once its identification header is read: always
/// at 48 kHz; mono and stereo, or a surround layout of mapping family 1 (Vorbis' order).
#[cfg(feature = "opus")]
struct Opus {
    dec: OpusDec,
    channels: usize,
    /// The encoder's lead-in to drop (48 kHz frames) and the output gain.
    pre_skip: u64,
    gain: f32,
    /// A packet's output, interleaved (up to 120 ms).
    buf: Vec<f32>,
}

#[cfg(feature = "opus")]
enum OpusDec {
    One(Box<opus_pure::OpusDecoder>),
    Many(Box<opus_pure::multistream::OpusMSDecoder>),
}

/// An Opus packet's longest output: 120 ms at 48 kHz.
#[cfg(feature = "opus")]
const OPUS_MAX: usize = 5760;

#[cfg(feature = "opus")]
impl Opus {
    /// From the identification header ("OpusHead", RFC 7845 5.1); `None`: not one, or a
    /// layout not played (family 1 only as the family gives it, no family 255).
    fn new(p: &[u8]) -> Option<Self> {
        if p.len() < 19 || &p[..8] != b"OpusHead" || p[8] >> 4 != 0 {
            return None;
        }
        let channels = usize::from(p[9]);
        let dec = match p[18] {
            0 if (1..=2).contains(&channels) => OpusDec::One(Box::new(
                opus_pure::OpusDecoder::new(48_000, channels).ok()?,
            )),
            1 if (1..=8).contains(&channels) && p.len() >= 21 + channels => {
                let d = opus_pure::multistream::OpusMSDecoder::new(48_000, channels, 1).ok()?;
                let l = d.layout();
                if usize::from(p[19]) != l.nb_streams
                    || usize::from(p[20]) != l.nb_coupled_streams
                    || p[21..21 + channels] != l.mapping[..]
                {
                    return None;
                }
                OpusDec::Many(Box::new(d))
            }
            _ => return None,
        };
        let gain = f32::from(i16::from_le_bytes([p[16], p[17]])) / 256.0;
        Some(Self {
            dec,
            channels,
            pre_skip: u64::from(u16::from_le_bytes([p[10], p[11]])),
            gain: 10f32.powf(gain / 20.0),
            buf: vec![0.0; OPUS_MAX * channels],
        })
    }

    /// One audio packet into `buf`: its frames; `None`: damaged.
    fn decode(&mut self, p: &[u8]) -> Option<usize> {
        match &mut self.dec {
            OpusDec::One(d) => d.decode(p, OPUS_MAX, &mut self.buf),
            OpusDec::Many(d) => d.decode(p, OPUS_MAX, &mut self.buf),
        }
        .ok()
    }
}

/// The codec of the stream played.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    None,
    Vorbis,
    Opus,
}

impl Kind {
    /// The codec whose identification header starts this packet (of those built in).
    fn of(p: &[u8]) -> Self {
        if cfg!(feature = "ogg") && p.starts_with(b"\x01vorbis") {
            Kind::Vorbis
        } else if cfg!(feature = "opus") && p.starts_with(b"OpusHead") {
            Kind::Opus
        } else {
            Kind::None
        }
    }

    /// Its header packets: Vorbis three (identification, comment, setup), Opus two.
    fn headers(self) -> u8 {
        match self {
            Kind::Vorbis => 3,
            Kind::Opus => 2,
            Kind::None => u8::MAX,
        }
    }
}

enum Codec {
    #[cfg(feature = "ogg")]
    Vorbis(Box<Vorbis>),
    #[cfg(feature = "opus")]
    Opus(Box<Opus>),
}

/// The largest packet kept (Vorbis audio packets are a few KB; the comment header, which
/// can carry pictures, is not kept at all).
const MAX_PACKET: usize = 1 << 20;

/// An Ogg Vorbis or Opus file as it downloads: bytes pushed as they come, PCM read out. From the
/// file's start, or (after a seek) its head and then bytes from anywhere.
#[derive(Default)]
pub struct OggPush {
    buf: Vec<u8>,
    /// Where the bytes not read yet start in `buf`, and the file offset of `buf[0]`.
    pos: usize,
    base: usize,
    finished: bool,
    /// The stream's serial number (of the first page that starts a Vorbis or Opus
    /// stream; of a chained file, the link's), its codec.
    serial: Option<u32>,
    kind: Kind,
    /// Header packets read (Vorbis: identification, comment, setup; Opus: the first two).
    headers: u8,
    #[cfg(feature = "ogg")]
    ident: Option<IdentHeader>,
    codec: Option<Codec>,
    /// A chained file: the link read has ended (its last page); where the next one's
    /// frames start (granule positions count from each link's start); the first link's
    /// rate (another link at another rate ends the track).
    link_end: bool,
    offset: i64,
    rate: Option<u32>,
    /// Frames still to drop at a later link's start (its Opus pre-skip: the first link's
    /// is cut where its first granule position places it).
    #[cfg(feature = "opus")]
    drop: u64,
    /// Where the first audio page starts in the file (the head's length).
    audio_start: Option<usize>,
    /// The packet being put together, and whether its start was seen.
    packet: Vec<u8>,
    open: bool,
    /// Audio packets completed on the page being read; how far the last one's output runs
    /// past its granule position (see `lead`).
    completed: u32,
    lead: u64,
    /// The frame to start at (a seek's target), and how many frames still to drop.
    target: u64,
    skip: u64,
    /// Where the stream landed (known at the first granule position).
    landed: Option<u64>,
    /// The frame after the last one decoded, once placed; before that, frames decoded.
    next: u64,
    /// Decoded, interleaved stereo, read up to `taken`.
    pcm: Vec<f32>,
    taken: usize,
    /// Bytes of audio pages read and frames decoded (the average bitrate).
    bytes: u64,
    frames: u64,
    /// No more pages to read (the end of the stream, or of the bytes); all of it read.
    done: bool,
    ended: bool,
}

impl OggPush {
    pub fn new() -> Self {
        Self::default()
    }

    /// After a seek: the head, then bytes from before frame `target`; the frames before
    /// the target are dropped.
    pub fn starting_at(target: u64) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The whole file (or the rest after a seek) is in.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    pub fn info(&self) -> Option<Info> {
        match self.codec.as_ref()? {
            #[cfg(feature = "ogg")]
            Codec::Vorbis(v) => Some(Info {
                rate: v.ident.audio_sample_rate,
                channels: u32::from(v.ident.audio_channels),
                nominal: u32::try_from(v.ident.bitrate_nominal).unwrap_or(0),
            }),
            #[cfg(feature = "opus")]
            Codec::Opus(o) => Some(Info {
                rate: 48_000,
                channels: u32::try_from(o.channels).unwrap_or(0),
                nominal: 0,
            }),
        }
    }

    /// The headers of the stream (of the link) are read.
    fn ready(&self) -> bool {
        self.headers == self.kind.headers()
    }

    /// The frames at the stream's start not played (Opus' pre-skip).
    fn delay(&self) -> i64 {
        match self.codec.as_ref() {
            #[cfg(feature = "opus")]
            Some(Codec::Opus(o)) => i64::try_from(o.pre_skip).unwrap_or(0),
            _ => 0,
        }
    }

    /// Where the first audio page starts in the file; `None` until the head is read.
    pub fn audio_start(&self) -> Option<usize> {
        self.audio_start
    }

    /// The first frame given: where a seek landed (the target, or later if the bytes
    /// started after it); `None` until known.
    pub fn first_sample(&self) -> Option<u64> {
        self.landed.map(|l| l.max(self.target))
    }

    /// The bitrate of what was decoded, kbit/s (the nominal one before that).
    pub fn bitrate(&self) -> u32 {
        let rate = self.info().map_or(0, |i| i.rate);
        if self.frames > 0 && rate > 0 {
            u32::try_from(self.bytes * 8 * u64::from(rate) / self.frames / 1000).unwrap_or(0)
        } else {
            self.info().map_or(0, |i| i.nominal / 1000)
        }
    }

    /// Bytes pushed and not read yet.
    pub fn pending_bytes(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// One complete packet of the stream.
    fn packet(&mut self, p: &[u8]) {
        match self.kind {
            #[cfg(feature = "ogg")]
            Kind::Vorbis => self.vorbis(p),
            #[cfg(feature = "opus")]
            Kind::Opus => self.opus(p),
            _ => self.done = true,
        }
    }

    /// A packet of an Opus stream: the identification header, the comment one (the page
    /// reads the tags itself), then audio.
    #[cfg(feature = "opus")]
    fn opus(&mut self, p: &[u8]) {
        match self.headers {
            0 => match Opus::new(p) {
                Some(o) => {
                    if self.offset > 0 {
                        self.drop = o.pre_skip;
                    }
                    self.codec = Some(Codec::Opus(Box::new(o)));
                    self.headers = 1;
                }
                None => self.done = true,
            },
            1 => self.headers = 2,
            _ => {
                let Some(Codec::Opus(o)) = self.codec.as_mut() else {
                    return;
                };
                self.completed += 1;
                self.lead = 0;
                // a damaged packet is skipped
                let Some(n) = o.decode(p) else {
                    return;
                };
                let c = o.channels;
                let (l, r) = match c {
                    1 => (0, 0),
                    3 | 5.. => (0, 2),
                    _ => (0, 1),
                };
                let cut = n.min(usize::try_from(self.drop).unwrap_or(usize::MAX));
                self.drop -= cut as u64;
                let n = n - cut;
                self.pcm.reserve(2 * n);
                for f in o.buf[cut * c..(cut + n) * c].chunks_exact(c) {
                    self.pcm.push(f[l] * o.gain);
                    self.pcm.push(f[r] * o.gain);
                }
                self.frames += n as u64;
                self.next += n as u64;
            }
        }
    }

    /// A packet of a Vorbis stream.
    #[cfg(feature = "ogg")]
    fn vorbis(&mut self, p: &[u8]) {
        match self.headers {
            0 => match read_header_ident(p) {
                Ok(i) => {
                    self.ident = Some(i);
                    self.headers = 1;
                }
                Err(_) => self.done = true,
            },
            // the comment header: the page reads the tags itself
            1 => self.headers = 2,
            2 => {
                let Some(ident) = self.ident.take() else {
                    self.done = true;
                    return;
                };
                let read = read_header_setup(
                    p,
                    ident.audio_channels,
                    (ident.blocksize_0, ident.blocksize_1),
                );
                match (read, modes(p)) {
                    (Ok(setup), Some(modes)) => {
                        self.codec = Some(Codec::Vorbis(Box::new(Vorbis {
                            ident,
                            setup: Box::new(setup),
                            pwr: PreviousWindowRight::new(),
                            modes,
                        })));
                        self.headers = 3;
                    }
                    _ => self.done = true,
                }
            }
            _ => {
                #[allow(irrefutable_let_patterns)]
                let Some(Codec::Vorbis(v)) = self.codec.as_mut() else {
                    return;
                };
                self.completed += 1;
                self.lead = lead(p, &v.modes, &v.ident);
                // a damaged packet is skipped: the next one starts afresh
                let Ok(out) =
                    read_audio_packet_generic::<Vec<Vec<f32>>>(&v.ident, &v.setup, p, &mut v.pwr)
                else {
                    v.pwr = PreviousWindowRight::new();
                    self.lead = 0;
                    return;
                };
                // the front left and right: Vorbis puts the centre second of 3, 5 and more
                let (l, r) = match out.len() {
                    0 => return,
                    1 => (0, 0),
                    3 | 5.. => (0, 2),
                    _ => (0, 1),
                };
                let n = out[l].len().min(out[r].len());
                self.pcm.reserve(2 * n);
                for (a, b) in out[l][..n].iter().zip(&out[r][..n]) {
                    self.pcm.push(*a);
                    self.pcm.push(*b);
                }
                self.frames += n as u64;
                self.next += n as u64;
            }
        }
    }

    /// Frames decoded and not read yet.
    fn unread(&self) -> u64 {
        ((self.pcm.len() - self.taken) / 2) as u64
    }

    /// A granule position after the packets that end on its page: places what was decoded
    /// (the first time), cuts the end at the stream's last page.
    fn granule(&mut self, granule: i64, last: bool, only: bool) {
        if self.landed.is_none() {
            // where the first frame decoded is (the output runs `lead` past the granule
            // position): before 0 is the encoder's lead-in, cut off
            let end = granule.saturating_add(i64::try_from(self.lead).unwrap_or(0));
            let mut start = end - i64::try_from(self.next).unwrap_or(i64::MAX);
            // all of a stream on one page, its last: that granule position says where it
            // ends, not where it starts (its padding is cut there); it starts at the start
            // (RFC 7845 4.4), but for Opus' pre-skip
            if only {
                start = -self.delay();
            }
            let end = start + i64::try_from(self.next).unwrap_or(i64::MAX);
            if start < 0 {
                let cut = start.unsigned_abs().min(self.unread());
                self.taken += 2 * cut as usize;
            }
            let landed = u64::try_from(start).unwrap_or(0);
            self.landed = Some(landed);
            self.skip = self.target.saturating_sub(landed);
            self.next = u64::try_from(end).unwrap_or(0);
        }
        if last {
            // nothing after the last granule position: the encoder's padding
            let g = u64::try_from(granule).unwrap_or(0);
            let over = self.next.saturating_sub(g).min(self.unread());
            self.pcm.truncate(self.pcm.len() - 2 * over as usize);
            self.next -= over;
            // a chained file may go on with another link
            self.link_end = true;
        }
    }

    /// Reads the next page, if its bytes are in; false: none.
    fn page(&mut self) -> bool {
        let rest = &self.buf[self.pos..];
        let p = match page(rest) {
            Found::Page(p) => p,
            Found::More => {
                if self.finished {
                    self.done = true;
                }
                return false;
            }
            Found::Bad => {
                // not a page (bytes after a seek, damage): on to the next capture pattern,
                // the packet being put together lost
                let skip = rest[1..]
                    .windows(4)
                    .position(|w| w == b"OggS")
                    .map_or(rest.len().saturating_sub(3).max(1), |i| i + 1);
                self.pos += skip;
                self.packet.clear();
                self.open = false;
                return true;
            }
        };
        let page_bytes = self.buf[self.pos..self.pos + p.len].to_vec();
        self.pos += p.len;
        // the stream: the first one whose first page starts a Vorbis or Opus stream; in a
        // chained file, the next link's once the last one ended
        let kind = if p.flags & FIRST != 0 {
            Kind::of(&page_bytes[p.body..])
        } else {
            Kind::None
        };
        if self.serial.is_none() || (self.link_end && Some(p.serial) != self.serial) {
            if kind == Kind::None {
                return true;
            }
            if self.serial.is_some() {
                self.offset = i64::try_from(self.next).unwrap_or(i64::MAX);
                self.headers = 0;
                self.codec = None;
                self.link_end = false;
                self.packet.clear();
                self.open = false;
            }
            self.serial = Some(p.serial);
            self.kind = kind;
        }
        if Some(p.serial) != self.serial {
            return true;
        }
        if p.flags & CONTINUED == 0 && self.open {
            // the end of the packet before was lost
            self.packet.clear();
            self.open = false;
        }
        // a continued packet whose start was not seen: its rest is skipped
        let mut skipping = p.flags & CONTINUED != 0 && !self.open;
        self.completed = 0;
        let mut at = p.body;
        for &lace in &page_bytes[p.lacing.clone()] {
            let seg = &page_bytes[at..at + usize::from(lace)];
            at += usize::from(lace);
            if skipping {
                if lace < 255 {
                    skipping = false;
                }
                continue;
            }
            self.open = true;
            // the comment header is not kept (it can carry pictures)
            if self.headers != 1 && self.packet.len() + seg.len() <= MAX_PACKET {
                self.packet.extend_from_slice(seg);
            }
            if lace < 255 {
                let packet = std::mem::take(&mut self.packet);
                self.open = false;
                self.packet(&packet);
                self.packet = packet;
                self.packet.clear();
                if self.done {
                    return false;
                }
            }
        }
        if !self.ready() {
            return true;
        }
        // a link at another rate than the first: the track ends there
        let rate = self.info().map_or(0, |i| i.rate);
        if *self.rate.get_or_insert(rate) != rate {
            self.done = true;
            return false;
        }
        if self.audio_start.is_none() {
            // the last header ends its page; the audio starts on the next one
            self.audio_start = Some(self.base + self.pos);
            return true;
        }
        self.bytes += p.len as u64;
        if self.completed > 0 && p.granule >= 0 {
            // granule positions of the link, its lead-in off, on the track's time line
            let g = p
                .granule
                .saturating_sub(self.delay())
                .saturating_add(self.offset);
            // the stream's first audio page (read from its start, not after a seek)
            let first = self.audio_start == Some(self.base + self.pos - p.len);
            let last = p.flags & LAST != 0;
            self.granule(g, last, last && first);
        } else if p.flags & LAST != 0 {
            self.link_end = true;
        }
        true
    }

    /// Moves up to `dst.len()` interleaved stereo samples into `dst`; returns how many.
    /// Fewer than asked: waiting for bytes, or the end (`ended`).
    pub fn read(&mut self, dst: &mut [f32]) -> usize {
        let want = dst.len() / 2 * 2;
        let mut n = 0;
        while n < want {
            // frames are given once placed (or at the end, where they are, if never)
            if self.landed.is_none() && self.done && self.ready() {
                self.landed = Some(self.target);
            }
            let have = if self.landed.is_some() {
                self.pcm.len() - self.taken
            } else {
                0
            };
            if have == 0 {
                if self.taken > 0 {
                    self.pcm.drain(..self.taken);
                    self.taken = 0;
                }
                if self.done || !self.page() {
                    break;
                }
                continue;
            }
            if self.skip > 0 {
                let d = (have as u64 / 2).min(self.skip);
                self.taken += 2 * d as usize;
                self.skip -= d;
                continue;
            }
            let k = have.min(want - n);
            dst[n..n + k].copy_from_slice(&self.pcm[self.taken..self.taken + k]);
            self.taken += k;
            n += k;
        }
        // let go of the bytes read, now and then
        if self.pos > (1 << 20).max(self.buf.len() / 2) {
            self.buf.drain(..self.pos);
            self.base += self.pos;
            self.pos = 0;
        }
        if self.done && self.pcm.len() == self.taken {
            self.ended = true;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of stream `serial` with these lacing values and body, its CRC set.
    fn make_page(flags: u8, granule: i64, serial: u32, lacing: &[u8], body: &[u8]) -> Vec<u8> {
        let mut p = b"OggS\0".to_vec();
        p.push(flags);
        p.extend_from_slice(&granule.to_le_bytes());
        p.extend_from_slice(&serial.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes());
        p.extend_from_slice(&[0; 4]);
        p.push(lacing.len() as u8);
        p.extend_from_slice(lacing);
        p.extend_from_slice(body);
        let mut c = 0u32;
        for &v in &p {
            c = (c << 8) ^ CRC[((c >> 24) as u8 ^ v) as usize];
        }
        p[22..26].copy_from_slice(&c.to_le_bytes());
        p
    }

    #[test]
    fn pages_are_checked() {
        let p = make_page(FIRST, 0, 7, &[3], b"abc");
        let Found::Page(found) = page(&p) else {
            panic!("a good page")
        };
        assert_eq!((found.len, found.serial, found.flags), (p.len(), 7, FIRST));
        // one bit off: not a page
        let mut bad = p.clone();
        bad[30] ^= 1;
        assert!(matches!(page(&bad), Found::Bad));
        // cut short: more bytes wanted
        assert!(matches!(page(&p[..p.len() - 1]), Found::More));
        assert!(matches!(page(b"Og"), Found::More));
        assert!(matches!(page(b"RIFF"), Found::Bad));
    }

    /// The modes read backwards from a setup header's end: block flag, window and
    /// transform type (0), mapping, the framing bit; the count (6 bits) before them.
    #[test]
    #[cfg(feature = "ogg")]
    fn modes_from_the_end() {
        // bits LSB first: the rest of the header, the count - 1 (6 bits), then 3 modes
        let mut bits: Vec<u8> = vec![1; 120];
        let count = 3u32 - 1;
        bits.extend((0..6).map(|i| (count >> i & 1) as u8));
        for (flag, mapping) in [(0u8, 0u32), (1, 1), (1, 0)] {
            bits.push(flag);
            bits.extend([0; 32]);
            bits.extend((0..8).map(|i| (mapping >> i & 1) as u8));
        }
        bits.push(1); // framing
        bits.resize(bits.len().div_ceil(8) * 8, 0);
        let bytes: Vec<u8> = bits
            .chunks(8)
            .map(|c| c.iter().enumerate().fold(0, |b, (i, &v)| b | v << i))
            .collect();
        assert_eq!(modes(&bytes), Some(vec![false, true, true]));
    }

    /// Bytes that are no Vorbis (random, a page of another codec): no panic, the end.
    #[test]
    fn not_vorbis() {
        let mut s = OggPush::new();
        s.push(&make_page(FIRST, 0, 1, &[8], b"OpusHead"));
        s.push(&make_page(0, 0, 1, &[4], b"tags"));
        s.finish();
        assert_eq!(s.read(&mut [0.0; 64]), 0);
        assert!(s.ended() && s.info().is_none());
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let noise: Vec<u8> = (0..100_000)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                if seed.is_multiple_of(50) {
                    b'O'
                } else {
                    seed as u8
                }
            })
            .collect();
        let mut s = OggPush::new();
        s.push(&noise);
        s.finish();
        assert_eq!(s.read(&mut [0.0; 64]), 0);
        assert!(s.ended());
    }
}
