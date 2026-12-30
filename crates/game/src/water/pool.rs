//! A checkerboard bed with three steps, two stones, a measuring staff and a foreground occluder.
use super::{Water, WaterCurrent, WaterFlow, WaterKind, WaterOptics, WaterView};
use crate::host::Host;
use crate::picture::{Pixels, Shot};
use crate::session::Session;
use crate::{Camera, Game, Material, Mesh, Mood, Sight, Sky, Start, Step, Tone};
use agentengine_core::{Color, Result, Vec2, Vec3};
use agentengine_reflect::Reflect;
use agentengine_world::{Entity, Transform, World};

#[derive(Clone, Reflect)]
struct Pool {
    world: World,
}

impl Game for Pool {
    const NAME: &str = "pool";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

fn pool(folder: &std::path::Path) -> (Host<Pool>, Entity) {
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    let mut host = Host::<Pool>::new(Session::new(1, None, folder.into()).unwrap());
    let world = &mut host.session.state.game.world;
    let sky = world.spawn("sky");
    world.with(
        sky,
        Sky {
            sun_energy: 0.,
            shadows: false,
            fog: Some(0.),
            glow: Some(0.),
            contrast: Some(1.),
            vignette: Some(0.),
            occlusion: 0.,
            ..Sky::new(Mood::Day)
        },
    );
    let eye = world.spawn("eye");
    world.with(eye, Camera::ortho(4.)).with(eye, Transform::at(Vec3::new(0., 5., 0.)).turned(Vec3::RIGHT, -90.));
    let mut put = |name: &str, mesh: Mesh, color, at| {
        let entity = world.spawn(name);
        world.with(entity, mesh).with(entity, Material::unshaded(color)).with(entity, Transform::at(at));
    };
    for x in 0..12 {
        let depth = [0.25, 0.75, 1.5][x / 4];
        for z in 0..8 {
            let shade = if (x + z) % 2 == 0 { 0.9 } else { 0.12 };
            let at = Vec3::new(x as f32 * 0.5 - 2.75, -depth - 0.05, z as f32 * 0.5 - 1.75);
            put("tile", Mesh::cuboid(0.5, 0.1, 0.5), Color::rgb(shade, shade, shade), at);
        }
    }
    put("pale", Mesh::ball(0.18), Color::WHITE, Vec3::new(-0.6, -0.57, -1.2));
    put("dark", Mesh::ball(0.18), Color::BLACK, Vec3::new(0.6, -0.57, -1.2));
    put("staff", Mesh::cuboid(0.12, 1.55, 0.12), Color::rgb(0., 1., 0.), Vec3::new(0., 0.025, -0.5));
    put("near", Mesh::cuboid(0.17, 0.5, 0.12), Color::rgb(1., 0., 0.), Vec3::new(-0.55, 0.58, 1.));
    put("wall", Mesh::cuboid(0.9, 1.35, 0.12), Color::rgb(0., 0., 1.), Vec3::new(0.8, 0.78, -1.65));
    let sheet = world.spawn("water");
    let water = Water { waves: Some(0.), foam: 0., clear: 0.75, ..Water::default() };
    world.with(sheet, water).with(sheet, Transform::default());
    (host, sheet)
}

fn shot(host: &mut Host<Pool>, name: &str, sight: Sight) -> Pixels {
    let image = host.take(&Shot { sight, ..Shot::new([240, 160]) }).unwrap();
    if let Some(folder) = std::env::var_os("AGENTENGINE_WATER_PICTURES") {
        image.write_png(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
    image
}

fn rgb(image: &Pixels, x: usize, y: usize) -> [u8; 3] {
    image.rgba[(y * image.width as usize + x) * 4..][..3].try_into().unwrap()
}

#[test]
fn a_step_of_one_half_distance_halves_the_light_in_each_channel() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let mut optics =
        WaterOptics { scatter: Some(Color::BLACK), view: WaterView::Transmission, ..WaterOptics::default() };
    host.session.state.game.world.with(sheet, optics);
    let image = shot(&mut host, "transmission", Sight::Game);
    // Normal incidence transmits 98%. After another 0.75 m or 1.5 m, 49% and 24.5% remain in linear light.
    let light = [10, 90, 170].map(|x| rgb(&image, x, 90)[0]);
    for (value, expected) in light.into_iter().zip([228, 186, 136]) {
        assert!(value.abs_diff(expected) < 5, "{light:?}");
    }
    optics.half_distance = Some(Vec3::new(0.375, 0.75, 1.5));
    host.session.state.game.world.with(sheet, optics);
    let tinted = shot(&mut host, "absorption", Sight::Game);
    let [r, g, b] = rgb(&tinted, 90, 90);
    assert!(r.abs_diff(136) < 5 && g.abs_diff(186) < 5 && b.abs_diff(215) < 5, "{r} {g} {b}");
    optics.half_distance = None;
    optics.view = WaterView::Surface;
    host.session.state.game.world.with(sheet, optics);
    let bed = shot(&mut host, "steps", Sight::Game);
    let [near, middle, far] = [10, 90, 170].map(|x| rgb(&bed, x, 90)[0].abs_diff(rgb(&bed, x + 20, 90)[0]));
    assert!(near > middle && middle > far && far > 40, "{near} {middle} {far}");
    for _ in 0..10 {
        host.session.step();
    }
    assert_eq!(shot(&mut host, "still", Sight::Game).mismatches(&bed).unwrap(), 0);
    let mut flow = WaterFlow::default();
    flow.splash(Vec3::new(-0.4, 0., 0.4), host.session.tick.seconds(), 1.);
    host.session.state.game.world.with(sheet, flow);
    for _ in 0..10 {
        host.session.step();
    }
    let disturbed = shot(&mut host, "impact", Sight::Game);
    let changed = bed.mismatches(&disturbed).unwrap();
    assert!((20..1500).contains(&changed), "{changed} pixels");
    for _ in 0..110 {
        host.session.step();
    }
    assert_eq!(shot(&mut host, "settled", Sight::Game).mismatches(&bed).unwrap(), 0);
}

fn side(angle: f32) -> Sight {
    let eye = Vec3::new(0., 1.25, 3.);
    Sight::Free { eye, target: eye + Vec3::new(0., -angle.to_radians().tan(), -1.), fov: 55. }
}

#[test]
fn the_staff_bends_without_copying_the_foreground_and_the_mirror_fades_at_the_edge() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let original = shot(&mut host, "classic", side(20.));
    let mut optics = WaterOptics { scatter: Some(Color::BLACK), ..WaterOptics::default() };
    host.session.state.game.world.with(sheet, optics);
    let clear = shot(&mut host, "clear", side(20.));
    let mut water = *host.session.state.game.world.get::<Water>(sheet).unwrap();
    water.bend = 0.;
    host.session.state.game.world.with(sheet, water);
    let straight = shot(&mut host, "straight", side(20.));
    let staff = |image: &Pixels| {
        (0..160)
            .rfind(|y| {
                let [r, g, b] = rgb(image, 120, *y);
                g > r.max(b).saturating_add(60)
            })
            .unwrap()
    };
    let (bent, full) = (staff(&clear), staff(&straight));
    assert!(bent > 78 && bent + 3 < full, "staff ends at {bent} and {full}");
    // A resolved edge can have different background colours. Every visibly red pixel must still belong
    // to the original silhouette, even when the camera moves by fractions of a texel.
    let no_leak = |plain: &Pixels, bent: &Pixels| {
        let red = |p: &[u8]| p[0].saturating_sub(p[1].max(p[2]));
        let pairs = plain.rgba.chunks_exact(4).zip(bent.rgba.chunks_exact(4));
        let mut covered = 0;
        for (i, (a, b)) in pairs.enumerate() {
            if red(b) > 60 {
                assert!(red(a) > 15, "red leaked at {} {}", i % 240, i / 240);
                covered += 1;
            }
        }
        assert!(covered > 100);
    };
    no_leak(&straight, &clear);
    for i in 1..=3 {
        let eye = Vec3::new(0.01 * i as f32, 1.25, 3.);
        let sight = Sight::Free { eye, target: Vec3::new(0., 0., -0.5), fov: 55. };
        let plain = shot(&mut host, &format!("plain-{i}"), sight.clone());
        water.bend = 1.;
        host.session.state.game.world.with(sheet, water);
        let bent = shot(&mut host, &format!("pan-{i}"), sight);
        no_leak(&plain, &bent);
        water.bend = 0.;
        host.session.state.game.world.with(sheet, water);
    }
    water.bend = 1.;
    water.mirror = true;
    host.session.state.game.world.with(sheet, water);
    let mut inspect = |view, name: &str, angle| {
        optics.view = view;
        host.session.state.game.world.with(sheet, optics);
        shot(&mut host, name, side(angle))
    };
    let refraction = inspect(WaterView::Refraction, "refraction", 20.);
    assert!(rgb(&refraction, 99, 104)[0] > 190);
    let hit = inspect(WaterView::Hit, "hit", 20.);
    let reflection = inspect(WaterView::Reflection, "reflection", 20.);
    let fallback = inspect(WaterView::Fallback, "fallback", 20.);
    let mut blue = 0;
    for y in 76..130 {
        for x in 130..192 {
            if rgb(&hit, x, y)[0] == 255 && rgb(&reflection, x, y)[2] > rgb(&fallback, x, y)[2].saturating_add(20) {
                blue += 1;
            }
        }
    }
    assert!(blue > 40, "{blue} reflected pixels");
    // The wall leaves through the top. Its reflection is still in the picture, so the sky must take its place.
    let mut fading = 0;
    let mut last = 240 * 160;
    for pitch in [20, 25, 30, 35, 40, 45] {
        let image = inspect(WaterView::Confidence, &format!("confidence-{pitch}"), pitch as f32);
        let mut sure = 0;
        for y in 0..140 {
            for x in 132..184 {
                let [r, g, b] = rgb(&image, x, y);
                if r == g && g == b {
                    fading += usize::from((15..240).contains(&r));
                    sure += usize::from(r >= 240);
                }
            }
        }
        assert!(sure <= last + 20, "a lost reflection grew at {pitch}");
        last = sure;
    }
    assert!(fading > 30 && last == 0, "{fading} fading pixels, {last} still confident");
    let gone = inspect(WaterView::Reflection, "mirror-offscreen", 45.);
    let sky = inspect(WaterView::Fallback, "sky-offscreen", 45.);
    assert_eq!(rgb(&gone, 146, 18), rgb(&sky, 146, 18));
    // A cut back must not use stale camera or reflection data.
    assert_eq!(inspect(WaterView::Reflection, "return", 20.).mismatches(&reflection).unwrap(), 0);
    host.session.state.game.world.remove::<WaterOptics>(sheet);
    water.mirror = false;
    host.session.state.game.world.with(sheet, water);
    assert_eq!(shot(&mut host, "classic-return", side(20.)).mismatches(&original).unwrap(), 0);
}

#[test]
fn a_submerged_strip_leaves_no_second_copy_at_the_unbent_position() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    for e in world.having::<&Mesh>() {
        world.despawn(e);
    }
    let bed = world.spawn("bed");
    world
        .with(bed, Mesh::plane(14., 14.))
        .with(bed, Material::unshaded(Color::rgb(0.33, 0.33, 0.33)))
        .with(bed, Transform::at(Vec3::new(0., -0.78, 0.)));
    let strip = world.spawn("strip");
    world
        .with(strip, Mesh::cuboid(0.6, 0.012, 0.09))
        .with(strip, Material::unshaded(Color::rgb(0., 1., 0.)))
        .with(strip, Transform::at(Vec3::new(0., -0.105, 0.)));
    world.with(sheet, WaterOptics { scatter: Some(Color::BLACK), ..WaterOptics::default() });
    // A narrow strip, suspended well above the bed. Rays just missing it need a longer search.
    let green = |image: &Pixels| -> Vec<usize> {
        (0..160)
            .filter(|&y| {
                let [r, g, b] = rgb(image, 120, y);
                g > r.max(b).saturating_add(75)
            })
            .collect()
    };
    for (n, z) in [0.94, 1., 1.06].into_iter().enumerate() {
        let take = |host: &mut Host<Pool>, bend, name: &str| {
            host.session.state.game.world.get_mut::<Water>(sheet).unwrap().bend = bend;
            let eye = Vec3::new(0., 0.63, z);
            let sight = Sight::Free { eye, target: Vec3::new(0., -0.08, 0.), fov: 32. };
            shot(host, &format!("strip-{n}-{name}"), sight)
        };
        let straight = green(&take(&mut host, 0., "straight"));
        let bent = green(&take(&mut host, 1., "bent"));
        assert!(straight.len() >= 6 && bent.len() >= 6);
        assert!(bent.windows(2).all(|pair| pair[1] == pair[0] + 1), "{bent:?}");
        assert!(bent[0] + 2 < straight[0], "{straight:?}, {bent:?}");
        assert!(bent.last().unwrap() + 2 < *straight.last().unwrap(), "{straight:?}, {bent:?}");
    }
}

