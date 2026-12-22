//! SoundFont 2 (`.sf2`) in parts: a SoundFont is mostly samples (tens of MB), and a MIDI
//! piece plays a few of them. From the file's head ([`layout`]) and its preset tables
//! (`pdta`, [`Pdta`]) the samples the notes of a piece sound are found
//! ([`Pdta::needed`]); only those are downloaded, and a small SoundFont of them alone is
//! made ([`Pdta::build`]) for rustysynth. The choice of a region follows rustysynth's own
//! (`Synthesizer::note_on`): the preset by bank and patch (a missing one: the GM one,
//! drums the standard kit, else the lowest), its regions and their instruments' by key
//! and velocity, a global zone the base of the others.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Where a SoundFont's parts are, bytes from the file's start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The samples (`smpl`: 16-bit, little-endian) and the preset tables (`LIST pdta`,
    /// from its header).
    pub smpl: (u64, u64),
    pub pdta: (u64, u64),
}

/// The layout from the file's first bytes: `Ok`, or `Err(n)`: the first `n` bytes are
/// needed (a long INFO), or `Err(0)`: not a SoundFont.
pub fn layout(head: &[u8]) -> Result<Layout, usize> {
    if head.len() < 12 {
        return Err(12);
    }
    if &head[..4] != b"RIFF" || &head[8..12] != b"sfbk" {
        return Err(0);
    }
    // LIST INFO, then LIST sdta (smpl in it), then LIST pdta
    let mut at = 12usize;
    let mut smpl = None;
    loop {
        if head.len() < at + 12 {
            return Err(at + 12);
        }
        if &head[at..at + 4] != b"LIST" {
            return Err(0);
        }
        let size = u32_at(head, at + 4) as usize;
        match &head[at + 8..at + 12] {
            b"INFO" => {}
            b"sdta" => {
                // its first chunk is smpl
                if head.len() < at + 20 {
                    return Err(at + 20);
                }
                if &head[at + 12..at + 16] != b"smpl" {
                    return Err(0);
                }
                smpl = Some((at as u64 + 20, u64::from(u32_at(head, at + 16))));
            }
            _ => return Err(0),
        }
        at += 8 + size + (size & 1);
        if let Some(smpl) = smpl {
            // pdta is next, to the RIFF's end (the file's size is in its header)
            let end = u64::from(u32_at(head, 4)) + 8;
            let at = at as u64;
            if end <= at {
                return Err(0);
            }
            return Ok(Layout {
                smpl,
                pdta: (at, end - at),
            });
        }
    }
}

/// A zone: its generators (operator, amount), in order.
type Zone = Vec<(u16, u16)>;

const GEN_KEY_RANGE: u16 = 43;
const GEN_VEL_RANGE: u16 = 44;
const GEN_INSTRUMENT: u16 = 41;
const GEN_SAMPLE_ID: u16 = 53;
/// The sample address offsets: fine (samples) and coarse (32768 samples).
const GEN_FINE: [u16; 4] = [0, 1, 2, 3];
const GEN_COARSE: [u16; 4] = [4, 12, 45, 50];

/// A region: the keys and velocities it covers, and what it plays (an instrument, or a
/// sample).
#[derive(Debug, Clone, Copy)]
struct Region {
    keys: (u8, u8),
    vels: (u8, u8),
    target: usize,
}

impl Region {
    fn contains(&self, key: u8, vel: u8) -> bool {
        (self.keys.0..=self.keys.1).contains(&key) && (self.vels.0..=self.vels.1).contains(&vel)
    }
}

/// A zone list's regions, as rustysynth makes them: the first zone, when it does not end
/// with the terminal generator (`terminal`), is the global one and the base of the
/// others.
fn regions(zones: &[Zone], terminal: u16) -> Vec<Region> {
    let is_global = |z: &Zone| z.last().is_none_or(|g| g.0 != terminal);
    let (global, locals): (&[(u16, u16)], &[Zone]) = match zones.split_first() {
        Some((first, rest)) if is_global(first) => (first, rest),
        _ => (&[], zones),
    };
    locals
        .iter()
        .map(|local| {
            let mut r = Region {
                keys: (0, 127),
                vels: (0, 127),
                target: 0,
            };
            for &(op, amount) in global.iter().chain(local) {
                let [lo, hi] = amount.to_le_bytes();
                match op {
                    GEN_KEY_RANGE => r.keys = (lo, hi),
                    GEN_VEL_RANGE => r.vels = (lo, hi),
                    _ if op == terminal => r.target = usize::from(amount),
                    _ => {}
                }
            }
            r
        })
        .collect()
}

