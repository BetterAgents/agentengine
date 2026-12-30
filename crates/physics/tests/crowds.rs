//! Many things in one place: the pairs of a step stay few, and whatever holds a body goes on to hold it.
#![cfg(feature = "space")]
mod common;
use agentengine_core::{Quat, Vec3};
use agentengine_physics::{Body, BodyKind, Character, Collider, Physics, Piece, Shape, types};
use agentengine_reflect::{Reader, Reflect, find, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Types, World};
use common::{Scene, at, near};
use std::sync::Arc;

#[derive(Clone, Reflect)]
struct Game {
    world: World,
    physics: Physics,
}

impl Game {
    fn again(&self) -> Self {
        let mut all = Types::new();
        types(all.add::<Transform>());
        load_with::<Self>(&save(self), Reader::tolerant().give(Arc::new(all))).unwrap().0
    }
    fn step(&mut self) -> u64 {
        self.physics.step(&mut self.world);
        state_hash(self)
    }
}

/// What no step with so many bodies has more of, however they lie.
fn most_pairs(bodies: usize) -> usize {
    3000 + 8 * bodies
}
fn crowd(scene: &mut Scene, count: usize, place: Transform) -> Vec<Entity> {
    (0..count).map(|_| scene.add("one", place, Some(Body::dynamic()), Collider::cuboid(Vec3::ONE))).collect()
}
fn steps(scene: &mut Scene, count: usize) {
    (0..count).for_each(|_| scene.physics.step(&mut scene.world));
}
fn piece(size: Vec3, offset: Vec3) -> Piece {
    Piece { shape: Shape::Box { size }, offset, rotation: Quat::IDENTITY }
}

#[test]
fn a_crowd_keeps_its_ground_and_comes_apart() {
    let mut scene = Scene::with_floor();
    let all = crowd(&mut scene, 150, at(0., 3., 0.));
    let mut crowded = Vec::new();
    for _ in 0..900 {
        steps(&mut scene, 1);
        assert!(scene.physics.contacts().len() <= most_pairs(150), "{} touch", scene.physics.contacts().len());
        crowded.push(scene.physics.crowded());
        for &one in &all {
            let place = scene.place(one);
            // They fly apart, and the floor ends after 20 metres.
            assert!(place.y > 0.3 || place.length() > 19.5, "it is at {place:?}");
        }
    }
    // The first four of them were solid for the others all the time.
    assert_eq!(crowded[0], 146);
    assert_eq!(crowded[899], 0);
    let apart = |a: &Entity, b: &Entity| (scene.place(*a) - scene.place(*b)).length() > 0.8;
    assert!(all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| apart(a, b))));
}

/// Boxes of one size are no crowd here, but all of them together touch as often.
#[test]
fn many_sizes_in_one_place_do_not_get_past_the_limit() {
    for factor in [1.9_f32, 2.1, 4., 10.] {
        let mut scene = Scene::with_floor();
        for i in 0..240 {
            let size = Vec3::ONE * f64::from(0.05 * factor.powi(i % 12 % if factor > 3. { 4 } else { 12 }));
            scene.add("one", at(0., 5., 0.), Some(Body::dynamic()), Collider::cuboid(size));
        }
        for _ in 0..3 {
            steps(&mut scene, 1);
            let touching = scene.physics.contacts().len();
            // Also those with the floor and with somebody who has nobody of about its size.
            assert!(scene.physics.crowded() > 100 && touching <= most_pairs(240) + 240, "{factor}: {touching} touch");
        }
    }
}

/// Crates in a tub, while a crowd beside it lets far too many touch. What is in no crowd stays solid.
#[test]
fn a_crowd_elsewhere_lets_nothing_fall_through_a_tub() {
    let run = |crowds: bool| {
        let mut scene = Scene::with_floor();
        let parts = room(0.6).into_iter().map(|part| match part.shape {
            // Low walls.
            Shape::Box { size } if size.y > 1. => {
                piece(Vec3::new(size.x, 3., size.z), Vec3::new(part.offset.x, 1.5, part.offset.z))
            }
            _ => part,
        });
        let body = Body { mass: 5000., ..Body::dynamic() };
        let tub = scene.add("tub", at(0., 0.4, 0.), Some(body), Shape::Compound { parts: parts.collect() }.into());
        let crates: Vec<_> = (0..100)
            .map(|i| {
                scene.crate_at((i % 5) as f32 * 1.02 - 2.04, 0.95 + (i / 25) as f32, (i / 5 % 5) as f32 * 1.02 - 2.04)
            })
            .collect();
        for i in 0..if crowds { 400 } else { 0 } {
            let place = i / 5;
            let step = |n: i32| 10. + n as f32 * 0.51;
            crowd(&mut scene, 1, at(step(place % 4), 1. + (place / 16) as f32 * 0.51, step(place / 4 % 4)));
        }
        let mut most = 0;
        for _ in 0..60 {
            steps(&mut scene, 1);
            most = most.max(scene.physics.crowded());
            for &one in &crates {
                assert!(scene.place(one).y > scene.place(tub).y + 0.4, "it is at {:?}", scene.place(one));
            }
        }
        (most > 0, crates.iter().map(|&one| scene.place(one).y).fold(f32::MAX, f32::min))
    };
    let (alone, beside) = (run(false), run(true));
    assert_eq!((alone.0, beside.0), (false, true));
    near(alone.1, beside.1, 0.02);
}

