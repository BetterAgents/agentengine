//! A font of a few bytes, so that no test needs a font of somebody else.

/// A TTF in which each letter is one filled block: its left, its bottom, its width and its height in thousandths of
/// the size. All letters are 1000 wide, and a space is always there.
pub fn block_font(letters: &[(char, [i16; 4])]) -> Vec<u8> {
    let mut letters: Vec<(u32, Option<[i16; 4]>)> =
        letters.iter().map(|(ch, at)| (u32::from(*ch), Some(*at))).collect();
    letters.push((32, None));
    letters.sort_unstable();
    let words = |words: &[i16]| words.iter().flat_map(|word| word.to_be_bytes()).collect::<Vec<u8>>();
    let long = |numbers: &[u32]| numbers.iter().flat_map(|number| number.to_be_bytes()).collect::<Vec<u8>>();
    // The first glyph stands for letters that are not there.
    let blocks: Vec<Option<[i16; 4]>> =
        std::iter::once(Some([100, 0, 800, 700])).chain(letters.iter().map(|(_, block)| *block)).collect();
    let (mut glyf, mut loca) = (Vec::new(), vec![0]);
    for block in &blocks {
        if let Some([x, y, w, h]) = *block {
            // One contour of four points, all on it, each with its way from the one before.
            glyf.extend(words(&[1, x, y, x + w, y + h, 3, 0]));
            glyf.extend([1; 4]);
            glyf.extend(words(&[x, 0, w, 0, y, h, 0, -h]));
        }
        loca.push(glyf.len() as u32);
    }
    let count = blocks.len() as i16;
    let groups = letters.iter().enumerate().flat_map(|(i, (code, _))| [*code, *code, i as u32 + 1]);
    let groups: Vec<u32> = groups.collect();
    let cmap = [
        words(&[0, 1, 3, 10]),
        long(&[12, 12 << 16, 16 + groups.len() as u32 * 4, 0, letters.len() as u32]),
        long(&groups),
    ];
    let head = [long(&[0x1_0000, 0x1_0000, 0, 0x5f0f_3cf5]), words(&[0, 1000, 0, 0, 0, 0, 0, 0, 0, 0]), {
        words(&[0, -200, 1000, 900, 0, 8, 2, 1, 0])
    }];
    let hhea = words(&[1, 0, 900, -200, 0, 1000, 0, 0, 1000, 1, 0, 0, 0, 0, 0, 0, 0, count]);
    let hmtx = blocks.iter().flat_map(|block| words(&[1000, block.map_or(0, |[x, ..]| x)])).collect();
    let maxp = words(&[1, 0, count, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    whole(&[
        (b"cmap", cmap.concat()),
        (b"glyf", glyf),
        (b"head", head.concat()),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", long(&loca)),
        (b"maxp", maxp),
    ])
}

/// The same font with these tables too, or in place of its own.
pub fn font_with(font: &[u8], new: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let number = |at: usize| u32::from_be_bytes([font[at], font[at + 1], font[at + 2], font[at + 3]]) as usize;
    let own = (0..usize::from(font[5])).map(|i| 12 + i * 16).map(|at| {
        let name: &[u8; 4] = font[at..at + 4].try_into().expect("four letters");
        (name, font[number(at + 8)..][..number(at + 12)].to_vec())
    });
    let mut all: Vec<_> = own.filter(|(name, _)| new.iter().all(|(other, _)| other != name)).collect();
    all.extend(new.iter().cloned());
    all.sort();
    whole(&all)
}

/// The file with these tables, in the order of their names and with their checksums.
fn whole(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
    let mut at = 12 + tables.len() * 16;
    for (name, bytes) in tables {
        let words = bytes.chunks(4).map(|part| {
            let mut word = [0; 4];
            word[..part.len()].copy_from_slice(part);
            u32::from_be_bytes(word)
        });
        out.extend(*name);
        out.extend(words.fold(0, u32::wrapping_add).to_be_bytes());
        out.extend((at as u32).to_be_bytes());
        out.extend((bytes.len() as u32).to_be_bytes());
        at += bytes.len().next_multiple_of(4);
    }
    for (_, bytes) in tables {
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}