#[test]
fn the_live_mirror_keeps_the_wall_after_it_leaves_the_frame_and_follows_edits() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let mut optics = WaterOptics { view: WaterView::Planar, ..Default::default() };
    let world = &mut host.session.state.game.world;
    let wall = world.find("wall").unwrap();
    world.with(sheet, optics);
    let blue = |image: &Pixels| image.rgba.chunks_exact(4).filter(|v| v[2] > 150 && v[0] < 15 && v[1] < 15).count();
    let before = shot(&mut host, "mirror-off", side(45.));
    // At this pitch even the base of the wall is above the top edge.
    assert_eq!(blue(&before), 0);
    optics.planar = Some(super::WaterMirror { size: 256, ..Default::default() });
    host.session.state.game.world.with(sheet, optics);
    for angle in [20, 30, 35, 40, 45] {
        let image = shot(&mut host, &format!("mirror-{angle}"), side(angle as f32));
        assert!(blue(&image) > 100, "pitch {angle} had {} blue pixels", blue(&image));
    }
    let original = shot(&mut host, "mirror-again", side(45.));
    host.session.state.game.world.with(wall, crate::NoReflection);
    assert_eq!(blue(&shot(&mut host, "mirror-excluded", side(45.))), 0);
    host.session.state.game.world.remove::<crate::NoReflection>(wall);
    assert_eq!(shot(&mut host, "mirror-included", side(45.)).mismatches(&original).unwrap(), 0);
    let wall_at = |y| Transform::at(Vec3::new(0.8, y, -1.65));
    host.session.state.game.world.with(wall, wall_at(-1.));
    assert_eq!(blue(&shot(&mut host, "mirror-buried", side(45.))), 0);
    host.session.state.game.world.with(wall, wall_at(0.78));
    // A different direction and a different projection cannot leave the old image behind.
    let overhead = shot(&mut host, "mirror-overhead", Sight::Game);
    assert!(overhead.rgba[4 * 240 * 40..].chunks_exact(4).all(|pixel| pixel[2] < 150));
    assert_eq!(shot(&mut host, "mirror-return", side(45.)).mismatches(&original).unwrap(), 0);
    optics.planar.as_mut().unwrap().layers = 0;
    host.session.state.game.world.with(sheet, optics);
    assert_eq!(shot(&mut host, "mirror-hidden", side(45.)).mismatches(&before).unwrap(), 0);
    optics.planar = None;
    host.session.state.game.world.with(sheet, optics);
    assert_eq!(shot(&mut host, "mirror-removed", side(45.)).mismatches(&before).unwrap(), 0);
}

