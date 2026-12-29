//! What it costs to read an outline, known before it is read. A small glyph can name thousands of parts, and a short
//! program of a CFF font can run a million steps without a single point.
use super::Bytes;
use std::{collections::HashMap, ops::Range};

/// Steps of one CFF outline.
const STEPS: u64 = 65_536;
/// Subroutines inside of subroutines, as many as the format allows.
const CALLS: usize = 10;
/// Parts of one glyph, and how deep they may lie in each other.
const PARTS: u64 = 2048;
const DEPTH: usize = 64;

pub(super) enum Outlines {
    Glyf { glyf: Range<usize>, loca: Range<usize>, wide: bool },
    Cff { table: Range<usize>, cff: Cff },
}
impl Outlines {
    pub fn cff(font: &[u8], table: Range<usize>) -> Option<Self> {
        let cff = Cff::read(Bytes(&font[table.clone()]))?;
        Some(Self::Cff { table, cff })
    }
    /// Points and parts, or steps, of a glyph. `None` if they are too many.
    pub fn work(&self, font: &[u8], glyph: u32) -> Option<u64> {
        let glyph = glyph as usize;
        match self {
            Self::Glyf { glyf, loca, wide } => {
                let mut parts = Parts {
                    glyf: Bytes(&font[glyf.clone()]),
                    loca: Bytes(&font[loca.clone()]),
                    wide: *wide,
                    sum: 0,
                    count: 0,
                };
                parts.add(glyph, 0)?;
                Some(parts.sum + parts.count * 8)
            }
            Self::Cff { table, cff } => {
                let data = Bytes(&font[table.clone()]);
                let local = cff.locals.get(cff.font_of(data, glyph))?.as_ref();
                let mut walk = Walk { data, global: &cff.global, local, steps: 0, args: 0, stems: 0, last: None };
                walk.run(cff.glyphs.get(data, glyph)?, 0)?;
                // Arguments that are left at the end ask for two other glyphs, as very old fonts do for accents.
                (walk.args <= 1).then_some(walk.steps)
            }
        }
    }
}

struct Parts<'a> {
    glyf: Bytes<'a>,
    loca: Bytes<'a>,
    wide: bool,
    /// Points of all parts.
    sum: u64,
    count: u64,
}
impl Parts<'_> {
    fn add(&mut self, glyph: usize, depth: usize) -> Option<()> {
        let start = |i: usize| if self.wide { self.loca.u32(i * 4) } else { self.loca.u16(i * 2) * 2 };
        let (at, end) = (start(glyph), start(glyph + 1));
        if end <= at {
            return Some(());
        }
        let contours = self.glyf.u16(at);
        if contours < 0x8000 {
            if contours > 0 {
                self.sum += self.glyf.u16(at + 8 + contours * 2) as u64 + 1;
            }
            return (self.sum <= super::POINTS as u64).then_some(());
        }
        if depth >= DEPTH {
            return None;
        }
        let mut part = at + 10;
        loop {
            let flags = self.glyf.u16(part);
            self.count += 1;
            if self.count > PARTS {
                return None;
            }
            self.add(self.glyf.u16(part + 2), depth + 1)?;
            part += if flags & 1 != 0 { 8 } else { 6 };
            part += if flags & 8 != 0 {
                2
            } else if flags & 0x40 != 0 {
                4
            } else if flags & 0x80 != 0 {
                8
            } else {
                0
            };
            if flags & 0x20 == 0 {
                return Some(());
            }
        }
    }
}

/// A list of byte ranges in a CFF table.
#[derive(Default)]
struct Index {
    count: usize,
    /// Bytes of one offset.
    size: usize,
    offsets: usize,
}
impl Index {
    /// The list at a place, and the place after it.
    fn read(data: Bytes, at: usize) -> Option<(Self, usize)> {
        let count = data.u16(at);
        if count == 0 {
            return Some((Self::default(), at + 2));
        }
        let index = Self { count, size: usize::from(*data.0.get(at + 2)?), offsets: at + 3 };
        let end = index.start(data, count)?;
        Some((index, end))
    }
    fn start(&self, data: Bytes, i: usize) -> Option<usize> {
        if !(1..=4).contains(&self.size) {
            return None;
        }
        let at = self.offsets + i * self.size;
        let offset = data.0.get(at..at + self.size)?.iter().fold(0usize, |n, &b| n << 8 | usize::from(b));
        Some(self.offsets + (self.count + 1) * self.size - 1 + offset)
    }
    fn get(&self, data: Bytes, i: usize) -> Option<Range<usize>> {
        (i < self.count).then_some(self.start(data, i)?..self.start(data, i + 1)?)
    }
}