#[test]
fn stacks_that_are_no_crowd_each_do_not_get_past_the_limit_together() {
    let mut scene = Scene::with_floor();
    for i in 0..320 {
        let place = i / 5;
        crowd(
            &mut scene,
            1,
            at((place % 4) as f32 * 0.51, 1. + (place / 16) as f32 * 0.51, (place / 4 % 4) as f32 * 0.51),
        );
    }
    steps(&mut scene, 1);
    assert!(scene.physics.crowded() > 0);
    assert!(scene.physics.contacts().len() <= most_pairs(320), "{} touch", scene.physics.contacts().len());
}

/// The solver sees the same with a limit and without, and nobody is ever crowded.
#[test]
fn a_heap_is_no_crowd() {
    let run = |limit| {
        let mut scene = Scene::with_floor();
        scene.physics.crowd_limit = limit;
        for i in 0..240 {
            let (x, y, z) = ((i % 5) as f32, (i / 25) as f32, (i / 5 % 5) as f32);
            let turn = Quat::from_euler(Vec3::new(i as f32, i as f32 * 0.7, 0.3));
            let (gap, shape) = match i % 3 {
                0 => (0.9, Collider::cuboid(Vec3::new(3., 0.1, 0.1))),
                1 => (0.9, Collider::cuboid(Vec3::splat(0.7))),
                _ => (0.9, Collider::ball(0.4)),
            };
            let place = Transform { rotation: turn, ..at(x * gap, 0.7 + y, z * gap) };
            scene.add("one", place, Some(Body::dynamic()), shape);
        }
        for _ in 0..200 {
            scene.run(1);
            assert_eq!(scene.physics.crowded(), 0);
        }
        state_hash(&scene.world)
    };
    assert_eq!(run(24), run(0));
}

/// The first of a crowd are those that come first in the world. They must be the same ones for a loaded save, also when
/// others took the places of some that are gone.
#[test]
fn a_crowd_goes_on_in_the_same_way_after_a_load() {
    let mut scene = Scene::with_floor();
    scene.physics.crowd_limit = 12;
    let mut all = crowd(&mut scene, 60, at(0., 4., 0.));
    // Scenery of which much is spare.
    (0..12).for_each(|_| _ = scene.add("block", at(1.5, 1., 0.), None, Collider::cuboid(Vec3::splat(2.))));
    let mut game = Game { world: scene.world, physics: scene.physics };
    let mut loaded = game.again();
    for step in 0..140 {
        if step % 9 == 4 {
            for game in [&mut game, &mut loaded] {
                game.world.despawn(all[step % 7]);
                game.world.despawn(all[20 + step % 11]);
            }
            for place in [step % 7, 20 + step % 11] {
                let new = [&mut game, &mut loaded].map(|game| {
                    let new = game.world.spawn("new");
                    game.world.with(new, at(0., 4., 0.)).with(new, Body::dynamic());
                    game.world.with(new, Collider::cuboid(Vec3::ONE));
                    new
                });
                assert_eq!(new[0], new[1]);
                all[place] = new[0];
            }
        }
        if step % 5 == 0 {
            loaded = loaded.again();
            assert_eq!(loaded.physics.crowd_limit, 12);
        }
        assert_eq!(game.step(), loaded.step(), "after step {step}");
        assert!(step > 0 || game.physics.crowded() > 0);
    }
}

