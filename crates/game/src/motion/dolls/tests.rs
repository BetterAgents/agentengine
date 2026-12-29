use super::*;
use crate::prelude::*;
use agentengine_animation::mannequin;

#[derive(Clone, Copy, PartialEq, Reflect)]
enum Case {
    Fall,
    PullHead,
    PinHead,
    FrozenHead,
    FrozenOther,
    Implicit,
    RemoveJoint,
    MovedLoss,
    MovedRefusal,
    RestoreCopy,
    OtherFirst,
    OtherLast,
    RemoveFigure,
    FromHeight,
    Replace,
    Leap,
}

#[derive(Clone, Reflect)]
struct DropTest {
    world: World,
    // Reflection alone cannot tell which solver has the limbs.
    unused: Physics,
    physics: Physics,
    case: Case,
}

fn head(world: &World) -> Entity {
    world
        .all::<Joint>()
        .find_map(|(child, joint)| {
            let JointKind::Limb { twist, .. } = &joint.kind else { return None };
            (*twist == [-8., 17.]).then_some(child)
        })
        .unwrap()
}

fn reject_head(world: &mut World) {
    let head = head(world);
    let JointKind::Limb { axis, .. } = &mut world.get_mut::<Joint>(head).unwrap().kind else { unreachable!() };
    *axis = Vec3::ZERO;
}

fn turn_head(world: &mut World) -> Entity {
    let head = head(world);
    let joint = world.get::<Joint>(head).unwrap();
    let JointKind::Limb { middle, axis, .. } = &joint.kind else { unreachable!() };
    let up = world.get::<Transform>(joint.to.unwrap()).unwrap();
    let rotation = up.rotation * *middle * Quat::from_axis_angle(*axis, -95_f64.to_radians());
    world.get_mut::<Transform>(head).unwrap().rotation = rotation;
    head
}

impl Game for DropTest {
    const NAME: &str = "drop";
    type Command = ();

    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let floor = world.spawn("floor");
        world
            .with(floor, Transform::at(Vec3::DOWN * 0.5))
            .with(floor, Collider::cuboid(Vec3::new(20., 1., 20.)))
            .with(floor, Mesh::cuboid(20., 1., 20.))
            .with(floor, Material::color(Color::rgb(0.2, 0.24, 0.3)));
        let camera = world.spawn("eye");
        world.with(camera, Transform::at(Vec3::new(1.3, 1.45, -3.)).look_at(Vec3::UP)).with(camera, Camera::fov(40.));
        let sky = world.spawn("sky");
        world.with(sky, Sky::new(Mood::Day));
        let figure = world.spawn("figure");
        world.with(figure, Transform::at(Vec3::UP * 0.05)).with(figure, Animator::with_graph("mannequin", "fit"));
        Ok(Self { world, unused: Physics::new(), physics: Physics::new(), case: Case::Fall })
    }

    fn step(&mut self, step: &mut Step<()>) {
        let world = &mut self.world;
        let tick = step.tick.0;
        if let Some(figure) = world.find("figure") {
            match (self.case, tick) {
                (Case::Leap, 3) => world.get_mut::<Transform>(figure).unwrap().position.y += 1.,
                (Case::FromHeight, 3) => step.limp(world, figure, Blow { at: Vec3::UP, way: Vec3::ZERO }),
                (Case::Leap | Case::FromHeight, _) => {}
                (Case::FrozenHead | Case::FrozenOther, 3) => {
                    let child = head(world);
                    world.get_mut::<Transform>(child).unwrap().position.x += 0.15;
                    step.freeze(world, 1);
                    if self.case == Case::FrozenOther {
                        step.physics(world, &mut self.unused);
                        return;
                    }
                }
                (Case::Implicit, 7) => {
                    let child = head(world);
                    world.get_mut::<Joint>(child).unwrap().to_anchor = None;
                }
                (Case::RemoveJoint, 7) => {
                    let head = turn_head(world);
                    world.remove::<Joint>(head);
                }
                (Case::MovedLoss | Case::MovedRefusal, 7) => {
                    let mut moved = std::mem::take(world);
                    if self.case == Case::MovedLoss {
                        let head = turn_head(&mut moved);
                        moved.remove::<Joint>(head);
                    } else {
                        reject_head(&mut moved);
                    }
                    step.physics(&mut moved, &mut self.physics);
                    *world = moved;
                    // A subsequent write can change the column version in the same tick.
                    let _ = world.get_mut::<Doll>(figure);
                    return;
                }
                (Case::RestoreCopy, 7) => {
                    let copy = (world.clone(), self.physics.clone());
                    let head = turn_head(world);
                    world.remove::<Joint>(head);
                    step.physics(world, &mut self.physics);
                    (*world, self.physics) = copy;
                    return;
                }
                (Case::OtherFirst | Case::OtherLast, 7..=9) => {
                    // Identical handles in two independent worlds. Only the last fault is on display.
                    let mut other = world.clone();
                    let mut solver = self.physics.clone();
                    match tick {
                        7 => {
                            let head = turn_head(&mut other);
                            other.remove::<Joint>(head);
                        }
                        8 => reject_head(&mut other),
                        _ => reject_head(world),
                    }
                    if self.case == Case::OtherFirst {
                        step.physics(&mut other, &mut solver);
                    }
                    step.physics(world, &mut self.physics);
                    if self.case == Case::OtherLast {
                        step.physics(&mut other, &mut solver);
                    }
                    return;
                }
                (Case::RemoveFigure, 7) => {
                    world.despawn(figure);
                }
                (Case::Replace, 3) => {
                    world.remove::<Doll>(figure);
                    step.limp(world, figure, Blow { at: Vec3::UP, way: Vec3::ZERO });
                }
                (_, 2) => step.limp(world, figure, Blow { at: Vec3::UP * 1.3, way: Vec3::RIGHT * 22. }),
                _ => {}
            }
        }
        step.physics(world, &mut self.physics);
        if self.case == Case::PinHead && tick == 7 {
            let child = head(world);
            world.get_mut::<Body>(child).unwrap().kind = BodyKind::Kinematic;
        }
        if self.case == Case::PullHead && tick == 7 {
            // Corrupt the handover after the solver so the diagnosis must come from the observed state.
            let head = turn_head(world);
            world.get_mut::<Transform>(head).unwrap().position.y += 0.15;
        }
    }

    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }

    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

fn start() -> (tempfile::TempDir, Play<DropTest>) {
    let folder = tempfile::tempdir().unwrap();
    let graphs = folder.path().join("assets/animations");
    std::fs::create_dir_all(&graphs).unwrap();
    std::fs::write(
        graphs.join("fit.toml"),
        "[states.ready]\nclip = 'idle'\n[doll.limits]\nhead = { twist = [-8, 17] }",
    )
    .unwrap();
    let play = Play::in_folder(folder.path(), 1, None).unwrap().still();
    (folder, play)
}

