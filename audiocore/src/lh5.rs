//! LHA's `-lh5-` compression, as YM files (inside an LHA archive) and VTX files (the bare
//! stream) are packed: LZ77 over an 8 KB window, coded in blocks of static Huffman codes —
//! the literals and lengths (510 codes), the distances' bit counts (14) and, before them,
//! the code lengths of the first table by a small one (19). Bits are read from the top.

/// The window, the longest match and the shortest.
const WINDOW: usize = 1 << 13;
const THRESHOLD: usize = 3;
/// Codes of literals and lengths, of distances' sizes, of the code lengths.
const NC: usize = 256 + 256 + 2 - THRESHOLD;
const NP: usize = 14;
const NT: usize = 19;

/// Bits from the top of each byte; past the end, zeros (the last code may look ahead).
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    /// Bits taken from the current byte.
    bit: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> u32 {
        let v = self
            .data
            .get(self.at)
            .map_or(0, |b| u32::from(b >> (7 - self.bit)) & 1);
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        v
    }

    fn bits(&mut self, n: u32) -> usize {
        (0..n).fold(0, |v, _| (v << 1) | self.bit() as usize)
    }

    /// Ran past the end of the data (more than the look-ahead a last code may take).
    fn over(&self) -> bool {
        self.at > self.data.len() + 2
    }
}

/// A canonical Huffman code: codes by length, then by symbol, from the top bit down. A
/// table of one symbol and no lengths reads no bits.
struct Code {
    /// Symbols of each length (1..=16), and the symbols in code order.
    count: [u16; 17],
    symbols: Vec<u16>,
    only: Option<u16>,
}

impl Code {
    fn new(lens: &[u8]) -> Option<Self> {
        let mut count = [0u16; 17];
        for &l in lens {
            *count.get_mut(usize::from(l))? += 1;
        }
        count[0] = 0;
        // over-subscribed lengths: not a code
        let mut room = 1i32;
        for &c in &count[1..] {
            room = room * 2 - i32::from(c);
            if room < 0 {
                return None;
            }
        }
        let mut symbols = Vec::with_capacity(lens.len());
        for len in 1..=16u8 {
            for (s, &l) in lens.iter().enumerate() {
                if l == len {
                    symbols.push(u16::try_from(s).ok()?);
                }
            }
        }
        Some(Self {
            count,
            symbols,
            only: None,
        })
    }

    fn single(symbol: usize) -> Self {
        Self {
            count: [0; 17],
            symbols: Vec::new(),
            only: u16::try_from(symbol).ok(),
        }
    }

    fn read(&self, b: &mut Bits) -> Option<usize> {
        if let Some(s) = self.only {
            return Some(usize::from(s));
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..=16 {
            code |= b.bit() as i32;
            let n = i32::from(self.count[len]);
            if code - first < n {
                return self
                    .symbols
                    .get((index + code - first) as usize)
                    .map(|&s| usize::from(s));
            }
            index += n;
            first = (first + n) << 1;
            code <<= 1;
        }
        None
    }
}

/// The code lengths of the small tables: three bits, 7 and more as 7 then ones up to a
/// zero; after `special` lengths a 2-bit run of zeros.
fn small_code(b: &mut Bits, n_max: usize, nbit: u32, special: Option<usize>) -> Option<Code> {
    let n = b.bits(nbit);
    if n == 0 {
        let c = b.bits(nbit);
        return (c < n_max).then(|| Code::single(c));
    }
    if n > n_max {
        return None;
    }
    let mut lens = vec![0u8; n_max];
    let mut i = 0;
    while i < n {
        let mut c = b.bits(3);
        if c == 7 {
            while b.bit() == 1 {
                c += 1;
                if c > 16 {
                    return None;
                }
            }
        }
        lens[i] = u8::try_from(c).ok()?;
        i += 1;
        if Some(i) == special {
            for _ in 0..b.bits(2) {
                *lens.get_mut(i)? = 0;
                i += 1;
            }
        }
    }
    Code::new(&lens)
}

/// The literals' and lengths' code, its lengths coded by `t`: 0 one zero, 1 3..18 zeros,
/// 2 20..531 zeros, else the length plus 2.
fn char_code(b: &mut Bits, t: &Code) -> Option<Code> {
    let n = b.bits(9);
    if n == 0 {
        let c = b.bits(9);
        return (c < NC).then(|| Code::single(c));
    }
    if n > NC {
        return None;
    }
    let mut lens = vec![0u8; NC];
    let mut i = 0;
    while i < n {
        let c = t.read(b)?;
        if c <= 2 {
            let zeros = match c {
                0 => 1,
                1 => b.bits(4) + 3,
                _ => b.bits(9) + 20,
            };
            if i + zeros > NC {
                return None;
            }
            i += zeros;
        } else {
            lens[i] = u8::try_from(c - 2).ok()?;
            i += 1;
        }
    }
    Code::new(&lens)
}

/// `size` bytes out of the `-lh5-` stream `data`; `None` if it is broken or ends early.
pub fn decode(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut b = Bits {
        data,
        at: 0,
        bit: 0,
    };
    let mut out = Vec::with_capacity(size);
    let mut left = 0usize;
    let (mut c_code, mut p_code) = (Code::single(0), Code::single(0));
    while out.len() < size {
        if left == 0 {
            left = b.bits(16);
            let t = small_code(&mut b, NT, 5, Some(3))?;
            c_code = char_code(&mut b, &t)?;
            p_code = small_code(&mut b, NP, 4, None)?;
            if left == 0 {
                return None;
            }
        }
        left -= 1;
        let c = c_code.read(&mut b)?;
        if c < 256 {
            out.push(u8::try_from(c).ok()?);
        } else {
            let len = c - 256 + THRESHOLD;
            let p = p_code.read(&mut b)?;
            let dist = if p == 0 {
                0
            } else {
                (1 << (p - 1)) + b.bits(u32::try_from(p - 1).ok()?)
            } + 1;
            if dist > out.len() || dist > WINDOW {
                return None;
            }
            for _ in 0..len.min(size - out.len()) {
                out.push(out[out.len() - dist]);
            }
        }
        if b.over() {
            return None;
        }
    }
    Some(out)
}

/// CRC-16 as LHA keeps it (the polynomial 0xA001, reflected, from 0).
pub fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |crc, &b| {
        (0..8).fold(crc ^ u16::from(b), |c, _| {
            if c & 1 == 1 {
                (c >> 1) ^ 0xA001
            } else {
                c >> 1
            }
        })
    })
}

