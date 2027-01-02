//! Resolve paragraph direction before choosing fonts. A fallback face can split a visual run
//! into several pieces. They too go right to left in an odd embedding level.
use super::{Font, Fonts, hb, is_silent};
use agentengine_core::Result;
use harfrust::{Script, unicode};
use std::ops::Range;
use unicode_bidi::{BidiClass, BidiInfo, Level, ParagraphBidiInfo, bidi_class};

/// Text that can require bidirectional layout even on a left-to-right page.
pub fn has_rtl(text: &str) -> bool {
    use BidiClass::*;
    !text.is_ascii()
        && text.chars().any(|c| {
            c >= '\u{0590}'
                && matches!(bidi_class(c), R | AL | AN | RLE | RLO | LRE | LRO | FSI | RLI | LRI | PDF | PDI)
        })
}

/// The writing system, when given, overrides a language's usual direction, as in `az-Arab`.
pub(super) fn right_to_left(language: &str) -> bool {
    let lower = language.to_ascii_lowercase();
    let mut parts = lower.split(['-', '_']);
    let name = parts.next().unwrap_or_default();
    if let Some(script) = parts.next().filter(|s| s.len() == 4).and_then(|s| s.parse::<hb::Tag>().ok()) {
        return hb::Script::from_iso15924_tag(script).horizontal_direction() == hb::Direction::Rtl;
    }
    matches!(
        name,
        "ar" | "arc" | "ckb" | "dv" | "fa" | "he" | "iw" | "ks" | "nqo" | "ps" | "sd" | "syr" | "ug" | "ur" | "yi"
    )
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Writing {
    pub rtl: bool,
    pub script: Option<Script>,
}

struct Piece {
    bytes: Range<usize>,
    font: Font,
    writing: Writing,
}

impl Fonts {
    /// Direction of the interface language given to [Self::set_language].
    pub fn rtl(&self) -> bool {
        self.rtl
    }

    /// Direction of the first paragraph. An explicit language sets the base. With no language,
    /// the first strong character decides, ignoring any text inside directional isolates.
    pub fn paragraph_rtl(&self, text: &str) -> bool {
        self.rtl || (self.spoken.is_empty() && unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl)
    }

    /// Resolve the full paragraph once before splitting wrapped or styled text.
    pub fn directions<'a>(&self, text: &'a str) -> Directions<'a> {
        let base = match (self.rtl, self.spoken.is_empty()) {
            (true, _) => Some(Level::rtl()),
            (_, false) => Some(Level::ltr()),
            _ => None,
        };
        Directions(BidiInfo::new(text, base))
    }

    /// Measure a span whose direction was resolved by [Directions::visual_runs].
    pub fn shape_run(&mut self, font: Font, text: &str, size: u16, rtl: bool) -> Result<&[super::Glyph]> {
        self.face(font)?;
        self.glyphs.clear();
        self.visual(font, text, [(0..text.len(), rtl)], size)?;
        Ok(&self.glyphs)
    }

    pub(super) fn visual(
        &mut self,
        font: Font,
        text: &str,
        runs: impl IntoIterator<Item = (Range<usize>, bool)>,
        size: u16,
    ) -> Result<()> {
        let mut pieces: Vec<Piece> = Vec::new();
        for (run, rtl) in runs {
            pieces.clear();
            for (i, ch) in text[run.clone()].char_indices() {
                let at = run.start + i;
                let script = match unicode::script(ch as u32) {
                    Script::COMMON | Script::INHERITED | Script::UNKNOWN => None,
                    script => Some(script),
                };
                let previous = pieces.last_mut();
                let current = previous.as_ref().map_or(font, |p| p.font);
                // Keep a combining mark with its base whenever that face can draw both.
                let face = if is_silent(ch) || (bidi_class(ch) == BidiClass::NSM && self.has_char(current, ch)?) {
                    current
                } else {
                    self.resolve(font, ch)
                };
                if let Some(last) = previous
                    && last.font == face
                    && !matches!((last.writing.script, script), (Some(a), Some(b)) if a != b)
                {
                    last.bytes.end += ch.len_utf8();
                    last.writing.script = last.writing.script.or(script);
                } else {
                    pieces.push(Piece { bytes: at..at + ch.len_utf8(), font: face, writing: Writing { rtl, script } });
                }
            }
            if rtl {
                pieces.reverse();
            }
            for piece in &pieces {
                self.run(piece.font, &text[piece.bytes.clone()], piece.bytes.start, size, 0., piece.writing)?;
            }
        }
        Ok(())
    }
}

/// Resolved Unicode embedding levels. Line breaks and style changes retain paragraph context.
pub struct Directions<'a>(BidiInfo<'a>);