#[test]
fn a_broken_joint_is_named_with_angle_bone_and_tick() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::PullHead;
    let report = play
        .motion(|p| {
            p.step(7);
        })
        .unwrap();
    let fault = report.check().unwrap_err();
    let bad = report.find(About::Dolls).unwrap();
    assert_eq!((&*bad.entity, bad.fault, bad.ticks), ("figure", "angle", [7, 7]));
    for detail in ["head", "twist", "-95.0°", "87.0°", "tick 7", "[doll.limits]"] {
        assert!(fault.cause.contains(detail), "{detail} missing in {fault}");
    }
    let value = report.to_value();
    let fall = &value["dolls"][0];
    assert_eq!(fall["angle"]["bone"], "head");
    assert_eq!(fall["angle"]["tick"], 7);
    assert_eq!(fall["angle"]["over_degrees"], 87.);
    assert_eq!(fall["gap"]["bone"], "head");
    assert_eq!(fall["gap"]["tick"], 7);
    assert!(fall["gap"]["mm"].as_f64().unwrap() > 100.);
    assert_eq!(value["good"], false);
    assert!(fall["rest_s"].is_null());
    if let Some(folder) = std::env::var_os("MOTION_PLOTS") {
        use crate::picture::Shot;
        let folder = std::path::PathBuf::from(folder);
        let shot = Shot::new([960, 720]);
        let plain = play.host.take(&shot).unwrap();
        let overlay = play.host.take(&Shot { overlays: vec!["dolls".into()], ..shot.clone() }).unwrap();
        assert!(plain != overlay);
        assert!(plain == play.host.take(&shot).unwrap());
        plain.write_png(folder.join("head.png")).unwrap();
        overlay.write_png(folder.join("head-dolls.png")).unwrap();
        println!("{report}");
    }
}

#[test]
fn the_solver_can_supply_the_other_anchor_of_a_limb() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::Implicit;
    play.step(6);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let game = play.game();
    let child = head(&game.world);
    let joint = game.world.get::<Joint>(child).unwrap();
    assert!(joint.to_anchor.is_none());
    assert!(game.physics.joint_anchors(child, joint).is_some());
    assert_eq!(report.dolls[0].ticks, [7; 2]);
    assert!(report.find(About::Dolls).is_none(), "{report}");
}

#[test]
fn a_joint_lost_before_physics_is_reported_even_if_the_solver_removes_every_limb() {
    for skip in [0, 6] {
        let (_folder, mut play) = start();
        play.game_mut().case = Case::RemoveJoint;
        play.step(skip);
        let report = play
            .motion(|p| {
                p.step(9 - skip);
            })
            .unwrap();
        assert!(play.game().world.first::<Doll>().is_none());
        assert!(play.game().world.first::<Limb>().is_none());
        assert_eq!(report.dolls.len(), 1);
        assert_eq!(report.dolls[0].ticks, [if skip == 0 { 2 } else { 7 }, 7]);
        let bad = report.find(About::Dolls).unwrap();
        assert_eq!((&*bad.entity, bad.fault, bad.ticks), ("figure", "broken", [7; 2]));
        let fault = report.check().unwrap_err();
        for detail in ["head", "swing", "twist -95.0°", "tick 7"] {
            assert!(fault.cause.contains(detail), "{detail} missing in {fault}");
        }
        assert!(play.host.session.state.order.dolls.is_none());
    }
}

#[test]
fn a_joint_refused_by_the_solver_is_broken_even_when_its_component_remains() {
    let (_folder, mut play) = start();
    play.step(6);
    let head = head(&play.game().world);
    assert!(play.game().physics.joint_force(head).is_some());
    reject_head(&mut play.game_mut().world);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let game = play.game();
    assert!(game.physics.joint_force(head).is_none());
    let world = &game.world;
    let joint = world.get::<Joint>(head).unwrap();
    let up = world.get::<Transform>(joint.to.unwrap()).unwrap();
    let here = world.get::<Transform>(head).unwrap();
    let library = play.host.composer.library.figures();
    let plan = library.doll_plan("mannequin", "fit").unwrap();
    let part = &plan.limbs[usize::from(world.get::<Limb>(head).unwrap().part)];
    let (swing, twist) = part.angles(up.rotation.inverse() * here.rotation);
    let bad = report.find(About::Dolls).unwrap();
    assert_eq!((&*bad.entity, bad.fault, bad.ticks), ("figure", "broken", [7; 2]));
    assert!(
        bad.what.contains("head") && bad.what.contains(&format!("swing {swing:.1}°, twist {twist:.1}°")),
        "{report}"
    );
    assert!(report.check().unwrap_err().cause.contains("tick 7"));
}

fn refused_before_freeze(axis: Vec3) -> (tempfile::TempDir, Play<DropTest>) {
    let (folder, mut play) = start();
    play.step(6);
    let world = &mut play.game_mut().world;
    let child = head(world);
    let JointKind::Limb { axis: request, .. } = &mut world.get_mut::<Joint>(child).unwrap().kind else {
        unreachable!()
    };
    *request = axis;
    play.step(1);
    let game = play.game_mut();
    assert!(game.physics.joint_force(head(&game.world)).is_none());
    crate::freeze::begin(&mut game.world, 1);
    (folder, play)
}

#[test]
fn a_frozen_watch_reports_a_joint_refused_before_recording() {
    frozen_refusal(Vec3::ZERO);
}

#[test]
fn a_frozen_watch_remembers_the_non_finite_axis_that_was_refused() {
    frozen_refusal(Vec3::new(f32::NAN, 0., 0.));
}

fn frozen_refusal(axis: Vec3) {
    let (_folder, mut play) = refused_before_freeze(axis);
    let age = play.game().world.first::<Doll>().unwrap().1.since;
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let fall = &report.dolls[0];
    assert_eq!((fall.ticks, fall.steps), ([8; 2], age));
    assert!(fall.first.is_none() && fall.initial.is_none() && fall.sank.is_none(), "{report}");
    let bad = report.find(About::Dolls).unwrap_or_else(|| panic!("{report}"));
    assert_eq!((bad.fault, bad.ticks), ("broken", [8; 2]));
    for detail in ["head", UNFASTENED, "swing", "twist"] {
        assert!(bad.what.contains(detail), "{report}");
    }
}

#[test]
fn a_frozen_watch_cannot_infer_refusal_from_missing_anchors() {
    for change in ["solver", "anchor", "axis", "limit"] {
        let (_folder, mut play) = refused_before_freeze(Vec3::ZERO);
        let game = play.game_mut();
        let child = head(&game.world);
        let joint = game.world.get_mut::<Joint>(child).unwrap();
        match change {
            "solver" => game.physics = Physics::new(),
            "anchor" => joint.anchor.x += 0.1,
            _ => {
                let JointKind::Limb { axis, swing, .. } = &mut joint.kind else { unreachable!() };
                if change == "axis" {
                    *axis = Vec3::UP;
                } else {
                    *swing += 1.;
                }
            }
        }
        let report = play
            .motion(|p| {
                p.step(1);
            })
            .unwrap();
        assert!(report.find(About::Dolls).is_none(), "{change}: {report}");
        assert!(report.dolls[0].first.is_none());
    }
}

