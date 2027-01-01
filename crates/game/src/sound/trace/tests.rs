//! Real colliders, including the same reflected-state lookup used by a session.
use super::*;
use crate::sound::{Around, Ear, Surface, hit_in, wall_in};
use agentengine_core::Transform3D;
use agentengine_physics::{Collider, Physics};
use agentengine_reflect::Reflect;
use agentengine_world::{Entity, Transform, World};

pub(in crate::sound) const BOXES: [(&str, [f32; 3], f32); 3] =
    [("bedroom", [4., 2.6, 5.], 0.25), ("hall", [18., 6., 26.], 0.12), ("tunnel", [3., 3., 60.], 0.07)];

#[derive(Clone, Reflect)]
struct Level {
    world: World,
    physics: Physics,
}

impl crate::Game for Level {
    const NAME: &str = "chamber";
    type Command = ();

    fn new(_: &mut crate::Start) -> agentengine_core::Result<Self> {
        Ok(Self::closed(BOXES[0].1, 1.).0)
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }

    fn step(&mut self, step: &mut crate::Step<()>) {
        step.physics(&mut self.world, &mut self.physics);
    }
}

#[test]
fn baking_in_an_initialized_session_leaves_the_game_alone() -> agentengine_core::Result<()> {
    let (dir, _) = library("plaster = [0.2, 0.3, 0.4, 0.5]");
    let mut play = crate::Play::<Level>::in_folder(dir.path(), 1, None)?;
    play.step(1);
    let before = play.hash();
    let session = &play.host.session;
    let result = session.heard_from(Ear::Space(Transform3D::IDENTITY), |around| {
        survey(around, &session.base().library, Vec3::new(1.2, 1.6, 2.), true)
    })?;
    assert_eq!(result.early.len(), 6);
    assert!(result.decay.windows(2).all(|pair| pair[0] > pair[1]));
    assert_eq!(play.hash(), before);
    Ok(())
}

fn wall(world: &mut World, center: Vec3, size: Vec3, surface: &str) -> Entity {
    let id = world.spawn("face");
    world.with(id, Transform::at(center)).with(id, Collider::cuboid(size)).with(id, Surface(surface.into()));
    id
}

pub(in crate::sound) fn enclosure(
    world: &mut World,
    lo: Vec3,
    hi: Vec3,
    omit: Option<usize>,
    surface: &str,
    unit: f32,
) {
    for face in 0..6 {
        if Some(face) == omit {
            continue;
        }
        let axis = face / 2;
        let mut center = (lo + hi) * 0.5;
        let mut size = hi - lo;
        center[axis] = if face % 2 == 0 { lo[axis] - 0.05 } else { hi[axis] + 0.05 };
        size[axis] = 0.1;
        wall(world, center * f64::from(unit), size * f64::from(unit), surface);
    }
}

impl Level {
    fn closed(size: [f32; 3], unit: f32) -> (Self, Vec3) {
        let mut level = Self { world: World::new(), physics: Physics::with_unit(unit) };
        let [x, _, z] = size;
        enclosure(&mut level.world, Vec3::ZERO, size.into(), None, "plaster", unit);
        level.physics.sync(&mut level.world);
        (level, Vec3::new(0.6 * x, 1.6, 0.3 * z) * f64::from(unit))
    }

    fn at<T>(&self, ear: Vec3, visit: impl FnOnce(&Around) -> T) -> T {
        let walls = |from, to, flat| wall_in(self, from, to, flat);
        let hits = |from, way, most, flat| hit_in(self, from, way, most, flat);
        visit(&Around {
            world: Some(&self.world),
            ear: Ear::Space(Transform3D { origin: ear, ..Transform3D::IDENTITY }),
            walls: &walls,
            more: &[],
            hits: &hits,
            motion: None,
            game: Some(self),
            now: None,
            usual: None,
        })
    }
}

