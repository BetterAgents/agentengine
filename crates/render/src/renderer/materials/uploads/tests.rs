use super::*;
use TextureViewDimension::D2;

fn image(format: Format, size: [u32; 3], levels: u32, n: usize) -> Result<Image> {
    let mut bytes: Vec<_> = (0..n).map(|i| (37 * i + i / 11) as u8).collect();
    if format == Format::Bc7 {
        for block in bytes.chunks_mut(16) {
            block[0] = 1 << 6;
        }
    }
    Image::mipmapped(Pixels { size, kind: TextureKind::D2, format, bytes }, levels)
}

// Sample each level through an ordinary view. Material images do not need COPY_SRC.
fn read(gpu: &Gpu, blit: &util::TextureBlitter, texture: &Texture, layer: u32, level: u32) -> Result<Vec<u8>> {
    let view = texture.create_view(&TextureViewDescriptor {
        dimension: Some(D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    });
    let mut size = texture.size().mip_level_size(level, TextureDimension::D2);
    size.depth_or_array_layers = 1;
    let target = agentengine_gpu::texture(
        &gpu.device,
        "sample",
        size,
        OUTPUT,
        1,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    );
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    blit.copy(&gpu.device, &mut encoder, &view, &target.create_view(&Default::default()));
    gpu.submit(encoder)?;
    gpu.arrived(gpu.bring(&target)?)
}

fn compare(gpu: &Gpu, image: Image, total: usize, unit: usize) -> Result<()> {
    let mut table = Textures::default();
    let shared = image.clone();
    assert_eq!(Textures::bytes(gpu, &image)?, Some((total, unit)));
    table.start(gpu, &image)?;
    if !table.finish(&image, false)? {
        assert!(table.finish(&image, true)?);
    }
    let mut written = 0;
    for budget in [0, unit - 1, unit, 3 * unit - 1, total - 4 * unit, unit] {
        table.start(gpu, &shared)?;
        assert!(table.finish(&shared, false)?);
        assert_eq!(table.resident(&image), None);
        assert!(table.bind(gpu, &image, D2).is_err());
        assert!(table.views.is_empty());
        let bytes = budget / unit * unit;
        written += bytes;
        assert_eq!(table.advance_image(gpu, &shared, budget)?, (bytes, written == total));
        // Flush the writes between chunks, as happens between pictures.
        gpu.submit(gpu.device.create_command_encoder(&Default::default()))?;
    }
    assert_eq!(table.resident(&shared), Some(total));
    table.start(gpu, &image)?;
    assert_eq!(table.advance_image(gpu, &image, usize::MAX)?, (0, true));
    assert_eq!(table.bind(gpu, &shared, D2)?, 0);
    assert_eq!(table.views.len(), 1);
    let (p, _) = pixels(&image).unwrap();
    let astc = matches!(p.format, Format::Astc4 | Format::Astc6);
    assert_eq!(table.astc_bytes, if astc { (p.bytes.len(), total) } else { (0, 0) });
    let streamed = table.views[0].texture();
    let direct = upload(gpu, &image, D2)?;
    assert_eq!(streamed.format(), direct.texture().format());
    assert_eq!(streamed.mip_level_count(), direct.texture().mip_level_count());
    let blit = gpu.blitter(OUTPUT);
    for level in 0..streamed.mip_level_count() {
        assert_eq!(read(gpu, &blit, streamed, 0, level)?, read(gpu, &blit, direct.texture(), 0, level)?, "mip {level}");
    }
    assert!(table.evict(&image));
    assert_eq!(table.astc_bytes, (0, 0));
    Ok(())
}

#[test]
fn partial_rows_and_the_last_texel_match_a_direct_upload() -> Result<()> {
    let gpu = Gpu::headless()?;
    compare(&gpu, image(Format::R8, [9, 5, 1], 1, 45)?, 45, 1)?;
    compare(&gpu, image(Format::Rg8, [3, 9, 1], 4, 68)?, 68, 2)?;
    compare(&gpu, image(Format::Rgba8, [5, 3, 1], 3, 72)?, 72, 4)
}

#[test]
fn blocks_and_decoded_pixels_keep_their_own_sizes_and_mip_edges() -> Result<()> {
    let mut gpu = Gpu::headless()?;
    // 12x8, 6x4, 3x2, 1x1. Each of the last two still takes one block.
    let images = [Format::Bc3, Format::Bc5, Format::Bc7].map(|format| image(format, [12, 8, 1], 4, 160).unwrap());
    if gpu.features.contains(Features::TEXTURE_COMPRESSION_BC) {
        for image in &images {
            compare(&gpu, image.clone(), 160, 16)?;
        }
    }
    gpu.features.remove(Features::TEXTURE_COMPRESSION_BC);
    let mut table = Textures::default();
    for image in images {
        table.start(&gpu, &image)?;
        assert_eq!(table.advance_image(&gpu, &image, usize::MAX)?, (0, false));
        assert!(table.cancel(&image));
        assert!(table.finish(&image, true).is_err());
        #[cfg(feature = "models")]
        compare(&gpu, image, 508, 4)?;
        #[cfg(not(feature = "models"))]
        {
            table.start(&gpu, &image)?;
            assert!(table.finish(&image, true).unwrap_err().fix.contains("models"));
            assert!(!table.cancel(&image));
        }
    }
    Ok(())
}

#[test]
fn astc_uses_its_own_capability_and_preserves_every_layer_and_mip_edge() -> Result<()> {
    let mut gpu = Gpu::headless()?;
    let blit = gpu.blitter(OUTPUT);
    let features = gpu.features;
    for native in [true, false] {
        if native && !features.contains(Features::TEXTURE_COMPRESSION_ASTC) {
            continue;
        }
        gpu.features =
            features - if native { Features::TEXTURE_COMPRESSION_BC } else { Features::TEXTURE_COMPRESSION_ASTC };
        for format in [Format::Astc4, Format::Astc6] {
            assert_eq!(needs_decode(&gpu, format), !native);
            let b = format.block();
            let [wide, high] = [b * 3, b * 2];
            let levels = wide.ilog2() + 1;
            // Different constant blocks reveal a reordered layer, a clamped UV, or a missing last column.
            let color = |layer: u32, level: u32, x: u32, y: u32| {
                [(layer * 200 + level * 5) as u8, (x * 80) as u8, (y * 120) as u8, 255]
            };
            let size = |level: u32| [wide, high].map(|n| (n >> level).max(1));
            let mut bytes = Vec::new();
            let mut rgba = 0;
            for layer in 0..2 {
                for level in 0..levels {
                    let [w, h] = size(level);
                    rgba += (w * h * 4) as usize;
                    for y in 0..h.div_ceil(b) {
                        for x in 0..w.div_ceil(b) {
                            bytes.extend([0xfc, 0xfd, 255, 255, 255, 255, 255, 255]);
                            bytes.extend(color(layer, level, x, y).into_iter().flat_map(|c| [c, c]));
                        }
                    }
                }
            }
            let stored = bytes.len();
            let one =
                Pixels { size: [wide, high, 1], kind: TextureKind::D2, format, bytes: bytes[..stored / 2].to_vec() };
            let two = Pixels { size: [wide, high, 2], kind: TextureKind::Array, format, bytes };
            let image = Image::mipmapped(one, levels)?;
            let array = Image::mipmapped(two, levels)?;
            if !native && !cfg!(feature = "models") {
                assert!(upload(&gpu, &image, D2).unwrap_err().fix.contains("models"));
                continue;
            }
            let resident = if native { stored } else { rgba };
            compare(&gpu, image.clone(), resident / 2, if native { 16 } else { 4 })?;
            let mut table = Textures::default();
            let i = table.bind(&gpu, &array, TextureViewDimension::D2Array)?;
            assert_eq!(table.astc_bytes, (stored, resident));
            let texture = table.views[i].texture();
            assert_eq!(texture.format(), if native { format_of(format) } else { OUTPUT });
            for layer in 0..2 {
                for level in 0..levels {
                    let [w, h] = size(level);
                    let expected: Vec<_> = (0..w * h).flat_map(|i| color(layer, level, i % w / b, i / w / b)).collect();
                    assert_eq!(
                        read(&gpu, &blit, texture, layer, level)?,
                        expected,
                        "{format:?} {native} {layer} {level}"
                    );
                }
            }
            drop(array);
            table.collect();
            assert_eq!(table.astc_bytes, (0, 0));
        }
    }
    gpu.check()
}

#[cfg(feature = "models")]
#[test]
fn model_textures_keep_all_levels_of_one_layer_together() -> Result<()> {
    use agentengine_assets::{Assets, Root, Texture as Cooked, cook};
    let folder = std::env::temp_dir().join(format!("agentengine-mip-array-{}", std::process::id()));
    let source = folder.join("source");
    let out = folder.join("assets");
    std::fs::create_dir(&folder)?;
    std::fs::create_dir(&source)?;
    for color in ["red", "blue"] {
        std::fs::write(
            source.join(format!("{color}.svg")),
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><rect width="12" height="8" fill="{color}"/></svg>"#
            ),
        )?;
    }
    std::fs::write(source.join("assets.toml"), "array = [{ path = 'pair', layers = ['red.svg', 'blue.svg'] }]")?;
    let report = cook(&[Root::new("", source)], &out)?;
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    let cooked = Assets::open(out)?.get::<Cooked>("pair")?;
    std::fs::remove_dir_all(folder)?;
    assert_eq!((cooked.layers, cooked.levels), (2, 4));
    let image = crate::models::texture(&cooked)?;
    let gpu = Gpu::headless()?;
    let blit = gpu.blitter(OUTPUT);
    let view = upload(&gpu, &image, TextureViewDimension::D2Array)?;
    for layer in 0..2 {
        for level in 0..4 {
            assert_eq!(read(&gpu, &blit, view.texture(), layer, level)?, cooked.rgba(layer, level));
        }
    }
    gpu.check()
}

