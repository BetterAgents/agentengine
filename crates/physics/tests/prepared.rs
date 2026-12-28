//! Work can finish in any order. Only sync assigns handles, layers and bodies.
#![cfg(feature = "space")]
use agentengine_core::{Vec2, Vec3, jobs::Pending};
use agentengine_physics::{Body, Collider, Filter, Physics, Piece, Shape};
use agentengine_reflect::{load, save, state_hash};
use agentengine_world::{Transform, World};

fn ground(physics: &mut Physics, y: f32) {
    physics.add_heights("field", Vec2::splat(30.), 17, &[y; 17 * 17]);
    physics.add_model("stone", vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP, Vec3::BACK], vec![[0, 1, 2]]);
}

fn pieces() -> [Collider; 3] {
    let part = Piece {
        shape: Shape::Model { name: "stone".to_owned(), hull: true },
        offset: Vec3::RIGHT,
        rotation: agentengine_core::Quat::IDENTITY,
    };
    [
        Collider::model("field").on("land"),
        Shape::Compound { parts: vec![part] }.into(),
        Collider::cuboid(Vec3::ONE).on("prop"),
    ]
}

#[test]
fn a_worker_can_prepare_shapes_and_models_before_the_entities_exist() {
    let work = Pending::spawn(|| {
        let (mut world, mut worker) = (World::new(), Physics::new());
        ground(&mut worker, 0.);
        for piece in pieces().into_iter().rev() {
            let entity = world.spawn_unnamed();
            world.insert(entity, piece);
        }
        worker.prepare_colliders(&world)
    });
    let (mut world, mut physics) = (World::new(), Physics::new());
    let [floor, post, body] = ["floor", "rock", "box"].map(|name| world.spawn(name));
    for (entity, collider) in [floor, post, body].into_iter().zip(pieces()) {
        world.with(entity, collider);
    }
    world.with(body, Body::dynamic()).with(body, Transform::at(Vec3::new(-2., 4., 0.)));
    let (mut expected, mut ordinary) = (world.clone(), Physics::new());
    ground(&mut ordinary, 0.);
    ordinary.sync(&mut expected);
    let before = state_hash(&physics);
    let prepared = work.collect().unwrap().unwrap();
    assert_eq!(state_hash(&physics), before);
    prepared.install_models(&mut physics);
    physics.sync_prepared(&mut world, &prepared);
    assert_eq!(physics.problems(), []);
    assert_eq!(physics.scenery(), ordinary.scenery());
    assert_eq!(save(&physics), save(&ordinary));
    let (mut restored, notes) = load::<Physics>(&save(&physics)).unwrap();
    assert!(notes.is_empty());
    let mut after = world.clone();
    for tick in 0..120 {
        if tick == 90 {
            for world in [&mut world, &mut expected, &mut after] {
                world.despawn(floor);
                world.despawn(post);
            }
            physics.sync_prepared(&mut world, &prepared);
            ordinary.sync(&mut expected);
            restored.sync(&mut after);
            assert!(physics.ray(Vec3::UP, Vec3::DOWN, 3., &Filter::all().without(body)).is_none());
        }
        for (sim, scene) in [(&mut physics, &mut world), (&mut restored, &mut after), (&mut ordinary, &mut expected)] {
            sim.step(scene);
        }
        for (sim, scene) in [(&physics, &world), (&restored, &after)] {
            assert_eq!(state_hash(scene), state_hash(&expected), "world at tick {tick}");
            assert_eq!(state_hash(sim), state_hash(&ordinary), "physics at tick {tick}");
        }
    }
    assert_eq!(save(&physics), save(&ordinary));
}

#[test]
fn changed_or_missing_models_never_use_an_old_shape() {
    let (mut world, mut worker) = (World::new(), Physics::new());
    let floor = world.spawn("floor");
    world.with(floor, Collider::model("field"));
    ground(&mut worker, 0.);
    let prepared = worker.prepare_colliders(&world).unwrap();
    for height in [None, Some(3.)] {
        let (mut physics, mut ordinary) = (Physics::new(), Physics::new());
        if let Some(height) = height {
            ground(&mut physics, height);
            ground(&mut ordinary, height);
        }
        ordinary.sync(&mut world.clone());
        physics.sync_prepared(&mut world, &prepared);
        assert_eq!(save(&physics), save(&ordinary));
        assert_eq!(physics.heights(floor).map(|h| h.heights[0]), height);
        assert_eq!(physics.problems().is_empty(), height.is_some());
    }
}

#[test]
fn combining_work_uses_the_last_model_and_updates_an_existing_compound() {
    let model = |physics: &mut Physics, y: f32| {
        let points = vec![Vec3::ZERO, Vec3::RIGHT, Vec3::new(0., y, 0.), Vec3::BACK];
        physics.add_model("stone", points, vec![[0, 1, 2]]);
    };
    let mut world = World::new();
    let post = world.spawn("stone");
    world.with(post, pieces()[1].clone());
    let (mut ordinary, mut live, mut worker) = (Physics::new(), Physics::new(), Physics::new());
    model(&mut worker, 1.);
    let early = worker.prepare_colliders(&world).unwrap();
    model(&mut worker, 3.);
    let late = worker.prepare_colliders(&world).unwrap();
    let mut both = late.clone();
    let mut other = world.clone();
    for (height, add) in [(1., &early), (3., &late), (1., &early)] {
        both.extend(add);
        both.install_models(&mut live);
        live.sync_prepared(&mut world, &both);
        model(&mut ordinary, height);
        ordinary.sync(&mut other);
        assert_eq!(save(&live), save(&ordinary));
        let surface = live.surface(post).unwrap();
        assert_eq!(surface.points.iter().map(|v| v.y).fold(0., f32::max), height);
    }
    // A backdated result cannot replace a newer model unless explicitly installed.
    model(&mut live, 3.);
    live.sync_prepared(&mut world, &early);
    model(&mut ordinary, 3.);
    ordinary.sync(&mut other);
    assert_eq!(save(&live), save(&ordinary));
}

#[test]
fn bad_models_and_compound_parts_are_reported_before_installation() {
    let (mut world, mut worker) = (World::new(), Physics::new());
    let post = world.spawn("other");
    world.with(post, pieces()[1].clone());
    worker.add_heights("stone", Vec2::ONE, 2, &[0.; 4]);
    let fault = worker.prepare_colliders(&world).unwrap_err();
    assert!(fault.cause.contains("other") && fault.cause.contains("convex") && !fault.fix.is_empty());
    world.insert(post, Collider::model("field"));
    worker.add_heights("field", Vec2::new(f32::NAN, 3.), 2, &[0.; 4]);
    let fault = worker.prepare_colliders(&world).unwrap_err();
    assert!(fault.cause.contains("other") && fault.cause.contains("width") && !fault.fix.is_empty());
    worker.sync(&mut world);
    assert!(worker.problems().iter().any(|problem| problem.cause.contains("width")));
}
