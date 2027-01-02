//! Fonts from strangers: safe Rust alone reads them, they look like trusted ones, and no bytes panic or hang.
use agentengine_canvas::*;
use agentengine_core::{Result, Transform2D, Vec2};
use std::time::{Duration, Instant};

const INTER: &[u8] = include_bytes!("../fonts/inter.ttf");
const GROTESK: &[u8] = include_bytes!("../fonts/space-grotesk.ttf");
const TEXTS: [&str; 5] =
    ["AVATAR To. Wa. LT office fi ffl", "Ångström naïve Łódź e\u{301}", "-> => != 1/2\t(iIl1|)", "Ελληνικά", "a│b"];

type Tables = Vec<([u8; 4], Vec<u8>)>;
fn number(b: &[u8], at: usize, len: usize) -> usize {
    b[at..at + len].iter().fold(0, |n, &b| n << 8 | usize::from(b))
}
fn tables(font: &[u8]) -> Tables {
    let records = (0..number(font, 4, 2)).map(|i| &font[12 + i * 16..28 + i * 16]);
    records.map(|r| (r[..4].try_into().unwrap(), font[number(r, 8, 4)..][..number(r, 12, 4)].to_vec())).collect()
}
fn font(tables: &Tables) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
    let mut at = 12 + tables.len() * 16;
    for (tag, bytes) in tables {
        out.extend(tag);
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        out.extend((bytes.len() as u32).to_be_bytes());
        at += bytes.len();
    }
    tables.iter().for_each(|(_, bytes)| out.extend(bytes));
    out
}
/// Space Grotesk with some tables put in place of its own.
fn with(new: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut all = tables(GROTESK);
    all.retain(|(tag, _)| !new.iter().any(|(t, _)| *t == tag));
    all.extend(new.iter().map(|(tag, bytes)| (**tag, bytes.clone())));
    all.sort();
    font(&all)
}
fn words(words: &[usize]) -> Vec<u8> {
    words.iter().flat_map(|&w| (w as u16).to_be_bytes()).collect()
}
/// A cmap of format 12 with these groups: first character, last character, first glyph.
fn cmap(groups: &[[u32; 3]]) -> Vec<u8> {
    let mut out = words(&[0, 1, 3, 10, 0, 12, 12, 0]);
    out.extend((16 + groups.len() as u32 * 12).to_be_bytes());
    out.extend([0; 4]);
    out.extend((groups.len() as u32).to_be_bytes());
    out.extend(groups.iter().flatten().flat_map(|v| v.to_be_bytes()));
    out
}
#[test]
fn letters_stand_and_look_as_in_a_trusted_font() -> Result<()> {
    for bytes in [INTER, GROTESK] {
        let mut f = Fonts::new()?;
        let (trusted, safe) = (f.add(bytes.into(), 0)?, f.add_untrusted(bytes, 0)?);
        for size in [9, 12, 16, 21, 24, 40] {
            assert_eq!(f.get_ascent(trusted, size)?, f.get_ascent(safe, size)?);
            assert_eq!(f.get_descent(trusted, size)?, f.get_descent(safe, size)?);
            for text in TEXTS {
                let mut run = |font| -> Result<Vec<_>> {
                    let own = |g: &Glyph| (g.font == font, g.id, g.cluster, g.advance, g.offset);
                    Ok(f.shape(font, text, size)?.iter().map(own).collect())
                };
                assert_eq!(run(trusted)?, run(safe)?, "{text} at {size}");
            }
            assert!(f.glyph_bitmap(safe, ' ', size)?.coverage.is_empty());
            let (mut ink, mut apart) = (0, 0);
            for ch in ('!'..='~').chain('À'..='ÿ') {
                let (a, b) = (f.glyph_bitmap(trusted, ch, size)?, f.glyph_bitmap(safe, ch, size)?);
                assert_eq!(a.advance, b.advance, "{ch} at {size}");
                let at = |g: &GlyphBitmap, x: i32, y: i32| {
                    let (x, y) = (x - g.offset.x as i32, y - g.offset.y as i32);
                    let inside = x >= 0 && y >= 0 && x < g.width as i32 && y < g.height as i32;
                    if inside { i32::from(g.coverage[y as usize * g.width + x as usize]) } else { 0 }
                };
                for (x, y) in (-60..40).flat_map(|y| (-10..70).map(move |x| (x, y))) {
                    ink += at(&a, x, y);
                    apart += (at(&a, x, y) - at(&b, x, y)).abs();
                }
            }
            // FreeType also keeps dots and tildes a pixel away from their letter, which the safe reader does not.
            assert!(apart * 100 < ink * 6, "{apart} of {ink} at {size}");
        }
    }
    Ok(())
}

