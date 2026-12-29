use crate::{Body, Collider, Joint, JointKind, Physics, types};
use agentengine_core::{Quat, Vec3, math::real};
use agentengine_reflect::{Reader, Reflect, load_with, save, state_hash};
use agentengine_world::{Entity, Transform, Types, World};
use std::sync::Arc;

#[derive(Reflect)]
struct Scene {
    world: World,
    physics: Physics,
}

impl Scene {
    fn new() -> Self {
        Self { world: World::new(), physics: Physics::new() }
    }
    fn step(&mut self) {
        self.physics.step(&mut self.world);
        assert!(self.physics.problems().is_empty(), "{:?}", self.physics.problems());
    }
    fn reload(&self) -> Self {
        let mut all = Types::new();
        types(all.add::<Transform>());
        let (copy, notes) = load_with::<Self>(&save(self), Reader::tolerant().give(Arc::new(all))).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(state_hash(&copy), state_hash(self));
        assert_eq!(save(&copy), save(self));
        copy
    }
}

fn limb() -> JointKind {
    JointKind::Limb {
        middle: Quat::IDENTITY,
        axis: Vec3::UP,
        swing: 75.,
        twist: [-10., 10.],
        aim: Quat::IDENTITY,
        tone: [20., 6.],
    }
}

fn tuned() -> Body {
    Body { iterations: 4, inertia: 0.04, damping: 0.05, spin_damping: 1., ..Body::dynamic() }
}

#[test]
fn twist_returns_at_small_and_large_swings() {
    let turn = |axis, degrees: f64| Quat::from_axis_angle(axis, degrees.to_radians());
    for swing in [0., 60., 110.] {
        for twist in [-100., 100.] {
            let mut scene = Scene::new();
            let arm = scene.world.spawn("arm");
            let middle = turn(Vec3::RIGHT, 24.);
            let rotation = middle * turn(Vec3::FORWARD, swing) * turn(Vec3::UP, twist);
            let kind = JointKind::Limb {
                middle,
                axis: Vec3::UP,
                swing: 120.,
                twist: [-10., 10.],
                aim: middle,
                tone: [0., 2.4],
            };
            scene
                .world
                .with(arm, Transform { rotation, ..Transform::default() })
                .with(arm, tuned())
                .with(arm, Collider::ball(0.1))
                .with(arm, Joint::to_world(kind));
            for _ in 0..30 {
                scene.step();
            }
            // Measure independently by undoing the shortest arc of the swing.
            let rel = middle.inverse() * scene.world.get::<Transform>(arm).unwrap().rotation;
            let arc = Quat::from_vectors(Vec3::UP, rel * Vec3::UP);
            let left = arc.inverse() * rel;
            let degrees = 2. * real::atan2f(left.y.abs(), left.w.abs()).to_degrees();
            assert!(degrees <= 10.2, "swing {swing}, twist {twist} ended at {degrees}");
        }
    }
}

fn chain(count: usize, hanging: bool) -> (Scene, Vec<Entity>) {
    let mut scene = Scene::new();
    let world = &mut scene.world;
    let group = world.spawn("chain");
    let mut parts = Vec::new();
    let mut apart = Vec::new();
    for i in 0..count {
        let body = Body { group: Some(group), damping: 1., ..tuned() };
        let part = world.spawn("link");
        let at = Vec3::UP * (4. - i as f64 * 0.3);
        world.with(part, Transform::at(at)).with(part, body).with(part, Collider::capsule(0.06, 0.32));
        let to = parts.last().copied();
        if hanging || to.is_some() {
            let joint =
                Joint { to, kind: limb(), to_anchor: to.map(|_| Vec3::DOWN * 0.15), collide: true, ..Joint::default() };
            world.insert(part, joint.at(Vec3::UP * 0.15));
        }
        if let Some(parent) = to {
            apart.push((part, parent));
        }
        parts.push(part);
    }
    scene.physics.apart(group, &apart);
    (scene, parts)
}

