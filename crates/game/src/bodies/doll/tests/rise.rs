use super::super::rise::{request_rise, standing};
use super::*;

// The actual rise fixtures are just renamed standing samples. One physical
// link is enough to exercise clearance, ownership and the two step orders.
fn stander() -> animation::Library {
    let mut figures = single();
    let plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    let mut mesh = animation::mannequin().clone();
    let mut clip = mesh.animations.iter().find(|a| a.name == "idle").unwrap().clone();
    clip.name = "rise".into();
    mesh.animations.push(clip);
    figures.add("mannequin", &mesh);
    figures.add_doll_plan("mannequin", "move", plan);
    figures
}

#[test]
fn asking_to_rise_with_a_blow_waits_until_the_fall_is_over() {
    let figures = stander();
    for early in [false, true] {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        request_rise(&mut scene.world, &figures, figure).unwrap();
        let mut events = Vec::new();
        let mut rising = false;
        for tick in 1..=900 {
            if early {
                scene.animate(&figures);
                step(&mut scene.world, &mut scene.solver, &figures, true, tick);
            } else {
                scene.tick(&figures);
            }
            let animator = scene.world.get::<Animator>(figure).unwrap();
            events.extend(
                animator.fired.iter().filter(|name| matches!(name.as_str(), "limp" | "lies" | "rose")).cloned(),
            );
            let Some(doll) = scene.world.get::<Doll>(figure) else { break };
            if doll.phase == DollPhase::Rising {
                rising = true;
                assert_eq!(doll.clip, "rise");
                assert!(doll.limbs.is_empty() && !doll.kept.is_empty());
                assert!(scene.world.first::<Limb>().is_none());
                assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
            }
            request_rise(&mut scene.world, &figures, figure).unwrap();
        }
        assert!(rising, "{:?}", scene.world.get::<Doll>(figure));
        assert_eq!(events, ["limp", "lies", "rose"]);
        assert!(!scene.world.has::<Doll>(figure));
        scene.tick(&figures);
        assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
}

#[test]
fn a_ceiling_keeps_the_figure_down_and_tries_again_after_thirty_steps() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    let ceiling = scene.world.spawn("beam");
    scene.world.with(ceiling, Transform::at(Vec3::UP * 1.5)).with(ceiling, Collider::cuboid(Vec3::new(10., 0.25, 10.)));
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.problem.contains("beam"), "{}", doll.problem);
    assert!(scene.solver.is_asleep(hip));
    scene.world.despawn(ceiling);
    for _ in 1..30 {
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
    }
    let mut cold = scene.reload();
    let other = stander();
    let mut stages = Vec::new();
    for _ in 0..500 {
        scene.tick(&figures);
        cold.tick(&other);
        assert_eq!(state_hash(&scene), state_hash(&cold));
        let Some(doll) = scene.world.get::<Doll>(figure) else { break };
        assert!(doll.problem.is_empty());
        if stages.last() != Some(&doll.phase) {
            stages.push(doll.phase);
            cold = scene.reload();
        }
    }
    assert_eq!(stages, [DollPhase::Rising]);
    assert!(!scene.world.contains(hip));
    assert!(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    assert!(save(&scene) == save(&cold));
}

#[test]
fn two_figures_need_room_for_both_standing_colliders() {
    let figures = stander();
    let mut scene = Scene::new();
    let (first, first_hip) = sleeping(&mut scene, &figures);
    let second = scene.figure("move");
    let world = &mut scene.world;
    world.rename(first, "first");
    world.rename(second, "second");
    // A standing capsule is 0.3 m wide on each side, a hip only 0.2.
    // Either can stand beside the other hip, but the capsules overlap.
    world.get_mut::<Transform>(second).unwrap().position.x = world.global(first_hip).origin.x + 0.55;
    world.get_mut::<Character>(second).unwrap().velocity = Vec3::ZERO;
    world.get_mut::<Animator>(second).unwrap().pause(1);
    begin(world, &figures, second, Blow::default()).unwrap();
    for _ in 0..180 {
        scene.tick(&figures);
        if scene.world.get::<Doll>(second).unwrap().phase == DollPhase::Lying {
            break;
        }
    }
    for figure in [second, first] {
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
        request_rise(&mut scene.world, &figures, figure).unwrap();
    }
    let mut cold = scene.reload();
    scene.tick(&figures);
    cold.tick(&stander());
    assert_eq!(state_hash(&scene), state_hash(&cold));
    let winner = first.min(second);
    let other = first.max(second);
    assert_eq!(scene.world.get::<Doll>(winner).unwrap().phase, DollPhase::Rising);
    let waiting = scene.world.get::<Doll>(other).unwrap();
    assert_eq!(waiting.phase, DollPhase::Lying);
    assert!(waiting.problem.contains(&scene.world.label(winner)), "{}", waiting.problem);
    assert_eq!(waiting.limbs.len(), 1);
    assert!(save(&scene) == save(&cold));
}

