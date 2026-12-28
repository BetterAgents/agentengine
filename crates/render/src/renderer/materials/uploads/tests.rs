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
fn read(gpu: &Gpu, blit: &util::TextureBlitter, texture: &Texture, level: u32) -> Result<Vec<u8>> {
    let view = texture.create_view(&TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    });
    let size = texture.size().mip_level_size(level, TextureDimension::D2);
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
    let streamed = table.views[0].texture();
    let direct = upload(gpu, &image, D2)?;
    assert_eq!(streamed.format(), direct.texture().format());
    assert_eq!(streamed.mip_level_count(), direct.texture().mip_level_count());
    let blit = gpu.blitter(OUTPUT);
    for level in 0..streamed.mip_level_count() {
        assert_eq!(read(gpu, &blit, streamed, level)?, read(gpu, &blit, direct.texture(), level)?, "mip {level}");
    }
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
