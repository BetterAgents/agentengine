//! One collider from many models beside each other.
use crate::common::{Scene, at, near};
use agentengine_core::Vec3;
use agentengine_physics::{Body, Collider, Event, Filter, Physics, Tile};
use agentengine_reflect::{load, save, state_hash};
use agentengine_world::{Entity, Transform};

/// A square of 4 metres from its corner, at a height.
fn slab(physics: &mut Physics, name: &str, height: f32) {
    let points = [[0., 0.], [0., 4.], [4., 4.], [4., 0.]].map(|[x, z]| Vec3::new(x, height, z));
    physics.add_model(name, points.to_vec(), vec![[0, 1, 2], [0, 2, 3]]);
}

/// Squares in a row along x, each with the name of its model.
fn lay(physics: &mut Physics, models: &[&str]) {
    let tiles = models.iter().enumerate().filter(|(_, model)| !model.is_empty());
    let tiles = tiles.map(|(i, model)| Tile {
        id: [i as i32, 0, 0],
        at: Vec3::new(i as f32 * 4., 0., 0.),
        model: (*model).to_owned(),
    });
    physics.add_tiles("floor", tiles.collect::<Vec<_>>());
}

/// Four squares with a crate asleep in the middle of each.
fn row() -> (Scene, Entity, [Entity; 4]) {
    let mut scene = Scene::new();
    slab(&mut scene.physics, "high", 0.);
    slab(&mut scene.physics, "low", -1.);
    lay(&mut scene.physics, &["high"; 4]);
    let floor = scene.add("floor", Transform::default(), None, Collider::model("floor"));
    let crates = [0., 1., 2., 3.].map(|i| scene.crate_at(i * 4. + 2., 0.5, 2.));
    scene.run(200);
    assert!(crates.iter().all(|it| scene.physics.is_asleep(*it)));
    (scene, floor, crates)
}

fn down(physics: &Physics, x: f32) -> Option<(Entity, f32)> {
    let hit = physics.ray(Vec3::new(x, 5., 0.5), Vec3::DOWN, 20., &Filter::all())?;
    Some((hit.entity, hit.point.y))
}

#[test]
fn a_change_wakes_only_what_lies_on_that_tile() {
    let (mut scene, floor, crates) = row();
    lay(&mut scene.physics, &["high", "low", "high", "high"]);
    scene.run(1);
    assert_eq!(crates.map(|it| scene.physics.is_asleep(it)), [true, false, true, true]);
    assert_eq!(down(&scene.physics, 4.5), Some((floor, -1.)));
    assert_eq!(down(&scene.physics, 0.5), Some((floor, 0.)));
    scene.run(100);
    near(scene.place(crates[1]).y, -0.5, 0.02);
    near(scene.place(crates[2]).y, 0.5, 0.02);

    // One is gone, and the same once more changes nothing.
    lay(&mut scene.physics, &["high", "low", "high"]);
    scene.run(1);
    assert!(!scene.physics.is_asleep(crates[3]));
    assert!(scene.physics.is_asleep(crates[0]) && down(&scene.physics, 12.5).is_none());
    lay(&mut scene.physics, &["high", "low", "high"]);
    scene.run(1);
    assert!(scene.physics.is_asleep(crates[0]) && scene.physics.is_asleep(crates[2]));
}

#[test]
fn another_model_under_the_same_name_changes_its_tiles() {
    let (mut scene, floor, crates) = row();
    slab(&mut scene.physics, "high", 1.);
    scene.physics.sync(&mut scene.world);
    assert_eq!(down(&scene.physics, 0.5), Some((floor, 1.)));
    assert!(crates.iter().all(|it| !scene.physics.is_asleep(*it)));
}