/// The first file of an LHA archive (header levels 0–2, method `-lh5-` or stored
/// `-lh0-`), checked by its CRC; `None` otherwise.
pub fn unpack_archive(b: &[u8]) -> Option<Vec<u8>> {
    let method = b.get(2..7)?;
    let mut packed = usize::try_from(u32::from_le_bytes(b.get(7..11)?.try_into().ok()?)).ok()?;
    let size = usize::try_from(u32::from_le_bytes(b.get(11..15)?.try_into().ok()?)).ok()?;
    let level = *b.get(20)?;
    let (start, crc) = match level {
        0 | 1 => {
            let header = usize::from(*b.first()?) + 2;
            let name = usize::from(*b.get(21)?);
            let crc = u16::from_le_bytes(b.get(22 + name..24 + name)?.try_into().ok()?);
            // level 1: extended headers follow, counted in the packed size
            let mut at = header;
            if level == 1 {
                let mut next = usize::from(u16::from_le_bytes(b.get(at - 2..at)?.try_into().ok()?));
                while next != 0 {
                    at += next;
                    packed = packed.checked_sub(next)?;
                    next = usize::from(u16::from_le_bytes(b.get(at - 2..at)?.try_into().ok()?));
                }
            }
            (at, crc)
        }
        2 => {
            let header = usize::from(u16::from_le_bytes(b.get(0..2)?.try_into().ok()?));
            let crc = u16::from_le_bytes(b.get(21..23)?.try_into().ok()?);
            (header, crc)
        }
        _ => return None,
    };
    let body = b.get(start..)?;
    let out = match method {
        b"-lh5-" => decode(body.get(..packed.min(body.len()))?, size)?,
        b"-lh0-" => body.get(..size)?.to_vec(),
        _ => return None,
    };
    (crc16(&out) == crc).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored archive through the header's reading and the CRC; broken streams refused
    /// (real `-lh5-` streams: the YM tests).
    #[test]
    fn stored_archives_and_broken_streams() {
        let text = b"YM3!hello";
        let mut a = vec![0u8, 0];
        a.extend_from_slice(b"-lh0-");
        a.extend_from_slice(&(text.len() as u32).to_le_bytes());
        a.extend_from_slice(&(text.len() as u32).to_le_bytes());
        a.extend_from_slice(&[0, 0, 0, 0, 0x20, 0, 1, b'a']);
        a.extend_from_slice(&crc16(text).to_le_bytes());
        a[0] = (a.len() - 2) as u8;
        a.extend_from_slice(text);
        assert_eq!(unpack_archive(&a).as_deref(), Some(&text[..]));
        let n = a.len() - 1;
        a[n] ^= 1;
        assert_eq!(unpack_archive(&a), None, "the CRC catches a changed byte");
        assert_eq!(decode(&[0xFF; 64], 1000), None);
        assert_eq!(decode(&[], 10), None);
    }

    #[test]
    fn crc_of_a_known_text() {
        // CRC-16/ARC of "123456789"
        assert_eq!(crc16(b"123456789"), 0xBB3D);
    }
}