#[test]
fn lines_from_right_to_left_keep_their_order() -> Result<()> {
    // The Hebrew letters show the Latin ones from A on.
    let mut f = Fonts::new()?;
    let latin = f.add_untrusted(GROTESK, 0)?;
    let first = f.shape(latin, "A", 16)?[0].id;
    let bytes = with(&[(b"cmap", cmap(&[[0x20, 0x20, 1], [0x5d0, 0x5ea, first]]))]);
    let (trusted, safe) = (f.add(bytes.clone().into(), 0)?, f.add_untrusted(&bytes, 0)?);
    let mut run = |font| -> Result<Vec<_>> {
        Ok(f.shape(font, "שלום עולם", 16)?.iter().map(|g| (g.id, g.cluster, g.advance, g.offset)).collect())
    };
    let glyphs = run(safe)?;
    assert_eq!(run(trusted)?, glyphs);
    assert!(glyphs.windows(2).all(|g| g[1].1 < g[0].1), "{glyphs:?}");
    Ok(())
}

#[test]
fn bidi_arabic_joins_across_letters_and_keeps_latin_and_digits_in_order() -> Result<()> {
    let mut fonts = Fonts::new()?;
    let latin = fonts.add(INTER.into(), 0)?;
    // The font has no Arabic rules. Give it beh and its four Unicode presentation
    // forms (isolated, final, initial, medial) so both shapers can choose the forms.
    let bytes = with(&[(b"cmap", cmap(&[[0x628, 0x628, 20], [0xfe8f, 0xfe92, 21]]))]);
    let trusted = fonts.add(bytes.clone().into(), 0)?;
    let safe = fonts.add_untrusted(&bytes, 0)?;
    // Compare with standalone punctuation before setting the RTL language. Inter
    // substitutes different parentheses beside uppercase Latin letters.
    let open = fonts.shape(latin, "(", 16)?[0].id;
    for font in [trusted, safe] {
        fonts.set_language("ar-EG");
        assert!(fonts.rtl());
        fonts.fall_back(latin, &[font])?;
        let text = "ببب ABC 123 ببب";
        let glyphs = fonts.shape(latin, text, 16)?;
        let visual: String = glyphs.iter().map(|g| text[g.cluster..].chars().next().unwrap()).collect();
        assert_eq!(visual, "ببب ABC 123 ببب");
        assert_eq!(glyphs[0].cluster, text.len() - 2);
        let forms: Vec<_> = glyphs.iter().filter(|g| g.font == font).map(|g| (g.id, g.rtl)).collect();
        assert_eq!(forms, [(22, true), (24, true), (23, true)].repeat(2));
        assert!(glyphs[4..11].iter().all(|g| !g.rtl));
        let text = "ب 123 بب";
        let glyphs = fonts.shape(latin, text, 16)?;
        let visual: String = glyphs.iter().map(|g| text[g.cluster..].chars().next().unwrap()).collect();
        assert_eq!(visual, "بب 123 ب");
        assert_eq!(fonts.line_breaks(latin, text, 100., 16, 0)?[0].bytes, 0..text.len());
        // Latin stays left to right inside matched punctuation, which mirrors exactly once.
        let glyphs = fonts.shape(latin, "ب (AB) بب", 16)?;
        assert_eq!((glyphs[3].cluster, glyphs[3].id), (6, open));
        assert_eq!((glyphs[4].cluster, glyphs[5].cluster), (4, 5));
        fonts.set_language("ar-Latn");
        assert!(!fonts.rtl());
        assert_eq!(fonts.shape(latin, "ABC بب", 16)?[0].cluster, 0);
        fonts.set_language("az-Arab");
        assert!(fonts.rtl());
        assert_eq!(fonts.shape(latin, "ABC بب", 16)?[0].cluster, 6);
    }
    Ok(())
}