#[test]
fn those_who_sleep_count_when_others_come_to_them() {
    let mut scene = Scene::with_floor();
    scene.physics.gravity = Vec3::ZERO;
    // Twelve places with 20 each are no crowds, and with 40 each they are.
    let come = |scene: &mut Scene, height: f32| -> Vec<Entity> {
        (0..12).flat_map(|i| crowd(scene, 20, at((i % 4) as f32 * 5., height, (i / 4) as f32 * 5.))).collect()
    };
    let all = come(&mut scene, 5.);
    scene.physics.sync(&mut scene.world);
    all.iter().for_each(|&one| scene.physics.sleep(&mut scene.world, one));
    steps(&mut scene, 1);
    all.iter().for_each(|&one| scene.physics.sleep(&mut scene.world, one));
    steps(&mut scene, 1);
    assert_eq!((scene.physics.crowded(), scene.physics.is_asleep(all[0])), (0, true));
    // They fly into them in one step. Whatever is put there wakes them before.
    for one in come(&mut scene, 8.) {
        scene.body(one).velocity = Vec3::DOWN * 180.;
    }
    steps(&mut scene, 1);
    assert!(scene.physics.is_asleep(all[0]) && scene.physics.contacts().len() <= 12 * 380);
    steps(&mut scene, 1);
    assert_eq!(scene.physics.crowded(), 12 * 36);
    assert!(scene.physics.contacts().len() <= most_pairs(480), "{} touch", scene.physics.contacts().len());
}

#[test]
fn a_sensor_sees_all_of_a_crowd() {
    let mut scene = Scene::with_floor();
    let gate = scene.add("gate", at(0., 3., 0.), None, Collider::ball(3.).sensor());
    let hand = scene.add("hand", at(0.5, 3., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::ONE).sensor());
    crowd(&mut scene, 80, at(0., 3., 0.));
    steps(&mut scene, 1);
    assert_eq!(scene.physics.crowded(), 76);
    assert_eq!(scene.physics.entered(gate).count(), 81);
    assert_eq!(scene.physics.entered(hand).count(), 81);
}

#[test]
fn characters_in_one_place_keep_their_ground_and_walls() {
    let mut scene = Scene::with_floor();
    scene.add("wall", at(3., 2., 0.), None, Collider::cuboid(Vec3::new(1., 4., 30.)));
    let walk = Vec3::new(3., 0., 0.);
    let all: Vec<_> = (0..40)
        .map(|_| {
            let one = scene.world.spawn("walker");
            scene.world.with(one, at(0., 1., 0.)).with(one, Character { walk, ..Character::default() });
            one
        })
        .collect();
    steps(&mut scene, 1);
    assert_eq!(scene.physics.crowded(), 36);
    steps(&mut scene, 240);
    for one in all {
        let place = scene.place(one);
        assert!(place.x < 2.5 && (0.8..1.2).contains(&place.y), "it is at {place:?}");
    }
}

/// A floor of 10 x 10 metres with its top at 0, and walls around it that nobody gets over.
fn room(scale: f32) -> Vec<Piece> {
    let k = f64::from(scale);
    let mut all = vec![piece(Vec3::new(10., 0.4, 10.) * k, Vec3::new(0., -0.2, 0.) * k)];
    for (x, z) in [(-5., 0.), (5., 0.), (0., -5.), (0., 5.)] {
        let size = if x == 0. { Vec3::new(10., 40., 0.4) } else { Vec3::new(0.4, 40., 10.) };
        all.push(piece(size * k, Vec3::new(x, 20., z) * k));
    }
    all
}
/// The same as triangles.
fn mesh(pieces: &[Piece]) -> Shape {
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for piece in pieces {
        let Shape::Box { size } = piece.shape else { panic!("only boxes") };
        let first = points.len() as u32;
        let side = |i: usize, bit: usize| if i >> bit & 1 == 0 { -0.5 } else { 0.5 };
        points.extend(
            (0..8).map(|i| piece.offset + Vec3::new(size.x * side(i, 0), size.y * side(i, 1), size.z * side(i, 2))),
        );
        for [a, b, c, d] in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            triangles.extend([[a, b, c], [a, c, d]].map(|corners: [u32; 3]| corners.map(|corner| corner + first)));
        }
    }
    Shape::Mesh { points, triangles }
}

