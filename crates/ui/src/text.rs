//! Measuring and breaking text. Texts rarely change from frame to frame, so the results are kept.
use crate::edit::Row;
use agentengine_canvas::{Align, Canvas, Directions, Font, Fonts, Glyph, TextOptions, has_rtl};
use agentengine_core::{Color, Result, Vec2};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    ops::Range,
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;

/// The fonts of an interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Faces {
    pub body: Font,
    pub heading: Font,
}
impl Faces {
    /// Inter and Space Grotesk, which are part of the engine. Both have the SIL Open Font License 1.1.
    pub fn bundled(fonts: &mut Fonts) -> Result<Self> {
        let body = include_bytes!("../../canvas/fonts/inter.ttf").as_slice();
        let heading = include_bytes!("../../canvas/fonts/space-grotesk.ttf").as_slice();
        Ok(Self { body: fonts.add(Arc::from(body), 0)?, heading: fonts.add(Arc::from(heading), 0)? })
    }
}

/// For keys that are hashes already.
#[derive(Default)]
pub(crate) struct Ready(u64);
impl Hasher for Ready {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        self.0 = hash(self.0, bytes);
    }
    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }
}
pub(crate) type Map<T> = HashMap<u64, T, BuildHasherDefault<Ready>>;

/// The same on every computer and in every run.
pub(crate) fn hash(start: u64, bytes: &[u8]) -> u64 {
    let mut state = start ^ 0x9e37_79b9_7f4a_7c15 ^ (bytes.len() as u64);
    let (words, rest) = bytes.as_chunks::<8>();
    let mut mix = |word: u64| {
        let wide = u128::from(state ^ word) * 0xd6e8_feb8_6659_fd93_u128;
        state = (wide as u64) ^ ((wide >> 64) as u64);
    };
    words.iter().for_each(|word| mix(u64::from_le_bytes(*word)));
    let mut last = [0; 8];
    last[..rest.len()].copy_from_slice(rest);
    mix(u64::from_le_bytes(last) ^ 0xa076_1d64_78bd_642f);
    mix(start);
    state
}

/// Lines as byte ranges, with their widths.
pub(crate) type Lines = Arc<[(Range<u32>, f32)]>;

#[derive(Default)]
pub(crate) struct Measure {
    widths: Map<f32>,
    lines: Map<Lines>,
    /// Ascent and descent.
    metrics: Vec<(Font, u16, [f32; 2])>,
    /// Of the fonts that all this was measured with.
    edition: u64,
}

fn key(font: Font, size: u16, text: &str) -> u64 {
    hash(u64::from(font.0) << 32 | u64::from(size), text.as_bytes())
}

impl Measure {
    /// Forget everything when much has gathered, for example by a text field, or when there are other fonts.
    pub fn trim(&mut self, fonts: &Fonts) {
        if self.edition != fonts.edition() {
            *self = Self { edition: fonts.edition(), ..Self::default() };
        }
        if self.widths.len() > 16384 {
            self.widths.clear();
        }
        if self.lines.len() > 2048 {
            self.lines.clear();
        }
    }

    pub fn width(&mut self, fonts: &mut Fonts, font: Font, size: u16, text: &str) -> Result<f32> {
        if text.is_empty() {
            return Ok(0.);
        }
        let key = key(font, size, text);
        if let Some(width) = self.widths.get(&key) {
            return Ok(*width);
        }
        let width = fonts.get_string_size(font, text, Align::Left, -1., size)?.x;
        self.widths.insert(key, width);
        Ok(width)
    }

    pub fn metrics(&mut self, fonts: &Fonts, font: Font, size: u16) -> Result<[f32; 2]> {
        if let Some((_, _, metrics)) = self.metrics.iter().find(|(f, s, _)| (*f, *s) == (font, size)) {
            return Ok(*metrics);
        }
        let metrics = [fonts.get_ascent(font, size)?, fonts.get_descent(font, size)?];
        self.metrics.push((font, size, metrics));
        Ok(metrics)
    }
    pub fn height(&mut self, fonts: &Fonts, font: Font, size: u16) -> Result<f32> {
        self.metrics(fonts, font, size).map(|[up, down]| up + down)
    }

