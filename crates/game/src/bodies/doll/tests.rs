use super::*;
use crate::animation::{Attached, Feet};
use agentengine_core::Tick;
use agentengine_reflect::{Reader, Reflect, load_with, save, state_hash};
use agentengine_world::Types;
use std::sync::Arc;

#[derive(Clone, Reflect)]
struct Scene {
    world: World,
    solver: Physics,
}

impl Scene {
    fn new() -> Self {
        let mut world = World::new();
        let floor = world.spawn("floor");
        world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(20., 1., 20.)));
        Self { world, solver: Physics::new() }
    }
    fn figure(&mut self, graph: &str) -> Entity {
        let entity = self.world.spawn_unnamed();
        let character = Character { velocity: Vec3::RIGHT * 0.75, ..Character::default() };
        self.world
            .with(entity, Transform::at(Vec3::UP * 0.05))
            .with(entity, character)
            .with(entity, Animator::with_graph("mannequin", graph))
            .with(entity, Collider { offset: Vec3::UP * 0.9, ..Collider::capsule(0.3, 1.8) });
        entity
    }
    fn animate(&mut self, figures: &animation::Library) {
        let ready = figures.animate_collect(&mut self.world, Tick::DT, 0);
        after_animation(&mut self.world, figures, ready);
    }
    fn tick(&mut self, figures: &animation::Library) {
        step(&mut self.world, &mut self.solver, figures, false, 0);
        self.animate(figures);
        assert!(self.solver.problems().is_empty(), "{:?}", self.solver.problems());
    }
    fn reload(&self) -> Self {
        let mut types = Types::new();
        animation::types(types.add::<Transform>());
        crate::physics::types(&mut types);
        let bytes = save(self);
        let (other, notes) = load_with::<Self>(&bytes, Reader::tolerant().give(Arc::new(types))).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(state_hash(self), state_hash(&other));
        assert_eq!(save(&other), bytes);
        other
    }
}

impl crate::Game for Scene {
    const NAME: &'static str = "fall";
    type Command = bool;

    fn new(_: &mut crate::Start) -> Result<Self> {
        let mut scene = Self::new();
        let figure = scene.figure("move");
        scene.world.with(figure, Feet::default());
        Ok(scene)
    }
    fn step(&mut self, step: &mut Step<bool>) {
        if step.tick.0 == 2 {
            let figure = self.world.first::<Animator>().unwrap().0;
            if !step.commands.is_empty() {
                self.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::RIGHT * 2.;
            }
            let blow = Blow { at: Vec3::UP, way: Vec3::LEFT * 12. };
            step.limp(&mut self.world, figure, blow);
            if step.commands.contains(&true) {
                step.animate(&mut self.world);
            }
        }
        step.physics(&mut self.world, &mut self.solver);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

#[test]
fn a_step_loads_the_requested_plan_and_hands_over_once() {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    std::fs::write(graphs.join("move.toml"), "[doll]\nmass = 35\n[states.walk]\nclip = 'walk'").unwrap();
    let mut session = crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
    session.step();
    assert!(session.state.game.world.first::<Limb>().is_none());
    session.step();
    let world = &session.state.game.world;
    let (figure, doll) = world.first::<Doll>().unwrap();
    assert!(doll.physical());
    assert!(world.get::<Animator>(figure).unwrap().has_fired("limp"));
    let kg: f32 = doll.limbs.iter().map(|&e| world.get::<Body>(e).unwrap().mass).sum();
    assert!((kg - 35.).abs() < 1e-4);
    session.step();
    assert!(!session.state.game.world.get::<Animator>(figure).unwrap().has_fired("limp"));
}

#[test]
fn walking_and_a_changed_second_grip_reach_both_orders_of_the_handover() {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    let graph =
        "[parameters]\nspeed = 0.0\n[states.go]\nclip = 'walk'\npace = 'speed'\n[clips.walk]\npace = 1.0\n[doll]";
    std::fs::write(graphs.join("move.toml"), graph).unwrap();
    let sample = |early, holding: Option<bool>| {
        let mut session = crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
        let world = &mut session.state.game.world;
        let figure = world.first::<Animator>().unwrap().0;
        let axe = holding.map(|hold| {
            let axe = world.spawn("axe");
            animation::attach_to_bone(world, axe, figure, "hand.r").unwrap();
            let grip = world.get_mut::<Attached>(axe).unwrap();
            grip.second_at = Vec3::new(0., 0.05, -0.2);
            if !hold {
                grip.second = "hand.l".into();
            }
            (axe, hold)
        });
        session.step();
        if let Some((axe, hold)) = axe {
            let grip = session.state.game.world.get_mut::<Attached>(axe).unwrap();
            grip.second = if hold { "hand.l".into() } else { String::new() };
        }
        session.send(early);
        session.step();
        let world = &session.state.game.world;
        let (_, doll) = world.first::<Doll>().unwrap();
        assert!(doll.physical());
        doll.limbs
            .iter()
            .map(|&e| {
                let body = world.get::<Body>(e).unwrap();
                (*world.get::<Transform>(e).unwrap(), body.velocity, body.spin)
            })
            .collect::<Vec<_>>()
    };
    let plain = sample(true, None);
    assert_eq!(plain, sample(false, None));
    for holding in [true, false] {
        let animated = sample(true, Some(holding));
        if holding {
            assert_ne!(animated, plain);
        }
        assert!(animated == sample(false, Some(holding)), "second grip enabled: {holding}");
    }
}

fn ready(graph: &str, text: &str) -> animation::Library {
    let mut figures = animation::Library::with_mannequin();
    figures.add_graph(graph, "motion.toml", text).unwrap();
    load(&Library::new(Default::default()), &mut figures, "mannequin", graph);
    figures
}

#[test]
fn only_a_graph_that_asks_for_limbs_loads_a_plan() {
    let mut figures = ready("only", "[states.rest]\nclip = 'idle'");
    assert!(!figures.has_doll_plans());
    let library = Library::new(Default::default());
    figures.add_graph("timed", "timed.toml", "[states.drop]\nclip = 'fall'\nlimp = 0.05").unwrap();
    load(&library, &mut figures, "mannequin", "timed");
    assert!(figures.doll_plan("mannequin", "timed").is_some());
    assert!(figures.doll_plan("mannequin", "only").is_none());
    let mut scene = Scene::new();
    let figure = scene.figure("timed");
    scene.animate(&figures);
    scene.animate(&figures);
    assert!(!scene.world.has::<Doll>(figure));
    scene.animate(&figures);
    assert!(scene.world.get::<Doll>(figure).unwrap().start.is_some());
    step(&mut scene.world, &mut scene.solver, &figures, true, 3);
    assert!(scene.world.get::<Animator>(figure).unwrap().has_fired("limp"));
    scene.tick(&figures);
    assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("limp"));
}

#[test]
fn the_incoming_graph_counts_every_fall_in_the_world() {
    let mut figures = ready("one", "[doll]\nlimit = 1\n[states.die]\nclip = 'fall'");
    figures.add_graph("two", "two.toml", "[doll]\nlimit = 2\n[states.die]\nclip = 'fall'").unwrap();
    load(&Library::new(Default::default()), &mut figures, "mannequin", "two");
    let mut scene = Scene::new();
    for (graph, admitted) in [("two", true), ("one", false), ("two", true), ("two", false)] {
        let figure = scene.figure(graph);
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        assert_eq!(scene.world.has::<Doll>(figure), admitted);
        if !admitted {
            assert_eq!(scene.world.get::<Animator>(figure).unwrap().state, "die");
        }
    }
    assert_eq!(scene.world.all::<Doll>().count(), 2);
}

#[test]
fn a_missing_fallback_or_a_bad_blow_leaves_the_figure_in_control() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    assert_eq!(figures.graph("move").unwrap().doll.as_ref().unwrap().limit, 8);
    figures.add_graph("off", "off.toml", "[doll]\nlimit = 0").unwrap();
    let mut scene = Scene::new();
    let figure = scene.figure("off");
    let fault = begin(&mut scene.world, &figures, figure, Blow::default()).unwrap_err();
    assert!(fault.cause.contains("die") && fault.fix.contains("limit"));
    let figure = scene.figure("move");
    let miss = Blow { way: Vec3::splat(f32::NAN), ..Blow::default() };
    let fault = begin(&mut scene.world, &figures, figure, miss).unwrap_err();
    assert!(fault.cause.contains("non-finite") && fault.fix.contains("impulse"));
    assert!(scene.world.first::<Doll>().is_none());
    assert!(scene.world.first::<Limb>().is_none());
    assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
}

#[test]
fn a_blow_chooses_the_closest_capsule_surface() {
    let mut world = World::new();
    let near = world.spawn("short");
    world.with(near, Transform::at(Vec3::RIGHT * 0.4)).with(near, Collider::capsule(0.1, 0.4));
    let far = world.spawn("long");
    let turn = Quat::from_axis_angle(Vec3::FORWARD, std::f64::consts::FRAC_PI_2);
    world
        .with(far, Transform::at(Vec3::LEFT * 1.5))
        .with(far, Collider { rotation: turn, offset: Vec3::RIGHT * 0.5, ..Collider::capsule(0.1, 2.) });
    assert_eq!(nearest(&world, &[near, far], Vec3::ZERO), Some(far));
    assert_eq!(nearest(&world, &[near, far], Vec3::RIGHT * 0.3), Some(near));
}

#[test]
fn siblings_that_start_apart_can_still_collide() {
    assert!(siblings_touch("default", "all"));
    assert!(siblings_touch("actor", "actor"));
    assert!(!siblings_touch("actor", "!actor"));
}

fn siblings_touch(layer: &str, hits: &str) -> bool {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(3);
    plan.apart = vec![(0, 1), (0, 2)];
    for limb in &mut plan.limbs[1..] {
        limb.parent = Some(0);
        limb.a = Vec3::DOWN * 0.01;
        limb.b = Vec3::UP * 0.01;
        limb.radius = 0.02;
    }
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let collider = scene.world.get_mut::<Collider>(figure).unwrap();
    collider.layers = layer.into();
    collider.hits = hits.into();
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let limbs = &scene.world.get::<Doll>(figure).unwrap().limbs;
    let (a, b) = (limbs[1], limbs[2]);
    assert!(scene.world.global(a).origin.distance_to(scene.world.global(b).origin) > 0.06);
    // Leave only the collision filter from the handover. The joints would
    // otherwise pull the two capsules back to their separate anchors.
    for (part, x) in [(a, 0.), (b, 0.01)] {
        scene.world.remove::<Joint>(part);
        scene.world.insert(part, Transform::at(Vec3::new(x, 4., 0.)));
    }
    scene.solver.step(&mut scene.world);
    scene.solver.touching(a).iter().any(|hit| hit.b == b && !hit.sensor)
}

