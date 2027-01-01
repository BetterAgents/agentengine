//! A collider in contact gets another shape. It has to go on as if it had always had that one.
use crate::common::{Scene, at, near};
use agentengine_core::{Quat, Vec2, Vec3};
use agentengine_physics::{
    Axis, Body, Character, Collider, Event, Filter, Joint, JointKind, ModelShapes, Physics, Piece, Shape, Tile,
};
use agentengine_reflect::{load, save, state_hash};
use agentengine_world::{Entity, Transform};

const FROM: [&str; 6] = ["mesh", "heights", "compound", "tiles", "box", "hull"];
const TO: [&str; 8] = ["mesh", "fewer", "heights", "compound", "tiles", "box", "hull", "ball"];

/// A grid of five by five places: level at 0, or so low that a crate falls and only the far edge stays up. The boxes
/// around both still meet what lies on the first one, so its contacts are changed and not thrown away.
fn height(flat: bool, column: usize) -> f32 {
    if flat { 0. } else { [1., -3., -3., -3., -3.][column] }
}
fn mesh(flat: bool, wide: usize) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let step = 4 / wide;
    let places = (0..=wide).flat_map(|z| (0..=wide).map(move |x| (x * step, z * step)));
    let points = places.map(|(x, z)| Vec3::new(x as f32 - 2., height(flat, x), z as f32 - 2.)).collect();
    let corner = |x: usize, z: usize| (z * (wide + 1) + x) as u32;
    let squares = (0..wide).flat_map(|z| (0..wide).map(move |x| (x, z)));
    let halves = squares.flat_map(|(x, z)| {
        let [a, b, c, d] = [corner(x, z), corner(x + 1, z), corner(x + 1, z + 1), corner(x, z + 1)];
        [[a, c, b], [a, d, c]]
    });
    (points, halves.collect())
}

fn shape(scene: &mut Scene, kind: &str, flat: bool) -> Shape {
    let slab = |x: f32, top: f32| Piece {
        shape: Shape::Box { size: Vec3::new(1., 1., 4.) },
        offset: Vec3::new(x, top - 0.5, 0.),
        rotation: Quat::IDENTITY,
    };
    match kind {
        "mesh" | "fewer" => {
            let (points, triangles) = mesh(flat, if kind == "fewer" { 1 } else { 4 });
            Shape::Mesh { points, triangles }
        }
        "heights" => {
            let heights = (0..25).map(|i| height(flat, i % 5)).collect();
            Shape::Heights { size: Vec2::new(4., 4.), columns: 5, heights }
        }
        "compound" => Shape::Compound { parts: (0..4).map(|x| slab(x as f32 - 1.5, height(flat, x))).collect() },
        "tiles" => {
            let (points, triangles) = mesh(flat, 4);
            let model = format!("tile {flat}");
            scene.physics.add_model(&model, points, triangles);
            scene.physics.add_tiles("tiles", [Tile { id: [0; 3], at: Vec3::ZERO, model }]);
            Shape::Model { name: "tiles".into(), hull: false }
        }
        "ball" => Shape::Ball { radius: 0.5 },
        // Level at 0 they are one box around the origin, and so they stand a little higher.
        "box" => Shape::Box { size: Vec3::new(4., if flat { 0.2 } else { 0.1 }, 4.) },
        "hull" if flat => Shape::Hull { points: mesh(true, 1).0.iter().flat_map(|p| [*p, *p - Vec3::UP]).collect() },
        "hull" => Shape::Hull { points: [mesh(false, 1).0, mesh(false, 4).0].concat() },
        _ => unreachable!("{kind}"),
    }
}

/// What lies on it, and what it lies on: once the ground changes, and once the thing itself.
fn scene(ground: &str, flat: bool) -> Scene {
    let mut scene = Scene::new();
    let shape = shape(&mut scene, ground, flat);
    scene.add("ground", at(0., 0., 0.), None, Collider { shape, ..Collider::default() });
    scene.add(
        "crate",
        at(0.6, if ground == "box" { 0.6 } else { 0.5 }, 0.),
        Some(Body::dynamic()),
        Collider::cuboid(Vec3::ONE),
    );
    scene
}

