//! Text that belongs to the world: names, numbers and signs. For menus use `agentengine-canvas` or a
//! crate for interfaces.
use crate::{Blend, Lighting};
use agentengine_canvas::{Align, Canvas, Font, Fonts, Tessellator, TextOptions, UNTRUSTED_PAGES};
use agentengine_core::{Color, Fault, Result, Transform2D, Vec2};
use agentengine_reflect::{Component, Reflect, closest};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

/// Text at the place of the entity. It is sharp at every zoom.
///
/// ```
/// # use agentengine_sprite::*; use agentengine_core::*; use agentengine_world::*;
/// # let mut world = World::new();
/// let sign = world.spawn("sign");
/// let text = Text2::new("Press E", 0.5).outline(Color::BLACK, 0.05).layer(10);
/// world.with(sign, Transform2::at(Vec2::new(4., 2.))).with(sign, text);
/// ```
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
#[component(name = "text2")]
pub struct Text2 {
    /// Lines end at `\n`.
    pub text: String,
    /// The size of the font in units of the world. A capital letter is about 0.7 of it high.
    #[reflect(min = 0)]
    pub size: f32,
    pub color: Color,
    /// The name of a font from `Art::add_font`. Empty: Inter, which is always there.
    pub font: String,
    pub align: TextAlign,
    /// The point of the text that is at the place of the entity, from the lower left (0) to the upper
    /// right (1).
    pub pivot: Vec2,
    /// Longer lines are broken between words. In units of the world, and 0 does not break them.
    #[reflect(min = 0)]
    pub wrap: f32,
    /// A line of this colour around the letters, so that they can be read before everything.
    pub outline: Color,
    /// In units of the world. 0 is no line.
    #[reflect(min = 0)]
    pub outline_width: f32,
    /// A higher layer is in front, from -32768 to 32767.
    pub layer: i32,
    /// Within the layer, higher is in front. Of two that are equal, text is in front of everything.
    pub order: f32,
    /// What is lower in the picture is in front, for a view from above.
    pub by_y: bool,
    pub blend: Blend,
    /// Not lit by lamps without a change, so that it can be read in the dark.
    pub lighting: Lighting,
    pub visible: bool,
}

/// Where the lines of a text are, if it has several.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

impl Default for Text2 {
    fn default() -> Self {
        Self {
            text: String::new(),
            size: 0.5,
            color: Color::WHITE,
            font: String::new(),
            align: TextAlign::Center,
            pivot: Vec2::new(0.5, 0.5),
            wrap: 0.,
            outline: Color::BLACK,
            outline_width: 0.,
            layer: 0,
            order: 0.,
            by_y: false,
            blend: Blend::Normal,
            lighting: Lighting::Unlit,
            visible: true,
        }
    }
}

impl Text2 {
    /// The size is in units of the world.
    pub fn new(text: impl Into<String>, size: f32) -> Self {
        Self { text: text.into(), size, ..Self::default() }
    }
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }
    /// From the lower left (0) to the upper right (1).
    pub fn pivot(mut self, x: f32, y: f32) -> Self {
        self.pivot = Vec2::new(x, y);
        self
    }
    pub fn outline(mut self, color: Color, width: f32) -> Self {
        self.outline = color;
        self.outline_width = width;
        self
    }
    pub fn layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }
}

/// The lines are broken as with this size, so that they are the same at every zoom.
const MEASURE: u16 = 64;
/// More pages than this are not kept for sizes that nobody may see again.
const PAGES: usize = 8;
/// Pages of untrusted fonts, beyond one for each of them or when there is no room for more, go only after so many
/// pictures. Otherwise one of them could have all letters drawn again for every picture.
const KEPT: u32 = 600;

/// A letter in the picture of a text, in its pixels from the upper left.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Letter {
    pub place: [f32; 2],
    pub size: [f32; 2],
    /// x, y, width and height in the page.
    pub cut: [u16; 4],
    pub page: u32,
    pub outline: bool,
}

/// A text for one size in pixels.
pub(crate) struct Written {
    pub letters: Vec<Letter>,
    pub size: Vec2,
    /// The size of the font in pixels.
    pub pixels: f32,
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: String,
    font: u16,
    pixels: u16,
    outline: u16,
    align: u8,
    wrap: u32,
}