#[test]
fn a_sleeping_neighbour_falls_when_its_only_support_gets_up() {
    let figures = stander();
    let mut scene = Scene::new();
    let (lower, base) = sleeping(&mut scene, &figures);
    let upper = scene.figure("move");
    let world = &mut scene.world;
    let floor = world.find("floor").unwrap();
    world.get_mut::<Collider>(floor).unwrap().layers = "floor".into();
    // Use a flat link to support the upper one. The standing actor only
    // hits the floor, so its shape cannot take over from that link.
    world.insert(base, Collider::cuboid(Vec3::new(1.4, 0.4, 1.4)).on("base"));
    world.insert(base, Transform::at(Vec3::UP * 0.2));
    world.get_mut::<Collider>(lower).unwrap().hits = "floor".into();
    world.get_mut::<Collider>(upper).unwrap().layers = "above".into();
    world.get_mut::<Character>(upper).unwrap().velocity = Vec3::ZERO;
    world.get_mut::<Animator>(upper).unwrap().pause(1);
    begin(world, &figures, upper, Blow::default()).unwrap();
    for _ in 0..360 {
        scene.tick(&figures);
        if scene.world.all::<Doll>().all(|(_, doll)| doll.phase == DollPhase::Lying) {
            break;
        }
    }
    let top = scene.world.get::<Doll>(upper).unwrap().limbs[0];
    assert!(scene.solver.is_asleep(base) && scene.solver.is_asleep(top));
    let touching = scene.solver.touching(top);
    let places = [base, top].map(|e| scene.world.global(e).origin);
    assert!(touching.iter().any(|h| h.b == base && !h.sensor), "{places:?} {touching:?}");
    request_rise(&mut scene.world, &figures, lower).unwrap();
    let mut cold = scene.reload();
    let height = scene.world.global(top).origin.y;
    for tick in 0..12 {
        scene.tick(&figures);
        cold.tick(&figures);
        assert_eq!(state_hash(&scene), state_hash(&cold));
        if tick == 0 {
            assert!(!scene.world.contains(base));
            cold = scene.reload();
        }
    }
    assert_eq!(scene.world.get::<Doll>(upper).unwrap().phase, DollPhase::Falling);
    assert!(scene.world.global(top).origin.y < height - 0.08);
    assert!(save(&scene) == save(&cold));
}

#[test]
fn a_missing_clip_leaves_the_limbs_and_an_explicit_way_to_stand() {
    let figures = single();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    let fault = request_rise(&mut scene.world, &figures, figure).unwrap_err();
    assert!(fault.cause.contains("mannequin") && fault.cause.contains("idle"));
    assert!(fault.fix.contains("rise") && fault.fix.contains("stand_up"));
    assert!(scene.world.contains(hip) && scene.solver.is_asleep(hip));
    scene.world.get_mut::<Animator>(figure).unwrap().stand_up("wait", 0.6);
    for _ in 0..100 {
        scene.tick(&figures);
        if !scene.world.has::<Doll>(figure) {
            break;
        }
    }
    assert!(!scene.world.has::<Doll>(figure) && !scene.world.contains(hip));
    assert!(!scene.world.get::<Animator>(figure).unwrap().down);
}

