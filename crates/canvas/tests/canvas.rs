use agentengine_canvas::*;
use agentengine_core::{Color, Rect2, Result, Transform2D, Vec2};
use std::{path::Path, sync::Arc};
fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect2 {
    Rect2 { position: Vec2::new(x, y), size: Vec2::new(w, h) }
}
fn fonts() -> Result<(Fonts, Font)> {
    let mut fonts = Fonts::new()?;
    let face = fonts.load(Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/inter.ttf"), 0)?;
    Ok((fonts, face))
}

#[test]
fn fractional_keep_floors_then_centers() {
    assert_eq!(canvas_transform(1600, 900), Transform2D::IDENTITY);
    let t = canvas_transform(2501, 1350);
    assert_eq!(t.x, Vec2::new(1.5, 0.));
    assert_eq!(t.origin, Vec2::new(51., 0.));
    let t = canvas_transform(1000, 1000);
    assert_eq!(t.y.y, 562. / 900.);
    assert_eq!(t.origin, Vec2::new(0., 219.));
}

#[test]
fn defaults_and_variable_length_commands_survive_reuse() {
    let mut c = Canvas::default();
    let p = [Vec2::ZERO, Vec2::ONE];
    draw!(c, draw_line(p[0], p[1], WHITE));
    draw!(c, draw_multiline(&p, WHITE, 3.));
    draw!(c, draw_rect(Rect2::default(), WHITE));
    draw!(c, draw_string(Font(0), Vec2::ZERO, "Δv"));
    assert!(matches!(c.commands[0], Draw::Line { width: -1., antialiased: false, .. }));
    assert!(matches!(c.commands[1], Draw::Polyline { separate: true, width: 3., antialiased: false, .. }));
    assert!(matches!(c.commands[2], Draw::Rect { filled: true, .. }));
    assert!(matches!(c.commands[3], Draw::Text { size: 16, align: Align::Left, .. }));
    assert_eq!(c.points, p);
    assert_eq!(c.strings, "Δv");
    let capacity = (c.points.capacity(), c.commands.capacity(), c.strings.capacity());
    c.clear();
    assert!(c.commands.is_empty() && c.points.is_empty() && c.colors.is_empty() && c.strings.is_empty());
    assert_eq!(capacity, (c.points.capacity(), c.commands.capacity(), c.strings.capacity()));
}

#[test]
fn transform_replaces_and_scissor_stays_in_canvas_space() -> Result<()> {
    let mut c = Canvas::default();
    draw!(c, draw_set_transform(Vec2::splat(20.)));
    draw!(c, draw_set_transform(Vec2::ONE));
    c.clip(Some(rect(2., 2., 2., 2.)));
    let half = Color { a: 0.5, ..WHITE };
    draw!(c, draw_rect(rect(0., 0., 3., 3.), half));
    draw!(c, draw_rect(rect(3., 3., -1., -1.), WHITE));
    c.clip(None);
    draw!(c, draw_rect(rect(-1., -1., 1., 1.), WHITE));
    let mut t = Tessellator::default();
    let g = t.tessellate(&c, Transform2D::IDENTITY, None)?;
    assert_eq!(g.batches.len(), 2);
    assert_eq!(g.batches[0].indices, 0..12);
    let mut rgba = [0; 5 * 5 * 4];
    rasterize(g, 5, 5, &mut rgba, &[], |_| None)?;
    for y in 0..5 {
        for x in 0..5 {
            let expected = match (x, y) {
                (0, 0) | (3, 3) => 255,
                (2..=3, 2..=3) => 128,
                _ => 0,
            };
            assert_eq!(rgba[(5 * y + x) * 4 + 3], expected)
        }
    }
    Ok(())
}

#[test]
fn texture_region_tiling_and_negative_width() -> Result<()> {
    let image = Image::new("strip", 2, 1);
    let mut c = Canvas::default();
    draw!(c, draw_texture_rect(&image, rect(0., 0., 4., 1.), true));
    draw!(c, draw_texture_rect_region(&image, rect(0., 1., 4., 1.), rect(1., 0., 1., 1.)));
    draw!(c, draw_texture_rect(&image, rect(0., 2., -2., 1.), false));
    let mut t = Tessellator::default();
    let g = t.tessellate(&c, Transform2D::IDENTITY, None)?;
    let mut rgba = [0; 4 * 3 * 4];
    let texels = [255, 0, 0, 255, 0, 255, 0, 255];
    rasterize(g, 4, 3, &mut rgba, &[], |id| {
        assert_eq!(id, &image);
        Some(Pixels { width: 2, height: 1, rgba: &texels })
    })?;
    assert_eq!(&rgba[..8], &texels);
    assert_eq!(&rgba[8..16], &texels);
    assert!(rgba[16..32].as_chunks::<4>().0.iter().all(|p| p == &[0, 255, 0, 255]));
    assert_eq!(&rgba[32..40], &[0, 255, 0, 255, 255, 0, 0, 255]);
    Ok(())
}

#[test]
fn concave_polygon_preserves_area_in_both_windings() -> Result<()> {
    let v = Vec2::new;
    let mut p = [v(0., 0.), v(3., 0.), v(3., 1.), v(1., 1.), v(1., 3.), v(0., 3.)];
    let mut c = Canvas::default();
    let mut t = Tessellator::default();
    for _ in 0..2 {
        c.clear();
        draw!(c, draw_colored_polygon(&p, WHITE));
        let g = t.tessellate(&c, Transform2D::IDENTITY, None)?;
        assert_eq!(g.indices.len(), 12);
        let mut rgba = [0; 36];
        rasterize(g, 3, 3, &mut rgba, &[], |_| None)?;
        assert_eq!(rgba.iter().filter(|&&x| x == 255).count(), 20);
        p.reverse();
    }
    Ok(())
}

#[test]
fn shared_mesh_and_primitive_use_one_batch() -> Result<()> {
    let mut p = Canvas::default();
    let points = [Vec2::ZERO, Vec2::new(1., 0.), Vec2::ONE];
    let mesh = Arc::new(Mesh {
        vertices: points.iter().map(|&position| Vertex { position, color: WHITE, ..Default::default() }).collect(),
        indices: vec![0, 1, 2],
    });
    draw!(p, draw_mesh(&mesh, None));
    draw!(p, draw_primitive(&points, &[WHITE], &[]));
    let mut t = Tessellator::default();
    let g = t.tessellate(&p, Transform2D::IDENTITY, None)?;
    assert_eq!(g.batches.len(), 1);
    assert_eq!(g.vertices[..3], g.vertices[3..]);
    assert_eq!(g.indices, [0, 1, 2, 3, 4, 5]);
    Ok(())
}

#[test]
fn feather_and_repeated_points_produce_finite_geometry() -> Result<()> {
    let mut c = Canvas::default();
    let v = Vec2::new;
    let p = [v(0., 0.), v(0., 0.), v(8., 0.), v(0., 0.), v(8., 8.)];
    c.draw_polyline(&p, WHITE, 1.7, true);
    c.draw_circle(Vec2::ZERO, 2., WHITE, false, 5., true);
    c.draw_style_box(
        &StyleBox { border_width: [3., 5., 8., 0.], radius: [24.; 4], ..Default::default() },
        rect(0., 0., 4., 4.),
    );
    let mut t = Tessellator::default();
    let g = t.tessellate(&c, Transform2D::IDENTITY, None)?;
    assert!(g.vertices.iter().all(|v| v.position.is_finite()));
    assert!(g.vertices.iter().any(|v| v.color.a == 0.));
    assert!(g.indices.iter().all(|&i| (i as usize) < g.vertices.len()));
    Ok(())
}

#[test]
fn shaping_kerning_clipping() -> Result<()> {
    let (mut f, font) = fonts()?;
    let w = f.get_string_size(font, "AV", Align::Left, -1., 16)?.x;
    assert!(w < f.glyph_advance(font, 'A', 16)? + f.glyph_advance(font, 'V', 16)?);
    let exact = f.get_string_size(font, "AV Fleet", Align::Left, w, 16)?;
    assert_eq!(exact.x, w);
    assert_eq!(exact.y, f.get_height(font, 16)?);
    assert_eq!(f.get_string_size(font, "", Align::Left, -1., 16)?, Vec2::ZERO);
    Ok(())
}

#[test]
fn breaks_keep_byte_ranges_and_numeric_punctuation() -> Result<()> {
    let (mut f, font) = fonts()?;
    let text = "Δv\nOrbit";
    let lines = f.line_breaks(font, text, -1., 16, 3)?;
    assert_eq!(&text[lines[0].bytes.clone()], "Δv\n");
    assert_eq!(&text[lines[1].bytes.clone()], "Orbit");
    let text = "123.:/+-%";
    let lines = f.line_breaks(font, text, 1., 16, 3)?;
    assert_eq!(&text[lines[0].bytes.clone()], "123.:/+-");
    let word = "Outpost";
    assert_eq!(f.line_breaks(font, word, 2., 16, 3)?.len(), 1);
    assert_eq!(f.line_breaks(font, word, 2., 16, 3 | TextOptions::ADAPTIVE)?.len(), word.len());
    Ok(())
}

#[test]
fn glyph_updates_are_incremental_and_scale_specific() -> Result<()> {
    let (mut f, font) = fonts()?;
    let mut c = Canvas::default();
    draw!(c, draw_char(font, Vec2::ZERO, 'A'));
    draw!(c, draw_char(font, Vec2::new(20., 0.), 'A'));
    let mut t = Tessellator::default();
    let g = t.tessellate(&c, Transform2D::IDENTITY, Some(&mut f))?;
    assert_eq!(g.batches.len(), 1);
    assert_eq!(g.vertices.len(), 8);
    assert_eq!(f.atlases[0].dirty.len(), 1);
    f.atlases[0].dirty.clear();
    t.tessellate(&c, Transform2D::IDENTITY, Some(&mut f))?;
    assert!(f.atlases[0].dirty.is_empty());
    draw!(c, draw_string_outline(font, Vec2::ZERO, "A", Align::Left, -1., 16, 4));
    t.tessellate(&c, Transform2D::IDENTITY, Some(&mut f))?;
    assert_eq!(f.atlases[0].dirty.len(), 1);
    t.tessellate(&c, canvas_transform(2400, 1350), Some(&mut f))?;
    assert_eq!(f.atlases[0].dirty.len(), 2);
    Ok(())
}

#[test]
fn invalid_font_and_target_report_faults() -> Result<()> {
    let mut f = Fonts::new()?;
    assert!(f.add(Arc::from([1, 2, 3]), 0).is_err());
    assert!(f.get_height(Font(u16::MAX), 16).is_err());
    assert!(rasterize(&Geometry::default(), 2, 2, &mut [], &[], |_| None).is_err());
    Ok(())
}

#[test]
fn workers_share_font_ids_and_cache_system_misses() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn thread_safe<T: Send + Sync>() {}
    thread_safe::<Canvas>();
    thread_safe::<FontBook>();
    let calls = Arc::new(AtomicUsize::new(0));
    let mut book = FontBook::default();
    let face = book.load(Path::new(env!("CARGO_MANIFEST_DIR")).join("fonts/space-grotesk.ttf"), 0)?;
    let counter = calls.clone();
    book.system_fallback(move |_, _| {
        counter.fetch_add(1, Ordering::Relaxed);
        None
    });
    let mut f = book.build()?;
    let other = book.clone().build()?;
    assert_eq!(f.get_height(face, 20)?, other.get_height(face, 20)?);
    assert!(f.has_char(face, 'A')?);
    let mut ids = std::collections::BTreeSet::new();
    for ch in "│∶⇧□◇".chars() {
        assert!(!f.has_char(face, ch)?);
        ids.insert(f.shape(face, &ch.to_string(), 21)?[0].id);
        let glyph = f.glyph_bitmap(face, ch, 21)?;
        assert!(glyph.advance > 0. && glyph.offset.y < 0.);
        assert_eq!(glyph.coverage.len(), glyph.width * glyph.height);
        assert!(glyph.coverage.iter().any(|&v| v > 0));
    }
    assert_eq!(ids.len(), 5);
    // The symbols of the engine look the same on every computer.
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let missing = f.glyph_bitmap(face, '\u{10ffff}', 21)?;
    assert_eq!(missing.coverage, f.glyph_bitmap(face, '□', 21)?.coverage);
    let missing_id = f.shape(face, "\u{10ffff}", 21)?[0].id;
    assert_eq!(missing_id, f.shape(face, "□", 21)?[0].id);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    Ok(())
}

