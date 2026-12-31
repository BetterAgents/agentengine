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
    // Between these walls is room for one of them, wherever it stands.
    let x = scene.world.global(first_hip).origin.x();
    for (at, size) in [
        (Vec3::new(x as f32 - 0.82, 1., 0.), Vec3::new(1., 2., 4.)),
        (Vec3::new(x as f32 + 1.37, 1., 0.), Vec3::new(1., 2., 4.)),
        (Vec3::new(x as f32, 1., -0.85), Vec3::new(4., 2., 1.)),
        (Vec3::new(x as f32, 1., 0.85), Vec3::new(4., 2., 1.)),
    ] {
        let wall = scene.world.spawn("wall");
        scene.world.with(wall, Transform::at(at)).with(wall, Collider::cuboid(size));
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
    // Hips and spine with a joint between them, as each real figure has.
    let mut figures = stander();
    let whole = ready("move", "[states.wait]\nclip = 'idle'\n[doll]");
    let mut plan = figures.doll_plan("mannequin", "move").unwrap().clone();
    plan.limbs.push(whole.doll_plan("mannequin", "move").unwrap().limbs[1].clone());
    assert_eq!(plan.limbs[1].parent, Some(0));
    plan.limbs[1].mass = 1.;
    plan.limbs[1].radius = 0.08;
    (plan.limbs[1].a, plan.limbs[1].b) = (Vec3::DOWN * 0.01, Vec3::UP * 0.01);
    plan.apart = vec![(0, 1)];
    figures.add_doll_plan("mannequin", "move", plan);
    let settle = |scene: &mut Scene, figure: Entity| {
        for _ in 0..700 {
            scene.tick(&figures);
            if scene.world.all::<Doll>().all(|(_, doll)| doll.phase == DollPhase::Lying) {
                return scene.world.get::<Doll>(figure).unwrap().limbs.clone();
            }
        }
        panic!("the figures did not settle");
    };
    let mut scene = Scene::new();
    let lower = scene.figure("move");
    scene.world.get_mut::<Character>(lower).unwrap().velocity = Vec3::ZERO;
    begin(&mut scene.world, &figures, lower, Blow::default()).unwrap();
    let below = settle(&mut scene, lower);
    let upper = scene.figure("move");
    let world = &mut scene.world;
    let floor = world.find("floor").unwrap();
    world.get_mut::<Collider>(floor).unwrap().layers = "floor".into();
    // Use a flat link with the spine inside it to support the upper one. The standing actor only
    // hits the floor, so its shape cannot take over from that link.
    let flat = Transform::at(Vec3::UP * 0.2);
    let moved = flat.matrix() * world.global(below[0]).affine_inverse();
    let spine = moved * world.global(below[1]);
    world.insert(below[0], Collider::cuboid(Vec3::new(4., 0.4, 4.)).on("base"));
    world.insert(below[0], flat);
    let rotation = spine.basis.get_rotation_quaternion().normalized();
    world.insert(below[1], Transform { rotation, ..Transform::at(spine.origin) });
    world.get_mut::<Collider>(lower).unwrap().hits = "floor".into();
    world.get_mut::<Collider>(upper).unwrap().layers = "above".into();
    world.get_mut::<Character>(upper).unwrap().velocity = Vec3::ZERO;
    begin(world, &figures, upper, Blow::default()).unwrap();
    let above = settle(&mut scene, upper);
    assert!(below.iter().chain(&above).all(|&limb| scene.solver.is_asleep(limb)));
    let touching: Vec<_> = above.iter().flat_map(|&limb| scene.solver.touching(limb)).collect();
    let places: Vec<_> = below.iter().chain(&above).map(|&limb| scene.world.global(limb).origin).collect();
    assert!(touching.iter().any(|h| below.contains(&h.b) && !h.sensor), "{places:?} {touching:?}");
    assert!(touching.iter().all(|h| h.b != floor), "{places:?} {touching:?}");
    // It did not sink while the other one came to rest on it.
    assert!((places[0].y() - 0.2).abs() < 0.01, "{places:?}");
    request_rise(&mut scene.world, &figures, lower).unwrap();
    let mut cold = scene.reload();
    let height = scene.world.global(above[0]).origin.y;
    for tick in 0..12 {
        scene.tick(&figures);
        cold.tick(&figures);
        assert_eq!(state_hash(&scene), state_hash(&cold));
        if tick == 0 {
            assert!(!scene.world.contains(below[0]));
            cold = scene.reload();
        }
    }
    assert_eq!(scene.world.get::<Doll>(upper).unwrap().phase, DollPhase::Falling);
    assert!(scene.world.global(above[0]).origin.y < height - 0.08);
    assert!(save(&scene) == save(&cold));
}