fn library(absorption: &str) -> (tempfile::TempDir, crate::library::Library) {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("assets/acoustics");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("absorption.toml"), absorption).unwrap();
    let library = crate::library::Library::new(folder.path().to_owned());
    (folder, library)
}

fn eyring([x, y, z]: [f32; 3], absorption: f32, band: usize) -> f32 {
    let volume = x * y * z;
    let area = 2. * (x * y + y * z + z * x);
    let air = AIR[band] * std::f32::consts::LN_10 / 10.;
    0.161 * volume / (-area * (1. - absorption).ln() + 4. * air * volume)
}

// Estimate RT60 independently from the actual late bytes sent to the convolver.
fn measured(table: &[u8; 92]) -> f32 {
    let mut points = Vec::new();
    let mut start = 0.2;
    for &byte in table {
        let end = start * 1.0435;
        if byte > 16 && end < 6. {
            points.push(((start + end) * 0.5, f32::from(byte) * 0.376));
        }
        start = end;
    }
    assert!(points.len() > 3);
    let (t0, y0) = points[0];
    let (t1, y1) = *points.last().unwrap();
    (t1 - t0) * 60. / (y0 - y1)
}

#[test]
fn real_bedroom_hall_and_tunnel_decay_in_all_four_bands() {
    for (name, size, absorption) in BOXES {
        let (_dir, library) = library(&format!("plaster = {:?}", [absorption; 4]));
        let (level, ear) = Level::closed(size, 1.);
        level.at(ear, |around| {
            let result = survey(around, &library, ear, false).unwrap();
            assert_eq!(result.open, 0.);
            for (actual, side) in result.size.into_iter().zip(size) {
                assert!((actual - side).abs() < 0.002);
            }
            for i in 0..4 {
                let expected = eyring(size, absorption, i);
                let encoded = measured(&result.energy.late[i]);
                eprintln!(
                    "{name} band {i}: Eyring {expected:.3} s, estimate {:.3}, encoded {encoded:.3}",
                    result.decay[i]
                );
                for actual in [result.decay[i], encoded] {
                    assert!((actual / expected - 1.).abs() < 0.15, "{name} band {i}: {actual} vs {expected}");
                }
            }
            assert!(result.early.len() <= TAPS);
            let first = result.early[0];
            let nearest =
                size.into_iter().zip(ear.to_array()).map(|(side, at)| at.min(side - at)).fold(f32::MAX, f32::min);
            assert!((first.delay * SPEED - nearest * 2.).abs() < 0.001);
            assert!(first.from.is_normalized() && first.gain[0] > 0.);
        });
    }
}

/// The whole pass at once.
fn pass(around: &Around, library: &Library, ear: Vec3, part: (u32, u32), directed: bool) -> Round {
    let mut round = Round::new(ear, FIRST, part, directed);
    assert!(round.advance(&Rays::limited(around, &Cell::new(0), 2000), &Materials::read(library).unwrap()));
    round
}

fn alone(round: &Round) -> Survey {
    Survey::of(round, [round].into_iter())
}

#[test]
fn a_pass_can_stop_after_every_ray_and_repeats_itself() {
    let (_dir, library) = library("");
    let (level, ear) = Level::closed(BOXES[0].1, 1.);
    level.at(ear, |around| {
        let once = pass(around, &library, ear, (1, 4), true);
        assert!(once.rays > FIRST * 2 && once.rays <= FIRST * walk::LEGS * 2 + TAPS as u32);
        let surfaces = Materials::read(&library).unwrap();
        let mut round = Round::new(ear, FIRST, (1, 4), true);
        for i in 1..=once.rays {
            let spent = Cell::new(0);
            assert_eq!(round.advance(&Rays::limited(around, &spent, 1), &surfaces), i == once.rays, "ray {i}");
            assert_eq!(spent.get(), 1);
        }
        assert_eq!(alone(&round), alone(&once));
    });
}