#[test]
fn lines_follow_logical_bytes_in_rtl_runs() -> Result<()> {
    let (mut f, face) = fonts()?;
    for s in ["שלום", "שלום עולם", "Fleet שלום 42", "אבג\nדהו"] {
        let lines = f.line_breaks(face, s, 22., 16, TextOptions::GRAPHEME | TextOptions::MANDATORY)?;
        assert_eq!(lines.iter().map(|l| &s[l.bytes.clone()]).collect::<String>(), s);
    }
    let size = f.get_multiline_string_size(face, "A\nB", Align::Left, 100., 16, -1, 3)?;
    assert_eq!(size.y, f.get_height(face, 16)? * 2.);
    assert_eq!(
        size.x,
        f.get_string_size(face, "B", Align::Left, -1., 16)?
            .x
            .max(f.get_string_size(face, "A", Align::Left, -1., 16)?.x)
    );
    Ok(())
}

#[test]
fn bounded_shapes_are_shared_and_recent_entries_survive() -> Result<()> {
    let (mut f, face) = fonts()?;
    f.get_string_size(face, "Fleet 25", Align::Left, -1., 16)?;
    f.line_breaks(face, "Fleet 25", 96., 16, 3)?;
    let mut c = Canvas::default();
    draw!(c, draw_string(face, Vec2::ZERO, "Fleet 25"));
    Tessellator::default().tessellate(&c, Transform2D::IDENTITY, Some(&mut f))?;
    assert_eq!(f.shape_cache_stats(), (1, 2));
    for i in 0..3000 {
        f.shape(face, &i.to_string(), 16)?;
        f.shape(face, "Fleet 25", 16)?;
    }
    assert_eq!(f.shape_cache_stats(), (2048, 3002));
    f.shape(face, "0", 16)?;
    assert_eq!(f.shape_cache_stats(), (2048, 3002));
    Ok(())
}

