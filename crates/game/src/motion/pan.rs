//! How much of a slow pan is the movement of the camera, and how much is the picture itself crawling?
//! The camera moves by a quarter of a pixel, at one tick. Compare each picture with a fresh one of
//! the very same view at four times the resolution on both axes.
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::prelude::*;
use crate::session::Session;
use crate::{Smoothing, Sway};

const SIDE: u32 = 64;
const STEPS: u32 = 9;

#[derive(Clone, Reflect)]
struct Board {
    world: World,
}

impl Game for Board {
    const NAME: &str = "pan";
    type Command = ();

    fn settings(settings: &mut Settings) {
        settings.fine = false;
    }

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let eye = world.spawn("eye");
        world.with(eye, Camera::ortho(2.)).with(eye, Transform::default());
        let sky = world.spawn("sky");
        world.with(
            sky,
            Sky {
                sun: Some([55., 90.]),
                glow: Some(0.),
                shadow_distance: Some(8.),
                vignette: Some(0.),
                contrast: Some(1.),
                ..Sky::new(Mood::Studio)
            },
        );
        let white = Material::unshaded(Color::WHITE);
        let dark = Material::unshaded(Color::rgb(0.13, 0.13, 0.13));
        let mut put = |mesh, material, origin, turn| {
            let id = world.spawn_unnamed();
            world.with(id, mesh).with(id, material).with(id, Transform::at(origin).turned(Vec3::UP, turn));
            id
        };
        put(Mesh::plane(5., 3.), dark, Vec3::DOWN, 0.);
        // The same cutout, a texel and four texels across a pixel. The second uses the wind shader, at rest.
        let cut = Material { cut: 0.5, ..white.clone() };
        let near = put(Mesh::plane(1., 1.), cut.clone().texture("twigs.png", 1.), Vec3::new(-1.5, 0., -0.5), 0.);
        let far = put(Mesh::plane(1., 1.), cut.texture("twigs.png", 0.25), Vec3::new(-0.5, 0., -0.5), 0.);
        // A thin railing and a carved pattern that must stay sharp.
        for i in -3..=3 {
            let x = 0.5 + i as f32 * 0.11;
            put(Mesh::cuboid(0.012, 0.04, 0.84), white.clone(), Vec3::new(x, 0., -0.5), 13.);
        }
        put(Mesh::plane(1., 1.), white.texture("detail.png", 1.), Vec3::new(1.5, 0., -0.5), 0.);
        // The same rough stone in a matte and a polished finish, a shadow boundary and a mirror.
        for (x, roughness) in [(-1.5, 0.75), (-0.5, 0.14)] {
            let stone = Material {
                normal: Some("stone.png".into()),
                roughness,
                ..Material::color(Color::rgb(0.24, 0.22, 0.2))
            };
            put(Mesh::plane(1., 1.), stone, Vec3::new(x, 0., 0.5), 0.);
        }
        let slate = Material::color(Color::rgb(0.52, 0.47, 0.4));
        put(Mesh::plane(1., 1.), slate.clone(), Vec3::new(0.5, 0., 0.5), 0.);
        put(Mesh::cuboid(0.12, 0.08, 0.86), slate, Vec3::new(0.8, 0.4, 0.5), 8.);
        put(Mesh::ball(0.38), Material::metal(Color::WHITE).rough(0.08), Vec3::new(1.5, 0., 0.5), 0.);
        world.with(far, Sway { amount: 0., ..Sway::default() });
        world.rename(near, "card");
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

fn board() -> Result<(tempfile::TempDir, Host<Board>)> {
    let root = tempfile::tempdir().unwrap();
    let assets = root.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    let draw = |name: &str, sample: fn(u32, u32) -> [u8; 4]| {
        let rgba = (0..SIDE * SIDE).flat_map(|i| sample(i % SIDE, i / SIDE)).collect();
        Pixels { width: SIDE, height: SIDE, rgba }.write_png(assets.join(name))
    };
    draw("twigs.png", |x, y| {
        let stem = (x + y / 4) % 16 < 2;
        let leaf = (y + x * 2 / 3) % 14 < 4 && x % 16 < 12;
        [255, 255, 255, if stem || leaf { 255 } else { 0 }]
    })?;
    draw("detail.png", |x, y| {
        let v = if (x / 4 + y / 4).is_multiple_of(2) { 40 } else { 212 };
        [v, v, v, 255]
    })?;
    draw("stone.png", |x, y| {
        let n = x * 97 + y * 103 + x * y * 71;
        [80 + (n % 96) as u8, 80 + (n / 7 % 96) as u8, 245, 255]
    })?;
    let host = Host::new(Session::new(1, None, root.path().into())?);
    Ok((root, host))
}

// Test the mask before any sampling. A smaller level represents fractional coverage, even if
// cutting it at a single threshold would make the twigs disappear.
#[test]
fn the_smaller_levels_keep_the_area_of_the_leaves() -> Result<()> {
    let (_root, host) = board()?;
    let mask = host.session.base().library.texture("twigs.png");
    let agentengine_render::Texture::Mipmapped(image, levels) = mask else { panic!("no levels") };
    let mut texels = image.bytes.chunks_exact(4);
    let mut mean = |side: u32| {
        let count = side * side;
        texels.by_ref().take(count as usize).map(|p| f64::from(p[3])).sum::<f64>() / f64::from(count)
    };
    let base = mean(SIDE);
    assert_eq!(levels, SIDE.ilog2() + 1);
    for level in 1..levels {
        let there = mean(SIDE >> level);
        assert!((there - base).abs() < 2., "level {level} has mean alpha {there} instead of {base}");
    }
    Ok(())
}

fn frame(host: &mut Host<Board>, smoothing: Smoothing, scale: u32, step: u32) -> Result<Pixels> {
    let world = &mut host.session.state.game.world;
    let (sky, eye) = (world.find("sky").unwrap(), world.find("eye").unwrap());
    world.get_mut::<Sky>(sky).unwrap().smoothing = Some(smoothing);
    let x = (step as f32 * 0.25 - 1.) / SIDE as f32;
    world.insert(eye, Transform::at(Vec3::new(x, 4., 0.)).turned(Vec3::RIGHT, -90.));
    host.take(&Shot { bare: true, grain: false, ..Shot::new([4 * SIDE * scale, 2 * SIDE * scale]) })
}

#[derive(Debug)]
struct Error {
    still: f64,
    crawling: f64,
    detail: f64,
    bias: f64,
}

// Stay inside one panel through the whole pan. This board uses display colors, as does its resolve.
const INNER: u32 = SIDE - 10;
fn patch(tile: u32, image: &Pixels) -> Vec<f64> {
    let scale = image.width / (SIDE * 4);
    let mut out = Vec::new();
    for y in 0..INNER {
        for x in 0..INNER {
            let x = (x + 5 + tile % 4 * SIDE) * scale;
            let y = (y + 5 + tile / 4 * SIDE) * scale;
            let mut sum = [0.; 3];
            for j in 0..scale {
                for i in 0..scale {
                    let p = ((x + i + (y + j) * image.width) * 4) as usize;
                    for (channel, s) in sum.iter_mut().enumerate() {
                        *s += f64::from(image.rgba[p + channel]);
                    }
                }
            }
            out.extend(sum.map(|c| c / f64::from(scale * scale)));
        }
    }
    out
}

fn measure(tile: u32, pictures: &[Pixels], reference: &[Pixels]) -> Error {
    let (mut still, mut crawling, mut detail, mut bias) = (0., 0., 0., 0.);
    let mut previous: Vec<f64> = Vec::new();
    let row = 3 * INNER as usize;
    for (frame, fine) in pictures.iter().zip(reference) {
        let a = patch(tile, frame);
        let residual: Vec<_> = a.iter().zip(patch(tile, fine)).map(|(a, b)| a - b).collect();
        still += residual.iter().map(|r| r.abs()).sum::<f64>();
        // Subtract what the camera should have moved. A blurred image could score well here,
        // so also measure the contrast between neighbours on each axis.
        crawling += residual.iter().zip(&previous).map(|(r, p)| (r - p).abs()).sum::<f64>();
        let change = |a: &[f64], by: usize| a.iter().zip(&a[by..]).map(|(l, r)| (l - r).abs()).sum::<f64>();
        detail += change(&a, row) + a.chunks_exact(row).map(|line| change(line, 3)).sum::<f64>();
        bias += residual.iter().sum::<f64>();
        previous = residual;
    }
    let n = previous.len() as f64;
    let count = n * pictures.len() as f64;
    let neighbours = 2. * (n - row as f64) * pictures.len() as f64;
    Error { still: still / count, crawling: crawling / (count - n), detail: detail / neighbours, bias: bias / count }
}

#[test]
fn fast_cutouts_only_change_the_subpixel_mask() -> Result<()> {
    agentengine_testkit::at_night!();
    let (_root, mut host) = board()?;
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let original_sky = world.get::<Sky>(sky).unwrap().clone();
    let mut profile = original_sky.clone();
    assert!(!profile.fast_cutouts);
    profile.fast_cutouts = true;
    assert!(!Sky::between(&original_sky, &profile, 0.2).fast_cutouts);
    assert!(Sky::between(&original_sky, &profile, 0.8).fast_cutouts);
    world.get_mut::<Sky>(sky).unwrap().anisotropy = 8;
    profile.anisotropy = 8;
    let card = world.find("card").unwrap();
    world.insert(card, Transform::at(Vec3::new(-1.5, 0., -0.5)).turned(Vec3::RIGHT, 77.));
    let both = |host: &mut Host<Board>, fast| -> Result<_> {
        let selected = host.session.state.game.world.get_mut::<Sky>(sky).unwrap();
        if fast {
            selected.use_quality_of(&profile);
        } else {
            selected.fast_cutouts = false;
        }
        Ok((frame(host, Smoothing::Soft, 1, 3)?, frame(host, Smoothing::Best, 1, 3)?))
    };
    let (soft, original) = both(&mut host, false)?;
    let pipelines = host.painter()?.gpu.pipelines_made();
    let (cheap, quick) = both(&mut host, true)?;
    assert!(cheap == soft);
    assert!(patch(0, &quick) != patch(0, &original));
    for panel in 2..8 {
        assert!(patch(panel, &quick) == patch(panel, &original), "changed panel {panel}");
    }
    let (soft_again, restored) = both(&mut host, false)?;
    assert!(original == restored && soft == soft_again);
    assert_eq!(host.painter()?.gpu.pipelines_made(), pipelines);
    Ok(())
}

#[test]
fn the_edges_of_leaves_crawl_less_during_a_slow_pan() -> Result<()> {
    agentengine_testkit::at_night!();
    let (_root, mut host) = board()?;
    let mut pan = |how, scale| (0..STEPS).map(|i| frame(&mut host, how, scale, i)).collect::<Result<Vec<_>>>();
    let reference = pan(Smoothing::None, 4)?;
    let samples = pan(Smoothing::Samples, 1)?;
    let best = pan(Smoothing::Best, 1)?;
    let ready = host.painter()?.gpu.pipelines_made();
    let replay = frame(&mut host, Smoothing::Best, 1, 0)?;
    assert_eq!(host.painter()?.gpu.pipelines_made(), ready);
    assert!(replay == best[0], "the previous view left a trail");
    assert!(host.session.log(Tick(0)).is_empty(), "{:?}", host.session.log(Tick(0)));
    let names = ["near cut", "far cut", "rail", "detail", "stone", "polished stone", "shadow", "mirror"];
    for (i, name) in names.into_iter().enumerate() {
        let score = |pictures: &[Pixels]| measure(i as u32, pictures, &reference);
        let (a, b, fine) = (score(&samples), score(&best), score(&reference));
        println!("{name}: samples {a:.2?}, best {b:.2?}, reference detail {:.2}", fine.detail);
        if i < 2 {
            assert!(b.still < a.still * 0.75 && b.crawling < a.crawling * 0.75, "{name}: {a:?} {b:?}");
            assert!(b.bias.abs() < 10., "{name} changed its area: {b:?}");
        }
        assert!(fine.detail > 0.1 && b.detail > 0.75 * fine.detail, "{name} lost detail: {b:?}");
    }
    Ok(())
}