#[test]
fn ten_links_hang_still() {
    let (mut scene, parts) = chain(10, true);
    scene.physics.hit(parts[9], Vec3::RIGHT * 0.3);
    let mut worst = 0f64;
    for _ in 0..180 {
        scene.step();
        let place = |part| scene.world.get::<Transform>(part).unwrap().matrix();
        for pair in parts.windows(2) {
            let a = place(pair[0]) * (Vec3::DOWN * 0.15);
            let b = place(pair[1]) * (Vec3::UP * 0.15);
            worst = worst.max(a.distance_to(b));
        }
    }
    assert!(worst < 0.005, "{worst} m");
    assert!(parts.iter().all(|&part| scene.physics.is_asleep(part)));
    assert!(scene.physics.contacts().is_empty());
    let weight = scene.physics.joint_force(parts[0]).unwrap();
    assert!((weight - 98.1).abs() < 0.5, "{weight} N");
}

#[test]
fn a_fall_saved_at_twenty_keeps_every_bit() {
    let (mut scene, parts) = chain(5, false);
    let floor = scene.world.spawn("floor");
    scene.world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(20., 1., 20.)));
    scene.physics.hit_at(parts[1], Vec3::new(3., -1., 4.), Vec3::UP * 3.8);
    for _ in 0..20 {
        scene.step();
    }
    let mut other = scene.reload();
    for tick in 21..=180 {
        for game in [&mut scene, &mut other] {
            if tick <= 60 {
                let joint = game.world.get_mut::<Joint>(parts[2]).unwrap();
                let JointKind::Limb { tone, .. } = &mut joint.kind else { unreachable!() };
                *tone = [20. * (60 - tick) as f32 / 60., 2.4];
            }
            game.step();
        }
        assert_eq!(state_hash(&scene), state_hash(&other), "tick {tick}");
    }
    assert_eq!(save(&scene), save(&other));
}

#[test]
fn a_joint_keeps_its_motors_until_it_lets_go() {
    let (mut scene, parts) = chain(2, false);
    scene.step();
    assert_eq!(scene.physics.state.joints.len(), 3);
    for i in 0..8 {
        let joint = scene.world.get_mut::<Joint>(parts[1]).unwrap();
        joint.anchor.x = 0.01 * i as f32;
        scene.step();
        assert_eq!(scene.physics.state.joints.len(), 3);
    }
    scene.world.insert(parts[1], Joint::new(JointKind::Ball, parts[0]));
    scene.step();
    assert_eq!(scene.physics.state.joints.len(), 1);
    scene.world.insert(parts[1], Joint::new(limb(), parts[0]));
    scene.step();
    scene.world.despawn(parts[1]);
    scene.physics.sync(&mut scene.world);
    let mut loaded = scene.reload();
    scene.step();
    loaded.step();
    assert!(loaded.physics.state.joints.is_empty());
    assert_eq!(state_hash(&loaded), state_hash(&scene));
}

#[test]
fn the_first_blow_uses_the_given_mass_and_inertia() {
    let mut scene = Scene::new();
    let part = scene.world.spawn("ball");
    let body = Body { mass: 2., damping: 0., spin_damping: 0., ..tuned() };
    scene.world.with(part, body).with(part, Collider::ball(0.1));
    scene.physics.hit_at(part, Vec3::RIGHT * 2., Vec3::UP * 0.1);
    scene.step();
    let body = scene.world.get::<Body>(part).unwrap();
    let rigid = scene.physics.rigid(part).unwrap();
    assert_eq!(rigid.additional_solver_iterations(), 4);
    assert!((body.velocity.x - 1.).abs() < 1e-5);
    // I of the ball is 0.4 * 2 * 0.1², plus the extra 0.04.
    assert!((body.spin.z.to_radians() + 0.2 / 0.048).abs() < 1e-4, "{body:?}");
    scene.physics.sleep(&mut scene.world, part);
    assert!(scene.physics.is_asleep(part));
    assert_eq!(scene.world.get::<Body>(part).unwrap().velocity, Vec3::ZERO);
    let mut other = scene.reload();
    other.step();
    assert!(other.physics.is_asleep(part));
    other.physics.hit(part, Vec3::RIGHT * 2.);
    other.step();
    assert!(!other.physics.is_asleep(part));
}