#[test]
fn a_joint_changed_after_the_frozen_call_does_not_keep_an_old_refusal() {
    let (_folder, mut play) = refused_before_freeze(Vec3::ZERO);
    let game = play.game_mut();
    let mut watch = DollObservation::default();
    watch.frozen(&game.world, &game.physics);
    let child = head(&game.world);
    game.world.get_mut::<Joint>(child).unwrap().to_anchor = None;
    let library = play.host.composer.library.figures();
    let mut falls = Falls::default();
    falls.record(&play.game().world, &library, Some(&watch), &Beat { tick: 8, ..Beat::default() });
    let mut findings = Vec::new();
    assert_eq!(falls.judge(&mut findings).len(), 1);
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn only_the_world_on_display_can_contribute_a_missing_or_refused_joint() {
    for case in [Case::OtherFirst, Case::OtherLast] {
        let (_folder, mut play) = start();
        play.game_mut().case = case;
        let clean = play
            .motion(|p| {
                p.step(8);
            })
            .unwrap();
        clean.check().unwrap();
        assert_eq!(clean.dolls.len(), 1);
        assert_eq!(clean.dolls[0].ticks, [2, 8]);
        let broken = play
            .motion(|p| {
                p.step(1);
            })
            .unwrap();
        let bad = broken.find(About::Dolls).unwrap();
        assert_eq!((bad.fault, bad.ticks), ("broken", [9; 2]));
        assert!(bad.what.contains("head"), "{broken}");
    }
}

#[test]
fn a_world_moved_out_for_physics_keeps_its_lost_and_refused_joints() {
    for case in [Case::MovedLoss, Case::MovedRefusal] {
        let (_folder, mut play) = start();
        play.game_mut().case = case;
        play.step(6);
        let report = play
            .motion(|p| {
                p.step(1);
            })
            .unwrap();
        let bad = report.find(About::Dolls).unwrap_or_else(|| panic!("{report}"));
        assert_eq!((&*bad.entity, bad.fault, bad.ticks), ("figure", "broken", [7; 2]));
        assert!(bad.what.contains("head") && bad.what.contains("swing"), "{report}");
        if case == Case::MovedLoss {
            assert!(bad.what.contains("twist -95.0°"), "{report}");
            assert!(play.game().world.first::<Doll>().is_none());
        } else {
            assert!(bad.what.contains("not fastened"), "{report}");
        }
    }
}

#[test]
fn replacing_the_stepped_world_by_a_copy_drops_its_joint_failure() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::RestoreCopy;
    play.step(6);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    assert!(report.find(About::Dolls).is_none(), "{report}");
    assert_eq!(report.dolls.len(), 1);
    assert_eq!(report.dolls[0].ticks, [7; 2]);
}

#[test]
fn a_tick_belongs_to_the_world_that_ran_it_even_when_the_copies_are_still_identical() {
    use agentengine_reflect::{Reader, load_with, save};
    use std::sync::Arc;

    let mut world = World::new();
    let entity = world.spawn("body");
    world.insert(entity, Transform::default());
    let mut watch = DollObservation::default();
    watch.sample(&world);
    let bytes = save(&world);
    let reader = Reader::strict().give(Arc::new(world.types().clone()));
    let restored = load_with::<World>(&bytes, reader).unwrap().0;
    for mut other in [world.clone(), world.copy_state(&mut Reader::strict()).unwrap(), restored] {
        assert!(watch.recorded(&other).is_none());
        std::mem::swap(&mut world, &mut other);
        assert!(watch.recorded(&world).is_none());
        assert!(watch.recorded(&other).is_some());
        std::mem::swap(&mut world, &mut other);
    }
    world.get_mut::<Transform>(entity).unwrap().position.x += 1.;
    assert!(watch.recorded(&world).is_some());
    watch.clear();
    assert!(watch.recorded(&world).is_none());
    let copy = world.clone();
    watch.sample(&copy);
    assert!(watch.recorded(&copy).is_some());
    assert!(watch.recorded(&world).is_none());
}

#[cfg(not(feature = "packaged"))]
#[test]
fn recording_a_moved_world_preserves_the_save_and_hash_across_rollback() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::MovedLoss;
    play.step(6);
    let before = play.copy();
    let saved = play.save_bytes();
    let hash = play.hash();
    play.step(1);
    assert!(play.host.session.state.order.dolls.is_none());
    let after = play.save_bytes();
    let end_hash = play.hash();
    play.back(&before);
    assert_eq!(play.hash(), hash);
    assert!(play.save_bytes() == saved);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    assert_eq!(report.find(About::Dolls).unwrap().ticks, [7; 2]);
    assert_eq!(play.hash(), end_hash);
    assert!(play.save_bytes() == after);
    assert!(play.host.session.state.order.dolls.is_none());
}

#[test]
fn a_frozen_head_gap_is_measured_whether_or_not_the_watch_saw_the_solve() {
    for skip in [2, 0] {
        let (_folder, mut play) = start();
        play.game_mut().case = Case::FrozenHead;
        play.step(skip);
        let report = play
            .motion(|p| {
                p.step(3 - skip);
            })
            .unwrap();
        let game = play.game();
        let world = &game.world;
        let child = head(world);
        let joint = world.get::<Joint>(child).unwrap();
        let (here, there) = game.physics.joint_anchors(child, joint).unwrap();
        let expected = (world.global(child) * here).distance_to(world.global(joint.to.unwrap()) * there) * 1000.;
        assert!(expected > 100., "{expected}");
        assert_eq!(report.dolls.len(), 1);
        let fall = &report.dolls[0];
        assert_eq!((fall.ticks, fall.steps), ([if skip == 2 { 3 } else { 2 }, 3], 1));
        let gap = fall.gap.as_ref().unwrap_or_else(|| panic!("{report}"));
        assert_eq!((&*gap.bone, gap.tick), ("head", 3));
        assert!((gap.size - expected).abs() < 0.001, "{report}");
        let bad = report.find(About::Dolls).unwrap();
        assert_eq!((bad.fault, bad.ticks), ("gap", [3; 2]));
        assert!(!report.to_string().contains("no joints"));
        if skip == 2 {
            assert!(fall.first.is_none() && fall.initial.is_none() && fall.sank.is_none(), "{report}");
        }
    }
}

#[test]
fn a_frozen_tick_cannot_borrow_the_previous_solvers_anchors() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::FrozenOther;
    let report = play
        .motion(|p| {
            p.step(3);
        })
        .unwrap();
    let fall = &report.dolls[0];
    assert_eq!(fall.ticks, [2, 3]);
    assert_eq!(fall.gap.as_ref().unwrap().tick, 2, "{report}");
    assert!(report.find(About::Dolls).is_none(), "{report}");
}

#[test]
fn a_watch_started_frozen_measures_an_implicit_joint_at_its_fastening_scale() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::Implicit;
    play.step(7);
    let game = play.game_mut();
    let world = &mut game.world;
    let child = head(world);
    let joint = world.get::<Joint>(child).unwrap();
    assert!(joint.to_anchor.is_none());
    let parent = joint.to.unwrap();
    let (here, there) = game.physics.joint_anchors(child, joint).unwrap();
    let aligned = world.global(parent) * there - world.global(child) * here;
    world.get_mut::<Transform>(child).unwrap().position += aligned + Vec3::RIGHT * 0.15;
    world.get_mut::<Transform>(parent).unwrap().scale = Vec3::ONE * 2.;
    crate::freeze::begin(world, 1);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let gap = report.dolls[0].gap.as_ref().unwrap_or_else(|| panic!("{report}"));
    assert_eq!((&*gap.bone, gap.tick), ("head", 8));
    assert!((gap.size - 150.).abs() < 0.001, "{report}");
    assert_eq!(report.find(About::Dolls).unwrap().fault, "gap");
}