#[test]
fn the_next_room_gets_its_only_direction_from_the_door() {
    let (_dir, library) = library("");
    let mut level = Level { world: World::new(), physics: Physics::new() };
    let (ear, panel) = hall(&mut level.world);
    level.world.despawn(panel);
    level.physics.sync(&mut level.world);
    level.at(ear, |around| {
        let [own, next] = [true, false].map(|directed| alone(&pass(around, &library, ear, (0, 4), directed)));
        assert!(own.energy.from != [0; 3] && own.early.iter().all(|tap| tap.from.is_normalized()));
        assert!(next.energy.from == [0; 3] && next.early.iter().all(|tap| tap.from == Vec3::ZERO));
        assert!(next.energy.early.iter().flatten().all(|sides| *sides == [sides[0]; 4]));
        assert_eq!((next.energy.late, next.decay), (own.energy.late, own.decay));
    });
}

#[cfg(feature = "physics-flat")]
#[test]
fn a_flat_room_has_an_echo_too() {
    use agentengine_core::Vec2;
    use agentengine_physics::{Collider2, Physics2};
    use agentengine_world::Transform2;

    let (_dir, library) = library("");
    let (mut world, mut physics) = (World::new(), Physics2::new());
    for (x, y, w, h) in [(-5., 0., 1., 9.), (5., 0., 1., 9.), (0., -4., 11., 1.), (0., 4., 11., 1.)] {
        let side = world.spawn("side");
        world.with(side, Transform2::at(Vec2::new(x, y))).with(side, Collider2::rect(Vec2::new(w, h)));
    }
    physics.sync(&mut world);
    let around = Around {
        world: Some(&world),
        ear: Ear::Flat { center: Vec2::ZERO, height: 12. },
        walls: &|from, to, flat| physics.wall_between(from, to, flat),
        more: &[],
        hits: &|from, way, most, flat| physics.first_hit(from, way, most, flat),
        motion: None,
        game: Some(&physics),
        now: None,
        usual: None,
    };
    let heard = survey(&around, &library, Vec3::new(1., 0.5, 0.), false).unwrap();
    assert!((heard.size[0] - 9.).abs() < 0.01 && (heard.size[1] - 7.).abs() < 0.01, "{:?}", heard.size);
    assert!(heard.open == 0. && heard.early.len() == 4);
    assert!(heard.decay.iter().all(|t| (0.2..3.).contains(t)), "{:?}", heard.decay);
}

#[test]
fn empty_sky_has_no_reflections_or_imaginary_tail() {
    let (_dir, library) = library("");
    let level = Level { world: World::new(), physics: Physics::new() };
    level.at(Vec3::ZERO, |around| {
        let result = survey(around, &library, Vec3::ZERO, false).unwrap();
        assert_eq!(result.open, 1.);
        assert!(result.early.is_empty());
        assert_eq!(result.energy.early, [[[0; 4]; 20]; 4]);
        assert_eq!(result.energy.late, [[0; 92]; 4]);
        assert_eq!(result.decay, [0.; 4]);
        assert_eq!(result.energy.from, [0; 3]);
        assert!(survey(around, &library, Vec3::INF, false).is_err());
        assert!(survey(&Around { game: None, ..*around }, &library, Vec3::ZERO, false).is_err());
    });
}

#[test]
fn a_single_distant_wall_returns_one_echo_without_a_diffuse_tail() {
    let (_dir, library) = library("");
    let mut level = Level { world: World::new(), physics: Physics::new() };
    wall(&mut level.world, Vec3::new(40.05, 0., 0.), Vec3::new(0.1, 4., 4.), "stone");
    level.physics.sync(&mut level.world);
    level.at(Vec3::ZERO, |around| {
        let answer = survey(around, &library, Vec3::ZERO, false).unwrap();
        assert!(answer.early.is_empty());
        assert_eq!(answer.decay, [0.; 4]);
        let bin = ((80. / SPEED / 0.2).ln() / 1.0435_f32.ln()) as usize;
        for band in &answer.energy.late {
            assert!(band[bin] > 0);
            assert_eq!(band.iter().filter(|&&v| v > 0).count(), 1);
        }
    });
}