/// A font with CFF outlines, in which A is a square from (100, 0) to (600, 500) of 1000.
fn postscript() -> Vec<u8> {
    let index = |items: &[&[u8]]| {
        let mut out = words(&[items.len()]);
        out.push(1);
        let ends = items.iter().scan(1, |at, item| {
            *at += item.len() as u8;
            Some(*at)
        });
        out.extend(std::iter::once(1).chain(ends));
        items.iter().for_each(|item| out.extend(*item));
        out
    };
    let int = |v: i16| [&[28][..], &v.to_be_bytes()].concat();
    let square = [int(100), int(0), vec![21], int(500), vec![6], int(500), vec![7], int(-500), vec![6, 14]].concat();
    let top = |at: i16| [int(at), vec![17]].concat();
    let empty = words(&[0]);
    let head = [vec![1, 0, 4, 1], index(&[b"T"]), index(&[&top(0)]), empty.clone(), empty].concat();
    let cff =
        [vec![1, 0, 4, 1], index(&[b"T"]), index(&[&top(head.len() as i16)]), words(&[0, 0]), index(&[&[14], &square])];
    let mut all = tables(&with(&[
        (b"CFF ", cff.concat()),
        (b"cmap", cmap(&[[0x41, 0x41, 1]])),
        (b"hmtx", words(&[700, 0, 700, 100])),
        (b"maxp", [vec![0, 0, 0x50, 0], words(&[2])].concat()),
    ]));
    all.retain(|(tag, _)| [b"CFF ", b"cmap", b"head", b"hhea", b"hmtx", b"maxp"].contains(&tag));
    let hhea = all.iter_mut().find(|(tag, _)| tag == b"hhea").unwrap();
    hhea.1[34..36].copy_from_slice(&[0, 2]);
    let mut bytes = font(&all);
    bytes[..4].copy_from_slice(b"OTTO");
    bytes
}
#[test]
fn outlines_of_postscript_fonts_are_drawn() -> Result<()> {
    let mut f = Fonts::new()?;
    let id = f.add_untrusted(&postscript(), 0)?;
    let g = f.glyph_bitmap(id, 'A', 20)?;
    assert_eq!((g.width, g.height, g.offset, g.advance), (10, 10, Vec2::new(2., -10.), 14.));
    assert!(g.coverage.iter().all(|&c| c == 255));
    Ok(())
}

#[test]
fn a_font_that_cannot_be_used_says_why() {
    let mut book = FontBook::default();
    let mut refused = |bytes: &[u8], index, cause: &str| {
        let fault = book.add_untrusted(bytes, index).unwrap_err();
        assert!(fault.cause.contains(cause) && !fault.fix.is_empty(), "{fault}, not {cause}");
    };
    refused(&[], 0, "not a TTF or OTF");
    refused(b"wOF2 and more", 0, "packed for the web");
    refused(INTER, 1, "no font 1 in a file with one");
    refused(b"ttcf\0\x01\0\0\0\0\0\0", 0, "no font 0 in a collection of 0");
    refused(&INTER[..100], 0, "list of tables is cut off");
    refused(&INTER[..INTER.len() / 2], 0, "reaches past the end");
    refused(&vec![0; (32 << 20) + 1], 0, "32");
    let without = |tag: &[u8; 4]| font(&tables(GROTESK).into_iter().filter(|(t, _)| t != tag).collect());
    refused(&without(b"hmtx"), 0, "table hmtx is missing");
    refused(&without(b"glyf"), 0, "no outlines");
    refused(&with(&[(b"cmap", words(&[0, 0]))]), 0, "no letters");
    // GSUB and GPOS are the same 17 MiB.
    let mut shared = with(&[(b"GSUB", Vec::new()), (b"GPOS", vec![0; 17 << 20])]);
    let record = |tag: &[u8]| (12..).step_by(16).find(|&at| &shared[at..at + 4] == tag).unwrap();
    let (from, to) = (record(b"GPOS"), record(b"GSUB"));
    shared.copy_within(from + 8..from + 16, to + 8);
    refused(&shared, 0, "the tables have more than 32 MiB");
    let mut head = tables(GROTESK).into_iter().find(|(t, _)| t == b"head").unwrap().1;
    head[18..20].copy_from_slice(&[0, 1]);
    refused(&with(&[(b"head", head)]), 0, "1 units per em");
}