#[test]
fn scale_retirement_warming_and_shared_layers() -> Result<()> {
    let (mut f, face) = fonts()?;
    assert_eq!(f.warm(face, &[16, 17, 21], "A", 1., 3)?, 3);
    assert_eq!(f.warm(face, &[16, 17, 21], "A", 1., 6)?, 4);
    assert_eq!(f.warm(face, &[16, 17, 21], "A", 1., 6)?, 0);
    let mut c = Canvas::default();
    draw!(c, draw_rect(rect(0., 0., 20., 20.), WHITE));
    draw!(c, draw_string(face, Vec2::ZERO, "A"));
    c.text_options.oversampling = 2.;
    draw!(c, draw_string(face, Vec2::ZERO, "B"));
    let mut tess = Tessellator::default();
    tess.tessellate(&c, canvas_transform(1400, 1050), Some(&mut f))?;
    assert_eq!(f.atlases[0].level, 56);
    assert_eq!(f.atlases[0].pixels[0], 255);
    for page in &mut f.atlases {
        page.dirty.clear()
    }
    for width in (800..3000).step_by(31) {
        let old = f.generation();
        let g = tess.tessellate(&c, canvas_transform(width, 2000), Some(&mut f))?;
        assert_ne!(f.generation(), old);
        assert_eq!(g.atlas_generation, Some(f.generation()));
        assert_eq!(g.batches.len(), 1);
        assert_eq!(f.atlases.len(), 2);
        assert_eq!(f.atlases[0].level, 128);
        assert!(f.atlases[0].dirty.is_empty());
        assert!(g.vertices.iter().any(|v| v.layer == 1));
    }
    Ok(())
}