#[test]
fn who_loses_the_floor_falls_and_stands_up_where_it_lands() {
    let figures = stander();
    let mut scene = Scene::new();
    let lower = scene.world.spawn("lower floor");
    scene.world.with(lower, Transform::at(Vec3::DOWN * 4.5)).with(lower, Collider::cuboid(Vec3::new(8., 1., 8.)));
    let (figure, hip) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.world.despawn(scene.world.find("floor").unwrap());
    scene.tick(&figures);
    assert!(scene.world.contains(hip));
    assert_ne!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    for _ in 0..500 {
        if scene.world.get::<Doll>(figure).unwrap().phase != DollPhase::Rising {
            scene.tick(&figures);
        }
    }
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
    assert!((scene.world.global(figure).origin.y() + 4.).abs() < 0.05);
}

#[test]
fn limbs_that_fly_just_above_a_slope_have_no_support() {
    let figures = ready("move", "[states.wait]\nclip = 'idle'\n[doll]");
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    // The solver sees the slope a step ahead of a fast limb, but nothing rests on it yet.
    let slope = Quat::from_axis_angle(Vec3::RIGHT, 30_f64.to_radians());
    let (normal, along) = (slope * Vec3::UP, slope * Vec3::FORWARD);
    let floor = scene.world.find("floor").unwrap();
    let below = Transform { position: normal * -20., rotation: slope, ..Transform::default() };
    scene.world.insert(floor, below);
    scene.solver.gravity = Vec3::DOWN * 0.001;
    scene.tick(&figures);
    let limbs = scene.world.get::<Doll>(figure).unwrap().limbs.clone();
    assert!(limbs.len() > 1);
    let gap = |scene: &Scene| {
        let low = limbs.iter().map(|&limb| {
            let (place, collider) = scene.world.get::<Transform>(limb).zip(scene.world.get::<Collider>(limb)).unwrap();
            let crate::physics::Shape::Capsule { radius, height } = collider.shape else { panic!("no capsule") };
            let end = collider.rotation * Vec3::UP * f64::from(height * 0.5 - radius);
            let ends = [end, -end].map(|end| (place.matrix() * (collider.offset + end)).dot(normal));
            ends[0].min(ends[1]) - f64::from(radius)
        });
        low.fold(f64::INFINITY, f64::min)
    };
    let push = |scene: &mut Scene, velocity: Vec3| {
        for &limb in &limbs {
            let body = scene.world.get_mut::<Body>(limb).unwrap();
            (body.velocity, body.spin) = (velocity, Vec3::ZERO);
        }
    };
    let supported = |scene: &Scene| supported(&scene.solver, scene.world.get::<Doll>(figure).unwrap());
    let top = gap(&scene) - 0.06;
    scene.world.insert(floor, Transform { position: normal * (top - 0.5), ..below });
    push(&mut scene, along * 8.);
    for tick in 0..4 {
        scene.tick(&figures);
        assert!(gap(&scene) - top > 0.02, "{tick} {}", gap(&scene) - top);
        assert!(!supported(&scene), "{tick} {}", gap(&scene) - top);
    }
    push(&mut scene, normal * -2.);
    for _ in 0..12 {
        scene.tick(&figures);
        if supported(&scene) {
            break;
        }
    }
    assert!(supported(&scene) && gap(&scene) - top < 0.02, "{}", gap(&scene) - top);
}

