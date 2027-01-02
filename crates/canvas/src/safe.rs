//! A font that comes from a stranger. Its bytes only ever meet safe Rust: skrifa reads and hints the outlines, HarfRust
//! shapes, and the small rasterizer below draws. The results follow FreeType's light hinting and HarfBuzz closely.
mod outlines;
mod rules;

use super::{
    ATLAS_SIDE,
    text::{Shaped, Writing},
};
use agentengine_core::{Fault, Result, Vec2};
use harfrust as hr;
use icu_properties::{CodePointMapData, props::BidiMirroringGlyph};
use outlines::Outlines;
use rules::{Meter, Rules};
use skrifa::{
    DrawMemory, Font, GlyphId, HintOptions, PathSink, RasterTarget, ScalerFont,
    font::{
        glyph::outline::{DrawOptions, PathElement},
        metrics::LineBox,
    },
    outline::autohint::SCRIPT_CLASSES,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};
use unicode_linebreak::{BreakClass, break_property};

/// The largest file, and the largest sum of the tables that are used.
const BYTES: usize = 32 << 20;
/// Of one glyph with all its parts. The most detailed letters in use have 4,000.
const POINTS: usize = 20_000;
/// How far an outline may reach from its origin, in em. The hinter calculates with 32 bits, and a glyph far from its
/// place would fill the pages of the atlas. The widest signs in use reach 6.5.
const REACH: f32 = 8.;
/// Straight lines of one glyph, after its curves are divided and its outline is drawn.
const LINES: usize = 1 << 18;

// Each limit above holds for one glyph, but a text repeats glyphs. So a font also has budgets, which every run and
// every new glyph refill a little. They count work and no time, so that every computer shows the same.
/// Comparisons of the layout rules: at the start, for each run and for each character. A font that needs more gets plain
/// letters from then on.
const RULES: i64 = 1 << 20;
const RUN: i64 = 2048;
const CHARACTER: i64 = 1536;
/// Units of drawing: at the start, for each new glyph and for each picture. A unit is about one point, line or crossed
/// pixel. A font that needs more gets boxes until the next pictures have refilled enough.
const INK: i64 = 5 << 20;
const GLYPH: i64 = 1024;
const PICTURE: i64 = INK / 14;
/// Units of one glyph.
const LARGEST: u64 = 1 << 20;
/// Elements of outlines that are kept, because a small letter is drawn at up to four places between two pixels.
const HINTED: usize = 1 << 16;
/// Units to measure the letters that the hinter compares all others with.
const MEASURE: u64 = 1 << 20;

/// Everything else in the file is never looked at, such as programs, variations, pictures and names.
const TABLES: [&[u8; 4]; 14] = [
    b"CFF ", b"GDEF", b"GPOS", b"GSUB", b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"kern", b"loca",
    b"maxp", b"post",
];

/// Big-endian numbers of a table. Behind its end there are only zeros, as in every reader of fonts.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);
impl Bytes<'_> {
    fn u16(self, at: usize) -> usize {
        u16_at(self.0, at).unwrap_or(0).into()
    }
    fn u32(self, at: usize) -> usize {
        u32_at(self.0, at).unwrap_or(0) as usize
    }
}
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn broken(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("Export the font again as a TTF, or as an OTF with CFF outlines")
}

/// A font that was read and measured once. Each worker makes its own [`Face`] from it.
pub(super) struct Opened {
    font: Font,
    /// The file with the tables that are used.
    data: Arc<Vec<u8>>,
    outlines: Outlines,
    /// Whether the hinter can take all letters that it measures by itself.
    hinted: bool,
    /// `None` if the font only gets plain letters.
    rules: Option<Arc<Rules>>,
}

