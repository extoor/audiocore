//! LOAS/LATM (ISO/IEC 14496-3, 1.7): AAC in a stream that carries its own configuration,
//! as DAB+ radio sends it (960-sample frames, which an ADTS header cannot say, with SBR and
//! parametric stereo signalled). A LOAS frame (AudioSyncStream: the 11-bit sync word 0x2B7
//! and a 13-bit length) holds one AudioMuxElement: the StreamMuxConfig (or "the same as
//! before"), then each subframe's payload length and payload, at any bit.
//!
//! Read: both mux versions, one program of one layer (what broadcasts send), payload lengths
//! in bytes (frame length type 0), all streams framed alike. Anything else is not decoded.

use crate::aac::{Bits, Config};

/// The largest AudioSpecificConfig of mux version 1 read (a real one is a few bytes).
const MAX_CONFIG: usize = 64;

/// Whether `b` starts with a LOAS sync word.
pub fn sync(b: &[u8]) -> bool {
    b.len() >= 2 && b[0] == 0x56 && b[1] & 0xE0 == 0xE0
}

/// A LOAS frame at the start of `b`: its length, the 3-byte header included.
pub fn frame_len(b: &[u8]) -> Option<usize> {
    if b.len() < 3 || !sync(b) {
        return None;
    }
    let len = usize::from(b[1] & 0x1F) << 8 | usize::from(b[2]);
    (len > 0).then_some(3 + len)
}

/// The mux config in force: a frame may say "the same as before".
#[derive(Clone, Copy)]
struct Mux {
    cfg: Config,
    subframes: u32,
}

/// The state of a LATM stream: the last mux config.
#[derive(Default)]
pub struct Latm {
    mux: Option<Mux>,
}

impl Latm {
    /// Reads the LOAS frame `frame` (`frame_len` bytes): its payloads, one raw data block
    /// each, are appended to `units`, their lengths to `lens`. `None`: a frame this reader
    /// does not take, a broken one, or one that needs a config not seen yet (the stream
    /// joined in the middle); nothing is appended then.
    pub fn frame(
        &mut self,
        frame: &[u8],
        units: &mut Vec<u8>,
        lens: &mut Vec<usize>,
    ) -> Option<Config> {
        let (from, count) = (units.len(), lens.len());
        let cfg = self.element(frame.get(3..)?, units, lens);
        if cfg.is_none() {
            units.truncate(from);
            lens.truncate(count);
        }
        cfg
    }

    fn element(&mut self, b: &[u8], units: &mut Vec<u8>, lens: &mut Vec<usize>) -> Option<Config> {
        let mut r = Bits::new(b);
        let mux = if r.bit() {
            self.mux?
        } else {
            let mux = stream_mux_config(&mut r)?;
            self.mux = Some(mux);
            mux
        };
        for _ in 0..=mux.subframes {
            // PayloadLengthInfo: bytes, in runs of 255
            let mut len = 0usize;
            loop {
                let n = r.read(8) as usize;
                len += n;
                if n != 255 || r.over {
                    break;
                }
            }
            if len > r.left() / 8 {
                return None;
            }
            if r.pos.is_multiple_of(8) {
                let at = r.pos / 8;
                units.extend_from_slice(&b[at..at + len]);
                r.skip(8 * len as u32);
            } else {
                units.extend((0..len).map(|_| r.read(8) as u8));
            }
            lens.push(len);
        }
        (!r.over).then_some(mux.cfg)
    }
}

/// LatmGetValue: a value of one to four bytes.
fn value(r: &mut Bits) -> u32 {
    let bytes = r.read(2);
    (0..=bytes).fold(0, |v, _| v << 8 | r.read(8))
}