#[test]
fn explicit_point_and_physics_scale_apply_to_the_bake_too() {
    let (_dir, library) = library("plaster = [0.08, 0.15, 0.26, 0.58]");
    let (mut level, ear) = Level::closed(BOXES[0].1, 100.);
    let other = level.world.spawn("other");
    level.world.with(other, Transform::at(Vec3::splat(50.)));
    level.world.with(other, crate::Hearing { ear: Some(other), ..crate::Hearing::default() });
    level.at(Vec3::splat(80.), |around| {
        let basic = survey(around, &library, ear, false).unwrap();
        let bake = survey(around, &library, ear, true).unwrap();
        assert_eq!(basic.early, bake.early);
        assert_eq!(bake.early.len(), 6);
        assert_eq!(bake.early[0].from, Vec3::UP);
        assert!((bake.early[0].delay * SPEED - 2.).abs() < 0.001);
        assert!(bake.decay.windows(2).all(|t| t[0] > t[1]));
        assert!(bake.early[0].gain.windows(2).all(|g| g[0] > g[1]));
        // In the wall, both sides are heard.
        assert!(survey(around, &library, Vec3::new(-5., 50., 50.), false).unwrap().open > 0.1);
        let response = agentengine_audio::Response::from_energy(&bake.energy, &bake.early, 48000, bake.seconds);
        assert!(response.is_ok());
    });
}

#[test]
fn bad_surface_tables_name_the_file_and_the_bad_row() {
    for values in ["[0.2, 0.4]", "[0.2, 1.1, 0.3, 0.4]", "[0.1, 0.2, nan, 0.1]"] {
        let (_dir, library) = library(&format!("reed = {values}"));
        let fault = Materials::read(&library).err().unwrap();
        assert!(fault.file.ends_with("absorption.toml"), "{fault}");
        assert!(fault.cause.contains("reed") && !fault.fix.is_empty(), "{fault}");
    }
}

/// The adjoining boxes share a partition. Leave a 1.2 by 2.1 m opening and
/// move a real collider across it. No room or opening marks are needed.
pub(in crate::sound) fn hall(world: &mut World) -> (Vec3, Entity) {
    pair(world, Vec3::new(20., 8., 15.), -5.)
}

fn pair(world: &mut World, far: Vec3, start: f32) -> (Vec3, Entity) {
    enclosure(world, Vec3::new(-4., 0., 0.), Vec3::new(0., 2.6, 5.), Some(1), "carpet", 1.);
    enclosure(world, Vec3::new(0., 0., start), far, Some(0), "stone", 1.);
    for (y, height, z, width) in [
        (far.y * 0.5, far.y, (start + 2.) * 0.5, 2. - start),
        (far.y * 0.5, far.y, (far.z + 3.2) * 0.5, far.z - 3.2),
        ((far.y + 2.1) * 0.5, far.y - 2.1, 2.6, 1.2),
    ] {
        wall(world, Vec3::new(0., y, z), Vec3::new(0.1, height, width), "carpet");
    }
    let panel = wall(world, Vec3::new(0., 1.05, 2.6), Vec3::new(0.1, 2.1, 1.2), "carpet");
    (Vec3::new(-2.5, 1.6, 1.5), panel)
}

#[test]
fn an_unmarked_door_adds_a_second_slope_from_the_stone_hall() {
    let (_dir, library) = library("carpet = [0.4, 0.4, 0.4, 0.4]\nstone = [0.05, 0.05, 0.05, 0.05]");
    let mut level = Level { world: World::new(), physics: Physics::new() };
    let (ear, panel) = hall(&mut level.world);
    let measure = |level: &mut Level, z| {
        level.world.get_mut::<Transform>(panel).unwrap().position.z = z;
        level.physics.sync(&mut level.world);
        level.at(ear, |around| survey(around, &library, ear, false).unwrap())
    };
    let shut = measure(&mut level, 2.6);
    let open = measure(&mut level, 1.4);
    let reclosed = measure(&mut level, 2.6);
    assert_eq!(shut, reclosed);
    assert!(shut.decay[1] < 0.3 && open.decay[1] < 0.3);
    assert!(open.energy.from[0] > 60, "{:?}", open.energy.from);
    assert_ne!(open.energy.late, shut.energy.late);
    assert_eq!(shut.energy.late[1][40], 0);
    assert!(open.energy.late[1][40] > 0);
    assert!(measured(&open.energy.late[1]) > 1.);
}