#[test]
fn a_reflected_wall_uses_the_current_shadow_even_on_the_first_picture() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    let sun = world.find("sky").unwrap();
    world.with(
        sun,
        Sky {
            sun: Some([45., 180.]),
            shadows: true,
            ambient: 0.2,
            shadow_distance: Some(12.),
            glow: Some(0.),
            fog: Some(0.),
            occlusion: 0.,
            ..Sky::new(Mood::Day)
        },
    );
    let wall = world.find("wall").unwrap();
    world.with(wall, Material::color(Color::rgb(0.65, 0.65, 0.65)));
    world.with(sheet, WaterOptics { view: WaterView::Planar, planar: Some(Default::default()), ..Default::default() });
    let awning = world.spawn("awning");
    world.with(awning, Mesh::cuboid(1.85, 0.1, 2.4));
    let mut capture = |x, name| {
        host.session.state.game.world.with(awning, Transform::at(Vec3::new(x, 2.45, 0.)));
        shot(&mut host, name, side(45.))
    };
    let covered = capture(0.8, "covered");
    let open = capture(20., "open");
    let back = capture(0.8, "covered-again");
    let mut changed = 0;
    for y in 2..32 {
        for x in 130..170 {
            if rgb(&open, x, y)[1] > rgb(&covered, x, y)[1].saturating_add(40) {
                changed += 1;
            }
        }
    }
    assert!(changed > 100, "only {changed} pixels of the reflected wall brightened");
    assert_eq!(back.mismatches(&covered).unwrap(), 0);
}

