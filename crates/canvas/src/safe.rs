//! A font that comes from a stranger. Its bytes only ever meet safe Rust: skrifa reads and hints the outlines, HarfRust
//! shapes, and the small rasterizer below draws. The results follow FreeType's light hinting and HarfBuzz closely.
use super::{ATLAS_SIDE, text::Shaped};
use agentengine_core::{Fault, Result, Vec2};
use harfrust as hr;
use skrifa::{
    DrawMemory, Font, GlyphId, HintOptions, PathSink, RasterTarget, ScalerFont,
    font::{glyph::outline::DrawOptions, metrics::LineBox},
};

/// The largest file, and the largest sum of the tables that are used.
const BYTES: usize = 32 << 20;
/// Of one glyph with all its parts. Hinting compares the edges with each other, so its time grows with the square.
const POINTS: usize = 20_000;
/// Glyphs that a run may have for each byte of its text.
const GROWTH: usize = 16;
/// Everything else in the file is never looked at, such as programs, variations, pictures and names.
const TABLES: [&[u8; 4]; 14] = [
    b"CFF ", b"GDEF", b"GPOS", b"GSUB", b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"kern", b"loca",
    b"maxp", b"post",
];

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn broken(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("Export the font again as a TTF, or as an OTF with CFF outlines")
}

/// Read a font once. Clones share it, so each worker makes its own [`Face`] from it.
pub(super) fn open(data: &[u8], index: u32) -> Result<Font> {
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
    let packed = pack(data, start)?;
    let font = Font::new(packed, 0).ok_or_else(|| broken("the list of tables is broken"))?;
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
    Ok(font)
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
        found.push((tag, bytes.ok_or_else(|| broken(format!("table {name} reaches past the end of the file")))?));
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
    font: Font,
    /// For the size that was drawn last.
    scaler: Option<(u32, ScalerFont)>,
    buffer: hr::Buffer,
    plans: Vec<hr::ShapePlan>,
}
impl Face {
    pub fn new(font: Font) -> Self {
        Self { font, scaler: None, buffer: hr::Buffer::new(), plans: Vec::new() }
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
        ((linear + 512) >> 10) as i32
    }
    pub fn shape(&mut self, text: &str, size: u16, out: &mut Vec<Shaped>) {
        out.clear();
        self.buffer.clear();
        self.buffer.push_str(text);
        self.buffer.guess_segment_properties();
        let (script, direction) = (self.buffer.script(), self.buffer.direction());
        let key = hr::ShapePlanKey::new(&self.font, script, direction);
        let plan = self.plans.iter().position(|p| key.matches(p)).unwrap_or_else(|| {
            self.plans.push(hr::ShapePlan::new(&self.font, direction, script, None, &[]));
            self.plans.len() - 1
        });
        let scaled = hr::ShaperFont::new(&self.font).with_scale(i32::from(size) * 64);
        let options = hr::ShapeOptions::new().plan(Some(&self.plans[plan]));
        let done = hr::shape(&scaled, &mut self.buffer, options).is_ok() && self.buffer.allocation_successful();
        let glyphs = self.buffer.glyph_infos();
        if !done || glyphs.len() > text.len() * GROWTH {
            // The rules of the font do too much. Its letters can still stand side by side.
            out.extend(text.char_indices().map(|(cluster, ch)| {
                let id = self.index(ch).unwrap_or(0);
                Shaped { id, cluster, advance: self.advance(id, size), nominal: self.advance(id, size), x: 0, y: 0 }
            }));
            return;
        }
        out.extend(glyphs.iter().zip(self.buffer.glyph_positions()).map(|(info, pos)| Shaped {
            id: info.glyph_id,
            cluster: info.cluster as usize,
            advance: pos.x_advance,
            nominal: scaled.glyph_h_advance(GlyphId::new(info.glyph_id)),
            x: pos.x_offset,
            y: pos.y_offset,
        }));
    }
    /// Draw a glyph at a size in 1/64 pixels, moved right by `shift` / 64. With `outline`, draw a line of half that many
    /// pixels along its edge.
    pub fn draw(&mut self, id: u32, size64: u32, shift: u8, outline: u16) -> Result<Option<Bitmap>> {
        let pixels = size64 as f32 / 64.;
        let id = GlyphId::new(id);
        if self.scaler.as_ref().is_none_or(|(size, _)| *size != size64) {
            let light = HintOptions::auto().with_target(RasterTarget::Light);
            self.scaler = Some((size64, ScalerFont::hinted(self.font.clone(), pixels, light)));
        }
        let failed = |e: String| broken(format!("glyph {id}: {e}"));
        let mut size = Count(0);
        // A space has an outline without points. One that is missing here is broken, or its parts are too many.
        let glyph = self.font.outline_glyphs().get(id).ok_or_else(|| failed("no outline that can be read".into()))?;
        glyph.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut size).map_err(|e| failed(e.to_string()))?;
        if size.0 > POINTS {
            return Err(failed(format!("more than {POINTS} points")));
        }
        let Some(glyph) = self.scaler.as_ref().and_then(|(_, scaler)| scaler.outline(id)) else { return Ok(None) };
        let mut path = Path { shift: f32::from(shift) / 64., ..Path::default() };
        glyph.draw(DrawMemory::Scratch, &mut path).map_err(|e| failed(e.to_string()))?;
        path.close();
        if outline > 0 {
            path = path.stroke(f64::from(outline) / 4.);
        }
        path.fill()
    }
}

struct Count(usize);
impl PathSink for Count {
    fn move_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn line_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 2;
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 3;
    }
    fn close(&mut self) {}
}

/// Closed contours of straight lines, in pixels with y down.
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
    /// The share of each pixel that the contours cover.
    fn fill(&self) -> Result<Option<Bitmap>> {
        let Some(&first) = self.points.first() else { return Ok(None) };
        let (low, high) = self.points.iter().fold((first, first), |(low, high), &p| (low.min(p), high.max(p)));
        let (low, size) = (low.floor(), high.ceil() - low.floor());
        if size.x == 0. || size.y == 0. {
            return Ok(None);
        }
        let limit = (ATLAS_SIDE - 4) as f32;
        if !(size.x <= limit && size.y <= limit && low.is_finite()) {
            return Err(Fault::new(format!("a glyph of {} × {} pixels", size.x, size.y))
                .fix(format!("Draw this font smaller: a glyph has at most {limit} × {limit} pixels")));
        }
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
        Ok(Some(Bitmap { pixels, width, height, left: low.x as i32, top: low.y as i32 }))
    }
}
impl PathSink for Path {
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