impl Directions<'_> {
    /// Leftmost first, with logical byte ranges and a flag for right-to-left runs.
    /// A style change inside an RTL run puts the later span to the left of the earlier one.
    /// An invalid UTF-8 range gives no runs.
    pub fn visual_runs(&self, bytes: Range<usize>) -> Vec<(Range<usize>, bool)> {
        let info = &self.0;
        let mut result = Vec::new();
        if info.text.get(bytes.clone()).is_none() {
            return result;
        }
        let first = info.paragraphs.partition_point(|p| p.range.end <= bytes.start);
        for para in &info.paragraphs[first..] {
            let start = bytes.start.max(para.range.start);
            let end = bytes.end.min(para.range.end);
            if start >= end {
                break;
            }
            // visual_runs copies its input levels. Limit that to one line so that laying out
            // a long paragraph in a narrow column does linear work.
            let line = ParagraphBidiInfo {
                text: &info.text[start..end],
                levels: info.levels[start..end].to_vec(),
                original_classes: info.original_classes[start..end].to_vec(),
                paragraph_level: para.level,
                is_pure_ltr: false,
            };
            let (levels, runs) = line.visual_runs(0..line.text.len());
            for run in runs {
                let rtl = levels[run.start].is_rtl();
                result.push((start + run.start..start + run.end, rtl));
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextOptions;

    #[test]
    fn bidi_base_direction_ignores_isolates_and_follows_the_language() -> Result<()> {
        let mut fonts = Fonts::new()?;
        assert!(!fonts.paragraph_rtl("\u{2067}אב\u{2069} test"));
        assert!(fonts.paragraph_rtl("23 אב abc"));
        fonts.set_language("en");
        assert!(!fonts.paragraph_rtl("23 אב abc"));
        fonts.set_language("ar");
        assert!(fonts.paragraph_rtl("hello"));
        Ok(())
    }

    #[test]
    fn bidi_a_styled_span_inherits_the_direction_before_the_break() -> Result<()> {
        let mut fonts = Fonts::new()?;
        let font = fonts.add(include_bytes!("../../fonts/inter.ttf").as_slice().into(), 0)?;
        fonts.set_language("he");
        let text = "אב ABC 123 גד";
        let paragraph = fonts.directions(text);
        // The space between Latin and European digits travels with the digits.
        // Treated as a fresh paragraph it would move to the opposite side.
        assert_eq!(paragraph.visual_runs(8..12), [(8..12, false)]);
        assert!(paragraph.visual_runs(1..12).is_empty());
        let s = &text[8..12];
        assert_eq!(fonts.shape(font, s, 16)?[0].cluster, 1);
        assert_eq!(fonts.shape_run(font, s, 16, false)?[0].cluster, 0);
        let mut canvas = crate::Canvas::default();
        canvas.draw_run(font, agentengine_core::Vec2::ZERO, s, 16, crate::WHITE, 1, false);
        assert!(matches!(
            canvas.commands[0],
            crate::Draw::Text { options: TextOptions { run_rtl: Some(false), .. }, .. }
        ));
        assert_eq!(canvas.text_options, TextOptions::default());
        Ok(())
    }

    #[test]
    fn bidi_mixed_lines_keep_logical_ranges_and_separate_visual_runs() -> Result<()> {
        let mut fonts = Fonts::new()?;
        let font = fonts.add(include_bytes!("../../fonts/inter.ttf").as_slice().into(), 0)?;
        fonts.set_language("he");
        let s = "אב 12 גד\nדה 34 זח";
        let lines = fonts.line_breaks(font, s, 500., 16, TextOptions::MANDATORY)?.to_vec();
        assert_eq!(lines.len(), 2);
        let visual = |i: usize| {
            fonts.glyphs[lines[i].glyphs.clone()]
                .iter()
                .map(|g| s[g.cluster..].chars().next().unwrap())
                .filter(|c| !c.is_control())
                .collect::<String>()
        };
        assert_eq!(visual(0), "דג 12 בא");
        assert_eq!(visual(1), "חז 34 הד");
        let s = "אב 12 גד 34 דה";
        let lines = fonts.line_breaks(font, s, 42., 16, TextOptions::WORD)?.to_vec();
        assert!(lines.len() > 1);
        assert_eq!(lines.iter().map(|l| &s[l.bytes.clone()]).collect::<String>(), s);
        for line in &lines {
            for glyph in &fonts.glyphs[line.glyphs.clone()] {
                assert!(line.bytes.contains(&glyph.cluster));
            }
        }
        Ok(())
    }
}