#[test]
fn one_budget_takes_over_a_warm_chain_and_leaves_the_others_alone() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut table = Textures::default();
    let a = image(Format::Rgba8, [5, 3, 1], 3, 72)?;
    let b = image(Format::Rgba8, [5, 3, 1], 3, 72)?;
    let c = Image::rgba8(3, 2, vec![7; 24])?;
    table.warm(&a);
    table.warm(&a);
    table.advance(&gpu, 21)?;
    table.start(&gpu, &a)?;
    table.start(&gpu, &c)?;
    assert_eq!(table.advance_image(&gpu, &c, 5)?, (4, false));
    table.warm(&b);
    table.advance(&gpu, usize::MAX)?;
    assert_eq!((table.resident(&a), table.resident(&b), table.resident(&c)), (None, Some(72), None));
    assert!(table.cancel(&c));
    assert!(table.advance_image(&gpu, &c, usize::MAX).is_err());
    assert_eq!(table.advance_image(&gpu, &a, usize::MAX)?, (52, true));
    let held = table.views[1].texture().clone();
    assert!(table.evict(&b));
    assert!(!table.evict(&b));
    assert_eq!(table.bind(&gpu, &a, D2)?, 0);
    assert_eq!(table.views[0].texture(), &held);
    table.warm(&b);
    assert_eq!(table.bind(&gpu, &b, D2)?, 1);
    table.start(&gpu, &c)?;
    assert_eq!(table.advance_image(&gpu, &c, usize::MAX)?, (24, true));
    drop((a, b, c));
    table.collect();
    assert!(table.views.is_empty());
    Ok(())
}