#[test]
fn starting_a_watch_while_frozen_does_not_replay_the_first_solve() {
    let (_folder, mut play) = start();
    play.step(2);
    let world = &mut play.game_mut().world;
    // Give both the retained aim and the visible pose a measurable excess.
    let head = turn_head(world);
    let JointKind::Limb { middle, axis, aim, .. } = &mut world.get_mut::<Joint>(head).unwrap().kind else {
        unreachable!()
    };
    *aim = *middle * Quat::from_axis_angle(*axis, -95_f64.to_radians());
    crate::freeze::begin(world, 1);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let fall = &report.dolls[0];
    assert_eq!((fall.ticks, fall.steps), ([3; 2], 1));
    assert!(fall.initial.is_none() && fall.first.is_none(), "{report}");
    assert!(fall.under_25.is_none() && fall.under_5.is_none());
    assert_eq!(fall.angle, fall.added);
    let peak = fall.angle.as_ref().unwrap();
    assert_eq!((&*peak.bone, peak.tick, peak.initial), ("head", 3, None));
    assert!((peak.over - 87.).abs() < 0.001);
}

#[test]
fn a_frozen_watch_reports_structural_damage_before_physics_resumes() {
    for problem in ["dynamic body", "collider", "disconnected", "character controller", "attached"] {
        let (_folder, mut play) = start();
        play.step(6);
        let world = &mut play.game_mut().world;
        let child = head(world);
        let age = world.first::<Doll>().unwrap().1.since;
        match problem {
            "dynamic body" => world.get_mut::<Body>(child).unwrap().kind = BodyKind::Kinematic,
            "collider" => {
                world.remove::<Collider>(child);
            }
            "disconnected" => {
                world.remove::<Joint>(child);
            }
            "character controller" => {
                world.insert(child, Character::default());
            }
            _ => world.attach(child, world.find("figure")).unwrap(),
        }
        crate::freeze::begin(world, 1);
        let report = play
            .motion(|p| {
                p.step(1);
            })
            .unwrap();
        assert!(play.game().world.first::<Doll>().is_some());
        assert_eq!(report.dolls.len(), 1);
        let fall = &report.dolls[0];
        assert_eq!((fall.ticks, fall.steps), ([7; 2], age));
        assert!(fall.first.is_none() && fall.sank.is_none());
        let bad = report.find(About::Dolls).unwrap_or_else(|| panic!("{problem}: {report}"));
        assert_eq!((bad.fault, bad.ticks), ("broken", [7; 2]));
        assert!(bad.what.contains("head") && bad.what.contains(problem), "{report}");
        assert_eq!(bad.what.contains("twist"), problem != "attached");
    }
}

#[test]
fn a_one_way_crossing_does_not_count_as_a_sunken_limb() {
    let mut world = World::new();
    let figure = world.spawn("figure");
    let limb = world.spawn("limb");
    world.insert(figure, Doll { phase: DollPhase::Falling, limbs: vec![limb], ..Doll::default() });
    let mut capsule = Collider::capsule(0.1, 0.4);
    capsule.rotation = Quat::from_vectors(Vec3::UP, Vec3::RIGHT);
    let body = Body { velocity: Vec3::UP * 1.5, group: Some(figure), ..Body::dynamic() };
    world.with(limb, Transform::at(Vec3::UP * 0.15)).with(limb, body).with(limb, capsule);
    let board = world.spawn("board");
    world.with(board, Transform::at(Vec3::UP * 0.28)).with(board, Collider::cuboid(Vec3::new(1., 0.02, 1.)).one_way());
    let mut physics = Physics::new();
    physics.gravity = Vec3::ZERO;
    for _ in 0..6 {
        physics.step(&mut world);
    }
    assert!((world.global(limb).origin.y - 0.30).abs() < 0.0001);
    let mut watch = DollObservation::default();
    watch.after(&world, &physics);
    let sank = watch.recorded(&world).unwrap().solved[&limb].depth;
    assert!(sank.is_none(), "{sank:?}");
}

#[test]
fn a_limb_pinned_after_physics_is_reported_on_the_tick_that_shows_it() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::PinHead;
    play.step(6);
    let report = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    let bad = report.find(About::Dolls).unwrap_or_else(|| panic!("{report}"));
    assert_eq!((bad.fault, bad.ticks), ("broken", [7; 2]));
    assert!(bad.what.contains("head") && bad.what.contains("dynamic body"), "{report}");
}

#[test]
fn the_report_names_an_invalid_limb_before_the_solver_drops_its_chain() {
    for change in ["attached", "dynamic body", "character controller"] {
        let (_folder, mut play) = start();
        play.step(6);
        let world = &mut play.game_mut().world;
        let head = turn_head(world);
        match change {
            "attached" => world.attach(head, world.find("figure")).unwrap(),
            "dynamic body" => world.get_mut::<Body>(head).unwrap().kind = BodyKind::Kinematic,
            _ => {
                world.insert(head, Character::default());
            }
        }
        let report = play
            .motion(|p| {
                p.step(1);
            })
            .unwrap();
        assert!(play.game().world.first::<Doll>().is_none());
        let bad = report.find(About::Dolls).unwrap();
        assert_eq!((bad.fault, bad.ticks), ("broken", [7; 2]));
        assert!(bad.what.contains("head") && bad.what.contains(change), "{report}");
        assert_eq!(bad.what.contains("twist -95.0°"), change != "attached");
    }
}

#[test]
fn removing_the_figure_ends_the_fall_without_a_broken_joint() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::RemoveFigure;
    let report = play
        .motion(|p| {
            p.step(9);
        })
        .unwrap();
    assert!(play.game().world.first::<Limb>().is_none());
    assert_eq!(report.dolls[0].ticks, [2, 6]);
    assert!(report.find(About::Dolls).is_none(), "{report}");
}

#[test]
fn a_carrier_projected_down_to_the_floor_is_not_a_visible_leap() {
    let (_folder, mut play) = start();
    let game = play.game_mut();
    game.case = Case::FromHeight;
    let figure = game.world.find("figure").unwrap();
    game.world.get_mut::<Transform>(figure).unwrap().position = Vec3::UP;
    let report = play
        .motion(|p| {
            p.step(12);
        })
        .unwrap();
    assert_eq!(report.dolls[0].ticks, [3, 12]);
    assert!(play.game().world.get::<Transform>(figure).unwrap().position.y < 0.1);
    assert!(report.jumps.is_empty());
    assert!(report.find(About::Figures).is_none(), "{report}");
    report.check().unwrap();

    let (_folder, mut play) = start();
    play.game_mut().case = Case::Leap;
    let report = play
        .motion(|p| {
            p.step(12);
        })
        .unwrap();
    assert_eq!(report.find(About::Figures).unwrap().fault, "leaps");
    assert!(report.dolls.is_empty());
}

#[test]
fn replacing_a_doll_after_one_step_starts_an_independent_fall() {
    let (_folder, mut play) = start();
    play.game_mut().case = Case::Replace;
    let report = play
        .motion(|p| {
            p.step(4);
        })
        .unwrap();
    assert_eq!(report.dolls.iter().map(|f| (f.ticks, f.steps)).collect::<Vec<_>>(), [([2, 2], 1), ([3, 4], 2)]);
    assert!(report.find(About::Dolls).is_none(), "{report}");
}