#[test]
fn tea_coloured_and_rough_water_keep_the_bed_and_move_with_the_tick() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    let mut optics = WaterOptics {
        half_distance: Some(Vec3::new(1.4, 0.68, 0.3)),
        scatter: Some(Color::rgb(0.26, 0.15, 0.06)),
        ..WaterOptics::default()
    };
    world.with(sheet, optics);
    let amber = shot(&mut host, "tannin", Sight::Game);
    let [r, g, b] = rgb(&amber, 90, 90);
    assert!(r > g && g > b && r > 100, "{r} {g} {b}");
    let water = Water {
        kind: WaterKind::Stream,
        mirror: true,
        waves: Some(0.045),
        flow: [0.35, 130.],
        foam: 0.03,
        ..Water::default()
    };
    let world = &mut host.session.state.game.world;
    let sky = world.find("sky").unwrap();
    world.with(sky, Sky { tone: Some(Tone::Agx), fog: Some(16.), glow: Some(0.), ..Sky::new(Mood::Day) });
    optics.half_distance = None;
    optics.scatter = None;
    world.with(sheet, water).with(sheet, optics);
    let before = shot(&mut host, "rough", side(27.));
    let current = WaterCurrent { at: Vec2::new(-0.3, 0.4), flow: [0.85, 45.], radius: 0.6, turbulence: 0.75 };
    host.session.state.game.world.with(sheet, WaterFlow { currents: vec![current], ..WaterFlow::default() });
    let first = shot(&mut host, "bend", side(27.));
    let changed = before.mismatches(&first).unwrap();
    assert!((20..4000).contains(&changed), "{changed} pixels changed near the current");
    for _ in 0..8 {
        host.session.step();
    }
    let next = shot(&mut host, "bend-next", side(27.));
    assert!(first.mismatches(&next).unwrap() > changed);
    let repeat = shot(&mut host, "bend-repeat", side(27.));
    assert!(repeat.rgba == next.rgba, "repeating the tick changed the picture");
}

#[test]
fn an_attached_eddy_moves_in_an_already_drawn_pool() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let current = WaterCurrent { at: Vec2::ZERO, flow: [0.6, 180.], radius: 0.6, turbulence: 1. };
    let eddy = WaterFlow { attached: true, currents: vec![current], ..WaterFlow::default() };
    let world = &mut host.session.state.game.world;
    world.with(sheet, WaterOptics::default()).with(sheet, eddy);
    world.with(sheet, Transform::at(Vec3::new(-1., 0., 0.)));
    let left = shot(&mut host, "eddy-left", Sight::Game);
    host.session.state.game.world.with(sheet, Transform::at(Vec3::new(1., 0., 0.)));
    let right = shot(&mut host, "eddy-right", Sight::Game);
    assert!(left.mismatches(&right).unwrap() > 100);
    // The old world-space notation must give the same result at the new place.
    let placed = WaterCurrent { at: Vec2::new(1., 0.), ..current };
    host.session.state.game.world.with(sheet, WaterFlow { currents: vec![placed], ..WaterFlow::default() });
    assert_eq!(right.mismatches(&shot(&mut host, "eddy-world", Sight::Game)).unwrap(), 0);
}

#[test]
fn through_the_underside_the_path_ends_at_the_camera_and_grazing_rays_reflect() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    host.session.state.game.world.with(sheet, WaterOptics { view: WaterView::Transmission, ..WaterOptics::default() });
    let mut see = |depth: f32, offset: f32, name: &str| {
        let eye = Vec3::new(-0.75, -depth, 0.6);
        let sight = Sight::Free { eye, target: eye + Vec3::new(0., depth, -offset), fov: 65. };
        rgb(&shot(&mut host, name, sight), 120, 80)[0]
    };
    let near = see(0.15, 0.03, "under-near");
    let far = see(0.6, 0.12, "under-far");
    let grazing = see(0.15, 1., "under-grazing");
    assert!(near > far.saturating_add(20) && far > 120 && grazing < 4, "{near} {far} {grazing}");

    // Looking down from air, isolate the interface by making the absorption distance very long.
    // The unpolarized Fresnel equations at these angles transmit 31%, 69.5% and 95.8% in linear light.
    host.session.state.game.world.get_mut::<Water>(sheet).unwrap().clear = 1e6;
    for (height, expected) in [(0.15, 151), (0.5, 217), (1.8, 250)] {
        let sight = Sight::Free { eye: Vec3::new(2., height, 3.), target: Vec3::new(2., 0., 0.5), fov: 50. };
        let image = shot(&mut host, &format!("angle-{height}"), sight);
        let value = rgb(&image, 120, 80)[0];
        assert!(value.abs_diff(expected) < 6, "eye height {height}, transmission {value}");
    }
}