#[test]
fn whatever_lies_on_a_changed_shape_feels_only_the_new_one() {
    let mut wrong = Vec::new();
    for (from, to) in FROM.iter().flat_map(|from| TO.map(|to| (*from, to))) {
        let mut one = scene(from, true);
        one.run(120);
        let crate_ = one.world.find("crate").unwrap();
        assert!(one.physics.is_asleep(crate_), "{from}");
        let ground = one.world.find("ground").unwrap();
        let new = shape(&mut one, to, false);
        one.world.get_mut::<Collider>(ground).unwrap().shape = new;

        let mut fresh = scene(to, false);
        let other = fresh.world.find("crate").unwrap();
        *fresh.world.get_mut(other).unwrap() = one.place_of(crate_);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (0..30)
                .map(|_| {
                    one.run(1);
                    fresh.run(1);
                    one.place(crate_).distance_to(fresh.place(other))
                })
                .fold(0., f64::max)
        }));
        match run {
            Ok(far) if far < 0.01 => {}
            Ok(far) => wrong.push(format!("{from} to {to}: {far:.3} m away")),
            Err(_) => wrong.push(format!("{from} to {to}: the step fails")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A thing one metre high, or half a metre.
fn thing(kind: &str, high: f32) -> Shape {
    let (radius, height) = (high / 2., high);
    let piece = |x| Piece {
        shape: Shape::Box { size: Vec3::new(high / 2., high, high) },
        offset: Vec3::new(x * high, 0., 0.),
        rotation: Quat::IDENTITY,
    };
    match kind {
        "box" => Shape::Box { size: Vec3::splat(high) },
        "hull" => Shape::Hull {
            points: (0..8)
                .map(|i| {
                    (Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) - Vec3::splat(0.5))
                        * f64::from(high)
                })
                .collect(),
        },
        "compound" => Shape::Compound { parts: vec![piece(-0.25), piece(0.25)] },
        "ball" => Shape::Ball { radius },
        "capsule" => Shape::Capsule { radius: radius / 2., height },
        "cylinder" => Shape::Cylinder { radius, height },
        "cone" => Shape::Cone { radius, height },
        _ => unreachable!("{kind}"),
    }
}

#[test]
fn a_thing_that_becomes_smaller_falls_on_the_floor() {
    const KINDS: [&str; 7] = ["box", "hull", "compound", "ball", "capsule", "cylinder", "cone"];
    let mut wrong = Vec::new();
    for (from, to) in KINDS.iter().flat_map(|from| KINDS.map(|to| (*from, to))) {
        for (before, after, can_sleep) in [(1., 0.5, true), (0.5, 1., true), (1., 0.5, false), (0.5, 1., false)] {
            let mut scene = Scene::with_floor();
            let collider = |shape| Collider { shape, ..Collider::default() };
            let body = Body { lock: [Axis::TurnX, Axis::TurnZ].into(), can_sleep, ..Body::dynamic() };
            let it = scene.add("thing", at(0., before / 2., 0.), Some(body), collider(thing(from, before)));
            scene.run(120);
            scene.world.get_mut::<Collider>(it).unwrap().shape = thing(to, after);
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scene.run(120)));
            let y = scene.place(it).y;
            if run.is_err() || (y - after / 2.).abs() > 0.02 {
                wrong.push(format!(
                    "{from} to {to}, {before} to {after}: {y:.3}{}",
                    if run.is_err() { ", the step fails" } else { "" }
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn resize(scene: &mut Scene, entity: Entity, shape: Shape) {
    scene.world.get_mut::<Collider>(entity).unwrap().shape = shape;
}

#[test]
fn nothing_lands_or_leaves_when_a_shape_changes_in_a_touch() {
    let mut scene = Scene::with_floor();
    let it = scene.crate_at(0., 0.5, 0.);
    let zone = scene.add("zone", at(0., 1., 0.), None, Collider::ball(1.).sensor());
    scene.run(60);
    for (kind, size) in [("box", 1.1), ("compound", 1.2), ("hull", 1.3), ("box", 1.4)] {
        resize(&mut scene, it, thing(kind, size));
        for _ in 0..20 {
            scene.run(1);
            assert_eq!(scene.physics.events(), [], "{size}");
        }
        resize(&mut scene, zone, Shape::Ball { radius: size });
        scene.run(1);
        assert_eq!(scene.physics.events(), [], "{size}");
        assert_eq!(scene.physics.touching(it).len(), 2);
    }
    // Another touch that begins in the same step is told.
    let coin = scene.add("coin", at(0.4, 0.5, 0.), None, Collider::ball(0.1).sensor());
    resize(&mut scene, it, thing("box", 1.5));
    scene.run(1);
    assert!(scene.physics.events().iter().all(|event| matches!(event, Event::Enter(touch) if touch.b == coin)));
    assert_eq!(scene.physics.entered(coin).filter(|touch| touch.b == it).count(), 1);
    scene.world.despawn(coin);
    scene.run(1);
    // It is above the floor at first, so it leaves and lands.
    resize(&mut scene, it, thing("box", 0.5));
    scene.run(1);
    assert!(matches!(scene.physics.events(), [Event::Leave(touch)] if !touch.sensor), "{:?}", scene.physics.events());
    let landed = (0..60).any(|_| {
        scene.run(1);
        scene.physics.entered(it).any(|touch| !touch.sensor)
    });
    assert!(landed);
    // Who changes and goes away in one step has left.
    resize(&mut scene, it, thing("box", 0.7));
    scene.world.get_mut::<Transform>(it).unwrap().position = Vec3::new(9., 5., 0.);
    scene.run(1);
    assert_eq!(scene.physics.left(it).count(), 2);
    assert_eq!(scene.physics.entered(it).count(), 0);
}

#[test]
fn who_stands_on_a_shape_that_changes_stays_with_it() {
    let mut scene = Scene::new();
    let body = Body { velocity: Vec3::new(1., 0., 0.), ..Body::kinematic() };
    let lift = scene.add("lift", at(0., 0., 0.), Some(body), Collider::cuboid(Vec3::new(4., 1., 4.)));
    let player = scene.world.spawn("player");
    scene.world.with(player, at(0., 1.5, 0.)).with(player, Character::default());
    scene.run(60);
    assert_eq!(scene.world.get::<Character>(player).unwrap().ground, Some(lift));
    for i in 0..60 {
        resize(&mut scene, lift, Shape::Box { size: Vec3::new(4. + (i % 2) as f32, 1., 4.) });
        let before = (scene.place(player), scene.place(lift));
        scene.run(1);
        let character = scene.world.get::<Character>(player).unwrap();
        assert!(character.on_ground && character.ground == Some(lift), "{i}");
        near(scene.place(player).x - before.0.x, scene.place(lift).x - before.1.x, 1e-3);
    }
}

/// Whoever stands on ground that gets other colliders, or goes over to another body, can still jump from it.
#[test]
fn a_character_keeps_its_footing_whatever_the_ground_becomes() {
    let mut wrong = Vec::new();
    for (from, to) in FROM.iter().flat_map(|from| FROM.map(|to| (*from, to))) {
        for moves_over in [false, true] {
            let mut scene = Scene::new();
            let shape = |scene: &mut Scene, kind| Collider { shape: shape(scene, kind, true), ..Collider::default() };
            let (first, second) = (shape(&mut scene, from), shape(&mut scene, to));
            let lift = scene.add("lift", at(0., 0., 0.), Some(Body::kinematic()), first);
            let other = scene.world.spawn("other");
            scene.world.with(other, Transform::default()).with(other, Body::kinematic());
            let player = scene.world.spawn("player");
            scene.world.with(player, at(0.1, 1., 0.1)).with(player, Character::default());
            scene.run(60);
            assert_eq!(scene.world.get::<Character>(player).unwrap().ground, Some(lift), "{from}");
            scene.world.insert(lift, second);
            if moves_over {
                scene.world.remove::<Body>(lift);
                scene.world.attach(lift, Some(other)).unwrap();
            }
            scene.world.get_mut::<Character>(player).unwrap().jump = 5.;
            scene.run(1);
            if scene.world.get::<Character>(player).unwrap().velocity.y < 1. {
                wrong.push(format!("{from} to {to}, to another body: {moves_over}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Its contacts are new, but not what the last steps have learned about them.
#[test]
fn what_changes_in_each_step_rests_like_all_others() {
    for (degrees, high) in [(28_f64, 1), (0., 8)] {
        let moved = [false, true].map(|changes| {
            let mut scene = Scene::new();
            let rotation = Quat::from_axis_angle(Vec3::new(0., 0., 1.), degrees.to_radians());
            let on_slope = |y| Transform { rotation, ..Transform::at(rotation * Vec3::new(0., y, 0.)) };
            scene.add("slope", on_slope(0.), None, Collider::cuboid(Vec3::new(40., 1., 40.)));
            let mut add =
                |i| scene.add("box", on_slope(1. + i as f32), Some(Body::dynamic()), Collider::cuboid(Vec3::ONE));
            let all: Vec<_> = (0..high).map(&mut add).collect();
            let top = all[high - 1];
            let start = scene.place(top);
            for step in 0..300 {
                if changes {
                    let size = Vec3::new(1. + (step % 2) as f32 * 1e-4, 1., 1.);
                    all.iter().for_each(|it| resize(&mut scene, *it, Shape::Box { size }));
                }
                scene.run(1);
            }
            scene.place(top).distance_to(start)
        });
        assert!(moved[1] < moved[0] + 2e-3, "{degrees} degrees, {high} high: {moved:?}");
    }
}

/// Who comes from below and does not get out falls back.
#[test]
fn a_one_way_platform_goes_on_to_let_through_who_changes_in_it() {
    let jump_from = |shape: Shape, size: &dyn Fn(usize) -> Option<(bool, Vec3)>| {
        let mut scene = Scene::with_floor();
        let platform = Collider::cuboid(Vec3::new(6., 0.2, 6.)).one_way();
        let platform = scene.add("platform", at(0., 2., 0.), None, platform);
        let lock = [Axis::TurnX, Axis::TurnZ].into();
        let body = Body { lock, velocity: Vec3::new(0., 6.4, 0.), ..Body::dynamic() };
        let it = scene.add("thing", at(0., 0.5, 0.), Some(body), Collider { shape, ..Collider::default() });
        for step in 0..240 {
            if let Some((below, size)) = size(step) {
                resize(&mut scene, if below { platform } else { it }, Shape::Box { size });
            }
            scene.run(1);
        }
        scene.place(it).y
    };
    let jump = |size: &dyn Fn(usize) -> Option<(bool, Vec3)>| jump_from(thing("box", 1.), size);
    near(jump(&|_| None), 0.5, 0.02);
    for when in (20..50).step_by(5) {
        near(jump(&|step| (step == when).then_some((false, Vec3::new(1., 0.99, 1.)))), 0.5, 0.02);
        near(jump(&|step| (step == when).then_some((true, Vec3::new(6.1, 0.2, 6.)))), 0.5, 0.02);
    }
    near(jump(&|step| Some((false, Vec3::new(1., 1. - (step % 2) as f32 * 0.01, 1.)))), 0.5, 0.02);
    let part = Piece { shape: thing("box", 1.), offset: Vec3::ZERO, rotation: Quat::IDENTITY };
    let one_part = Shape::Compound { parts: vec![part] };
    near(jump_from(one_part, &|step| (step == 30).then_some((false, Vec3::ONE))), 0.5, 0.02);
}

#[test]
fn a_question_before_the_step_still_knows_what_a_changed_thing_touches() {
    for (from, to) in [("box", "box"), ("compound", "box"), ("box", "compound")] {
        let mut scene = Scene::with_floor();
        let collider = Collider { shape: thing(from, 1.), ..Collider::default() };
        let it = scene.add("thing", at(0., 0.5, 0.), Some(Body::dynamic()), collider);
        let coin = scene.add("coin", at(0.4, 0.5, 0.), None, Collider::ball(0.3).sensor());
        scene.run(30);
        resize(&mut scene, it, thing(to, 1.1));
        scene.physics.sync(&mut scene.world);
        let known = (scene.physics.touching(it).len(), scene.physics.touching(coin).len());
        assert_eq!(known, (2, 1), "{from} to {to}");
    }
}

/// Another shape or not, and on tiles as on any other ground. Only a ball sees heights as a sensor.
#[test]
fn who_becomes_a_sensor_ends_one_touch_and_begins_another() {
    for (ground, high) in
        FROM.iter().filter(|ground| **ground != "heights").flat_map(|ground| [(*ground, 1.), (*ground, 1.2)])
    {
        let mut scene = scene(ground, true);
        let it = scene.world.find("crate").unwrap();
        scene.run(60);
        resize(&mut scene, it, thing("box", high));
        scene.world.get_mut::<Collider>(it).unwrap().sensor = true;
        // Not only on it, but in it.
        scene.world.get_mut::<Transform>(it).unwrap().position.y -= 0.1;
        scene.run(1);
        let told = scene.physics.events();
        let right = matches!(told, [Event::Leave(old), Event::Enter(new)] if !old.sensor && new.sensor);
        assert!(right, "{ground}: {told:?}");
    }
}

#[test]
fn joints_masses_and_questions_know_the_new_shape() {
    let mut scene = Scene::new();
    let lamp = scene.add("lamp", at(0., 0., 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::ONE));
    scene.body(lamp).density = Some(10.);
    scene.world.insert(lamp, Joint::to_world(JointKind::Ball).at(Vec3::new(0., 2., 0.)));
    scene.run(30);
    near(scene.physics.mass(lamp), 10., 1e-3);
    resize(&mut scene, lamp, Shape::Box { size: Vec3::new(2., 1., 2.) });
    scene.physics.sync(&mut scene.world);
    let ray = |scene: &Scene, filter| scene.physics.ray(Vec3::new(0.8, 5., 0.), Vec3::DOWN, 9., &filter);
    assert_eq!(ray(&scene, Filter::all()).unwrap().entity, lamp);
    assert!(ray(&scene, Filter::all().without(lamp)).is_none());
    near(scene.physics.mass(lamp), 40., 1e-3);
    scene.run(120);
    near(scene.place(lamp).distance_to(Vec3::ZERO) as f32, 0., 0.01);
    assert!(ray(&scene, Filter::all()).is_some());
}

#[test]
fn a_change_goes_on_the_same_after_a_save_and_a_step_back() {
    let all = ["mesh", "box"].into_iter().flat_map(|from| TO.map(|to| (from, to)));
    for (from, to, early) in all.flat_map(|(from, to)| [(from, to, false), (from, to, true)]) {
        let mut scene = scene(from, true);
        scene.run(120);
        let ground = scene.world.find("ground").unwrap();
        let new = shape(&mut scene, to, false);
        resize(&mut scene, ground, new);
        if early {
            scene.physics.sync(&mut scene.world);
        } else {
            scene.run(1);
        }
        let mut back = Scene { world: scene.world.clone(), physics: scene.physics.clone() };
        let (physics, notes) = load::<Physics>(&save(&scene.physics)).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let mut loaded = Scene { world: scene.world.clone(), physics };
        for step in 0..60 {
            scene.run(1);
            for other in [&mut back, &mut loaded] {
                other.run(1);
                assert_eq!(other.physics.events(), scene.physics.events(), "{from} to {to}, {early}: {step}");
                assert_eq!(state_hash(&other.physics), state_hash(&scene.physics), "{from} to {to}, {early}: {step}");
            }
        }
    }
}

/// Two can have one shape in memory. If one of them gets it, nothing is new for the other.
#[test]
fn a_change_touches_nobody_who_shares_the_new_shape() {
    let run = |shared: bool| {
        let mut scene = Scene::new();
        // Rapier looks at a pair in each step only if somebody decides about it, as on a one-way platform.
        scene.add("floor", at(0., -0.5, 0.), None, Collider::cuboid(Vec3::new(40., 1., 40.)).one_way());
        if shared {
            scene.physics.use_shapes(&ModelShapes::default());
        }
        for (name, high) in [("large", 1.), ("small", 0.5)] {
            let Shape::Hull { points } = thing("hull", high) else { unreachable!() };
            scene.physics.add_model(name, points, vec![]);
        }
        let hull = |name: &str| Collider {
            friction: 0.,
            shape: Shape::Model { name: name.into(), hull: true },
            ..Collider::default()
        };
        let slow = Body { velocity: Vec3::new(0.01, 0., 0.), can_sleep: false, ..Body::dynamic() };
        scene.add("other", at(5., 0.25, 0.), Some(slow.clone()), hull("small"));
        let it = scene.add("it", at(0., 0.5, 0.), Some(slow), hull("large"));
        scene.run(33);
        scene.world.insert(it, hull("small"));
        (0..5).map(|_| (scene.run(1), state_hash(&scene.physics)).1).collect::<Vec<_>>()
    };
    assert_eq!(run(true), run(false));
}

/// Here it does get another collider.
#[test]
fn nothing_lands_when_the_ground_turns_from_tiles_or_goes_to_another_body() {
    for (from, to) in [("tiles", "box"), ("tiles", "mesh"), ("mesh", "tiles"), ("mesh", "mesh"), ("box", "box")] {
        let mut scene = scene(from, true);
        scene.run(30);
        let ground = scene.world.find("ground").unwrap();
        let new = shape(&mut scene, to, true);
        resize(&mut scene, ground, new);
        let other = scene.world.spawn("other");
        scene.world.with(other, Transform::default()).with(other, Body::fixed());
        scene.world.attach(ground, Some(other)).unwrap();
        for step in 0..3 {
            scene.run(1);
            assert_eq!(scene.physics.events(), [], "{from} to {to}: {step}");
        }
    }
}

/// Nothing else has parts there, so only this pair can tell Rapier that some of its contacts are gone.
#[test]
fn a_ball_in_a_trough_lies_on_the_box_that_it_becomes() {
    let trough = |x: f32| Piece {
        shape: Shape::Box { size: Vec3::new(2., 0.2, 2.) },
        offset: Vec3::new(x, 0.6, 0.),
        rotation: Quat::from_axis_angle(Vec3::new(0., 0., 1.), f64::from(x.signum() * 45.).to_radians()),
    };
    let mut scene = Scene::new();
    let shape = Shape::Compound { parts: vec![trough(-0.7), trough(0.7)] };
    let ground = scene.add("ground", at(0., 0., 0.), None, Collider { shape, ..Collider::default() });
    let awake = Body { can_sleep: false, ..Body::dynamic() };
    let ball = scene.add("ball", at(0., 1., 0.), Some(awake), Collider::ball(0.5));
    scene.run(200);
    let low = scene.place(ball).y - 0.5;
    let touch = scene.physics.touching(ball);
    resize(&mut scene, ground, Shape::Box { size: Vec3::new(3., 2. * low + 0.02, 3.) });
    scene.run(60);
    assert_eq!(touch.len(), 1);
    near(scene.place(ball).y, 0.5 + low + 0.01, 0.01);
}
