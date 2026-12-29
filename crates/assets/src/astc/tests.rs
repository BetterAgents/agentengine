use super::*;
use crate::{Asset, decode_checked};

#[test]
fn partial_rows_and_bad_blocks_are_checked_even_without_the_encoder() {
    // One solid-colour LDR void extent. All four components are UNORM16.
    let block = [0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 71, 71, 32, 32, 9, 9, 0, 0];
    for format in [Format::Astc4, Format::Astc6] {
        let side = format.block();
        assert_eq!(crate::block_alpha(format, &block, (side * side - 1) as usize), Some(0));
        assert_eq!(crate::block_alpha(format, &block, (side * side) as usize), None);
        assert_eq!(crate::block_alpha(format, &[0; 16], 0), None);
        assert_eq!(format.rows(side + 1, 1), (32, 1));
        let level = decode_checked(format, side + 1, 1, &block.repeat(2)).unwrap();
        assert_eq!(level, [71, 32, 9, 0].repeat(side as usize + 1));
        assert!(decode_checked(format, side, side, &block[..15]).is_err());
        assert!(decode_checked(format, u32::MAX, u32::MAX, &block).is_err());
        assert!(Texture::single(format, side - 1, side, 1, block.to_vec()).is_err());
        let mut hdr = block;
        hdr[1] = 255;
        for invalid in [[0; 16], hdr] {
            let image = Texture::single(format, side, side, 2, [block, invalid].concat()).unwrap();
            let fault = Texture::decode("paint", &image.encode().unwrap()).unwrap_err();
            assert!(fault.cause.contains("blocks") && !fault.fix.is_empty());
            assert!(decode_checked(format, 1, 1, &invalid).is_err());
        }
    }
}

#[test]
fn native_block_validation_agrees_with_decoding_every_mode() {
    let mut state = 7367u128;
    for format in [Format::Astc4, Format::Astc6] {
        for mode in 0..2048 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let block = (state & !2047 | mode).to_le_bytes();
            let status = astc::decode_block_rgba8(&block, footprint(format), AstcProfile::Ldr, &mut [[0; 4]; 36]);
            assert_eq!(check(format, &block).is_ok(), status == astc::AstcBlockStatus::Ok, "{format:?} {mode}");
        }
    }
}

#[test]
fn exactly_forty_db_fails_and_a_single_changed_alpha_fails_on_every_level() {
    let mut rgba = [0, 0, 0, 255].repeat(400);
    let mut changed = rgba.clone();
    changed[..3].fill(51); // 3 * 51² / (400 * 3) = 255² / 10000.
    assert!(!fits(&rgba, &changed, true));
    // One translucent pixel should not change the threshold for the same RGB data.
    rgba[7] = 192;
    changed[7] = 192;
    assert!(!fits(&rgba, &changed, true));
    changed[0] -= 1;
    assert!(fits(&rgba, &changed, true));
    changed[3] -= 1;
    assert!(!fits(&rgba, &changed, false));
    let (a, b) = ([0, 0, 0, 127], [0, 0, 0, 128]);
    assert!(!fits(&[a, b].concat(), &[b, a].concat(), true));
}

#[cfg(feature = "astc-encoder")]
mod cook {
    use super::*;
    use crate::texture;
    const TARGET: TextureTarget = TextureTarget { astc: true, bc: false };

    fn noise(i: u32) -> u32 {
        let n = i.wrapping_mul(0x9e37_79b1) ^ 0x5bd1_e995;
        let n = (n ^ (n >> 15)).wrapping_mul(0x85eb_ca6b);
        n ^ (n >> 13)
    }

    fn cells(side: u32, stride: u32, origin: [u32; 2], grain: u32) -> Vec<u8> {
        (0..side * side)
            .flat_map(|i| {
                let (x, y) = (i % side + origin[0], i / side + origin[1]);
                let n = noise((x + (y % 29).abs_diff(14)) / 19 + (y / 17) * 1024);
                let d = (noise(y * stride + x) % (2 * grain + 1)) as i32 - grain as i32;
                let c = |s: u32| (((n >> s) & 255) as i32 + d).clamp(0, 255) as u8;
                [c(0), c(8), c(16), 255]
            })
            .collect()
    }