#[test]
fn only_the_sunlit_part_of_a_submerged_floor_gets_caustics() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    for item in world.having::<&Mesh>() {
        world.despawn(item);
    }
    let sun = world.find("sky").unwrap();
    let sky = Sky {
        sun: Some([45., 90.]),
        shadows: true,
        shadow_distance: Some(10.),
        glow: Some(0.),
        fog: Some(0.),
        occlusion: 0.,
        ..Sky::new(Mood::Day)
    };
    world.with(sun, sky.clone());
    let water = Water { bend: 0., waves: Some(0.04), foam: 0., clear: 3., ..Water::default() };
    world.with(sheet, water);
    let bed = world.spawn("bed");
    let grey = Material::color(Color::rgb(0.7, 0.7, 0.7));
    world.with(bed, Mesh::plane(6., 4.)).with(bed, grey.clone()).with(bed, Transform::at(Vec3::new(0., -0.75, 0.)));
    // Its shadow on the bed falls below the middle of the picture.
    let cover = world.spawn("shade");
    world
        .with(cover, Mesh::cuboid(1.4, 0.1, 1.6))
        .with(cover, grey)
        .with(cover, Transform::at(Vec3::new(1.5, 0.75, 0.)));
    let mut take = |caustics, name: &str| {
        host.session.state.game.world.with(sheet, WaterOptics { caustics, ..WaterOptics::default() });
        shot(&mut host, name, Sight::Game)
    };
    let (a, b) = (take(0., "sun-plain"), take(1., "sun-caustics"));
    let sum = |start: usize| {
        (start..start + 30)
            .map(|x| (65..95).map(|y| usize::from(rgb(&a, x, y)[1].abs_diff(rgb(&b, x, y)[1]))).sum::<usize>())
            .sum::<usize>()
    };
    let (sunlit, shaded) = (sum(45), sum(105));
    assert!(sunlit > 300 && shaded < sunlit / 5, "light {sunlit}, shadow {shaded}");
    // The same caustics vanish under a thick cloud even with the local maps off.
    let layer = crate::Cover { amount: 1., shade: 1., size: 120., height: 60., ..Default::default() };
    host.session.state.game.world.with(sun, Sky { cover: Some(layer), shadows: false, ..sky.clone() });
    let covered = shot(&mut host, "cloud-caustics", Sight::Game);
    host.session.state.game.world.with(sheet, WaterOptics::default());
    assert!(shot(&mut host, "cloud-plain", Sight::Game).rgba == covered.rgba);
    host.session.state.game.world.with(sheet, WaterOptics { caustics: 1., ..Default::default() });
    host.session.state.game.world.with(sun, Sky { sun_energy: 0., ..sky });
    let dark = shot(&mut host, "dark-caustics", Sight::Game);
    host.session.state.game.world.with(sheet, WaterOptics::default());
    assert!(shot(&mut host, "dark-plain", Sight::Game).rgba == dark.rgba);
}

#[test]
fn millimetre_ripples_concentrate_the_sunlight_on_a_shallow_bed() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    for item in world.having::<&Mesh>() {
        world.despawn(item);
    }
    let sun = world.find("sky").unwrap();
    let sky = Sky {
        sun: Some([55., 90.]),
        shadows: false,
        glow: Some(0.),
        fog: Some(0.),
        occlusion: 0.,
        ..Sky::new(Mood::Day)
    };
    world.with(sun, sky);
    let bed = world.spawn("flat");
    world
        .with(bed, Mesh::plane(7., 5.))
        .with(bed, Material::color(Color::rgb(0.52, 0.52, 0.52)))
        .with(bed, Transform::at(Vec3::new(0., -0.28, 0.)));
    let stream = Water {
        kind: WaterKind::Stream,
        bend: 0.,
        waves: Some(0.006),
        foam: 0.,
        clear: 1.,
        flow: [0.3, 180.],
        ..Water::default()
    };
    world.with(sheet, stream);
    let difference = |host: &mut Host<Pool>, name: &str| {
        let mut take = |caustics, label| {
            host.session.state.game.world.with(sheet, WaterOptics { caustics, ..WaterOptics::default() });
            shot(host, &format!("{name}-{label}"), Sight::Game)
        };
        let a = take(0., "without");
        let b = take(1., "with");
        (24..216)
            .flat_map(|x| (16..144).map(move |y| (x, y)))
            .map(|(x, y)| i32::from(rgb(&b, x, y)[1]) - i32::from(rgb(&a, x, y)[1]))
            .collect::<Vec<_>>()
    };
    let a = difference(&mut host, "ripples");
    let bright = a.iter().filter(|&&v| v > 8).count();
    let dim = a.iter().filter(|&&v| v < -4).count();
    assert!(bright > 300 && dim > 300, "{bright} brighter, {dim} dimmer");
    assert!(difference(&mut host, "ripples-repeat") == a);
    for _ in 0..15 {
        host.session.step();
    }
    let shifted = difference(&mut host, "ripples-moving");
    let changed = a.iter().zip(shifted.iter().copied()).filter(|(x, y)| x.abs_diff(*y) > 4).count();
    assert!(changed > 700, "{changed} changed after a quarter of a second");
    host.session.state.game.world.get_mut::<WaterOptics>(sheet).unwrap().view = WaterView::Caustics;
    let view = shot(&mut host, "ripples-view", Sight::Game);
    // Ignore sub-byte changes and the border. Amber gains light, blue loses it.
    let mut visible = 0;
    let mut correct = 0;
    for ((x, y), value) in (24..216).flat_map(|x| (16..144).map(move |y| (x, y))).zip(shifted) {
        if value.abs() <= 6 {
            continue;
        }
        let [r, _, b] = rgb(&view, x, y);
        visible += 1;
        if (value > 0 && r > b) || (value < 0 && r < b) {
            correct += 1;
        }
    }
    assert!(visible > 300 && correct * 100 >= visible * 97, "{correct} of {visible}");
    host.session.state.game.world.get_mut::<Water>(sheet).unwrap().waves = Some(0.);
    assert!(difference(&mut host, "ripples-still").iter().all(|v| *v == 0));
}