#[test]
fn a_real_fall_has_the_same_bits_and_rest_time_with_a_watcher() {
    let (folder, mut play) = start();
    let before = play
        .motion(|p| {
            p.step(1);
        })
        .unwrap();
    assert!(before.to_value().get("dolls").is_none());
    assert!(!before.to_string().contains("dolls"));
    let report = play
        .motion(|p| {
            p.step(360);
        })
        .unwrap();
    assert!(report.find(About::Dolls).is_none(), "{report}");
    assert!(report.feet.is_empty(), "{report}");
    assert_eq!(report.dolls.len(), 1);
    let fall = &report.dolls[0];
    assert_eq!(fall.ticks, [2, 361]);
    assert!(fall.gap.as_ref().unwrap().size < GAP && fall.rest_gap.as_ref().unwrap().size < 5.);
    assert!(fall.rest_angle.as_ref().is_none_or(|a| a.over < 5.));
    assert_eq!(fall.rest_s.unwrap(), (fall.rest_tick.unwrap() - 1) as f64 * Tick::DT);
    assert!(fall.rest_s.unwrap() <= 6.);
    let mut plain = Play::<DropTest>::in_folder(folder.path(), 1, None).unwrap().still();
    plain.step(361);
    assert_eq!(plain.hash(), play.hash());
    let game = play.game();
    let (body, _) = game.world.first::<Limb>().unwrap();
    assert!(!game.unused.is_asleep(body));
    assert!(game.physics.is_asleep(body));
    assert!(play.host.session.state.order.dolls.is_none());
    let after = play
        .motion(|p| {
            p.step(2);
        })
        .unwrap();
    assert!(after.dolls[0].rest_s.is_none());
    assert!(after.to_string().contains("already lying"));
    if std::env::var_os("MOTION_PLOTS").is_some() {
        println!("{report}");
    }
}

#[test]
fn a_settled_overlay_uses_the_baked_colliders_even_if_the_figure_changes_scale() {
    let (_folder, mut play) = start();
    play.step(361);
    let mut world = play.game().world.clone();
    let library = play.host.composer.library.figures();
    let (figure, doll) = world.first::<Doll>().unwrap();
    assert_eq!(doll.phase, DollPhase::Lying);
    let limb = doll.limbs[0];
    let original = doll_overlay(&world, &library);
    assert!(!original.lines.is_empty());
    world.get_mut::<Transform>(figure).unwrap().scale = Vec3::ONE * 2.;
    assert_eq!(original, doll_overlay(&world, &library));
    let collider = world.get_mut::<Collider>(limb).unwrap();
    collider.offset += Vec3::RIGHT;
    collider.rotation = Quat::from_vectors(Vec3::UP, Vec3::RIGHT);
    collider.shape = Collider::capsule(0.35, 1.2).shape;
    assert_ne!(original, doll_overlay(&world, &library));
}

/// A joint with known axes. No step between measurements can put a broken one back together.
struct Sample {
    world: World,
    library: Library,
    figure: Entity,
    limbs: [Entity; 3],
    falls: Falls,
}

impl Sample {
    fn new() -> Self {
        Self::with_model("model")
    }

    fn with_model(model: &str) -> Self {
        let mut library = Library::new();
        library.add(model, mannequin());
        library.add_graph("test", "test.toml", "[doll]").unwrap();
        let mut plan = library.make_doll_plan(model, "test", mannequin()).unwrap();
        plan.limbs.truncate(3);
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph(model, "test"));
        let limbs = std::array::from_fn(|_| world.spawn_unnamed());
        for (i, (&entity, part)) in limbs.iter().zip(&mut plan.limbs).enumerate() {
            world.with(entity, Transform::default()).with(entity, Limb { of: figure, part: i as u16 });
            if i == 0 {
                continue;
            }
            part.parent = Some(0);
            part.axis = Vec3::UP;
            part.middle = Quat::IDENTITY;
            part.swing = 10.;
            part.twist = [-10., 20.];
            let kind = JointKind::Limb {
                middle: part.middle,
                axis: part.axis,
                swing: part.swing,
                twist: part.twist,
                aim: Quat::IDENTITY,
                tone: [0., 0.],
            };
            world.insert(entity, Joint { to_anchor: Some(Vec3::ZERO), ..Joint::new(kind, limbs[0]) });
        }
        library.add_doll_plan(model, "test", plan);
        let plan = library.doll_plan(model, "test").unwrap().id;
        world.with(figure, Doll { phase: DollPhase::Falling, plan, limbs: limbs.to_vec(), ..Doll::default() });
        Self { world, library, figure, limbs, falls: Falls::default() }
    }

    fn initial(&mut self, degrees: f32) {
        let joint = self.world.get_mut::<Joint>(self.limbs[1]).unwrap();
        let JointKind::Limb { aim, .. } = &mut joint.kind else { unreachable!() };
        *aim = Transform::default().turned(Vec3::UP, degrees).rotation;
    }

    fn pose(&mut self, tick: u32, twist: f32) {
        self.pose_at(100 + u64::from(tick), tick, twist);
    }

    fn pose_at(&mut self, tick: u64, age: u32, twist: f32) {
        self.world.insert(self.limbs[1], Transform::default().turned(Vec3::UP, twist));
        let doll = self.world.get_mut::<Doll>(self.figure).unwrap();
        let advanced = doll.since != age;
        let asleep = doll.phase == DollPhase::Lying;
        doll.since = age;
        // These poses stand in for completed solver steps. A repeated age is a frozen tick.
        let mut observation = DollObservation::default();
        if advanced {
            let step = observation.sample(&self.world);
            for entity in self.limbs {
                let anchors = self.world.get::<Joint>(entity).and_then(|j| j.to_anchor.map(|other| (j.anchor, other)));
                step.solved.insert(entity, Solved { anchors, asleep, depth: None });
            }
        }
        let beat = Beat { tick, ..Beat::default() };
        self.falls.record(&self.world, &self.library, Some(&observation), &beat);
    }

    fn finish(self) -> (Fall, Vec<Finding>) {
        let mut findings = Vec::new();
        let fall = self.falls.judge(&mut findings).remove(0);
        (fall, findings)
    }
}

/// The parent offset was one metre when fastened, even though it reads half that in the joint.
fn fastened(implicit: bool) -> Sample {
    let mut sample = Sample::new();
    let child = sample.limbs[1];
    sample.world.get_mut::<Joint>(child).unwrap().to_anchor = (!implicit).then_some(Vec3::UP * 0.5);
    sample.world.insert(child, Transform::at(Vec3::UP));
    let mut watch = DollObservation::default();
    let anchors = Some((Vec3::ZERO, Vec3::UP));
    watch.sample(&sample.world).solved.insert(child, Solved { anchors, asleep: false, depth: None });
    sample.falls.record(&sample.world, &sample.library, Some(&watch), &Beat { tick: 7, ..Beat::default() });
    sample
}

#[test]
fn a_frozen_gap_uses_the_held_frames_and_the_current_pose() {
    for implicit in [false, true] {
        let mut sample = fastened(implicit);
        let mut world = std::mem::take(&mut sample.world);
        sample.falls.record(&world, &sample.library, None, &Beat { tick: 8, ..Beat::default() });
        world.get_mut::<Transform>(sample.limbs[1]).unwrap().position.x += 0.12;
        sample.falls.record(&world, &sample.library, None, &Beat { tick: 9, ..Beat::default() });
        let (fall, findings) = sample.finish();
        let gap = fall.gap.unwrap();
        assert_eq!(gap.tick, 9);
        assert!((gap.size - 120.).abs() < 0.001, "{gap:?}");
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].fault, "gap");
    }
}