#[test]
fn a_bad_limb_explains_the_fix_and_leaves_no_motors() {
    let (mut scene, parts) = chain(2, false);
    for i in 0..5 {
        scene.step();
        let mut bad = limb();
        let JointKind::Limb { middle, axis, swing, twist, tone, .. } = &mut bad else { unreachable!() };
        match i {
            0 => *middle = Quat::new(0., 0., 0., 0.),
            1 => *axis = Vec3::ZERO,
            2 => *swing = -2.,
            3 => *twist = [2., -2.],
            _ => *tone = [-1., 3.],
        }
        let part = parts[1];
        scene.world.insert(part, Joint::new(bad, parts[0]));
        scene.physics.step(&mut scene.world);
        assert!(scene.physics.problems().iter().any(|p| !p.cause.is_empty() && !p.fix.is_empty()));
        assert!(scene.physics.state.joints.is_empty());
        scene.world.insert(part, Joint::new(limb(), parts[0]));
    }
}

#[test]
fn only_listed_bodies_in_one_group_pass_even_with_a_child_collider() {
    let mut scene = Scene::new();
    scene.physics.gravity = Vec3::ZERO;
    let world = &mut scene.world;
    let group = world.spawn("group"); // 0v0 is a group too.
    let a = world.spawn("a");
    let shape = world.spawn("shape");
    let b = world.spawn("b");
    let c = world.spawn("c");
    world.with(a, Body { group: Some(group), ..Body::fixed() }).with(shape, Collider::ball(0.5));
    world.attach(shape, Some(a)).unwrap();
    world.with(b, Body { group: Some(group), ..Body::dynamic() }).with(b, Collider::ball(0.5));
    world.with(c, Body::kinematic()).with(c, Collider::ball(0.5).sensor());
    scene.physics.apart(group, &[(b, a), (c, b), (b, a)]);
    scene.step();
    // Collision pairs alone still have exactly their original representation.
    let pair = |a: Entity, b: Entity| (a.to_bits().min(b.to_bits()), a.to_bits().max(b.to_bits()));
    let pairs = std::collections::BTreeSet::from([pair(b, a), pair(c, b)]);
    let original = Some(std::collections::BTreeMap::from([(group.to_bits(), pairs)]));
    assert_eq!(crate::codec::encode(&scene.physics.state.groups), crate::codec::encode(&original));
    let touches = |scene: &Scene| scene.physics.touching(b).iter().map(|touch| touch.b).collect::<Vec<_>>();
    assert_eq!(touches(&scene), [c]);
    let mut scene = scene.reload();
    scene.world.get_mut::<Body>(c).unwrap().group = Some(group);
    scene.step();
    assert_eq!(touches(&scene), []);
    assert!(scene.physics.left(c).any(|event| event.b == b));
    scene.physics.apart(group, &[(a, b)]);
    scene.step();
    assert_eq!(touches(&scene), [c]);
    scene.world.get_mut::<Body>(a).unwrap().group = Some(c);
    scene.step();
    assert_eq!(touches(&scene), [shape, c]);
    scene.world.get_mut::<Body>(a).unwrap().group = Some(group);
    scene.step();
    assert_eq!(touches(&scene), [c]);
    scene.physics.apart(group, &[]);
    scene.step();
    assert_eq!(touches(&scene), [shape, c]);
}

#[test]
fn a_reused_slot_is_another_body() {
    let (mut scene, parts) = chain(2, false);
    scene.step();
    let group = scene.world.get::<Body>(parts[0]).unwrap().group;
    scene.world.despawn(parts[1]);
    let next = scene.world.spawn("ball");
    assert_eq!(next.index(), parts[1].index());
    let at = *scene.world.get::<Transform>(parts[0]).unwrap();
    scene.world.with(next, at).with(next, Body { group, ..tuned() }).with(next, Collider::ball(0.1));
    scene.step();
    assert!(scene.physics.touching(next).iter().any(|touch| touch.b == parts[0]));
    assert!(crate::codec::encode(&scene.physics.state.groups).is_empty());
}