#[test]
fn an_immersed_eye_sees_attenuation_all_the_way_to_the_bed_and_can_surface_again() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let mut optics = WaterOptics {
        depth: 3.,
        view: WaterView::Transmission,
        half_distance: Some(Vec3::new(0.375, 0.75, 1.5)),
        ..WaterOptics::default()
    };
    host.session.state.game.world.with(sheet, optics);
    let down = |y| Sight::Free { eye: Vec3::new(2.2, y, 1.25), target: Vec3::new(2.2, y - 1., 1.24), fov: 46. };
    let sample = |image: &Pixels, expected: [u8; 3]| {
        let found = rgb(image, 120, 80);
        assert!(found.iter().zip(expected).all(|(&v, e)| e.abs_diff(v) < 5), "{found:?} expected {expected:?}");
    };
    // The right-hand bed is 1.5 metres down. The path is 0.75 metres long.
    let submerged = shot(&mut host, "dive-bed", down(-0.75));
    sample(&submerged, [137, 188, 216]);
    // Immediately before and after entry, closer to the surface than the camera's near plane.
    // In air the Fresnel loss at this angle is two percent.
    sample(&shot(&mut host, "dive-enter", down(0.005)), [70, 136, 186]);
    sample(&shot(&mut host, "dive-entered", down(-0.005)), [71, 137, 188]);
    let high = shot(&mut host, "dive-high", down(2.));
    sample(&high, [70, 136, 186]);
    assert_eq!(shot(&mut host, "dive-return", down(-0.75)).mismatches(&submerged).unwrap(), 0);
    // The volume has a floor of its own, and can be switched off.
    optics.depth = 1.125;
    host.session.state.game.world.with(sheet, optics);
    sample(&shot(&mut host, "dive-short", down(-0.75)), [188, 216, 236]);
    optics.depth = 0.;
    host.session.state.game.world.with(sheet, optics);
    assert_eq!(shot(&mut host, "dive-above", down(2.)).mismatches(&high).unwrap(), 0);
    let clear = shot(&mut host, "dive-off", down(-0.75));
    let value = rgb(&clear, 120, 80);
    assert!(value[0].abs_diff(value[2]) < 2);
}

#[test]
fn the_underwater_path_stops_at_a_round_bank_and_respects_parallel_cameras() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    world.with(sheet, WaterOptics { depth: 4., view: WaterView::Transmission, ..WaterOptics::default() });
    let water = world.get_mut::<Water>(sheet).unwrap();
    water.size = Vec2::new(3., 4.);
    water.round = true;
    let eye = world.find("eye").unwrap();
    world.with(eye, Transform::at(Vec3::new(0., -0.15, 0.)).turned(Vec3::RIGHT, -90.));
    let parallel = shot(&mut host, "dive-ortho", Sight::Game);
    // The centre group of squares starts at -0.75. Half distance is 0.75.
    assert!(rgb(&parallel, 90, 90)[0].abs_diff(200) < 4);
    // Beyond the ellipse the two colours of the checker remain distinct.
    assert!(rgb(&parallel, 8, 90)[0].abs_diff(rgb(&parallel, 28, 90)[0]) > 100);
    // With no scenery in the way, water ends at the lateral boundary.
    let side = Sight::Free { eye: Vec3::new(0., -0.15, 0.), target: Vec3::new(1., -0.15, 0.), fov: 45. };
    let out = shot(&mut host, "dive-side", side);
    let red = rgb(&out, 120, 80)[0];
    assert!(red.abs_diff(137) < 5, "{red}");
}

#[test]
fn the_underside_of_a_higher_pool_does_not_show_through_a_fall() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    world.with(sheet, WaterOptics { depth: 0.45, view: WaterView::Transmission, ..WaterOptics::default() });
    let water = world.get_mut::<Water>(sheet).unwrap();
    water.size = Vec2::new(3., 4.);
    water.round = true;
    let up = |eye| Sight::Free { eye, target: Vec3::new(0.76, 0., 1.31), fov: 19. };
    // One eye below the floor, another outside the ellipse but inside the box.
    let floor = up(Vec3::new(0.76, -0.59, 1.29));
    let slope = up(Vec3::new(1.43, -0.41, 1.65));
    let below = shot(&mut host, "rise-floor", floor.clone());
    let outside = shot(&mut host, "rise-edge", slope.clone());
    let world = &mut host.session.state.game.world;
    world.get_mut::<Water>(sheet).unwrap().contact = Some(true);
    world.get_mut::<WaterOptics>(sheet).unwrap().depth = 0.;
    let exposed = shot(&mut host, "rise-contact", slope.clone());
    assert_eq!(outside.mismatches(&exposed).unwrap(), 0);
    host.session.state.game.world.with(sheet, Transform::at(Vec3::new(20., 0., 0.)));
    assert_eq!(below.mismatches(&shot(&mut host, "rise-far", floor)).unwrap(), 0);
    assert_eq!(outside.mismatches(&shot(&mut host, "rise-away", slope)).unwrap(), 0);
}

#[test]
fn an_immersed_camera_in_fog_does_not_gain_a_second_layer_of_air() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(root.path());
    let world = &mut host.session.state.game.world;
    let tint = Color::rgb(0.06, 0.34, 0.3);
    world.with(
        sheet,
        WaterOptics {
            depth: 3.,
            scatter: Some(tint),
            half_distance: Some(Vec3::splat(0.035)),
            ..WaterOptics::default()
        },
    );
    let sky = world.find("sky").unwrap();
    let choose = |y| {
        let eye = Vec3::new(2.2, -0.6, 1.27);
        Sight::Free { eye, target: eye + Vec3::new(0., y, -0.18), fov: 80. }
    };
    for (label, fog) in [("clear", 0.), ("mist", 3.)] {
        host.session.state.game.world.get_mut::<Sky>(sky).unwrap().fog = Some(fog);
        // At more than fifteen half distances all three rays must approach
        // the same dye, whether they end on the surface, a tile or a bank.
        for (name, vertical) in [("bed", -1.), ("sky", 1.), ("side", 0.)] {
            let path = format!("dye-{label}-{name}");
            let view = shot(&mut host, &path, choose(vertical));
            let color = rgb(&view, 120, 80);
            assert!(color.iter().zip([15u8, 87, 77]).all(|(&v, e)| v.abs_diff(e) < 6), "{path} {color:?}");
        }
    }
}