#[test]
fn a_frozen_joint_does_not_borrow_offsets_from_another_world_or_fastening() {
    use agentengine_reflect::{Reader, load_with, save};
    use std::sync::Arc;

    for change in ["clone", "restore", "anchor", "axis"] {
        let mut sample = fastened(false);
        let child = sample.limbs[1];
        let world = &mut sample.world;
        match change {
            "clone" => *world = world.clone(),
            "restore" => {
                let reader = Reader::strict().give(Arc::new(world.types().clone()));
                *world = load_with::<World>(&save(world), reader).unwrap().0;
            }
            "anchor" => world.get_mut::<Joint>(child).unwrap().to_anchor = None,
            _ => {
                let JointKind::Limb { axis, .. } = &mut world.get_mut::<Joint>(child).unwrap().kind else {
                    unreachable!()
                };
                *axis = Vec3::RIGHT;
            }
        }
        world.get_mut::<Transform>(child).unwrap().position.y = 0.5;
        sample.falls.record(world, &sample.library, None, &Beat { tick: 8, ..Beat::default() });
        let (fall, findings) = sample.finish();
        assert_eq!(fall.ticks, [7, 8], "{change}");
        assert_eq!(fall.gap.unwrap().size, 0., "{change}");
        assert!(findings.is_empty(), "{change}: {findings:?}");
    }
}

#[test]
fn an_implicit_joint_can_be_refused_after_a_good_solve() {
    let mut sample = fastened(true);
    let child = sample.limbs[1];
    let mut watch = DollObservation::default();
    watch.sample(&sample.world).solved.insert(child, Solved { anchors: None, asleep: false, depth: None });
    sample.falls.record(&sample.world, &sample.library, Some(&watch), &Beat { tick: 8, ..Beat::default() });
    sample.world.get_mut::<Transform>(child).unwrap().position.x += 0.12;
    sample.falls.record(&sample.world, &sample.library, None, &Beat { tick: 9, ..Beat::default() });
    let (fall, findings) = sample.finish();
    assert_eq!(fall.gap.unwrap().size, 0.);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!((findings[0].fault, findings[0].ticks), ("broken", [8; 2]));
    assert!(findings[0].what.contains(UNFASTENED));
}

