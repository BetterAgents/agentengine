//! Real colliders, including the same reflected-state lookup used by a session.
use super::*;
use crate::sound::{Around, Ear, Surface, hit_in, wall_in};
use agentengine_core::Transform3D;
use agentengine_physics::{Collider, Physics};
use agentengine_reflect::Reflect;
use agentengine_world::{Entity, Transform, World};
use std::cell::Cell;
use std::time::Instant;

const BOXES: [(&str, [f32; 3], f32); 3] =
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
    assert_eq!(result.first_rays, FIRST * 100);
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

fn enclosure(world: &mut World, lo: Vec3, hi: Vec3, omit: Option<usize>, surface: &str, unit: f32) {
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
            hits: &hits,
            motion: None,
            game: Some(self),
            now: None,
            usual: None,
        })
    }
}

pub(in crate::sound) fn report(what: &str, samples: &mut [(f64, u32)]) {
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let count = samples.len();
    let mean = samples.iter().map(|v| v.0).sum::<f64>() / count as f64;
    let rays = samples.iter().map(|v| v.1).sum::<u32>() as f64 / count as f64;
    let max = samples.iter().map(|v| v.1).max().unwrap();
    let q = |p: usize| samples[(count - 1) * p / 100].0;
    println!(
        "{what}, {count} pictures, mean {mean:.4} ms, p50 {:.4}, p95 {:.4}, p99 {:.4}, max {:.4}, rays mean {rays:.1} max {max}",
        q(50),
        q(95),
        q(99),
        q(100)
    );
}

/// A short release probe to size the per-picture allowance before measuring the whole speaker.
#[test]
#[ignore = "measure in a quiet turn"]
fn physics_cost() {
    for (name, size, _) in BOXES {
        let (level, ear) = Level::closed(size, 1.);
        probe(name, level, ear, None);
    }
    let mut level = Level { world: World::new(), physics: Physics::new() };
    let (ear, panel) = pair(&mut level.world, Vec3::new(6., 3., 7.), -1.);
    for x in [-3.4, 1.4, 4.8] {
        for z in [0.7, 4.3] {
            wall(&mut level.world, Vec3::new(x, 0.48, z), Vec3::new(0.9, 0.96, 0.8), "wood");
        }
    }
    probe("furnished rooms, sliding door", level, ear, Some(panel));
}

fn probe(name: &str, mut level: Level, ear: Vec3, door: Option<Entity>) {
    let mut samples = Vec::with_capacity(1000);
    for picture in 0..1020 {
        if let Some(door) = door {
            let slide = (picture % 40 - 20_i32).abs() as f32 / 20.;
            level.world.get_mut::<Transform>(door).unwrap().position.z = 1.4 + slide * 1.2;
            level.physics.sync(&mut level.world);
        }
        level.at(ear, |around| {
            let spent = Cell::new(0);
            let start = Instant::now();
            let ask = Rays::limited(around, &spent, 600);
            let mut sum = 0.;
            for i in 0..300 {
                let y = (i as f32 + 0.5) / 150. - 1.;
                let r = (1. - y * y).sqrt();
                let (s, c) = agentengine_core::math::real::sincosf(2.3999631 * i as f32);
                let way = Vec3::new(c * r, y, s * r);
                let hit = ask.first_hit(ear, way, 120.).unwrap();
                let at = ear + way * f64::from(hit.distance) + hit.normal * 0.002;
                let back = ear - at;
                let material = crate::sound::space::surface_of(&level.world, Entity::from_bits(hit.entity));
                if ask.first_hit(at, back, back.length() as f32).is_none() {
                    sum += hit.distance * material.unwrap().len() as f32;
                }
            }
            std::hint::black_box(sum);
            let ms = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(spent.get(), 600);
            if picture >= 20 {
                samples.push((ms, spent.get()));
            }
        });
    }
    report(name, &mut samples);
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
            assert_eq!(result.first_rays, FIRST);
            assert_eq!(result.open, 0.);
            assert!(result.rays > FIRST * 2 && result.rays <= FIRST * walk::LEGS * 2 + TAPS as u32);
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

#[test]
fn the_same_trace_can_stop_after_every_query() {
    let (level, ear) = Level::closed(BOXES[0].1, 1.);
    level.at(ear, |around| {
        let count = Cell::new(0);
        let hits = |from, way, most, flat| {
            count.set(count.get() + 1);
            (around.hits)(from, way, most, flat)
        };
        let around = Around { hits: &hits, ..*around };
        let once = Tracer::default().measure(&Rays::limited(&around, &Cell::new(0), 2000), ear).unwrap();
        assert_eq!(count.replace(0), once.rays);
        let mut tracer = Tracer::default();
        for i in 1..=once.rays {
            let spent = Cell::new(0);
            let ask = Rays::limited(&around, &spent, 1);
            assert!(tracer.work(&ask, ear, 0).is_none());
            let next = tracer.measure(&ask, ear);
            assert_eq!((count.get(), spent.get(), ask.remaining()), (i, 1, 0));
            if i == once.rays {
                assert_eq!(next.as_ref(), Some(&once));
            } else {
                assert!(next.is_none());
            }
        }
    });
}

#[test]
fn empty_sky_has_no_reflections_or_imaginary_tail() {
    let (_dir, library) = library("");
    let level = Level { world: World::new(), physics: Physics::new() };
    level.at(Vec3::ZERO, |around| {
        let result = survey(around, &library, Vec3::ZERO, false).unwrap();
        assert_eq!((result.open, result.rays, result.first_rays), (1., FIRST, FIRST));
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
        assert_eq!(bake.first_rays, basic.first_rays * 100);
        assert!(bake.rays > basic.rays * 95);
        assert_eq!(basic.early, bake.early);
        assert_eq!(bake.early.len(), 6);
        assert_eq!(bake.early[0].from, Vec3::UP);
        assert!((bake.early[0].delay * SPEED - 2.).abs() < 0.001);
        assert!(bake.decay.windows(2).all(|t| t[0] > t[1]));
        assert!(bake.early[0].gain.windows(2).all(|g| g[0] > g[1]));
        assert!(survey(around, &library, Vec3::new(-5., 50., 50.), false).is_err());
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