#[test]
fn who_is_hit_or_dies_while_it_lies_there_does_not_get_up_any_more() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    for _ in 0..60 {
        scene.tick(&figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
    assert!(scene.world.contains(hip));
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
}

#[test]
fn who_lies_there_stays_down_when_a_blow_or_death_comes_before_it_stands_up() {
    let figures = stander();
    // The game takes it back, or says something else instead. Both `die` and a state that stays are the end.
    for end in ["limp", "die", "wounded"] {
        for asked in ["idle", "rise"] {
            let mut scene = Scene::new();
            let (figure, _) = sleeping(&mut scene, &figures);
            if asked == "rise" {
                request_rise(&mut scene.world, &figures, figure).unwrap();
            }
            let animator = scene.world.get_mut::<Animator>(figure).unwrap();
            animator.stand_up(if end == "limp" { asked } else { end }, 0.2);
            if end == "limp" {
                begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
            }
            for _ in 0..60 {
                scene.tick(&figures);
            }
            let doll = scene.world.get::<Doll>(figure).unwrap();
            assert!(doll.phase == DollPhase::Lying && doll.clip.is_empty(), "{end} after {asked}");
            // It is not locked: who is told to stand up afterwards does.
            scene.world.get_mut::<Animator>(figure).unwrap().stand_up("idle", 0.2);
            scene.tick(&figures);
            assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising, "{end} after {asked}");
        }
    }
}

#[test]
fn nobody_turns_to_a_target_while_it_is_getting_up() {
    use crate::{Toward, Turns};
    let figures = stander();
    for ease in [0., 0.3] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        // It fell while it turned quickly to the same side.
        let turns = Turns { at: Toward::Point(Vec3::new(50., 1., 50.)), speed: 180., ease, now: -180. };
        scene.world.insert(figure, turns.clone());
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        let rotation = |scene: &Scene| scene.world.get::<Transform>(figure).unwrap().rotation;
        let before = rotation(&scene);
        while scene.world.has::<Doll>(figure) {
            crate::bodies::turn(&mut scene.world, &figures);
            assert_eq!(rotation(&scene), before);
            scene.tick(&figures);
        }
        // Then it begins like somebody who stood still.
        let still = scene.world.spawn("still");
        scene.world.with(still, *scene.world.get::<Transform>(figure).unwrap()).with(still, Turns { now: 0., ..turns });
        for _ in 0..5 {
            crate::bodies::turn(&mut scene.world, &figures);
            assert_eq!(rotation(&scene), scene.world.get::<Transform>(still).unwrap().rotation, "{ease}");
        }
        assert!(rotation(&scene).angle_to(before) > 0.001);
    }
}

#[test]
fn a_held_key_moves_nobody_who_is_getting_up() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let place = scene.world.global(figure).origin;
    let mut rising = 0;
    while scene.world.has::<Doll>(figure) {
        let character = scene.world.get_mut::<Character>(figure).unwrap();
        (character.walk, character.jump) = (Vec3::RIGHT * 4., 5.);
        scene.tick(&figures);
        rising += 1;
        assert!(scene.world.global(figure).origin.distance_to(place) < 0.02 && rising < 900);
    }
    scene.world.get_mut::<Character>(figure).unwrap().walk = Vec3::RIGHT * 4.;
    for _ in 0..30 {
        scene.tick(&figures);
    }
    assert!(scene.world.global(figure).origin.distance_to(place) > 0.5);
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
fn who_hangs_in_the_air_does_not_stand_on_the_floor_far_below() {
    let figures = stander();
    let mut scene = Scene::new();
    scene.solver.gravity = Vec3::DOWN * 0.0001;
    let figure = scene.figure("move");
    scene.world.get_mut::<Transform>(figure).unwrap().position.y = 3.;
    scene.world.get_mut::<Character>(figure).unwrap().velocity = Vec3::ZERO;
    scene.world.get_mut::<Animator>(figure).unwrap().pause(1);
    begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
    // After six seconds it rests even without support.
    for _ in 0..362 {
        scene.tick(&figures);
    }
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert!(doll.phase == DollPhase::Lying && doll.hips.y > 3., "{doll:?}");
    assert!(doll.problem.contains("nothing below"), "{}", doll.problem);
    // It tries again after a while, also if a file says that it has waited for ever.
    scene.world.get_mut::<Doll>(figure).unwrap().since = u32::MAX;
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().since, 0);
}