#[test]
fn groups_and_resolved_lists() -> Result<()> {
    let mut a = Canvas::default();
    let mut b = Canvas::default();
    let half = Color { a: 0.5, ..WHITE };
    let anchor = [1e12, -1e9, 3.];
    a.group(half, Some(anchor));
    a.group(half, None);
    draw!(a, draw_rect(rect(1., 2., 3., 4.), WHITE));
    a.end_group();
    a.end_group();
    draw!(a, draw_rect(rect(2., 3., 1., 1.), WHITE));
    let mut tess = Tessellator::default();
    let g = tess.tessellate(&a, Transform2D::IDENTITY, None)?;
    assert_eq!(g.vertices[0].color.a, 0.25);
    assert_eq!(g.batches[0].anchor, Some(anchor));
    assert_eq!(g.batches[1].anchor, None);
    draw!(a, draw_string(Font(0), Vec2::ZERO, "prefix"));
    draw!(a, draw_line(Vec2::ZERO, Vec2::ONE, WHITE));
    draw!(a, draw_polyline(&[Vec2::ONE, Vec2::ZERO], WHITE));
    for c in [&mut a, &mut b] {
        draw!(c, draw_string(Font(0), Vec2::ZERO, "A\nB"));
        draw!(c, draw_polyline(&[Vec2::ZERO, Vec2::ONE], half));
    }
    assert!(a.resolved().skip(a.commands.len() - 2).eq(b.resolved()));
    assert!(b.resolved().all(|r| r.to_string().lines().count() == 1));
    Ok(())
}