/// Things that overlap do not hold each other. A house overlaps with all that stands in it.
#[test]
fn nothing_falls_through_a_house_full_of_things() {
    let house = |shape: &str, scene: &mut Scene| match shape {
        "mesh" => _ = scene.add("house", at(0., 0., 0.), None, mesh(&room(1.)).into()),
        "compound" => _ = scene.add("house", at(0., 0., 0.), None, Shape::Compound { parts: room(1.) }.into()),
        // All of the room is inside of one box, and bodies are on top of it.
        "box" => _ = scene.add("house", at(0., -2., 0.), None, Collider::cuboid(Vec3::new(10., 4., 10.))),
        "nested" => {
            // The smallest is in the place of ten larger ones, and none of them has its walls.
            for i in 0..11 {
                let parts = room(1. + i as f32 * 0.2);
                if i > 0 {
                    scene.add("house", at(0., 0., 0.), None, mesh(&parts).into());
                }
                scene.add("house", at(0., 0., 0.), None, Shape::Compound { parts }.into());
            }
        }
        _ => unreachable!(),
    };
    for shape in ["mesh", "compound", "box", "nested"] {
        let mut scene = Scene::new();
        // First the things and then the house, and the other way round.
        for first in [true, false] {
            if first == (shape != "box") {
                house(shape, &mut scene);
            } else {
                for i in 0..30 {
                    let place = at((i % 6) as f32 * 1.4 - 3.5, 0.2, (i / 6) as f32 * 1.6 - 3.2);
                    scene.add("table", place, None, Collider::cuboid(Vec3::new(0.8, 0.9, 0.8)));
                }
            }
        }
        // Equal ones in one place: all but eight are spare.
        for _ in 0..20 {
            scene.add("chest", at(0., 0.5, 0.), None, Collider::cuboid(Vec3::ONE));
        }
        let mut all = crowd(&mut scene, 60, at(0.2, 2.5, 0.1));
        for i in 0..20 {
            all.extend(crowd(&mut scene, 1, at((i % 5) as f32 * 1.6 - 3.3, 2.5, (i / 5) as f32 * 1.8 - 3.)));
        }
        for step in 0..400 {
            steps(&mut scene, 1);
            for &one in &all {
                let place = scene.place(one);
                let inside = shape == "box" || place.x.abs().max(place.z.abs()) < 5.;
                let falls = place.x.abs().max(place.z.abs()) > 5.;
                assert!(
                    inside && (place.y > 0.3 || falls && shape == "box"),
                    "{shape}, step {step}: it is at {place:?}"
                );
            }
        }
    }
}

/// Crates that lie on many equal blocks, whatever happens to some of them.
#[test]
fn equal_fixed_ones_in_one_place_hold_what_lies_on_them() {
    let mut scene = Scene::with_floor();
    let block = |scene: &mut Scene| scene.add("block", at(0., 1., 0.), None, Collider::cuboid(Vec3::new(8., 2., 8.)));
    let blocks: Vec<_> = (0..250).map(|_| block(&mut scene)).collect();
    let loose = Body { can_sleep: false, ..Body::dynamic() };
    let crates: Vec<_> = (0..25)
        .map(|i| {
            let place = at((i % 5) as f32 * 1.5 - 3., 2.6, (i / 5) as f32 * 1.5 - 3.);
            scene.add("crate", place, Some(loose.clone()), Collider::cuboid(Vec3::ONE))
        })
        .collect();
    let held = |scene: &mut Scene, most: usize, height: f32| {
        for _ in 0..40 {
            scene.run(1);
            assert!(scene.physics.contacts().len() <= 25 * most, "{} touch", scene.physics.contacts().len());
            crates.iter().for_each(|&one| assert!(scene.place(one).y > 2.45, "it is at {:?}", scene.place(one)));
        }
        crates.iter().for_each(|&one| near(scene.place(one).y, height, 0.05));
    };
    held(&mut scene, 8, 2.5);
    // The eight that hold the others go: some are gone, some change, some move away.
    blocks[..3].iter().for_each(|&one| _ = scene.world.despawn(one));
    held(&mut scene, 8, 2.5);
    blocks[3..6].iter().for_each(|&one| scene.world.get_mut::<Collider>(one).unwrap().sensor = true);
    held(&mut scene, 11, 2.5);
    blocks[6..8].iter().for_each(|&one| scene.world.get_mut::<Transform>(one).unwrap().position.x = 30.);
    held(&mut scene, 11, 2.5);
    // None of the first eight is left.
    blocks[8..11]
        .iter()
        .for_each(|&one| _ = scene.world.insert(one, Body { kind: BodyKind::Kinematic, ..loose.clone() }));
    // Kinematic ones touch sensors too.
    held(&mut scene, 15, 2.5);
    // One that is a little higher is not spare: they lie on it.
    scene.world.get_mut::<Transform>(blocks[100]).unwrap().position.y = 1.1;
    held(&mut scene, 16, 2.6);
    // Without the limit they touch all.
    scene.physics.crowd_limit = 0;
    scene.world.get_mut::<Transform>(blocks[100]).unwrap().position.y = 1.;
    scene.run(40);
    assert!(scene.physics.contacts().len() > 25 * 200, "{} touch", scene.physics.contacts().len());
    // Only one is left.
    blocks.iter().filter(|&&one| one != blocks[60]).for_each(|&one| _ = scene.world.despawn(one));
    held(&mut scene, 200, 2.5);
}