    /// Break text at words. With a width of 1 every word is a line of its own.
    pub fn lines(&mut self, fonts: &mut Fonts, font: Font, size: u16, text: &str, width: f32) -> Result<Lines> {
        let key = hash(key(font, size, text), &width.to_bits().to_le_bytes());
        if let Some(lines) = self.lines.get(&key) {
            return Ok(lines.clone());
        }
        let trim = if width > 1. { TextOptions::TRIM_END } else { 0 };
        let flags = TextOptions::MANDATORY | TextOptions::WORD | TextOptions::ADAPTIVE | trim;
        let lines: Lines = fonts
            .line_breaks(
                font,
                text,
                width.max(1.),
                size,
                if width > 1. { flags } else { flags & !TextOptions::ADAPTIVE },
            )?
            .iter()
            .map(|line| (line.bytes.start as u32..line.bytes.end as u32, line.width))
            .collect();
        self.lines.insert(key, lines.clone());
        Ok(lines)
    }

    /// The start of `text` that fits with an ellipsis behind it. `None` if all of it fits.
    pub fn cut(&mut self, fonts: &mut Fonts, font: Font, size: u16, text: &str, width: f32) -> Result<Option<usize>> {
        // Rounding to device pixels can take half a pixel away.
        if self.width(fonts, font, size, text)? <= width + 1. {
            return Ok(None);
        }
        if fonts.rtl() || has_rtl(text) {
            // Work in logical order, and shape the actual prefix. Joining and bidi
            // context can change when an ellipsis takes the place of the rest.
            let ends: Vec<_> = boundaries(text).collect();
            let (mut low, mut high) = (0, ends.len());
            while low + 1 < high {
                let mid = (low + high) / 2;
                let shown = format!("{}…", text[..ends[mid]].trim_end());
                if self.width(fonts, font, size, &shown)? <= width {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            return Ok(Some(text[..ends[low]].trim_end().len()));
        }
        let room = width - self.width(fonts, font, size, "…")?;
        let mut used = 0.;
        for glyph in fonts.shape(font, text, size)? {
            used += glyph.advance;
            if used > room {
                return Ok(Some(text[..glyph.cluster].trim_end().len()));
            }
        }
        Ok(Some(text.len()))
    }

    /// Keep logical byte offsets for edits and the visual edges for hit testing.
    pub fn row(
        &mut self,
        fonts: &mut Fonts,
        font: Font,
        size: u16,
        text: &str,
        start: u32,
        width: f32,
        paragraph: Option<(&Directions<'_>, bool)>,
    ) -> Result<Row> {
        let rtl = fonts.rtl();
        let mut row = if let Some((paragraph, base)) = paragraph {
            let from = start as usize;
            let mut runs = Vec::new();
            let mut glyphs = Vec::new();
            let mut x = 0.;
            for (bytes, backwards) in paragraph.visual_runs(from..from + text.len()) {
                let local = bytes.start - from..bytes.end - from;
                runs.push((bytes, x, backwards));
                for mut glyph in fonts.shape_run(font, &text[local.clone()], size, backwards)?.iter().copied() {
                    glyph.cluster += local.start;
                    x += glyph.advance;
                    glyphs.push(glyph);
                }
            }
            let mut row = directional_row(text, &glyphs, base);
            row.runs = runs;
            row
        } else if rtl || has_rtl(text) {
            let base = fonts.paragraph_rtl(text);
            directional_row(text, fonts.shape(font, text, size)?, base)
        } else {
            let stops = self.stops(fonts, font, size, text)?;
            Row { width: stops.last().map_or(0., |p| p.1), stops, ..Row::default() }
        };
        if rtl {
            row.left = (width - row.width - 2.).max(0.);
        }
        for (at, x) in &mut row.stops {
            *at += start;
            *x += row.left;
        }
        Ok(row)
    }

    /// Where the cursor can stand in one line: byte offsets with their distance from the start.
    pub fn stops(&mut self, fonts: &mut Fonts, font: Font, size: u16, text: &str) -> Result<Vec<(u32, f32)>> {
        let mut stops = Vec::with_capacity(text.len() + 1);
        let mut x = 0.;
        for glyph in fonts.shape(font, text, size)? {
            if stops.last().is_none_or(|(at, _)| *at < glyph.cluster as u32) {
                stops.push((glyph.cluster as u32, x));
            }
            x += glyph.advance;
        }
        if stops.is_empty() {
            stops.push((0, 0.));
        }
        if !text.is_empty() {
            stops.push((text.len() as u32, x));
        }
        // A ligature covers several letters: give each a part of it.
        let mut whole = Vec::with_capacity(stops.len());
        for pair in stops.windows(2) {
            let [(from, left), (to, right)] = [pair[0], pair[1]];
            let inner: Vec<u32> = boundaries(&text[from as usize..to as usize]).map(|at| from + at as u32).collect();
            let share = (right - left) / inner.len().max(1) as f32;
            whole.extend(inner.iter().enumerate().map(|(i, at)| (*at, left + share * i as f32)));
        }
        whole.extend(stops.last().copied());
        Ok(whole)
    }
}

/// Group glyphs by logical grapheme start. One ligature can span several graphemes,
/// and a grapheme (for instance, a letter with marks) can contain several glyphs.
pub(crate) fn directional_row(text: &str, glyphs: &[Glyph], rtl: bool) -> Row {
    let mut stops: Vec<_> = boundaries(text).map(|at| (at as u32, 0.)).collect();
    let mut cells: Vec<Option<(f32, f32, bool)>> = vec![None; stops.len()];
    let mut width = 0.;
    for glyph in glyphs {
        let start = stops.partition_point(|&(at, _)| at as usize <= glyph.cluster).saturating_sub(1);
        if let Some(cell) = cells.get_mut(start) {
            let edges = cell.get_or_insert((width, width, glyph.rtl));
            edges.1 += glyph.advance;
        }
        width += glyph.advance;
    }
    let mut spans = Vec::with_capacity(stops.len());
    let mut i = 0;
    while i < cells.len() {
        let (left, right, backwards) = cells[i].unwrap_or((0., 0., rtl));
        let mut end = i + 1;
        while end < cells.len() && cells[end].is_none() {
            end += 1;
        }
        let (start, finish) = if backwards { (right, left) } else { (left, right) };
        let step = (finish - start) / (end - i) as f32;
        for at in 0..end - i {
            spans.push((start + at as f32 * step, start + (at + 1) as f32 * step));
        }
        i = end;
    }
    // A boundary between runs has two possible positions. Use the one from
    // the paragraph direction for the caret, both edges for selection.
    let mixed = spans.iter().any(|(a, b)| a > b) && spans.iter().any(|(a, b)| a < b);
    for (i, (_, x)) in stops.iter_mut().enumerate() {
        let (a, b) = spans[i];
        *x = if !mixed || (a > b) == rtl {
            a
        } else if i == 0 {
            if rtl { width } else { 0. }
        } else {
            spans[i - 1].1
        };
    }
    let end = match spans.last() {
        Some(&(a, b)) if mixed && (a > b) != rtl => {
            if rtl {
                0.
            } else {
                width
            }
        }
        Some(&(_, b)) => b,
        None => 0.,
    };
    stops.push((text.len() as u32, end));
    Row { stops, spans, width, ..Row::default() }
}

/// Where letters start, as a reader sees them: marks, joined emoji and flags stay together.
pub(crate) fn boundaries(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.grapheme_indices(true).map(|(at, _)| at)
}

/// Text with an optional thickening and a dark edge. `at` is the start of the baseline.
pub(crate) fn draw(
    canvas: &mut Canvas,
    font: Font,
    size: u16,
    at: Vec2,
    text: &str,
    color: Color,
    strong: bool,
    edge: bool,
) {
    draw_span(canvas, font, size, at, text, color, strong, edge, None);
}

pub(crate) fn draw_span(
    canvas: &mut Canvas,
    font: Font,
    size: u16,
    at: Vec2,
    text: &str,
    color: Color,
    strong: bool,
    edge: bool,
    rtl: Option<bool>,
) {
    let mut paint = |at, color, outline| match rtl {
        Some(rtl) => canvas.draw_run(font, at, text, size, color, outline, rtl),
        None if outline > 0 => canvas.draw_string_outline(font, at, text, Align::Left, -1., size, outline, color),
        None => canvas.draw_string(font, at, text, Align::Left, -1., size, color),
    };
    if edge {
        let dark = Color { r: 0., g: 0., b: 0., a: 0.5 * color.a };
        paint(at + Vec2::new(0., 1.), dark, 8);
    }
    if strong {
        // An outline of a sixteenth of the size is about the next heavier weight.
        paint(at, color, (size / 16).max(1));
    }
    paint(at, color, 0);
}

/// A part of a path from a label: `New Game!` becomes `new-game`.
pub(crate) fn slug(out: &mut String, label: &str) {
    let start = out.len();
    let mut gap = false;
    for c in label.chars() {
        if c.is_alphanumeric() || matches!(c, '_' | '.') {
            if gap && out.len() > start {
                out.push('-');
            }
            gap = false;
            out.extend(c.to_lowercase());
        } else if c != '\'' && c != '’' {
            gap = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_become_names_that_can_be_typed() {
        for (label, name) in [("New Game!", "new-game"), ("  Don't ", "dont"), ("Größe (cm)", "größe-cm"), ("…", "")]
        {
            let mut out = String::new();
            slug(&mut out, label);
            assert_eq!(out, name);
        }
    }

    #[test]
    fn marks_and_joined_signs_are_one_letter() {
        assert_eq!(boundaries("e\u{301}a").collect::<Vec<_>>(), [0, 3]);
        assert_eq!(boundaries("👩‍🚀x").collect::<Vec<_>>(), [0, 11]);
        assert_eq!(boundaries("🇩🇪🇫🇷").collect::<Vec<_>>(), [0, 8]);
    }

    fn glyph(cluster: usize, rtl: bool) -> Glyph {
        Glyph { font: Font(0), id: 1, cluster, advance: 10., offset: Vec2::ZERO, rtl }
    }

    #[test]
    fn arabic_ligature_and_vowels_are_graphemes_for_the_editor() {
        // Lam with dagger alef and alef share one ligature. The following letter is at the left.
        let row = directional_row("لٰاب", &[glyph(6, true), glyph(0, true)], true);
        assert_eq!(row.stops, [(0, 20.), (4, 15.), (6, 10.), (8, 0.)]);
    }

    #[test]
    fn mixed_selection_has_two_pieces_and_arrows_are_visual() {
        use crate::edit::{Edit, Op, Step};
        let mut text = "אב12ג".to_owned();
        let glyphs = [glyph(6, true), glyph(4, false), glyph(5, false), glyph(2, true), glyph(0, true)];
        let row = directional_row(&text, &glyphs, true);
        assert_eq!(row.selection(2..5), [(10., 20.), (30., 40.)]);
        let mut edit = Edit::default();
        edit.rows.push(row);
        assert_eq!(edit.at(Vec2::new(40., 0.)), 2);
        assert_eq!(edit.place(5).x, 20.);
        edit.apply(&mut text, Op::Move(Step::Left, false), false, &|_| true);
        assert_eq!(edit.cursor, 2);
        edit.apply(&mut text, Op::Remove(Step::Left), false, &|_| true);
        assert_eq!(text, "ב12ג");
    }

    #[test]
    fn hashes_differ_by_length_and_start() {
        assert_ne!(hash(1, b"ab"), hash(1, b"ab\0"));
        assert_ne!(hash(1, b"ab"), hash(2, b"ab"));
        assert_ne!(hash(0, b""), hash(1, b""));
    }
}