/// A sample's header: where its data is (samples into `smpl`).
#[derive(Debug, Clone, Copy)]
struct Sample {
    start: u32,
    end: u32,
    start_loop: u32,
    end_loop: u32,
}

impl Sample {
    /// The samples it uses: from its start or loop start, to its end or loop end.
    fn span(&self) -> (u32, u32) {
        (
            self.start.min(self.start_loop),
            self.end.max(self.end_loop) + 1,
        )
    }
}

/// A SoundFont's preset tables.
pub struct Pdta {
    /// The `LIST pdta` chunk itself, its sample headers rewritten by `build`.
    raw: Vec<u8>,
    /// Where `shdr`'s records start in `raw`.
    shdr_at: usize,
    presets: Vec<Vec<Region>>,
    lookup: HashMap<u32, usize>,
    default_preset: usize,
    instruments: Vec<Vec<Region>>,
    samples: Vec<Sample>,
    /// The most a region's address offsets move it, samples: the room the samples not
    /// downloaded get (`build`).
    margin: u32,
}

impl Pdta {
    /// The tables from the `LIST pdta` chunk; `None` if broken.
    pub fn new(raw: Vec<u8>) -> Option<Self> {
        if raw.get(..4)? != b"LIST" || raw.get(8..12)? != b"pdta" {
            return None;
        }
        let mut chunks: HashMap<[u8; 4], (usize, usize)> = HashMap::new();
        let mut at = 12;
        while at + 8 <= raw.len() {
            let id: [u8; 4] = raw[at..at + 4].try_into().ok()?;
            let size = u32_at(&raw, at + 4) as usize;
            if at + 8 + size > raw.len() {
                return None;
            }
            chunks.insert(id, (at + 8, size));
            at += 8 + size + (size & 1);
        }
        let get = |id: &[u8; 4], rec: usize| -> Option<Vec<&[u8]>> {
            let &(at, size) = chunks.get(id)?;
            Some(raw[at..at + size - size % rec].chunks(rec).collect())
        };
        let phdr = get(b"phdr", 38)?;
        let pbag = get(b"pbag", 4)?;
        let pgen = get(b"pgen", 4)?;
        let inst = get(b"inst", 22)?;
        let ibag = get(b"ibag", 4)?;
        let igen = get(b"igen", 4)?;
        let shdr = get(b"shdr", 46)?;
        let gen_of = |r: &[u8]| (u16_at(r, 0), u16_at(r, 2));
        // the zones of a list: each header's bags up to the next header's
        let zones = |bags: &[&[u8]], gens: &[&[u8]], from: usize, to: usize| -> Vec<Zone> {
            (from..to.min(bags.len().saturating_sub(1)))
                .map(|b| {
                    let (g0, g1) = (u16_at(bags[b], 0) as usize, u16_at(bags[b + 1], 0) as usize);
                    gens.get(g0..g1.min(gens.len()))
                        .unwrap_or(&[])
                        .iter()
                        .map(|g| gen_of(g))
                        .collect()
                })
                .collect()
        };
        let mut presets = Vec::new();
        let mut lookup = HashMap::new();
        let (mut default_preset, mut lowest) = (0, u32::MAX);
        for (i, w) in phdr.windows(2).enumerate() {
            let (patch, bank) = (u32::from(u16_at(w[0], 20)), u32::from(u16_at(w[0], 22)));
            let z = zones(
                &pbag,
                &pgen,
                u16_at(w[0], 24).into(),
                u16_at(w[1], 24).into(),
            );
            presets.push(regions(&z, GEN_INSTRUMENT));
            let id = (bank << 16) | patch;
            lookup.insert(id, i);
            if id < lowest {
                (default_preset, lowest) = (i, id);
            }
        }
        let mut instruments = Vec::new();
        let mut margin = 0u32;
        for w in inst.windows(2) {
            let z = zones(
                &ibag,
                &igen,
                u16_at(w[0], 20).into(),
                u16_at(w[1], 20).into(),
            );
            for zone in &z {
                for k in 0..4 {
                    let at = |op: u16| {
                        zone.iter()
                            .find(|g| g.0 == op)
                            .map_or(0, |g| u32::from((g.1 as i16).unsigned_abs()))
                    };
                    margin = margin.max(at(GEN_FINE[k]) + at(GEN_COARSE[k]) * 32768);
                }
            }
            instruments.push(regions(&z, GEN_SAMPLE_ID));
        }
        let samples = shdr
            .iter()
            .map(|r| Sample {
                start: u32_at(r, 20),
                end: u32_at(r, 24),
                start_loop: u32_at(r, 28),
                end_loop: u32_at(r, 32),
            })
            .collect();
        let shdr_at = chunks.get(b"shdr")?.0;
        Some(Self {
            raw,
            shdr_at,
            presets,
            lookup,
            default_preset,
            instruments,
            samples,
            margin: margin.min(1 << 20),
        })
    }