pub(super) fn open(data: &[u8], index: u32) -> Result<Opened> {
    if data.len() > BYTES {
        return Err(Fault::new(format!("the font has {} MiB and may have {}", data.len() >> 20, BYTES >> 20))
            .fix("Leave out the scripts that the game does not show"));
    }
    let start = match data.get(..4) {
        Some(b"wOFF" | b"wOF2") => return Err(broken("the font is packed for the web")),
        Some(b"ttcf") => {
            let count = u32_at(data, 8).unwrap_or(0);
            let at = (index < count).then(|| u32_at(data, 12 + index as usize * 4)).flatten();
            at.ok_or_else(|| broken(format!("no font {index} in a collection of {count}")))? as usize
        }
        Some([0, 1, 0, 0] | b"OTTO" | b"true") if index == 0 => 0,
        Some([0, 1, 0, 0] | b"OTTO" | b"true") => {
            return Err(Fault::new(format!("no font {index} in a file with one")).fix("Use index 0"));
        }
        _ => return Err(broken("not a TTF or OTF font")),
    };
    let data = Arc::new(pack(data, start)?);
    let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = data.clone();
    let font = Font::new(shared, 0).ok_or_else(|| broken("the list of tables is broken"))?;
    let metrics = font.metrics();
    if metrics.raw_units_per_em != metrics.units_per_em {
        return Err(broken(format!("{} units per em, not 16 to 16384", metrics.raw_units_per_em)));
    }
    if metrics.num_glyphs == 0 || !font.charmap().has_unicode() {
        return Err(broken("no letters that Unicode knows"));
    }
    if font.outline_glyphs().source().is_none() {
        return Err(broken("no outlines that can be read"));
    }
    let table = |tag| table(&data, tag);
    let outlines = if table(b"CFF ").is_empty() {
        Outlines::Glyf { glyf: table(b"glyf"), loca: table(b"loca"), wide: Bytes(&data[table(b"head")]).u16(50) != 0 }
    } else {
        Outlines::cff(&data, table(b"CFF ")).ok_or_else(|| broken("the CFF outlines are broken"))?
    };
    let rules = Rules::read(&data[table(b"GSUB")], &data[table(b"GPOS")], &data[table(b"GDEF")]).map(Arc::new);
    let mut opened = Opened { font, data, outlines, hinted: false, rules };
    opened.hinted = opened.can_be_hinted();
    Ok(opened)
}
/// Where a table is in a file that [`pack`] made.
fn table(data: &[u8], tag: &[u8; 4]) -> Range<usize> {
    let mut records = data[12..].chunks_exact(16).take(Bytes(data).u16(4));
    records.find(|r| &r[..4] == tag).map_or(0..0, |r| {
        let at = Bytes(r).u32(8);
        at..at + Bytes(r).u32(12)
    })
}
/// Pairs of letters are read, but not the programs that some old fonts have in their place.
fn plain_pairs(kern: &[u8]) -> bool {
    let kern = Bytes(kern);
    let apple = kern.u16(0) == 1;
    let (mut at, count) = if apple { (8, kern.u32(4)) } else { (4, kern.u16(2)) };
    count <= 64
        && (0..count).all(|_| {
            let (len, coverage) =
                if apple { (kern.u32(at), kern.u16(at + 4) & 255) } else { (kern.u16(at + 2), kern.u16(at + 4) >> 8) };
            at += len;
            len > 0 && matches!(coverage, 0 | 2 | 3)
        })
}
impl Opened {
    /// What it takes to read an outline, and then its size.
    fn measure(&self, id: GlyphId) -> Result<(u64, Extent)> {
        let failed = |e: String| broken(format!("glyph {id}: {e}"));
        let work = self.outlines.work(&self.data, id.to_u32());
        let work = work.ok_or_else(|| failed(format!("more than {POINTS} points, or too many parts or steps")))?;
        let mut size = Extent::default();
        // A space has an outline without points. One that is missing here is broken.
        let glyph = self.font.outline_glyphs().get(id).ok_or_else(|| failed("no outline that can be read".into()))?;
        glyph.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut size).map_err(|e| failed(e.to_string()))?;
        if size.points > POINTS {
            return Err(failed(format!("more than {POINTS} points")));
        }
        let em = self.font.units_per_em() as f32;
        if size.reach.is_nan() || size.reach > (em * REACH).min(32767.) {
            return Err(failed(format!(
                "its outline reaches {} em from its origin and may reach {REACH}",
                size.reach / em
            )));
        }
        Ok((work, size))
    }
    /// The hinter measures some letters of each script by itself, when it first needs them, and without any limit.
    fn can_be_hinted(&self) -> bool {
        let mut seen = HashSet::new();
        let mut left = MEASURE;
        let texts = SCRIPT_CLASSES.iter().flat_map(|s| {
            let heights = s.blues.iter().map(|blue| (blue.0, false));
            std::iter::once((s.std_chars, true)).chain(heights)
        });
        for (ch, all) in texts.flat_map(|(text, all)| text.chars().map(move |ch| (ch, all))) {
            let Some(id) = self.font.charmap().map_unicode(ch) else { continue };
            if !seen.insert((id, all)) || id.to_u32() >= self.font.num_glyphs() {
                continue;
            }
            let Ok((work, size)) = self.measure(id) else { return false };
            let points = size.points as u64;
            // The width of the stems comes from all edges of a letter, its height only from its points.
            match left.checked_sub(8 + work + if all { hinting(points) } else { points * 2 }) {
                Some(rest) => left = rest,
                None => return false,
            }
        }
        true
    }
}
/// Units to hint an outline of so many points. The hinter compares the edges of a glyph with each other, but gives up
/// if they are very many.
fn hinting(points: u64) -> u64 {
    points * 12 + points.min(2048).pow(2) / 32
}