/// The fonts, and the letters that were drawn from them.
#[derive(Default)]
pub(crate) struct Lettering {
    fonts: Option<Fonts>,
    names: BTreeMap<String, Font>,
    known: HashMap<Key, Arc<Written>>,
    pen: Tessellator,
    canvas: Canvas,
    /// Which parts of which pages were written, since `round`.
    log: Vec<(usize, [u32; 4])>,
    round: Round,
    /// Pictures since then.
    pictures: u32,
}

/// A number that no other pages have, so that a renderer sees when it gets those of another `Art`.
struct Round(u32);

impl Default for Round {
    fn default() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Lettering {
    fn fonts(&mut self) -> Result<&mut Fonts> {
        if self.fonts.is_none() {
            let mut fonts = Fonts::new()?;
            let inter: &[u8] = include_bytes!("../../canvas/fonts/inter.ttf");
            self.names.insert(String::new(), fonts.add(inter.into(), 0)?);
            // Letters are asked for in pixels, so there is only this scale.
            fonts.begin_frame(1., &[]);
            fonts.next_picture();
            self.fonts = Some(fonts);
        }
        Ok(self.fonts.as_mut().expect("it was just made"))
    }
    pub fn add(&mut self, name: &str, font: impl FnOnce(&mut Fonts) -> Result<Font>) -> Result<()> {
        let font = font(self.fonts()?).map_err(|fault| fault.at(name, 0))?;
        self.names.insert(name.to_owned(), font);
        self.known.clear();
        Ok(())
    }
    pub fn readers(&self) -> [usize; 2] {
        self.fonts.as_ref().map_or([0; 2], Fonts::readers)
    }
    pub fn boxes(&self, name: &str, text: &str) -> String {
        let Some(fonts) = &self.fonts else { return String::new() };
        let font = self.names.get(name).or(self.names.get("")).copied().unwrap_or(Font(0));
        let has = |ch| [font, Font(0)].iter().any(|font| fonts.has_char(*font, ch).unwrap_or(false));
        let shows = |ch: char| !ch.is_whitespace() && !ch.is_control() && !agentengine_canvas::is_silent(ch);
        text.chars().filter(|ch| shows(*ch) && !has(*ch)).collect()
    }
    /// What is wrong with a font name.
    pub fn problem(&mut self, name: &str) -> Option<String> {
        if name.is_empty() || self.names.contains_key(name) {
            return None;
        }
        let known = self.names.keys().map(String::as_str).filter(|name| !name.is_empty());
        Some(format!("there is no font `{name}`; {}", closest(name, known)))
    }

    /// Before the texts of a picture. Letters from before may go.
    pub fn begin(&mut self) {
        self.pictures = self.pictures.saturating_add(1);
        let Some(fonts) = &mut self.fonts else { return };
        fonts.next_picture();
        let owned = fonts.atlases.iter().filter_map(|page| page.owner());
        let (untrusted, owners) = (owned.clone().count(), owned.collect::<HashSet<_>>().len());
        let is_full = untrusted - owners > PAGES || untrusted >= UNTRUSTED_PAGES;
        if fonts.atlases.len() - untrusted > PAGES || is_full && self.pictures > KEPT {
            // Another scale throws the pages of the first away.
            fonts.begin_frame(2., &[]);
            fonts.begin_frame(1., &[]);
            self.known.clear();
            self.log.clear();
            self.round = Round::default();
            self.pictures = 0;
        }
        if self.known.len() > 4096 {
            self.known.clear();
        }
    }
    /// Changes when all pages start again, together with the parts that were written since then.
    pub fn written(&self) -> (u32, &[(usize, [u32; 4])]) {
        (self.round.0, &self.log)
    }
    pub fn pages(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.fonts.as_ref().map_or(&[][..], |fonts| &fonts.atlases[..]).iter().map(|page| &page.pixels[..])
    }

    /// `scale` is how many pixels one unit of the text is.
    pub fn write(&mut self, text: &Text2, scale: f32) -> Result<Arc<Written>> {
        let exact = text.size * scale;
        let step = match exact {
            ..32. => 1.,
            ..64. => 2.,
            ..128. => 4.,
            _ => 8.,
        };
        // When the zoom changes, not every picture shall have letters of its own.
        let pixels = ((exact / step).round() * step).clamp(4., 256.) as u16;
        self.fonts()?;
        let font = self.names.get(&text.font).or(self.names.get("")).copied().unwrap_or(Font(0));
        let around = text.outline_width / text.size.max(1e-6) * f32::from(pixels);
        let outline = if text.outline_width > 0. { around.round().clamp(1., 64.) as u16 } else { 0 };
        let wrap = if text.wrap > 0. { text.wrap / text.size.max(1e-6) * f32::from(MEASURE) } else { -1. };
        let align = text.align as u8;
        let key = Key { text: text.text.clone(), font: font.0, pixels, outline, align, wrap: wrap.to_bits() };
        if let Some(known) = self.known.get(&key) {
            return Ok(known.clone());
        }
        let written = Arc::new(self.draw(text, font, pixels, outline, wrap)?);
        // A box that stands for a letter for a while is not kept.
        if !self.fonts()?.take_late() {
            self.known.insert(key, written.clone());
        }
        Ok(written)
    }

    fn draw(&mut self, text: &Text2, font: Font, pixels: u16, outline: u16, wrap: f32) -> Result<Written> {
        let fonts = self.fonts.as_mut().ok_or_else(|| Fault::new("there are no fonts"))?;
        let flags = TextOptions::MANDATORY | TextOptions::WORD;
        let lines = fonts.line_breaks(font, &text.text, wrap, MEASURE, flags)?.iter().map(|line| line.bytes.clone());
        let lines: Vec<&str> = lines.collect::<Vec<_>>().into_iter().map(|line| text.text[line].trim_end()).collect();
        let (height, ascent) = (fonts.get_height(font, pixels)?, fonts.get_ascent(font, pixels)?);
        let mut widths = Vec::new();
        for line in &lines {
            widths.push(fonts.get_string_size(font, line, Align::Left, -1., pixels)?.x);
        }
        let width = widths.iter().copied().fold(0., f32::max);
        let size = Vec2::new(width, height * lines.len() as f32);
        self.canvas.clear();
        // The lines around all letters first, so that they never cover a letter.
        for around in [outline, 0].into_iter().take(if outline > 0 { 2 } else { 1 }) {
            for (i, (line, own)) in lines.iter().zip(&widths).enumerate() {
                let left = match text.align {
                    TextAlign::Left => 0.,
                    TextAlign::Center => ((width - own) * 0.5).floor(),
                    TextAlign::Right => width - own,
                };
                let place = Vec2::new(left, (ascent + i as f32 * height).round());
                let mark = if around > 0 { Color::BLACK } else { Color::WHITE };
                if around > 0 {
                    self.canvas.draw_string_outline(font, place, line, Align::Left, -1., pixels, around, mark);
                } else {
                    self.canvas.draw_string(font, place, line, Align::Left, -1., pixels, mark);
                }
            }
        }
        let drawn = self.pen.tessellate(&self.canvas, Transform2D::IDENTITY, Some(&mut *fonts))?;
        let side = agentengine_canvas::ATLAS_SIDE as f32;
        let letters = drawn.vertices.as_chunks::<4>().0.iter().map(|[first, _, last, _]| {
            let (place, size, uv) = (first.position, last.position - first.position, last.uv - first.uv);
            Letter {
                place: [place.x, place.y],
                size: [size.x, size.y],
                cut: [first.uv.x, first.uv.y, uv.x, uv.y].map(|v| (v * side).round() as u16),
                page: first.layer,
                outline: first.color.r < 0.5,
            }
        });
        let letters = letters.collect();
        for (page, atlas) in fonts.atlases.iter_mut().enumerate() {
            for part in atlas.dirty.drain(..) {
                let [x, y, w, h] =
                    [part.position.x, part.position.y, part.size.x, part.size.y].map(|v| v.max(0.) as u32);
                self.log.push((page, [x, y, w.min(side as u32 - x), h.min(side as u32 - y)]));
            }
        }
        Ok(Written { letters, size, pixels: pixels.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Range;

    /// The bundled font with the same comb for these glyphs, and a square for all others.
    fn decorative(points: u16, combs: Range<usize>) -> Vec<u8> {
        let mut font = include_bytes!("../../canvas/fonts/space-grotesk.ttf").to_vec();
        let find = |font: &[u8], tag: &[u8; 4]| {
            let record = (12..).step_by(16).find(|&at| &font[at..at + 4] == tag).unwrap();
            (record, u32::from_be_bytes(font[record + 8..record + 12].try_into().unwrap()) as usize)
        };
        let words = |all: &[i16]| all.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<_>>();
        let count = usize::from(points);
        let mut comb = [words(&[1, 0, 0, 1000, 1000, points as i16 - 1, 0]), vec![1; count]].concat();
        comb.extend((0..count).flat_map(|i| [20i16, 0, -20, 0][i / 100 % 2 * 2 + i % 2].to_be_bytes()));
        comb.extend((0..count).flat_map(|i| [0i16, 700, 0, -700][i % 4].to_be_bytes()));
        let square = [words(&[1, 0, 0, 700, 700, 3, 0]), vec![1; 4], words(&[0, 0, 700, 0, 0, 700, 0, -700])].concat();
        // Glyph 0 is the comb, and the others only point there.
        let same = words(&[-1, 0, 0, 1000, 1000, 2, 0, 0]);
        let mut starts = vec![0, comb.len() as u32];
        let mut glyphs = comb;
        let count = find(&font, b"maxp").1 + 4;
        for glyph in 1..u16::from_be_bytes([font[count], font[count + 1]]) {
            glyphs.extend(if combs.contains(&glyph.into()) { &same } else { &square });
            starts.push(glyphs.len() as u32);
        }
        let format = find(&font, b"head").1 + 50;
        font[format..format + 2].copy_from_slice(&[0, 1]);
        for (tag, table) in [(b"glyf", glyphs), (b"loca", starts.iter().flat_map(|at| at.to_be_bytes()).collect())] {
            let (record, place) = (find(&font, tag).0, [font.len(), table.len()]);
            font[record + 8..record + 16].copy_from_slice(&place.map(|n| (n as u32).to_be_bytes()).concat());
            font.extend(table);
        }
        font
    }

    fn boxes(letters: &Lettering, written: &Written) -> usize {
        let pages = &letters.fonts.as_ref().unwrap().atlases;
        written.letters.iter().filter(|letter| pages[letter.page as usize].owner().is_none()).count()
    }

    #[test]
    fn letters_that_are_never_drawn_do_not_hold_up_the_others() {
        let mut letters = Lettering::default();
        // The glyphs of A to F take too long, each for itself.
        letters.add("combs", |fonts| fonts.add_untrusted(&decorative(18_000, 4..10), 0)).unwrap();
        let text = Text2 { font: "combs".into(), ..Text2::new("ABCDEFGHI", 1.) };
        for _ in 0..60 {
            letters.begin();
            letters.write(&text, 256.).unwrap();
        }
        let written = letters.write(&text, 256.).unwrap();
        assert_eq!((written.letters.len(), boxes(&letters, &written)), (9, 6));
        assert!(Arc::ptr_eq(&written, &letters.write(&text, 256.).unwrap()));
    }

    #[test]
    fn many_fonts_of_mods_do_not_have_all_letters_drawn_again() {
        let mut letters = Lettering::default();
        for i in 0..=PAGES {
            let font = include_bytes!("../../canvas/fonts/space-grotesk.ttf");
            letters.add(&i.to_string(), |fonts| fonts.add_untrusted(font, 0)).unwrap();
            letters.write(&Text2 { font: i.to_string(), ..Text2::new("a", 1.) }, 32.).unwrap();
        }
        let round = letters.written().0;
        (0..=KEPT).for_each(|_| letters.begin());
        assert_eq!((letters.pages().len(), letters.written().0), (PAGES + 1, round));
    }

    #[test]
    fn a_font_of_a_mod_gets_a_page_after_others_have_had_them_all() {
        let mut letters = Lettering::default();
        let text = |i: usize| Text2 { font: i.to_string(), ..Text2::new("a", 1.) };
        for i in 0..=UNTRUSTED_PAGES {
            let font = include_bytes!("../../canvas/fonts/space-grotesk.ttf");
            letters.add(&i.to_string(), |fonts| fonts.add_untrusted(font, 0)).unwrap();
            letters.begin();
            letters.write(&text(i), 32.).unwrap();
        }
        let last = letters.write(&text(UNTRUSTED_PAGES), 32.).unwrap();
        assert_eq!(boxes(&letters, &last), 1);
        (0..=KEPT).for_each(|_| letters.begin());
        let last = letters.write(&text(UNTRUSTED_PAGES), 32.).unwrap();
        assert_eq!(boxes(&letters, &last), 0);
    }

    #[test]
    fn letters_that_take_long_come_later_and_do_not_push_the_others_out() {
        let mut letters = Lettering::default();
        letters.add("combs", |fonts| fonts.add_untrusted(&decorative(2000, 0..usize::MAX), 0)).unwrap();
        let text = |words: String, size| Text2 { font: "combs".into(), ..Text2::new(words, size) };
        let all: String = ('A'..='Z').chain('a'..='z').collect();
        letters.begin();
        let first = letters.write(&text(all.clone(), 1.), 256.).unwrap();
        let few = boxes(&letters, &first);
        assert!((10..52).contains(&few), "{few}");
        // Many texts in one picture get no more of it than one.
        for i in 0..200 {
            letters.write(&text(format!("{i}{all}"), 1.), 256.).unwrap();
        }
        let same = letters.write(&text(all.clone(), 1.), 256.).unwrap();
        assert!(boxes(&letters, &same) + 10 > few);
        for _ in 0..60 {
            letters.begin();
            letters.write(&text(all.clone(), 1.), 256.).unwrap();
        }
        let whole = letters.write(&text(all.clone(), 1.), 256.).unwrap();
        assert_eq!((whole.letters.len(), boxes(&letters, &whole)), (52, 0));
        assert!(Arc::ptr_eq(&whole, &letters.write(&text(all.clone(), 1.), 256.).unwrap()));

        // The letters of the game stay although the others fill their pages.
        let round = letters.written().0;
        letters.pictures = 0;
        for i in 0..KEPT {
            letters.begin();
            letters.write(&text(all.clone(), 1. - (i % 30) as f32 / 32.), 256.).unwrap();
        }
        assert!(letters.pages().len() > PAGES + 1);
        assert_eq!(letters.written().0, round);
        letters.begin();
        assert_ne!(letters.written().0, round);
        assert!(letters.pages().len() <= 1);
    }

    #[test]
    fn lines_do_not_depend_on_the_zoom() {
        let mut letters = Lettering::default();
        let text = Text2 { wrap: 4., ..Text2::new("The quick brown fox jumps over the lazy dog\nand on", 1.) };
        let ratio = |written: &Written| f64::from(written.size.y / written.pixels);
        let small = letters.write(&text, 11.).unwrap();
        let large = letters.write(&text, 93.).unwrap();
        assert_eq!((small.pixels, large.pixels), (11., 92.));
        // The same number of lines: at 1.2 times the font size, a line more would be seen.
        assert!((ratio(&small) - ratio(&large)).abs() < 1., "{} {}", ratio(&small), ratio(&large));
        assert!(large.size.x() < 4.2 * 92., "{:?}", large.size);
        let visible = text.text.chars().filter(|c| !c.is_whitespace()).count();
        assert_eq!((small.letters.len(), large.letters.len()), (visible, visible));
    }

    #[test]
    fn letters_are_drawn_once() {
        let mut letters = Lettering::default();
        let text = Text2::new("aaa", 1.).outline(Color::BLACK, 0.1);
        let written = letters.write(&text, 32.).unwrap();
        assert_eq!(
            written.letters.iter().map(|l| l.outline).collect::<Vec<_>>(),
            [true, true, true, false, false, false]
        );
        let (_, log) = letters.written();
        assert_eq!(log.len(), 2);
        assert!(Arc::ptr_eq(&written, &letters.write(&text, 32.).unwrap()));
        assert!(letters.problem("intr").is_some() && letters.problem("").is_none());
        // Endless new sizes do not fill the memory.
        for i in 0..400 {
            letters.begin();
            letters.write(&Text2::new("WM@%", 1. + i as f32 * 0.02), 32.).unwrap();
        }
        assert!(letters.pages().len() <= PAGES + 1);
    }
}