#[test]
fn the_starting_pose_can_be_past_one_end_of_the_twist() {
    let figures = ready("move", "[doll]");
    let mut part = figures.doll_plan("mannequin", "move").unwrap().limbs[1].clone();
    part.twist = [-20., 10.];
    let turn = |angle: f64| part.middle * Quat::from_axis_angle(part.axis, angle.to_radians());
    let aim = turn(-63.);
    for elapsed in [0, 1] {
        let limited = turn_back(&part, turn(-69.), aim, elapsed, 0.).unwrap();
        assert!((part.angles(limited).1 + 44.9).abs() < 0.001);
        assert!(turn_back(&part, turn(-40.), aim, elapsed, 0.).is_none());
    }
    // An excursion to the other side is new, even at the start.
    let other = turn_back(&part, turn(69.), aim, 1, 0.).unwrap();
    assert!(part.angles(other).1 < 25.);
    let expired = turn_back(&part, aim, aim, 12, 0.).unwrap();
    assert!((part.angles(expired).1 + 34.).abs() < 0.001);
    let settled = turn_back(&part, aim, aim, 60, 1.).unwrap();
    assert!((part.angles(settled).1 + 22.).abs() < 0.001);
}

#[test]
fn only_the_solved_pose_is_limited_on_the_first_step() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.animate(&figures);
    scene.world.get_mut::<Animator>(figure).unwrap().pause(1);
    let sample = DollStart::capture(&figures, &scene.world, figure, Blow::default()).unwrap().before;
    // Give a joint a narrow range far from the pose it inherits.
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    let part = &mut plan.limbs[1];
    let parent = part.parent.unwrap() as usize;
    let relative = sample[parent].rotation.inverse() * sample[1].rotation;
    part.middle = (relative * Quat::from_axis_angle(part.axis, 75_f64.to_radians())).normalized();
    part.twist = [-10., 10.];
    figures.add_doll_plan("mannequin", "move", plan);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();

    let mut raw = scene.clone();
    let world = &mut raw.world;
    let start = world.get_mut::<Doll>(figure).unwrap().start.take().unwrap();
    spawn(world, &mut raw.solver, &figures, figure, start, 0).unwrap();
    let limbs = world.get::<Doll>(figure).unwrap().limbs.clone();
    for (&limb, expected) in limbs.iter().zip(&sample) {
        let got = world.get::<Transform>(limb).unwrap();
        assert_eq!((got.position, got.rotation), (expected.position, expected.rotation));
    }
    let part = &figures.doll_plan("mannequin", "move").unwrap().limbs[1];
    let twist = |world: &World| {
        let rotation = |i: usize| world.get::<Transform>(limbs[i]).unwrap().rotation;
        part.angles(rotation(parent).inverse() * rotation(1)).1.abs()
    };
    assert!(twist(world) > 74.);
    sense(world, figure, &mut Vec::new());
    world.remove::<Character>(figure);
    raw.solver.step(world);
    assert!(twist(world) > 35.);
    scene.tick(&figures);
    assert!(twist(&scene.world) < 35.);
    for limb in limbs {
        let before = world.get::<Body>(limb).unwrap();
        let after = scene.world.get::<Body>(limb).unwrap();
        assert_eq!((after.velocity, after.spin), (before.velocity, before.spin));
    }
}

#[test]
fn a_limb_stopped_by_the_floor_takes_its_children_with_it() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.animate(&figures);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let doll = world.get::<Doll>(figure).unwrap().clone();
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    let child = plan.limbs.iter().position(|p| p.parent.is_some_and(|up| up > 0)).unwrap();
    let index = plan.limbs[child].parent.unwrap() as usize;
    let (parent, child) = (doll.limbs[index], doll.limbs[child]);
    let before = world.get::<Transform>(child).unwrap().position;
    // Move the hips away from their first link as in a fast sweep.
    let root = doll.limbs[plan.limbs[index].parent.unwrap() as usize];
    world.get_mut::<Transform>(root).unwrap().position += Vec3::UP * 0.2;
    let first = Doll { since: 0, ..doll };
    assert!(constrain(world, &scene.solver, &figures, figure, &first));
    let place = |e| world.get::<Transform>(e).unwrap().matrix();
    let anchor = |e| world.get::<Joint>(e).unwrap().to_anchor.unwrap();
    assert!(place(parent).origin.distance_to(place(root) * anchor(parent)) < 0.041);
    assert!(place(child).origin.distance_to(place(parent) * anchor(child)) < 0.041);
    assert!(place(child).origin.distance_to(before) > 0.1);
}

#[test]
fn a_pull_is_corrected_even_when_the_solver_chose_the_other_anchor() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let doll = world.get::<Doll>(figure).unwrap().clone();
    let (parent, child) = (doll.limbs[0], doll.limbs[1]);
    for limb in [parent, child] {
        world.get_mut::<Transform>(limb).unwrap().position.y += 4.;
    }
    world.get_mut::<Joint>(child).unwrap().to_anchor = None;
    scene.solver.step(world);
    let (here, there) = scene.solver.joint_anchors(child, world.get::<Joint>(child).unwrap()).unwrap();
    let offset = world.global(parent) * there - world.global(child) * here;
    world.get_mut::<Transform>(child).unwrap().position += offset;
    let gap = |world: &World| (world.global(child) * here).distance_to(world.global(parent) * there);
    assert!(gap(world) < 0.001);
    world.get_mut::<Transform>(child).unwrap().position += Vec3::RIGHT * 0.2;
    assert!(gap(world) > 0.19);
    assert!(constrain(world, &scene.solver, &figures, figure, &doll));
    assert!(gap(world) < 0.041, "gap {}", gap(world));
}

#[test]
fn a_stopped_limb_pushes_back_only_against_ground_it_can_hit() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    figures.add_doll_plan("mannequin", "move", plan);
    for (hits, stopped) in [("figure", true), ("floor", false)] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        let world = &mut scene.world;
        let floor = world.find("floor").unwrap();
        let ground = world.get_mut::<Collider>(floor).unwrap();
        ground.layers = "floor".into();
        ground.hits = hits.into();
        let actor = world.get_mut::<Collider>(figure).unwrap();
        actor.layers = "figure".into();
        actor.hits = "floor".into();
        begin(world, &figures, figure, Blow::default()).unwrap();
        scene.tick(&figures);
        let world = &mut scene.world;
        let doll = world.get::<Doll>(figure).unwrap().clone();
        let (root, foot) = (doll.limbs[0], doll.limbs[1]);
        // The foot caught the floor while the hips continued another 20 cm.
        let sole = world.get_mut::<Collider>(foot).unwrap();
        sole.shape = Collider::capsule(0.04, 0.10).shape;
        sole.offset = Vec3::ZERO;
        sole.rotation = Quat::IDENTITY;
        world.insert(foot, Transform::at(Vec3::UP * 0.05));
        world.insert(root, Transform::at(Vec3::UP * 0.4));
        let anchor = Vec3::DOWN * 0.55;
        world.get_mut::<Joint>(foot).unwrap().to_anchor = Some(anchor);
        scene.solver.sync(world);
        assert!(constrain(world, &scene.solver, &figures, figure, &doll));
        let at = world.global(foot).origin;
        assert!(at.distance_to(world.global(root) * anchor) < 0.041);
        assert_eq!(at.y > 0.049, stopped, "{hits} {at:?}");
    }
}

#[test]
fn a_pull_can_leave_the_floor_and_shares_only_the_blocked_distance() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    figures.add_doll_plan("mannequin", "move", plan);
    for (foot_y, hip_y, expected) in [(-0.10, 0.65, 0.06), (0.20, 0.55, 0.05)] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        scene.tick(&figures);
        let world = &mut scene.world;
        let doll = world.get::<Doll>(figure).unwrap().clone();
        let (root, foot) = (doll.limbs[0], doll.limbs[1]);
        if foot_y > 0. {
            // The hips have room to give another 20 mm before reaching the ceiling.
            let ceiling = world.spawn("ceiling");
            world
                .with(ceiling, Transform::at(Vec3::UP * 0.63))
                .with(ceiling, Collider::cuboid(Vec3::new(3., 0.02, 3.)));
        }
        for (limb, y) in [(root, hip_y), (foot, foot_y)] {
            world.with(limb, Collider::capsule(0.04, 0.10)).with(limb, Transform::at(Vec3::UP * y));
        }
        let anchor = Vec3::DOWN * 0.55;
        world.get_mut::<Joint>(foot).unwrap().to_anchor = Some(anchor);
        scene.solver.sync(world);
        assert!(constrain(world, &scene.solver, &figures, figure, &doll));
        let at = world.global(foot).origin;
        let hip = world.global(root).origin;
        assert!((at.y - expected).abs() < 0.001, "foot {at:?}, hips {hip:?}");
        assert!(at.distance_to(hip + anchor) < 0.041);
        assert!(if foot_y < 0. { hip.y == hip_y as f32 } else { hip.y < 0.571 });
    }
}

#[test]
fn a_pull_that_first_reaches_the_floor_at_the_grandchild_moves_the_hips() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(3);
    plan.apart = vec![(0, 1), (1, 2)];
    for (parent, part) in plan.limbs[1..].iter_mut().enumerate() {
        part.parent = Some(parent as u16);
        part.middle = Quat::IDENTITY;
    }
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let mut doll = world.get::<Doll>(figure).unwrap().clone();
    doll.phase = DollPhase::Lying;
    let (hips, arm, hand) = (doll.limbs[0], doll.limbs[1], doll.limbs[2]);
    // The hand starts on the floor, exactly attached. Pulling the arm
    // towards the hips would leave a gap of almost five centimetres.
    for (limb, height) in [(hips, 0.70), (arm, 0.50), (hand, 0.05)] {
        world.with(limb, Collider::ball(0.05)).with(limb, Transform::at(Vec3::UP * height));
    }
    world.get_mut::<Joint>(arm).unwrap().to_anchor = Some(Vec3::DOWN * 0.25);
    world.get_mut::<Joint>(hand).unwrap().to_anchor = Some(Vec3::DOWN * 0.45);
    scene.solver.sync(world);
    assert!(constrain(world, &scene.solver, &figures, figure, &doll));
    let y = |limb| world.global(limb).origin.y;
    assert!(y(hand) >= 0.04999);
    assert!((y(arm) - y(hand) - 0.45).abs() < 0.005, "{} {}", y(arm), y(hand));
    assert!((y(hips) - y(arm) - 0.25).abs() < 0.005);
}