#[test]
fn without_a_solver_or_a_previous_sample_the_fastening_scale_is_unknown() {
    let mut sample = fastened(false);
    sample.falls = Falls::default();
    sample.falls.record(&sample.world, &sample.library, None, &Beat { tick: 8, ..Beat::default() });
    let (fall, findings) = sample.finish();
    assert!(fall.gap.is_none(), "{fall:?}");
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn the_first_solve_is_checked_even_when_most_of_the_twist_was_inherited() {
    let mut sample = Sample::new();
    sample.initial(-55.);
    for (i, degrees) in [-61., -46., -50., -38., -35.5, -26., -21., -18., -13., -10.].into_iter().enumerate() {
        sample.pose(i as u32 + 1, degrees);
    }
    let (fall, findings) = sample.finish();
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!((findings[0].fault, findings[0].ticks), ("angle", [101; 2]));
    assert!((findings[0].size - 51.).abs() < 0.001);
    let near = |a: Option<JointAngle>, over: f32, tick: u64| {
        let a = a.unwrap();
        assert_eq!(a.tick, tick);
        assert!((a.over - over).abs() < 0.001, "{a:?}");
    };
    near(fall.initial, 45_f32, 101);
    near(fall.first, 51., 101);
    near(fall.angle, 51., 101);
    let added = fall.added.unwrap();
    assert!((added.added - 6.).abs() < 0.001);
    assert!((added.initial.unwrap() - 45.).abs() < 0.001);
    near(Some(added), 51., 101);
    near(fall.after_six, 11., 107);
    assert_eq!(fall.under_25, Some(Recovery { tick: 106, steps: 6 }));
    assert_eq!(fall.under_5, Some(Recovery { tick: 109, steps: 9 }));
}

#[test]
fn the_whole_first_peak_counts_even_if_the_clip_started_farther_out() {
    for (model, bound) in [("model", 25.), ("mannequin", 40.)] {
        for delta in [-0.1, 0.1] {
            let mut sample = Sample::with_model(model);
            sample.initial(-70.);
            sample.pose(1, -10. - bound - delta);
            sample.pose(2, 0.);
            let (fall, findings) = sample.finish();
            assert!(fall.added.is_none());
            assert_eq!(findings.is_empty(), delta < 0., "{model} {delta}: {fall:?}");
            if let Some(bad) = findings.first() {
                assert_eq!((bad.fault, bad.ticks), ("angle", [101; 2]));
            }
        }
    }
}

#[test]
fn every_originally_affected_side_must_be_back_at_the_same_time() {
    let mut sample = Sample::new();
    sample.initial(-20.);
    let other = sample.limbs[2];
    let joint = sample.world.get_mut::<Joint>(other).unwrap();
    let JointKind::Limb { aim, .. } = &mut joint.kind else { unreachable!() };
    *aim = Transform::default().turned(Vec3::UP, 30.).rotation;
    for (i, (a, b)) in [(0., 28.), (-20., 0.), (0., 0.)].into_iter().enumerate() {
        sample.world.insert(other, Transform::default().turned(Vec3::UP, b));
        sample.pose(i as u32 + 1, a);
    }
    let (fall, findings) = sample.finish();
    assert!(findings.is_empty());
    assert_eq!(fall.under_5, Some(Recovery { tick: 103, steps: 3 }));
    assert_eq!(fall.added.unwrap().tick, 102);
}

#[test]
fn the_initial_pose_and_first_solve_share_a_tick_and_a_freeze_does_not_age_the_fall() {
    let mut sample = Sample::new();
    sample.initial(-55.);
    for tick in 101..=109 {
        sample.pose_at(tick, 1, -31.);
    }
    sample.pose_at(110, 2, -11.);
    assert_eq!(sample.falls.seen.len(), 1);
    let (fall, findings) = sample.finish();
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(fall.under_25, Some(Recovery { tick: 101, steps: 1 }));
    assert_eq!(fall.under_5, Some(Recovery { tick: 110, steps: 2 }));
    let value = super::super::text::fall_value(&fall);
    assert_eq!(value["initial"]["tick"], 101);
    assert_eq!(value["first"]["tick"], 101);
    assert_eq!(value["under_5_steps"], 2);
    assert_eq!(value["under_5_tick"], 110);
    assert_eq!(value["steps"], 2);
    assert!(fall.after_six.is_none());
}

#[test]
fn no_inheritance_for_the_other_side_axis_bone_or_a_second_excursion() {
    for which in ["opposite", "swing", "other", "again"] {
        let mut sample = Sample::new();
        sample.initial(-70.);
        sample.pose(1, if which == "again" { 0. } else { -30. });
        let other = sample.limbs[2];
        if which == "other" {
            sample.world.insert(other, Transform::default().turned(Vec3::UP, -45.));
        }
        if which == "swing" {
            sample.world.insert(sample.limbs[0], Transform::default().turned(Vec3::RIGHT, 45.));
            sample.world.insert(other, Transform::default().turned(Vec3::RIGHT, 45.));
        }
        sample.pose(
            2,
            match which {
                "opposite" => 55.,
                "again" => -45.,
                _ => -30.,
            },
        );
        let (fall, findings) = sample.finish();
        assert_eq!(findings.len(), 1, "{which}: {fall:?}");
        assert_eq!(findings[0].fault, "angle");
        assert_eq!(findings[0].ticks, [102; 2], "{which}");
        assert!((fall.added.unwrap().added - 35.).abs() < 0.001, "{which}");
        if which == "swing" {
            assert!(findings[0].what.contains("swing"));
        }
    }
}

#[test]
fn a_short_script_cannot_hide_a_bad_rest_or_a_missing_joint() {
    let mut sample = Sample::new();
    sample.pose(1, 42.);
    sample.world.get_mut::<Doll>(sample.figure).unwrap().phase = DollPhase::Lying;
    sample.world.get_mut::<Transform>(sample.limbs[2]).unwrap().position.x = 0.009;
    sample.pose(2, 27.);
    let (fall, findings) = sample.finish();
    assert!(fall.angle.unwrap().over > 21.);
    assert!(fall.rest_angle.unwrap().over < 8.);
    for fault in ["angle", "gap"] {
        assert!(findings.iter().any(|f| f.fault == fault && f.ticks == [102; 2] && f.what.contains("at rest")));
    }
    let mut sample = Sample::new();
    sample.world.remove::<Joint>(sample.limbs[1]);
    sample.pose(1, 0.);
    assert_eq!(sample.finish().1[0].fault, "broken");
}

#[test]
fn changing_a_live_limb_scale_does_not_refasten_the_anchors_in_the_report() {
    // First double a parent with a 550 mm offset. Then fasten both ends at non-unit
    // scales and move the child after the solve, so the real gap must still be seen.
    for (parent_scale, child_scale, own, moved) in
        [(1., 1., Vec3::ZERO, 0.), (2., 1., Vec3::ZERO, 0.), (2., 1.5, Vec3::RIGHT * 0.1, 0.12)]
    {
        let mut sample = Sample::new();
        let [parent, child, _] = sample.limbs;
        let world = &mut sample.world;
        for limb in sample.limbs {
            world.with(limb, Body { group: Some(sample.figure), ..Body::dynamic() }).with(limb, Collider::ball(0.02));
        }
        let other = Vec3::UP * 0.55;
        let joint = world.get_mut::<Joint>(child).unwrap();
        joint.anchor = own;
        joint.to_anchor = Some(other);
        world.get_mut::<Transform>(parent).unwrap().scale = Vec3::ONE * parent_scale;
        world.insert(child, Transform::at(other * parent_scale - own * child_scale).scaled(Vec3::ONE * child_scale));
        let mut physics = Physics::new();
        physics.gravity = Vec3::ZERO;
        physics.step(world);
        assert!(physics.joint_force(child).is_some());
        world.get_mut::<Transform>(parent).unwrap().scale = Vec3::new(1., 2. / parent_scale as f32, 1.);
        world.get_mut::<Transform>(child).unwrap().scale = Vec3::new(0.5, 1., 1.);
        physics.sync(world);
        assert!(physics.joint_force(child).is_some());
        let mut watch = DollObservation::default();
        watch.after(world, &physics);
        world.get_mut::<Transform>(child).unwrap().position.z += moved;
        sample.falls.record(world, &sample.library, Some(&watch), &Beat { tick: 7, ..Beat::default() });
        // A frozen tick leaves the same scaled offsets fastened in the solver.
        watch.clear();
        sample.falls.record(world, &sample.library, Some(&watch), &Beat { tick: 8, ..Beat::default() });
        let (fall, findings) = sample.finish();
        let gap = fall.gap.unwrap();
        assert!((gap.size - f64::from(moved) * 1000.).abs() < 0.001, "{gap:?}");
        assert_eq!(findings.iter().any(|f| f.fault == "gap"), moved > 0.);
        assert!(!findings.iter().any(|f| f.fault == "broken"));
    }
}

#[test]
fn sinking_uses_the_solid_floor_and_not_the_world_origin_or_another_limb() {
    let mut sample = Sample::new();
    let mut physics = Physics::new();
    let floor = sample.world.spawn("floor");
    sample.world.with(floor, Transform::at(Vec3::UP * 3.5)).with(floor, Collider::cuboid(Vec3::new(10., 1., 10.)));
    let sensor = sample.world.spawn("sensor");
    sample.world.with(sensor, Transform::at(Vec3::UP * 4.2)).with(sensor, Collider::ball(1.).sensor());
    let wall = sample.world.spawn("wall");
    sample
        .world
        .with(wall, Transform::at(Vec3::new(0.51, 4., 0.)))
        .with(wall, Collider::cuboid(Vec3::new(1., 4., 10.)));
    let shape = Collider::capsule(0.15, 0.4);
    let fast = Body { velocity: Vec3::UP * 90., ..Body::dynamic() };
    let root = sample.limbs[0];
    sample.world.with(root, shape.clone()).with(root, fast);
    for entity in sample.limbs {
        sample.world.insert(entity, Transform::at(Vec3::UP * 4.1));
    }
    physics.sync(&mut sample.world);
    sample.world.insert(root, Transform::at(Vec3::UP * 4.3));
    physics.sync(&mut sample.world);
    assert!(depth(&physics, root).is_none());
    sample.world.insert(root, Transform::at(Vec3::UP * 4.1));
    physics.sync(&mut sample.world);
    let beat = Beat { tick: 51, ..Beat::default() };
    let mut observation = DollObservation::default();
    observation.after(&sample.world, &physics);
    sample.falls.record(&sample.world, &sample.library, Some(&observation), &beat);
    let (fall, findings) = sample.finish();
    assert!((fall.sank.unwrap().size - 100.).abs() < 0.1);
    for fault in ["sank", "flew"] {
        assert!(findings.iter().any(|f| f.fault == fault && f.ticks == [51; 2]), "{findings:?}");
    }
}

#[test]
fn a_recording_only_counts_the_solid_parts_the_limb_can_hit() {
    use crate::physics::{Piece, Shape};
    let mut sample = Sample::new();
    let mut physics = Physics::new();
    let floor = sample.world.spawn("shelf, wall and floor");
    let part = |offset, size| Piece { shape: Shape::Box { size }, offset, rotation: Quat::IDENTITY };
    let mut geometry: Collider = Shape::Compound {
        parts: vec![
            part(Vec3::DOWN * 0.5, Vec3::new(4., 1., 4.)),
            part(Vec3::UP * 0.25, Vec3::new(2., 0.1, 2.)),
            part(Vec3::new(0.51, 1., 0.), Vec3::new(1., 2., 4.)),
        ],
    }
    .into();
    geometry.layers = "floor".into();
    geometry.hits = "floor".into();
    sample.world.with(floor, Transform::default()).with(floor, geometry);
    let mut shape = Collider::capsule(0.15, 0.4);
    shape.layers = "figure".into();
    shape.hits = "floor".into();
    let root = sample.limbs[0];
    sample.world.with(root, shape).with(root, Transform::at(Vec3::UP * 0.10));
    let mut watch = DollObservation::default();
    for (hits, height, expected) in [("floor", 0.1, None), ("figure", 0.1, Some(0.1)), ("figure", 0., Some(0.2))] {
        sample.world.get_mut::<Collider>(floor).unwrap().hits = hits.into();
        sample.world.insert(root, Transform::at(Vec3::UP * height));
        physics.sync(&mut sample.world);
        watch.after(&sample.world, &physics);
        let got = watch.recorded(&sample.world).unwrap().solved[&root].depth;
        assert_eq!(got.is_some(), expected.is_some(), "{hits} {height} {got:?}");
        if let Some(amount) = expected {
            assert!((got.unwrap() - amount).abs() < 1e-5, "{height} {got:?}");
        }
    }
}

#[test]
fn the_inside_probe_is_measured_to_the_floor_even_with_a_shelf_over_it() {
    let mut world = World::new();
    let floor = world.spawn("floor");
    world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(2., 1., 2.)));
    let shelf = world.spawn("shelf");
    world.with(shelf, Transform::at(Vec3::UP * 0.25)).with(shelf, Collider::cuboid(Vec3::new(2., 0.1, 2.)));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    // The lower cap centre is 50 mm below the floor and the cap reaches 150 mm farther.
    let limb = world.spawn("limb");
    world.with(limb, Transform::default()).with(limb, Collider::capsule(0.15, 0.4));
    physics.sync(&mut world);
    let sank = depth(&physics, limb).unwrap();
    assert!((sank - 0.2).abs() < 1e-5, "{sank}");
}