#[test]
fn small_fixed_ones_inside_of_large_ones_are_spare() {
    let mut scene = Scene::with_floor();
    // Of eight sizes, each with all of the small ones in it.
    for i in 0..8 {
        scene.add("rock", at(0., 1., 0.), None, Collider::cuboid(Vec3::new(4. + i as f32 * 0.1, 2., 4.)));
    }
    for i in 0..60 {
        scene.add("stone", at((i % 5) as f32 * 0.3 - 0.6, 1.2, 0.), None, Collider::ball(0.79));
    }
    let one = scene.crate_at(0., 2.5, 0.);
    scene.run(60);
    near(scene.place(one).y, 2.5, 0.05);
    assert!(scene.physics.touching(one).len() <= 8, "{}", scene.physics.touching(one).len());
    // This one looks out of them.
    let top = scene.add("top", at(0., 1.4, 0.), None, Collider::ball(0.79));
    scene.run(1);
    assert!(scene.physics.touching(one).iter().any(|touch| touch.b == top));
}

#[test]
fn a_crowd_is_told_of_once_and_can_be_counted() {
    let mut scene = Scene::with_floor();
    crowd(&mut scene, 60, at(0., 3., 0.));
    steps(&mut scene, 1);
    let told = scene.physics.problems();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].entity.starts_with("one") && told[0].cause.contains("in the same place"), "{told:?}");
    assert!(told[0].fix.contains("crowd_limit"), "{told:?}");
    let mut game = Game { world: scene.world, physics: scene.physics };
    assert_eq!(find(&game, "physics/counts/crowded").unwrap()[0].1, 56);
    assert_eq!(game.again().physics.problems(), told);
    game.step();
    assert_eq!(game.physics.problems(), told);
    (0..600).for_each(|_| _ = game.step());
    assert_eq!(game.physics.problems(), []);
}

#[test]
fn the_limit_can_be_changed_and_is_saved() {
    let run = |limit: Option<u32>| {
        let mut scene = Scene::with_floor();
        scene.physics.crowd_limit = limit.unwrap_or(scene.physics.crowd_limit);
        crowd(&mut scene, 40, at(0., 3., 0.));
        steps(&mut scene, 1);
        (scene.physics.crowded(), scene.physics.contacts().len())
    };
    // Four stay solid for each other and for the rest: 6 + 4 * 36 pairs, and 40 with the ground or none.
    assert_eq!(run(None), (36, 150));
    assert_eq!(run(Some(38)), (36, 150));
    assert_eq!(run(Some(39)), (0, 40 * 39 / 2));
    assert_eq!(run(Some(0)), (0, 40 * 39 / 2));

    // A save of before there was a limit has none, and gets the usual one.
    let usual = Physics::new();
    assert!(usual.to_save().get("crowd_limit").is_none());
    let mut changed = Physics::new();
    changed.crowd_limit = 7;
    assert_eq!(changed.to_save()["crowd_limit"], 7);
    assert_ne!(state_hash(&usual), state_hash(&changed));
    let (loaded, _) = load_with::<Physics>(&save(&changed), Reader::tolerant()).unwrap();
    assert_eq!((loaded.crowd_limit, usual.crowd_limit), (7, 24));
    let mut set = usual;
    set.set_at(&["crowd_limit"], &100.into(), &mut Reader::tolerant());
    assert_eq!(set.crowd_limit, 100);
}

#[test]
fn extra_iterations_of_a_large_heap_are_limited() {
    let mut scene = Scene::with_floor();
    let eager = Body { iterations: 100, can_sleep: false, ..Body::dynamic() };
    let all: Vec<_> = (0..2000)
        .map(|i| {
            let place = at((i % 10) as f32 * 0.99, 0.5 + (i / 100) as f32 * 0.99, (i / 10 % 10) as f32 * 0.99);
            scene.add("box", place, Some(eager.clone()), Collider::cuboid(Vec3::ONE))
        })
        .collect();
    // Only after a step it is known what touches.
    scene.run(1);
    scene.problem("more extra iterations than one step can take");
    // The wish stays, and is fulfilled again in a small group.
    assert_eq!(scene.body(all[0]).iterations, 100);
    all[20..].iter().for_each(|&one| _ = scene.world.despawn(one));
    scene.run(3);
    assert_eq!(scene.physics.problems(), []);
}