#[test]
fn a_foot_slides_on_the_floor_when_the_hips_meet_a_wall() {
    slide_at_corner(false, false, -0.55);
}

#[test]
fn the_parent_can_slide_on_the_floor_when_the_child_meets_a_wall() {
    slide_at_corner(true, false, -0.55);
}

#[test]
fn a_diagonal_pull_can_fit_where_a_slide_meets_a_slope() {
    slide_at_corner(true, true, -0.48);
}

#[test]
fn both_ends_can_rise_to_close_a_sideways_gap_on_a_slope() {
    slide_at_corner(true, true, -0.54);
}

fn slide_at_corner(parent_on_floor: bool, slope: bool, y: f32) {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    plan.limbs[1].parent = Some(0);
    plan.limbs[1].middle = Quat::IDENTITY;
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let mut doll = world.get::<Doll>(figure).unwrap().clone();
    doll.phase = DollPhase::Lying;
    let (parent, child) = (doll.limbs[0], doll.limbs[1]);
    let (low, high) = if parent_on_floor { (parent, child) } else { (child, parent) };
    let wall = world.spawn("wall");
    world.with(wall, Transform::at(Vec3::new(0.08, 0.5, 0.))).with(wall, Collider::cuboid(Vec3::new(0.08, 1., 2.)));
    for (limb, at) in [(low, Vec3::new(-0.05, 0.05, 0.)), (high, Vec3::new(0., 0.59, 0.))] {
        world.with(limb, Collider::capsule(0.04, 0.10)).with(limb, Transform::at(at));
    }
    let down = if slope {
        // A horizontal correction would run into the slope. The whole
        // diagonal, up and to the left, fits above it.
        let floor = world.find("floor").unwrap();
        let normal = (Vec3::RIGHT + Vec3::UP).normalized();
        world.insert(floor, Transform::at(Vec3::new(-0.05, 0.04, 0.) - normal * 0.54).turned(Vec3::FORWARD, 45.));
        Vec3::new(-0.10, y, 0.)
    } else {
        // Both diagonal pulls are blocked. The low end can still
        // slide 15 cm left and the high end 1 cm up.
        Vec3::new(-0.20, y, 0.)
    };
    let joint = world.get_mut::<Joint>(child).unwrap();
    joint.anchor = Vec3::ZERO;
    joint.to_anchor = Some(if parent_on_floor { -down } else { down });
    scene.solver.sync(world);
    constrain(world, &scene.solver, &figures, figure, &doll);
    let low = world.global(low).origin;
    let high = world.global(high).origin;
    let gap = low.distance_to(high + down);
    assert!(gap < 0.005, "gap {gap}, low {low:?}, high {high:?}");
    assert!(low.y >= 0.0499 && high.x <= 0.0001, "low {low:?}, high {high:?}");
}

#[test]
fn a_hand_against_the_wall_can_rise_with_the_arm_and_hips() {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(3);
    plan.apart = vec![(0, 1), (1, 2)];
    for (parent, part) in plan.limbs[1..].iter_mut().enumerate() {
        part.parent = Some(parent as u16);
        part.middle = Quat::IDENTITY;
    }
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let mut doll = world.get::<Doll>(figure).unwrap().clone();
    doll.phase = DollPhase::Lying;
    let (hip, arm, hand) = (doll.limbs[0], doll.limbs[1], doll.limbs[2]);
    let anchor = Vec3::new(0.05, 0.35, 0.);
    for (limb, x, y) in [(hip, -0.05, 0.05), (arm, 0., 0.4), (hand, 0., 0.75)] {
        world.with(limb, Collider::capsule(0.04, 0.10)).with(limb, Transform::at(Vec3::new(x, y, 0.)));
        if limb != hip {
            let joint = world.get_mut::<Joint>(limb).unwrap();
            joint.anchor = Vec3::ZERO;
            joint.to_anchor = Some(anchor);
        }
    }
    corner(world, Vec3::new(-0.05, 0.04, 0.), 0.);
    scene.solver.sync(world);
    assert!(constrain(world, &scene.solver, &figures, figure, &doll));
    let [a, b, c] = [hip, arm, hand].map(|limb| world.global(limb).origin);
    assert!(a.x + a.y >= -0.0001 && c.x <= 0.0001, "{a:?}, {c:?}");
    for gap in [b - a - anchor, c - b - anchor] {
        assert!(gap.length() < 0.005, "{gap:?}, hips {a:?}, arm {b:?}, hand {c:?}");
    }
}

fn corner(world: &mut World, cap: Vec3, clearance: f64) {
    let wall = world.spawn("wall");
    world.with(wall, Transform::at(Vec3::new(0.08, 0.5, 0.))).with(wall, Collider::cuboid(Vec3::new(0.08, 1., 2.)));
    let floor = world.find("floor").unwrap();
    let normal = (Vec3::RIGHT + Vec3::UP).normalized();
    world.insert(floor, Transform::at(cap - normal * (0.54 + clearance)).turned(Vec3::FORWARD, 45.));
}

#[test]
fn turning_out_of_a_slope_must_not_press_the_other_end_through_a_wall() {
    let mut scene = Scene::new();
    let arm = scene.world.spawn("arm");
    let mut place = Transform::at(Vec3::new(-0.001, 0.25, 0.)).turned(Vec3::BACK, 45.);
    let shape = Collider::capsule(0.04, 0.4).at(Vec3::UP * 0.16);
    scene.world.with(arm, place).with(arm, shape.clone()).with(arm, Body::dynamic());
    let pivot = place.position;
    corner(&mut scene.world, pivot, 0.002);
    scene.solver.sync(&mut scene.world);
    let to = place.turned(Vec3::BACK, 5.).rotation;
    turn_clear(&scene.world, &scene.solver, arm, &mut place, to);
    assert_eq!(place.rotation, to);
    let (a, b, _) = shape.capsule_at(&place).unwrap();
    let normal = (Vec3::RIGHT + Vec3::UP).normalized();
    for cap in [a, b] {
        assert!(cap.x <= 0.0001, "wall {cap:?}");
        assert!((cap - pivot).dot(normal) >= -0.0021, "slope {cap:?}");
    }
}

#[test]
fn a_twist_about_the_long_axis_turns_the_whole_way() {
    let mut scene = Scene::new();
    let arm = scene.world.spawn("arm");
    let mut shape = Collider::capsule(0.02, 0.54).at(Vec3::RIGHT * 0.25);
    shape.rotation = Quat::from_vectors(Vec3::UP, Vec3::RIGHT);
    let mut place = Transform::at(Vec3::UP * 0.2);
    scene.world.with(arm, place).with(arm, shape).with(arm, Body::dynamic());
    scene.solver.sync(&mut scene.world);
    // Both caps stay on the twist axis even when the whole arm has turned.
    for angle in [146., -158.] {
        place.rotation = Quat::from_axis_angle(Vec3::UP, 0.6);
        let to = (place.rotation * Quat::from_axis_angle(Vec3::RIGHT, f64::to_radians(angle))).normalized();
        turn_clear(&scene.world, &scene.solver, arm, &mut place, to);
        assert_eq!(place.rotation, to);
        assert_eq!(place.position, Vec3::UP * 0.2);
    }
}

#[test]
fn a_turn_and_a_pull_leave_room_for_the_far_end_of_the_limb() {
    turn_above_floor(1., 0.54, 0.20, false);
}

#[test]
fn a_clear_arm_stays_above_a_thin_floor_when_it_turns() {
    turn_above_floor(0.02, 0.75, 0.042, false);
}

#[test]
fn a_long_arm_finishes_its_swing_before_sleep() {
    turn_above_floor(0.02, 0.75, 0.20, true);
}

fn turn_above_floor(height: f64, hips: f64, start: f64, long: bool) {
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    let child = &mut plan.limbs[1];
    child.axis = Vec3::RIGHT;
    child.middle = if long {
        Quat::from_axis_angle(Vec3::BACK, 170_f64.to_radians())
    } else {
        Quat::from_axis_angle(Vec3::FORWARD, 44_f64.to_radians())
    };
    child.swing = 10.;
    child.twist = [-30., 30.];
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let floor = world.find("floor").unwrap();
    world
        .with(floor, Transform::at(Vec3::DOWN * (height * 0.5)))
        .with(floor, Collider::cuboid(Vec3::new(20., height as f32, 20.)));
    let mut doll = world.get::<Doll>(figure).unwrap().clone();
    doll.since = if long { 359 } else { 60 };
    doll.quiet = 0;
    let (root, limb) = (doll.limbs[0], doll.limbs[1]);
    let anchor = Vec3::DOWN * 0.55;
    world.get_mut::<Joint>(limb).unwrap().to_anchor = Some(anchor);
    world.with(root, Collider::ball(0.05)).with(root, Transform::at(Vec3::UP * hips));
    let mut arm = if long {
        Collider::capsule(0.02, 0.54).at(Vec3::RIGHT * 0.25)
    } else {
        Collider::capsule(0.04, 0.4).at(Vec3::RIGHT * 0.16)
    };
    arm.rotation = Quat::from_vectors(Vec3::UP, Vec3::RIGHT);
    world.with(limb, arm.clone()).with(limb, Transform::at(Vec3::UP * start));
    scene.solver.sync(world);
    assert!(constrain(world, &scene.solver, &figures, figure, &doll));
    let here = world.get::<Transform>(limb).unwrap();
    if long {
        let part = &figures.doll_plan("mannequin", "move").unwrap().limbs[1];
        let (swing, _) = part.angles(here.rotation);
        assert!(swing <= part.swing + 3.5, "swing {swing}");
    }
    let (a, b, radius) = arm.capsule_at(here).unwrap();
    assert!((a.y - b.y).abs() > 0.10, "{a:?}, {b:?}");
    assert!(a.y.min(b.y) >= radius - 0.0001, "{a:?}, {b:?}");
    assert!(here.position.distance_to(world.global(root) * anchor) < 0.041);
}

#[test]
fn a_turn_rising_through_a_one_way_board_does_not_lift_the_hips() {
    turn_at_boards(false, false);
}

#[test]
fn a_turn_can_pass_through_two_parts_of_a_kinematic_board() {
    turn_at_boards(true, false);
}

#[test]
fn a_turn_from_above_still_lands_on_a_one_way_board() {
    turn_at_boards(false, true);
}