    /// The preset a channel's bank and patch play (rustysynth's choice).
    fn preset(&self, bank: u32, patch: u32) -> usize {
        if let Some(&p) = self.lookup.get(&((bank << 16) | patch)) {
            return p;
        }
        let gm = if bank < 128 { patch } else { 128 << 16 };
        self.lookup.get(&gm).copied().unwrap_or(self.default_preset)
    }

    /// The samples the notes sound: (bank, patch, key, velocity) each.
    pub fn needed(&self, notes: impl IntoIterator<Item = (u32, u32, u8, u8)>) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        for (bank, patch, key, vel) in notes {
            let Some(preset) = self.presets.get(self.preset(bank, patch)) else {
                continue;
            };
            for pr in preset.iter().filter(|r| r.contains(key, vel)) {
                for ir in self.instruments.get(pr.target).into_iter().flatten() {
                    if ir.contains(key, vel) && ir.target + 1 < self.samples.len() {
                        out.insert(ir.target);
                    }
                }
            }
        }
        out
    }

    /// A sample's span in `smpl`: (first, end) in samples.
    pub fn span(&self, sample: usize) -> (u32, u32) {
        self.samples[sample].span()
    }

    /// A SoundFont of the given samples alone (each with its data, its span's): the rest
    /// point at silence. `None` if rustysynth refuses it.
    pub fn build(&self, data: &HashMap<usize, Vec<i16>>) -> Option<rustysynth::SoundFont> {
        // silence first (room for any address offset either way), then each sample and
        // the 46 zero samples the format puts after one (more if offsets reach further)
        let m = self.margin.max(64);
        let pad = m.max(46) as usize;
        let mut wave: Vec<i16> = vec![0; 3 * m as usize + 2];
        let mut raw = self.raw.clone();
        for (i, s) in self.samples.iter().enumerate() {
            let rec = self.shdr_at + 46 * i;
            let (start, end, sl, el) = match data.get(&i) {
                Some(d) if i + 1 < self.samples.len() => {
                    let base = wave.len() as u32;
                    let first = s.span().0;
                    wave.extend_from_slice(d);
                    wave.resize(wave.len() + pad, 0);
                    let at = |v: u32| base + (v - first);
                    (at(s.start), at(s.end), at(s.start_loop), at(s.end_loop))
                }
                // silence `m + 1` long, `m` either side: any offsets keep it in order
                _ => (m, 2 * m + 1, m, 2 * m + 1),
            };
            for (k, v) in [start, end, sl, el].into_iter().enumerate() {
                raw[rec + 20 + 4 * k..rec + 24 + 4 * k].copy_from_slice(&v.to_le_bytes());
            }
        }
        let mut info = Vec::new();
        for (id, body) in [
            (b"ifil", &[2u8, 0, 1, 0][..]),
            (b"isng", b"EMU8000\0"),
            (b"INAM", b"part\0\0"),
        ] {
            info.extend_from_slice(id);
            info.extend_from_slice(&(body.len() as u32).to_le_bytes());
            info.extend_from_slice(body);
        }
        let smpl_len = wave.len() * 2;
        let mut sf = Vec::with_capacity(smpl_len + raw.len() + 64);
        let list = |sf: &mut Vec<u8>, kind: &[u8; 4], size: usize| {
            sf.extend_from_slice(b"LIST");
            sf.extend_from_slice(&((size + 4) as u32).to_le_bytes());
            sf.extend_from_slice(kind);
        };
        sf.extend_from_slice(b"RIFF\0\0\0\0sfbk");
        list(&mut sf, b"INFO", info.len());
        sf.extend_from_slice(&info);
        list(&mut sf, b"sdta", smpl_len + 8);
        sf.extend_from_slice(b"smpl");
        sf.extend_from_slice(&(smpl_len as u32).to_le_bytes());
        for v in &wave {
            sf.extend_from_slice(&v.to_le_bytes());
        }
        drop(wave);
        sf.extend_from_slice(&raw);
        let total = (sf.len() - 8) as u32;
        sf[4..8].copy_from_slice(&total.to_le_bytes());
        rustysynth::SoundFont::new(&mut &sf[..])
            .map_err(|e| eprintln!("sf2: {e:?}"))
            .ok()
    }
}

