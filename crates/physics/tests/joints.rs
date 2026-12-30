//! Joints in space.
#![cfg(feature = "space")]
mod common;
use agentengine_core::Vec3;
use agentengine_physics::{Body, Collider, Event, Joint, JointKind, Motor, Physics, types};
use agentengine_reflect::{Reader, load_with, save};
use agentengine_world::{Entity, Transform, Types, World};
use common::{Scene, at, near};
use std::sync::Arc;

const Z: Vec3 = Vec3::new(0., 0., 1.);

/// A bar of one metre along X that hangs at its left end from the world.
fn bar(kind: JointKind) -> (Scene, Entity) {
    let mut scene = Scene::new();
    let bar = scene.add("bar", at(0.5, 0., 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::new(1., 0.1, 0.1)));
    scene.world.insert(bar, Joint::to_world(kind).at(Vec3::new(-0.5, 0., 0.)));
    (scene, bar)
}
fn hinge(limits: Option<[f32; 2]>, motor: Option<Motor>) -> JointKind {
    JointKind::Hinge { axis: Z, limits, motor }
}

#[test]
fn each_kind_holds_what_it_should() {
    // Fixed: nothing moves.
    let (mut scene, bar_) = bar(JointKind::Fixed);
    scene.run(120);
    assert!(scene.place(bar_).distance_to(Vec3::new(0.5, 0., 0.)) < 0.02, "{:?}", scene.place(bar_));

    // A hinge: it swings about the anchor.
    let (mut scene, bar_) = bar(hinge(None, None));
    let mut lowest = 0f32;
    for _ in 0..60 {
        scene.run(1);
        near(scene.place(bar_).length() as f32, 0.5, 0.01);
        lowest = lowest.min(scene.place(bar_).y);
        assert!(scene.place(bar_).z.abs() < 1e-3);
    }
    assert!(lowest < -0.48);

    // Its limits, counted from the start. Downward is a negative turn about Z.
    let (mut scene, bar_) = bar(hinge(Some([-30., 10.]), None));
    scene.run(200);
    near(scene.physics.joint_position(bar_).unwrap(), -30., 1.);

    // A slider: only along its axis.
    let (mut scene, bar_) = bar(JointKind::Slider { axis: Vec3::UP, limits: Some([-2., 0.]), motor: None });
    scene.run(30);
    near(scene.place(bar_).y, -1.25, 0.06);
    near(scene.physics.joint_position(bar_).unwrap(), scene.place(bar_).y, 1e-4);
    scene.run(60);
    near(scene.place(bar_).y, -2., 0.03);
    near(scene.place(bar_).x, 0.5, 0.01);

    // A ball: every turn, but the anchor stays.
    let (mut scene, bar_) = bar(JointKind::Ball);
    scene.body(bar_).velocity = Vec3::new(0., 0., 2.);
    scene.run(40);
    near(scene.place(bar_).length() as f32, 0.5, 0.01);
    assert!(scene.place(bar_).z.abs() > 0.1);
}

#[test]
fn motors_go_where_they_should() {
    let strong = |motor| Some(Motor { strength: 1e4, ..motor });
    let (mut scene, wheel) = bar(hinge(None, strong(Motor::speed(90.))));
    scene.run(60);
    near(scene.physics.joint_position(wheel).unwrap(), 90., 3.);
    // Another speed keeps the joint as it is.
    let mut joint = scene.world.get::<Joint>(wheel).unwrap().clone();
    joint.kind = hinge(None, strong(Motor::speed(-90.)));
    scene.world.insert(wheel, joint.clone());
    scene.run(60);
    near(scene.physics.joint_position(wheel).unwrap(), 0., 4.);
    // A door that opens in two seconds and stays open against its weight.
    joint.kind = hinge(Some([0., 100.]), strong(Motor { speed: 45., ..Motor::to(90.) }));
    let (mut scene, wheel) = bar(joint.kind);
    scene.run(60);
    near(scene.physics.joint_position(wheel).unwrap(), 45., 3.);
    scene.run(120);
    near(scene.physics.joint_position(wheel).unwrap(), 90., 1.);
    let (mut scene, piston) =
        bar(JointKind::Slider { axis: Vec3::UP, limits: None, motor: strong(Motor { speed: 1., ..Motor::to(1.5) }) });
    scene.run(60);
    near(scene.place(piston).y, 1., 0.05);
    scene.run(90);
    near(scene.place(piston).y, 1.5, 0.02);
    scene.run(60);
    assert!(scene.physics.is_asleep(piston), "a motor that has arrived rests");
}