fn turn_at_boards(split: bool, above: bool) {
    use crate::physics::{Piece, Shape};
    let mut figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.apart = vec![(0, 1)];
    let child = &mut plan.limbs[1];
    child.axis = Vec3::RIGHT;
    let axis = if above { Vec3::FORWARD } else { Vec3::BACK };
    child.middle = Quat::from_axis_angle(axis, 59_f64.to_radians());
    child.swing = 10.;
    child.twist = [-30., 30.];
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let mut doll = world.get::<Doll>(figure).unwrap().clone();
    doll.since = 60;
    doll.quiet = 0;
    let (root, limb) = (doll.limbs[0], doll.limbs[1]);
    let start = if above { 0.36 } else { 0.20 };
    let hips = Vec3::UP * (start + 0.55);
    world.get_mut::<Joint>(limb).unwrap().to_anchor = Some(Vec3::DOWN * 0.55);
    world.with(root, Collider::ball(0.05)).with(root, Transform::at(hips));
    let mut arm = Collider::capsule(0.04, 0.4).at(Vec3::RIGHT * 0.16);
    arm.rotation = Quat::from_vectors(Vec3::UP, Vec3::RIGHT);
    world.with(limb, arm.clone()).with(limb, Transform::at(Vec3::UP * start));
    let board = world.spawn("board");
    let size = Vec3::new(1., 0.02, 1.);
    let shape = if split {
        world.insert(board, Body::kinematic());
        let slab = |y| Piece { shape: Shape::Box { size }, offset: Vec3::UP * y, rotation: Quat::IDENTITY };
        Collider::from(Shape::Compound { parts: vec![slab(0.), slab(-0.025)] })
    } else {
        Collider::cuboid(size)
    };
    world.with(board, Transform::at(Vec3::UP * 0.28)).with(board, shape.one_way());
    scene.solver.sync(world);
    assert!(constrain(world, &scene.solver, &figures, figure, &doll));
    let here = world.get::<Transform>(limb).unwrap();
    let (a, b, radius) = arm.capsule_at(here).unwrap();
    assert!((a.y - b.y).abs() > 0.18, "{a:?} {b:?}");
    if above {
        assert!(a.y.min(b.y) >= 0.29 + radius - 0.0001, "{a:?} {b:?}");
    } else {
        assert!(a.y.max(b.y) > 0.33);
        assert!(here.position.distance_to(Vec3::UP * start) < 0.0001, "{here:?}");
        assert!(world.global(root).origin.distance_to(hips) < 0.0001, "{:?}", world.global(root).origin);
    }
}

#[test]
fn live_capsules_include_the_scale_applied_to_the_limb() {
    let place = Transform::default().scaled(Vec3::new(2., 3., 1.));
    let shape = Collider::capsule(0.1, 0.6).at(Vec3::UP);
    let (a, b, r) = shape.capsule_at(&place).unwrap();
    assert!((r - 0.2).abs() < 1e-6);
    assert!((a.y - 2.3).abs() < 1e-6 && (b.y - 3.7).abs() < 1e-6);
}

#[test]
fn a_fall_keeps_its_attachment_and_every_bit_of_a_save() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let item = scene.world.spawn("cup");
    scene.world.with(item, Attached { bone: "hand.r".into(), ..Attached::default() });
    scene.world.attach(item, Some(figure)).unwrap();
    scene.world.insert(figure, Feet::default());
    scene.animate(&figures);
    let blow = Blow { at: Vec3::UP * 1.35, way: Vec3::RIGHT * 24. };
    begin(&mut scene.world, &figures, figure, blow).unwrap();
    let mut pending = scene.reload();
    scene.tick(&figures);
    pending.tick(&figures);
    assert_eq!(state_hash(&pending), state_hash(&scene));
    let world = &scene.world;
    assert!(world.get::<Animator>(figure).unwrap().has_fired("limp"));
    assert_eq!(world.get::<Character>(figure).unwrap().velocity, Vec3::ZERO);
    assert!(!world.get::<Collider>(figure).unwrap().sensor);
    let doll = world.get::<Doll>(figure).unwrap();
    assert!(doll.limbs.iter().all(|&e| world.parent(e).is_none()));
    assert_eq!(world.all::<Limb>().count(), doll.limbs.len());
    assert_eq!(doll.limbs.len(), figures.doll_plan("mannequin", "move").unwrap().limbs.len());
    for _ in 1..20 {
        scene.tick(&figures);
    }
    let mut copy = scene.reload();
    let mut lies = 0;
    for tick in 21..=365 {
        scene.tick(&figures);
        copy.tick(&figures);
        let animator = scene.world.get::<Animator>(figure).unwrap();
        assert!(!animator.has_fired("limp"));
        if animator.has_fired("lies") {
            lies += 1;
            assert!(tick <= 360)
        }
        let held = scene.world.global(item).origin;
        let hand = figures.bone(&scene.world, figure, "hand.r").unwrap().origin;
        assert!(held.distance_to(hand) < 1e-4, "{tick}");
        if tick % 20 == 0 {
            assert_eq!(state_hash(&copy), state_hash(&scene), "{tick}")
        }
    }
    assert_eq!(lies, 1);
    assert_eq!(save(&copy), save(&scene));
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.limbs.iter().all(|&e| scene.solver.is_asleep(e)));
    scene.solver.hit(doll.limbs[0], Vec3::UP * 140.);
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Falling);
    assert!(doll.limbs.iter().any(|&e| !scene.solver.is_asleep(e)));
}

#[test]
fn a_light_part_can_spin_without_waking_the_whole_figure() {
    let mut world = World::new();
    let trunk = world.spawn("trunk");
    let hand = world.spawn("hand");
    world.with(trunk, Body { mass: 69., ..Body::dynamic() });
    world.with(hand, Body { mass: 1., spin: Vec3::UP * 10f64.to_degrees(), ..Body::dynamic() });
    let doll = Doll { limbs: vec![trunk, hand], ..Doll::default() };
    // Every limb must be slow for a fall to settle. After that, a small
    // contact needs to move the whole chain to start another fall.
    assert!(!slow(&world, &doll, SLOW));
    assert!(nudged(&world, &doll));
    world.get_mut::<Body>(trunk).unwrap().velocity = Vec3::UP;
    assert!(!nudged(&world, &doll));
}

#[test]
fn a_blow_to_the_lightest_sleeping_limb_starts_a_new_fall() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..365 {
        scene.tick(&figures);
    }
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.limbs.iter().all(|&e| scene.solver.is_asleep(e)));
    let mass = |entity| scene.world.get::<Body>(entity).unwrap().mass;
    let &small = doll.limbs.iter().min_by(|&&a, &&b| mass(a).total_cmp(&mass(b))).unwrap();
    assert!(mass(small) < mass(doll.limbs[0]));
    scene.solver.hit(small, Vec3::UP * 60.);
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Falling);
    assert!(!scene.solver.is_asleep(small));
    assert!(doll.limbs.iter().any(|&e| e != small && !scene.solver.is_asleep(e)));
    let joint = doll.limbs[1];
    // The renewed fall gets a fresh deadline but the original pull stays off.
    scene.tick(&figures);
    let JointKind::Limb { tone, .. } = scene.world.get::<Joint>(joint).unwrap().kind else { unreachable!() };
    assert_eq!(tone, [0., 2.4]);
}

#[test]
fn carrying_something_when_animation_runs_before_the_solver() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let cup = scene.world.spawn("cup");
    animation::attach_to_bone(&mut scene.world, cup, figure, "hand.r").unwrap();
    scene.animate(&figures);
    begin(&mut scene.world, &figures, figure, Blow { at: Vec3::UP, way: Vec3::RIGHT * 20. }).unwrap();
    for tick in 1..=12 {
        scene.animate(&figures);
        step(&mut scene.world, &mut scene.solver, &figures, true, tick);
        let hand = figures.bone(&scene.world, figure, "hand.r").unwrap().origin;
        assert!(scene.world.global(cup).origin.distance_to(hand) < 1e-4, "{tick}");
    }
}

#[test]
fn removing_a_falling_figure_leaves_no_bodies_or_joints() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..12 {
        scene.tick(&figures);
    }
    let limbs = scene.world.get::<Doll>(figure).unwrap().limbs.clone();
    scene.world.despawn(figure);
    let next = scene.world.spawn_unnamed();
    assert_eq!(next.index(), figure.index());
    scene.tick(&figures);
    assert!(scene.world.contains(next));
    assert!(scene.world.first::<Limb>().is_none());
    assert!(scene.world.first::<Body>().is_none());
    assert!(scene.world.first::<Joint>().is_none());
    assert!(limbs.iter().all(|&e| !scene.world.contains(e) && scene.solver.mass(e) == 0.));
    let mut copy = scene.reload();
    copy.tick(&figures);
    scene.tick(&figures);
    assert_eq!(state_hash(&copy), state_hash(&scene));
}

#[test]
fn giving_up_the_figure_restores_the_original_sensor_setting() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    for sensor in [true, false] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        scene.world.get_mut::<Collider>(figure).unwrap().sensor = sensor;
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Collider>(figure).unwrap().sensor, sensor);
        scene.world.remove::<Animator>(figure);
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Collider>(figure).unwrap().sensor, sensor);
        assert!(!scene.world.has::<Doll>(figure));
        assert!(scene.world.first::<Limb>().is_none());
    }
}