/// Use a font the way a game does. The results do not matter here, only that there are some.
fn play(bytes: &[u8]) -> bool {
    let mut f = Fonts::new().unwrap();
    let Ok(font) = f.add_untrusted(bytes, 0) else { return false };
    for (size, text) in [(12, "AVA fi ffl Å"), (30, "Äé/1")] {
        f.get_string_size(font, text, Align::Left, -1., size).unwrap();
        for ch in text.chars() {
            _ = f.glyph_bitmap(font, ch, size);
        }
    }
    let mut canvas = Canvas::default();
    canvas.draw_string_outline(font, Vec2::new(3., 30.), "g&", Align::Left, -1., 16, 4, WHITE);
    Tessellator::default().tessellate(&canvas, Transform2D::IDENTITY, Some(&mut f)).unwrap();
    true
}

/// A GSUB or GPOS table with one feature. It uses `lookups` lookups, all of them the same one, which has `parts` times
/// this subtable.
fn layout(tag: &[u8], kind: usize, lookups: usize, parts: usize, subtable: &[u8]) -> Vec<u8> {
    let mut out = words(&[1, 0, 10, 30, 42 + lookups * 2]);
    // Script DFLT with the feature, and the feature itself.
    out.extend([&words(&[1])[..], b"DFLT", &words(&[8, 4, 0, 0, 0xffff, 1, 0])].concat());
    out.extend([&words(&[1])[..], tag, &words(&[8, 0, lookups])].concat());
    out.extend(words(&(0..lookups).collect::<Vec<_>>()));
    out.extend(words(&[lookups]));
    out.extend(words(&vec![2 + lookups * 2; lookups]));
    out.extend(words(&[kind, 0, parts]));
    out.extend(words(&vec![6 + parts * 2; parts]));
    out.extend(subtable);
    out
}
/// A GSUB table with these lookups, each with its kind and a subtable that it has several times. The feature uses the
/// first ones.
fn lookups(list: &[(usize, usize, Vec<u8>)], used: usize) -> Vec<u8> {
    let mut out = layout(b"ccmp", 1, used, 0, &[]);
    out.truncate(42 + used * 2);
    let bodies: Vec<_> = list
        .iter()
        .map(|(kind, parts, sub)| {
            [words(&[*kind, 0, *parts]), words(&vec![6 + parts * 2; *parts]), sub.clone()].concat()
        })
        .collect();
    let first = 2 + list.len() * 2;
    let starts: Vec<_> = (0..bodies.len()).map(|i| first + bodies[..i].iter().map(Vec::len).sum::<usize>()).collect();
    out.extend([words(&[list.len()]), words(&starts), bodies.concat()].concat());
    out
}
/// A glyf table with these glyphs, and the loca and maxp that belong to it.
fn glyphs(items: &[Vec<u8>]) -> Vec<(&'static [u8; 4], Vec<u8>)> {
    let mut loca = vec![0, 0, 0, 0];
    let mut at = 0;
    for item in items {
        at += item.len() as u32;
        loca.extend(at.to_be_bytes());
    }
    let mut maxp = tables(GROTESK).into_iter().find(|(t, _)| t == b"maxp").unwrap().1;
    maxp[4..6].copy_from_slice(&(items.len() as u16).to_be_bytes());
    let mut head = tables(GROTESK).into_iter().find(|(t, _)| t == b"head").unwrap().1;
    head[50..52].copy_from_slice(&[0, 1]);
    vec![
        (b"glyf", items.concat()),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"head", head),
        (b"cmap", cmap(&[[0x21, 0x7e, 1]])),
    ]
}
/// A comb: `points` points that go right, up, right and down in turn, so that every tooth has flat edges.
fn comb(points: usize) -> Vec<u8> {
    let mut out = words(&[1, 0, 0, 1000, 1000, points - 1, 0]);
    out.extend(vec![1; points]);
    let step = |on: bool, by: i32| if on { by as i16 } else { 0 }.to_be_bytes();
    // Back to the left at some teeth, to stay inside the glyph.
    out.extend((0..points).flat_map(|i| step(i % 2 == 0, if i / 100 % 2 == 0 { 20 } else { -20 })));
    out.extend(
        (0..points).flat_map(|i| step(i % 2 == 1, if i % 4 == 1 { 500 + i as i32 % 64 } else { -500 - i as i32 % 64 })),
    );
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

/// One contour through these steps.
fn contour(steps: &[(i16, i16)]) -> Vec<u8> {
    let mut out = words(&[1, 0, 0, 1000, 1000, steps.len() - 1, 0]);
    out.extend(vec![1; steps.len()]);
    steps.iter().for_each(|s| out.extend(s.0.to_be_bytes()));
    steps.iter().for_each(|s| out.extend(s.1.to_be_bytes()));
    out.resize(out.len().next_multiple_of(4), 0);
    out
}
fn square(side: i16) -> Vec<u8> {
    contour(&[(0, 0), (0, side), (side, 0), (0, -side)])
}
/// Lines from side to side.
fn zigzag(points: usize, wide: i16) -> Vec<u8> {
    let step =
        |i: usize| (if i.is_multiple_of(2) { wide } else { -wide }, if (i / 1000).is_multiple_of(2) { 1 } else { -1 });
    contour(&(0..points).map(step).collect::<Vec<_>>())
}
/// The same with every second point beside its curve.
fn waves(points: usize, wide: i16) -> Vec<u8> {
    let mut out = zigzag(points, wide);
    (1..points).step_by(2).for_each(|i| out[14 + i] = 0);
    out
}
/// A font with 1000 units per em, whose signs from 一 on are all this glyph, as glyphs of their own. All other
/// characters are a square.
fn signs(glyph: Vec<u8>, count: usize, mut more: Vec<(&'static [u8; 4], Vec<u8>)>) -> Vec<u8> {
    let part = [words(&[0xffff, 0, 0, 1000, 1000, 0, 2, 0]), vec![0; 2]].concat();
    let mut all = vec![square(500), square(500), glyph];
    all.extend(vec![part; count]);
    let mut new = glyphs(&all);
    new.iter_mut().find(|(t, _)| *t == b"head").unwrap().1[18..20].copy_from_slice(&1000u16.to_be_bytes());
    let others: Vec<_> = (0x21..0x7f).map(|c| [c, c, 1]).collect();
    let map = [&others[..], &[[0x4e00, 0x4dff + count as u32, 3]]].concat();
    new.iter_mut().find(|(t, _)| *t == b"cmap").unwrap().1 = cmap(&map);
    new.append(&mut more);
    with(&new)
}
fn sign(i: usize) -> char {
    char::from_u32(0x4e00 + i as u32).unwrap()
}
/// Two lookups. The first applies the second to every glyph so many times, and the second changes nothing.
fn vain(times: usize) -> [(usize, usize, Vec<u8>); 2] {
    let all = words(&[2, 1, 1, 4100, 0]);
    let records: Vec<_> = (0..times).flat_map(|_| [0, 1]).collect();
    let outer = [words(&[3, 1, times, 8 + times * 4]), words(&records), all.clone()].concat();
    [(5, 1, outer), (1, 1, [words(&[1, 6, 0]), all].concat())]
}
/// `count` rules for each glyph, ten in a lookup, that compare it and the next one and then never hold.
fn missed(count: usize, glyphs: usize) -> Vec<(usize, usize, Vec<u8>)> {
    let rule = [words(&[3, 0, 1, 16, 2, 16, 26, 0]), words(&[2, 1, 1, glyphs, 0]), words(&[1, 0])].concat();
    vec![(6, 10, rule); count / 10]
}
fn tessellate(f: &mut Fonts, canvas: &Canvas) -> Result<Vec<Vertex>> {
    Ok(Tessellator::default().tessellate(canvas, Transform2D::IDENTITY, Some(f))?.vertices.clone())
}

#[test]
fn rules_that_never_end_are_cut_short() -> Result<()> {
    let every = words(&[2, 1, 0, 0xffff, 0]);
    let same = [words(&[1, 6, 0]), every.clone()].concat();
    let still = [words(&[1, 8, 4, 0]), every.clone()].concat();
    // Two letters in a row, of which the second is never there.
    let tried = [words(&[3, 2, 0, 10, 20]), every.clone(), words(&[1, 0])].concat();
    // Each letter runs all 200 rules on itself again, and so do they.
    let again: Vec<usize> = (0..200).flat_map(|rule| [0, rule]).collect();
    let nested = [words(&[3, 1, 200, 808]), words(&again), every].concat();
    // Each letter becomes 64 letters, 300 times over.
    let ranges: Vec<usize> = (0..1000).flat_map(|glyph| [glyph, glyph, 0]).collect();
    let grown = [words(&[1, 8, 1, 6012, 2, 1000]), words(&ranges), words(&[64]), words(&[5; 64])].concat();
    let cases = [
        (b"GSUB", layout(b"ccmp", 1, 9000, 9000, &same)),
        (b"GSUB", layout(b"ccmp", 5, 9000, 9000, &tried)),
        (b"GSUB", layout(b"ccmp", 5, 200, 1, &nested)),
        (b"GSUB", layout(b"ccmp", 2, 300, 1, &grown)),
        (b"GPOS", layout(b"kern", 1, 9000, 9000, &still)),
        (b"cmap", cmap(&vec![[0, 0xffff_ffff, 1]; 60_000])),
    ];
    for table in cases {
        let bytes = with(&[table]);
        assert!(play(&bytes));
        let mut f = Fonts::new()?;
        let font = f.add_untrusted(&bytes, 0)?;
        assert_eq!(f.shape(font, "abcdefg", 16)?.len(), 7);
    }
    Ok(())
}

#[test]
fn a_glyph_that_asks_for_too_much_becomes_a_box() -> Result<()> {
    // From ! on: a glyph with too many points, one that is itself a part of itself, one with 16 parts at each of many
    // levels, and a good one.
    let parts = |of: usize, count: usize| {
        let mut out = words(&[0xffff, 0, 0, 1000, 1000]);
        (1..=count).for_each(|i| out.extend(words(&[if i < count { 0x21 } else { 1 }, of, 0, 0])));
        out.resize(out.len().next_multiple_of(4), 0);
        out
    };
    let mut all = vec![comb(4), comb(30_000), parts(2, 1), parts(5, 16), comb(200)];
    all.extend((6..40).map(|next| parts(next, 16)));
    all.push(comb(100));
    let bytes = with(&glyphs(&all));
    let mut book = FontBook::default();
    let font = book.add_untrusted(&bytes, 0)?;
    let mut f = book.build()?;
    assert!(f.glyph_bitmap(font, '!', 16).err().unwrap().cause.contains("points"));
    assert!(f.glyph_bitmap(font, '#', 16).is_err());
    assert!(!f.glyph_bitmap(font, '$', 16)?.coverage.is_empty());
    assert!(f.glyph_bitmap(font, '$', 3000).err().unwrap().fix.contains("smaller"));
    // In a picture the bad ones are boxes, and the good one is still there.
    let mut draw = |text| -> Result<usize> {
        let mut canvas = Canvas::default();
        canvas.draw_string(font, Vec2::new(3., 30.), text, Align::Left, -1., 16, WHITE);
        let mut tessellator = Tessellator::default();
        Ok(tessellator.tessellate(&canvas, Transform2D::IDENTITY, Some(&mut f))?.vertices.len())
    };
    assert_eq!(draw("!\"#$")?, draw("$$$$")?);
    Ok(())
}

#[test]
fn the_text_of_the_game_survives_fonts_that_fill_their_pages() -> Result<()> {
    let bytes = signs(square(7900), 2000, Vec::new());
    let mut f = Fonts::new()?;
    let game = f.add(INTER.into(), 0)?;
    let bad = (0..5).map(|_| f.add_untrusted(&bytes, 0)).collect::<Result<Vec<_>>>()?;
    let text: String = (0..2000).map(sign).collect();
    let mut canvas = Canvas::default();
    for (i, &font) in bad.iter().enumerate() {
        canvas.draw_string(font, Vec2::new(3., 30.), &text, Align::Left, -1., 16, WHITE);
        let all = tessellate(&mut f, &canvas)?.len() / 4;
        assert_eq!(all, 2000 * (i + 1), "a glyph without a page is a box");
        assert!(f.atlases.len() <= 64.min((i + 1) * 16) + 1, "{} pages for {} fonts", f.atlases.len(), i + 1);
    }
    // What comes last is still as if it were alone.
    let mut alone = Fonts::new()?;
    alone.add(INTER.into(), 0)?;
    for ch in '!'..='~' {
        let (a, b) = (f.glyph_bitmap(game, ch, 16)?, alone.glyph_bitmap(game, ch, 16)?);
        assert!(a.width > 0 && a.coverage == b.coverage, "{ch}");
    }
    canvas.draw_string(game, Vec2::new(3., 60.), "The text of the game", Align::Left, -1., 24, WHITE);
    assert_eq!(tessellate(&mut f, &canvas)?.len() / 4, 10_000 + 16);
    assert!(f.atlases.len() < 80);
    // Another scale starts anew.
    assert!(f.glyph_bitmap(bad[0], sign(1999), 17).is_err());
    f.begin_frame(2., &[]);
    assert!(f.glyph_bitmap(bad[0], sign(1999), 17).is_ok());
    Ok(())
}

#[test]
fn a_picture_of_the_worst_fonts_stays_within_its_budgets() -> Result<()> {
    const COUNT: usize = 4000;
    let glyphs = [
        ("squares", square(7900)),
        ("teeth", comb(800)),
        ("lines", zigzag(200, 7000)),
        ("many lines", zigzag(8000, 7000)),
        ("curves", waves(200, 7000)),
        ("many curves", waves(3000, 7000)),
    ];
    // With the number of different signs. More rules than these are cut off, or are too many to be read.
    let rules = [
        ("no", Vec::new(), 0, COUNT),
        ("vain", vain(40).to_vec(), 1, COUNT),
        ("too many vain", vain(150).to_vec(), 1, COUNT),
        ("missed", missed(500, 620), 50, 600),
        ("too many missed", missed(800, 620), 80, 600),
    ];
    for (glyph, outline) in glyphs {
        for (name, list, used, different) in &rules {
            let more = vec![(b"GSUB", lookups(list, *used))];
            let bytes = signs(outline.clone(), COUNT, more);
            for length in [COUNT, 5] {
                let mut f = Fonts::new()?;
                let start = Instant::now();
                let font = f.add_untrusted(&bytes, 0)?;
                let open = start.elapsed();
                let mut canvas = Canvas::default();
                for i in 0..COUNT / length {
                    let text: String = (i * length..)
                        .take(length)
                        .map(|n| sign((n + n / different * (n % length)) % different))
                        .collect();
                    canvas.draw_string(font, Vec2::new(i as f32 / 4., 30.), &text, Align::Left, -1., 16, WHITE);
                }
                let mut times = [Duration::ZERO; 4];
                for time in &mut times {
                    let start = Instant::now();
                    assert_eq!(tessellate(&mut f, &canvas)?.len(), COUNT * 4);
                    *time = start.elapsed();
                }
                let pages = f.atlases.len();
                println!("{glyph}, {name} rules, {length} a text: open {open:.1?}, {times:.1?}, {pages} pages");
                assert!(pages <= 17);
            }
        }
    }
    Ok(())
}

#[test]
fn a_font_whose_rules_took_too_long_gets_plain_letters_from_then_on() -> Result<()> {
    for (times, stays) in [(3, true), (30, true), (500, false)] {
        let mut f = Fonts::new()?;
        let plain = f.add_untrusted(GROTESK, 0)?;
        let [a, b] = [f.shape(plain, "A", 16)?[0].id as usize, f.shape(plain, "B", 16)?[0].id as usize];
        // The last rule shows B as A, and the others only cost time.
        let [outer, inner] = vain(times);
        let rules = [outer, inner, (1, 1, words(&[2, 8, 1, a, 1, 1, b]))];
        let font = f.add_untrusted(&with(&[(b"GSUB", lookups(&rules, 3))]), 0)?;
        assert_eq!(f.shape(font, "B", 16)?[0].id as usize, a);
        for i in 0..60 {
            f.shape(font, &format!("{i} BAB").repeat(20), 16)?;
        }
        assert_eq!(f.shape(font, "BB", 16)?[0].id as usize == a, stays, "{times}");
        // A plain font must mirror the parentheses just as the shaper did.
        let brackets: Vec<_> = f.shape(plain, "()", 16)?.iter().map(|g| g.id).collect();
        let mixed = f.shape(font, "(نور)", 16)?;
        assert_eq!((mixed[0].cluster, mixed.last().unwrap().cluster), (7, 0));
        assert_eq!([mixed[0].id, mixed.last().unwrap().id], brackets.as_slice(), "{times}");
    }
    Ok(())
}

#[test]
fn long_texts_of_honest_fonts_keep_their_rules() -> Result<()> {
    for bytes in [INTER, GROTESK] {
        let mut f = Fonts::new()?;
        let (trusted, safe) = (f.add(bytes.into(), 0)?, f.add_untrusted(bytes, 0)?);
        for size in 10..40 {
            let text = TEXTS.join(" ").repeat(50);
            let mut run = |font| -> Result<Vec<_>> {
                let own = |g: &Glyph| (g.font == font, g.id, g.cluster, g.advance, g.offset);
                Ok(f.shape(font, &text, size)?.iter().map(own).collect())
            };
            assert_eq!(run(trusted)?, run(safe)?, "{size}");
        }
    }
    Ok(())
}

#[test]
fn far_points_and_wide_letters_do_not_overflow() -> Result<()> {
    // The top is at 12,485,370 units. At 43 px and 16 units per em that is 2,147,483,640 / 64 px.
    let mut steps = vec![(0, 0)];
    steps.extend([(0, 32767); 381]);
    steps.extend([(0, 1143), (1000, 0), (0, -1143)]);
    steps.extend([(0, -32767); 380]);
    let mut new = glyphs(&[contour(&steps), contour(&steps), square(100)]);
    new.iter_mut().find(|(t, _)| *t == b"head").unwrap().1[18..20].copy_from_slice(&[0, 16]);
    // Only ! is good. The hinter would measure all the others by itself.
    let map: Vec<_> = (0x21..0x7f).map(|c| [c, c, if c == 0x21 { 2 } else { 1 }]).collect();
    new.iter_mut().find(|(t, _)| *t == b"cmap").unwrap().1 = cmap(&map);
    new.push((b"hmtx", vec![0xff; tables(GROTESK).iter().find(|(t, _)| t == b"hmtx").unwrap().1.len()]));
    let mut book = FontBook::default();
    let font = book.add_untrusted(&with(&new), 0)?;
    for size in 1..=200 {
        let mut f = book.build()?;
        assert!(f.glyph_bitmap(font, 'x', size).err().unwrap().cause.contains("em from its origin"));
        // This one is 6 em wide and high.
        assert_eq!(f.glyph_bitmap(font, '!', size).is_ok(), size <= 163, "{size}");
    }
    let mut f = book.build()?;
    for size in [1, 1000, u16::MAX] {
        assert!(f.shape(font, "!x!", size)?.iter().all(|g| g.advance.is_finite() && g.advance >= 0.));
    }
    Ok(())
}

#[test]
fn a_bad_glyph_stays_a_fault_after_a_picture() -> Result<()> {
    let mut f = Fonts::new()?;
    let font = f.add_untrusted(&with(&glyphs(&[comb(4), comb(30_000)])), 0)?;
    let mut canvas = Canvas::default();
    canvas.draw_string(font, Vec2::new(3., 30.), "!", Align::Left, -1., 16, WHITE);
    for _ in 0..2 {
        assert!(f.glyph_bitmap(font, '!', 16).err().unwrap().cause.contains("points"));
        assert!(f.warm(font, &[16], "!", 1., 10).is_err());
        assert_eq!(tessellate(&mut f, &canvas)?.len(), 4);
    }
    Ok(())
}

#[test]
fn random_changes_neither_panic_nor_hang() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below.max(1) as u64) as usize
    };
    // Every table gets its share, or most changes would fall into outlines that are not drawn.
    let mut all = tables(GROTESK);
    let read = [b"GDEF", b"GPOS", b"GSUB", b"OS/2", b"cmap", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp"];
    all.retain(|(tag, _)| read.contains(&tag));
    for (whole, rounds) in [(font(&all), 10_000), (postscript(), 10_000)] {
        let all = tables(&whole);
        let mut used = 0;
        for round in 0..rounds {
            let mut bytes = whole.clone();
            let at = random(all.len());
            let start = number(&bytes, 12 + at * 16 + 8, 4);
            // The start of a table holds what the rest depends on.
            let reach = if round % 2 == 0 { 64 } else { usize::MAX };
            for _ in 0..1 + random(6) {
                let place = start + random(all[at].1.len().min(reach));
                bytes[place] = [0, 1, 0x7f, 0x80, 0xff, random(256) as u8][random(6)];
            }
            if round % 50 == 0 {
                bytes.truncate(random(whole.len()));
            }
            used += usize::from(play(&bytes));
        }
        assert!(used > rounds / 4, "only {used} fonts could be used");
    }
}