#[test]
fn springs_and_ropes() {
    let mut scene = Scene::new();
    let hook = scene.add("hook", at(0., 0., 0.), Some(Body::fixed()), Collider::ball(0.1));
    let ball = scene.add("ball", at(0., -1., 0.), Some(Body::dynamic()), Collider::ball(0.1));
    let spring = JointKind::Spring { length: None, stiffness: 100., damping: 5. };
    scene.world.insert(ball, Joint::new(spring, hook));
    scene.run(300);
    // 9.81 newtons stretch it by 9.8 centimetres.
    near(scene.place(ball).y, -1.098, 0.003);
    near(scene.physics.joint_force(ball).unwrap(), 9.81, 0.3);
    scene.world.insert(ball, Joint::new(JointKind::Rope { length: Some(2.) }, hook));
    scene.run(300);
    near(scene.place(ball).y, -2., 0.02);
    // Winding it up.
    for step in 0..100 {
        let length = Some(2. - step as f32 / 100.);
        scene.world.insert(ball, Joint::new(JointKind::Rope { length }, hook));
        scene.run(1);
    }
    scene.run(60);
    near(scene.place(ball).y, -1., 0.03);
}

#[test]
fn a_chain_and_what_breaks_it() {
    let mut scene = Scene::new();
    let mut last = None;
    let mut links = Vec::new();
    for i in 0..8 {
        let link = scene.add("link", at(0.5 + i as f32, 0., 0.), Some(Body::dynamic()), Collider::capsule(0.1, 0.8));
        let kind = JointKind::Ball;
        let joint = last.map_or(Joint::to_world(kind.clone()), |last| Joint::new(kind, last));
        scene.world.insert(link, joint.at(Vec3::new(-0.5, 0., 0.)));
        last = Some(link);
        links.push(link);
    }
    scene.run(400);
    let end = scene.place(links[7]);
    assert!(end.y < -5. && (end.length() as f32) < 7.8, "{end:?}");
    // The first one holds all eight.
    let force = scene.physics.joint_force(links[0]).unwrap();
    assert!((60. ..140.).contains(&force), "{force}");
    scene.world.get_mut::<Joint>(links[4]).unwrap().strength = Some(5.);
    scene.run(1);
    assert_eq!(scene.physics.events(), [Event::Broke { joint: links[4] }]);
    assert!(!scene.world.has::<Joint>(links[4]) && scene.world.has::<Joint>(links[5]));
    scene.run(60);
    assert_eq!(scene.physics.events(), []);
    assert!(scene.place(links[4]).y < -8.);
    // When what it holds is gone, it is over too.
    scene.world.despawn(links[1]);
    scene.run(1);
    let broke = scene.physics.events().iter().filter(|event| matches!(event, Event::Broke { .. })).count();
    assert!(broke == 1 && !scene.world.has::<Joint>(links[2]));
    // Taking the component away lets go.
    scene.world.remove::<Joint>(links[0]);
    let before = scene.place(links[0]).y;
    scene.run(60);
    assert!(scene.place(links[0]).y < before - 3.);
}