#[test]
fn the_character_above_a_removed_figure_can_walk_again() {
    let figures = ready("move", "[states.stand]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let carrier = scene.figure("move");
    let animator = scene.world.remove::<Animator>(carrier).unwrap();
    let figure = scene.world.spawn("figure");
    scene.world.with(figure, animator).with(figure, Transform::default());
    scene.world.attach(figure, Some(carrier)).unwrap();
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..4 {
        scene.tick(&figures);
        assert!(controls(&scene.world, carrier));
        assert_eq!(scene.world.get::<Character>(carrier).unwrap().velocity, Vec3::ZERO);
    }
    let mut scene = scene.reload();
    scene.world.despawn(figure);
    scene.tick(&figures);
    assert!(!controls(&scene.world, carrier));
    assert!(!scene.world.get::<Collider>(carrier).unwrap().sensor);
    assert!(scene.world.has::<Character>(carrier));
    assert!(scene.world.first::<Limb>().is_none());
}

#[test]
fn cold_physics_matches_the_original_pending_and_moving_save() {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    std::fs::write(graphs.join("move.toml"), "[doll]\ntone = 60\n[states.drop]\nclip = 'fall'\nlimp = 0.04").unwrap();
    let open = || crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
    let mut live = open();
    // Tick two normally asks for a blow. Enter the timed state with a later tick.
    live.tick = Tick(2);
    for _ in 0..3 {
        live.step();
    }
    let (figure, doll) = live.state.game.world.first::<Doll>().unwrap();
    assert!(doll.start.is_some());
    for ticks in [20, 12] {
        let mut cold = open();
        cold.tick = live.tick;
        cold.state.game = live.state.game.reload();
        cold.state.base.library = Library::new(folder.path().into());
        assert!(!cold.state.base.library.figures().has_doll_plans());
        for _ in 0..ticks {
            live.step();
            cold.step();
            assert_eq!(state_hash(&cold.state.game), state_hash(&live.state.game), "tick {:?}", live.tick);
        }
        assert!(live.state.game.world.get::<Doll>(figure).unwrap().physical());
        assert_eq!(save(&cold.state.game), save(&live.state.game));
    }
}

#[test]
fn a_staying_state_can_take_the_fallback() {
    let figures = ready(
        "move",
        "start = 'drop'\n[states.drop]\nclip = 'fall'\nstays = true\nlimp = 0.05\n[states.die]\nclip = 'idle'\n[doll]\nlimit = 0",
    );
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    for _ in 0..3 {
        scene.animate(&figures);
    }
    assert!(!scene.world.has::<Doll>(figure));
    let animator = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(animator.state, "die");
    assert!(!animator.down);
}

#[test]
fn a_second_body_cannot_carry_a_falling_figure() {
    let figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.world.remove::<Character>(figure);
    scene.world.insert(figure, Body { velocity: Vec3::UP, ..Body::dynamic() });
    let before = state_hash(&scene);
    let fault = begin(&mut scene.world, &figures, figure, Blow::default()).unwrap_err();
    assert!(fault.cause.contains("body") && fault.fix.contains("character"));
    assert_eq!(state_hash(&scene), before);
}

#[test]
fn losing_a_limb_or_changing_the_plan_releases_the_whole_figure() {
    let mut figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]");
    figures
        .add_graph("other", "other.toml", "[states.wait]\nclip = 'idle'\n[doll]\nleave_out = ['upper_arm.l']")
        .unwrap();
    load(&Library::new(Default::default()), &mut figures, "mannequin", "other");
    for fault in ["hip", "component", "joint", "graph", "stream", "empty", "tag"] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        scene.animate(&figures);
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        scene.tick(&figures);
        let world = &mut scene.world;
        let limbs = world.get::<Doll>(figure).unwrap().limbs.clone();
        match fault {
            "hip" => {
                world.despawn(limbs[0]);
            }
            "component" => {
                world.remove::<Body>(limbs[1]);
            }
            "joint" => {
                world.remove::<Joint>(limbs[1]);
            }
            "graph" => {
                world.get_mut::<Animator>(figure).unwrap().graph = "other".into();
            }
            "stream" => {
                let old = world.remove::<Doll>(figure).unwrap();
                step(world, &mut scene.solver, &figures, false, 0);
                world.insert(figure, old);
            }
            "empty" => world.get_mut::<Doll>(figure).unwrap().limbs.clear(),
            _ => {
                world.remove::<Limb>(limbs[0]);
            }
        }
        if !matches!(fault, "component" | "joint") {
            assert_eq!(figures.pose(world, figure), figures.body_pose(world, figure), "{fault}");
        }
        let unrelated = world.spawn("box");
        scene.tick(&figures);
        let world = &scene.world;
        assert!(!world.has::<Doll>(figure), "{fault}");
        assert!(world.contains(unrelated));
        assert!(world.has::<Character>(figure));
        assert!(!world.get::<Collider>(figure).unwrap().sensor);
        assert!(!world.get::<Animator>(figure).unwrap().down);
        assert!(world.first::<Limb>().is_none());
        assert!(limbs.iter().all(|&e| !world.contains(e) && scene.solver.mass(e) == 0.));
    }
}

#[test]
fn only_the_carriers_own_colliders_are_sensors_during_the_solve() {
    let figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let world = &mut scene.world;
    let sensor = world.spawn("trigger");
    let child = world.spawn("belt");
    let separate = world.spawn("box");
    let tip = world.spawn("handle");
    world.with(sensor, Collider::ball(0.12).sensor());
    world.with(child, Collider::ball(0.25)).with(child, Transform::at(Vec3::UP * 0.3));
    world.with(separate, Body::fixed()).with(separate, Transform::at(Vec3::RIGHT * 3.));
    world.with(tip, Collider::ball(0.25)).with(tip, Transform::at(Vec3::UP));
    for (entity, parent) in [(sensor, figure), (child, sensor), (separate, figure), (tip, separate)] {
        world.attach(entity, Some(parent)).unwrap();
    }
    begin(world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..2 {
        scene.tick(&figures);
        let world = &scene.world;
        for (entity, original) in [(figure, false), (sensor, true), (child, false), (tip, false)] {
            assert_eq!(world.get::<Collider>(entity).unwrap().sensor, original);
        }
        let hits = |filter: Filter, x: f32| scene.solver.ray_all(Vec3::new(x, 3., 0.), Vec3::DOWN, 4., &filter);
        let solid = hits(Filter::all().still(), 0.);
        assert_eq!(solid.first().unwrap().entity, world.find("floor").unwrap());
        assert!(hits(Filter::all().sensors(), 0.).iter().any(|hit| hit.entity == child));
        assert!(hits(Filter::all().still(), 3.).iter().any(|hit| hit.entity == tip));
        assert!(world.global(figure).origin.y.abs() < 1e-4);
    }
    scene.world.remove::<Doll>(figure);
    scene.tick(&figures);
    assert!(scene.world.first::<Limb>().is_none());
    assert!(!scene.world.get::<Animator>(figure).unwrap().down);
    assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
    assert!(!scene.world.get::<Collider>(child).unwrap().sensor);
    assert!(scene.world.get::<Collider>(sensor).unwrap().sensor);
    assert!(scene.solver.ray_all(Vec3::UP * 3., Vec3::DOWN, 4., &Filter::all()).iter().any(|hit| hit.entity == child));
}

fn single() -> animation::Library {
    let mut figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]\nlimit = 1");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(1);
    plan.apart.clear();
    let root = &mut plan.limbs[0];
    root.mass = 1.;
    root.radius = 0.2;
    root.a = Vec3::DOWN * 0.01;
    root.b = Vec3::UP * 0.01;
    figures.add_doll_plan("mannequin", "move", plan);
    figures
}

#[test]
fn the_same_floor_catches_the_carrier_and_its_falling_figure() {
    let figures = single();
    let mut scene = Scene::new();
    let world = &mut scene.world;
    let floor = world.find("floor").unwrap();
    let ground = world.get_mut::<Collider>(floor).unwrap();
    ground.layers = "floor".into();
    ground.hits = "actor".into();
    let carrier = scene.figure("move");
    let world = &mut scene.world;
    let actor = world.get_mut::<Collider>(carrier).unwrap();
    actor.layers = "actor".into();
    actor.hits = "floor".into();
    world.get_mut::<Character>(carrier).unwrap().velocity = Vec3::ZERO;
    let figure = world.spawn("figure");
    let animator = world.remove::<Animator>(carrier).unwrap();
    world.with(figure, animator).with(figure, Transform::default());
    world.attach(figure, Some(carrier)).unwrap();
    for _ in 0..12 {
        scene.solver.step(world);
    }
    assert_eq!(world.get::<Character>(carrier).unwrap().ground, Some(floor));
    begin(world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let hip = scene.world.get::<Doll>(figure).unwrap().limbs[0];
    let mut cold = scene.reload();
    for _ in 0..120 {
        scene.tick(&figures);
        cold.tick(&figures);
    }
    let height = scene.world.global(hip).origin.y;
    assert!((0.15..0.3).contains(&height), "hip at {height}");
    assert!(scene.solver.touching(hip).iter().any(|hit| hit.b == floor && !hit.sensor));
    let part = scene.world.get::<Collider>(hip).unwrap();
    let actor = scene.world.get::<Collider>(carrier).unwrap();
    assert_eq!((&part.layers, &part.hits), (&actor.layers, &actor.hits));
    assert_eq!(save(&scene), save(&cold));
}

#[test]
fn a_ground_ray_respects_both_hips_and_floor_layers_even_after_sleep() {
    let figures = single();
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    let figure = scene.figure("move");
    let world = &mut scene.world;
    world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    world.get_mut::<Animator>(figure).unwrap().pause(1);
    let actor = world.get_mut::<Collider>(figure).unwrap();
    actor.layers = "actor".into();
    actor.hits = "floor".into();
    let floor = world.find("floor").unwrap();
    world.get_mut::<Collider>(floor).unwrap().layers = "floor".into();
    let shelf = world.spawn("shelf");
    let trim = world.spawn("trim");
    let slab = Collider::cuboid(Vec3::new(4., 0.1, 4.));
    world.with(shelf, Transform::at(Vec3::UP * 0.25)).with(shelf, slab.clone().on("floor").hitting("trim"));
    world.with(trim, Transform::at(Vec3::UP * 0.45)).with(trim, slab.on("trim").hitting("actor"));
    begin(world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..70 {
        scene.tick(&figures);
        assert!(scene.world.global(figure).origin.y.abs() < 1e-5);
    }
    let hip = scene.world.get::<Doll>(figure).unwrap().limbs[0];
    let at = scene.world.global(hip).origin;
    assert!(scene.solver.is_asleep(hip));
    assert_eq!(scene.solver.ray(at, Vec3::DOWN, 2., &Filter::all().still()).unwrap().entity, trim);
    for (hits, height) in [("actor", 0.3), ("trim", 0.)] {
        scene.world.get_mut::<Collider>(shelf).unwrap().hits = hits.into();
        let mut cold = scene.reload();
        scene.tick(&figures);
        cold.tick(&single());
        assert_eq!(state_hash(&scene), state_hash(&cold));
        assert!(scene.solver.is_asleep(hip));
        assert!((scene.world.global(figure).origin.y - height).abs() < 1e-5);
    }
}

#[test]
fn an_attached_sensor_follows_the_hip_when_animation_runs_first() {
    check_attached_sensor(true);
}

#[test]
fn an_attached_sensor_follows_the_hip_when_physics_runs_first() {
    check_attached_sensor(false);
}

fn check_attached_sensor(early: bool) {
    let figures = single();
    let bone = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
    let name = &figures.rig("mannequin").unwrap().skeleton.bones[bone].name;
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    let figure = scene.figure("move");
    let world = &mut scene.world;
    world.get_mut::<Transform>(figure).unwrap().position = Vec3::UP * 2.;
    world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    world.get_mut::<Animator>(figure).unwrap().pause(2);
    let item = world.spawn("pouch");
    animation::attach_to_bone(world, item, figure, name).unwrap();
    world.with(item, Collider::ball(0.025).sensor());
    let strap = world.spawn("strap");
    world
        .with(strap, animation::Spans { bone: name.clone(), to: Vec3::RIGHT, ..Default::default() })
        .with(strap, Collider::ball(0.025));
    world.attach(strap, Some(figure)).unwrap();
    scene.animate(&figures);
    let mut scene = transfer(scene, &figures, figure, early);
    let hip = scene.world.get::<Doll>(figure).unwrap().limbs[0];
    let check = |scene: &Scene| {
        for (item, sensor) in [(item, true), (strap, false)] {
            assert_eq!(scene.world.get::<Collider>(item).unwrap().sensor, sensor);
            let at = scene.world.global(item).origin;
            assert!(at.distance_to(scene.world.global(hip).origin) < 1e-4);
            let sees = |point, filter| {
                scene.solver.ray_all(point + Vec3::LEFT, Vec3::RIGHT, 2., &filter).iter().any(|hit| hit.entity == item)
            };
            assert!(sees(at, Filter::all().sensors()), "{} at {at:?}", scene.world.label(item));
            assert!(!sees(at, Filter::all()));
            assert!(!sees(at + Vec3::DOWN * 2., Filter::all().sensors()));
        }
    };
    check(&scene);
    let mut cold = scene.reload();
    check(&cold);
    // A vertical push moves the item even when the carrier stays on the same spot.
    for copy in [&mut scene, &mut cold] {
        copy.solver.hit(hip, Vec3::UP * 12.);
        if early {
            copy.animate(&figures);
        }
        step(&mut copy.world, &mut copy.solver, &figures, early, 11);
        if !early {
            copy.animate(&figures);
        }
        check(copy);
    }
    assert_eq!(save(&scene), save(&cold));
}

#[test]
fn following_a_falling_figure_leaves_other_actors_items_alone() {
    let figures = single();
    for early in [true, false] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        let other = scene.figure("move");
        let world = &mut scene.world;
        world.get_mut::<Transform>(other).unwrap().position.x = 3.;
        let own = world.spawn("bell");
        animation::attach_to_bone(world, own, figure, "hand.r").unwrap();
        world.with(own, Collider::ball(0.02).sensor());
        let item = world.spawn("bow");
        animation::attach_to_bone(world, item, other, "hand.l").unwrap();
        let cord = world.spawn("string");
        world.with(cord, animation::Spans { bone: "hand.r".into(), ..Default::default() });
        world.attach(cord, Some(item)).unwrap();
        begin(world, &figures, figure, Blow::default()).unwrap();
        if early {
            scene.animate(&figures);
        }
        let placed = Transform::at(Vec3::LEFT * 0.3);
        scene.world.insert(item, placed);
        scene.world.insert(cord, placed);
        step(&mut scene.world, &mut scene.solver, &figures, early, 1);
        assert_eq!(scene.world.get::<Transform>(item), Some(&placed));
        assert_eq!(scene.world.get::<Transform>(cord), Some(&placed));
    }
}

fn sleeping(scene: &mut Scene, figures: &animation::Library) -> (Entity, Entity) {
    let figure = scene.figure("move");
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    scene.world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(&mut scene.world, figures, figure, Blow::default()).unwrap();
    for _ in 0..180 {
        scene.tick(figures);
        let doll = scene.world.get::<Doll>(figure).unwrap();
        if doll.phase == DollPhase::Lying {
            assert!(scene.solver.is_asleep(doll.limbs[0]));
            return (figure, doll.limbs[0]);
        }
    }
    panic!("the figure did not settle");
}

#[test]
fn losing_the_floor_or_restoring_gravity_wakes_a_sleeping_figure() {
    let figures = single();
    for floor in [false, true] {
        let mut scene = Scene::new();
        if !floor {
            scene.solver.gravity = Vec3::ZERO;
        }
        let (figure, hip) = sleeping(&mut scene, &figures);
        let height = scene.world.global(hip).origin.y;
        if floor {
            scene.world.despawn(scene.world.find("floor").unwrap());
        } else {
            scene.solver.gravity = Vec3::DOWN * 9.81;
        }
        for _ in 0..10 {
            scene.tick(&figures);
        }
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling, "floor={floor}");
        assert!(scene.world.global(hip).origin.y < height - 0.08);
    }
}

