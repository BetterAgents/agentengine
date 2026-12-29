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
        let mut gathered = false;
        let mut rising = false;
        for tick in 1..=600 {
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
            if doll.phase == DollPhase::Gathering {
                gathered = true;
                assert_eq!(doll.clip, "rise");
            }
            if doll.phase == DollPhase::Rising {
                rising = true;
                assert!(doll.limbs.is_empty() && !doll.kept.is_empty());
                assert!(scene.world.first::<Limb>().is_none());
                assert!(!scene.world.get::<Collider>(figure).unwrap().sensor);
            }
            request_rise(&mut scene.world, &figures, figure).unwrap();
        }
        assert!(gathered && rising);
        assert_eq!(events, ["limp", "lies", "rose"]);
        assert!(!scene.world.has::<Doll>(figure));
        scene.tick(&figures);
        assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
}

#[test]
fn a_ceiling_keeps_the_figure_down_and_tries_again_after_thirty_steps() {
    ceiling_retry(false);
}

#[test]
fn a_figure_without_a_collider_also_waits_for_the_ceiling_to_clear() {
    ceiling_retry(true);
}

fn ceiling_retry(bare: bool) {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    if bare {
        scene.world.remove::<Character>(figure);
        scene.world.remove::<Collider>(figure);
    }
    let ceiling = scene.world.spawn("beam");
    let height = if bare { 0.8 } else { 1.5 };
    scene
        .world
        .with(ceiling, Transform::at(Vec3::UP * height))
        .with(ceiling, Collider::cuboid(Vec3::new(10., 0.25, 10.)));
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
    for _ in 0..300 {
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
    assert_eq!(stages, [DollPhase::Gathering, DollPhase::Rising]);
    assert!(!scene.world.contains(hip));
    assert_eq!(scene.world.has::<Collider>(figure), !bare);
    assert!(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    assert!(save(&scene) == save(&cold));
}

#[test]
fn a_bare_figure_uses_both_hip_masks_and_skips_its_own_limbs() {
    let figures = stander();
    let mut scene = Scene::new();
    let figure = scene.figure("move");
    let world = &mut scene.world;
    world.remove::<Character>(figure);
    world.remove::<Collider>(figure);
    world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(world, &figures, figure, Blow::default()).unwrap();
    scene.tick(&figures);
    let world = &mut scene.world;
    let hip = world.get::<Doll>(figure).unwrap().limbs[0];
    let body = world.get_mut::<Collider>(hip).unwrap();
    body.layers = "hip".into();
    body.hits = ["floor", "hip", "beam"].into();
    let floor = world.find("floor").unwrap();
    let ground = world.get_mut::<Collider>(floor).unwrap();
    ground.layers = "floor".into();
    ground.hits = "hip".into();
    for _ in 0..180 {
        scene.tick(&figures);
        if scene.world.get::<Doll>(figure).unwrap().phase == DollPhase::Lying {
            break;
        }
    }
    assert!(scene.solver.is_asleep(hip));
    let world = &mut scene.world;
    let trim = world.spawn("trim");
    let beam = world.spawn("beam");
    let slab = Collider::cuboid(Vec3::new(4., 0.04, 4.));
    world.with(trim, Transform::at(Vec3::UP * 0.10)).with(trim, slab.clone().on("trim").hitting("hip"));
    world.with(beam, Transform::at(Vec3::UP * 0.8)).with(beam, slab.on("beam").hitting("!hip"));
    request_rise(world, &figures, figure).unwrap();
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Gathering);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    assert!(scene.world.global(figure).origin.y.abs() < 1e-4);
    assert!(!scene.world.contains(hip) && !scene.world.has::<Collider>(figure));
}

#[test]
fn the_lower_cap_touches_the_slope_at_its_scaled_radius() {
    let figures = stander();
    for bare in [true, false] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        let world = &mut scene.world;
        if bare {
            world.remove::<Character>(figure);
            world.remove::<Collider>(figure);
        } else {
            world.get_mut::<Transform>(figure).unwrap().scale = Vec3::new(1.5, 0.8, 1.);
        }
        let slope = Quat::from_axis_angle(Vec3::RIGHT, 15_f64.to_radians());
        let normal = slope * Vec3::UP;
        let floor = world.find("floor").unwrap();
        world.insert(floor, Transform { position: normal * -0.5, rotation: slope, ..Transform::default() });
        scene.solver.sync(world);
        let doll = world.get::<Doll>(figure).unwrap();
        let frame = figures.rise_frame(world, figure, doll, 0, false).unwrap();
        let (place, restore) = standing(world, &scene.solver, &figures, figure, doll, &frame).unwrap();
        let (offset, radius) = if bare {
            let at = world.global(figure).origin;
            let (hip, radius, _) = frame.standing_capsule(&figures, world, at.y).unwrap();
            let d = frame.turn * (hip - at);
            (Vec3::new(d.x, 0., d.z), f64::from(radius))
        } else {
            (Vec3::ZERO, 0.3 * 1.5)
        };
        let center = place.position + offset + Vec3::UP * radius;
        assert!((center.dot(normal) - radius).abs() < 1e-5);
        assert!(restore.is_none());
        assert_eq!(world.has::<Collider>(figure), !bare);
    }
}