#[test]
fn a_water_sheet_follows_the_channel_on_it_or_its_parent_after_loading() {
    use crate::{Light, LightChannels};

    let folder = tempfile::tempdir().unwrap();
    for optical in [false, true] {
        let (mut host, sheet) = pool(folder.path());
        let world = &mut host.session.state.game.world;
        let room = world.spawn("room");
        world.attach(sheet, Some(room)).unwrap();
        if optical {
            world.with(sheet, WaterOptics { depth: 2., ..WaterOptics::default() });
        }
        // The tiles are unshaded. Only the water can catch this highlight.
        let lamp = world.spawn("lamp");
        world.with(lamp, Transform::at(Vec3::new(-1.5, 1.4, 0.25))).with(lamp, Light::lamp(Color::WHITE, 6., 4.));
        let lit = shot(&mut host, "lit-water", Sight::Game);
        let one = LightChannels { mask: 1 };
        let two = LightChannels { mask: 2 };
        host.session.state.game.world.with(lamp, two);
        let open = shot(&mut host, "open-water", Sight::Game);
        assert!(lit.rgba == open.rgba, "without a mask, the surface receives every channel");
        host.session.state.game.world.with(room, one);
        let dark = shot(&mut host, "other-room", Sight::Game);
        assert!(dark.rgba.iter().zip(&lit.rgba).any(|(a, b)| *b > a.saturating_add(16)));
        host.session.state.game.world.with(sheet, two);
        let direct = shot(&mut host, "direct-water", Sight::Game);
        assert!(direct.rgba == lit.rgba, "an explicit channel wins");
        host.session.state.game.world.remove::<LightChannels>(sheet);
        let inherited = shot(&mut host, "inherited-water", Sight::Game);
        assert!(inherited.rgba == dark.rgba);
        let world = &mut host.session.state.game.world;
        world.remove::<LightChannels>(lamp);
        world.remove::<LightChannels>(room);
        let reset = shot(&mut host, "reset-water", Sight::Game);
        assert!(reset.rgba == lit.rgba);
    }
}

#[test]
fn a_scatter_and_its_parent_can_leave_the_mirror_without_losing_their_main_view() {
    agentengine_testkit::at_night!();
    use agentengine_land::{Landform, Plant, Scatter, Terrain};
    let folder = tempfile::tempdir().unwrap();
    let (mut host, sheet) = pool(folder.path());
    let world = &mut host.session.state.game.world;
    world.with(
        sheet,
        WaterOptics {
            view: WaterView::Planar,
            planar: Some(super::WaterMirror { size: 256, ..Default::default() }),
            ..Default::default()
        },
    );
    let ground = world.spawn("bank");
    world.with(ground, Transform::at(Vec3::new(-0.8, 0.11, -1.6)));
    world.with(
        ground,
        Terrain {
            kind: Landform::Flat,
            rough: 0.,
            height: 0.,
            size: agentengine_core::Vec2::new(1.7, 1.3),
            cell: 0.1,
            ..Terrain::default()
        },
    );
    let rocks = world.spawn("rocks");
    world.with(rocks, Transform::default());
    world.with(
        rocks,
        Scatter {
            plant: Plant::Rock,
            size: [0.34, 0.53],
            seed: 7,
            density: 1800.,
            spacing: 0.35,
            ..Scatter::default()
        },
    );
    world.attach(rocks, Some(ground)).unwrap();
    let see = |h: &mut Host<Pool>, name| {
        let frame = shot(h, name, side(30.));
        let drawn = h.painter().unwrap().counted().unwrap();
        (frame, drawn["triangles"].as_u64().unwrap(), drawn["mirror"]["triangles"].as_u64().unwrap())
    };
    let (all, visible, cost) = see(&mut host, "bank-whole");
    host.session.state.game.world.with(rocks, crate::NoReflection);
    let (fewer, main, bare) = see(&mut host, "bank-bare");
    assert_eq!(visible, main);
    assert!(cost > bare, "{cost} then {bare}");
    assert!(all.mismatches(&fewer).unwrap() > 50);
    host.session.state.game.world.remove::<crate::NoReflection>(rocks);
    host.session.state.game.world.with(ground, crate::NoReflection);
    let (_, main, gone) = see(&mut host, "bank-gone");
    assert_eq!(visible, main);
    assert!(bare > gone, "{bare} then {gone}");
    host.session.state.game.world.remove::<crate::NoReflection>(ground);
    let (again, _, restored) = see(&mut host, "bank-back");
    assert_eq!(restored, cost);
    assert_eq!(all.mismatches(&again).unwrap(), 0);
    #[cfg(not(feature = "packaged"))]
    {
        let world = &mut host.session.state.game.world;
        world.get_mut::<Water>(sheet).unwrap().contact = Some(true);
        world.with(ground, Transform::at(Vec3::new(-0.8, -0.05, -1.6)));
        shot(&mut host, "bank-wet", side(30.));
        assert!(host.composer.stage.shaders_of(rocks).contains(&"foliage_wet"));
        host.session.state.game.world.with(ground, Transform::at(Vec3::new(-0.8, 0.7, -1.6)));
        shot(&mut host, "bank-dry", side(30.));
        assert!(!host.composer.stage.shaders_of(rocks).contains(&"foliage_wet"));
    }
}