#[test]
fn an_unsupported_sleeping_figure_waits_for_a_free_place() {
    let figures = single();
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    let (figure, hip) = sleeping(&mut scene, &figures);
    let other = scene.figure("move");
    scene.world.get_mut::<Transform>(other).unwrap().position = Vec3::RIGHT * 5.;
    begin(&mut scene.world, &figures, other, Blow::default()).unwrap();
    scene.solver.gravity = Vec3::DOWN * 9.81;
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
    assert!(scene.solver.is_asleep(hip));
    let mut scene = scene.reload();
    scene.world.despawn(other);
    let height = scene.world.global(hip).origin.y;
    for _ in 0..10 {
        scene.tick(&figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling);
    assert!(scene.world.global(hip).origin.y < height - 0.08);
}

#[test]
fn waking_shares_the_fall_budget_and_resets_the_drag_and_deadline() {
    let figures = single();
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    let (figure, hip) = sleeping(&mut scene, &figures);
    assert!(scene.world.get::<Body>(hip).unwrap().damping > 10.);
    let other = scene.figure("move");
    scene.world.get_mut::<Transform>(other).unwrap().position = Vec3::RIGHT * 5.;
    begin(&mut scene.world, &figures, other, Blow::default()).unwrap();
    let was = scene.world.global(hip).origin;
    scene.solver.hit(hip, Vec3::RIGHT * 4.);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(other).unwrap().phase, DollPhase::Falling);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
    assert!(scene.solver.is_asleep(hip));
    let now = scene.world.global(hip).origin;
    assert!(now.x > was.x);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().hips, now);
    assert_eq!(scene.world.global(figure).origin.x, now.x);
    scene.world.despawn(other);
    scene.solver.hit(hip, Vec3::UP * 4.);
    scene.tick(&figures);
    let body = scene.world.get::<Body>(hip).unwrap();
    assert_eq!((body.damping, body.spin_damping), (0.05, 1.));
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!((doll.phase, doll.since, doll.quiet), (DollPhase::Falling, 1, 0));
    for _ in 1..359 {
        scene.tick(&figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
}

#[test]
fn a_lift_carries_the_limbs_once_even_if_it_has_already_moved_the_figure() {
    let figures = single();
    let mut base = Scene::new();
    let lift = base.world.find("floor").unwrap();
    base.world.insert(lift, Body::kinematic());
    let figure = base.figure("move");
    base.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    for _ in 0..15 {
        base.solver.step(&mut base.world);
    }
    let speed = Vec3::new(2., 1., 0.);
    base.world.get_mut::<Body>(lift).unwrap().velocity = speed;
    for _ in 0..20 {
        base.solver.step(&mut base.world);
    }
    let character = base.world.get::<Character>(figure).unwrap();
    assert_eq!(character.ground, Some(lift));
    assert!(character.on_ground && character.velocity.length() < 1e-3);
    base.world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(&mut base.world, &figures, figure, Blow::default()).unwrap();
    for fraction in [0., 0.5, 1.] {
        let mut scene = base.reload();
        let world = &mut scene.world;
        world.get_mut::<Transform>(figure).unwrap().position += speed * (fraction * Tick::DT);
        let start = world.get_mut::<Doll>(figure).unwrap().start.take().unwrap();
        spawn(world, &mut scene.solver, &figures, figure, start, 1).unwrap();
        let hip = world.get::<Doll>(figure).unwrap().limbs[0];
        let body = world.get::<Body>(hip).unwrap();
        assert!(body.velocity.distance_to(speed) < 1e-3, "{fraction}: {:?}", body.velocity);
    }
}

#[test]
fn a_graph_cannot_replace_the_limits_beneath_existing_motors() {
    let graph = |twist: &str| format!("[states.wait]\nclip = 'idle'\n[doll.limits.'upper_arm.l']\ntwist = {twist}");
    let mut figures = ready("move", &graph("[-60, -40]"));
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..20 {
        scene.tick(&figures);
    }
    let original = scene.world.get::<Doll>(figure).unwrap().plan;
    figures.add_graph("move", "move.toml", &graph("[40, 60]")).unwrap();
    load(&Library::new(Default::default()), &mut figures, "mannequin", "move");
    assert_ne!(original, figures.doll_plan("mannequin", "move").unwrap().id);
    scene.tick(&figures);
    assert!(scene.world.first::<Limb>().is_none());
    assert!(!scene.world.has::<Doll>(figure));
    assert!(!scene.world.get::<Animator>(figure).unwrap().down);
}

#[test]
fn restoring_gravity_on_the_last_quiet_tick_cancels_sleep_and_drag() {
    let figures = single();
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    scene.world.despawn(scene.world.find("floor").unwrap());
    let figure = scene.figure("move");
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    scene.world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..59 {
        scene.tick(&figures);
    }
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.quiet, 59);
    let hip = doll.limbs[0];
    scene.solver.gravity = Vec3::DOWN * 9.81;
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!((doll.phase, doll.quiet), (DollPhase::Falling, 0));
    assert!(!scene.solver.is_asleep(hip));
    let body = scene.world.get::<Body>(hip).unwrap();
    assert_eq!((body.damping, body.spin_damping), (0.05, 1.));
    let start = scene.world.global(hip).origin;
    for _ in 0..12 {
        scene.tick(&figures);
    }
    assert!(scene.world.global(hip).origin.y < start.y - 0.1);
}

#[test]
fn the_earliest_sleep_leaves_no_stiffness_for_a_later_wake() {
    let mut figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]\ntone = 60");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.truncate(2);
    plan.limbs[1].swing = 180.;
    plan.limbs[1].twist = [-180., 180.];
    plan.apart = vec![(0, 1)];
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::ZERO;
    let figure = scene.figure("move");
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    scene.world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..60 {
        scene.tick(&figures);
    }
    let doll = scene.world.get::<Doll>(figure).unwrap();
    let limb = doll.limbs[1];
    let tone = |s: &Scene| match s.world.get::<Joint>(limb).unwrap().kind {
        JointKind::Limb { tone, .. } => tone,
        _ => panic!("expected a limb"),
    };
    assert_eq!(doll.phase, DollPhase::Lying);
    assert_eq!(tone(&scene), [0., 2.4]);
    scene.tick(&figures);
    assert!(scene.solver.is_asleep(limb));
    scene.solver.hit(limb, Vec3::RIGHT * 100.);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling);
    assert_eq!(tone(&scene), [0., 2.4]);
}