/// A pass alone can miss the hall by 8 dB, because one ray in fifty finds the door.
#[test]
fn four_passes_together_hear_the_hall_as_a_bake_does() {
    let (_dir, library) = library("");
    let mut level = Level { world: World::new(), physics: Physics::new() };
    let (_, panel) = hall(&mut level.world);
    level.world.get_mut::<Transform>(panel).unwrap().position.z = 1.4;
    level.physics.sync(&mut level.world);
    let mut most = 0_f32;
    for (x, z) in [(-2.5, 1.5), (-1.5, 2.6), (-3., 4.), (-1., 1.), (-2., 3.), (-3.5, 0.5), (-1., 4.5)] {
        let ear = Vec3::new(x, 1.6, z);
        level.at(ear, |around| {
            let four = [0, 1, 2, 3].map(|own| pass(around, &library, ear, (own, 4), true));
            let level = |survey: &Survey| f32::from(survey.energy.late[1][8]) * 0.376;
            let bake = level(&survey(around, &library, ear, true).unwrap());
            let together = level(&Survey::of(&four[3], four.iter())) - bake;
            let each = four.each_ref().map(|one| level(&alone(one)) - bake);
            eprintln!("probe ear {x} {z}: {together:.1} dB together, alone {each:.1?}");
            most = most.max(together.abs());
        });
    }
    assert!(most < 3., "{most} dB");
}

/// A room of stone with solid boxes in it, each with its middle and its size.
fn stone(size: [f32; 3], solids: &[([f32; 3], [f32; 3])]) -> Level {
    let mut level = Level { world: World::new(), physics: Physics::new() };
    enclosure(&mut level.world, Vec3::ZERO, size.into(), None, "stone", 1.);
    for (center, size) in solids {
        wall(&mut level.world, (*center).into(), (*size).into(), "stone");
    }
    level.physics.sync(&mut level.world);
    level
}

/// Places in one piece, of which the ear sees some side that ends in the middle of the room.
fn pieces() -> Vec<(&'static str, Level, Vec3, f32, f32)> {
    let hall = |solids: &[_], size| stone(size, solids);
    let big = [20., 8., 20.];
    let ear = Vec3::new(10., 1.6, 10.3);
    let step = |i: usize| {
        let y = 0.5 * (i + 1) as f32;
        ([6., y * 0.5, 10.5 + i as f32], [12., y, 1.])
    };
    let steps: Vec<_> = (0..8).map(step).collect();
    let row = |i: usize| ([4. + 3. * (i % 5) as f32, 4., 6. + 6. * (i / 5) as f32], [1., 8., 1.]);
    let pillars: Vec<_> = (0..10).map(row).collect();
    vec![
        ("empty hall", hall(&[], big), ear, 3200., 1440.),
        ("crate", hall(&[([13., 1., 10.], [2.; 3])], big), ear, 3192., 1456.),
        ("pillars", hall(&pillars, big), ear, 3120., 1740.),
        ("table", hall(&[([10., 0.9, 11.5], [3., 0.1, 1.5])], big), ear, 3199.5, 1450.),
        ("dais", hall(&[([10., 0.0755, 10.], [8., 0.151, 8.])], big), Vec3::new(10., 1.751, 10.3), 3190.3, 1444.8),
        ("L", hall(&[([15., 3., 15.], [10., 6., 10.])], [20., 6., 20.]), Vec3::new(3., 1.6, 16.), 1800., 1080.),
        ("stairs", hall(&steps, [12., 6., 18.]), Vec3::new(6., 1.6, 4.), 1080., 756.),
    ]
}

