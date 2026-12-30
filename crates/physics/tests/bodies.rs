//! Bodies and colliders in space, and how they follow the world.
#![cfg(feature = "space")]
mod common;
use agentengine_core::{Quat, Vec3};
use agentengine_physics::{Axis, Body, BodyKind, Collider, Event, Filter, Joint, JointKind, Piece, Shape};
use agentengine_world::{Entity, Transform, World};
use common::{Scene, at, near};

#[test]
fn a_box_falls_and_comes_to_rest() {
    let mut scene = Scene::with_floor();
    let crate_ = scene.crate_at(0., 3., 0.);
    scene.run(30);
    // Half a second: 1.23 metres and 4.9 metres per second.
    near(scene.place(crate_).y, 3. - 1.25, 0.05);
    near(scene.body(crate_).velocity.y, -4.905, 0.01);
    scene.run(170);
    near(scene.place(crate_).y, 0.5, 0.01);
    assert!(scene.physics.is_asleep(crate_));
    assert_eq!(scene.body(crate_).velocity, Vec3::ZERO);
}

#[test]
fn changes_of_the_game_take_effect() {
    let mut scene = Scene::with_floor();
    let crate_ = scene.crate_at(0., 0.5, 0.);
    scene.run(120);
    assert!(scene.physics.is_asleep(crate_));
    // A place.
    scene.world.get_mut::<Transform>(crate_).unwrap().position = Vec3::new(5., 4., 0.);
    scene.run(1);
    near(scene.place(crate_).x, 5., 1e-6);
    near(scene.place(crate_).y, 4., 0.01);
    scene.run(150);
    // A velocity wakes it.
    scene.body(crate_).velocity = Vec3::new(3., 0., 0.);
    scene.run(1);
    assert!(scene.place(crate_).x > 5.03);
    scene.run(200);
    // A mass.
    assert_eq!(scene.physics.mass(crate_), 1.);
    scene.body(crate_).mass = 50.;
    scene.run(1);
    near(scene.physics.mass(crate_), 50., 1e-3);
    scene.body(crate_).density = Some(600.);
    scene.run(1);
    near(scene.physics.mass(crate_), 600., 1e-2);
    // A body at rest that may not rest any more.
    scene.run(60);
    assert!(scene.physics.is_asleep(crate_));
    scene.body(crate_).can_sleep = false;
    scene.run(60);
    assert!(!scene.physics.is_asleep(crate_));
    // A shape: the box is now 3 metres high, so it is pushed up.
    scene.world.get_mut::<Collider>(crate_).unwrap().shape = Shape::Box { size: Vec3::new(1., 3., 1.) };
    scene.run(200);
    near(scene.place(crate_).y, 1.5, 0.02);
    near(scene.physics.mass(crate_), 1800., 1.);
    // Without a body it is scenery, and then nothing.
    scene.world.remove::<Body>(crate_);
    scene.world.get_mut::<Transform>(crate_).unwrap().position.y = 7.;
    scene.run(10);
    assert_eq!(scene.place(crate_).y, 7.);
    let down = |scene: &Scene| scene.physics.ray(Vec3::new(5.2, 20., 0.), Vec3::DOWN, 100., &Filter::all()).unwrap();
    let x = scene.place(crate_).x;
    scene.world.get_mut::<Transform>(crate_).unwrap().position.x = 5.;
    scene.run(1);
    assert!(x > 5.);
    assert_eq!(down(&scene).entity, crate_);
    scene.world.despawn(crate_);
    scene.run(1);
    assert_eq!(scene.world.name(down(&scene).entity), Some("floor"));
}

#[test]
fn who_loses_the_ground_wakes_up() {
    type Change = fn(&mut World, Entity);
    let changes: [Change; 5] = [
        |world, floor| _ = world.despawn(floor),
        |world, floor| _ = world.remove::<Collider>(floor),
        |world, floor| world.get_mut::<Transform>(floor).unwrap().position.y -= 5.,
        |world, floor| world.get_mut::<Collider>(floor).unwrap().sensor = true,
        |world, floor| world.get_mut::<Collider>(floor).unwrap().layers = "elsewhere".into(),
    ];
    for (number, change) in changes.into_iter().enumerate() {
        let mut scene = Scene::with_floor();
        let low =
            scene.add("crate", at(0., 0.5, 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::ONE).hitting("default"));
        let high = scene.crate_at(0., 1.5, 0.);
        scene.run(120);
        assert!(scene.physics.is_asleep(low) && scene.physics.is_asleep(high), "{number}");
        let floor = scene.world.find("floor").unwrap();
        change(&mut scene.world, floor);
        scene.run(30);
        assert!(scene.place(low).y < -0.3 && scene.place(high).y < 0.9, "{number}: {:?}", scene.place(high));
    }
}

#[test]
fn another_gravity_wakes_everything() {
    let mut scene = Scene::with_floor();
    let crate_ = scene.crate_at(0., 0.5, 0.);
    scene.run(120);
    scene.physics.gravity = Vec3::new(0., 5., 0.);
    scene.run(60);
    assert!(scene.place(crate_).y > 2.);
}