#[test]
fn sleeping_keeps_the_world_columns_still_and_the_limbs_in_queries() {
    let figures = single();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    for _ in 0..5 {
        scene.tick(&figures);
    }
    let versions = |w: &World| {
        [
            w.version::<Limb>(),
            w.version::<Doll>(),
            w.version::<Character>(),
            w.version::<Collider>(),
            w.version::<Joint>(),
            w.version::<Body>(),
            w.version::<Transform>(),
        ]
    };
    let seen = versions(&scene.world);
    for _ in 0..8 {
        scene.tick(&figures);
        assert_eq!(versions(&scene.world), seen);
        assert!(scene.solver.is_asleep(hip));
        assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
        let from = scene.world.global(hip).origin + Vec3::UP * 3.;
        let hits = |filter| scene.solver.ray_all(from, Vec3::DOWN, 4., &filter);
        assert!(hits(Filter::all()).iter().any(|h| h.entity == hip));
        assert!(!hits(Filter::all()).iter().any(|h| h.entity == figure));
        assert!(hits(Filter::all().sensors()).iter().any(|h| h.entity == figure));
    }
}

#[test]
fn a_cold_restore_sees_the_same_first_wake_and_the_same_changes_to_a_resting_figure() {
    let figures = single();
    let mut base = Scene::new();
    let (figure, hip) = sleeping(&mut base, &figures);
    let floor = base.world.find("floor").unwrap();
    for edit in [
        "impulse",
        "remove",
        "move",
        "gravity",
        "controller",
        "detach",
        "sensor",
        "rename",
        "limb",
        "group",
        "graph",
        "orphan",
        "parent",
        "sync",
    ] {
        let mut live = base.reload();
        for _ in 0..5 {
            live.tick(&figures);
        }
        let mut cold = live.reload();
        let fresh = single();
        for scene in [&mut live, &mut cold] {
            let world = &mut scene.world;
            match edit {
                "impulse" => scene.solver.hit(hip, Vec3::UP * 6.),
                "remove" => {
                    world.despawn(floor);
                }
                "move" => world.get_mut::<Transform>(floor).unwrap().position += Vec3::DOWN * 4.,
                "gravity" => scene.solver.gravity = Vec3::UP * 9.81,
                "controller" => world.get_mut::<Character>(figure).unwrap().walk = Vec3::RIGHT,
                "detach" => {
                    world.remove::<Character>(figure);
                }
                "sensor" => world.get_mut::<Collider>(figure).unwrap().sensor = true,
                "rename" => {
                    world.rename(floor, "platform");
                }
                "limb" => {
                    world.despawn(hip);
                }
                "group" => world.get_mut::<Body>(hip).unwrap().group = None,
                "graph" => world.get_mut::<Animator>(figure).unwrap().graph = "other".into(),
                "orphan" => {
                    world.remove::<Doll>(figure);
                }
                "parent" => {
                    let parent = world.spawn_unnamed();
                    world.attach(floor, Some(parent)).unwrap();
                }
                _ => scene.solver.sync(world),
            }
        }
        for tick in 1..=8 {
            live.tick(&figures);
            cold.tick(&fresh);
            assert_eq!(state_hash(&live), state_hash(&cold), "{edit} tick {tick}");
            if tick == 1 {
                assert!(save(&live) == save(&cold), "{edit}");
            }
        }
        match edit {
            "impulse" | "remove" | "move" | "gravity" => {
                assert_eq!(live.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling, "{edit}");
            }
            "limb" | "group" | "graph" | "orphan" => {
                assert!(!live.world.has::<Doll>(figure) && !live.world.contains(hip), "{edit}");
            }
            "controller" => assert_eq!(live.world.get::<Character>(figure).unwrap().walk, Vec3::ZERO),
            "detach" => assert!(!live.world.has::<Character>(figure)),
            "sensor" => assert!(live.world.get::<Collider>(figure).unwrap().sensor),
            _ => {}
        }
    }
}

#[test]
fn an_ordinary_moving_body_can_wake_a_sleeping_figure() {
    let figures = single();
    let mut live = Scene::new();
    let (figure, hip) = sleeping(&mut live, &figures);
    let ball = live.world.spawn("ball");
    let at = live.world.global(hip).origin + Vec3::LEFT * 2.;
    live.world
        .with(ball, Transform::at(at))
        .with(ball, Collider::ball(0.2))
        .with(ball, Body { mass: 10., velocity: Vec3::RIGHT * 8., ..Body::dynamic() });
    for _ in 0..5 {
        live.tick(&figures);
    }
    assert!(live.solver.is_asleep(hip));
    let parts = live.solver.membership(&live.world);
    let before = live.world.global(ball).origin;
    live.tick(&figures);
    assert_ne!(live.world.global(ball).origin, before);
    assert_eq!(live.solver.membership(&live.world), parts);
    let mut cold = live.reload();
    let other = single();
    let mut woke = false;
    for _ in 0..24 {
        live.tick(&figures);
        cold.tick(&other);
        assert_eq!(state_hash(&live), state_hash(&cold));
        woke |= live.world.get::<Doll>(figure).unwrap().phase == DollPhase::Falling;
    }
    assert!(woke);
}

#[test]
fn removing_the_last_doll_still_loads_the_walk_rule_for_its_carrier() {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    std::fs::write(graphs.join("move.toml"), "[states.drop]\nclip = 'fall'\nwalk = 0\n[doll]").unwrap();
    let open = || crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
    let mut live = open();
    for _ in 0..20 {
        live.step();
    }
    let (figure, _) = live.state.game.world.first::<Doll>().unwrap();
    let mut cold = open();
    cold.tick = live.tick;
    cold.state.game = live.state.game.reload();
    cold.state.base.library = Library::new(folder.path().into());
    for scene in [&mut live, &mut cold] {
        let world = &mut scene.state.game.world;
        world.remove::<Doll>(figure);
        let character = world.get_mut::<Character>(figure).unwrap();
        character.gravity_scale = 0.;
        character.walk = Vec3::RIGHT * 2.;
        scene.step();
        assert!(scene.state.game.world.first::<Limb>().is_none());
    }
    assert_eq!(state_hash(&live.state.game), state_hash(&cold.state.game));
    assert!(save(&live.state.game) == save(&cold.state.game));
}

#[test]
fn a_forgotten_floor_model_wakes_the_same_limbs_after_reload() {
    let figures = single();
    let mut live = Scene::new();
    let floor = live.world.find("floor").unwrap();
    let points = [(-10., -10.), (0., 10.), (10., -10.)];
    live.solver.add_model("ground", points.map(|(x, z)| Vec3::new(x, 0., z)).into(), vec![[0, 1, 2]]);
    live.world.with(floor, Transform::default()).with(floor, Collider::model("ground"));
    let (figure, hip) = sleeping(&mut live, &figures);
    for _ in 0..5 {
        live.tick(&figures);
    }
    let mut cold = live.reload();
    for scene in [&mut live, &mut cold] {
        scene.solver.keep_models(|_| false);
        step(&mut scene.world, &mut scene.solver, &figures, false, 0);
    }
    assert_eq!(state_hash(&live), state_hash(&cold));
    assert!(save(&live) == save(&cold));
    assert!(!live.solver.problems().is_empty());
    assert!(!live.solver.is_asleep(hip));
    assert_eq!(live.world.get::<Doll>(figure).unwrap().phase, DollPhase::Falling);
}

#[test]
fn a_physical_limb_must_remain_a_dynamic_body_at_the_top_of_the_world() {
    let figures = single();
    for sleep in [true, false] {
        for edit in ["parent", "kinematic", "character"] {
            let mut scene = Scene::new();
            let parent = scene.world.spawn("other");
            scene.world.insert(parent, Transform::at(Vec3::RIGHT * 5.));
            let (figure, hip) = if sleep {
                let pair = sleeping(&mut scene, &figures);
                for _ in 0..5 {
                    scene.tick(&figures);
                }
                pair
            } else {
                let figure = scene.figure("move");
                begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
                scene.tick(&figures);
                (figure, scene.world.get::<Doll>(figure).unwrap().limbs[0])
            };
            match edit {
                "parent" => scene.world.attach(hip, Some(parent)).unwrap(),
                "kinematic" => scene.world.get_mut::<Body>(hip).unwrap().kind = crate::physics::BodyKind::Kinematic,
                _ => {
                    scene.world.insert(hip, Character::default());
                }
            }
            scene.tick(&figures);
            assert!(!scene.world.has::<Doll>(figure), "{edit} sleep {sleep}");
            assert!(!scene.world.contains(hip));
            assert!(scene.world.contains(parent));
            assert!(!scene.world.get::<Animator>(figure).unwrap().down);
        }
    }
}

#[test]
fn an_edited_sleeping_carrier_returns_to_the_ground_below_the_hips() {
    let figures = single();
    for above in [false, true] {
        for offset in [Vec3::RIGHT * 5., Vec3::UP] {
            let mut scene = Scene::new();
            let (figure, hip) = sleeping(&mut scene, &figures);
            let edit = if above {
                let parent = scene.world.spawn("parent");
                scene.world.insert(parent, Transform::default());
                scene.world.attach(figure, Some(parent)).unwrap();
                parent
            } else {
                figure
            };
            for _ in 0..5 {
                scene.tick(&figures);
            }
            let before = scene.world.global(figure).origin;
            let hips = scene.world.global(hip).origin;
            scene.world.get_mut::<Transform>(edit).unwrap().position += offset;
            let mut cold = scene.reload();
            scene.tick(&figures);
            cold.tick(&single());
            assert_eq!(state_hash(&scene), state_hash(&cold));
            assert_eq!(scene.world.global(hip).origin, hips);
            assert!(scene.world.global(figure).origin.distance_to(before) < 1e-5, "{offset:?} parent {above}");
            assert!(scene.solver.is_asleep(hip));
            let hits = scene.solver.ray_all(before + Vec3::UP * 3., Vec3::DOWN, 4., &Filter::all().sensors());
            assert!(hits.iter().any(|hit| hit.entity == figure));
        }
    }
}

#[test]
fn the_fall_limit_does_not_unlock_a_death_already_playing() {
    let figures = ready(
        "move",
        "start = 'die'\n[states.die]\nclip = 'fall'\nstays = true\nlimp = 0.05\n[states.idle]\nclip = 'idle'\n[doll]\nlimit = 0",
    );
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    for _ in 0..3 {
        scene.animate(&figures);
    }
    assert!(!scene.world.has::<Doll>(figure));
    let animator = scene.world.get_mut::<Animator>(figure).unwrap();
    let playing = animator.current().unwrap().clone();
    assert!(playing.time >= 0.05);
    animator.play("idle", 0.);
    assert!(animator.down);
    assert_eq!(animator.current(), Some(&playing));
    assert_eq!(animator.state, "die");
}