fn stream_mux_config(r: &mut Bits) -> Option<Mux> {
    let version = r.read(1);
    if version == 1 {
        // audioMuxVersionA: 1 is reserved
        if r.bit() {
            return None;
        }
        value(r); // taraBufferFullness
    }
    let same_framing = r.bit();
    let subframes = r.read(6);
    let programs = r.read(4);
    let layers = r.read(3);
    if !same_framing || programs != 0 || layers != 0 {
        return None;
    }
    let cfg = if version == 0 {
        Config::read(r, false)?
    } else {
        // the config's length is given: the bits after it are fill
        let len = value(r) as usize;
        if len > 8 * MAX_CONFIG || len > r.left() {
            return None;
        }
        let start = r.pos;
        let bytes: Vec<u8> = (0..len.div_ceil(8))
            .map(|i| (r.read(8.min(len - 8 * i) as u32) << (8 - 8.min(len - 8 * i))) as u8)
            .collect();
        r.seek(start + len);
        Config::parse(&bytes)?
    };
    // frameLengthType 0: lengths in bytes, then latmBufferFullness
    if r.read(3) != 0 {
        return None;
    }
    r.skip(8);
    if r.bit() {
        // otherDataPresent: its length (the data comes after the payloads, not read)
        if version == 1 {
            value(r);
        } else {
            while r.bit() && !r.over {
                r.skip(8);
            }
            r.skip(8);
        }
    }
    if r.bit() {
        r.skip(8); // crcCheckSum
    }
    (!r.over).then_some(Mux { cfg, subframes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes bits, the highest first.
    #[derive(Default)]
    struct Out {
        b: Vec<u8>,
        n: usize,
    }

    impl Out {
        fn put(&mut self, v: u32, bits: u32) {
            for i in (0..bits).rev() {
                if self.n.is_multiple_of(8) {
                    self.b.push(0);
                }
                if v >> i & 1 == 1 {
                    *self.b.last_mut().unwrap() |= 0x80 >> (self.n % 8);
                }
                self.n += 1;
            }
        }
    }

    /// The ASC of DAB+ HE-AAC: SBR signalled explicitly, a 24 kHz core of 960-sample frames.
    fn asc(o: &mut Out) {
        o.put(5, 5);
        o.put(6, 4);
        o.put(2, 4);
        o.put(3, 4);
        o.put(2, 5);
        o.put(0b100, 3);
    }

    /// A LOAS frame as radiod writes it (mux version 0, or 1), or one of the same mux.
    fn loas(version: u32, same: bool, units: &[&[u8]], other: Option<u32>) -> Vec<u8> {
        let mut o = Out::default();
        o.put(u32::from(same), 1);
        if !same {
            o.put(version, 1);
            if version == 1 {
                o.put(0, 1);
                o.put(0, 2);
                o.put(0xFF, 8);
            }
            o.put(1, 1);
            o.put(units.len() as u32 - 1, 6);
            o.put(0, 4);
            o.put(0, 3);
            if version == 0 {
                asc(&mut o);
            } else {
                // the ASC's length (25 bits), the ASC, then 7 fill bits counted in it
                o.put(0, 2);
                o.put(32, 8);
                asc(&mut o);
                o.put(0x55, 7);
            }
            o.put(0, 3);
            o.put(0xFF, 8);
            match other {
                Some(len) => {
                    o.put(1, 1);
                    if version == 1 {
                        o.put(0, 2);
                        o.put(len, 8);
                    } else {
                        o.put(0, 1);
                        o.put(len, 8);
                    }
                }
                None => o.put(0, 1),
            }
            o.put(1, 1);
            o.put(0xA5, 8);
        }
        for u in units {
            let mut len = u.len();
            while len >= 255 {
                o.put(255, 8);
                len -= 255;
            }
            o.put(len as u32, 8);
            for &x in *u {
                o.put(u32::from(x), 8);
            }
        }
        if let Some(len) = other {
            o.put(0, len);
        }
        let mut f = vec![0x56, 0xE0 | (o.b.len() >> 8) as u8, o.b.len() as u8];
        f.extend_from_slice(&o.b);
        f
    }

    #[test]
    fn reads_the_payloads_and_the_config() {
        let long: Vec<u8> = (0..300u32).map(|i| (i * 7) as u8).collect();
        let short = [1u8, 2, 3];
        for version in [0, 1] {
            let mut latm = Latm::default();
            let (mut units, mut lens) = (Vec::new(), Vec::new());
            // a frame of the same mux before any config: nothing
            let same = loas(version, true, &[&short], None);
            assert_eq!(frame_len(&same), Some(same.len()));
            assert!(latm.frame(&same, &mut units, &mut lens).is_none());
            assert!(units.is_empty() && lens.is_empty());
            let f = loas(version, false, &[&long, &short], Some(12));
            assert_eq!(frame_len(&f), Some(f.len()));
            let cfg = latm.frame(&f, &mut units, &mut lens).unwrap();
            assert_eq!((cfg.object, cfg.rate, cfg.channels), (2, 24000, 2));
            assert!(cfg.sbr && cfg.short_frame);
            assert_eq!(lens, [300, 3]);
            assert_eq!(&units[..300], &long[..]);
            assert_eq!(&units[300..], &short);
            // now the same mux: one payload a frame was configured for two
            let (mut units, mut lens) = (Vec::new(), Vec::new());
            let f = loas(version, false, &[&short], None);
            latm.frame(&f, &mut units, &mut lens).unwrap();
            let same = loas(version, true, &[&long], None);
            assert!(latm.frame(&same, &mut units, &mut lens).is_some());
            assert_eq!(lens, [3, 300]);
            // cut short: nothing appended
            assert!(
                latm.frame(&same[..same.len() - 1], &mut units, &mut lens)
                    .is_none()
            );
            assert_eq!(lens, [3, 300]);
        }
    }
}