#[test]
fn every_tile_is_scenery_of_its_own() {
    let (mut scene, floor, _) = row();
    let of_floor = |physics: &Physics| {
        physics.scenery().into_iter().filter(|it| it.entity == floor).map(|it| (it.tile, it.hash)).collect::<Vec<_>>()
    };
    let before = of_floor(&scene.physics);
    assert_eq!(before.iter().map(|it| it.0).collect::<Vec<_>>(), [0, 1, 2, 3].map(|x| Some([x, 0, 0])));
    lay(&mut scene.physics, &["high", "high", "low", "high"]);
    scene.run(1);
    let after = of_floor(&scene.physics);
    let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).map(|(a, _)| a.0.unwrap()[0]).collect();
    assert_eq!(changed, [2]);
    let one = scene.physics.tile_surface(floor, [2, 0, 0]).unwrap();
    assert!(one.points.iter().all(|point| point.y == -1. && (8. ..=12.).contains(&point.x)) && !one.solid);
    assert_eq!(scene.physics.surface(floor).unwrap().triangles.len(), 8);
    assert!(scene.physics.tile_surface(floor, [9, 0, 0]).is_none());
}

#[test]
fn a_saved_game_goes_on_in_the_same_way() {
    let (mut scene, _, crates) = row();
    lay(&mut scene.physics, &["high", "low", "", "high"]);
    scene.run(5);
    // It lies behind the tiles in a save.
    scene.physics.apart(crates[0], &[(crates[1], crates[2])]);
    let (mut physics, notes) = load::<Physics>(&save(&scene.physics)).unwrap();
    assert_eq!(notes, Vec::<String>::new());
    assert_eq!(save(&physics), save(&scene.physics));
    let mut world = scene.world.clone();
    for tick in 0..90 {
        if tick == 30 {
            // The same change in both. What is left out falls into nothing.
            lay(&mut scene.physics, &["low", "low", "", "high"]);
            lay(&mut physics, &["low", "low", "", "high"]);
        }
        scene.run(1);
        physics.step(&mut world);
        assert_eq!(state_hash(&world), state_hash(&scene.world), "world at {tick}");
        assert_eq!(state_hash(&physics), state_hash(&scene.physics), "physics at {tick}");
    }
    near(scene.place(crates[0]).y, -0.5, 0.02);
}

#[test]
fn nothing_of_it_is_in_the_save_of_a_game_without_tiles() {
    let (mut scene, floor, _) = row();
    let with = save(&scene.physics).len();
    scene.world.despawn(floor);
    scene.run(1);
    assert_eq!(scene.physics.keep_tiles(|_| false), ["high"]);
    assert!(!scene.physics.has_tiles("floor"));
    assert!(save(&scene.physics).len() < with);
    let mut plain = Physics::new();
    assert_eq!(save(&Physics::new()), save(&plain));
    plain.add_tiles("floor", []);
    plain.keep_tiles(|_| false);
    assert_eq!(save(&Physics::new()), save(&plain));
}

#[test]
fn its_place_size_shape_and_body_can_change() {
    let (mut scene, floor, crates) = row();
    crates.into_iter().for_each(|it| assert!(scene.world.despawn(it)));
    let see = |scene: &mut Scene, x: f32| {
        scene.physics.sync(&mut scene.world);
        assert_eq!(scene.physics.problems(), []);
        down(&scene.physics, x).map(|hit| hit.1)
    };
    *scene.world.get_mut::<Transform>(floor).unwrap() = at(0., 2., 0.).scaled(Vec3::splat(2.));
    assert_eq!((see(&mut scene, 31.5), see(&mut scene, 32.5)), (Some(2.), None));
    lay(&mut scene.physics, &["high", "high", "high", "low"]);
    assert_eq!((see(&mut scene, 23.5), see(&mut scene, 24.5)), (Some(2.), Some(0.)));

    // A lift that carries all of them.
    scene.world.insert(floor, Body::kinematic());
    assert_eq!(see(&mut scene, 24.5), Some(0.));
    scene.world.get_mut::<Transform>(floor).unwrap().position.y = 3.;
    scene.run(2);
    assert_eq!((see(&mut scene, 1.), see(&mut scene, 24.5)), (Some(3.), Some(1.)));

    scene.world.insert(floor, Collider::cuboid(Vec3::ONE));
    assert_eq!((see(&mut scene, 0.9), see(&mut scene, 24.5)), (Some(4.), None));
    scene.world.insert(floor, Collider::model("floor"));
    assert_eq!((see(&mut scene, 0.9), see(&mut scene, 24.5)), (Some(3.), Some(1.)));
    scene.world.remove::<Collider>(floor);
    assert_eq!(see(&mut scene, 0.9), None);
}