fn transfer(mut scene: Scene, figures: &animation::Library, figure: Entity, early: bool) -> Scene {
    begin(&mut scene.world, figures, figure, Blow::default()).unwrap();
    if early {
        super::super::space::tell(&mut scene.world, figures);
        scene.animate(figures);
    }
    step(&mut scene.world, &mut scene.solver, figures, early, 10);
    if !early {
        super::super::space::tell(&mut scene.world, figures);
        scene.animate(figures);
    }
    assert!(scene.world.get::<Animator>(figure).unwrap().has_fired("limp"));
    scene
}

#[test]
fn a_paused_handover_keeps_the_weight_but_refreshes_the_other_hand() {
    let figures = ready("move", "[states.go]\nclip = 'walk'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let bar = scene.world.spawn("bar");
    animation::attach_to_bone(&mut scene.world, bar, figure, "hand.r").unwrap();
    let grip = scene.world.get_mut::<Attached>(bar).unwrap();
    grip.second = "hand.l".into();
    grip.second_at = Vec3::LEFT * 0.35;
    for _ in 0..9 {
        scene.animate(&figures);
    }
    let animator = scene.world.get::<Animator>(figure).unwrap();
    let weight = animator.grips["hand.l"].now;
    let playing = animator.current().unwrap().clone();
    assert!(weight > 0.99);
    let at = Vec3::new(-0.12, 0.15, -0.27);
    scene.world.get_mut::<Attached>(bar).unwrap().second_at = at;
    for pause in [1, 4] {
        scene.world.get_mut::<Animator>(figure).unwrap().pause(pause);
        let early = transfer(scene.clone(), &figures, figure, true);
        let late = transfer(scene.clone(), &figures, figure, false);
        for copy in [&early, &late] {
            let animator = copy.world.get::<Animator>(figure).unwrap();
            assert_eq!(animator.current(), Some(&playing));
            assert_eq!(animator.paused, (pause - 1).max(1));
            let grip = &animator.grips["hand.l"];
            assert_eq!((grip.now, grip.at), (weight, at));
        }
        for &limb in &early.world.get::<Doll>(figure).unwrap().limbs {
            let motion = |world: &World| {
                let body = world.get::<Body>(limb).unwrap();
                (*world.get::<Transform>(limb).unwrap(), body.velocity, body.spin)
            };
            assert_eq!(motion(&early.world), motion(&late.world), "pause {pause}, limb {limb:?}");
        }
    }
}

#[test]
fn bones_left_out_of_the_doll_keep_the_same_sample_as_the_limbs() {
    let graph = "[states.go]\nclip = 'run'\n[doll]\nleave_out = ['upper_arm.l']";
    let figures = ready("move", graph);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let cup = scene.world.spawn("cup");
    animation::attach_to_bone(&mut scene.world, cup, figure, "hand.l").unwrap();
    for _ in 0..9 {
        scene.animate(&figures);
    }
    let before = scene.world.get::<Animator>(figure).unwrap().current().unwrap().time;
    let mut early = transfer(scene.clone(), &figures, figure, true);
    let mut late = transfer(scene, &figures, figure, false);
    let expected = early.world.get::<Animator>(figure).unwrap().current().unwrap().clone();
    assert!(expected.time > before);
    for tick in 0..4 {
        let hand = |scene: &Scene| figures.bone(&scene.world, figure, "hand.l").unwrap();
        assert_eq!(hand(&early), hand(&late), "tick {tick}");
        for scene in [&mut early, &mut late] {
            assert_eq!(scene.world.get::<Animator>(figure).unwrap().current(), Some(&expected));
            assert!(scene.world.global(cup).origin.distance_to(hand(scene).origin) < 1e-4);
            scene.tick(&figures);
        }
    }
    let mut cold = late.reload();
    cold.tick(&ready("move", graph));
    late.tick(&figures);
    assert_eq!(save(&late), save(&cold));
}

#[test]
fn a_falling_carrier_is_already_a_sensor_at_the_new_hips() {
    let figures = single();
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::RIGHT * 60.;
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..3 {
        let before = scene.world.global(figure).origin;
        scene.tick(&figures);
        let here = scene.world.global(figure).origin;
        assert!(here.x > before.x + 0.9);
        let sees = |point, filter| {
            scene.solver.ray_all(point + Vec3::UP * 3., Vec3::DOWN, 4., &filter).iter().any(|hit| hit.entity == figure)
        };
        assert!(sees(here, Filter::all().sensors()));
        assert!(!sees(before, Filter::all().sensors()));
        assert!(!sees(here, Filter::all()));
        assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
    }
}

#[test]
fn the_ground_can_move_below_a_sleeper_without_touching_it() {
    let figures = single();
    let mut live = Scene::new();
    live.solver.gravity = Vec3::ZERO;
    let (figure, hip) = sleeping(&mut live, &figures);
    let at = live.world.global(hip).origin;
    let platform = live.world.spawn("platform");
    live.world
        .with(platform, Transform::at(Vec3::new(at.x - 1.5, 0.25, at.z)))
        .with(platform, Collider::cuboid(Vec3::new(0.9, 0.1, 1.)))
        .with(platform, Body { velocity: Vec3::RIGHT * 6., ..Body::kinematic() });
    for _ in 0..12 {
        live.tick(&figures);
    }
    assert!((ground_below(&live.solver, hip, at).y - 0.3).abs() < 1e-5);
    let mut cold = live.reload();
    let fresh = single();
    for tick in 1..=12 {
        live.tick(&figures);
        cold.tick(&fresh);
        assert_eq!(state_hash(&live), state_hash(&cold), "tick {tick}");
        assert!(live.solver.is_asleep(hip));
        assert_eq!(live.world.global(hip).origin, at);
        let here = live.world.global(figure).origin;
        assert_eq!(here, ground_below(&live.solver, hip, at));
        if tick == 1 || tick == 12 {
            assert!((here.y - if tick == 1 { 0.3 } else { 0. }).abs() < 1e-5);
        }
    }
}

#[test]
fn stopping_the_character_preserves_the_weight_of_an_omitted_arm() {
    let graph = "[parameters]\nspeed = 0.0\nturning = 'told'\n\
        [states.stand]\nclip = 'idle'\n[states.swing]\nclip = 'run'\nlayer = 'arm'\n\
        [layers.arm]\nmask = 'upper_arm.l'\nstart = 'swing'\nweight = 'speed'\n\
        [doll]\nleave_out = ['upper_arm.l']";
    let figures = ready("move", graph);
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    for _ in 0..9 {
        super::super::space::tell(&mut scene.world, &figures);
        scene.animate(&figures);
    }
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::RIGHT;
    scene.world.get_mut::<Transform>(figure).unwrap().rotation = Quat::from_axis_angle(Vec3::UP, 0.2);
    for pause in [0, 1] {
        scene.world.get_mut::<Animator>(figure).unwrap().pause(pause);
        let early = transfer(scene.clone(), &figures, figure, true);
        let mut late = transfer(scene.clone(), &figures, figure, false);
        let a = early.world.get::<Animator>(figure).unwrap();
        let b = late.world.get::<Animator>(figure).unwrap();
        assert_eq!(a.layers, b.layers);
        assert_eq!(a.heading, b.heading);
        assert_eq!(a.parameters, b.parameters);
        let held = if pause == 0 { 1.0 } else { 0.75 };
        assert_eq!(a.parameters["speed"], animation::Parameter::from(held));
        let hand = |scene: &Scene| figures.bone(&scene.world, figure, "hand.l").unwrap();
        assert_eq!(hand(&early), hand(&late));
        super::super::space::tell(&mut late.world, &figures);
        assert_eq!(hand(&early), hand(&late));
    }
}

#[test]
fn a_sleeping_carrier_sees_new_removed_and_replaced_scenery() {
    let figures = single();
    let mut live = Scene::new();
    live.solver.gravity = Vec3::ZERO;
    let (figure, hip) = sleeping(&mut live, &figures);
    let at = live.world.global(hip).origin;
    let platform = live.world.spawn("platform");
    let surface = |solver: &mut Physics, height| {
        let points = [(-2., -2.), (0., 2.), (2., -2.)].map(|(x, z)| Vec3::new(x, height, z));
        solver.add_model("shelf", points.into(), vec![[0, 1, 2]]);
    };
    for (change, height) in
        [("add", 0.2), ("replace", 0.3), ("move", 0.4), ("sensor", 0.), ("solid", 0.4), ("remove", 0.)]
    {
        for _ in 0..5 {
            live.tick(&figures);
        }
        match change {
            "add" => {
                surface(&mut live.solver, 0.2);
                live.world.with(platform, Transform::default()).with(platform, Collider::model("shelf"));
            }
            "replace" => surface(&mut live.solver, 0.3),
            "move" => live.world.get_mut::<Transform>(platform).unwrap().position.y += 0.1,
            "remove" => {
                live.world.despawn(platform);
            }
            _ => live.world.get_mut::<Collider>(platform).unwrap().sensor = change == "sensor",
        }
        let mut cold = live.reload();
        live.tick(&figures);
        cold.tick(&single());
        assert_eq!(state_hash(&live), state_hash(&cold), "{change}");
        assert!(live.solver.is_asleep(hip));
        assert_eq!(live.world.global(hip).origin, at);
        assert!((live.world.global(figure).origin.y - height).abs() < 1e-5, "{change}");
    }
}

#[test]
fn a_private_clip_sample_does_not_publish_motion_or_events() {
    let figures = ready("move", "[states.go]\nclip = 'run'\n[clips.run]\nevents = { mark = 0.025 }\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.animate(&figures);
    let mut explicit = scene.clone();
    explicit.animate(&figures);
    let expected = explicit.world.get::<Animator>(figure).unwrap();
    assert!(expected.has_fired("mark"));
    let own = scene.world.get_mut::<Animator>(figure).unwrap();
    own.fired.push("previous".into());
    own.moved = Vec3::RIGHT;
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    step(&mut scene.world, &mut scene.solver, &figures, false, 2);
    let paused = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(paused.current(), expected.current());
    assert_eq!(paused.fired, ["previous"]);
    assert_eq!(paused.moved, Vec3::RIGHT);
    scene.animate(&figures);
    let paused = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(paused.fired, ["limp"]);
    assert_eq!(paused.moved, Vec3::ZERO);
    assert_eq!(paused.current(), expected.current());
}