    fn encode(side: u32, rgba: &[u8], thorough: bool) -> Vec<u8> {
        let mut blocks = vec![0; Format::Astc6.size(side, side)];
        encoder::Encoder::new(6, thorough).unwrap().write(side, side, rgba, &mut blocks).unwrap();
        blocks
    }

    #[test]
    fn one_probe_hit_matches_the_whole_cutout() {
        for format in [Format::Astc4, Format::Astc6] {
            let side = format.block();
            let width = side * 2;
            let rgba =
                (0..width * side).flat_map(|i| [37, 148, 93, (i * 19 + i / width * 11) as u8]).collect::<Vec<_>>();
            let mut blocks = [0; 32];
            encoder::Encoder::new(side, false).unwrap().write(width, side, &rgba, &mut blocks).unwrap();
            let whole = decode_checked(format, width, side, &blocks).unwrap();
            assert!(whole.chunks_exact(4).any(|pixel| pixel[3] != whole[3]));
            for y in 0..side {
                for x in 0..width {
                    let block = &blocks.as_chunks::<16>().0[(x / side) as usize];
                    let alpha = crate::block_alpha(format, block, (y * side + x % side) as usize);
                    assert_eq!(alpha, Some(whole[((y * width + x) * 4 + 3) as usize]));
                }
            }
        }
    }

    #[test]
    fn the_same_block_on_arm_and_x86() {
        // Rows that expose a difference if the encoder contracts floating-point operations.
        let rows = [0x737568ffu32, 0x717366ff, 0xa25548ff, 0xa4574aff, 0xa35649ff, 0xa25548ff];
        let pixels = rows.into_iter().flat_map(|c| c.to_be_bytes().repeat(6)).collect::<Vec<_>>();
        assert_eq!(encode(6, &pixels, false), 0x6dc80971ae0e6d9ff42aa91f02ff01f9u128.to_be_bytes());
    }

    #[test]
    fn six_wide_colour_blocks_clear_forty_db_on_each_picture() {
        let side = 192;
        let gradient: Vec<u8> = (0..side * side)
            .flat_map(|i| {
                let (x, y) = (255 * (i % side) / (side - 1), 255 * (i / side) / (side - 1));
                [x as u8, y as u8, ((2 * x + y) / 3) as u8, 255]
            })
            .collect();
        let mut leaf = gradient.clone();
        for p in leaf.as_chunks_mut::<4>().0 {
            p[3] = if p[0].abs_diff(128) < p[1] / 2 { 255 } else { 0 };
        }
        for (name, source) in [("gradient", gradient), ("leaf", leaf), ("cells", cells(side, side, [0, 0], 6))] {
            let blocks = encode(side, &source, false);
            let decoded = decode_checked(Format::Astc6, side, side, &blocks).unwrap();
            assert!(fits(&source, &decoded, true), "{name}");
        }
    }

    #[test]
    fn a_harder_alignment_needs_a_second_attempt_and_more_grain_needs_four() {
        let pixels = cells(144, 1024, [433, 428], 6);
        let first = decode_checked(Format::Astc6, 144, 144, &encode(144, &pixels, false)).unwrap();
        assert!(!fits(&pixels, &first, true));
        let image = Texture::new(144, 144, pixels).unwrap();
        let chosen = small(&image, TARGET, Effort::Default).unwrap().unwrap();
        assert_eq!(chosen, (Format::Astc6, encode(144, image.data(), true)));

        let grain = Texture::new(192, 192, cells(192, 192, [0, 0], 19)).unwrap();
        let array = texture::stack(vec![
            ("easy".into(), Texture::new(192, 192, vec![255; 192 * 192 * 4]).unwrap()),
            ("hard".into(), grain),
        ])
        .unwrap();
        let (format, bytes) = small(&array, TARGET, Effort::Default).unwrap().unwrap();
        assert_eq!((format, bytes.len()), (Format::Astc4, 2 * 192 * 192));
        let raw = (0..12 * 12u32).flat_map(|i| noise(i).to_le_bytes()).collect();
        let picture = Texture::new(12, 12, raw).unwrap();
        assert!(small(&picture, TextureTarget { astc: true, bc: true }, Effort::Default).unwrap().is_none());
    }
}