/// How wide a letter is drawn, and with which font.
fn ink(f: &mut Fonts, font: Font, ch: char) -> Result<(Font, usize)> {
    let drawn = f.shape(font, &ch.to_string(), 20)?[0].font;
    Ok((drawn, f.glyph_bitmap(font, ch, 20)?.width))
}

#[test]
fn a_font_takes_the_letters_that_it_lacks_from_the_first_that_has_them() -> Result<()> {
    use agentengine_testkit::block_font;
    let block = |width| [100, 0, width, 700];
    let mut f = Fonts::new()?;
    let main = f.add(block_font(&[('a', block(100))]).into(), 0)?;
    let first = f.add(block_font(&[('a', block(200)), ('海', block(300))]).into(), 0)?;
    // One of a stranger can stand behind one of the game.
    let second = f.add_untrusted(&block_font(&[('海', block(400)), ('字', block(500))]), 0)?;
    let before = f.shape(main, "海", 20)?[0].font;
    assert!(before != first && before != second);
    let edition = f.edition();
    f.fall_back(main, &[first, second])?;
    assert_ne!(f.edition(), edition);
    assert_eq!(ink(&mut f, main, 'a')?, (main, 2));
    assert_eq!(ink(&mut f, main, '海')?, (first, 6));
    assert_eq!(ink(&mut f, main, '字')?, (second, 10));
    // Each font has its own way.
    f.fall_back(first, &[main, second])?;
    f.fall_back(main, &[second, first])?;
    assert_eq!(ink(&mut f, main, '海')?, (second, 8));
    assert_eq!(ink(&mut f, first, '海')?, (first, 6));
    assert!(f.fall_back(main, &[Font(99)]).is_err());
    Ok(())
}

/// A block that is 100 wide at weight 100, where the font begins, 400 at weight 400 and 900 at weight 900.
fn variable(instances: bool) -> Vec<u8> {
    use agentengine_testkit::{block_font, font_with};
    let words = |words: &[u16]| words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<u8>>();
    let long = |numbers: &[u32]| numbers.iter().flat_map(|number| number.to_be_bytes()).collect::<Vec<u8>>();
    let weight = |weight: u32| weight << 16;
    let fvar = [
        words(&[1, 0, 16, 2, 1, 20, if instances { 2 } else { 0 }, 8]),
        b"wght".to_vec(),
        long(&[weight(100), weight(100), weight(900), 256]),
        if instances { words(&[2, 0, 100, 0, 2, 0, 400, 0]) } else { Vec::new() },
    ];
    // Of the glyphs for nothing, the space and `a` only the last one changes: its right side moves by 800.
    let change = [words(&[1, 10, 9, 0xa000, 0x4000]), vec![0, 0x81, 0x41, 3, 32, 3, 32, 0x83, 0x87, 0]].concat();
    let gvar = [words(&[1, 0, 1, 0, 0, 36, 3, 1]), long(&[36, 0, 0, 0, change.len() as u32]), change];
    font_with(&block_font(&[('a', [0, 0, 100, 700])]), &[(b"fvar", fvar.concat()), (b"gvar", gvar.concat())])
}

#[test]
fn a_variable_font_is_regular_and_not_at_its_thinnest() -> Result<()> {
    // Not every font has a name for that weight.
    for instances in [true, false] {
        let mut f = Fonts::new()?;
        let font = f.add(variable(instances).into(), 0)?;
        assert_eq!(ink(&mut f, font, 'a')?, (font, 8), "{instances}");
    }
    Ok(())
}