#[test]
fn tone_tracks_a_new_aim_and_swing_stays_inside_the_cone() {
    let mut scene = Scene::new();
    let arm = scene.world.spawn("arm");
    let raised = |degrees: f64| Quat::from_axis_angle(Vec3::RIGHT, degrees.to_radians());
    scene.world.with(arm, tuned()).with(arm, Collider::ball(0.1)).with(arm, Joint::to_world(limb()));
    for (aim, expected) in [(40., 40.), (110., 75.), (-45., -45.)] {
        let joint = scene.world.get_mut::<Joint>(arm).unwrap();
        let JointKind::Limb { aim: target, tone, .. } = &mut joint.kind else { unreachable!() };
        *target = raised(aim);
        *tone = [900., 60.];
        for _ in 0..60 {
            scene.step();
        }
        let rotation = scene.world.get::<Transform>(arm).unwrap().rotation;
        let error = rotation.angle_to(raised(expected)).to_degrees();
        assert!(error < 2., "target {aim}, error {error}");
        assert_eq!(scene.physics.state.joints.len(), 3);
    }
}

#[test]
fn a_distant_link_can_raise_the_substep_count_without_changing_the_weight() {
    let (mut scene, parts) = chain(4, true);
    for part in &parts[..3] {
        scene.world.get_mut::<Body>(*part).unwrap().iterations = 0;
    }
    for _ in 0..90 {
        scene.step();
    }
    let top = parts[0];
    let force = scene.physics.joint_force(top).unwrap();
    assert!((force - 4. * 9.81).abs() < 0.5, "{force} N");
    let mut other = scene.reload();
    assert_eq!(other.physics.joint_force(top), Some(force));
    other.world.get_mut::<Body>(parts[3]).unwrap().iterations = 0;
    for _ in 0..90 {
        other.step();
    }
    let force = other.physics.joint_force(top).unwrap();
    assert!((force - 4. * 9.81).abs() < 0.5, "{force} N");
}

#[test]
fn ordinary_bodies_keep_the_original_bytes_and_hashes() {
    // The world and the packed solver each save their own copy of a body.
    let mut scene = Scene::new();
    let world = &mut scene.world;
    let floor = world.spawn("floor");
    world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(10., 1., 10.)));
    let bar = world.spawn("bar");
    world.with(bar, Transform::at(Vec3::UP * 2.)).with(bar, Body::dynamic()).with(bar, Collider::ball(0.4));
    let ball = world.spawn("ball");
    world
        .with(ball, Transform::at(Vec3::UP))
        .with(ball, Body { mass: 2., ..Body::dynamic() })
        .with(ball, Collider::ball(0.2))
        .with(ball, Joint::new(JointKind::Ball, bar).at(Vec3::UP * 0.5));
    scene.physics.hit(ball, Vec3::RIGHT);
    for _ in 0..20 {
        scene.step();
    }
    assert_eq!(state_hash(&scene.world), 0x8360_834a_7aef_9e60);
    assert_eq!(state_hash(&scene.physics), 0x198c_e662_840a_63c8);
    assert_eq!(scene.physics.to_save()["state"]["sum"], "378686c5f2906ae2");
    let mut loaded = scene.reload();
    for _ in 0..80 {
        loaded.step();
    }
    assert_eq!(state_hash(&loaded), 0xeedc_0b7c_d5bf_ecc5);
}

#[test]
fn a_sync_cannot_rescale_the_last_impulse() {
    let (mut scene, parts) = chain(1, true);
    let one = parts[0];
    for extra in [0, 7, 4, 0] {
        for _ in 0..15 {
            scene.step();
        }
        let force = scene.physics.joint_force(one).unwrap();
        assert!((force - 9.81).abs() < 0.1, "{force}");
        if scene.world.get::<Body>(one).unwrap().iterations != 0 {
            scene.physics.iterations = if scene.physics.iterations == 4 { 9 } else { 4 };
        }
        scene.world.get_mut::<Body>(one).unwrap().iterations = extra;
        scene.physics.sync(&mut scene.world);
        assert_eq!(scene.physics.joint_force(one), Some(force));
        scene = scene.reload();
        scene.physics.sync(&mut scene.world);
        assert_eq!(scene.physics.joint_force(one), Some(force));
    }
    scene.step();
    assert!(crate::codec::encode(&scene.physics.state.groups).is_empty());
}