#[test]
fn the_clearance_check_uses_the_standing_height_and_ignores_a_sensor() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    let short = scene.world.get_mut::<Collider>(figure).unwrap();
    short.shape = Collider::capsule(0.3, 1.).shape;
    short.offset.y = 0.5;
    let actor = scene.world.get_mut::<Character>(figure).unwrap();
    actor.crouch = Some(1.);
    actor.tall = Some([1.8, 0.9]);
    let ceiling = scene.world.spawn("ceiling");
    scene.world.with(ceiling, Transform::at(Vec3::UP * 1.5)).with(ceiling, Collider::cuboid(Vec3::new(10., 0.15, 10.)));
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.problem.contains("ceiling"));
    scene.world.get_mut::<Collider>(ceiling).unwrap().sensor = true;
    for _ in 0..31 {
        scene.tick(&figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    scene.tick(&figures);
    let stand = scene.world.get::<Collider>(figure).unwrap();
    assert_eq!(stand.shape, Collider::capsule(0.3, 1.8).shape);
    assert_eq!(stand.offset.y, 0.9);
    let actor = scene.world.get::<Character>(figure).unwrap();
    assert!(actor.crouch.is_none() && actor.tall.is_none());
}

#[test]
fn only_an_obstacle_that_meets_the_actor_can_prevent_a_rise() {
    let figures = stander();
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let world = &mut scene.world;
    world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    let actor = world.get_mut::<Collider>(figure).unwrap();
    actor.layers = "actor".into();
    actor.hits = ["floor", "beam"].into();
    let floor = world.find("floor").unwrap();
    let ground = world.get_mut::<Collider>(floor).unwrap();
    ground.layers = "floor".into();
    ground.hits = "actor".into();
    let trim = world.spawn("trim");
    let beam = world.spawn("beam");
    let slab = Collider::cuboid(Vec3::new(4., 0.05, 4.));
    world.with(trim, Transform::at(Vec3::UP * 1.44)).with(trim, slab.clone().on("trim").hitting("actor"));
    world.with(beam, Transform::at(Vec3::UP * 1.58)).with(beam, slab.on("beam").hitting("!actor"));
    begin(world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..180 {
        scene.tick(&figures);
        if scene.world.get::<Doll>(figure).unwrap().phase == DollPhase::Lying {
            break;
        }
    }
    scene.world.get_mut::<Collider>(beam).unwrap().hits = "actor".into();
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.problem.contains("beam") && !doll.problem.contains("trim"), "{}", doll.problem);
    scene.world.get_mut::<Collider>(beam).unwrap().hits = "!actor".into();
    for _ in 0..30 {
        scene.tick(&figures);
    }
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
}

#[test]
fn a_sensor_on_a_child_figure_follows_the_change_of_carrier_origin() {
    let figures = stander();
    let bone = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
    let name = &figures.rig("mannequin").unwrap().skeleton.bones[bone].name;
    for early in [true, false] {
        let mut scene = Scene::new();
        let carrier = scene.figure("move");
        let world = &mut scene.world;
        world.get_mut::<Character>(carrier).unwrap().velocity = Vec3::ZERO;
        let figure = world.spawn("figure");
        let actor = world.remove::<Animator>(carrier).unwrap();
        world.with(figure, actor).with(figure, Transform::at(Vec3::RIGHT * 0.25));
        world.attach(figure, Some(carrier)).unwrap();
        let belt = world.spawn("belt");
        animation::attach_to_bone(world, belt, figure, name).unwrap();
        world.with(belt, Collider::ball(0.03).sensor());
        begin(world, &figures, figure, Blow::default()).unwrap();
        request_rise(world, &figures, figure).unwrap();
        for tick in 0..300 {
            let before = scene.world.global(carrier).origin;
            if early {
                scene.animate(&figures);
                step(&mut scene.world, &mut scene.solver, &figures, true, tick);
            } else {
                scene.tick(&figures);
            }
            if scene.world.get::<Doll>(figure).is_some_and(|d| d.phase == DollPhase::Rising) {
                let after = scene.world.global(carrier).origin;
                assert!(before.distance_to(after) > 0.2);
                break;
            }
        }
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
        for copy in [&scene, &scene.reload()] {
            let at = figures.bone(&copy.world, figure, name).unwrap().origin;
            assert!(at.distance_to(copy.world.global(belt).origin) < 1e-4);
            assert!(
                copy.solver
                    .ray_all(at + Vec3::UP, Vec3::DOWN, 2., &Filter::all().sensors())
                    .iter()
                    .any(|hit| hit.entity == belt)
            );
        }
    }
}

#[test]
fn a_session_can_get_up_with_its_feet_and_events_in_both_step_orders() {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    // Reuse a short clip with a new name, keeping all GLB chunk lengths.
    let mut source = animation::MANNEQUIN.to_vec();
    let old = br#""wave""#;
    let at = source.windows(old.len()).position(|w| w == old).unwrap();
    source[at + 1..at + 5].copy_from_slice(b"rise");
    std::fs::write(graphs.join("extras.glb"), source).unwrap();
    std::fs::write(
        graphs.join("move.toml"),
        "clips_from = 'animations/extras.glb'\n[states.wait]\nclip = 'idle'\n[doll]",
    )
    .unwrap();
    for early in [false, true] {
        let mut session = crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
        let figure = session.state.game.world.first::<Animator>().unwrap().0;
        session.step();
        session.send(early);
        session.step();
        let mut events = vec![];
        for _ in 0..900 {
            let scene = &session.state.game;
            let animator = scene.world.get::<Animator>(figure).unwrap();
            events.extend(animator.fired.iter().filter(|s| matches!(s.as_str(), "limp" | "lies" | "rose")).cloned());
            if !scene.world.has::<Doll>(figure) {
                break;
            }
            session.send(early);
            session.step();
        }
        assert_eq!(events, ["limp", "lies", "rose"]);
        let world = &session.state.game.world;
        assert!(world.first::<Limb>().is_none() && world.has::<Feet>(figure));
        assert_eq!(world.get::<Animator>(figure).unwrap().state, "wait");
        assert!(!world.get::<Collider>(figure).unwrap().sensor);
    }
}

#[test]
fn returning_to_the_frozen_state_does_not_reuse_its_old_instant_fade() {
    let figures = single();
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    scene.animate(&figures);
    let actor = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(actor.current().unwrap().fade, 0.);
    assert_eq!(actor.state, "wait");
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..240 {
        scene.tick(&figures);
        if scene.world.get::<Doll>(figure).unwrap().phase == DollPhase::Lying {
            break;
        }
    }
    scene.world.get_mut::<Animator>(figure).unwrap().stand_up("wait", 0.6);
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
    let actor = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(actor.current().unwrap().fade, 0.6);
    for _ in 0..35 {
        scene.tick(&figures);
        assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
    scene.tick(&figures);
    assert!(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
}

#[test]
fn a_second_blow_keeps_the_rise_until_the_limbs_take_over() {
    let figures = stander();
    for early in [false, true] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        scene.tick(&figures);
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert_eq!(doll.phase, DollPhase::Rising);
        let kept = doll.kept.clone();
        let pose = figures.pose(&scene.world, figure).unwrap();
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        let pending = scene.world.get::<Doll>(figure).unwrap();
        assert!(pending.start.is_some() && pending.limbs.is_empty());
        assert_eq!(pending.kept, kept);
        assert_eq!(figures.pose(&scene.world, figure).unwrap(), pose);
        let mut cold = scene.reload();
        for subject in [&mut scene, &mut cold] {
            if early {
                subject.animate(&figures);
                step(&mut subject.world, &mut subject.solver, &figures, true, 4);
            } else {
                subject.tick(&figures);
            }
            let doll = subject.world.get::<Doll>(figure).unwrap();
            assert!(doll.start.is_none() && doll.kept.is_empty() && doll.clip.is_empty());
            assert_eq!(doll.phase, DollPhase::Falling);
            assert_eq!(doll.limbs.len(), 1);
            let a = subject.world.get::<Animator>(figure).unwrap();
            assert!(a.has_fired("limp") && !a.has_fired("rose"));
        }
        assert_eq!(state_hash(&scene), state_hash(&cold));
    }
}

#[test]
fn asking_for_an_unavailable_body_never_partly_changes_it() {
    let figures = stander();
    let mut scene = Scene::new();
    let bare = scene.world.spawn("bare");
    let before = state_hash(&scene);
    assert!(request_rise(&mut scene.world, &figures, bare).unwrap_err().cause.contains("bare"));
    assert_eq!(state_hash(&scene), before);
    let figure = scene.figure("move");
    let before = state_hash(&scene);
    assert!(request_rise(&mut scene.world, &figures, figure).is_err());
    assert_eq!(state_hash(&scene), before);
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    scene.world.insert(
        figure,
        Doll { phase: DollPhase::Lying, plan: plan.id, kept: vec![[0., 0., 0., 1.]], ..Default::default() },
    );
    let before = state_hash(&scene);
    assert!(request_rise(&mut scene.world, &figures, figure).is_err());
    assert_eq!(state_hash(&scene), before);
    scene.world.remove::<Doll>(figure);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let hip = scene.world.get::<Doll>(figure).unwrap().limbs[0];
    scene.world.despawn(hip);
    let replacement = scene.world.spawn("replacement");
    let before = state_hash(&scene);
    assert!(request_rise(&mut scene.world, &figures, figure).is_err());
    assert_eq!(state_hash(&scene), before);
    scene.tick(&figures);
    assert!(scene.world.contains(replacement));
    assert!(!scene.world.has::<Doll>(figure));
}

#[test]
fn an_end_of_a_tilted_and_scaled_capsule_touches_the_slope() {
    let figures = stander();
    for tilt in [0_f64, 38.] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        let world = &mut scene.world;
        let slope = Quat::from_axis_angle(Vec3::RIGHT, 15_f64.to_radians());
        let normal = slope * Vec3::UP;
        let floor = world.find("floor").unwrap();
        world.insert(floor, Transform { position: normal * -0.5, rotation: slope, ..Transform::default() });
        world.get_mut::<Transform>(figure).unwrap().scale = Vec3::new(1.5, 0.8, 1.);
        let body = world.get_mut::<Collider>(figure).unwrap();
        body.rotation = Quat::from_axis_angle(Vec3::FORWARD, tilt.to_radians());
        scene.solver.sync(world);
        let doll = world.get::<Doll>(figure).unwrap();
        let frame = figures.rise_frame(world, figure, doll, 0).unwrap();
        let place = standing(world, &scene.solver, figure, doll, &frame).unwrap();
        // Ask the solver itself: twice the gap of a character lower, it is as deep in the slope as it was above it.
        world.insert(figure, place);
        let shape = world.get::<Collider>(figure).unwrap().clone();
        let probe = world.spawn("probe");
        let place = Transform { position: place.position + Vec3::DOWN * 0.02, ..place };
        world.with(probe, place).with(probe, Body::dynamic()).with(probe, shape.on("probe"));
        scene.solver = Physics::new();
        scene.solver.gravity = Vec3::ZERO;
        scene.solver.step(world);
        let touch = scene.solver.touching(probe).into_iter().find(|touch| touch.b == floor).unwrap();
        assert!((f64::from(touch.depth) - 0.01 * normal.y()).abs() < 0.002, "{tilt} {}", touch.depth);
    }
}

#[test]
fn nobody_stands_up_over_an_edge() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    let world = &mut scene.world;
    let deep = world.spawn("deep");
    world.with(deep, Transform::at(Vec3::DOWN * 8.)).with(deep, Collider::cuboid(Vec3::new(20., 1., 20.)));
    // The hips lie on a ledge as wide as they are, and the capsule would stand half a metre beside it.
    let floor = world.find("floor").unwrap();
    world.get_mut::<Collider>(floor).unwrap().shape = Collider::cuboid(Vec3::new(0.5, 1., 0.5)).shape;
    let x = world.global(hip).origin.x;
    world.get_mut::<Transform>(floor).unwrap().position.x = x;
    world.get_mut::<Collider>(figure).unwrap().offset.x = 0.5;
    request_rise(world, &figures, figure).unwrap();
    scene.solver.sync(&mut scene.world);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    let frame = figures.rise_frame(&scene.world, figure, doll, 0).unwrap();
    let fault = standing(&scene.world, &scene.solver, figure, doll, &frame).unwrap_err();
    assert!(fault.cause.contains("no ground"), "{}", fault.cause);
}

