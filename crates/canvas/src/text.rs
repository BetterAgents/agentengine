//! Horizontal text layout and a paged, incremental coverage atlas.
mod bidi;
use super::{geometry::corners, safe, *};
use agentengine_core::{Fault, Result};
pub(crate) use bidi::Writing;
pub use bidi::{Directions, has_rtl};
use freetype::{Library, RenderMode, StrokerLineCap, StrokerLineJoin, face::LoadFlag};
use harfbuzz_rs as hb;
use skrifa::MetadataProvider;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use unicode_linebreak::{BreakClass, BreakOpportunity, break_property, linebreaks};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextOptions {
    /// TextServer line-break bits. Default is mandatory and word boundaries.
    pub breaks: u32,
    /// Zero inherits the viewport's oversampling.
    pub oversampling: f32,
    /// Direction already resolved for one styled span by [Canvas::draw_run].
    pub run_rtl: Option<bool>,
}
impl TextOptions {
    pub const MANDATORY: u32 = 1;
    pub const WORD: u32 = 2;
    pub const GRAPHEME: u32 = 4;
    pub const ADAPTIVE: u32 = 8;
    pub const TRIM_INDENT: u32 = 32;
    pub const TRIM_START: u32 = 64;
    pub const TRIM_END: u32 = 128;
}
impl Default for TextOptions {
    fn default() -> Self {
        Self { breaks: 3, oversampling: 0., run_rtl: None }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub font: Font,
    pub id: u32,
    /// Byte offset in the supplied UTF-8 string.
    pub cluster: usize,
    /// Whether this cluster is read from its right edge.
    pub rtl: bool,
    pub advance: f32,
    pub offset: Vec2,
}
#[derive(Clone, Debug)]
pub struct Line {
    pub bytes: Range<usize>,
    pub glyphs: Range<usize>,
    pub width: f32,
}
/// One glyph as the shaper placed it, in 26.6 pixels.
pub(super) struct Shaped {
    pub id: u32,
    pub cluster: usize,
    pub advance: i32,
    /// The part of `advance` that is the glyph's own width.
    pub nominal: i32,
    pub x: i32,
    pub y: i32,
}
struct Native {
    ft: freetype::Face<Arc<[u8]>>,
    hb: hb::Owned<hb::Font<'static>>,
    adjustments: HashMap<(u16, u32), i32>,
}
/// FreeType and HarfBuzz are written in C, so they read only fonts that the game came with.
enum Face {
    Trusted(Native),
    Untrusted(Box<safe::Face>),
}
/// Many variable fonts begin at their thinnest, and nobody means that who names the file. So this is where the font is on
/// each of its axes at weight 400, or as near as it comes. Nothing if it is there by itself.
fn regular(font: &skrifa::FontRef<'_>) -> Vec<(skrifa::Tag, f32)> {
    let axes = font.axes();
    let all = axes.iter().map(|axis| {
        let by_itself = axis.default_value();
        let weight = 400f32.max(axis.min_value()).min(axis.max_value());
        (axis.tag(), by_itself, if axis.tag() == *b"wght" { weight } else { by_itself })
    });
    let moved = all.clone().any(|(_, by_itself, wanted)| by_itself != wanted);
    all.filter(|_| moved).map(|(tag, _, wanted)| (tag, wanted)).collect()
}
fn ft_error(e: freetype::Error) -> Fault {
    Fault::new(format!("FreeType: {e}")).fix("Check the font file, face index and size")
}
impl Face {
    fn index(&self, ch: char) -> Option<u32> {
        match self {
            Self::Trusted(face) => face.ft.get_char_index(ch as usize),
            Self::Untrusted(face) => face.index(ch),
        }
    }
    fn metrics(&self, size: u16) -> Result<Vec2> {
        let face = match self {
            Self::Trusted(face) => face,
            Self::Untrusted(face) => return Ok(face.metrics(size)),
        };
        face.ft.set_pixel_sizes(0, size as u32).map_err(ft_error)?;
        let m = face.ft.size_metrics().ok_or_else(|| Fault::new("missing font metrics"))?;
        Ok(Vec2::new(m.ascender as f32, -(m.descender as f32)) / 64.)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    level: u32,
    font: Font,
    id: u32,
    size64: u32,
    shift: u8,
    outline: u16,
}
#[derive(Clone, Copy)]
struct Slot {
    page: usize,
    offset: Vec2,
    uv: Rect2,
    size: Vec2,
}
/// A single-channel R8 page. Upload the dirty pixel rectangles before drawing,
/// then clear the list. UVs stay valid when a new page is added.
pub struct Atlas {
    pub level: u32,
    pub side: usize,
    pub pixels: Vec<u8>,
    pub dirty: Vec<Rect2>,
    /// An untrusted font has pages of its own, so that it cannot use up those of the game.
    owner: Option<Font>,
    x: usize,
    y: usize,
    row: usize,
}
pub const ATLAS_SIDE: usize = 1024;
/// Pages of one untrusted font. A texture has at least 256 layers for all pages.
const PAGES: usize = 16;
/// Pages of all untrusted fonts together. A further glyph is a box until some of them go.
pub const UNTRUSTED_PAGES: usize = 64;
/// The longest text that is kept after shaping, in bytes. Rules of untrusted fonts may do more work, and 4,000
/// characters of any script fit into their limit.
const KEPT: usize = 4096;
const KEPT_UNTRUSTED: usize = 16_384;
impl Atlas {
    fn new(level: u32, owner: Option<Font>) -> Self {
        let side = ATLAS_SIDE;
        Self {
            side,
            level,
            pixels: {
                let mut p = vec![0; side * side];
                p[0] = 255;
                p
            },
            dirty: Vec::new(),
            owner,
            x: 3,
            y: 1,
            row: 0,
        }
    }
    /// The untrusted font that it belongs to.
    pub fn owner(&self) -> Option<Font> {
        self.owner
    }
    /// Copy rows of `pitch` bytes, from the last to the first if it is negative.
    fn put(&mut self, pixels: &[u8], w: usize, h: usize, pitch: i32) -> Option<Rect2> {
        if w + 2 > self.side {
            return None;
        }
        if self.x + w + 1 > self.side {
            self.x = 1;
            self.y += self.row;
            self.row = 0;
        }
        if self.y + h + 1 > self.side {
            return None;
        }
        let stride = pitch.unsigned_abs() as usize;
        for i in 0..h {
            let y = if pitch < 0 { h - i - 1 } else { i };
            let dst = (self.y + i) * self.side + self.x;
            self.pixels[dst..dst + w].copy_from_slice(&pixels[stride * y..stride * y + w]);
        }
        let pos = Vec2::new(self.x as f32, self.y as f32);
        let size = Vec2::new(w as f32, h as f32);
        self.dirty.push(Rect2 { position: pos - Vec2::ONE, size: size + Vec2::splat(2.) });
        self.x += w + 2;
        self.row = self.row.max(h + 2);
        Some(Rect2 { position: pos / self.side as f64, size: size / self.side as f64 })
    }
}

type System = Arc<dyn Fn(char, &str) -> Option<(PathBuf, u32)> + Send + Sync>;
const SYMBOLS: Font = Font(0);
/// The system is asked for this letter in place of each Chinese, Japanese or Korean one, so that a text is not made of
/// several fonts, and so that it is asked once and not for thousands of letters.
fn model(ch: char) -> Option<char> {
    match ch {
        '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}' => {
            Some('한')
        }
        '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}' => {
            Some('字')
        }
        _ => None,
    }
}
/// Marks that show nothing by themselves, such as those that join or part letters or choose a variant of the one before.
/// Nobody misses them in a font.
pub fn is_silent(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{fff0}'..='\u{fff8}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
enum Source {
    Trusted(Arc<[u8]>, u32),
    Untrusted(Arc<safe::Opened>),
}
/// Assign IDs once, then clone the book into each worker.
#[derive(Clone, Default)]
pub struct FontBook {
    faces: Vec<Source>,
    system: Option<System>,
}
impl FontBook {
    /// See [`Fonts::system_fallback`].
    pub fn system_fallback(&mut self, f: impl Fn(char, &str) -> Option<(PathBuf, u32)> + Send + Sync + 'static) {
        self.system = Some(Arc::new(f))
    }
    pub fn load(&mut self, path: impl AsRef<Path>, index: u32) -> Result<Font> {
        let bytes = std::fs::read(path.as_ref())
            .map_err(Fault::from)
            .map_err(|e| e.at(path.as_ref().display().to_string(), 0))?;
        self.add(bytes.into(), index)
    }
    pub fn add(&mut self, bytes: Arc<[u8]>, index: u32) -> Result<Font> {
        self.push(Source::Trusted(bytes, index))
    }
    /// Add a font that did not come with the game, such as one of a mod. See [`Fonts::add_untrusted`].
    pub fn add_untrusted(&mut self, bytes: &[u8], index: u32) -> Result<Font> {
        self.push(Source::Untrusted(Arc::new(safe::open(bytes, index)?)))
    }
    fn push(&mut self, source: Source) -> Result<Font> {
        let id = u16::try_from(self.faces.len() + 1).map_err(|_| Fault::new("too many fonts"))?;
        self.faces.push(source);
        Ok(Font(id))
    }
    pub fn build(&self) -> Result<Fonts> {
        let mut f = Fonts::new()?;
        for source in &self.faces {
            match source {
                Source::Trusted(data, index) => f.add(data.clone(), *index)?,
                Source::Untrusted(font) => f.push(Face::Untrusted(Box::new(safe::Face::new(font.clone()))))?,
            };
        }
        f.system = self.system.clone();
        Ok(f)
    }
}
/// A copy without the atlas gutter. Offset is relative to the baseline.
pub struct GlyphBitmap {
    pub coverage: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub offset: Vec2,
    pub advance: f32,
}
pub struct Fonts {
    library: Library,
    faces: Vec<Face>,
    system: Option<System>,
    /// Where each font looks for a letter that it lacks.
    chains: HashMap<Font, Vec<Font>>,
    resolved: HashMap<(Font, char), Font>,
    /// Letters that no font has that somebody added, and whether the system has them.
    lacking: HashMap<(Font, char), bool>,
    /// As HarfBuzz knows it, which never forgets one.
    language: Option<hb::Language>,
    spoken: String,
    edition: u64,
    paths: HashMap<(PathBuf, u32), Font>,
    cache: cache::Shapes,
    generation: u64,
    scale: u32,
    buffer: Option<hb::UnicodeBuffer>,
    shaped: Vec<Shaped>,
    glyphs: Vec<Glyph>,
    lines: Vec<Line>,
    rtl: bool,
    slots: HashMap<Key, Option<Slot>>,
    /// Glyphs of untrusted fonts that cannot be drawn.
    refused: HashMap<Key, Fault>,
    /// Whether somebody tells the start of each picture, and whether a glyph has to wait for a later one.
    counted: bool,
    late: bool,
    pub atlases: Vec<Atlas>,
}
// SAFETY: FreeType's handles are raw pointers, but a library may be used by any thread as long as
// only one at a time does so. `Fonts` owns its library, all faces made from it and the buffer of
// HarfBuzz, hands out none of them, and every use needs the `Fonts` itself. It is not `Sync`.
#[allow(unsafe_code)]
unsafe impl Send for Fonts {}
/// A language of HarfBuzz points into a list that is never changed or freed.
/// The other fields must be able to move by themselves.
const _: () = {
    const fn moves<T: Send>() {}
    moves::<Option<System>>();
    moves::<(HashMap<Font, Vec<Font>>, HashMap<(Font, char), Font>, HashMap<(Font, char), bool>, String)>();
    moves::<HashMap<(PathBuf, u32), Font>>();
    moves::<cache::Shapes>();
    moves::<(safe::Face, Vec<Shaped>)>();
    moves::<(Vec<Glyph>, Vec<Line>)>();
    moves::<(HashMap<Key, Option<Slot>>, HashMap<Key, Fault>, Vec<Atlas>)>();
};
impl Fonts {
    pub fn new() -> Result<Self> {
        let mut fonts = Self {
            library: Library::init().map_err(ft_error)?,
            faces: Vec::new(),
            system: None,
            chains: HashMap::new(),
            resolved: HashMap::new(),
            lacking: HashMap::new(),
            language: None,
            spoken: String::new(),
            edition: 0,
            paths: HashMap::new(),
            cache: cache::Shapes::default(),
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            scale: 0,
            buffer: None,
            shaped: Vec::new(),
            glyphs: Vec::new(),
            lines: Vec::new(),
            rtl: false,
            slots: HashMap::new(),
            refused: HashMap::new(),
            counted: false,
            late: false,
            atlases: Vec::new(),
        };
        fonts.add(Arc::from(include_bytes!("../assets/symbols.ttf").as_slice()), 0)?;
        Ok(fonts)
    }
    pub fn load(&mut self, path: impl AsRef<Path>, index: u32) -> Result<Font> {
        let path = path.as_ref();
        std::fs::read(path)
            .map_err(Fault::from)
            .and_then(|data| self.add(data.into(), index))
            .map_err(|e| e.at(path.display().to_string(), 0))
    }
    /// The bytes are read by C code. Add a font that did not come with the game with [`add_untrusted`](Self::add_untrusted).
    pub fn add(&mut self, data: Arc<[u8]>, index: u32) -> Result<Font> {
        let ft = self.library.new_memory_face2(data.clone(), index as isize).map_err(ft_error)?;
        let read = skrifa::FontRef::from_index(&data, index).ok();
        if read.as_ref().is_some_and(|font| font.charmap().mappings().next().is_none()) {
            return Err(
                Fault::new("the font has no letters that Unicode knows").fix("Export it again with its Unicode codes")
            );
        }
        let place = read.as_ref().map(regular).unwrap_or_default();
        let mut variations = Vec::new();
        if !place.is_empty() {
            ft.set_design_coordinates(&place.iter().map(|(_, at)| *at).collect::<Vec<_>>()).map_err(ft_error)?;
            variations.extend(place.iter().map(|(tag, at)| hb::Variation::new(&tag.to_be_bytes(), *at)));
        }
        let blob = hb::Blob::with_bytes_owned(data, |b| b.as_ref());
        let mut hb = hb::Font::new(hb::Face::new(blob, index));
        hb.set_variations(&variations);
        self.push(Face::Trusted(Native { ft, hb, adjustments: HashMap::new() }))
    }
    /// Add a font that did not come with the game, such as one of a mod. Only safe Rust reads its bytes, within limits
    /// for size, points, pages and work. Behind them it gets boxes or plain letters, and other fonts stay as they are.
    /// Everything else works as with [`add`](Self::add).
    pub fn add_untrusted(&mut self, bytes: &[u8], index: u32) -> Result<Font> {
        self.push(Face::Untrusted(Box::new(safe::Face::new(Arc::new(safe::open(bytes, index)?)))))
    }
    /// Whether an untrusted font has filled all pages that it may have, so that each new glyph of it is a box. Make the
    /// fonts again then, but not for every picture.
    pub fn is_crowded(&self) -> bool {
        let owners = self.atlases.iter().filter_map(Atlas::owner);
        let mut counts = HashMap::new();
        owners.for_each(|owner| *counts.entry(owner).or_insert(0) += 1);
        counts.values().any(|count| *count >= PAGES) || counts.values().sum::<usize>() >= UNTRUSTED_PAGES
    }
    /// How many fonts C code reads, and how many only safe Rust reads.
    pub fn readers(&self) -> [usize; 2] {
        let safe = self.faces.iter().filter(|face| matches!(face, Face::Untrusted(_))).count();
        [self.faces.len() - safe, safe]
    }
    fn push(&mut self, mut face: Face) -> Result<Font> {
        let font = Font(u16::try_from(self.faces.len()).map_err(|_| Fault::new("too many fonts"))?);
        if let Face::Untrusted(face) = &mut face {
            face.set_language(&self.spoken);
        }
        self.faces.push(face);
        self.edition = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        Ok(font)
    }
    /// The language of all texts, such as `ja`, `zh-Hans`, `zh-Hant` or `zh-HK`. Chinese and Japanese share the codes of
    /// letters that they write differently, and a font with both shapes needs to know. So does the system, when it is
    /// asked for a font. Empty: as the font and the system have it by themselves.
    pub fn set_language(&mut self, language: &str) {
        if language == self.spoken {
            return;
        }
        language.clone_into(&mut self.spoken);
        self.rtl = bidi::right_to_left(language);
        self.language = language.parse().ok().filter(|_| !language.is_empty());
        self.untrusted().for_each(|face| face.set_language(language));
        self.forget();
    }
    /// Who knows a file of this computer for a letter that no added font has, in a language as in
    /// [`set_language`](Self::set_language). The file is read by C code.
    pub fn system_fallback(&mut self, f: impl Fn(char, &str) -> Option<(PathBuf, u32)> + Send + Sync + 'static) {
        self.system = Some(Arc::new(f));
        self.forget();
    }
    /// Whether a letter that was asked for is missing in `font` and all that it falls back on. With `Some(true)` another
    /// font of this computer has it, so that it can look different on the next one, and with `Some(false)` it is a box.
    pub fn lacks(&self, font: Font, ch: char) -> Option<bool> {
        self.lacking.get(&(font, ch)).copied()
    }
    /// What was shaped and measured is no longer right.
    fn forget(&mut self) {
        self.resolved.clear();
        self.lacking.clear();
        self.cache = cache::Shapes::default();
        self.edition = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    /// Take the letters that `font` lacks from these, the first one that has it. Only then the system is asked.
    pub fn fall_back(&mut self, font: Font, others: &[Font]) -> Result<()> {
        others.iter().try_for_each(|other| self.face(*other).map(drop))?;
        self.face(font)?;
        self.chains.insert(font, others.to_vec());
        self.forget();
        Ok(())
    }
    /// A number that no other fonts have, and that changes with them. What was measured with another one may be wrong.
    pub fn edition(&self) -> u64 {
        self.edition
    }
    /// A change invalidates every previously uploaded layer and its geometry.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Drop unused scales before a group of canvases is tessellated. Call
    /// explicitly if multiple canvases use different oversampling overrides.
    pub fn begin_frame(&mut self, scale: f32, canvases: &[&Canvas]) {
        let level = quantize(scale);
        let active = |candidate| {
            candidate == level
                || canvases.iter().any(|canvas| {
                    canvas.commands.iter().any(|cmd| match cmd {
                        Draw::Text { options, .. } => {
                            options.oversampling > 0. && quantize(options.oversampling) == candidate
                        }
                        _ => false,
                    })
                })
        };
        self.refused.retain(|key, _| active(key.level));
        if self.atlases.iter().any(|p| !active(p.level)) {
            let mut remap = Vec::with_capacity(self.atlases.len());
            let mut next = 0;
            self.atlases.retain(|page| {
                remap.push(next);
                let keep = active(page.level);
                next += usize::from(keep);
                keep
            });
            self.slots.retain(|key, slot| {
                if !active(key.level) {
                    return false;
                }
                if let Some(glyph) = slot {
                    glyph.page = remap[glyph.page]
                }
                true
            });
            let counted = self.counted;
            for face in self.untrusted() {
                face.empty();
                // Who tells each picture may throw pages away at any of them.
                if !counted {
                    face.refill();
                }
            }
            self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        } else if self.scale != level {
            self.slots.retain(|key, _| active(key.level));
        }
        self.scale = level;
    }
    fn untrusted(&mut self) -> impl Iterator<Item = &mut safe::Face> {
        self.faces.iter_mut().filter_map(|face| match face {
            Face::Untrusted(face) => Some(&mut **face),
            Face::Trusted(_) => None,
        })
    }
    pub(super) fn prepare(&mut self, scale: f32, canvases: &[&Canvas]) {
        if !self.counted {
            self.untrusted().for_each(safe::Face::next_picture);
        }
        if self.scale != quantize(scale) {
            self.begin_frame(scale, canvases)
        }
    }
    /// Start a picture that is made of several canvases. Untrusted fonts may draw a little more for each picture, and
    /// without this every tessellation counts as one.
    pub fn next_picture(&mut self) {
        self.counted = true;
        self.untrusted().for_each(safe::Face::next_picture);
    }
    /// Whether a glyph became a box since the last question only because its font had too much to draw at once. Draw
    /// the text again in a later picture.
    pub fn take_late(&mut self) -> bool {
        std::mem::take(&mut self.late)
    }
    pub fn shape_cache_stats(&self) -> (usize, u64) {
        (self.cache.len(), self.cache.hits)
    }
    fn face(&self, f: Font) -> Result<&Face> {
        self.faces.get(f.0 as usize).ok_or_else(|| Fault::new("unknown canvas font"))
    }
    pub fn get_ascent(&self, f: Font, size: u16) -> Result<f32> {
        Ok(self.face(f)?.metrics(size)?.x)
    }
    pub fn get_descent(&self, f: Font, size: u16) -> Result<f32> {
        Ok(self.face(f)?.metrics(size)?.y)
    }
    pub fn get_height(&self, f: Font, size: u16) -> Result<f32> {
        let m = self.face(f)?.metrics(size)?;
        Ok(m.x + m.y)
    }
    pub fn has_char(&self, f: Font, ch: char) -> Result<bool> {
        Ok(self.face(f)?.index(ch).is_some())
    }
    fn system_face(&mut self, ch: char) -> Option<Font> {
        let like = model(ch).filter(|like| *like != ch).and_then(|like| self.system_file(like));
        like.filter(|font| self.faces[font.0 as usize].index(ch).is_some()).or_else(|| self.system_file(ch))
    }
    fn system_file(&mut self, ch: char) -> Option<Font> {
        let path = (self.system.as_ref()?)(ch, &self.spoken)?;
        let font = if let Some(&f) = self.paths.get(&path) {
            f
        } else {
            // Nobody measured with this font before, so what was measured stays right.
            let edition = self.edition;
            let f = self.load(&path.0, path.1).ok()?;
            self.edition = edition;
            self.paths.insert(path, f);
            f
        };
        self.has_char(font, ch).ok()?.then_some(font)
    }
    fn resolve(&mut self, f: Font, ch: char) -> Font {
        if ch.is_control() || self.faces[f.0 as usize].index(ch).is_some() {
            return f;
        }
        if let Some(&font) = self.resolved.get(&(f, ch)) {
            return font;
        }
        let has = |other: &&Font| self.faces[other.0 as usize].index(ch).is_some();
        let chain = self.chains.get(&f).into_iter().flatten().chain([&SYMBOLS]);
        let own = chain.into_iter().find(has).copied();
        let font = own.unwrap_or_else(|| {
            let system = self.system_face(ch);
            if !ch.is_whitespace() {
                self.lacking.insert((f, ch), system.is_some());
            }
            system.unwrap_or(SYMBOLS)
        });
        self.resolved.insert((f, ch), font);
        font
    }
    fn scalar(&mut self, f: Font, ch: char) -> Result<(Font, u32)> {
        self.face(f)?;
        let font = self.resolve(f, ch);
        let face = self.face(font)?;
        let id = face.index(ch).or_else(|| face.index('□')).unwrap_or(0);
        Ok((font, id))
    }
    pub fn glyph_advance(&mut self, f: Font, ch: char, size: u16) -> Result<f32> {
        let (font, id) = self.scalar(f, ch)?;
        let pixels = match self.face(font)? {
            Face::Trusted(Native { ft, .. }) => {
                ft.set_pixel_sizes(0, size as u32).map_err(ft_error)?;
                ft.load_glyph(id, LoadFlag::TARGET_LIGHT | LoadFlag::NO_BITMAP).map_err(ft_error)?;
                let adv = (ft.glyph().linear_hori_advance() + 512) >> 10;
                adv as f32 / 64.
            }
            Face::Untrusted(face) => face.advance(id, size) as f32 / 64.,
        };
        Ok(if size > 20 { pixels.round() } else { pixels })
    }
    fn run(&mut self, f: Font, s: &str, start: usize, size: u16, mut remainder: f32, writing: Writing) -> Result<f32> {
        match &mut self.faces[f.0 as usize] {
            Face::Trusted(face) => {
                let scale = size as i32 * 64;
                face.hb.set_scale(scale, scale);
                let mut buf = self.buffer.take().unwrap_or_default().add_str(s);
                if let Some(language) = self.language {
                    buf = buf.set_language(language);
                }
                buf = buf.set_direction(if writing.rtl { hb::Direction::Rtl } else { hb::Direction::Ltr });
                if let Some(script) = writing.script {
                    buf = buf.set_script(hb::Tag(u32::from_be_bytes(script.tag().to_be_bytes())));
                }
                let buf = buf.guess_segment_properties();
                let shaped = hb::shape(&face.hb, buf, &[]);
                self.shaped.clear();
                let glyphs = shaped.get_glyph_infos().iter().zip(shaped.get_glyph_positions());
                self.shaped.extend(glyphs.map(|(info, pos)| Shaped {
                    id: info.codepoint,
                    cluster: info.cluster as usize,
                    advance: pos.x_advance,
                    nominal: face.hb.get_glyph_h_advance(info.codepoint),
                    x: pos.x_offset,
                    y: pos.y_offset,
                }));
                self.buffer = Some(shaped.clear());
            }
            Face::Untrusted(face) => face.shape(s, size, writing, &mut self.shaped),
        }
        let face = &mut self.faces[f.0 as usize];

        for pos in &self.shaped {
            let cluster = pos.cluster;
            let ch = s[cluster..].chars().next().unwrap_or_default();
            if ch.is_whitespace() {
                remainder = 0.;
            }
            // hb-ft rounds the FreeType 16.16 linear advance to 26.6 before
            // GPOS. Keep HarfBuzz kerning, replacing only its nominal advance.
            let mut advance = pos.advance as f32 / 64.;
            let mut nominal = pos.nominal;
            let id = match face {
                Face::Trusted(face) if pos.id == 0 && f == SYMBOLS => {
                    let id = face.ft.get_char_index('□' as usize).unwrap_or(0);
                    nominal = face.hb.get_glyph_h_advance(id);
                    advance = nominal as f32 / 64.;
                    id
                }
                _ => pos.id,
            };
            if advance != 0. && id != 0 {
                let correction = match face {
                    Face::Trusted(face) => match face.adjustments.entry((size, id)) {
                        std::collections::hash_map::Entry::Occupied(v) => *v.get(),
                        std::collections::hash_map::Entry::Vacant(v) => {
                            face.ft.set_pixel_sizes(0, size as u32).map_err(ft_error)?;
                            face.ft.load_glyph(id, LoadFlag::NO_HINTING).map_err(ft_error)?;
                            #[allow(clippy::unnecessary_cast, reason = "FT_Fixed is i32 on Windows, i64 on macOS")]
                            let own = ((face.ft.glyph().linear_hori_advance() + 512) >> 10) as i32;
                            *v.insert(own - nominal)
                        }
                    },
                    Face::Untrusted(face) => face.advance(id, size).saturating_sub(nominal),
                };
                advance += correction as f32 / 64.;
            }
            let mut x = pos.x as f32 / 64.;
            if ch.is_control() {
                advance = 0.;
            }
            if size > 20 {
                x = (x + remainder).round();
                let full = advance + remainder;
                advance = full.round();
                remainder = full - advance;
            }
            self.glyphs.push(Glyph {
                font: f,
                id: if ch.is_control() { 0 } else { id },
                cluster: start + cluster,
                rtl: writing.rtl,
                advance,
                offset: Vec2::new(x, (-pos.y as f32 / 64.).round()),
            });
        }
        Ok(remainder)
    }
    /// Glyphs in visual order, leftmost first. Each cluster points into the original UTF-8.
    pub fn shape(&mut self, f: Font, s: &str, size: u16) -> Result<&[Glyph]> {
        self.face(f)?;
        self.glyphs.clear();
        let hash = cache::Shapes::hash(f, size, s);
        if let Some(glyphs) = self.cache.get(hash, f, size, s) {
            self.glyphs.extend_from_slice(glyphs);
            return Ok(&self.glyphs);
        }
        if self.rtl || has_rtl(s) {
            self.visual(f, s, self.directions(s).visual_runs(0..s.len()), size)?;
        } else {
            self.left_to_right(f, s, size)?;
        }
        let kept = if matches!(self.face(f)?, Face::Untrusted(_)) { KEPT_UNTRUSTED } else { KEPT };
        if s.len() <= kept {
            self.cache.insert(hash, f, size, s, &self.glyphs);
        }
        Ok(&self.glyphs)
    }
    fn left_to_right(&mut self, f: Font, s: &str, size: u16) -> Result<()> {
        let mut start = 0;
        let mut font = f;
        let mut script = None;
        let mut remainder = 0.;
        for (i, ch) in s.char_indices() {
            // Script runs restart the rounding accumulator. Common punctuation
            // stays with the preceding script. These faces mix Latin and Greek.
            let strong = if ch.is_alphabetic() { Some(('\u{0370}'..='\u{03ff}').contains(&ch)) } else { None };
            let split = strong.is_some() && script.is_some() && strong != script;
            // A mark counts for the letter before it, and its font knows what to do.
            let next = if is_silent(ch) { font } else { self.resolve(f, ch) };
            if split || font != next {
                if i > start {
                    let rem = self.run(
                        font,
                        &s[start..i],
                        start,
                        size,
                        if font == f { remainder } else { 0. },
                        Writing::default(),
                    )?;
                    if font == f {
                        remainder = rem
                    }
                }
                if split {
                    remainder = 0.;
                }
                start = i;
                font = next;
            }
            script = strong.or(script);
        }
        if start < s.len() {
            self.run(font, &s[start..], start, size, if font == f { remainder } else { 0. }, Writing::default())?;
        }
        Ok(())
    }
    pub fn get_string_size(&mut self, f: Font, s: &str, _align: Align, width: f32, size: u16) -> Result<Vec2> {
        if s.is_empty() {
            return Ok(Vec2::ZERO);
        }
        self.shape(f, s, size)?;
        let mut metrics = self.face(f)?.metrics(size)?;
        for glyph in &self.glyphs {
            if glyph.font != f {
                let m = self.face(glyph.font)?.metrics(size)?;
                metrics.x = metrics.x.max(m.x);
                metrics.y = metrics.y.max(m.y)
            }
        }
        let (_, w) = fit(&self.glyphs, width);
        Ok(Vec2::new(w, metrics.x + metrics.y))
    }
    pub fn get_multiline_string_size(
        &mut self,
        f: Font,
        s: &str,
        _align: Align,
        width: f32,
        size: u16,
        max_lines: i32,
        flags: u32,
    ) -> Result<Vec2> {
        if s.is_empty() {
            return Ok(Vec2::ZERO);
        }
        self.line_breaks(f, s, width, size, flags)?;
        let mut result = Vec2::ZERO;
        let metrics = self.face(f)?.metrics(size)?;
        for line in self.lines.iter().take(usize::try_from(max_lines).unwrap_or(usize::MAX)) {
            let mut m = metrics;
            for g in &self.glyphs[line.glyphs.clone()] {
                if g.font != f {
                    let other = self.face(g.font)?.metrics(size)?;
                    m.x = m.x.max(other.x);
                    m.y = m.y.max(other.y);
                }
            }
            result.x = result.x.max(line.width);
            result.y += m.x + m.y;
        }
        Ok(result)
    }
    /// Lines retain their original byte ranges, including break spaces.
    pub fn line_breaks(&mut self, f: Font, s: &str, width: f32, size: u16, flags: u32) -> Result<&[Line]> {
        self.shape(f, s, size)?;
        self.wrap(f, s, width, size, flags)?;
        Ok(&self.lines)
    }
    fn wrap(&mut self, font: Font, s: &str, width: f32, size: u16, flags: u32) -> Result<()> {
        if flags == 0 || !(self.rtl || has_rtl(s)) {
            self.wrap_logical(s, width, flags);
            return Ok(());
        }
        // Measure logical clusters first. Shape each line anew so contextual forms
        // at the wrap see the ends of their line, with the original paragraph levels.
        self.glyphs.sort_by_key(|glyph| glyph.cluster);
        self.wrap_logical(s, width, flags);
        let paragraph = self.directions(s);
        self.glyphs.clear();
        for i in 0..self.lines.len() {
            let start = self.glyphs.len();
            self.visual(font, s, paragraph.visual_runs(self.lines[i].bytes.clone()), size)?;
            self.lines[i].glyphs = start..self.glyphs.len();
            self.lines[i].width = self.glyphs[start..].iter().map(|g| g.advance).sum::<f32>().ceil();
        }
        Ok(())
    }
    fn wrap_logical(&mut self, s: &str, width: f32, flags: u32) {
        self.lines.clear();
        let glyphs = &self.glyphs;
        let byte = |i: usize| glyphs.get(i).map_or(s.len(), |g| g.cluster);
        let make_line = |range: Range<usize>, w: f32| Line {
            bytes: byte(range.start)..byte(range.end),
            glyphs: range,
            width: w.ceil(),
        };
        let full_width = || glyphs.iter().map(|g| g.advance).sum::<f32>();
        if flags == 0 || glyphs.is_empty() {
            self.lines.push(Line { bytes: 0..s.len(), glyphs: 0..glyphs.len(), width: full_width().ceil() });
            return;
        }
        let mut breaks = linebreaks(s).peekable();
        let mut start = 0;
        let mut advance = 0.;
        let mut last = None;
        let mut word_seen = false;
        let adaptive = flags & TextOptions::ADAPTIVE != 0 && flags & TextOptions::WORD != 0;
        let mut numeric = false;
        let mut indent = 0.;
        let mut line_width = width;
        if flags & TextOptions::TRIM_INDENT != 0 {
            for g in glyphs.iter().take_while(|g| s[g.cluster..].starts_with([' ', '\t'])) {
                if indent + g.advance > width {
                    indent = 0.;
                }
                indent += g.advance;
            }
            indent = indent.min(width * 0.6);
        }
        let mut i = 0;
        while i < glyphs.len() {
            let g = glyphs[i];
            let mut cluster_width = g.advance;
            i += 1;
            while i < glyphs.len() && byte(i) == g.cluster {
                cluster_width += glyphs[i].advance;
                i += 1;
            }
            if line_width > 0.
                && advance + cluster_width > line_width
                && let Some((end, w, digits)) = last
            {
                // The rest of this line is looked at again as the start of the next one. No break of
                // `breaks` is in it, but ADAPTIVE may need the places between its letters.
                self.lines.push(make_line(start..end, w));
                start = end;
                i = end;
                numeric = digits;
                advance = 0.;
                last = None;
                word_seen = false;
                line_width = width - indent;
                continue;
            }
            advance += cluster_width;
            let mut word = false;
            let mut hard = false;
            while let Some(&(at, kind)) = breaks.peek() {
                if at > byte(i) {
                    break;
                }
                breaks.next();
                word = true;
                hard = kind == BreakOpportunity::Mandatory;
            }
            // ICU's numeric expression rule keeps a prefix or postfix attached
            // after a sequence of digits, numeric infixes and slashes (LB25).
            let class = s[g.cluster..].chars().next().map(|c| break_property(c as u32));
            numeric = match class {
                Some(BreakClass::Numeric) => true,
                Some(BreakClass::InfixSeparator | BreakClass::Symbol) => numeric,
                _ => false,
            };
            let next = s[byte(i)..].chars().next().map(|c| break_property(c as u32));
            if numeric && matches!(next, Some(BreakClass::Postfix | BreakClass::Prefix)) {
                word = false;
            }
            // Outside a number a slash does not hold on to the digits after it: "choir/", "207".
            if !numeric && class == Some(BreakClass::Symbol) && next == Some(BreakClass::Numeric) {
                word = true;
            }
            if hard && flags & TextOptions::MANDATORY != 0 {
                self.lines.push(make_line(start..i, advance));
                start = i;
                last = None;
                advance = 0.;
                // `word_seen` stays: only a line that was too long starts to look for a word anew.
                line_width = width - indent;
            } else if word && !hard && flags & TextOptions::WORD != 0 {
                word_seen = true;
                last = Some((i, advance, numeric))
            } else if flags & TextOptions::GRAPHEME != 0 || adaptive && !word_seen {
                last = Some((i, advance, numeric))
            }
        }
        if start < i {
            self.lines.push(make_line(start..i, advance))
        }
        if flags & (16 | TextOptions::TRIM_START | TextOptions::TRIM_END) != 0 {
            let space = |i: usize| s[byte(i)..].starts_with(char::is_whitespace);
            for (i, line) in self.lines.iter_mut().enumerate() {
                let r = &mut line.glyphs;
                if i > 0 && flags & (16 | TextOptions::TRIM_START) != 0 {
                    while r.start + 1 < r.end && space(r.start) {
                        r.start += 1;
                    }
                }
                if flags & (16 | TextOptions::TRIM_END) != 0 {
                    while r.start + 1 < r.end && space(r.end - 1) {
                        r.end -= 1;
                    }
                }
                *line = make_line(r.clone(), glyphs[r.clone()].iter().map(|g| g.advance).sum());
            }
        }
    }
    fn lookup(&mut self, key: Key) -> Result<Option<Slot>> {
        if let Some(slot) = self.slots.get(&key) {
            return Ok(*slot);
        }
        if let Some(fault) = self.refused.get(&key) {
            return Err(fault.clone());
        }
        if key.size64 > 4096 * 64 {
            return Err(Fault::new("glyph exceeds 4096 pixels"));
        }
        let slot = match self.faces.get_mut(key.font.0 as usize).ok_or_else(|| Fault::new("unknown canvas font"))? {
            Face::Trusted(Native { ft: face, .. }) => {
                face.set_char_size(key.size64 as isize, key.size64 as isize, 0, 0).map_err(ft_error)?;
                face.load_glyph(key.id, LoadFlag::TARGET_LIGHT | LoadFlag::NO_BITMAP).map_err(ft_error)?;
                let mut glyph = face.glyph().get_glyph().map_err(ft_error)?;
                if key.shift != 0 {
                    glyph.transform(None, Some(freetype::Vector { x: key.shift.into(), y: 0 })).map_err(ft_error)?
                }
                if key.outline > 0 {
                    let pen = self.library.new_stroker().map_err(ft_error)?;
                    let radius = key.outline as freetype::ffi::FT_Fixed * 16;
                    pen.set(radius, StrokerLineCap::Butt, StrokerLineJoin::Round, 0);
                    glyph = glyph.stroke(&pen).map_err(ft_error)?;
                }
                let ppem = face.size_metrics().map_or(0, |m| m.y_ppem);
                let scale = key.size64 as f64 / (64. * ppem.max(1) as f64);
                let bitmap = glyph.to_bitmap(RenderMode::Normal, None).map_err(ft_error)?;
                let b = bitmap.bitmap();
                let corner = Vec2::new(bitmap.left() as f32, -bitmap.top() as f32);
                place(
                    &mut self.atlases,
                    key.level,
                    None,
                    (b.buffer(), b.width() as usize, b.rows() as usize, b.pitch()),
                    corner,
                    scale,
                )?
            }
            Face::Untrusted(face) => {
                let can_draw = face.can_draw();
                let drawn = face.draw(key.id, key.size64, key.shift, key.outline);
                if can_draw && let Err(fault) = &drawn {
                    // The glyph itself is at fault. Trying it once more would take what the others need.
                    self.refused.insert(key, fault.clone());
                }
                match drawn? {
                    None => None,
                    Some(b) => {
                        let corner = Vec2::new(b.left as f32, b.top as f32);
                        let pixels = (&b.pixels[..], b.width, b.height, b.width as i32);
                        // Without a page for this one, no other gets drawn in vain.
                        place(&mut self.atlases, key.level, Some(key.font), pixels, corner, 1.)
                            .inspect_err(|_| face.stop())?
                    }
                }
            }
        };
        self.slots.insert(key, slot);
        Ok(slot)
    }
    /// A glyph of an untrusted font that cannot be drawn becomes a box, so that it does not take the picture with it.
    fn lookup_or_box(&mut self, key: Key) -> Result<Option<Slot>> {
        if let Some(slot) = self.slots.get(&key) {
            return Ok(*slot);
        }
        let Face::Untrusted(face) = self.face(key.font)? else { return self.lookup(key) };
        let (can_draw, is_late) = (face.can_draw(), face.is_late());
        if !self.refused.contains_key(&key) {
            self.late |= is_late;
            if can_draw && let Ok(slot) = self.lookup(key) {
                return Ok(slot);
            }
        }
        let (font, id) = self.scalar(SYMBOLS, '□')?;
        self.lookup(Key { font, id, ..key })
    }
    /// Return the number of new entries (including whitespace). Repeat
    /// with the same input until this returns less than the budget.
    pub fn warm(&mut self, font: Font, sizes: &[u16], characters: &str, scale: f32, budget: usize) -> Result<usize> {
        self.prepare(scale, &[]);
        let mut added = 0;
        for &size in sizes {
            let size64 = size as u32 * self.scale;
            let steps = subpixels(size64);
            for ch in characters.chars() {
                let (font, id) = self.scalar(font, ch)?;
                for sub in 0..steps {
                    let key = Key { level: self.scale, font, id, size64, shift: sub * (64 / steps), outline: 0 };
                    if !self.slots.contains_key(&key) {
                        if added >= budget {
                            return Ok(added);
                        }
                        self.lookup(key)?;
                        added += 1;
                    }
                }
            }
        }
        Ok(added)
    }
    pub fn glyph_bitmap(&mut self, font: Font, ch: char, size: u16) -> Result<GlyphBitmap> {
        let advance = self.glyph_advance(font, ch, size)?;
        let (font, id) = self.scalar(font, ch)?;
        let mut out = GlyphBitmap { advance, coverage: Vec::new(), width: 0, height: 0, offset: Vec2::ZERO };
        if let Some(slot) = self.lookup(Key { level: 64, font, id, size64: size as u32 * 64, shift: 0, outline: 0 })? {
            let page = &self.atlases[slot.page];
            out.offset = slot.offset + Vec2::ONE;
            out.width = slot.size.x as usize - 2;
            out.height = slot.size.y as usize - 2;
            let pos = slot.uv.position * page.side as f64 + Vec2::ONE;
            for row in 0..out.height {
                let start = (row + pos.y as usize) * page.side + pos.x as usize;
                out.coverage.extend_from_slice(&page.pixels[start..start + out.width]);
            }
        }
        Ok(out)
    }
    pub(super) fn draw(
        &mut self,
        g: &mut Geometry,
        font: Font,
        position: Vec2,
        text: &str,
        align: Align,
        width: f32,
        size: u16,
        color: Color,
        outline: u16,
        mode: TextMode,
        opts: TextOptions,
        scale: f32,
        scissor: Option<Rect2>,
    ) -> Result<()> {
        let max_lines = match mode {
            TextMode::Paragraph { max_lines } => Some(max_lines),
            _ => None,
        };
        if let TextMode::Character(ch) = mode {
            let (font, id) = self.scalar(font, ch)?;
            self.glyphs.clear();
            self.glyphs.push(Glyph { font, id, cluster: 0, rtl: false, advance: 0., offset: Vec2::ZERO });
        } else if let (TextMode::Line, Some(rtl)) = (mode, opts.run_rtl) {
            self.shape_run(font, text, size, rtl)?;
        } else {
            self.shape(font, text, size)?;
        }
        self.wrap(font, text, width, size, if max_lines.is_some() { opts.breaks } else { 0 })?;
        let height = if self.lines.len() > 1 { self.get_height(font, size)? } else { 0. };
        let os = if opts.oversampling > 0. { opts.oversampling } else { scale };
        let os = (os.clamp(0.1, 100.) * 64.).floor() / 64.;
        let size64 = (size as f32 * os * 64.) as u32;
        let steps = subpixels(size64);
        let bias = if steps > 1 { 0.5 / steps as f32 } else { 0. };
        let limit = max_lines.filter(|&n| n >= 0).map_or(self.lines.len(), |n| self.lines.len().min(n as usize));
        for i in 0..limit {
            let range = self.lines[i].glyphs.clone();
            let (count, w) = fit(&self.glyphs[range.clone()], width);
            let mut pen = position;
            pen.y += i as f32 * height;
            if width > 0. {
                pen.x += match align {
                    Align::Center => ((width - w) * 0.5).floor().max(0.),
                    Align::Right => width - w,
                    _ => 0.,
                }
            }
            for k in range.take(count) {
                let glyph = self.glyphs[k];
                let mut pos = pen + glyph.offset;
                pen.x += glyph.advance;
                if glyph.id == 0 {
                    continue;
                }
                pos.x += bias;
                let shift = ((pos.x - pos.x.floor()) * steps as f32).floor() as u8 * (64 / steps);
                if os == 1. {
                    pos.x = pos.x.floor();
                    pos.y = pos.y.floor()
                }
                if let Some(slot) = self.lookup_or_box(Key {
                    level: quantize(os),
                    font: glyph.font,
                    id: glyph.id,
                    size64,
                    shift,
                    outline: (outline as f32 * os) as u16,
                })? {
                    let rect = Rect2 { position: pos + slot.offset / os as f64, size: slot.size / os as f64 };
                    let first = g.indices.len();
                    g.layer = slot.page as u32;
                    g.quad(corners(rect), corners(slot.uv), [color; 4]);
                    g.layer = 0;
                    g.batch(first, Texture::Atlas, scissor, false, None);
                }
            }
        }
        Ok(())
    }
}

/// Put a glyph on a page of its level and owner. `corner` leads from the baseline to its first pixel, and `scale` stretches it.
fn place(
    atlases: &mut Vec<Atlas>,
    level: u32,
    owner: Option<Font>,
    (pixels, width, height, pitch): (&[u8], usize, usize, i32),
    corner: Vec2,
    scale: f64,
) -> Result<Option<Slot>> {
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let last = atlases.iter_mut().enumerate().rev().find(|(_, a)| a.level == level && a.owner == owner);
    let (page, uv) = match last.and_then(|(i, a)| a.put(pixels, width, height, pitch).map(|uv| (i, uv))) {
        Some(slot) => slot,
        None => {
            let own = atlases.iter().filter(|a| a.owner == owner).count();
            let all = atlases.iter().filter(|a| a.owner.is_some()).count();
            if owner.is_some() && (own >= PAGES || all >= UNTRUSTED_PAGES) {
                return Err(Fault::new(format!("the glyphs of this font fill more than {PAGES} pages"))
                    .fix("Draw it smaller, or in fewer sizes and with fewer characters"));
            }
            let mut atlas = Atlas::new(level, owner);
            let uv = atlas.put(pixels, width, height, pitch).ok_or_else(|| Fault::new("glyph too large"))?;
            atlases.push(atlas);
            (atlases.len() - 1, uv)
        }
    };
    // Include the transparent gutter. Bilinear filtering can see
    // those texels when the baseline is fractional in device pixels.
    let texel = Vec2::ONE / atlases[page].side as f64;
    Ok(Some(Slot {
        page,
        uv: Rect2 { position: uv.position - texel, size: uv.size + texel * 2. },
        offset: (corner - Vec2::ONE) * scale,
        size: (Vec2::new(width as f32, height as f32) + Vec2::splat(2.)) * scale,
    }))
}

fn quantize(scale: f32) -> u32 {
    (scale.clamp(0.1, 100.) * 64.) as u32
}
fn subpixels(size64: u32) -> u8 {
    if size64 <= 16 * 64 {
        4
    } else if size64 <= 20 * 64 {
        2
    } else {
        1
    }
}
fn fit(glyphs: &[Glyph], width: f32) -> (usize, f32) {
    let mut total = 0.;
    for (i, g) in glyphs.iter().enumerate() {
        if width >= 0. && total + g.advance > width {
            return (i, total.ceil());
        }
        total += g.advance;
    }
    (glyphs.len(), total.ceil())
}