#[test]
fn a_clip_from_the_other_side_is_used_and_the_missing_one_named() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, hip) = sleeping(&mut scene, &figures);
    scene.world.get_mut::<Transform>(hip).unwrap().rotation = Quat::from_axis_angle(Vec3::RIGHT, 3.);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    let doll = scene.world.get::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
    assert!(doll.problem.contains("other side") && doll.problem.contains("`rise_back`"), "{}", doll.problem);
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

/// A game with a graph `move` whose figures can fall and get up.
fn folder_to_rise() -> tempfile::TempDir {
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
    folder
}

#[test]
fn a_session_can_get_up_with_its_feet_and_events_in_both_step_orders() {
    let folder = folder_to_rise();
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
#[cfg(not(feature = "packaged"))]
fn who_walked_from_recordings_looks_for_a_new_step_once_it_stands() {
    let folder = tempfile::tempdir().unwrap();
    let assets = folder.path().join("assets");
    for name in ["animations", "motions"] {
        std::fs::create_dir_all(assets.join(name)).unwrap();
    }
    let mut source = animation::MANNEQUIN.to_vec();
    let at = source.windows(6).position(|w| w == br#""wave""#).unwrap();
    source[at + 1..at + 5].copy_from_slice(b"rise");
    std::fs::write(assets.join("animations/extras.glb"), source).unwrap();
    std::fs::write(assets.join("motions/steps.toml"), "from = ['mannequin#idle', 'mannequin#walk']\n").unwrap();
    crate::matching::cook_motions(folder.path(), "steps").unwrap();
    for lead in ["game", "clip"] {
        let graph = format!(
            "clips_from = 'animations/extras.glb'\nstart = 'go'\n[states.go]\nmatch = 'steps'\nlead = '{lead}'\n[doll]"
        );
        std::fs::write(assets.join("animations/move.toml"), graph).unwrap();
        let mut session = crate::session::Session::<Scene>::new(1, None, folder.path().into()).unwrap();
        let world = &mut session.state.game.world;
        let figure = world.first::<Animator>().unwrap().0;
        world.get_mut::<Character>(figure).unwrap().walk = Vec3::FORWARD * 1.4;
        let playing = |session: &crate::session::Session<Scene>| {
            session.state.game.world.get::<Animator>(figure).unwrap().playing.last().unwrap().clone()
        };
        session.step();
        let walks = playing(&session);
        assert!(!walks.cuts.is_empty());
        session.send(false);
        session.step();
        let (mut rises, mut ticks) = (false, 0);
        while !(rises && playing(&session).state == "go" && playing(&session).seconds > 0.) {
            if !rises {
                session.send(false);
            }
            session.step();
            let doll = session.state.game.world.get::<Doll>(figure);
            rises |= doll.is_some_and(|doll| doll.phase == DollPhase::Rising);
            ticks += 1;
            assert!(ticks < 900, "{lead}: {:?}", playing(&session));
        }
        // As somebody who has just come.
        let stands = playing(&session);
        let new = session.state.game.world.spawn("new");
        let world = &mut session.state.game.world;
        let place = *world.get::<Transform>(figure).unwrap();
        world.with(new, place).with(new, Animator::with_graph("mannequin", "move")).with(new, Character::default());
        session.step();
        let fresh = session.state.game.world.get::<Animator>(new).unwrap().playing[0].clone();
        assert!(stands.seconds < 0.02 && stands.cuts.len() == 1, "{lead}: {stands:?}");
        assert_eq!((stands.cuts[0].clip, stands.cuts[0].time), (fresh.cuts[0].clip, fresh.cuts[0].time), "{lead}");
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
        let (place, _) = standing(world, &scene.solver, figure, doll, &frame).unwrap();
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
fn who_has_no_room_stands_up_beside_it_but_never_behind_a_wall() {
    let figures = stander();
    for thin in [false, true] {
        let mut scene = Scene::new();
        let (figure, hip) = sleeping(&mut scene, &figures);
        let at = scene.world.global(hip).origin;
        let world = &mut scene.world;
        // A shelf above it that ends 0.1 m past its hips, and there a wall as thin as a sheet.
        let shelf = world.spawn("shelf");
        let sheet = world.spawn("sheet");
        world.with(shelf, Transform::at(at + Vec3::new(-4.9, 1., 0.)));
        world.with(shelf, Collider::cuboid(Vec3::new(10., 0.1, 10.)));
        if thin {
            world.with(sheet, Transform::at(at + Vec3::new(0.12, 1., 0.)));
            world.with(sheet, Collider::cuboid(Vec3::new(0.01, 4., 10.)));
        }
        request_rise(world, &figures, figure).unwrap();
        for _ in 0..90 {
            scene.tick(&figures);
        }
        let doll = scene.world.get::<Doll>(figure).unwrap();
        if thin {
            assert_eq!(doll.phase, DollPhase::Lying);
            assert!(doll.problem.contains("no room"), "{}", doll.problem);
        } else {
            assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
            assert!((0.39..0.7).contains(&(scene.world.global(figure).origin.x() - at.x())));
        }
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
    // The hips lie on a ledge as wide as they are, and the capsule would stand far beside it.
    let floor = world.find("floor").unwrap();
    world.get_mut::<Collider>(floor).unwrap().shape = Collider::cuboid(Vec3::new(0.5, 1., 0.5)).shape;
    let x = world.global(hip).origin.x;
    world.get_mut::<Transform>(floor).unwrap().position.x = x;
    world.get_mut::<Collider>(figure).unwrap().offset.x = 1.5;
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
    for tick in 0..400 {
        scene.tick(&figures);
        let animator = scene.world.get::<Animator>(figure).unwrap();
        // Long before the death covers the rise.
        assert!(tick != 10 || animator.down && !events.is_empty(), "{events:?}");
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
    assert!(fades.iter().all(|fade| *fade == fades[0] && (0.4..=2.2).contains(fade)), "{fades:?}");
}

#[test]
fn who_gets_up_knows_nothing_of_the_ground_from_before() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    let gone = scene.world.spawn("gone");
    scene.world.get_mut::<Character>(figure).unwrap().ground = Some(gone);
    let mut feet = Feet { reach: 0.3, stay: true, hips: -0.2, ..Feet::default() };
    feet.left.lift = 0.2;
    scene.world.insert(figure, feet);
    request_rise(&mut scene.world, &figures, figure).unwrap();
    scene.tick(&figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    assert_ne!(scene.world.get::<Character>(figure).unwrap().ground, Some(gone));
    let feet = scene.world.get::<Feet>(figure).unwrap();
    assert_eq!(*feet, Feet { reach: 0.3, stay: true, ..Feet::default() });
}

#[test]
fn a_figure_without_an_animator_does_not_go_on_rising() {
    let (figures, mut scene, figure) = riser("");
    let animator = scene.world.remove::<Animator>(figure).unwrap();
    scene.tick(&figures);
    assert!(!scene.world.has::<Doll>(figure));
    scene.world.insert(figure, animator);
    for _ in 0..300 {
        scene.tick(&figures);
        assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
    }
}

#[test]
fn a_one_way_platform_through_the_figure_is_no_obstacle() {
    let figures = stander();
    for one_way in [true, false] {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        let platform = scene.world.spawn("platform");
        let shape = Collider { one_way, ..Collider::cuboid(Vec3::new(10., 0.1, 10.)) };
        scene.world.with(platform, Transform::at(Vec3::UP * 1.2)).with(platform, shape);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert_eq!(doll.phase == DollPhase::Rising, one_way, "{}", doll.problem);
        assert!(scene.world.global(figure).origin.y() < 0.1);
    }
}

#[test]
fn a_figure_on_something_tilted_turns_about_the_vertical_of_the_world() {
    let figures = stander();
    let mut scene = Scene::new();
    let (figure, _) = sleeping(&mut scene, &figures);
    let raft = scene.world.spawn("raft");
    let tilt = Quat::from_axis_angle(Vec3::RIGHT, 0.5);
    scene.world.insert(raft, Transform { rotation: tilt, ..Transform::default() });
    scene.world.attach(figure, Some(raft)).unwrap();
    let world = &scene.world;
    let doll = world.get::<Doll>(figure).unwrap();
    let mut frame = figures.rise_frame(world, figure, doll, 0).unwrap();
    frame.turn = Quat::from_axis_angle(Vec3::UP, 1.2);
    let before = world.global(figure).basis.get_rotation_quaternion();
    let (place, _) = standing(world, &scene.solver, figure, doll, &frame).unwrap();
    let after = tilt * place.rotation;
    assert!(after.angle_to(frame.turn * before) < 0.002, "{after:?}");
}

#[test]
fn standing_up_with_a_rise_clip_takes_the_time_that_the_limbs_need() {
    let figures = stander();
    let doll = |by_name: bool| {
        let mut scene = Scene::new();
        let (figure, _) = sleeping(&mut scene, &figures);
        if by_name {
            scene.world.get_mut::<Animator>(figure).unwrap().stand_up("rise", 0.05);
        } else {
            request_rise(&mut scene.world, &figures, figure).unwrap();
        }
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
        let playing = scene.world.get::<Animator>(figure).unwrap().playing[0].clone();
        assert!(playing.fade >= 0.4 && playing.time < 0. && playing.once, "{by_name} {playing:?}");
    };
    doll(false);
    doll(true);
}

#[test]
fn a_hit_pushes_who_stays_on_its_feet_and_brakes_slowly() {
    let figures = stander();
    let pushed = |acceleration: f32| {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        let character = scene.world.get_mut::<Character>(figure).unwrap();
        (character.velocity, character.acceleration) = (Vec3::ZERO, acceleration);
        for _ in 0..10 {
            scene.tick(&figures);
        }
        let from = scene.world.global(figure).origin;
        scene.solver.hit(figure, Vec3::RIGHT * 200.);
        for _ in 0..60 {
            scene.tick(&figures);
        }
        assert!(!scene.world.has::<Doll>(figure) && scene.world.get::<Character>(figure).unwrap().on_ground);
        (scene.world.global(figure).origin - from).x()
    };
    assert!(pushed(Character::default().acceleration) < 0.05);
    assert!(pushed(6.) > 0.4);
}

/// Somebody with a walker and no character, who falls on its way and gets up.
#[derive(Clone, Reflect)]
struct Patrol {
    scene: Scene,
    navigation: crate::Navigation,
    /// The phases of the fall in which the walker has moved or turned the figure.
    moved: Vec<String>,
}

impl crate::Game for Patrol {
    const NAME: &'static str = "patrol";
    type Command = ();

    fn new(_: &mut crate::Start) -> Result<Self> {
        let mut scene = Scene::new();
        let figure = scene.figure("move");
        scene.world.remove::<Character>(figure);
        scene.world.remove::<Collider>(figure);
        scene.world.insert(figure, crate::nav::Walker::default().with_goal(Vec3::RIGHT * 6.));
        Ok(Self { scene, navigation: Default::default(), moved: Vec::new() })
    }
    fn step(&mut self, step: &mut Step<()>) {
        let Scene { world, solver } = &mut self.scene;
        let figure = world.first::<Animator>().unwrap().0;
        let before = *world.get::<Transform>(figure).unwrap();
        step.navigate(world, &mut self.navigation, solver);
        let phase = world.get::<Doll>(figure).map(|doll| doll.phase);
        if let Some(phase) = phase {
            if *world.get::<Transform>(figure).unwrap() != before {
                self.moved.push(format!("{phase:?}"));
            }
            step.rise(world, figure);
        } else if step.tick.0 == 6 {
            // It still turns to its goal.
            step.limp(world, figure, Blow { at: Vec3::UP, way: Vec3::LEFT * 12. });
        }
        step.physics(world, solver);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.scene.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.scene.world)
    }
}

#[test]
fn a_walker_without_a_character_waits_until_its_figure_stands_again() {
    let folder = folder_to_rise();
    let mut session = crate::session::Session::<Patrol>::new(1, None, folder.path().into()).unwrap();
    let figure = session.state.game.scene.world.first::<Animator>().unwrap().0;
    let mut events = vec![];
    for _ in 0..1200 {
        session.step();
        let animator = session.state.game.scene.world.get::<Animator>(figure).unwrap();
        events.extend(animator.fired.iter().filter(|s| matches!(s.as_str(), "limp" | "lies" | "rose")).cloned());
    }
    let Patrol { scene, moved, .. } = &session.state.game;
    assert_eq!(events, ["limp", "lies", "rose"]);
    assert_eq!(*moved, [""; 0]);
    // It has gone on to its goal.
    assert!(scene.world.get::<crate::nav::Walker>(figure).unwrap().has_arrived());
    assert!(scene.world.get::<Transform>(figure).unwrap().position.distance_to(Vec3::RIGHT * 6.) < 0.2);
}