#[test]
fn kinematic_bodies_carry_and_push() {
    let mut scene = Scene::with_floor();
    let lift = scene.add("lift", at(0., 0., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::new(3., 0.2, 3.)));
    let load = scene.crate_at(0., 0.6, 0.);
    scene.run(60);
    // By velocity, and by the transform.
    scene.body(lift).velocity = Vec3::new(1., 0., 0.);
    scene.run(60);
    near(scene.place(lift).x, 1., 1e-3);
    near(scene.place(load).x, 1., 0.1);
    scene.body(lift).velocity = Vec3::ZERO;
    for _ in 0..60 {
        scene.world.get_mut::<Transform>(lift).unwrap().position.y += 1. / 60.;
        scene.run(1);
    }
    near(scene.place(lift).y, 1., 1e-3);
    near(scene.place(load).y, 1.6, 0.05);
    // A jump does not throw it away.
    scene.world.get_mut::<Transform>(lift).unwrap().position.x += 20.;
    scene.run(2);
    assert!(scene.body(load).velocity.length() < 1., "{:?}", scene.body(load).velocity);
    // It turns by its spin: a quarter in a second.
    scene.body(lift).spin = Vec3::new(0., 90., 0.);
    scene.run(60);
    let ahead = scene.world.get::<Transform>(lift).unwrap().rotation * Vec3::RIGHT;
    near(ahead.z, -1., 1e-3);
}

#[test]
fn parents_and_scale() {
    let mut scene = Scene::with_floor();
    // A body of two colliders: the mass is shared, and it falls as one.
    let table = scene.add("table", at(0., 1.1, 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::new(2., 0.2, 1.)));
    let legs = scene.add("legs", at(0., -0.6, 0.), None, Collider::cuboid(Vec3::new(0.2, 1., 0.2)));
    scene.world.attach(legs, Some(table)).unwrap();
    scene.world.get_mut::<Body>(table).unwrap().lock = [Axis::TurnX, Axis::TurnZ].into();
    scene.run(100);
    near(scene.place(table).y, 1.1, 0.02);
    near(scene.physics.mass(table), 1., 1e-4);
    assert_eq!(scene.place(legs), Vec3::new(0., -0.6, 0.));
    // Without the legs it falls to the ground.
    scene.world.despawn(legs);
    scene.run(100);
    near(scene.place(table).y, 0.1, 0.02);

    // Scenery below a scaled and turned parent.
    let group = scene.world.spawn("group");
    let turned = Quat::from_euler(Vec3::new(0., 90f32.to_radians(), 0.));
    let mut place = at(10., 0., 0.);
    (place.rotation, place.scale) = (turned, Vec3::splat(2.));
    scene.world.insert(group, place);
    let wall = scene.add("wall", at(0., 1., 2.), None, Collider::cuboid(Vec3::ONE).at(Vec3::new(0., 1., 0.)));
    scene.world.attach(wall, Some(group)).unwrap();
    scene.run(1);
    // 2 along Z becomes 4 along X. The box is 2 metres large, and 4 above the ground.
    let hit = |scene: &Scene, x: f32| {
        let hit = scene.physics.ray(Vec3::new(x, 50., 0.), Vec3::DOWN, 49., &Filter::all());
        hit.map(|hit| (hit.entity, (hit.point.y * 100.).round() / 100.))
    };
    assert_eq!(hit(&scene, 14.9), Some((wall, 5.)));
    assert_eq!(hit(&scene, 15.1), None);
    scene.world.get_mut::<Transform>(group).unwrap().position.x = 0.;
    scene.run(1);
    assert_eq!((hit(&scene, 14.), hit(&scene, 4.)), (None, Some((wall, 5.))));

    // A dynamic body below something that moves stays where it is in the world.
    let ball = scene.add("ball", at(0., 1., 0.), Some(Body::dynamic()), Collider::ball(0.25));
    scene.world.attach(ball, Some(group)).unwrap();
    scene.world.get_mut::<Body>(ball).unwrap().gravity_scale = 0.;
    scene.run(1);
    let before = scene.world.global(ball).origin;
    near(before.y, 2., 1e-5);
    scene.world.get_mut::<Transform>(group).unwrap().position.x += 3.;
    scene.run(1);
    assert!(scene.world.global(ball).origin.distance_to(before) < 1e-4);
    // The scale of the parent counts for its size: a radius of half a metre.
    let side = scene.physics.ray(before + Vec3::new(0., 5., 0.), Vec3::DOWN, 10., &Filter::all()).unwrap();
    near(side.distance, 4.5, 1e-3);
}

