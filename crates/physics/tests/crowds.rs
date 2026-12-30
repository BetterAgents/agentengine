//! Many things in one place: the pairs of a step stay few, and whatever holds a body goes on to hold it.
#![cfg(feature = "space")]
mod common;
use agentengine_core::{Quat, Vec3};
use agentengine_physics::{Body, BodyKind, Character, Collider, Physics, Piece, Shape, types};
use agentengine_reflect::{Reader, Reflect, Shapes, TypeKind, find, load_with, save, state_hash};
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

/// These tests are about the limit, so they do not depend on what a game gets that sets none.
const LIMIT: u32 = 24;
fn limited(mut scene: Scene) -> Scene {
    scene.physics.crowd_limit = LIMIT;
    scene
}
fn empty() -> Scene {
    limited(Scene::new())
}
fn ground() -> Scene {
    limited(Scene::with_floor())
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
fn walker(scene: &mut Scene, place: Transform, walk: Vec3) -> Entity {
    let one = scene.world.spawn("walker");
    scene.world.with(one, place).with(one, Character { walk, ..Character::default() });
    one
}
fn piece(size: Vec3, offset: Vec3) -> Piece {
    Piece { shape: Shape::Box { size }, offset, rotation: Quat::IDENTITY }
}

#[test]
fn a_crowd_keeps_its_ground_and_comes_apart() {
    let mut scene = ground();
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
        let mut scene = ground();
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
        let mut scene = ground();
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
    let mut scene = ground();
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
        let mut scene = ground();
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
    let mut scene = ground();
    scene.physics.crowd_limit = 12;
    let mut all = crowd(&mut scene, 60, at(0., 4., 0.));
    // Scenery in one place.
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

/// Loaded again before each step, while things come, fall asleep, get visitors and are gone.
#[test]
fn a_load_at_any_time_changes_nothing() {
    let visit = |scene: &mut Scene, count: usize, x: f32, z: f32| {
        for one in crowd(scene, count, at(x, 8., z)) {
            scene.body(one).velocity = Vec3::DOWN * 180.;
        }
    };
    let run = |loads: bool| -> Vec<u64> {
        let mut scene = ground();
        scene.physics.gravity = Vec3::ZERO;
        let blocks: Vec<_> = (0..20).map(|_| block(&mut scene, 2., 2.)).collect();
        let (mut asleep, mut gone) = (Vec::new(), Vec::new());
        let step = |step| {
            match step {
                // Of many fixed ones most are gone, and then the first one comes that can move.
                2 => blocks[8..].iter().for_each(|&one| _ = scene.world.despawn(one)),
                4 => _ = scene.crate_at(0., 2.4, 0.),
                // Twenty are no crowd, but with six more they are.
                6 => asleep = crowd(&mut scene, 20, at(-5., 5., 0.)),
                // Some fly to those who sleep, and in the same step a crowd comes elsewhere. Then it is gone.
                10 => {
                    gone = crowd(&mut scene, 40, at(8., 5., 0.));
                    visit(&mut scene, 6, -5., 0.);
                }
                11 => gone.iter().for_each(|&one| _ = scene.world.despawn(one)),
                20 => asleep = crowd(&mut scene, 40, at(8., 5., 8.)),
                25 => visit(&mut scene, 5, 8., 8.),
                40 => asleep.iter().for_each(|&one| scene.body(one).kind = BodyKind::Fixed),
                45 => asleep.iter().for_each(|&one| scene.body(one).kind = BodyKind::Dynamic),
                _ => {}
            }
            let world = std::mem::replace(&mut scene.world, World::new());
            let mut game = Game { world, physics: std::mem::take(&mut scene.physics) };
            if loads {
                game = game.again();
            }
            if matches!(step, 6..9 | 21) {
                game.physics.sync(&mut game.world);
                asleep.iter().for_each(|&one| game.physics.sleep(&mut game.world, one));
            }
            let hash = game.step();
            (scene.world, scene.physics) = (game.world, game.physics);
            hash
        };
        (0..60).map(step).collect()
    };
    let (once, loaded) = (run(false), run(true));
    let other: Vec<usize> = (0..60).filter(|&step| once[step] != loaded[step]).collect();
    assert!(other.is_empty(), "another hash in steps {other:?}");
}

#[test]
fn those_who_sleep_count_when_others_come_to_them() {
    let mut scene = ground();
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
    let mut scene = ground();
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
    let mut scene = ground();
    scene.add("wall", at(3., 2., 0.), None, Collider::cuboid(Vec3::new(1., 4., 30.)));
    let walk = Vec3::new(3., 0., 0.);
    let all: Vec<_> = (0..40).map(|_| walker(&mut scene, at(0., 1., 0.), walk)).collect();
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
        let mut scene = empty();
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
        // Equal ones in one place.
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

/// A fixed one with its top at this height.
fn block(scene: &mut Scene, size: f32, height: f32) -> Entity {
    scene.add("block", at(0., height - size / 2., 0.), Some(Body::fixed()), Collider::cuboid(Vec3::splat(size)))
}

/// Of twenty equal fixed ones the first eight let a crate through. The others hold it.
#[test]
fn equal_fixed_ones_hold_whatever_the_first_ones_let_through() {
    let mut scene = ground();
    let blocks: Vec<_> = (0..20).map(|_| block(&mut scene, 2., 2.)).collect();
    let one = scene.crate_at(0., 2.6, 0.);
    steps(&mut scene, 60);
    let friends = blocks[..8].iter().copied().chain([one]);
    friends.for_each(|friend| scene.body(friend).group = Some(blocks[0]));
    steps(&mut scene, 1);
    let pairs: Vec<_> = blocks[..8].iter().map(|&block| (block, one)).collect();
    scene.physics.apart(blocks[0], &pairs);
    steps(&mut scene, 100);
    near(scene.place(one).y, 2.5, 0.05);
}

/// The last of nine looks out a little, as a part of its size.
#[test]
fn nothing_sinks_into_a_fixed_one_that_is_a_little_higher() {
    let mut scene = empty();
    (0..8).for_each(|_| _ = block(&mut scene, 100., 0.));
    block(&mut scene, 100., 0.9);
    let one = scene.crate_at(0., 1.5, 0.);
    let hero = walker(&mut scene, at(3., 1.9, 0.), Vec3::ZERO);
    steps(&mut scene, 120);
    near(scene.place(one).y, 1.4, 0.02);
    near(scene.place(hero).y, 1.8, 0.03);
}

#[test]
fn a_trampoline_among_equal_stones_is_hit() {
    let mut scene = ground();
    (0..8).for_each(|_| _ = block(&mut scene, 2., 2.));
    let last = block(&mut scene, 2., 2.);
    scene.world.get_mut::<Collider>(last).unwrap().restitution = 1.;
    let ball = scene.add("ball", at(0., 6., 0.), Some(Body::dynamic()), Collider::ball(0.5));
    let mut hits = 0;
    for _ in 0..120 {
        steps(&mut scene, 1);
        hits += scene.physics.entered(last).filter(|touch| touch.b == ball).count();
    }
    assert!(hits > 0 && scene.place(ball).y > 3., "{hits} hits, and it is at {:?}", scene.place(ball));
}

/// What a character touches is told, also while many fixed ones are in one place elsewhere.
#[test]
fn a_character_is_told_of_its_ground_and_walls() {
    let mut scene = ground();
    let wall = scene.add("wall", at(3., 1., 0.), None, Collider::cuboid(Vec3::new(1., 4., 8.)));
    (0..20).for_each(|_| _ = scene.add("block", at(15., 1., 15.), None, Collider::cuboid(Vec3::splat(2.))));
    let hero = walker(&mut scene, at(0., 1., 0.), Vec3::new(3., 0., 0.));
    let mut entered = Vec::new();
    for _ in 0..120 {
        steps(&mut scene, 1);
        entered.extend(scene.physics.entered(hero).map(|touch| touch.b));
    }
    assert_eq!((entered.len(), entered.contains(&wall)), (2, true));
    assert_eq!(scene.physics.touching(hero).len(), 2);
}

#[test]
fn hundreds_of_sensors_in_one_place_all_see() {
    let mut scene = ground();
    for i in 0..400 {
        let place = at((i % 20) as f32 * 0.1, 5. + (i / 20) as f32 * 0.1, 0.);
        scene.add("sight", place, Some(Body::kinematic()), Collider::ball(5.).sensor());
    }
    let door = scene.add("door", at(0., 5., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::ONE));
    let one = scene.crate_at(3., 5., 0.);
    steps(&mut scene, 1);
    assert_eq!([door, one].map(|one| scene.physics.entered(one).count()), [400, 400]);
}

/// Kinematic ones that wait in one place notice nobody there, so they cost nothing and are no crowd.
#[test]
fn kinematic_ones_that_touch_nobody_are_no_crowd() {
    let run = |limit| {
        let mut scene = ground();
        scene.physics.crowd_limit = limit;
        let bullet =
            |scene: &mut Scene| scene.add("bullet", at(0., 9., 0.), Some(Body::kinematic()), Collider::ball(0.1));
        (0..60).for_each(|_| _ = bullet(&mut scene));
        steps(&mut scene, 5);
        assert_eq!((scene.physics.crowded(), scene.physics.problems().len()), (0, 0));
        scene.physics.to_save()["state"].clone()
    };
    assert_eq!(run(24), run(0));

    // A platform of many, onto which a crowd falls.
    let mut scene = ground();
    let size = Vec3::new(9., 1., 9.);
    (0..40).for_each(|_| _ = scene.add("piece", at(0., 10., 0.), Some(Body::kinematic()), Collider::cuboid(size)));
    let all = crowd(&mut scene, 40, at(0., 11.2, 0.));
    for _ in 0..60 {
        steps(&mut scene, 1);
        for &one in &all {
            let place = scene.place(one);
            assert!(place.y > 10.7 || place.length() > 11.5, "it is at {place:?}");
        }
    }
}

/// A closed cabin on its floor, which is 10 cm thick.
fn cabin(height: f32) -> Collider {
    let wall = |size: [f32; 3], offset: [f32; 3]| piece(Vec3::from(size), Vec3::from(offset));
    let (low, high) = (0.05, height - 0.05);
    let mut parts = vec![wall([2., 0.1, 2.], [0., low, 0.]), wall([2., 0.1, 2.], [0., high, 0.])];
    for side in [-0.95, 0.95] {
        parts.push(wall([0.1, height, 2.], [side, height / 2., 0.]));
        parts.push(wall([2., height, 0.1], [0., height / 2., side]));
    }
    Shape::Compound { parts }.into()
}

/// Somebody in a lift, a crate in a cart and a pile of rods, while hundreds of crates are in each other elsewhere.
#[test]
fn a_crowd_elsewhere_changes_nothing() {
    let run = |crates: usize| {
        let mut scene = ground();
        let up = Body { velocity: Vec3::UP, ..Body::kinematic() };
        let lift = scene.add("lift", at(-12., 1., 0.), Some(up), cabin(2.3));
        let hero = walker(&mut scene, at(-12., 2.1, 0.), Vec3::ZERO);
        let cart = scene.add("cart", at(-8., 0.1, 0.), Some(Body { mass: 100., ..Body::dynamic() }), cabin(2.));
        let load = scene.add("load", at(-8., 0.9, 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::splat(1.2)));
        let rods: Vec<_> = (0..300)
            .map(|i| {
                let rotation = Quat::from_euler(Vec3::new(i as f32 * 37., i as f32 * 71., i as f32 * 13.));
                let step = |n: usize| (n % 6) as f32 * 0.35;
                let place = at(step(i) - 15., 1.5 + (i / 36) as f32 * 0.4, step(i / 6) - 12.);
                let rod = Collider::cuboid(Vec3::new(4., 0.1, 0.1));
                scene.add("rod", Transform { rotation, ..place }, Some(Body::dynamic()), rod)
            })
            .collect();
        for i in 0..crates {
            let step = |n: usize| (n % 8) as f32 * 0.99;
            crowd(&mut scene, 2, at(8. + step(i), 0.5 + (i / 64) as f32 * 0.99, 8. + step(i / 8)));
        }
        steps(&mut scene, 1);
        let touching: Vec<_> = rods.iter().map(|&rod| scene.physics.touching(rod).len()).collect();
        let crowded = scene.physics.crowded();
        steps(&mut scene, 90);
        let height = rods.iter().map(|&rod| scene.place(rod).y).sum::<f32>() / 300.;
        let above = [scene.place(hero).y - scene.place(lift).y, scene.place(load).y - scene.place(cart).y];
        (crowded, touching, height, above)
    };
    let (alone, beside) = (run(0), run(400));
    assert_eq!((alone.0, beside.0), (0, 800));
    // Not one rod passes through another one.
    assert_eq!(alone.1, beside.1);
    // The order in which all are solved is another one, so a pile that tumbles down does not end in the same places.
    near(alone.2, beside.2, 0.15);
    assert_eq!(alone.3.map(|y| (y * 100.).round()), beside.3.map(|y| (y * 100.).round()));
    assert!(beside.3[0] > 0.98 && beside.3[1] > 0.68, "{:?}", beside.3);
}

#[test]
fn any_limit_works() {
    for limit in [1, 2, 3, 4, 5, u32::MAX] {
        for count in [2, 3, 6, 40] {
            let mut scene = ground();
            scene.physics.crowd_limit = limit;
            crowd(&mut scene, count, at(0., 3., 0.));
            steps(&mut scene, 1);
            let crowded = scene.physics.crowded();
            assert_eq!(
                crowded > 0,
                count > 4 && count > limit.saturating_add(1) as usize,
                "{limit}, {count}: {crowded}"
            );
            steps(&mut scene, 5);
        }
    }
}

#[test]
fn a_crowd_is_told_of_once_and_can_be_counted() {
    let mut scene = ground();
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
    let run = |limit| {
        let mut scene = ground();
        scene.physics.crowd_limit = limit;
        crowd(&mut scene, 40, at(0., 3., 0.));
        steps(&mut scene, 1);
        (scene.physics.crowded(), scene.physics.contacts().len())
    };
    // Four stay solid for each other and for the rest: 6 + 4 * 36 pairs, and 40 with the ground or none.
    assert_eq!(run(24), (36, 150));
    assert_eq!(run(38), (36, 150));
    assert_eq!(run(39), (0, 40 * 39 / 2));
    assert_eq!(run(0), (0, 40 * 39 / 2));

    // A save of before there was a limit has none, and gets the usual one. Only another one is in a save and in the hash.
    let usual = Physics::new();
    let save_of = |physics: &Physics| load_with::<Physics>(&save(physics), Reader::tolerant()).unwrap().0;
    assert!(usual.to_save().get("crowd_limit").is_none());
    assert_eq!(save_of(&usual).crowd_limit, usual.crowd_limit);
    let mut shapes = Shapes::default();
    Physics::describe(&mut shapes);
    let kind = &shapes.types().find(|shape| shape.name == "Physics").unwrap().kind;
    let TypeKind::Struct { fields, .. } = kind else { panic!("{kind:?}") };
    assert!(fields.iter().all(|field| field.added == (field.name == "crowd_limit")));
    for limit in [0, 7, 24].into_iter().filter(|limit| *limit != usual.crowd_limit) {
        let mut changed = Physics::new();
        changed.set_at(&["crowd_limit"], &limit.into(), &mut Reader::tolerant());
        assert_eq!(changed.to_save()["crowd_limit"], limit);
        assert_ne!(state_hash(&usual), state_hash(&changed));
        assert_eq!(save_of(&changed).crowd_limit, limit);
    }
}

/// Plates that lie askew in their own box, and cups of a few boxes. In a stack they are no crowd, but in one place.
#[test]
fn a_stack_of_plates_or_cups_is_no_crowd() {
    let askew = Quat::from_euler(Vec3::new(35., 0., 45.));
    let side = |i: i32, bit: i32, size: f32| if i & bit == 0 { -size / 2. } else { size / 2. };
    let points = (0..8).map(|i| askew * Vec3::new(side(i, 1, 1.), side(i, 2, 0.05), side(i, 4, 1.))).collect();
    let plate: Collider = Shape::Hull { points }.into();
    let parts = vec![
        piece(Vec3::new(0.3, 0.01, 0.3), Vec3::new(0., 0.4, 0.)),
        piece(Vec3::new(0.01, 0.4, 0.3), Vec3::new(-0.15, 0.2, 0.)),
    ];
    let cup: Collider = Shape::Compound { parts }.into();
    let plates = (askew.inverse(), Vec3::new(0., 0.05, 0.), &plate);
    let cups = (Quat::IDENTITY, Vec3::new(0.011, 0.012, 0.), &cup);
    for (what, (rotation, apart, shape)) in [("plates", plates), ("cups", cups)] {
        let run = |limit, apart: Vec3| {
            let mut scene = ground();
            scene.physics.crowd_limit = limit;
            for i in 0..50 {
                let place = Transform { rotation, ..Transform::at(Vec3::UP * 0.025 + apart * f64::from(i)) };
                scene.add("one", place, Some(Body::dynamic()), shape.clone());
            }
            steps(&mut scene, 1);
            let crowded = scene.physics.crowded();
            steps(&mut scene, 60);
            (crowded, state_hash(&scene.world))
        };
        assert_eq!(run(24, apart), run(0, apart), "{what}");
        assert_eq!(run(24, Vec3::ZERO).0, 46, "{what}");
    }
}

/// Also where games spawn: at the origin and at whole and half numbers.
#[test]
fn a_crowd_is_seen_wherever_it_is() {
    for size in [0.5, 1., 1.5, 3.] {
        for middle in [-1., 0., 0.5, 1., 1.5, 2., 3., 10.] {
            let mut scene = empty();
            for i in 0..26 {
                let near = |i: i32| (i % 3 - 1) as f32 * 0.02 + middle;
                let place = at(near(i), near(i / 3), near(i / 9));
                scene.add("one", place, Some(Body::dynamic()), Collider::cuboid(Vec3::splat(size)));
            }
            steps(&mut scene, 1);
            assert_eq!(scene.physics.crowded(), 22, "boxes of {size} m at {middle}");
        }
    }
}

#[test]
fn extra_iterations_of_a_large_heap_are_limited() {
    let mut scene = ground();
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