#[test]
fn a_car_of_attached_joints() {
    let mut scene = Scene::with_floor();
    let car = scene.add("car", at(0., 1., 0.), Some(Body { mass: 100., ..Body::dynamic() }), {
        Collider::cuboid(Vec3::new(3., 0.4, 1.4))
    });
    for (x, z) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
        let place = at(x, 0.6, z);
        let wheel = scene.add("wheel", place, Some(Body { mass: 10., ..Body::dynamic() }), Collider::ball(0.4));
        let motor = Some(Motor::speed(-360.));
        scene.world.insert(wheel, Joint::new(JointKind::Hinge { axis: Z, limits: None, motor }, car));
    }
    scene.run(180);
    // One turn in a second is 2.5 metres.
    let place = scene.place(car);
    assert!(place.x > 4. && place.y > 0.75 && place.z.abs() < 0.5, "{place:?}");

    // Two joints of one body: the second on an attached entity.
    let mut scene = Scene::new();
    let swing = scene.add("swing", at(0., 0., 0.), Some(Body::dynamic()), Collider::cuboid(Vec3::new(2., 0.1, 1.)));
    for x in [-0.9, 0.9] {
        let rope = scene.world.spawn("rope");
        let to_anchor = Some(Vec3::new(x, 3., 0.));
        let joint = Joint { kind: JointKind::Rope { length: Some(3.) }, to_anchor, ..Joint::default() };
        scene.world.with(rope, at(x, 0., 0.)).with(rope, joint);
        scene.world.attach(rope, Some(swing)).unwrap();
    }
    scene.run(200);
    let place = scene.world.get::<Transform>(swing).unwrap();
    near(place.position.y, 0., 0.02);
    near((place.rotation * Vec3::RIGHT).y, 0., 0.01);
}

#[test]
fn joints_that_cannot_be() {
    let mut scene = Scene::with_floor();
    let floor = scene.world.find("floor").unwrap();
    let crate_ = scene.crate_at(0., 0.5, 0.);
    let gone = scene.world.spawn("gone");
    scene.world.despawn(gone);
    let cases = [
        (floor, Joint::to_world(JointKind::Ball), "nothing to hold"),
        (crate_, Joint::new(JointKind::Ball, gone), "does not exist"),
        (crate_, Joint::new(JointKind::Ball, crate_), "to itself"),
        (crate_, Joint::to_world(JointKind::Hinge { axis: Vec3::ZERO, limits: None, motor: None }), "no direction"),
        (crate_, Joint::to_world(hinge(Some([5., -5.]), None)), "leave no room"),
    ];
    for (entity, joint, text) in cases {
        scene.world.insert(entity, joint);
        scene.problem(text);
        scene.problem(text);
        scene.world.remove::<Joint>(entity);
        scene.run(1);
    }
}

#[test]
fn a_motor_without_a_number_does_not_end_the_game() {
    let mut scene = Scene::with_floor();
    let crates = [0., 1.05, 2.1].map(|x| scene.crate_at(x, 0.5, 0.));
    scene.run(20);
    let motor = Some(Motor::speed(f32::NAN));
    scene.world.insert(crates[2], Joint::to_world(JointKind::Hinge { axis: Vec3::UP, limits: None, motor }));
    (0..40).for_each(|_| scene.problem("the speed of its motor is not a number"));
    for (crate_, x) in crates.into_iter().zip([0., 1.05, 2.1]) {
        assert!(scene.place(crate_).distance_to(Vec3::new(x, 0.5, 0.)) < 0.02, "{:?}", scene.place(crate_));
    }
}

type Kind = fn(Motor) -> JointKind;
const KINDS: [Kind; 4] = [
    |motor| hinge(None, Some(motor)),
    |motor| hinge(Some([-30., 30.]), Some(motor)),
    |motor| JointKind::Slider { axis: Vec3::UP, limits: None, motor: Some(motor) },
    |motor| JointKind::Slider { axis: Vec3::UP, limits: Some([-30., 30.]), motor: Some(motor) },
];
const END: f32 = f32::INFINITY;