#[test]
fn what_stands_in_a_room_leaves_its_decay() {
    let (_dir, library) = library("stone = [0.05, 0.05, 0.05, 0.05]");
    let (mut wrong, mut empty) = (Vec::new(), None);
    for (name, level, ear, volume, area) in pieces() {
        let expected = 0.161 * volume / (-area * 0.95_f32.ln() + 4. * AIR[1] * 0.2303 * volume);
        // How much louder than theory it is after 0.3 s, against the empty hall.
        let theory = -10. * volume.log10() - 60. * 0.287 / expected;
        let [fast, bake] = [false, true].map(|bake| level.at(ear, |a| survey(a, &library, ear, bake).unwrap()));
        let encoded = measured(&fast.energy.late[1]);
        let louder = f32::from(fast.energy.late[1][8]) * 0.376 - theory;
        let louder = louder - *empty.get_or_insert(louder);
        eprintln!(
            "piece {name}: Eyring {expected:.2} s, decay {:.2}, bake {:.2}, encoded {encoded:.2}, {louder:.1} dB, from {:?}",
            fast.decay[1], bake.decay[1], fast.energy.from
        );
        // The late sound comes from all around.
        let points = fast.energy.from.iter().any(|v| v.abs() > 12);
        let decays = (fast.decay[1] / expected - 1.).abs() < 0.2 && (encoded / expected - 1.).abs() < 0.1;
        if !decays || louder.abs() > 3. || points {
            wrong.push(name);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    // The floor is just where the space beyond the top of the dais begins, so rounding decides for each ray.
    let level = stone([20., 8., 20.], &[([10., 0.075, 10.], [8., 0.15, 8.])]);
    let decays = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map(|i| {
        let ear = Vec3::new(7. + 0.5 * i as f32, 1.75, 12.5 - 0.4 * i as f32);
        level.at(ear, |around| survey(around, &library, ear, false).unwrap().decay[1])
    });
    eprintln!("piece dais of 0.15 m: {decays:.2?}");
    assert!(decays.iter().all(|decay| (decay / 6.69 - 1.).abs() < 0.2), "{decays:?}");
}

/// Diffuse sound and images have one scale, on which a source is heard with 0.25 / r^2 at r metres.
#[test]
fn diffuse_sound_has_the_level_of_theory() {
    let (_dir, library) = library("plaster = [0.2, 0.2, 0.2, 0.2]");
    let powers = |level: &Level, ear| {
        let heard = level.at(ear, |around| survey(around, &library, ear, true).unwrap());
        (heard.early.iter().map(|tap| tap.gain[1].powi(2)).sum::<f32>(), field::steady(&heard.energy))
    };
    // A mirror returns 1 / 16 h^2 from a wall at h metres, a matt wall twice that. This one is a quarter matt.
    let mut level = Level { world: World::new(), physics: Physics::new() };
    wall(&mut level.world, Vec3::new(0., -2.05, 0.), Vec3::new(100., 0.1, 100.), "plaster");
    level.physics.sync(&mut level.world);
    let (images, matt) = powers(&level, Vec3::ZERO);
    assert!((images / (0.75 * 0.8 / 64.) - 1.).abs() < 0.02, "{images}");
    assert!((matt / images * 1.5 - 1.).abs() < 0.1, "{}", matt / images);
    // All together is the field 4 W / R of a closed room, for a source of pi watts.
    let (level, ear) = Level::closed(BOXES[0].1, 1.);
    let [x, y, z] = BOXES[0].1;
    let theory = 4. * std::f32::consts::PI * 0.8 / (0.2 * 2. * (x * y + y * z + z * x));
    let (images, matt) = powers(&level, ear);
    let louder = 10. * ((images + matt) / theory).log10();
    eprintln!("{louder:.1} dB more than the diffuse field");
    assert!(louder.abs() < 1.5, "{louder} dB");
}