/// The byte ranges of a SoundFont to download for samples: (offset, length), a few
/// samples near each other in one range.
pub fn ranges(layout: &Layout, spans: impl IntoIterator<Item = (u32, u32)>) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u32, u32)> = spans.into_iter().collect();
    spans.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    let max = layout.smpl.1 / 2;
    for (a, b) in spans {
        let (a, b) = (u64::from(a).min(max), u64::from(b).min(max));
        let (from, to) = (layout.smpl.0 + 2 * a, layout.smpl.0 + 2 * b);
        match out.last_mut() {
            // close enough (32 KB): one request
            Some(last) if from <= last.0 + last.1 + (32 << 10) => {
                last.1 = last.1.max(to - last.0);
            }
            _ => out.push((from, to - from)),
        }
    }
    out
}

/// What a piece still wants of a SoundFont ([`Font::want`]).
pub enum Want {
    /// These byte ranges of the file, (offset, length) each: give them ([`Font::give`]) and
    /// ask again.
    Parts(Vec<(u64, u64)>),
    /// Nothing: the SoundFont made of what its notes need.
    Ready(Arc<rustysynth::SoundFont>),
    /// The file is no SoundFont, or cannot be made to play.
    Broken,
}

/// A SoundFont's parts in so far: its head (until its layout is known), its preset tables,
/// the samples downloaded; kept for the next MIDI pieces.
#[derive(Default)]
pub struct Font {
    head: Vec<u8>,
    layout: Option<Layout>,
    pdta: Option<Pdta>,
    samples: HashMap<usize, Vec<i16>>,
    /// The samples asked for and not in yet (of all the pieces waiting).
    asked: BTreeSet<usize>,
    /// The last SoundFont made, and of which samples.
    built: Option<(BTreeSet<usize>, Arc<rustysynth::SoundFont>)>,
    /// Bytes of samples kept at most (`None`: all); past it only the last piece's stay.
    most: Option<usize>,
}

impl Font {
    /// One that keeps at most about `bytes` of samples between the pieces.
    pub fn keeping(bytes: usize) -> Self {
        Self {
            most: Some(bytes),
            ..Self::default()
        }
    }

    /// What a piece of these notes (`midi::Song::notes`) still wants.
    pub fn want(&mut self, notes: impl IntoIterator<Item = (u32, u32, u8, u8)>) -> Want {
        let (l, p) = match (&self.layout, &self.pdta) {
            (None, _) => {
                return match layout(&self.head) {
                    Err(0) => Want::Broken,
                    Err(len) => Want::Parts(vec![(0, (len as u64).max(64 << 10))]),
                    Ok(_) => unreachable!("the layout is kept once known"),
                };
            }
            (Some(l), None) => return Want::Parts(vec![l.pdta]),
            (Some(l), Some(p)) => (l, p),
        };
        let need = p.needed(notes);
        let missing: Vec<usize> = need
            .iter()
            .copied()
            .filter(|s| !self.samples.contains_key(s))
            .collect();
        let parts = ranges(l, missing.iter().map(|&s| p.span(s)));
        if !parts.is_empty() {
            self.asked.extend(missing);
            return Want::Parts(parts);
        }
        // all in: a SoundFont of them (the last one again if the same)
        if let Some((had, sf)) = &self.built
            && *had == need
        {
            return Want::Ready(Arc::clone(sf));
        }
        let data = need
            .iter()
            .filter_map(|s| self.samples.get(s).map(|d| (*s, d.clone())))
            .collect();
        let Some(sf) = p.build(&data).map(Arc::new) else {
            return Want::Broken;
        };
        if self
            .most
            .is_some_and(|m| self.samples.values().map(|d| 2 * d.len()).sum::<usize>() > m)
        {
            self.samples.retain(|s, _| need.contains(s));
        }
        self.built = Some((need, Arc::clone(&sf)));
        Want::Ready(sf)
    }