#[test]
fn bad_data_fails_before_allocation_and_other_dimensions_stay_synchronous() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut table = Textures::default();
    for (size, levels, format, n) in [
        ([u32::MAX, 1, 1], 1, Format::R8, 1),
        ([1, 0, 1], 1, Format::R8, 1),
        ([1, 1, 1], 0, Format::R8, 1),
        ([1, 1, 1], 33, Format::R8, 1),
        ([2, 1, 1], 2, Format::Rgba8, 11),
        ([1, 1, 2], 1, Format::Rgba8, 4),
        ([5, 4, 1], 1, Format::Bc5, 32),
        ([4, 4, 1], 2, Format::Bc7, 16),
        ([8, 12, 1], 1, Format::Astc6, 64),
        ([12, 12, 1], 2, Format::Astc6, 79),
        ([8, 4, 1], 1, Format::Astc4, 33),
    ] {
        let image =
            Image::Mipmapped(Arc::new(Pixels { size, kind: TextureKind::D2, format, bytes: vec![0; n] }), levels);
        assert!(!table.start(&gpu, &image).unwrap_err().fix.is_empty());
        assert!(table.bind(&gpu, &image, D2).is_err());
        table.warm(&image);
        assert_eq!(table.advance(&gpu, 32).is_err(), format.block() == 1);
        assert!(table.views.is_empty() && table.warming.is_empty());
    }
    let layers = |kind, n| Image::new(Pixels { size: [1, 1, n], kind, format: Format::R8, bytes: vec![1; n as usize] });
    for (size, n) in [([12, 12, 2], 159), ([12, 12, 2], 161), ([8, 12, 2], 160)] {
        let bad = || Pixels { size, kind: TextureKind::Array, format: Format::Astc6, bytes: vec![0; n] };
        assert!(Image::mipmapped(bad(), 2).is_err());
        let direct = Image::Mipmapped(Arc::new(bad()), 2);
        assert!(upload(&gpu, &direct, TextureViewDimension::D2Array).is_err());
    }
    for (image, view) in [
        (layers(TextureKind::Array, 2)?, TextureViewDimension::D2Array),
        (layers(TextureKind::D3, 2)?, TextureViewDimension::D3),
        (layers(TextureKind::Cube, 6)?, TextureViewDimension::Cube),
        (Image::White, D2),
        (Image::target(3, 2)?, D2),
    ] {
        assert_eq!(Textures::bytes(&gpu, &image)?, None);
        assert!(table.start(&gpu, &image).is_err());
        let i = table.bind(&gpu, &image, view)?;
        assert!(!table.evict(&image));
        assert_eq!(table.bind(&gpu, &image, view)?, i);
    }
    gpu.check()
}
