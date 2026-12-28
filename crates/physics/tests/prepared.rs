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

#[test]
fn ordinary_models_keep_the_original_format() {
    use agentengine_reflect::Reflect;
    let (mut world, mut physics) = (World::new(), Physics::new());
    ground(&mut physics, 0.5);
    for collider in pieces() {
        let entity = world.spawn_unnamed();
        world.with(entity, collider);
    }
    physics.sync(&mut world);
    let saved = physics.to_save();
    assert_eq!(saved["state"]["format"], "1, rapier 0.36.1");
    assert_eq!(saved["state"]["sum"], "f55bf77e89d9ec8d");
    assert_eq!(state_hash(&physics), 0x1530_379b_4155_2b83);
    let (loaded, notes) = load::<Physics>(&save(&physics)).unwrap();
    assert!(notes.is_empty());
    assert_eq!(saved, loaded.to_save());
    assert_eq!(state_hash(&loaded), state_hash(&physics));
}

mod saved {
    use super::*;
    use agentengine_core::{Fault, Result};
    use agentengine_physics::{ColliderResolver, PreparedColliders};
    use agentengine_reflect::{Reader, Reflect, copy_with, load_with};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn batch(y: f32, scale: Vec3) -> PreparedColliders {
        let (mut worker, mut ready) = (Physics::new(), PreparedColliders::default());
        ground(&mut worker, y);
        for collider in pieces() {
            ready.add(&worker, &collider, scale).unwrap();
        }
        ready
    }

    fn grid() -> PreparedColliders {
        let (mut worker, mut ready) = (Physics::new(), PreparedColliders::default());
        let point = |i: u32| Vec3::new((i % 17) as f32 - 8., 0., (i / 17) as f32 - 8.);
        let corners = |i| [[i, i + 17, i + 1], [i + 1, i + 17, i + 18]];
        let triangles = (0..16 * 17).filter(|i| i % 17 < 16).flat_map(corners).collect();
        worker.add_model("a mesh", (0..17 * 17).map(point).collect(), triangles);
        ready.add(&worker, &Collider::model("a mesh"), Vec3::ONE).unwrap();
        ready
    }

    fn resolve(key: &str) -> Result<PreparedColliders> {
        match key {
            "a" | "also" => Ok(batch(0., Vec3::ONE)),
            "high" => Ok(batch(1., Vec3::ONE)),
            "b" => Ok(grid()),
            _ => Err(Fault::new("unknown input").fix("use the matching files")),
        }
    }

    fn reader(f: impl Fn(&str) -> Result<PreparedColliders> + Send + Sync + 'static) -> Reader {
        Reader::tolerant().give(Arc::new(ColliderResolver::new(f)))
    }

    fn again(physics: &Physics, keys: usize) -> Physics {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let read = reader(move |key| {
            seen.fetch_add(1, Ordering::Relaxed);
            resolve(key)
        });
        let bytes = save(physics);
        let (loaded, notes) = load_with::<Physics>(&bytes, read).unwrap();
        assert_eq!(notes, [""; 0]);
        assert_eq!(count.load(Ordering::Relaxed), keys);
        assert_eq!(state_hash(&loaded), state_hash(physics));
        assert_eq!(save(&loaded), bytes);
        loaded
    }

    #[test]
    fn only_geometry_leaves_a_save_with_warm_contacts_and_pending_removals() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let [hole, field, prop, mesh, second, body, other, sensor] =
            ["hole", "field", "prop", "grid", "copy", "box", "ball", "sensor"].map(|name| world.spawn(name));
        let at = |x, y| Transform::at(Vec3::new(x, y, 0.));
        world.with(hole, at(-20., 5.)).with(hole, Body::dynamic()).with(hole, Collider::ball(0.5));
        world.with(field, pieces()[0].clone().one_way());
        world.with(prop, at(7., 0.)).with(prop, pieces()[1].clone());
        world.with(mesh, at(30., 0.)).with(mesh, Collider::model("a mesh"));
        world.with(second, at(50., 0.)).with(second, Collider::model("a mesh"));
        world.with(body, at(0., 0.5)).with(body, Body::dynamic()).with(body, Collider::cuboid(Vec3::ONE));
        world.with(other, at(30., 0.5)).with(other, Body::dynamic()).with(other, Collider::ball(0.5));
        world.with(sensor, at(0., 1.)).with(sensor, Collider::ball(1.).sensor());