#[test]
fn sinking_is_perpendicular_to_a_slope_on_both_sides_of_its_surface() {
    let mut world = World::new();
    let floor = world.spawn("slope");
    let slope = Transform::default().turned(Vec3::RIGHT, 30.);
    let normal = slope.rotation * Vec3::UP;
    world.with(floor, slope).with(floor, Collider::cuboid(Vec3::new(4., 1., 4.)));
    let mut physics = Physics::new();
    physics.sync(&mut world);
    let shape = Collider::capsule(0.15, 0.4);
    for (distance, expected) in [(0.60, 0.10), (0.50, 0.20)] {
        let place = Transform { position: normal * distance, ..slope };
        let limb = world.spawn_unnamed();
        world.with(limb, place).with(limb, shape.clone()).with(limb, Body::dynamic());
        physics.sync(&mut world);
        let sank = depth(&physics, limb).unwrap();
        assert!((sank - expected).abs() < 1e-5, "{sank}");
    }
}

#[test]
fn the_twelfth_tick_is_the_last_one_with_an_allowance() {
    let mut sample = Sample::new();
    sample.initial(-30.);
    for tick in 1..=12 {
        sample.pose(tick, -30.);
    }
    assert!(sample.falls.seen[0].fall.added.is_none());
    sample.pose(13, -30.);
    let (fall, findings) = sample.finish();
    assert!(findings.is_empty());
    let added = fall.added.unwrap();
    assert_eq!(added.tick, 113);
    assert!((added.over - 20.).abs() < 0.001);
    assert!(fall.under_5.is_none());

    // A watcher that joined halfway through cannot know how far the joint has already returned.
    let mut sample = Sample::new();
    sample.initial(-55.);
    sample.pose(3, -55.);
    let (fall, findings) = sample.finish();
    assert!(fall.initial.is_none() && fall.first.is_none());
    assert_eq!(fall.angle, fall.added);
    assert_eq!(findings[0].ticks, [103; 2]);
}

#[test]
fn waking_does_not_restore_an_allowance_from_the_original_pose() {
    let mut sample = Sample::new();
    sample.initial(-55.);
    sample.world.get_mut::<Doll>(sample.figure).unwrap().resumed = true;
    sample.pose(1, -55.);
    let (fall, findings) = sample.finish();
    assert!(fall.initial.is_none());
    assert_eq!(fall.first, fall.added);
    assert_eq!(findings[0].fault, "angle");
}

#[test]
fn the_limbs_of_a_replaced_plan_cannot_be_attributed_to_the_new_one() {
    let mut sample = Sample::new();
    sample.world.get_mut::<Doll>(sample.figure).unwrap().plan = 0;
    sample.pose(1, -55.);
    assert!(sample.falls.seen.is_empty());
}

#[test]
fn a_wake_an_edit_and_a_rewind_start_separate_observations() {
    let mut sample = Sample::new();
    sample.pose(1, 0.);
    sample.world.get_mut::<Doll>(sample.figure).unwrap().phase = DollPhase::Lying;
    sample.pose(2, 0.);
    sample.world.get_mut::<Doll>(sample.figure).unwrap().phase = DollPhase::Falling;
    sample.pose(3, 0.);
    for (tick, broken) in [(104, true), (99, false)] {
        let beat = Beat { tick, broken, ..Beat::default() };
        sample.falls.record(&sample.world, &sample.library, None, &beat);
    }
    let mut findings = Vec::new();
    let falls = sample.falls.judge(&mut findings);
    assert!(findings.is_empty());
    assert_eq!(falls.iter().map(|f| f.ticks).collect::<Vec<_>>(), [[101, 102], [103; 2], [104; 2], [99; 2]]);
    assert_eq!(falls[0].rest_tick, Some(102));
    assert!(falls[1..].iter().all(|f| f.rest_tick.is_none()));
}

#[test]
fn an_unfinished_fall_is_only_bad_at_the_deadline() {
    let mut sample = Sample::new();
    sample.pose(359, 0.);
    assert!(sample.finish().1.is_empty());
    let mut sample = Sample::new();
    sample.pose(360, 0.);
    let (_, findings) = sample.finish();
    assert_eq!(findings[0].fault, "awake");
    assert_eq!(findings[0].ticks, [460; 2]);
}

#[test]
fn the_worst_angle_can_be_improving_while_another_joint_gets_worse() {
    let mut sample = Sample::new();
    sample.initial(-55.);
    sample.world.insert(sample.limbs[2], Transform::default().turned(Vec3::RIGHT, 21.));
    sample.pose(1, -34.);
    sample.pose(2, -15.);
    let (fall, findings) = sample.finish();
    assert!(findings.is_empty());
    let raw = fall.angle.as_ref().unwrap();
    assert_eq!(raw.axis, "twist");
    assert!((raw.initial.unwrap() - 45.).abs() < 0.001);
    assert!((raw.over - 24.).abs() < 0.001);
    assert_eq!(raw.added, 0.);
    let added = fall.added.as_ref().unwrap();
    assert_ne!(raw.bone, added.bone);
    assert_eq!(added.axis, "swing");
    assert_eq!(added.initial, Some(0.));
    assert!((added.added - 11.).abs() < 0.001);
    let report = super::super::text::fall_value(&fall);
    assert_eq!(report["angle"]["initial_degrees"], 45.);
    assert_eq!(report["angle"]["added_degrees"], 0.);
    assert_eq!(report["added"]["added_degrees"], 11.);
}

#[test]
fn checking_a_file_before_adding_it_to_a_game_lists_its_limbs() {
    let (folder, mut play) = start();
    let path = folder.path().join("figure.glb");
    std::fs::write(&path, agentengine_animation::MANNEQUIN).unwrap();
    let report = play.host.scene_verb("check", &json!({"model": path})).unwrap().unwrap();
    let text = report["model"].as_str().unwrap();
    let table = text.split_once("doll, ").unwrap().1;
    assert!(table.contains("limits from 6 clips"));
    assert!(table.contains("head"));
    assert!(table.contains("mass kg"));
    if std::env::var_os("MOTION_PLOTS").is_some() {
        println!("doll, {table}");
    }
}