#[test]
fn separate_joints_to_the_world_keep_their_own_counts() {
    let mut scene = Scene::new();
    scene.physics.iterations = 7;
    let mut parts = Vec::new();
    for iterations in [0, 3, 8] {
        let part = scene.world.spawn_unnamed();
        scene
            .world
            .with(part, Transform::at(Vec3::RIGHT * f64::from(iterations)))
            .with(part, Body { iterations, ..Body::dynamic() })
            .with(part, Collider::ball(0.1))
            .with(part, Joint::to_world(JointKind::Ball));
        parts.push(part);
    }
    for _ in 0..15 {
        scene.step();
    }
    for (part, count) in parts.into_iter().zip([99, 10, 15]) {
        let force = scene.physics.joint_force(part).unwrap();
        assert!((force - 9.81).abs() < 0.1, "{force} N");
        // An untuned joint keeps no override, even alongside a tuned chain.
        assert_eq!(scene.physics.solved_steps(part.to_bits(), 99), count);
    }
}

#[test]
fn a_sleeping_joint_keeps_its_count_only_while_it_is_fastened() {
    let (mut scene, parts) = chain(1, true);
    let one = parts[0];
    for _ in 0..90 {
        scene.step();
    }
    assert!(scene.physics.is_asleep(one));
    let force = scene.physics.joint_force(one).unwrap();
    scene.physics.iterations = 10;
    scene.step();
    assert_eq!(scene.physics.joint_force(one), Some(force));
    let mut other = scene.reload();
    for test in [&mut scene, &mut other] {
        test.world.remove::<Joint>(one);
    }
    other.world.remove::<Body>(one);
    other.world.remove::<Collider>(one);
    for test in [&mut scene, &mut other] {
        test.step();
        assert_eq!(test.physics.joint_force(one), None);
        assert!(crate::codec::encode(&test.physics.state.groups).is_empty());
    }
}

#[test]
fn an_unchanged_step_agrees_with_comparing_every_link_again() {
    let (mut live, parts) = chain(3, false);
    live.physics.gravity = Vec3::ZERO;
    let floor = live.world.spawn("floor");
    let lift = Body { velocity: Vec3::UP * 0.2, ..Body::kinematic() };
    live.world.with(floor, Transform::default()).with(floor, lift).with(floor, Collider::cuboid(Vec3::ONE));
    let parent = live.world.spawn_unnamed();
    for _ in 0..5 {
        live.step();
    }
    assert!(live.physics.work.unchanged.is_some());
    let mut other = live.reload();
    for tick in 0..24 {
        for scene in [&mut live, &mut other] {
            match tick {
                2 => {
                    scene.world.rename(floor, "lift");
                }
                4 => scene.world.attach(floor, Some(parent)).unwrap(),
                5 => scene.world.attach(floor, None).unwrap(),
                7 => scene.physics.iterations = 6,
                9 => scene.physics.hit(parts[0], Vec3::RIGHT),
                11 => scene.physics.push(parts[1], Vec3::FORWARD * 2.),
                13 => scene.physics.gravity = Vec3::DOWN,
                15 => scene.physics.apart(scene.world.find("chain").unwrap(), &[]),
                17 => {
                    scene.world.remove::<Joint>(parts[1]);
                }
                19 => scene.physics.sync(&mut scene.world),
                21 => {
                    scene.world.despawn(parts[2]);
                }
                _ => {}
            }
        }
        other.physics.work.unchanged = None;
        live.step();
        other.step();
        assert_eq!(state_hash(&live), state_hash(&other), "tick {tick}");
        if tick == 4 {
            assert!(live.physics.work.unchanged.is_none());
        }
    }
    assert_eq!(save(&live), save(&other));
}

#[test]
fn a_joint_that_just_broke_is_unfastened_on_the_next_step() {
    let (mut scene, parts) = chain(1, true);
    let arm = parts[0];
    scene.physics.gravity = Vec3::ZERO;
    scene.world.get_mut::<Joint>(arm).unwrap().strength = Some(5.);
    scene.step();
    scene.step();
    assert!(scene.world.has::<Joint>(arm));
    scene.physics.gravity = Vec3::DOWN * 9.81;
    scene.step();
    assert!(!scene.world.has::<Joint>(arm));
    let mut other = scene.reload();
    scene.step();
    other.step();
    assert_eq!(scene.physics.joint_force(arm), None);
    assert_eq!(save(&scene), save(&other));
}