/// A font with 直 as a block and another shape of it for Japanese: what `locl` of large fonts does.
fn two_shapes() -> Vec<u8> {
    let words = |words: &[u16]| words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<u8>>();
    // The glyphs: none, a space, 直, and 丂 in place of it.
    let font = agentengine_testkit::block_font(&[('直', [0, 0, 100, 700]), ('丂', [0, 0, 400, 700])]);
    let gsub = [
        words(&[1, 0, 10, 42, 56]),
        // The script `hani`, which has no features but in Japanese.
        words(&[1]),
        b"hani".to_vec(),
        words(&[8, 10, 1]),
        b"JAN ".to_vec(),
        words(&[16, 0, 0xffff, 0, 0, 0xffff, 1, 0]),
        words(&[1]),
        b"locl".to_vec(),
        words(&[8, 0, 1, 0]),
        // One lookup: the glyph 3 becomes 2.
        words(&[1, 4, 1, 0, 1, 8, 1, 6, 0xffff, 1, 1, 3]),
    ];
    agentengine_testkit::font_with(&font, &[(b"GSUB", gsub.concat())])
}

#[test]
fn a_letter_has_the_shape_of_the_language() -> Result<()> {
    for trusted in [true, false] {
        let mut f = Fonts::new()?;
        let bytes = two_shapes();
        let font = if trusted { f.add(bytes.into(), 0)? } else { f.add_untrusted(&bytes, 0)? };
        let mut shapes = ["", "ja", "zh-Hans", "ja", ""].map(|language| {
            f.set_language(language);
            f.shape(font, "直", 20).unwrap()[0].id
        });
        assert_eq!(shapes, [3, 2, 3, 2, 3], "trusted: {trusted}");
        shapes.sort_unstable();
        // The same language is no reason to measure anything again.
        let edition = f.edition();
        f.set_language("");
        assert_eq!(f.edition(), edition);
    }
    Ok(())
}

#[test]
fn a_text_takes_all_that_it_lacks_from_one_font_of_the_system_and_says_so() -> Result<()> {
    use std::sync::Mutex;
    let folder = tempfile::tempdir()?;
    for (name, letters) in [("whole", "字海、"), ("rare", "㐀☃")] {
        let letters: Vec<_> = letters.chars().map(|ch| (ch, [0, 0, 500, 500])).collect();
        std::fs::write(folder.path().join(name), agentengine_testkit::block_font(&letters))?;
    }
    let mut f = Fonts::new()?;
    let font = f.add(agentengine_testkit::block_font(&[('a', [0, 0, 500, 500])]).into(), 0)?;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (root, calls) = (folder.path().to_owned(), asked.clone());
    f.system_fallback(move |ch, language| {
        calls.lock().unwrap().push((ch, language.to_owned()));
        let name = if "字海、".contains(ch) { "whole" } else { "rare" };
        Some((root.join(name), 0))
    });
    f.set_language("ja");
    let edition = f.edition();
    let fonts: Vec<Font> = f.shape(font, "a海、字㐀☃界", 20)?.iter().map(|glyph| glyph.font).collect();
    assert!(fonts[1] == fonts[2] && fonts[2] == fonts[3] && fonts[3] != fonts[4] && fonts[4] == fonts[5], "{fonts:?}");
    assert_eq!(f.edition(), edition, "other texts are as wide as before");
    let found = "a海、字㐀☃界?".chars().map(|ch| f.lacks(font, ch)).collect::<Vec<_>>();
    let system = Some(true);
    assert_eq!(found, [None, system, system, system, system, system, Some(false), None]);
    // Marks that nobody sees are no reason to ask, and stay with their letter.
    let marked = "海\u{fe0f}\u{e0100}a\u{ad}\u{2068}\u{200d}";
    assert!(
        f.shape(font, marked, 20)?.iter().all(|glyph| glyph.advance == 0. || glyph.cluster == 0 || glyph.cluster == 10)
    );
    assert!(marked.chars().filter(|ch| *ch != '海').all(|ch| f.lacks(font, ch).is_none()));
    // One question for most letters, and a second one for what that font lacks.
    let asked = asked.lock().unwrap();
    assert!(asked.iter().all(|(_, language)| language == "ja"));
    assert_eq!(asked.iter().map(|(ch, _)| *ch).collect::<String>(), "字字字字㐀☃字界");
    Ok(())
}