    /// The file's bytes from `at`: a range [`Self::want`] asked for, whole.
    pub fn give(&mut self, at: u64, bytes: &[u8]) {
        let Some(l) = self.layout else {
            if at == 0 {
                match layout(bytes) {
                    Ok(l) => {
                        self.layout = Some(l);
                        self.head = Vec::new();
                    }
                    Err(_) => self.head = bytes.to_vec(),
                }
            }
            return;
        };
        let Some(p) = &self.pdta else {
            if at == l.pdta.0 {
                self.pdta = Pdta::new(bytes.to_vec());
            }
            return;
        };
        // the samples in the range
        let end = at + bytes.len() as u64;
        let samples = &mut self.samples;
        self.asked.retain(|&s| {
            let (a, b) = p.span(s);
            let (from, to) = (l.smpl.0 + 2 * u64::from(a), l.smpl.0 + 2 * u64::from(b));
            if from < at || to > end {
                return true;
            }
            let d = &bytes[(from - at) as usize..(to - at) as usize];
            let v = d
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
            samples.insert(s, v);
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same font through [`Font`], as a downloader sees it: asked for in parts, twice
    /// for the same notes (the second time nothing), and kept within its limit.
    #[test]
    fn a_font_asks_for_what_it_lacks() {
        let mut none = Font::default();
        assert!(matches!(none.want([]), Want::Parts(p) if p == [(0, 64 << 10)]));
        none.give(0, b"not a SoundFont, whatever its name says");
        assert!(matches!(none.want([]), Want::Broken));

        let Ok(path) = std::env::var("AUDIOCORE_SF2") else {
            return;
        };
        let file = std::fs::read(&path).unwrap();
        let mut font = Font::keeping(1);
        let mut play = |notes: &[(u32, u32, u8, u8)]| {
            let mut got = 0;
            loop {
                match font.want(notes.iter().copied()) {
                    Want::Parts(parts) => {
                        for (at, len) in parts {
                            let to = (at + len).min(file.len() as u64);
                            font.give(at, &file[at as usize..to as usize]);
                            got += len;
                        }
                    }
                    Want::Ready(sf) => return (got, sf, font.samples.len()),
                    Want::Broken => panic!("not a SoundFont"),
                }
            }
        };
        let (piano, a, kept) = play(&[(0, 0, 60, 100)]);
        assert!(piano > 0 && (piano as usize) < file.len() / 4 && kept > 0);
        let (again, b, _) = play(&[(0, 0, 60, 100)]);
        assert!(again == 0 && Arc::ptr_eq(&a, &b));
        let (drum, _, kept) = play(&[(128, 0, 36, 100)]);
        assert!(drum > 0 && kept <= 4, "{kept} samples kept");
    }

    /// A real SoundFont: AUDIOCORE_SF2=path.sf2. Its parts found from its bytes, a piano
    /// note's samples picked, a SoundFont of them alone made and played.
    #[test]
    fn a_part_of_a_real_soundfont_plays() {
        let Ok(path) = std::env::var("AUDIOCORE_SF2") else {
            return;
        };
        let file = std::fs::read(&path).unwrap();
        let l = layout(&file[..64 << 10]).unwrap();
        let (at, len) = (l.pdta.0 as usize, l.pdta.1 as usize);
        let p = Pdta::new(file[at..at + len].to_vec()).unwrap();
        let need = p.needed([(0, 0, 60, 100), (128, 0, 36, 100)]);
        assert!(!need.is_empty());
        let mut data = HashMap::new();
        for &s in &need {
            let (a, b) = p.span(s);
            let from = l.smpl.0 as usize + 2 * a as usize;
            let bytes = &file[from..from + 2 * (b - a) as usize];
            data.insert(
                s,
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| i16::from_le_bytes(*c))
                    .collect::<Vec<_>>(),
            );
        }
        let bytes: u64 = ranges(&l, need.iter().map(|&s| p.span(s)))
            .iter()
            .map(|r| r.1)
            .sum();
        eprintln!(
            "{path}: {} samples, {} KB of {} MB",
            need.len(),
            bytes >> 10,
            file.len() >> 20
        );
        let sf = std::sync::Arc::new(p.build(&data).expect("rustysynth takes it"));
        let settings = rustysynth::SynthesizerSettings::new(44_100);
        let mut synth = rustysynth::Synthesizer::new(&sf, &settings).unwrap();
        synth.note_on(0, 60, 100);
        synth.note_on(9, 36, 100);
        let (mut l, mut r) = (vec![0f32; 4410], vec![0f32; 4410]);
        synth.render(&mut l, &mut r);
        assert!(l.iter().any(|v| v.abs() > 0.01), "the notes sound");
    }

    #[test]
    fn ranges_join_near_samples() {
        let l = Layout {
            smpl: (100, 1 << 30),
            pdta: (0, 0),
        };
        assert_eq!(
            ranges(
                &l,
                [
                    (1000, 2000),
                    (0, 10),
                    (2010, 3000),
                    (1 << 24, (1 << 24) + 1)
                ]
            ),
            vec![(100, 6000), (100 + (2 << 24), 2)]
        );
    }

    #[test]
    fn not_a_soundfont() {
        assert_eq!(layout(b"RIFF\0\0\0\0WAVEfmt "), Err(0));
        assert_eq!(layout(b"RIFF"), Err(12));
    }
}