#[test]
fn every_shape_holds_a_ball() {
    let corners =
        |size: f32| [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, z)| Vec3::new(x * size, 0., z * size));
    let square = corners(1.).to_vec();
    let hull = corners(1.).into_iter().chain(corners(1.).map(|p| p - Vec3::new(0., 1., 0.))).collect();
    let half = |y: f32| Collider { offset: Vec3::new(0., y, 0.), ..Collider::default() };
    let model = |hull| Shape::Model { name: "block".into(), hull };
    let piece = |x: f32| Piece {
        shape: Shape::Box { size: Vec3::ONE },
        offset: Vec3::new(x, -0.5, 0.),
        rotation: Quat::IDENTITY,
    };
    let shapes = [
        (half(-0.5), Shape::Box { size: Vec3::new(2., 1., 2.) }),
        (half(-0.5), Shape::Cylinder { radius: 1., height: 1. }),
        (half(-0.5), Shape::Cone { radius: 1., height: 1. }),
        (half(-1.), Shape::Capsule { radius: 0.4, height: 2. }),
        (half(-0.5), Shape::Ball { radius: 0.5 }),
        (half(0.), Shape::Hull { points: hull }),
        // From both sides, whatever the order of the corners is.
        (half(0.), Shape::Mesh { points: square.clone(), triangles: vec![[0, 1, 2], [0, 2, 3]] }),
        (half(0.), Shape::Mesh { points: square.clone(), triangles: vec![[0, 2, 1], [0, 3, 2]] }),
        (half(0.), Shape::Heights { size: agentengine_core::Vec2::new(2., 2.), columns: 3, heights: vec![0.; 6] }),
        (half(0.), Shape::Compound { parts: vec![piece(-0.5), piece(0.5)] }),
        (half(0.), model(false)),
        (half(0.), model(true)),
    ];
    for (collider, shape) in shapes {
        let mut scene = Scene::new();
        let mut points = square.clone();
        points.extend(square.iter().map(|p| *p - Vec3::new(0., 1., 0.)));
        scene.physics.add_model("block", points, vec![[0, 1, 2], [0, 2, 3], [4, 5, 6]]);
        scene.add("ground", at(0., 0., 0.), None, Collider { shape: shape.clone(), ..collider });
        let ball = scene.add("ball", at(0., 1., 0.), Some(Body::dynamic()), Collider::ball(0.3));
        scene.body(ball).lock = [Axis::MoveX, Axis::MoveZ].into();
        scene.run(120);
        near(scene.place(ball).y, 0.3, 0.02);
        let hit = scene.physics.ray(Vec3::new(0.001, -5., 0.001), Vec3::UP, 10., &Filter::all().without(ball));
        assert!(hit.is_some(), "{shape:?}");
    }
}

#[test]
fn heights_lie_as_they_are_described() {
    let mut scene = Scene::new();
    // Two rows of three: X grows with the column and Z with the row.
    let heights = vec![0., 1., 2., 3., 4., 5.];
    let shape = Shape::Heights { size: agentengine_core::Vec2::new(4., 2.), columns: 3, heights };
    scene.add("ground", at(0., 0., 0.), None, shape.into());
    scene.run(1);
    let height = |x: f32, z: f32| {
        10. - scene.physics.ray(Vec3::new(x, 10., z), Vec3::DOWN, 20., &Filter::all()).unwrap().distance
    };
    for (x, z, y) in [(-1.99, -0.99, 0.), (0., -0.99, 1.), (1.99, -0.99, 2.), (-1.99, 0.99, 3.), (1.99, 0.99, 5.)] {
        near(height(x, z), y, 0.04);
    }
}

#[test]
fn a_mirrored_mesh_is_still_there() {
    let mut scene = Scene::new();
    let points = vec![Vec3::new(1., 0., -1.), Vec3::new(3., 0., -1.), Vec3::new(1., 0., 1.)];
    let mut place = at(0., 0., 0.);
    place.scale = Vec3::new(-2., 1., 1.);
    let mesh = scene.add("mesh", place, None, Shape::Mesh { points, triangles: vec![[0, 1, 2]] }.into());
    scene.run(1);
    let down = |x| scene.physics.ray(Vec3::new(x, 5., -0.5), Vec3::DOWN, 10., &Filter::all()).map(|hit| hit.entity);
    assert_eq!((down(-3.), down(3.)), (Some(mesh), None));
}

#[test]
fn fast_bodies_do_not_go_through() {
    let mut scene = Scene::new();
    scene.add("wall", at(10., 0., 0.), None, Collider::cuboid(Vec3::new(0.05, 4., 4.)));
    let bullet = scene.add("bullet", at(0., 0., 0.), Some(Body::dynamic()), Collider::ball(0.05));
    *scene.body(bullet) = Body { velocity: Vec3::new(900., 0., 0.), gravity_scale: 0., ..Body::dynamic() };
    // Another body only stops it with `continuous`.
    let plate = scene.add("plate", at(5., 0., 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::new(0.05, 4., 4.)));
    *scene.body(plate) = Body { mass: 1000., gravity_scale: 0., ..Body::dynamic() };
    scene.run(20);
    let x = scene.place(bullet).x;
    assert!((5. ..10.).contains(&x), "{x}");
    *scene.world.get_mut::<Transform>(bullet).unwrap() = at(0., 0., 0.);
    *scene.body(bullet) =
        Body { velocity: Vec3::new(900., 0., 0.), gravity_scale: 0., continuous: true, ..Body::dynamic() };
    scene.run(20);
    assert!(scene.place(bullet).x < 5.1, "{:?}", scene.place(bullet));
}

#[test]
fn settings_of_bodies_and_colliders() {
    let mut scene = Scene::with_floor();
    let floats = scene.crate_at(0., 5., 0.);
    scene.body(floats).gravity_scale = 0.;
    let slow = scene.crate_at(3., 5., 0.);
    *scene.body(slow) = Body { gravity_scale: 0., damping: 1., velocity: Vec3::new(0., 0., 1.), ..Body::dynamic() };
    let held = scene.crate_at(6., 5., 0.);
    scene.body(held).lock = [Axis::MoveY].into();
    let ball = scene.add("ball", at(-3., 2., 0.), Some(Body::dynamic()), Collider::ball(0.5));
    scene.world.get_mut::<Collider>(ball).unwrap().restitution = 1.;
    let fixed = scene.crate_at(-6., 5., 0.);
    scene.body(fixed).kind = BodyKind::Fixed;
    scene.run(60);
    assert_eq!([scene.place(floats).y, scene.place(held).y, scene.place(fixed).y], [5.; 3]);
    near(scene.body(slow).velocity.z, 1. / std::f32::consts::E, 0.01);
    // The ball fell 1.5 metres in 0.55 seconds and is on its way up again.
    assert!(scene.body(ball).velocity.y > 0.5);
    // On ice nothing brakes: both have to be smooth.
    let ice = scene.world.find("floor").unwrap();
    let puck = scene.crate_at(0., 0.5, 5.);
    scene.run(60);
    scene.body(puck).velocity.x = 2.;
    scene.world.get_mut::<Collider>(ice).unwrap().friction = 0.;
    scene.run(1);
    assert_eq!(scene.physics.events(), []);
    scene.run(60);
    near(scene.place(puck).x, 2.03, 0.05);
}