#[test]
fn what_the_game_plays_over_a_rise_covers_the_difference_without_a_jump() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    for _ in 0..4 {
        scene.tick(&figures);
    }
    let bone = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
    let skeleton = &figures.rig("mannequin").unwrap().skeleton;
    let hips = |scene: &Scene| {
        let pose = figures.pose(&scene.world, figure).unwrap();
        (scene.world.global(figure) * pose.places(skeleton)[bone]).origin
    };
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    let (first, mut last) = (hips(&scene), hips(&scene));
    scene.world.get_mut::<Animator>(figure).unwrap().play("wait", 0.4);
    let mut rose = 0;
    for _ in 0..40 {
        scene.tick(&figures);
        let now = hips(&scene);
        assert!(now.distance_to(last) < 0.08, "{}", now.distance_to(last));
        last = now;
        rose += usize::from(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
    assert!(first.distance_to(last) > 0.3);
    assert_eq!(rose, 1);
    assert!(!scene.world.has::<Doll>(figure));
}

/// A figure that has just begun to rise, with a way to die.
fn riser(die: &str) -> (animation::Library, Scene, Entity) {
    let mut figures = stander();
    let plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    let graph =
        format!("start = 'wait'\n[states.wait]\nclip = 'idle'\n[states.die]\nclip = 'fall'\n{die}\n[doll]\nlimit = 1");
    figures.add_graph("move", "move.toml", &graph).unwrap();
    figures.add_doll_plan("mannequin", "move", plan);
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    for _ in 0..4 {
        scene.tick(&figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    (figures, scene, figure)
}

#[test]
fn who_dies_over_a_rise_never_rose_and_keeps_nothing_of_it() {
    // Played, played for good, played once, and because another one is falling already.
    for (case, die) in ["", "stays = true", "stays = true", ""].into_iter().enumerate() {
        let (figures, mut scene, figure) = riser(die);
        let animator = scene.world.get_mut::<Animator>(figure).unwrap();
        match case {
            0 | 1 => _ = animator.play("die", 0.3),
            2 => _ = animator.play_once("die", 0.3),
            _ => {
                let other = scene.figure("move");
                scene.world.get_mut::<Transform>(other).unwrap().position = Vec3::new(5., 3., 0.);
                begin(&mut scene.world, &figures, other, Blow::default()).unwrap();
                begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
            }
        }
        assert_eq!(scene.world.get::<Animator>(figure).unwrap().state, "die", "{case}");
        let mut cold = scene.reload();
        for tick in 0..300 {
            scene.tick(&figures);
            cold.tick(&figures);
            assert_eq!(state_hash(&scene), state_hash(&cold), "{case} {tick}");
            let animator = scene.world.get::<Animator>(figure).unwrap();
            assert!(!animator.has_fired("rose"), "{case} {tick}");
            assert_eq!(animator.state, "die", "{case} {tick}");
            if tick == 3 {
                // While the death covers it, the picture still needs the difference.
                cold = scene.reload();
            }
            if tick >= 20 {
                assert!(!scene.world.has::<Doll>(figure), "{case} {tick}");
                assert!(animator.playing.iter().all(|playing| playing.state == "die"), "{case} {tick}");
            }
        }
    }
}

#[test]
fn a_death_that_goes_limp_does_so_over_a_rise_too() {
    let (figures, mut scene, figure) = riser("limp = 0.1");
    scene.world.get_mut::<Animator>(figure).unwrap().play("die", 0.5);
    let mut events = Vec::new();
    for _ in 0..400 {
        scene.tick(&figures);
        let animator = scene.world.get::<Animator>(figure).unwrap();
        events.extend(animator.fired.iter().filter(|name| matches!(name.as_str(), "limp" | "lies" | "rose")).cloned());
    }
    assert_eq!(events, ["limp", "lies"]);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert!(doll.phase == DollPhase::Lying && doll.clip.is_empty() && doll.kept.is_empty());
}

#[test]
fn what_is_played_once_over_a_rise_does_not_go_back_to_it() {
    let (figures, mut scene, figure) = riser("");
    scene.world.get_mut::<Animator>(figure).unwrap().play_once("wave", 0.2);
    let mut rose = 0;
    for tick in 0..600 {
        scene.tick(&figures);
        let animator = scene.world.get::<Animator>(figure).unwrap();
        rose += usize::from(animator.has_fired("rose"));
        assert_ne!(animator.state, "rise", "{tick}");
    }
    assert_eq!((rose, scene.world.get::<Animator>(figure).unwrap().state.as_str()), (1, "wait"));
}

#[test]
fn the_clip_begins_when_the_difference_is_gone_at_any_speed() {
    let figures = stander();
    let mut fades = Vec::new();
    for speed in [1., 0.1, 5.] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        scene.world.get_mut::<Animator>(figure).unwrap().speed = speed;
        request_rise(&mut scene.world, &figures, figure).unwrap();
        for _ in 0..60 {
            if scene.world.get::<Doll>(figure).unwrap().phase != DollPhase::Rising {
                scene.tick(&figures);
            }
        }
        let playing = |scene: &Scene| scene.world.get::<Animator>(figure).unwrap().playing[0].clone();
        fades.push(playing(&scene).fade);
        while playing(&scene).seconds < playing(&scene).fade {
            assert!(playing(&scene).time < 1e-9);
            scene.tick(&figures);
        }
        assert!((0. ..=speed * Tick::DT + 1e-6).contains(&(playing(&scene).time + 1e-9)));
    }
    assert!(fades.iter().all(|fade| *fade == fades[0] && (0.4..=1.6).contains(fade)), "{fades:?}");
}