/// Refused at the start and while the joint holds, and well again when the number is.
fn refused(kind: Kind, motor: Motor, cause: &str) {
    for before in [0, 10] {
        let (mut scene, bar_) = bar(kind(Motor::to(1.)));
        scene.run(before);
        scene.world.get_mut::<Joint>(bar_).unwrap().kind = kind(motor);
        (0..30).for_each(|_| scene.problem(cause));
        let problems = scene.physics.problems();
        assert!(problems.len() == 1 && !problems[0].fix.is_empty(), "{problems:?}");
        assert_eq!(scene.physics.joint_position(bar_), None, "{motor:?}");
        scene.world.get_mut::<Joint>(bar_).unwrap().kind = kind(Motor::to(1.));
        scene.run(120);
        near(scene.physics.joint_position(bar_).unwrap(), 1., 0.1);
    }
}

#[test]
fn each_number_of_a_motor_is_checked_at_the_start_and_while_it_holds() {
    let nan = f32::NAN;
    for kind in KINDS {
        refused(kind, Motor::speed(nan), "the speed of its motor is not a number");
        refused(kind, Motor { speed: nan, ..Motor::to(1.) }, "the speed of its motor is not a number");
        refused(kind, Motor::to(nan), "the target of its motor is not a number");
        refused(kind, Motor { strength: nan, ..Motor::to(1.) }, "the strength of its motor is not a number");
    }
}

#[test]
fn a_motor_without_end_needs_something_that_holds_it_back() {
    let [turning, turning_between, sliding, sliding_between] = KINDS;
    let strong = |motor| Motor { strength: END, ..motor };
    for way in [END, -END] {
        refused(turning, Motor::to(way), "a target without end");
        for kind in [turning, turning_between, sliding] {
            refused(kind, strong(Motor::speed(way)), "both without end");
        }
        for kind in [turning_between, sliding] {
            refused(kind, strong(Motor::to(way)), "both without end");
        }
        // The rest goes on as it can: with all its strength, until the limit or for ever.
        let run = |kind: Kind, motor| {
            let (mut scene, bar_) = bar(kind(motor));
            scene.run(120);
            let at = scene.physics.joint_position(bar_).unwrap();
            assert!(scene.place(bar_).is_finite() && scene.physics.joint_force(bar_).unwrap().is_finite());
            at * way.signum()
        };
        for motor in [Motor::speed(way), Motor::to(way), strong(Motor::speed(way)), strong(Motor::to(way))] {
            near(run(sliding_between, motor), 30., 0.1);
        }
        assert!(run(sliding, Motor::speed(way)) > 100. && run(sliding, Motor::to(way)) > 100.);
        assert!(run(sliding, strong(Motor { speed: 2., ..Motor::to(way) })) > 3.);
        run(turning, Motor::speed(way));
        run(turning_between, Motor::speed(way));
        run(turning_between, Motor::to(way));
        near(run(turning, strong(Motor::to(90.))) * way.signum(), 90., 1.);
        near(run(turning, Motor { speed: way, ..Motor::to(90.) }) * way.signum(), 90., 1.);
    }
}

#[test]
fn a_file_with_a_wrong_motor_is_told_of() {
    let wrong = [("speed of its motor", Motor::speed(f32::NAN)), ("target of its motor", Motor::to(f32::NAN))];
    for (text, motor) in wrong {
        let (mut scene, _) = bar(hinge(None, Some(motor)));
        let mut all = Types::new();
        types(all.add::<Transform>());
        let file = save(&scene.world);
        let (world, notes) = load_with::<World>(&file, Reader::tolerant().give(Arc::new(all))).unwrap();
        assert_eq!(notes, [""; 0]);
        (scene.world, scene.physics) = (world, Physics::new());
        (0..5).for_each(|_| scene.problem(text));
    }
}