/// Copy the tables that are used into a file of their own.
fn pack(data: &[u8], start: usize) -> Result<Vec<u8>> {
    let count = start.checked_add(4).and_then(|at| u16_at(data, at)).unwrap_or(0) as usize;
    let list = start + 12;
    let records = data.get(list..list + count * 16).ok_or_else(|| broken("the list of tables is cut off"))?;
    let mut found = Vec::new();
    for tag in TABLES {
        let Some(record) = records.chunks_exact(16).find(|r| &r[..4] == tag) else { continue };
        let name = tag.escape_ascii();
        let (at, len) = (u32_at(record, 8).unwrap_or(0) as usize, u32_at(record, 12).unwrap_or(0) as usize);
        let bytes = at.checked_add(len).and_then(|end| data.get(at..end));
        let bytes = bytes.ok_or_else(|| broken(format!("table {name} reaches past the end of the file")))?;
        if tag != b"kern" || plain_pairs(bytes) {
            found.push((tag, bytes));
        }
    }
    let has = |tag: &[u8; 4]| found.iter().any(|(t, _)| *t == tag);
    let missing = [b"cmap", b"head", b"hhea", b"hmtx", b"maxp"].into_iter().find(|tag| !has(tag));
    if let Some(tag) = missing {
        return Err(broken(format!("table {} is missing", tag.escape_ascii())));
    }
    if !has(b"CFF ") && !(has(b"glyf") && has(b"loca")) {
        return Err(broken("no outlines in glyf or CFF"));
    }
    // Several tables may point to the same bytes.
    if found.iter().map(|(_, b)| b.len()).sum::<usize>() > BYTES {
        return Err(broken(format!("the tables have more than {} MiB", BYTES >> 20)));
    }
    let mut out = if has(b"CFF ") { b"OTTO".to_vec() } else { vec![0, 1, 0, 0] };
    out.extend((found.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut at = 12 + found.len() * 16;
    for (tag, bytes) in &found {
        out.extend(*tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((bytes.len() as u32).to_be_bytes());
        at += bytes.len().next_multiple_of(4);
    }
    for (_, bytes) in found {
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    Ok(out)
}

/// Coverage in rows from the top. `left` and `top` lead from the baseline to the first pixel.
pub(super) struct Bitmap {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub left: i32,
    pub top: i32,
}

pub(super) struct Face {
    opened: Arc<Opened>,
    font: Font,
    /// For the size that was drawn last.
    scaler: Option<(u32, ScalerFont)>,
    /// Outlines by glyph and size, and how many elements they have together.
    hinted: HashMap<(u32, u32), Vec<PathElement>>,
    elements: usize,
    buffer: hr::Buffer,
    language: Option<hr::Language>,
    plans: Vec<hr::ShapePlan>,
    /// `None` once the rules of the font have used up their budget. Then it gets plain letters.
    meter: Option<Arc<Meter>>,
    /// Whether the meter has to watch each run, because no sum holds for all of them.
    watched: bool,
    /// What is left of each budget.
    rules: i64,
    ink: i64,
    /// Whether it has filled its pages.
    full: bool,
}
impl Face {
    pub fn new(opened: Arc<Opened>) -> Self {
        let rules = opened.rules.clone();
        let watched = rules.as_ref().is_some_and(|r| r.open || r.total > CHARACTER);
        let meter = rules.map(|rules| Arc::new(Meter::new(rules)));
        let mut buffer = hr::Buffer::new();
        if watched && let Some(meter) = meter.clone() {
            buffer.set_message_function(Some(Box::new(move |buffer, _, message| meter.allows(buffer, message))));
        }
        let font = opened.font.clone();
        Self {
            opened,
            font,
            scaler: None,
            hinted: HashMap::new(),
            elements: 0,
            buffer,
            language: None,
            plans: Vec::new(),
            meter,
            watched,
            rules: RULES,
            ink: INK,
            full: false,
        }
    }
    /// Its pages are gone.
    pub fn empty(&mut self) {
        self.full = false;
    }
    /// See [`super::Fonts::set_language`].
    pub fn set_language(&mut self, language: &str) {
        self.language = hr::Language::new(language);
        // A plan for another language is not needed again soon.
        self.plans.clear();
    }
    /// It may draw as much as at the start.
    pub fn refill(&mut self) {
        self.ink = INK;
    }
    /// Refill a little for one more picture.
    pub fn next_picture(&mut self) {
        self.ink = (self.ink + PICTURE).min(INK);
    }
    /// Whether it may draw new glyphs now.
    pub fn can_draw(&self) -> bool {
        !self.full && self.ink >= 0
    }
    /// Whether later pictures can have what this one cannot.
    pub fn is_late(&self) -> bool {
        !self.full && self.ink < 0
    }
    /// Draw no new glyphs until its pages are [`empty`](Self::empty).
    pub fn stop(&mut self) {
        self.full = true;
    }
    fn pay(&mut self, id: GlyphId, spent: &mut u64, units: u64) -> Result<()> {
        *spent = spent.saturating_add(units);
        self.ink = self.ink.saturating_sub_unsigned(units.min(LARGEST));
        if *spent > LARGEST { Err(broken(format!("glyph {id}: it takes too long to draw"))) } else { Ok(()) }
    }
    pub fn index(&self, ch: char) -> Option<u32> {
        let id = self.font.charmap().map_unicode(ch)?.to_u32();
        (id < self.font.num_glyphs()).then_some(id)
    }
    /// 26.6 pixels for each font unit in 16.16.
    fn scale(&self, size: u16) -> i64 {
        let em = i64::from(self.font.units_per_em());
        ((i64::from(size) << 22) + em / 2) / em
    }
    /// Ascent and descent in whole pixels.
    pub fn metrics(&self, size: u16) -> Vec2 {
        let m = self.font.metrics();
        let line = |l: Option<LineBox>| l.map(|l| (l.ascender.to_i32(), l.descender.to_i32())).filter(|l| *l != (0, 0));
        let typo = line(m.typo_line);
        let win = m.win_line.map(|l| (l.ascender.to_i32(), l.descender.to_i32()));
        let asked = typo.filter(|_| m.use_typo_metrics);
        let (up, down) = asked.or(line(m.hhea_line)).or(typo).or(win).unwrap_or_default();
        let scale = self.scale(size);
        let pixels = |v: i32| ((i64::from(v) * scale + 0x8000) >> 16) as f32 / 64.;
        Vec2::new(pixels(up).ceil(), -pixels(down).floor())
    }
    /// The width that a glyph asks for, in 26.6 pixels.
    pub fn advance(&self, id: u32, size: u16) -> i32 {
        let units = self.font.glyph_metrics().h_advance_exact(GlyphId::new(id)).to_i32();
        let linear = (i64::from(units) * self.scale(size) + 32) >> 6;
        ((linear + 512) >> 10).clamp(0, i32::MAX.into()) as i32
    }
    pub fn shape(&mut self, text: &str, size: u16, writing: Writing, out: &mut Vec<Shaped>) {
        out.clear();
        if self.meter.is_some() && self.shape_by_rules(text, size, writing, out).is_none() {
            // The rules of the font do too much. Its letters can still stand side by side.
            self.meter = None;
            out.clear();
        }
        if self.meter.is_none() {
            out.extend(text.char_indices().map(|(cluster, ch)| {
                if is_silent(ch) {
                    return Shaped { id: 0, cluster, advance: 0, nominal: 0, x: 0, y: 0 };
                }
                // The exhausted shaper no longer applies Unicode rule L4.
                let mirror = if writing.rtl {
                    CodePointMapData::<BidiMirroringGlyph>::new()
                        .get(ch)
                        .mirroring_glyph
                        .and_then(|other| self.index(other))
                } else {
                    None
                };
                let id = mirror.or_else(|| self.index(ch)).unwrap_or(0);
                Shaped { id, cluster, advance: self.advance(id, size), nominal: self.advance(id, size), x: 0, y: 0 }
            }));
            if writing.rtl {
                out.reverse();
            }
        }
    }
    /// `None` if that takes more than the budget of the font.
    fn shape_by_rules(&mut self, text: &str, size: u16, writing: Writing, out: &mut Vec<Shaped>) -> Option<()> {
        let meter = self.meter.clone()?;
        let count = text.chars().count();
        self.rules = self.rules.saturating_add(RUN + CHARACTER * count as i64).min(RULES + CHARACTER * count as i64);
        self.buffer.clear();
        self.buffer.push_str(text);
        self.buffer.set_language(self.language.clone());
        self.buffer.set_direction(if writing.rtl { hr::Direction::RightToLeft } else { hr::Direction::LeftToRight });
        self.buffer.set_script(writing.script);
        self.buffer.guess_segment_properties();
        let (script, direction) = (self.buffer.script(), self.buffer.direction());
        let key = hr::ShapePlanKey::new(&self.font, script, direction).language(self.language.as_ref());
        let plan = self.plans.iter().position(|p| key.matches(p)).unwrap_or_else(|| {
            self.rules -= meter.rules.plan * 8;
            self.plans.push(hr::ShapePlan::new(&self.font, direction, script, self.language.as_ref(), &[]));
            self.plans.len() - 1
        });
        let silent = if self.watched { text.split(|c| !is_silent(c)).map(|s| s.chars().count()).max() } else { None };
        let syllables = text.chars().filter(|c| matches!(c, '\u{900}'..='\u{dff}' | '\u{1780}'..='\u{17ff}')).count();
        meter.start(
            self.rules.saturating_sub(meter.rules.syllable.saturating_mul(syllables as i64)),
            silent.unwrap_or(0),
        );
        let scaled = hr::ShaperFont::new(&self.font).with_scale(i32::from(size) * 64);
        let options = hr::ShapeOptions::new().plan(Some(&self.plans[plan]));
        let done = hr::shape(&scaled, &mut self.buffer, options).is_ok() && self.buffer.allocation_successful();
        self.rules = meter.left();
        let glyphs = self.buffer.glyph_infos();
        // A picture draws each of them again, so there may not be many more than there are characters.
        if !done || self.rules < 0 || glyphs.len() > count * 4 + 16 {
            return None;
        }
        out.extend(glyphs.iter().zip(self.buffer.glyph_positions()).map(|(info, pos)| Shaped {
            id: info.glyph_id,
            cluster: info.cluster as usize,
            advance: pos.x_advance,
            nominal: scaled.glyph_h_advance(GlyphId::new(info.glyph_id)),
            x: pos.x_offset,
            y: pos.y_offset,
        }));
        Some(())
    }
    /// The outline of a glyph at a size in 1/64 pixels.
    fn outline(&mut self, id: GlyphId, size64: u32, spent: &mut u64) -> Result<&[PathElement]> {
        let key = (id.to_u32(), size64);
        if !self.hinted.contains_key(&key) {
            let (work, size) = self.opened.measure(id)?;
            let points = size.points as u64;
            self.pay(id, spent, work * 2 + if self.opened.hinted { hinting(points) } else { points * 2 })?;
            if self.scaler.as_ref().is_none_or(|(size, _)| *size != size64) {
                let pixels = size64 as f32 / 64.;
                let light = HintOptions::auto().with_target(RasterTarget::Light);
                let scaler = if self.opened.hinted {
                    ScalerFont::hinted(self.font.clone(), pixels, light)
                } else {
                    ScalerFont::force_unhinted(self.font.clone(), Some(pixels))
                };
                self.scaler = Some((size64, scaler));
            }
            let mut elements = Vec::new();
            if let Some(glyph) = self.scaler.as_ref().and_then(|(_, scaler)| scaler.outline(id)) {
                let drawn = glyph.draw(DrawMemory::Scratch, &mut elements);
                drawn.map_err(|e| broken(format!("glyph {id}: {e}")))?;
            }
            let count = elements.len() + 1;
            if self.elements + count > HINTED {
                self.hinted.clear();
                self.elements = 0;
            }
            self.elements += count;
            self.hinted.insert(key, elements);
        }
        Ok(&self.hinted[&key])
    }
    /// Draw a glyph at a size in 1/64 pixels, moved right by `shift` / 64. With `outline`, draw a line of half that many
    /// pixels along its edge.
    pub fn draw(&mut self, id: u32, size64: u32, shift: u8, outline: u16) -> Result<Option<Bitmap>> {
        if !self.can_draw() {
            return Err(Fault::new("the new glyphs of this font take too long to draw, or fill too many pages")
                .fix("Draw it in fewer sizes, or export it again with fewer points"));
        }
        self.ink = (self.ink + GLYPH).min(INK);
        let id = GlyphId::new(id);
        let mut spent = 0;
        let mut path = Path { shift: f32::from(shift) / 64., ..Path::default() };
        for &element in self.outline(id, size64, &mut spent)? {
            match element {
                PathElement::MoveTo { x, y } => path.move_to(x, y),
                PathElement::LineTo { x, y } => path.line_to(x, y),
                PathElement::QuadTo { cx0, cy0, x, y } => path.quad_to(cx0, cy0, x, y),
                PathElement::CurveTo { cx0, cy0, cx1, cy1, x, y } => path.curve_to(cx0, cy0, cx1, cy1, x, y),
                PathElement::Close => path.close(),
            }
        }
        path.close();
        self.pay(id, &mut spent, path.points.len() as u64)?;
        let radius = f64::from(outline) / 4.;
        // Look at the size first. A line along the edge of a huge glyph would be long.
        if path.bounds(radius)?.is_none() {
            return Ok(None);
        }
        if outline > 0 {
            path = path.stroke(radius);
            self.pay(id, &mut spent, path.points.len() as u64)?;
        }
        if path.points.len() > LINES {
            return Err(broken(format!("glyph {id}: more than {LINES} lines")));
        }
        let Some((low, high)) = path.bounds(0.)? else { return Ok(None) };
        let area = (high - low).x as u64 * (high - low).y as u64;
        self.pay(id, &mut spent, path.crossings() + area / 4)?;
        Ok(Some(path.fill(low, high)))
    }
}
/// Marks, and characters without a glyph of their own. Rules may pass over them wherever they stand.
fn is_silent(ch: char) -> bool {
    use BreakClass::*;
    matches!(break_property(ch.into()), CombiningMark | ZeroWidthJoiner | ZeroWidthSpace | WordJoiner)
        || matches!(ch, '\u{ad}' | '\u{115f}'..='\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}')
}

/// The size of an outline in font units.
#[derive(Default)]
struct Extent {
    points: usize,
    /// The largest distance of a coordinate from zero.
    reach: f32,
}
impl Extent {
    fn add(&mut self, coordinates: &[f32]) {
        self.points += coordinates.len() / 2;
        self.reach = coordinates.iter().fold(self.reach, |reach, c| reach.max(c.abs()));
    }
}
impl PathSink for Extent {
    fn move_to(&mut self, x: f32, y: f32) {
        self.add(&[x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.add(&[x, y]);
    }
    fn quad_to(&mut self, bx: f32, by: f32, x: f32, y: f32) {
        self.add(&[bx, by, x, y]);
    }
    fn curve_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32, x: f32, y: f32) {
        self.add(&[bx, by, cx, cy, x, y]);
    }
    fn close(&mut self) {}
}

/// Closed contours of straight lines, in pixels with y down. More than [`LINES`] of them are too many, and nothing is
/// added after that.
#[derive(Default)]
struct Path {
    points: Vec<Vec2>,
    ends: Vec<usize>,
    shift: f32,
}
impl Path {
    fn at(&self, x: f32, y: f32) -> Vec2 {
        Vec2::new(x + self.shift, -y)
    }
    fn last(&self) -> Vec2 {
        self.points.last().copied().unwrap_or(Vec2::ZERO)
    }
    fn curve(&mut self, bend: f64, at: impl Fn(f64) -> Vec2) {
        if self.points.len() > LINES {
            return;
        }
        // A chord is at most 1/50 of a pixel away from its curve.
        let steps = (bend * 12.5).sqrt().ceil().clamp(1., 64.) as usize;
        self.points.extend((1..=steps).map(|i| at(i as f64 / steps as f64)));
    }
    fn contours(&self) -> impl Iterator<Item = &[Vec2]> {
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        starts.zip(&self.ends).map(|(start, &end)| &self.points[start..end])
    }
    /// The band of `radius` on both sides of every contour, with round corners.
    fn stroke(&self, radius: f64) -> Self {
        let mut out = Self::default();
        let mut line = Vec::new();
        for contour in self.contours() {
            line.clear();
            line.extend_from_slice(contour);
            line.dedup();
            while line.len() > 1 && line.first() == line.last() {
                line.pop();
            }
            if line.len() < 2 {
                continue;
            }
            // Once along the contour and once back: each time the band lies on the same hand.
            for _ in 0..2 {
                for i in 0..line.len() {
                    if out.points.len() > LINES {
                        return out;
                    }
                    let (a, b, c) = (line[(i + line.len() - 1) % line.len()], line[i], line[(i + 1) % line.len()]);
                    let (from, to) = ((b - a).normalized(), (c - b).normalized());
                    let side = |v: Vec2| Vec2::new(v.y, -v.x) * radius;
                    let angle = from.angle_to(to);
                    let setback = radius * (1. - from.dot(to)) / from.cross(to).abs().max(1e-9);
                    if angle >= 0. {
                        // The outer side of the bend. Steps of an arc, 1/50 of a pixel close to the circle.
                        let steps = (angle * (radius * 6.25).sqrt()).ceil().max(1.) as usize;
                        let turn = |k: usize| side(from).rotated(angle * k as f64 / steps as f64);
                        out.points.extend((0..=steps).map(|k| b + turn(k)));
                    } else if setback <= (b - a).length().min((c - b).length()) {
                        out.points.push(b + side(from) - from * setback);
                    } else {
                        out.points.extend([b + side(from), b, b + side(to)]);
                    }
                }
                out.close();
                line.reverse();
            }
        }
        out
    }
    /// The corners of the pixels that all points and `radius` around them touch. `None` if they cover nothing.
    fn bounds(&self, radius: f64) -> Result<Option<(Vec2, Vec2)>> {
        let Some(&first) = self.points.first() else { return Ok(None) };
        let (low, high) = self.points.iter().fold((first, first), |(low, high), &p| (low.min(p), high.max(p)));
        let around = Vec2::ONE * radius;
        let (low, high) = ((low - around).floor(), (high + around).ceil());
        let size = high - low;
        if size.x == 0. || size.y == 0. {
            return Ok(None);
        }
        let limit = (ATLAS_SIDE - 4) as f32;
        if !(size.x <= limit && size.y <= limit && low.is_finite()) {
            return Err(Fault::new(format!("a glyph of {} × {} pixels", size.x, size.y))
                .fix(format!("Draw this font smaller: a glyph has at most {limit} × {limit} pixels")));
        }
        Ok(Some((low, high)))
    }
    /// Lines, and the rows and pixels that they cross.
    fn crossings(&self) -> u64 {
        self.contours()
            .map(|contour| {
                let mut from = contour[contour.len() - 1];
                let lines = contour.iter().map(|&to| {
                    let by = to - from;
                    from = to;
                    2 + (by.x.abs() + by.y.abs()) as u64
                });
                lines.sum::<u64>()
            })
            .sum()
    }
    /// The share of each pixel that the contours cover, between these corners.
    fn fill(&self, low: Vec2, high: Vec2) -> Bitmap {
        let size = high - low;
        let (width, height) = (size.x as usize, size.y as usize);
        // Each cell holds how much the coverage changes there against the pixel on its left.
        let stride = width + 2;
        let mut cells = vec![0f32; stride * height];
        for contour in self.contours() {
            let mut from = contour[contour.len() - 1] - low;
            for &to in contour {
                let to = to - low;
                edge(&mut cells, stride, from, to);
                from = to;
            }
        }
        let mut pixels = Vec::with_capacity(width * height);
        for row in cells.chunks_exact(stride) {
            let mut sum = 0.;
            pixels.extend(row[..width].iter().map(|cell| {
                sum += cell;
                (f32::abs(sum) * 256.) as u8
            }));
        }
        Bitmap { pixels, width, height, left: low.x as i32, top: low.y as i32 }
    }
}
impl Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.points.push(self.at(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.points.push(self.at(x, y));
    }
    fn quad_to(&mut self, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, c) = (self.last(), self.at(bx, by), self.at(x, y));
        self.curve((a - b - (b - c)).length(), |t| a.lerp(b, t).lerp(b.lerp(c, t), t));
    }
    fn curve_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32, x: f32, y: f32) {
        let (a, b, c, d) = (self.last(), self.at(bx, by), self.at(cx, cy), self.at(x, y));
        let bend = (a - b - (b - c)).length().max((b - c - (c - d)).length());
        self.curve(bend * 3., |t| a.bezier_interpolate(b, c, d, t));
    }
    fn close(&mut self) {
        if self.points.len() > self.ends.last().copied().unwrap_or(0) {
            self.ends.push(self.points.len());
        }
    }
}

/// Add one line to the cells of every row that it crosses.
fn edge(cells: &mut [f32], stride: usize, a: Vec2, b: Vec2) {
    if a.y == b.y {
        return;
    }
    let (sign, a, b) = if a.y < b.y { (1., a, b) } else { (-1., b, a) };
    let slope = (b.x - a.x) / (b.y - a.y);
    let (least, most) = (a.x.min(b.x), a.x.max(b.x));
    let at = |y: f32| (a.x + (y - a.y) * slope).clamp(least, most);
    for (y, row) in cells.chunks_exact_mut(stride).enumerate().take(b.y.ceil() as usize).skip(a.y as usize) {
        let (top, bottom) = (a.y.max(y as f32), b.y.min(y as f32 + 1.));
        let (from, to) = (at(top), at(bottom));
        let (left, right) = (from.min(to), from.max(to));
        let height = (bottom - top) * sign;
        let first = left as usize;
        let last = (right.ceil() as usize).max(first + 1).min(stride - 1);
        // The part of the row's height that the line has crossed left of `x`, summed up to it.
        let across = if right > left { height / (right - left) } else { 0. };
        let mut before = 0.;
        for x in first..last {
            let end = right.min(x as f32 + 1.);
            let start = left.max(x as f32);
            let crossed = if last == first + 1 { height } else { (end - start) * across };
            // What the line crosses in this pixel covers it only from the line on.
            let middle = (start + end) * 0.5 - x as f32;
            row[x] += before + crossed * (1. - middle);
            before = crossed * middle;
        }
        row[last] += before;
    }
}