#[test]
fn layers_decide_who_meets() {
    let mut scene = Scene::with_floor();
    let ghost = scene.add("ghost", at(0., 1., 0.), Some(Body::dynamic()), Collider::ball(0.5).on("ghost"));
    let monk = scene.add("monk", at(3., 1., 0.), Some(Body::dynamic()), Collider::ball(0.5).hitting("!default"));
    let crate_ = scene.crate_at(6., 0.5, 0.);
    scene.world.get_mut::<Collider>(crate_).unwrap().hits = ["default", "ghost"].into();
    scene.run(60);
    assert!(scene.place(ghost).y > 0.4 && scene.place(monk).y < -1. && scene.place(crate_).y > 0.4);
    // A name that is on nothing is most likely wrong.
    scene.world.get_mut::<Collider>(crate_).unwrap().hits = "gost".into();
    scene.physics.step(&mut scene.world);
    let problem = &scene.physics.problems()[0];
    assert!(problem.cause.contains("`gost`") && problem.fix.contains("`ghost`"), "{problem:?}");
}

#[test]
fn pushes() {
    let mut scene = Scene::new();
    scene.physics.gravity = Vec3::ZERO;
    let [a, b, c] = [0., 10., 20.].map(|x| scene.crate_at(x, 0., 0.));
    scene.body(b).mass = 2.;
    scene.physics.hit(a, Vec3::new(0., 3., 0.));
    scene.physics.hit(b, Vec3::new(0., 3., 0.));
    scene.physics.hit_at(c, Vec3::new(0., 1., 0.), Vec3::new(20.5, 0., 0.));
    scene.run(1);
    near(scene.body(a).velocity.y, 3., 1e-5);
    near(scene.body(b).velocity.y, 1.5, 1e-5);
    // 0.5 metres off the middle of a cube of 1 kilogram: 0.5 / (1/6) = 3 radians per second.
    near(scene.body(c).spin.z, 3f32.to_degrees(), 1.);
    // A force of 6 newtons for a second, on 2 kilograms.
    for _ in 0..60 {
        scene.physics.push(b, Vec3::new(6., 0., 0.));
        scene.run(1);
    }
    near(scene.body(b).velocity.x, 3., 0.01);
    scene.run(10);
    near(scene.body(b).velocity.x, 3., 0.01);
    scene.physics.turn(b, Vec3::new(0., 20., 0.));
    scene.run(1);
    // 20 / 60 / (2 / 6) = 1 radian per second.
    near(scene.body(b).spin.y, 1f32.to_degrees(), 0.5);

    let mut scene = Scene::with_floor();
    let near_by = scene.crate_at(2., 0.5, 0.);
    let far = scene.crate_at(9., 0.5, 0.);
    scene.run(60);
    scene.physics.explode(Vec3::new(0., 0.2, 0.), 5., 10.);
    scene.run(1);
    assert!(scene.body(near_by).velocity.x > 4. && scene.body(far).velocity == Vec3::ZERO);
    // Who cannot be pushed is a mistake that somebody has to see.
    let floor = scene.world.find("floor").unwrap();
    scene.physics.hit(floor, Vec3::UP);
    scene.problem("nothing can push it");
    scene.run(1);
}

#[test]
fn events_tell_what_began_and_ended() {
    let mut scene = Scene::with_floor();
    let floor = scene.world.find("floor").unwrap();
    let zone = scene.add("zone", at(0., 1., 0.), None, Collider::cuboid(Vec3::new(2., 2., 2.)).sensor());
    let ball = scene.add("ball", at(0., 5., 0.), Some(Body::dynamic()), Collider::ball(0.5));
    let mut log = Vec::new();
    for step in 0..120 {
        scene.run(1);
        log.extend(scene.physics.events().iter().map(|event| (step, *event)));
        for touch in scene.physics.entered(ball).filter(|touch| touch.b == floor) {
            assert!(touch.normal.y > 0.99 && touch.point.y.abs() < 0.1 && touch.impulse > 3., "{touch:?}");
        }
    }
    let [(first, Event::Enter(sensor)), (second, Event::Enter(hit))] = log[..] else { panic!("{log:?}") };
    assert!(first < second && sensor.sensor && !hit.sensor);
    assert_eq!((sensor.a, sensor.b, hit.a, hit.b), (zone, ball, floor, ball));
    let around: Vec<_> = scene.physics.touching(ball).iter().map(|touch| touch.b).collect();
    assert_eq!(around, [floor, zone]);
    assert_eq!(scene.physics.contacts().len(), 2);
    // Gone is also an end.
    scene.world.despawn(ball);
    scene.run(1);
    let left: Vec<_> = scene.physics.left(zone).map(|touch| (touch.a, touch.b)).collect();
    assert_eq!(left, [(zone, ball)]);
    assert_eq!(scene.physics.left(floor).count(), 1);
    assert!(scene.physics.contacts().is_empty());
}

