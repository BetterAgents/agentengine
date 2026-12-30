use super::*;
use crate::host::Host;
use crate::picture::{Pixels as Photo, Shot};
use crate::session::Session;
use crate::{Game, Material, Mesh, Mood, Sight as View, Sky, Start, Step};
use agentengine_core::Result;
use agentengine_land::{Bank, Blade, Habitat, Landform, Limits, Plant, Scatter, Terrain, TerrainLook, Wind};
use agentengine_reflect::Reflect;
use agentengine_world::{Transform, World};
use std::path::Path;

#[derive(Clone, Reflect)]
struct Patch {
    world: World,
}
impl Game for Patch {
    const NAME: &str = "patch";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

fn patch(root: &Path) -> Host<Patch> {
    std::fs::create_dir_all(root.join("assets")).unwrap();
    let mut host = Host::<Patch>::new(Session::new(1, None, root.into()).unwrap());
    let world = &mut host.session.state.game.world;
    let sky = world.spawn("sky");
    world.with(
        sky,
        Sky {
            sun: Some([16., 0.]),
            sun_color: Some(Color::WHITE),
            glow: Some(0.),
            fog: Some(0.),
            ambient: 0.15,
            occlusion: 0.,
            contrast: Some(1.),
            vignette: Some(0.),
            shadow_distance: Some(8.),
            color: Some(Color::BLACK),
            ..Sky::new(Mood::Studio)
        },
    );
    host
}

fn take(host: &mut Host<Patch>, name: &str, eye: Vec3, target: Vec3) -> Photo {
    let sight = View::Free { eye, target, fov: 44. };
    let image = host.take(&Shot { sight, ..Shot::new([320, 180]) }).unwrap();
    if let Some(dir) = std::env::var_os("AGENTENGINE_GRASS_PICTURES") {
        image.write_png(Path::new(&dir).join(format!("{name}.png"))).unwrap();
    }
    image
}

#[test]
fn a_leaf_transmits_sunlight_but_a_wall_behind_it_still_blocks_the_sun() {
    let root = tempfile::tempdir().unwrap();
    // A narrow leaf in a transparent square, with its midrib in the middle of the picture.
    let rgba = (0..64 * 64)
        .flat_map(|i| {
            let x = (i % 64) as f32 / 32. - 1.;
            let y = (i / 64) as f32 / 32. - 1.;
            let green = if x.abs() < 0.05 { 195 } else { 165 };
            [70, green, 45, if x.abs() < 0.53 * (1. - y * y) { 255 } else { 0 }]
        })
        .collect();
    let leaf = Photo { width: 64, height: 64, rgba };
    std::fs::create_dir_all(root.path().join("assets")).unwrap();
    leaf.write_png(root.path().join("assets/leaf.png")).unwrap();
    let mut host = patch(root.path());
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    let card = world.spawn("card");
    let material = Material {
        texture: Some("leaf.png".into()),
        tile: 2.,
        color: Color::WHITE,
        roughness: 0.9,
        cut: 0.5,
        ..Material::default()
    };
    world
        .with(card, Mesh::plane(2., 2.))
        .with(card, material)
        .with(card, Transform::default().turned(Vec3::RIGHT, 90.));
    let see = |host: &mut Host<Patch>, name| take(host, name, Vec3::BACK * 3., Vec3::ZERO);
    let green = |picture: &Photo, x| picture.rgba[(90 * 320 + x) * 4 + 1];
    let opaque = see(&mut host, "opaque");
    host.session.state.game.world.get_mut::<Material>(card).unwrap().through = 0.55;
    let thin = see(&mut host, "through");
    let (before, after) = (green(&opaque, 160usize), green(&thin, 160));
    assert!(after > before + 25, "backlight {before} -> {after}");
    assert_eq!(green(&thin, 100), green(&opaque, 100), "a hole stays a hole");
    let world = &mut host.session.state.game.world;
    world.get_mut::<Sky>(sky).unwrap().sun = Some([16., 180.]);
    let front = green(&see(&mut host, "front"), 160);
    assert!(front > after, "{before} {after} {front}");
    let world = &mut host.session.state.game.world;
    world.get_mut::<Sky>(sky).unwrap().sun = Some([16., 0.]);
    let wall = world.spawn("wall");
    world.with(wall, Transform::at(Vec3::new(0., 0.3, -1.))).with(wall, Mesh::cuboid(2., 2., 0.1));
    let blocked = green(&see(&mut host, "blocked"), 160);
    assert!(blocked.abs_diff(before) < 12, "opaque {before}, backlit {after}, blocked {blocked}");
}

#[test]
fn grass_is_still_until_the_wind_can_bend_it() {
    let root = tempfile::tempdir().unwrap();
    let mut host = patch(root.path());
    let world = &mut host.session.state.game.world;
    let patch = world.spawn("meadow");
    let wind = Wind { strength: 0.8, gusts: 0.65, ..Wind::default() };
    let grass = Grass { height: 0.45, width: 0.035, density: 85., distance: 15., ..Grass::default() };
    let terrain = Terrain { kind: Landform::Flat, rough: 0., size: Vec2::splat(5.), ..Terrain::default() };
    let look =
        TerrainLook { bank: Some(Bank { size: Some(Vec2::new(1., 8.)), ..Bank::default() }), ..TerrainLook::default() };
    world.with(patch, Transform::default()).with(patch, terrain).with(patch, look).with(patch, grass).with(patch, wind);
    let see = |host: &mut Host<Patch>, name| take(host, name, Vec3::new(0., 0.9, 3.), Vec3::UP * 0.22);
    let old = see(&mut host, "old");
    let grass = host.session.state.game.world.get_mut::<Grass>(patch).unwrap();
    grass.blade = Some(Blade::default());
    let visible = see(&mut host, "blades");
    assert!(visible.mismatches(&old).unwrap() > 100);
    let tufts = |host: &mut Host<Patch>, amount| {
        host.session.state.game.world.get_mut::<Grass>(patch).unwrap().blade.as_mut().unwrap().tufts = amount;
    };
    tufts(&mut host, 0.91);
    let grouped = see(&mut host, "grouped");
    assert!(grouped.mismatches(&visible).unwrap() > 500);
    let _ = take(&mut host, "far", Vec3::new(0., 2., 11.), Vec3::UP * 0.22);
    assert_eq!(see(&mut host, "same-roots").mismatches(&grouped).unwrap(), 0);
    tufts(&mut host, 0.);
    let other = take(&mut host, "reverse", Vec3::new(0., 0.9, -3.), Vec3::UP * 0.22);
    assert!(other.mismatches(&visible).unwrap() > 1000);
    assert_eq!(see(&mut host, "return").mismatches(&visible).unwrap(), 0);
    host.session.state.game.world.get_mut::<Grass>(patch).unwrap().blade.as_mut().unwrap().stiffness = 1.;
    let stiff = see(&mut host, "stiff");
    for _ in 0..18 {
        host.session.step();
    }
    assert_eq!(see(&mut host, "still").mismatches(&stiff).unwrap(), 0);
    #[cfg(feature = "physics")]
    {
        let world = &mut host.session.state.game.world;
        let walker = world.spawn("walker");
        world.with(walker, Transform::at(Vec3::BACK * 0.55)).with(walker, crate::physics::Character::default());
        let walked = see(&mut host, "parted").mismatches(&stiff).unwrap();
        assert!((100..30_000).contains(&walked), "the walker should only part nearby grass, changed {walked}");
        host.session.state.game.world.despawn(walker);
        assert_eq!(see(&mut host, "recovered").mismatches(&stiff).unwrap(), 0);
    }
    let grass = host.session.state.game.world.get_mut::<Grass>(patch).unwrap();
    grass.blade = Some(Blade::default());
    assert!(see(&mut host, "gust").mismatches(&visible).unwrap() > 100);
    let world = &mut host.session.state.game.world;
    let limits = Limits { habitat: Some(Habitat { moisture: [0., 1.], ..Habitat::default() }), ..Limits::default() };
    world.get_mut::<Grass>(patch).unwrap().limits = limits.clone();
    let masked = see(&mut host, "moisture");
    for (name, plant, seed) in [("ferns", Plant::Fern, 1), ("sedges", Plant::Sedge, 2)] {
        let world = &mut host.session.state.game.world;
        let entity = world.spawn(name);
        let scatter = Scatter {
            plant,
            seed,
            limits: limits.clone(),
            density: 180.,
            spacing: 0.4,
            through: Some(0.4),
            size: [1., 1.8],
            ..Scatter::default()
        };
        world.with(entity, Transform::default()).with(entity, scatter);
        world.attach(entity, Some(patch)).unwrap();
    }
    let grown = see(&mut host, "herbs");
    assert!(masked.mismatches(&grown).unwrap() > 100);
}

#[test]
fn a_pan_across_a_detail_change_keeps_the_patch_covered() {
    let root = tempfile::tempdir().unwrap();
    let mut host = patch(root.path());
    let world = &mut host.session.state.game.world;
    let meadow = world.spawn("grass");
    world.with(meadow, Transform::default()).with(meadow, Wind { strength: 0., ..Wind::default() });
    let save = std::env::var_os("AGENTENGINE_GRASS_PICTURES").is_some();
    let mut sweep = |name, blade| {
        let grass = Grass {
            blade,
            width: 0.028,
            height: 0.54,
            density: 135.,
            area: Some(Vec2::new(9., 4.)),
            color: Some(Color::hex(0x397632ff)),
            tips: Some(Color::hex(0x90be55ff)),
            dry: 0.,
            ..Grass::default()
        };
        host.session.state.game.world.insert(meadow, grass);
        // A pixel spans twice the initial detail scale at 5.67 m. Cross that distance
        // while moving sideways. The clock stays still to isolate the camera.
        let pan = |i| {
            let x = (i as f32 - 7.5) * 0.015;
            let eye = Vec3::new(x, 0.72, 5.36 + i as f32 * 0.042);
            take(&mut host, &format!("pan-{name}-{i:02}"), eye, Vec3::new(x, 0.26, 0.))
        };
        (0..16)
            .filter(|i| save || i % 5 == 0)
            .map(pan)
            .map(|picture| {
                picture
                    .rgba
                    .chunks_exact(4)
                    .filter(|p| p[1] > p[0].saturating_add(12) && p[1] > p[2].saturating_add(12))
                    .count()
            })
            .collect::<Vec<_>>()
    };
    let old = sweep("old", None);
    let blades = sweep("blades", Some(Blade::default()));
    assert!(old.iter().all(|&n| n > 500) && blades.iter().all(|&n| n > 500), "{old:?}, {blades:?}");
    for (&a, &b) in old.iter().zip(&blades) {
        assert!(a.abs_diff(b) < a / 8, "the clumps should keep the meadow dense: {old:?}, {blades:?}");
    }
    for pair in blades.windows(2) {
        assert!(pair[0].abs_diff(pair[1]) < pair[0] / 8, "a sudden change of coverage: {blades:?}");
    }
}

#[test]
fn a_sparse_mask_keeps_its_last_partial_cell() {
    let mut cover = Cover { columns: 5, bytes: vec![0; 15], ..Cover::default() };
    cover.bytes[14] = 255;
    let pyramid = Pyramid::new(&cover);
    assert!(pyramid.any([0., 0.], [1., 1.]));
    assert!(pyramid.any([0.8, 0.7], [1., 1.]));
    assert!(!pyramid.any([0., 0.], [0.3, 0.4]));
}

#[test]
fn a_cloud_reaches_grass_beyond_the_last_shadow_map() {
    let root = tempfile::tempdir().unwrap();
    let mut host = patch(root.path());
    let world = &mut host.session.state.game.world;
    let patch = world.spawn("meadow");
    let sky = world.find("sky").unwrap();
    world.get_mut::<Sky>(sky).unwrap().shadows = false;
    let grass = Grass {
        blade: Some(Blade::default()),
        height: 0.65,
        width: 0.045,
        density: 85.,
        distance: 15.,
        ..Grass::default()
    };
    let terrain = Terrain { kind: Landform::Flat, rough: 0., size: Vec2::splat(5.), ..Terrain::default() };
    world.with(patch, Transform::default()).with(patch, terrain).with(patch, TerrainLook::default()).with(patch, grass);
    let mut see = |name, cover| {
        host.session.state.game.world.get_mut::<Sky>(sky).unwrap().cover = cover;
        take(&mut host, name, Vec3::new(0., 0.35, 3.), Vec3::UP * 0.35)
    };
    let layer = crate::Cover { amount: 1., shade: 1., size: 64., height: 120., ..Default::default() };
    let clear = see("grass-clear", None);
    let dark = see("grass-shadow", Some(layer));
    let back = see("grass-again", None);
    assert!(clear == back);
    // Above the horizon only blades and black sky are visible. A change of the soil cannot count here.
    let green = |picture: &Photo| picture.rgba[..90 * 320 * 4].chunks_exact(4).map(|p| u64::from(p[1])).sum::<u64>();
    assert!(green(&clear) > green(&dark) + 1000, "{} vs {}", green(&clear), green(&dark));
}

#[test]
fn a_distance_without_an_end_is_all_of_the_meadow() {
    // Patches of 10 metres over a meadow of 100, whose edge is 40 metres from patch 0.
    let across = |distance| patches(-40., 100., 2., 10., distance);
    assert_eq!(across(1e30), across(500.));
    assert!(across(1e30).count() < 20);
    for i in -100..100 {
        let low = -40. + 10. * i as f64;
        assert!(!(low + 12. > 0. && low - 2. < 100.) || across(1e30).contains(&i), "{i}");
    }
    // A near end counts, a meadow far away has none, and one without an end has only so many.
    assert_eq!(across(20.), 1..=2);
    assert_eq!(patches(1e30, 100., 2., 10., 1e30).count(), 0);
    assert!(patches(0., 1e30, 2., 10., 1e30).count() < 1000);
}