#[test]
#[cfg(not(feature = "packaged"))]
fn only_a_real_section_leaves_a_wet_line_and_a_cached_obstacle() {
    use super::Contacted;
    use crate::{Hidden, MaterialField};
    use agentengine_render::Texture;

    let root = tempfile::tempdir().unwrap();
    let materials = root.path().join("assets/materials");
    std::fs::create_dir_all(&materials).unwrap();
    std::fs::write(materials.join("post.toml"), "roughness = 0.7").unwrap();
    std::fs::write(materials.join("dry.toml"), "like = 'post'\nreset = ['waterline']").unwrap();
    let mut host = Host::<Pool>::new(Session::new(1, None, root.path().into()).unwrap());
    let world = &mut host.session.state.game.world;
    let sky = world.spawn("sky");
    world.with(sky, Sky { water_contact: Some(true), ..Sky::new(Mood::Day) });
    let post = world.spawn("post");
    let at = Transform::at(Vec3::new(0., 0., 0.));
    world.with(post, Mesh::cuboid(0.3, 1., 0.3)).with(post, at).with(post, Material::like("post"));
    let sheet = world.spawn("water");
    let stream = Water { kind: WaterKind::Stream, size: Vec2::splat(3.), flow: [1., 90.], ..Water::default() };
    world.with(sheet, Water { contact: Some(false), ..stream });
    let compose = |host: &mut Host<Pool>| {
        host.compose(&Shot::new([128, 96])).unwrap();
        let waters = &host.composer.stage.waters;
        waters.sheets[0].material.get::<Contacted>().map(|m| m.field)
    };
    assert!(compose(&mut host).is_none());
    assert!(host.composer.stage.waters.contact.is_none());
    assert_eq!(host.composer.stage.shaders_of(post), ["soft"]);
    host.session.state.game.world.get_mut::<Water>(sheet).unwrap().contact = None;
    let wet = compose(&mut host).unwrap();
    assert_eq!(wet.size(), [96, 96]);
    assert_eq!(super::contacts(&host.session.state.game.world, &host.session.state.base.library)[0]["foam"], 0.25);
    assert_eq!(host.composer.stage.shaders_of(post), ["rich"]);
    assert_eq!(host.composer.stage.waters.sheets[0].optics.unwrap().caustics, 0.32);
    host.session.step();
    assert!(wet.same(&compose(&mut host).unwrap()));
    let manual = WaterOptics { caustics: 0.12, ..WaterOptics::default() };
    let world = &mut host.session.state.game.world;
    world.with(sheet, manual).with(sheet, Water { foam: 0., ..stream });
    assert!(wet.same(&compose(&mut host).unwrap()));
    let drawn = &host.composer.stage.waters.sheets[0];
    assert_eq!(drawn.optics, Some(manual));
    assert_eq!(drawn.water.foam, 0.);
    let mut dry = Material::like("post");
    dry.reset = Some(vec![MaterialField::Waterline]);
    host.session.state.game.world.with(post, dry);
    assert_eq!(compose(&mut host).unwrap().size(), wet.size());
    assert_eq!(host.composer.stage.shaders_of(post), ["soft"]);
    host.session.state.game.world.with(post, Material::like("dry"));
    assert_eq!(compose(&mut host).unwrap().size(), wet.size());
    assert_eq!(host.composer.stage.shaders_of(post), ["soft"]);
    host.session.state.game.world.with(post, Transform::at(Vec3::UP * 3.));
    assert!(compose(&mut host).unwrap().same(&Texture::Black));
    host.session.state.game.world.with(post, at);
    let back = compose(&mut host).unwrap();
    let bytes = |texture| match texture {
        Texture::Image(p) => p.bytes.clone(),
        _ => Vec::new(),
    };
    assert_eq!(bytes(back), bytes(wet));
    host.session.state.game.world.with(post, Material { cut: 0.5, ..Material::default() });
    assert!(compose(&mut host).unwrap().same(&Texture::Black));
    host.session.state.game.world.with(post, Material::like("post"));
    assert_eq!(compose(&mut host).unwrap().size(), [96, 96]);
    host.session.state.game.world.with(post, Hidden);
    assert!(compose(&mut host).unwrap().same(&Texture::Black));
    host.session.state.game.world.remove::<Hidden>(post);
    assert_eq!(compose(&mut host).unwrap().size(), [96, 96]);
    host.session.state.game.world.despawn(post);
    assert!(compose(&mut host).unwrap().same(&Texture::Black));
}

#[test]
fn falling_water_moves_between_ticks_and_is_repeatable_on_one() {
    let root = tempfile::tempdir().unwrap();
    let (mut host, lower) = pool(root.path());
    let world = &mut host.session.state.game.world;
    let water = Water { size: Vec2::new(4., 4.), contact: Some(true), waves: Some(0.), foam: 0., ..Water::default() };
    world.with(lower, water);
    let upper = world.spawn("upper");
    world
        .with(upper, Transform::at(Vec3::new(0., 1., -4.)))
        .with(upper, Water { size: Vec2::new(1.4, 4.), flow: [1.2, 180.], ..water });
    let view = Sight::Free { eye: Vec3::new(1.95, 1.1, 0.45), target: Vec3::new(0., 0.55, -1.7), fov: 38. };
    let now = shot(&mut host, "drop", view.clone());
    let again = shot(&mut host, "drop-again", view.clone());
    assert_eq!(now.mismatches(&again).unwrap(), 0);
    for _ in 0..8 {
        host.session.step();
    }
    let later = shot(&mut host, "drop-later", view);
    assert!(now.mismatches(&later).unwrap() > 90);
}