#[test]
fn a_ray_for_a_collider_requires_both_layer_masks() {
    let mut scene = Scene::new();
    let actor = scene.add("actor", at(0., 2., 0.), None, Collider::ball(0.1).on("actor").hitting(["floor", "base"]));
    let slab = Collider::cuboid(Vec3::new(4., 0.1, 4.));
    let top = scene.add("top", at(0., 1., 0.), None, slab.clone());
    let base = scene.add("base", at(0., 0., 0.), None, slab.clone().on("base").hitting("actor"));
    let from = Vec3::UP * 2.;
    let filter = Filter::all().without(actor);
    for on in ["floor", "trim"] {
        for hits in ["actor", "!actor"] {
            scene.world.insert(top, slab.clone().on(on).hitting(hits));
            scene.physics.sync(&mut scene.world);
            let ray = |filter: &Filter| scene.physics.ray_for(actor, from, Vec3::DOWN, 3., filter).unwrap().entity;
            assert_eq!(ray(&filter), if on == "floor" && hits == "actor" { top } else { base });
            assert_eq!(ray(&Filter::on("base")), base);
            assert_eq!(scene.physics.ray(from, Vec3::DOWN, 3., &filter).unwrap().entity, top);
        }
    }
    scene.world.despawn(actor);
    scene.physics.sync(&mut scene.world);
    assert!(scene.physics.ray_for(actor, from, Vec3::DOWN, 3., &filter).is_none());
}

#[test]
fn questions() {
    let mut scene = Scene::with_floor();
    let [near_by, far] = [3., 6.].map(|x| scene.crate_at(x, 1., 0.));
    scene.world.get_mut::<Collider>(far).unwrap().layers = "enemy".into();
    let zone = scene.add("zone", at(1., 1., 0.), None, Collider::ball(0.5).sensor());
    // Also what was made a moment ago is there.
    scene.physics.sync(&mut scene.world);
    let (physics, from) = (&scene.physics, Vec3::new(0., 1., 0.));
    let all = Filter::all();
    let hit = physics.ray(from, Vec3::RIGHT * 7., 100., &all).unwrap();
    assert_eq!((hit.entity, hit.point, hit.normal), (near_by, Vec3::new(2.5, 1., 0.), Vec3::LEFT));
    near(hit.distance, 2.5, 1e-5);
    assert!(physics.ray(from, Vec3::RIGHT, 2., &all).is_none());
    assert_eq!(physics.ray(from, Vec3::RIGHT, 100., &Filter::on("enemy")).unwrap().entity, far);
    assert!(physics.ray(from, Vec3::RIGHT, 100., &Filter::on("nobody")).is_none());
    assert_eq!(physics.ray(from, Vec3::RIGHT, 100., &Filter::all().without(near_by)).unwrap().entity, far);
    assert_eq!(physics.ray(from, Vec3::RIGHT, 100., &Filter::all().sensors()).unwrap().entity, zone);
    let order: Vec<_> = physics.ray_all(from, Vec3::RIGHT, 100., &all.clone().sensors());
    assert_eq!(order.iter().map(|hit| hit.entity).collect::<Vec<_>>(), [zone, near_by, far]);
    // Starting inside.
    let inside = physics.ray(Vec3::new(3., 1., 0.), Vec3::RIGHT, 100., &all).unwrap();
    assert_eq!((inside.entity, inside.distance, inside.normal), (near_by, 0., Vec3::ZERO));

    let ball = Shape::Ball { radius: 0.5 };
    let hit = physics.cast(&ball, &Transform::at(from), Vec3::RIGHT * 10., &all).unwrap();
    near(hit.distance, 2., 1e-3);
    assert!(hit.entity == near_by && hit.normal.x < -0.99);
    assert!(physics.cast(&ball, &Transform::at(from), Vec3::RIGHT * 1.9, &all).is_none());
    assert_eq!(physics.overlap(&ball, &at(2.2, 1., 0.), &all), [near_by]);
    let floor = scene.world.find("floor").unwrap();
    let large = Shape::Box { size: Vec3::splat(9.) };
    assert_eq!(physics.overlap(&large, &at(3., 1., 0.), &all), [floor, near_by, far]);
    let hit = physics.closest(Vec3::new(3., 3.5, 0.), 5., &all).unwrap();
    assert!(hit.entity == near_by && hit.point == Vec3::new(3., 1.5, 0.) && hit.normal == Vec3::UP);
    assert!(physics.closest(Vec3::new(3., 3.5, 0.), 1., &all).is_none());
}