#[test]
fn distant_limbs_do_not_set_the_standing_height_or_width() {
    let mut figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    let world = &scene.world;
    let doll = world.get::<Doll>(figure).unwrap();
    let frame = figures.rise_frame(world, figure, doll, 0, false).unwrap();
    let floor = world.global(figure).origin.y;
    let before = frame.standing_capsule(&figures, world, floor).unwrap();
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    let root = plan.limbs[0].clone();
    for offset in [Vec3::RIGHT * 20., Vec3::UP * 20.] {
        plan.limbs.push(LimbPlan { parent: Some(0), a: offset, b: offset + Vec3::UP, radius: 2., ..root.clone() });
    }
    figures.add_doll_plan("mannequin", "move", plan.clone());
    assert_eq!(frame.standing_capsule(&figures, world, floor), Some(before));
    plan.limbs.push(LimbPlan { parent: Some(0), radius: 0.3, ..root });
    figures.add_doll_plan("mannequin", "move", plan);
    let (_, width, height) = frame.standing_capsule(&figures, world, floor).unwrap();
    assert!(width > before.1 && height > before.2);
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
    scene.tick(&figures);
    assert!(scene.world.all::<Doll>().all(|(_, d)| d.phase == DollPhase::Gathering));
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
    assert!(scene.solver.is_asleep(waiting.limbs[0]));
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
    assert!(scene.solver.touching(top).iter().any(|h| h.b == base && !h.sensor));
    request_rise(&mut scene.world, &figures, lower).unwrap();
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(lower).unwrap().phase, DollPhase::Gathering);
    let mut cold = scene.reload();
    let height = scene.world.global(top).origin.y;
    for tick in 0..12 {
        scene.tick(&figures);
        cold.tick(&figures);
        assert_eq!(state_hash(&scene), state_hash(&cold));
        if tick == 0 {
            assert!(!scene.world.contains(base));
            assert!(scene.world.get::<Doll>(upper).unwrap().resumed);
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
fn standing_room_and_support_are_checked_again_before_the_limbs_leave() {
    let figures = stander();
    for (loses_floor, basement) in [(false, false), (true, false), (true, true)] {
        let mut scene = Scene::new();
        if basement {
            let lower = scene.world.spawn("lower floor");
            scene
                .world
                .with(lower, Transform::at(Vec3::DOWN * 4.5))
                .with(lower, Collider::cuboid(Vec3::new(8., 1., 8.)));
        }
        let (figure, hip) = sleeping(&mut scene, &figures);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Gathering);
        if loses_floor {
            scene.world.despawn(scene.world.find("floor").unwrap());
        } else {
            let ceiling = scene.world.spawn("moving beam");
            scene
                .world
                .with(ceiling, Transform::at(Vec3::UP * 1.5))
                .with(ceiling, Collider::cuboid(Vec3::new(10., 0.25, 10.)));
        }
        let mut cold = scene.reload();
        scene.tick(&figures);
        cold.tick(&stander());
        assert_eq!(state_hash(&scene), state_hash(&cold));
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert!(scene.world.contains(hip) && doll.kept.is_empty());
        if loses_floor {
            assert_eq!(doll.phase, DollPhase::Falling);
            assert!(!scene.solver.is_asleep(hip));
            assert!(scene.world.global(hip).origin.y > -0.5);
        } else {
            assert_eq!(doll.phase, DollPhase::Lying);
            assert!(doll.problem.contains("moving beam"));
            assert!(scene.solver.is_asleep(hip));
        }
        assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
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
    let stand = scene.world.get::<Collider>(figure).unwrap();
    assert_eq!(stand.shape, Collider::capsule(0.3, 1.8).shape);
    assert_eq!(stand.offset.y, 0.9);
    let actor = scene.world.get::<Character>(figure).unwrap();
    assert!(actor.crouch.is_none() && actor.tall.is_none());
}

#[test]
fn removing_the_animator_during_the_rise_releases_the_offsets() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    scene.world.remove::<Animator>(figure);
    scene.tick(&figures);
    assert!(!scene.world.has::<Doll>(figure));
    assert!(!scene.world.contains(hip));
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
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Gathering);
    scene.world.get_mut::<Collider>(beam).unwrap().hits = "actor".into();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    assert!(doll.problem.contains("beam") && !doll.problem.contains("trim"));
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
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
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
fn interrupting_an_unfinished_rise_drops_the_difference_without_an_event() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    // Leave the old entry in the blend so looking it up by name alone is wrong.
    scene.world.get_mut::<Animator>(figure).unwrap().play("wait", 0.8);
    scene.tick(&figures);
    let animator = scene.world.get::<Animator>(figure).unwrap();
    assert!(animator.playing.iter().any(|p| p.state == "rise"));
    assert!(!animator.has_fired("rose"));
    assert!(!scene.world.has::<Doll>(figure));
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
        for _ in 0..600 {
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
    scene.tick(&figures);
    let actor = scene.world.get::<Animator>(figure).unwrap();
    assert_eq!(actor.current().unwrap().fade, 0.6);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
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