pub(super) struct Cff {
    glyphs: Index,
    global: Index,
    /// The own subroutines of each font in the table.
    locals: Vec<Option<Index>>,
    /// Where the table is that says which of these fonts a glyph is from.
    select: Option<usize>,
}
impl Cff {
    fn read(data: Bytes) -> Option<Self> {
        let (_, at) = Index::read(data, usize::from(*data.0.get(2)?))?;
        let (tops, at) = Index::read(data, at)?;
        let (_, at) = Index::read(data, at)?;
        let (global, _) = Index::read(data, at)?;
        let top = dict(data, tops.get(data, 0)?)?;
        let offset = |dict: &HashMap<u16, Vec<i32>>, key, nth: usize| usize::try_from(*dict.get(&key)?.get(nth)?).ok();
        let (glyphs, _) = Index::read(data, offset(&top, 17, 0)?)?;
        let local = |font: &HashMap<u16, Vec<i32>>| {
            let (size, at) = (offset(font, 18, 0)?, offset(font, 18, 1)?);
            let private = dict(data, at..at + size)?;
            Some(Index::read(data, at + offset(&private, 19, 0)?)?.0)
        };
        let Some(fonts) = offset(&top, 0xc24, 0) else {
            return Some(Self { glyphs, global, locals: vec![local(&top)], select: None });
        };
        let (fonts, _) = Index::read(data, fonts)?;
        let locals =
            (0..fonts.count.min(256)).map(|i| Some(local(&dict(data, fonts.get(data, i)?)?))).collect::<Option<_>>()?;
        Some(Self { glyphs, global, locals, select: Some(offset(&top, 0xc25, 0)?) })
    }
    fn font_of(&self, data: Bytes, glyph: usize) -> usize {
        let Some(at) = self.select else { return 0 };
        let byte = |at: usize| data.0.get(at).map_or(usize::MAX, |&b| b.into());
        match byte(at) {
            0 => byte(at + 1 + glyph),
            3 => {
                // The ranges are in order. Find the last that starts at the glyph or before it.
                let (mut low, mut high) = (0, data.u16(at + 1));
                while low < high {
                    let middle = (low + high) / 2;
                    if data.u16(at + 3 + middle * 3) <= glyph { low = middle + 1 } else { high = middle }
                }
                low.checked_sub(1).map_or(usize::MAX, |i| byte(at + 5 + i * 3))
            }
            _ => usize::MAX,
        }
    }
}

/// The numbers of each entry of a dictionary. Two-byte keys start with 0xc. Fractions count as 0.
fn dict(data: Bytes, range: Range<usize>) -> Option<HashMap<u16, Vec<i32>>> {
    let mut bytes = data.0.get(range)?.iter().copied();
    let mut out = HashMap::new();
    let mut numbers = Vec::new();
    while let Some(b) = bytes.next() {
        match b {
            0..=21 => {
                let key = if b == 12 { 0xc00 | u16::from(bytes.next()?) } else { b.into() };
                out.insert(key, std::mem::take(&mut numbers));
            }
            29 => numbers.push(i32::from_be_bytes([bytes.next()?, bytes.next()?, bytes.next()?, bytes.next()?])),
            30 => {
                bytes.find(|b| b & 15 == 15 || b >> 4 == 15)?;
                numbers.push(0);
            }
            _ => numbers.extend(number(b, &mut bytes)?),
        }
    }
    Some(out)
}
/// A whole number as dictionaries and programs write it. `None` in it for a byte that starts none.
fn number(b: u8, bytes: &mut impl Iterator<Item = u8>) -> Option<Option<i32>> {
    let v = i32::from(b);
    Some(Some(match b {
        28 => i16::from_be_bytes([bytes.next()?, bytes.next()?]).into(),
        32..=246 => v - 139,
        247..=250 => (v - 247) * 256 + i32::from(bytes.next()?) + 108,
        251..=254 => -(v - 251) * 256 - i32::from(bytes.next()?) - 108,
        _ => return Some(None),
    }))
}

/// Follows the program of a glyph as far as its length depends on it.
struct Walk<'a> {
    data: Bytes<'a>,
    global: &'a Index,
    local: Option<&'a Index>,
    steps: u64,
    /// Numbers on the stack.
    args: usize,
    stems: usize,
    /// The number on top, if the program names it.
    last: Option<i32>,
}
impl Walk<'_> {
    fn run(&mut self, range: Range<usize>, depth: usize) -> Option<()> {
        if depth > CALLS {
            return None;
        }
        let mut bytes = self.data.0.get(range)?.iter().copied();
        while let Some(b) = bytes.next() {
            self.steps += 1;
            if self.steps > STEPS {
                return None;
            }
            if b == 28 || b >= 32 {
                self.last = number(b, &mut bytes)?;
                if b == 255 {
                    bytes.nth(3)?;
                }
                self.args += 1;
                continue;
            }
            let last = self.last.take();
            match b {
                10 | 29 => {
                    let list = if b == 10 { self.local? } else { self.global };
                    let bias = if list.count < 1240 {
                        107
                    } else if list.count < 33_900 {
                        1131
                    } else {
                        32_768
                    };
                    let index = usize::try_from(last? + bias).ok()?;
                    self.args = self.args.checked_sub(1)?;
                    self.run(list.get(self.data, index)?, depth + 1)?;
                }
                // The end of a glyph inside of a subroutine ends only that.
                11 | 14 => return (b == 11 || self.args <= 1).then_some(()),
                1 | 3 | 18 | 23 => {
                    self.stems += self.args / 2;
                    self.args = 0;
                }
                19 | 20 => {
                    self.stems += self.args / 2;
                    self.args = 0;
                    if self.stems > 0 {
                        bytes.nth(self.stems.div_ceil(8) - 1)?;
                    }
                }
                12 => match bytes.next()? {
                    0 => {}
                    12 => self.args = self.args.checked_sub(1)?,
                    34..=37 => self.args = 0,
                    // What the others calculate could name a subroutine.
                    _ => return None,
                },
                0 | 2 | 4..=9 | 17 | 21 | 22 | 24..=27 | 30 | 31 => self.args = 0,
                _ => return None,
            }
        }
        Some(())
    }
}