#[test]
fn bad_input_is_told_and_does_no_harm() {
    let bad = |change: fn(&mut World, Entity), text: &str| {
        let mut scene = Scene::with_floor();
        let crate_ = scene.crate_at(0., 0.5, 0.);
        scene.run(30);
        change(&mut scene.world, crate_);
        scene.problem(text);
        let problem = scene.physics.problems().remove(0);
        assert!(problem.entity == "crate" && !problem.fix.is_empty(), "{problem:?}");
        // It goes on, and it is well again when the input is.
        (0..30).for_each(|_| scene.physics.step(&mut scene.world));
        let place = scene.world.get_mut::<Transform>(crate_).unwrap();
        *place = at(0., 0.5, 0.);
        scene.world.insert(crate_, Body::dynamic());
        scene.world.insert(crate_, Collider::default());
        scene.run(60);
        near(scene.place(crate_).y, 0.5, 0.01);
    };
    bad(|world, e| world.get_mut::<Transform>(e).unwrap().position.x = f32::NAN, "not a number");
    bad(|world, e| world.get_mut::<Transform>(e).unwrap().scale.x = f32::INFINITY, "not a number");
    bad(|world, e| world.get_mut::<Transform>(e).unwrap().position.x = 1e30, "too far away");
    // Rapier would panic on it.
    bad(|world, e| world.get_mut::<Transform>(e).unwrap().scale = Vec3::splat(1e30), "size");
    // Rapier would look for seconds for the triangles that it meets.
    bad(|world, e| world.get_mut::<Transform>(e).unwrap().scale.x = 3e6, "3000000 long and only 1 thick");
    bad(|world, e| world.get_mut::<Body>(e).unwrap().velocity.x = f32::NAN, "velocity");
    bad(|world, e| world.get_mut::<Body>(e).unwrap().mass = 0., "mass");
    bad(|world, e| world.get_mut::<Body>(e).unwrap().mass = f32::NAN, "mass");
    let shapes: [(fn() -> Shape, &str); 12] = [
        (|| Shape::Box { size: Vec3::new(1., 0., 1.) }, "size"),
        (|| Shape::Box { size: Vec3::new(1., f32::NAN, 1.) }, "size"),
        (|| Shape::Ball { radius: -1. }, "radius"),
        (|| Shape::Capsule { radius: 1., height: 0. }, "height"),
        (|| Shape::Hull { points: vec![] }, "no convex shape"),
        (|| Shape::Hull { points: vec![Vec3::ONE; 9] }, "no convex shape"),
        (|| Shape::Hull { points: vec![Vec3::splat(f32::NAN); 9] }, "not a number"),
        (|| Shape::Mesh { points: vec![Vec3::ONE; 3], triangles: vec![[0, 1, 9]] }, "point 9 of 3"),
        (|| Shape::Mesh { points: vec![Vec3::ONE; 3], triangles: vec![[0, 1, 2]] }, "no triangle"),
        (|| Shape::Heights { size: agentengine_core::Vec2::ONE, columns: 0, heights: vec![] }, "0 heights"),
        (|| Shape::Compound { parts: vec![] }, "no parts"),
        (|| Shape::Model { name: "nothing".into(), hull: true }, "no model `nothing`"),
    ];
    for (shape, text) in shapes {
        let mut scene = Scene::with_floor();
        let crate_ = scene.crate_at(0., 0.5, 0.);
        scene.run(10);
        scene.world.get_mut::<Collider>(crate_).unwrap().shape = shape();
        scene.problem(text);
        scene.problem(text);
        scene.world.insert(crate_, Collider::default());
        scene.world.insert(crate_, at(0., 0.5, 0.));
        scene.run(60);
        near(scene.place(crate_).y, 0.5, 0.01);
    }
    let mut scene = Scene::with_floor();
    let mesh = Shape::Mesh { points: vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP], triangles: vec![[0, 1, 2]] };
    scene.add("cloth", at(0., 3., 0.), Some(Body::dynamic()), mesh.into());
    scene.problem("hollow");
}

#[test]
fn only_what_moves_and_is_thin_has_a_longest_size() {
    let bar = |long, thick| Collider::cuboid(Vec3::new(long, thick, thick));
    let all = [
        (Body::dynamic(), bar(1e5, 1.)),
        (Body::dynamic(), bar(1e6, 1e4)),
        (Body::dynamic(), Collider::ball(4e6)),
        (Body::kinematic(), bar(3e6, 1.)),
        (Body::fixed(), bar(3e6, 1.)),
    ];
    for (body, collider) in all {
        let mut scene = Scene::new();
        let one = scene.add("bar", at(0., 0., 0.), Some(body), collider);
        scene.run(3);
        // The shape stays, but now it moves.
        if scene.world.get::<Collider>(one) == Some(&bar(3e6, 1.)) {
            scene.world.insert(one, Body::dynamic());
            scene.problem("3000000 long");
        }
    }
}

#[test]
fn another_world_replaces_everything() {
    let mut scene = Scene::with_floor();
    scene.crate_at(0., 0.5, 0.);
    scene.run(3);
    // The same number of entities and changes, but another level.
    let mut other = Scene::new();
    other.add("floor", at(100., -0.5, 0.), None, Collider::cuboid(Vec3::new(40., 1., 40.)));
    let moved = other.crate_at(100., 0.5, 0.);
    scene.world = other.world;
    scene.run(1);
    let down = |x| scene.physics.ray(Vec3::new(x, 9., 0.), Vec3::DOWN, 20., &Filter::all()).map(|hit| hit.entity);
    assert_eq!((down(0.), down(100.)), (None, Some(moved)));
}

#[test]
fn there_is_a_highest_speed() {
    let mut scene = Scene::new();
    let shot = scene.crate_at(0., 0., 0.);
    scene.body(shot).velocity = Vec3::new(1000., 0., 0.);
    scene.run(60);
    near(scene.place(shot).x, 400., 1.);
}