        let mut plain = Physics::new();
        {
            let mut combined = resolve("b").unwrap();
            combined.install_models_from(&mut physics, "b");
            let first = resolve("a").unwrap();
            first.install_models_from(&mut physics, "a");
            combined.extend(&first);
            physics.sync_prepared(&mut world, &combined);
            combined.install_models(&mut plain);
            plain.sync_prepared(&mut world.clone(), &combined);
            assert!(save(&physics).len() * 8 < save(&plain).len());
            let before = save(&physics);
            first.install_models_from(&mut physics, "a");
            assert_eq!(save(&physics), before);
        }
        assert_eq!(physics.scenery(), plain.scenery());
        drop(plain);
        for _ in 0..20 {
            physics.step(&mut world);
        }
        let contacts = physics.contacts();
        assert!(contacts.iter().any(|touch| (touch.a, touch.b) == (field, body)));
        assert!(contacts.iter().any(|touch| (touch.a, touch.b) == (mesh, other)));
        assert!(contacts.iter().any(|touch| touch.sensor));
        assert_eq!(physics.problems(), []);
        world.despawn(hole);
        physics.sync(&mut world);
        physics.hit(body, Vec3::new(0., 6., 0.));
        let mut loaded = again(&physics, 2);
        assert_eq!(physics.contacts(), loaded.contacts());
        assert_eq!(physics.surface(prop), loaded.surface(prop));
        assert_eq!(physics.surface(mesh), loaded.surface(mesh));
        let (mut copy, notes) = copy_with(&physics, Reader::tolerant()).unwrap();
        assert!(notes.is_empty());
        assert_eq!(save(&copy), save(&physics));
        let (mut after, mut fork) = (world.clone(), world.clone());
        for tick in 0..80 {
            for (sim, scene) in [(&mut physics, &mut world), (&mut loaded, &mut after), (&mut copy, &mut fork)] {
                if tick == 2 {
                    let new = scene.spawn("new");
                    scene.with(new, at(-1., 2.)).with(new, Collider::ball(0.3)).with(new, Body::dynamic());
                }
                if tick == 30 {
                    scene.despawn(mesh);
                    scene.despawn(second);
                    sim.release_models_from("b");
                }
                sim.step(scene);
            }
            for (sim, scene) in [(&loaded, &after), (&copy, &fork)] {
                assert_eq!(state_hash(scene), state_hash(&world), "world at {tick}");
                assert_eq!(state_hash(sim), state_hash(&physics), "physics at {tick}");
                assert_eq!(sim.events(), physics.events(), "events at {tick}");
            }
        }
        assert!(!again(&physics, 1).has_model("a mesh"));
    }

    #[test]
    fn runtime_edits_and_unprepared_scales_are_saved_in_full() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let [field, stone] = ["field", "stone"].map(|name| world.spawn(name));
        world.with(field, pieces()[0].clone());
        world.with(stone, pieces()[1].clone()).with(stone, Transform::default().scaled(Vec3::splat(2.)));
        let ready = resolve("a").unwrap();
        ready.install_models_from(&mut physics, "a");
        physics.sync_prepared(&mut world, &ready);
        let original = physics.clone();
        physics.add_heights("field", Vec2::splat(30.), 3, &[4.; 9]);
        ready.install_models_from(&mut physics, "a");
        // The new heights are installed, but the collider is still the old one.
        let mut loaded = again(&physics, 1);
        assert_eq!(loaded.heights(field).unwrap().heights, [0.; 289]);
        assert_eq!(loaded.surface(stone), original.surface(stone));
        ready.install_models_from(&mut loaded, "a");
        loaded.sync(&mut world.clone());
        physics.sync(&mut world);
        assert_eq!(state_hash(&physics), state_hash(&loaded));
        assert_eq!(again(&loaded, 1).heights(field).unwrap().heights, [4.; 9]);
        physics.release_models_from("a");
        assert!(physics.has_model("field") && !physics.has_model("stone"));
        assert!(original.has_model("field") && original.has_model("stone"));
        assert_eq!(original.heights(field).unwrap().heights, [0.; 289]);
        assert_eq!(again(&physics, 0).surface(stone), original.surface(stone));
        assert!(load::<Physics>(&save(&physics)).is_ok());
        assert!(load::<Physics>(&save(&original)).is_err());
    }

    #[test]
    fn a_new_source_takes_over_on_the_next_sync_even_across_a_save() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let floor = world.spawn("floor");
        world.with(floor, Collider::model("field"));
        let first = resolve("a").unwrap();
        let next = resolve("high").unwrap();
        first.install_models_from(&mut physics, "a");
        let mut changed = Physics::new();
        next.install_models_from(&mut changed, "a");
        // The model digest matters even before the physics has any colliders.
        assert_ne!(state_hash(&physics), state_hash(&changed));
        physics.sync_prepared(&mut world, &first);
        next.install_models_from(&mut physics, "high");
        first.install_models_from(&mut physics, "a");
        let mut loaded = again(&physics, 2);
        assert_eq!(loaded.heights(floor).unwrap().heights, [0.; 289]);
        for sim in [&mut physics, &mut loaded] {
            sim.release_models_from("a");
            sim.sync_prepared(&mut world.clone(), &next);
            assert_eq!(sim.heights(floor).unwrap().heights, [1.; 289]);
            assert!(sim.has_model("stone"));
        }
        assert_eq!(state_hash(&physics), state_hash(&loaded));
        assert_eq!(again(&loaded, 1).heights(floor), physics.heights(floor));
    }

    #[test]
    fn an_edited_batch_stays_active_until_released_even_across_a_load() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let field = world.spawn("floor");
        world.with(field, Collider::model("field"));
        let ready = batch(0., Vec3::ONE);
        ready.install_models_from(&mut physics, "a");
        physics.keep_models(|name| name == "field");
        physics.add_heights("field", Vec2::ONE, 2, &[7.; 4]);
        let mut restored = again(&physics, 0);
        assert_eq!(restored.model_sources().collect::<Vec<_>>(), ["a"]);
        ready.install_models_from(&mut restored, "a");
        restored.sync_prepared(&mut world, &ready);
        assert_eq!(restored.heights(field).unwrap().heights, [7.; 4]);
        assert!(!restored.has_model("stone"));
        restored.release_models_from("a");
        assert!(restored.model_sources().next().is_none());
        assert!(restored.has_model("field"));
        ready.install_models_from(&mut restored, "a");
        restored.sync_prepared(&mut world, &ready);
        assert_eq!(restored.heights(field).unwrap().heights[0], 0.);
    }

    #[test]
    fn shared_models_last_until_the_final_key_leaves() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let floor = world.spawn("floor");
        world.with(floor, Collider::model("field"));
        for key in ["also", "a", "also"] {
            resolve(key).unwrap().install_models_from(&mut physics, key);
        }
        physics.sync(&mut world);
        assert_eq!(physics.model_sources().collect::<Vec<_>>(), ["a", "also"]);
        let both = again(&physics, 2);
        for (first, last) in [("a", "also"), ("also", "a")] {
            let mut world = world.clone();
            let mut one = both.clone();
            one.release_models_from(first);
            one.release_models_from(first);
            assert_eq!(one.model_sources().collect::<Vec<_>>(), [last]);
            let mut one = again(&one, 1);
            assert!(one.has_model("field") && one.has_model("stone"));
            assert_eq!(one.heights(floor), physics.heights(floor));
            world.despawn(floor);
            one.release_models_from(last);
            one.sync(&mut world);
            assert!(!one.has_model("field") && !one.has_model("stone"));
            assert!(one.model_sources().next().is_none());
            assert!(load::<Physics>(&save(&one)).unwrap().1.is_empty());
        }
        physics.keep_models(|_| false);
        assert!(physics.model_sources().next().is_none());
    }

    #[test]
    fn changed_absent_or_damaged_inputs_do_not_silently_reset_physics() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let field = world.spawn("floor");
        world.with(field, pieces()[0].clone());
        resolve("a").unwrap().install_models_from(&mut physics, "a");
        physics.sync(&mut world);
        let saved = save(&physics);
        let check = |reader, why: &str| {
            let fault = load_with::<Physics>(&saved, reader).err().unwrap();
            assert!(fault.cause.contains(why) && !fault.fix.is_empty(), "{fault}");
        };
        check(Reader::tolerant(), "ColliderResolver");
        check(reader(|_| Err(Fault::new("gone").fix("restore it"))), "gone");
        check(reader(|_| Ok(PreparedColliders::default())), "field");
        check(reader(|_| Ok(batch(1., Vec3::ONE))), "changed");
        check(reader(|_| Ok(batch(0., Vec3::splat(2.)))), "scale");
        for key in ["format", "sum", "data", "sources"] {
            let mut bad = physics.to_save();
            bad["state"][key] = "broken".into();
            let fault = load_with::<Physics>(bad.to_string().as_bytes(), reader(resolve)).err().unwrap();
            assert!(fault.cause.contains("damaged") && !fault.fix.is_empty(), "{fault}");
        }
    }
}