#[test]
fn a_tile_without_its_model_is_a_problem_and_the_others_stay() {
    let (mut scene, floor, _) = row();
    lay(&mut scene.physics, &["high", "gone", "high", "high"]);
    scene.problem("gone");
    assert_eq!((down(&scene.physics, 4.5), down(&scene.physics, 0.5)), (None, Some((floor, 0.))));
}

/// What a game hears of a ball that rolls over ten squares and falls down behind the last one.
fn heard(tiled: bool, sensor: bool) -> Vec<(u32, &'static str)> {
    let mut scene = Scene::new();
    slab(&mut scene.physics, "high", 0.);
    lay(&mut scene.physics, &["high"; 10]);
    let corners = [[0., 0.], [0., 4.], [40., 4.], [40., 0.]].map(|[x, z]| Vec3::new(x, 0., z));
    scene.physics.add_model("whole", corners.to_vec(), vec![[0, 1, 2], [0, 2, 3]]);
    let floor = scene.add("floor", Transform::default(), None, Collider::model(if tiled { "floor" } else { "whole" }));
    let body =
        Body { velocity: Vec3::new(12., 0., 0.), gravity_scale: if sensor { 0. } else { 1. }, ..Body::dynamic() };
    let ball = scene.add("ball", at(1., 0.5, 2.), Some(body), Collider { sensor, ..Collider::ball(0.5) });
    let mut heard = Vec::new();
    for tick in 0..360 {
        // Somebody digs beside it and right below it.
        if tiled && tick == 20 {
            lay(&mut scene.physics, &["high", "high", "high", "high", "high", "high", "high", "high", "high", "gone"]);
            slab(&mut scene.physics, "gone", 0.);
        }
        scene.run(1);
        for event in scene.physics.events() {
            match event {
                Event::Enter(touch) => {
                    assert!([touch.a, touch.b].contains(&floor));
                    heard.push((tick, "enter"));
                }
                Event::Leave(_) => heard.push((tick, "leave")),
                Event::Broke { .. } => unreachable!(),
            }
        }
        let touches = scene.physics.touching(ball);
        assert!(
            touches.len() < 2
                && touches
                    == scene
                        .physics
                        .contacts()
                        .into_iter()
                        .map(|touch| { if touch.a == ball { touch } else { scene.physics.touching(ball)[0] } })
                        .collect::<Vec<_>>()
        );
    }
    heard
}

#[test]
fn who_goes_from_one_tile_to_the_next_has_not_left_the_ground() {
    for sensor in [false, true] {
        let tiles = heard(true, sensor);
        assert_eq!(tiles.iter().map(|it| it.1).collect::<Vec<_>>(), ["enter", "leave"], "{sensor} {tiles:?}");
        let whole = heard(false, sensor);
        assert!(tiles.iter().zip(&whole).all(|(a, b)| a.0.abs_diff(b.0) < 12), "{tiles:?} {whole:?}");
    }
    // The same when all of it goes at once.
    let (mut scene, floor, crates) = row();
    scene.world.insert(crates[0], at(4., 0.5, 2.));
    scene.run(5);
    assert_eq!(scene.physics.touching(crates[0]).len(), 1);
    scene.world.despawn(floor);
    scene.run(1);
    assert_eq!(scene.physics.left(crates[0]).count(), 1);
}