#[test]
fn a_platform_with_a_wrong_velocity_stays_where_it_is() {
    for wrong in [f32::NAN, f32::INFINITY, 1e30] {
        let mut scene = Scene::with_floor();
        let lift = scene.add("lift", at(0., 2., 0.), Some(Body::kinematic()), Collider::cuboid(Vec3::ONE));
        scene.body(lift).velocity.x = wrong;
        (0..3).for_each(|_| scene.physics.step(&mut scene.world));
        assert_eq!(scene.place(lift), Vec3::new(0., 2., 0.), "{wrong}");
        scene.body(lift).velocity.x = 1.;
        scene.run(60);
        near(scene.place(lift).x, 1., 0.01);
    }
}

#[test]
fn a_wall_is_what_takes_sound_and_nothing_else() {
    use agentengine_reflect::Reflect;
    let mut scene = Scene::with_floor();
    let wall = scene.add("wall", at(0., 1.5, 0.), None, Collider::cuboid(Vec3::new(0.4, 3., 6.)));
    let ball = scene.add("ball", at(3., 1., 0.), Some(Body::kinematic()), Collider::ball(0.3));
    scene.run(1);
    let (left, right) = (Vec3::new(-4., 1., 0.), Vec3::new(5., 1., 0.));
    let found = scene.physics.wall_between(left, right, false).unwrap();
    assert_eq!(found.entity, wall.to_bits());
    near(found.near, 3.8, 1e-3);
    near(found.far, 4.8, 1e-3);
    // Around it, over it, and only through the ball.
    let through = |from: Vec3, to: Vec3| scene.physics.wall_between(from, to, false);
    assert_eq!(through(Vec3::new(-4., 1., 4.), Vec3::new(5., 1., 4.)), None);
    assert_eq!(through(Vec3::new(-4., 4., 0.), Vec3::new(5., 4., 0.)), None);
    assert!(through(Vec3::new(1., 1., 0.), right).is_none() && scene.world.contains(ball));
    // A lamp that is a little inside of the wall is not behind it, seen from its side, and is with another one there.
    let lamp = scene.physics.wall_between(left, Vec3::new(-0.1, 1.5, 0.), false).unwrap();
    assert!(!lamp.parts() && lamp.far == 0. && lamp.entity == wall.to_bits());
    near(lamp.near, 3.831, 0.001);
    let other = scene.add("other", at(-2., 1.5, 0.), None, Collider::cuboid(Vec3::new(0.4, 3., 6.)));
    scene.run(1);
    let lamp = scene.physics.wall_between(left, Vec3::new(-0.1, 1.5, 0.), false).unwrap();
    assert!(lamp.parts() && lamp.entity == other.to_bits());
    assert!(scene.physics.wall_between(left, right, true).is_none(), "this is no flat world");
}

#[test]
fn a_floor_of_many_parts_is_touched_like_one_of_a_box() {
    let corners = [(-2., -2.), (2., -2.), (2., 2.), (-2., 2.)].map(|(x, z)| Vec3::new(x, 0., z)).to_vec();
    let slab = |x: f32| Piece {
        shape: Shape::Box { size: Vec3::new(2., 1., 4.) },
        offset: Vec3::new(x, -0.5, 0.),
        rotation: Quat::IDENTITY,
    };
    let floors = [
        ("box", Collider { offset: Vec3::new(0., -0.5, 0.), ..Collider::cuboid(Vec3::new(4., 1., 4.)) }),
        ("mesh", Shape::Mesh { points: corners, triangles: vec![[0, 2, 1], [0, 3, 2]] }.into()),
        ("compound", Shape::Compound { parts: vec![slab(-1.), slab(1.)] }.into()),
        (
            "heights",
            Shape::Heights { size: agentengine_core::Vec2::new(4., 4.), columns: 3, heights: vec![0.; 9] }.into(),
        ),
    ];
    let bodies = [
        ("ball", Collider::ball(0.5)),
        ("capsule", Collider::capsule(0.3, 1.)),
        ("crate", Collider::cuboid(Vec3::ONE)),
    ];
    let mut wrong = Vec::new();
    for (floor, ground) in floors {
        for (name, body) in &bodies {
            // On the seam of the parts, and well inside one of them.
            for x in [0., 0.9] {
                let mut scene = Scene::new();
                let ground = scene.add("floor", at(0., 0., 0.), None, ground.clone());
                let body = scene.add(name, at(x, 2., -0.3), Some(Body::dynamic()), body.clone());
                scene.body(body).lock = [Axis::TurnX, Axis::TurnY, Axis::TurnZ].into();
                let mut hits = Vec::new();
                for _ in 0..120 {
                    scene.run(1);
                    hits.extend(scene.physics.entered(body));
                }
                let good = |touch: &agentengine_physics::Touch| {
                    touch.b == ground && touch.point.y.abs() < 0.1 && touch.normal.y > 0.99
                };
                let heard = matches!(&hits[..], [hit] if good(hit) && hit.impulse > 1.);
                let now = scene.physics.touching(body);
                let felt = matches!(&now[..], [touch] if good(touch) && touch.impulse > 0.);
                let all = scene.physics.contacts();
                if !heard || !felt || all.len() != 1 || all[0].impulse <= 0. {
                    wrong.push(format!("{name} at {x} on {floor}: heard {hits:?}, touching {now:?}, all {all:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_sleeping_limb_and_its_collider_stay_together_beside_an_active_one() {
    let mut scene = Scene::new();
    let resting = scene.add("ball", at(0., 1., 0.), Some(Body::dynamic()), Collider::ball(0.5));
    let other = scene.add("other", at(1., 1., 0.), Some(Body::dynamic()), Collider::ball(0.5));
    let kind = JointKind::Limb {
        middle: Quat::IDENTITY,
        axis: Vec3::UP,
        swing: 75.,
        twist: [-10., 10.],
        aim: Quat::IDENTITY,
        tone: [0., 0.],
    };
    let upper = scene.add("upper", at(0., 2.2, 0.), Some(Body::dynamic()), Collider::ball(0.5));
    scene.world.insert(resting, Joint::new(kind, upper).at(Vec3::UP * 0.6));
    scene.body(other).can_sleep = false;
    scene.run(1);
    scene.physics.sleep(&mut scene.world, resting);
    scene.physics.sleep(&mut scene.world, upper);
    for _ in 0..8 {
        scene.run(1);
        let centre = scene.place(resting);
        let hit = scene.physics.ray(centre + Vec3::UP, Vec3::DOWN, 2., &Filter::all().without(upper)).unwrap();
        assert_eq!(hit.entity, resting);
        near(hit.distance, 0.5, 1e-6);
        if scene.physics.is_asleep(resting) {
            assert_eq!(scene.body(resting).velocity, Vec3::ZERO);
        }
    }
}

/// Floors with their top at 0.
fn floors() -> [(&'static str, f32, Collider); 4] {
    let corner = |x, z| Vec3::new(x, 0., z);
    let half = |x| Piece {
        shape: Shape::Box { size: Vec3::new(9., 1., 18.) },
        offset: Vec3::new(x, -0.5, 0.),
        rotation: Quat::IDENTITY,
    };
    let mesh = Shape::Mesh {
        points: vec![corner(-9., -9.), corner(9., -9.), corner(9., 9.), corner(-9., 9.)],
        triangles: vec![[0, 2, 1], [0, 3, 2]],
    };
    let heights = Shape::Heights { size: agentengine_core::Vec2::splat(18.), columns: 3, heights: vec![0.; 9] };
    [
        ("box", -0.5, Collider::cuboid(Vec3::new(18., 1., 18.))),
        ("mesh", 0., mesh.into()),
        ("heights", 0., heights.into()),
        ("compound", 0., Shape::Compound { parts: vec![half(-4.5), half(4.5)] }.into()),
    ]
}

#[test]
fn a_body_put_to_sleep_beside_an_awake_one_does_not_sink() {
    let limb = JointKind::Limb {
        middle: Quat::IDENTITY,
        axis: Vec3::UP,
        swing: 30.,
        twist: [-10., 10.],
        aim: Quat::IDENTITY,
        tone: [0., 0.],
    };
    let hinge = JointKind::Hinge { axis: Vec3::UP, limits: None, motor: None };
    // One that only touches, the parts of a joint, and a figure with one limb, which has a group and no joint.
    let ways = [None, Some(JointKind::Fixed), Some(JointKind::Ball), Some(hinge), Some(limb)];
    let mut wrong = Vec::new();
    for (floor, y, ground) in floors() {
        for (way, group) in ways.iter().map(|way| (way, false)).chain([(&None, true)]) {
            let mut scene = Scene::new();
            scene.add("floor", at(0., y, 0.), None, ground.clone());
            let awake = scene.crate_at(1., 0.5, 0.);
            scene.body(awake).can_sleep = false;
            let shape = if group { Collider::capsule(0.5, 1.) } else { Collider::cuboid(Vec3::ONE) };
            let body = scene.add("sleeper", at(0., 0.5, 0.), Some(Body::dynamic()), shape);
            scene.body(body).group = group.then_some(awake);
            if let Some(kind) = way {
                scene.world.insert(body, Joint::new(kind.clone(), awake).at(Vec3::RIGHT * 0.5));
            }
            scene.run(30);
            scene.physics.sleep(&mut scene.world, body);
            let mut sunk = 0f32;
            for _ in 0..60 {
                scene.run(1);
                // The transform of a sleeper stays, so ask where its collider is.
                let hits = scene.physics.ray_all(Vec3::UP * 9., Vec3::DOWN, 30., &Filter::all().without(awake));
                let top = hits.iter().find(|hit| hit.entity == body).map_or(-9., |hit| hit.point.y);
                sunk = sunk.max(1. - top).max((0.5 - scene.place(body).y).abs());
            }
            if sunk > 0.001 {
                wrong.push(format!("{way:?}, group {group}, on {floor}: {:.1} mm", sunk * 1000.));
            }
        }
    }
    assert!(wrong.is_empty(), "sunk:\n{}", wrong.join("\n"));
}

#[test]
fn a_body_put_to_sleep_beside_an_awake_one_flies_and_rests_like_any_other() {
    for alone in [false, true] {
        let mut scene = Scene::with_floor();
        let awake = scene.crate_at(1., 0.5, 0.);
        scene.body(awake).can_sleep = false;
        let body = scene.crate_at(if alone { -3. } else { 0. }, 0.5, 0.);
        scene.run(5);
        scene.physics.sleep(&mut scene.world, body);
        scene.run(1);
        assert_eq!(scene.physics.is_asleep(body), alone);
        // It is not at rest where it turns in the air, only after a while on the ground.
        scene.physics.hit(body, Vec3::new(-2., 5., 0.));
        for step in 0..60 {
            scene.run(1);
            assert!(!scene.physics.is_asleep(body), "alone {alone}: rests in the air in step {step}");
        }
        scene.run(180);
        assert!(scene.physics.is_asleep(body) && scene.place(body).x < -1.);
        near(scene.place(body).y, 0.5, 0.01);
    }
}
