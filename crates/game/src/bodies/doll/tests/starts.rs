//! Getting up from falls in the middle of the clips of the kits, on even and on rough ground.
use super::super::rise::request_rise;
use super::*;
use agentengine_assets::{Model, read_gltf};

const PERSON: &str = "kits/animation/person/assets/animations/person.glb";
const MODELS: [(&str, &str); 2] = [
    ("mannequin", "crates/animation/assets/mannequin.glb"),
    ("knight", "kits/character/knight/assets/models/knight.glb"),
];
const MOVES: [&str; 16] = [
    "run",
    "idle",
    "strike",
    "jump",
    "hurt",
    "walk_back",
    "sprint",
    "kick",
    "crouch",
    "fall",
    "roll",
    "cast",
    "leap",
    "dodge",
    "wave",
    "sit",
];

fn model(path: &str) -> Model {
    let bytes = std::fs::read(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    read_gltf(path, &bytes, |_| None).unwrap().model
}

fn figures(path: &str) -> animation::Library {
    figures_with(path, "")
}
/// With more to say about both clips to stand up with.
fn figures_with(path: &str, more: &str) -> animation::Library {
    let mut figures = animation::Library::new();
    let mesh = model(path);
    figures.add("mannequin", &mesh);
    figures.share_clips("person", &model(PERSON));
    let clips = ["rise", "rise_back"].map(|clip| format!("[clips.{clip}]\nroot = 'keep'\n{more}\n"));
    let graph = format!("clips_from = 'person'\n{}[doll]", clips.concat());
    figures.add_graph("move", "move.toml", &graph).unwrap();
    let plan = figures.make_doll_plan("mannequin", "move", &mesh).unwrap();
    figures.add_doll_plan("mannequin", "move", plan);
    figures
}

/// In the middle of a clip, turned by `start` radians, pushed forward and to a side.
fn fallen(figures: &animation::Library, clip: &str, start: usize) -> (Scene, Entity) {
    fallen_in(Scene::new(), 0., figures, clip, start)
}
/// The same so high above the ground of this scene.
fn fallen_in(mut scene: Scene, above: f32, figures: &animation::Library, clip: &str, start: usize) -> (Scene, Entity) {
    let figure = scene.figure("move");
    let turn = Quat::from_axis_angle(Vec3::UP, start as f64);
    let world = &mut scene.world;
    world.get_mut::<Character>(figure).unwrap().velocity = turn * (Vec3::BACK * 2.);
    let mut animator = Animator::with_graph("mannequin", "move");
    animator.play(clip, 0.);
    world.insert(figure, animator);
    world.insert(figure, Transform { rotation: turn, ..Transform::at(Vec3::UP * 0.02) });
    for _ in 0..18 {
        scene.animate(figures);
    }
    let world = &mut scene.world;
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    let whole = world.global(figure);
    let places = figures.limb_places(world, figure).unwrap();
    let mut low = 0_f64;
    for (place, limb) in places.iter().zip(&plan.limbs) {
        let at = whole * place.matrix();
        let size = at.basis.get_scale();
        for end in [limb.a, limb.b] {
            low = low.min((at * end).y() - f64::from(limb.radius * size.x.max(size.y).max(size.z)));
        }
    }
    world.get_mut::<Transform>(figure).unwrap().position.y += above - low as f32;
    let chest = &plan.limbs[1];
    let at = world.global(figure) * places[1].matrix() * ((chest.a + chest.b) * 0.5);
    let side = 40. - 10. * (start % 8) as f32;
    begin(world, figures, figure, Blow { way: Vec3::new(side, 20., -60.), at }).unwrap();
    for _ in 0..480 {
        scene.tick(figures);
    }
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
    (scene, figure)
}

/// Where the bones are. The ones above the hips show nothing and stand for the hips.
fn points(figures: &animation::Library, world: &World, figure: Entity) -> Vec<Vec3> {
    let bones = &figures.rig("mannequin").unwrap().skeleton.bones;
    let mut places = figures.pose(world, figure).unwrap().places(&figures.rig("mannequin").unwrap().skeleton);
    let hips = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
    let mut above = bones[hips].parent;
    while let Some(bone) = above {
        places[bone] = places[hips];
        above = bones[bone].parent;
    }
    places.into_iter().map(|place| (world.global(figure) * place).origin).collect()
}

fn largest(all: impl IntoIterator<Item = f64>) -> f64 {
    all.into_iter().fold(0., f64::max)
}

/// Metres in a tick for each bone.
fn moves(from: &[Vec3], to: &[Vec3]) -> Vec<Vec3> {
    from.iter().zip(to).map(|(a, b)| *b - *a).collect()
}
fn apart(a: &[Vec3], b: &[Vec3]) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| a.distance_to(*b)).collect()
}

/// As the game does it after each step.
fn plant_feet(scene: &mut Scene, figures: &animation::Library) {
    let Scene { world, solver, .. } = scene;
    animation::plant_feet_on(world, figures, Tick::DT, |entity, from, depth| {
        let hit = solver.ray(from, Vec3::DOWN, depth as f32, &Filter::all().without(entity))?;
        Some(animation::Floor { point: hit.point, normal: hit.normal, moved: Vec3::ZERO })
    });
}

/// The figure gets up, and it has [`Feet`](animation::Feet). No joint sinks further than this below the ground through the origin, or below where it lay and
/// where the clip has it, and the way to the clip moves none faster than `fast`.
fn rise(figures: &animation::Library, mut scene: Scene, figure: Entity, normal: Vec3, [deep, fast]: [f64; 2]) {
    let deepest = |all: &[Vec3]| all.iter().map(|p| normal.dot(*p)).fold(0., f64::min);
    let before = points(figures, &scene.world, figure);
    scene.world.insert(figure, animation::Feet::default());
    request_rise(&mut scene.world, figures, figure).unwrap();
    scene.tick(figures);
    plant_feet(&mut scene, figures);
    assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
    let bytes = save(&scene);
    scene.solver.apart(figure, &[]);
    assert_eq!(save(&scene), bytes, "nothing is left of the limbs");
    let mut shown = points(figures, &scene.world, figure);
    assert!(largest(apart(&before, &shown)) < 0.002);
    // The same clip at the same place and times without what was kept of the fall.
    let mut plain = scene.world.clone();
    plain.remove::<Doll>(figure);
    let mut clip = points(figures, &plain, figure);
    let floor = deepest(&shown).min(deepest(&clip)) - deep;
    let mut other = scene.reload();
    let (mut rose, mut ticks) = (0, 0);
    while scene.world.has::<Doll>(figure) {
        for scene in [&mut scene, &mut other] {
            scene.tick(figures);
            plant_feet(scene, figures);
        }
        ticks += 1;
        assert_eq!(state_hash(&scene), state_hash(&other), "{ticks}");
        figures.animate_collect(&mut plain, Tick::DT, 0, &Default::default());
        let (now, meant) = (points(figures, &scene.world, figure), points(figures, &plain, figure));
        let playing = &scene.world.get::<Animator>(figure).unwrap().playing[0];
        if playing.time < 0. {
            assert!(deepest(&now) > floor, "{ticks}: {} {floor}", deepest(&now));
        }
        let added = largest(apart(&moves(&shown, &now), &moves(&clip, &meant)));
        rose += usize::from(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
        // The clip that follows it fades in without the plain one.
        assert!(rose > 0 || added < fast, "{ticks}: {added}");
        (shown, clip) = (now, meant);
        assert!(ticks < 600);
    }
    assert_eq!(rose, 1);
}

#[test]
fn figures_come_to_the_clip_over_the_ground_and_not_through_it() {
    for ((_, path), starts) in MODELS.into_iter().zip([[7, 12], [6, 8]]) {
        let figures = figures(path);
        for (start, tilt) in starts.into_iter().flat_map(|start| [(start, 0_f64), (start, 20.)]) {
            let mut scene = Scene::new();
            let slope = Quat::from_axis_angle(Vec3::RIGHT, tilt.to_radians());
            let normal = slope * Vec3::UP;
            let floor = scene.world.find("floor").unwrap();
            let place = Transform { position: normal * -0.5, rotation: slope, ..Transform::default() };
            scene.world.insert(floor, place);
            let above = if tilt == 0. { 0. } else { 0.3 };
            let (scene, figure) = fallen_in(scene, above, &figures, MOVES[start], start);
            // On the slope the limbs of one of them have further to go than the longest fade is made for.
            rise(&figures, scene, figure, normal, [0.06, if tilt == 0. { 0.045 } else { 0.055 }]);
        }
    }
}

#[test]
fn a_clip_that_has_no_floor_lets_a_figure_stand_up() {
    let hips = ["", "floor = false"].map(|more| {
        let figures = figures_with(MODELS[0].1, more);
        let (scene, figure) = fallen(&figures, "strike", 2);
        let mut world = scene.world.clone();
        world.remove::<Doll>(figure);
        world.get_mut::<Animator>(figure).unwrap().stand_up("rise_back", 0.);
        let hips = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
        let high = points(&figures, &world, figure)[hips].y() - world.global(figure).origin.y();
        rise(&figures, scene, figure, Vec3::UP, [0.06, 0.045]);
        high
    });
    assert!((hips[0] - hips[1]).abs() > 0.01, "the floor makes no difference: {hips:?}");
}

/// The most that a joint moves in a tick while a figure gets up and the pose of its clip moves too. `around` off takes
/// the ways around the body away.
fn moved_over(figures: &animation::Library, start: usize, what: &str, around: bool) -> f64 {
    let (mut scene, figure) = fallen(figures, MOVES[start], start);
    let animator = scene.world.get_mut::<Animator>(figure).unwrap();
    match what {
        "stands up" => _ = animator.stand_up("crouch", 0.8),
        _ => request_rise(&mut scene.world, figures, figure).unwrap(),
    }
    scene.tick(figures);
    let doll = scene.world.get_mut::<Doll>(figure).unwrap();
    assert_eq!(doll.phase, DollPhase::Rising);
    if !around {
        doll.kept.iter_mut().step_by(3).filter(|row| row[3] <= 1. && row[3] > 0.).for_each(|row| row[3] = 0.);
    }
    let mut shown = points(figures, &scene.world, figure);
    let mut most = 0_f64;
    for tick in 0..90 {
        let animator = scene.world.get_mut::<Animator>(figure).unwrap();
        match what {
            "covered" if tick == 35 => _ = animator.play("crouch", 0.4),
            "waves" if tick == 0 => _ = animator.play_on("spine", "wave", 0.2),
            _ => {}
        }
        scene.tick(figures);
        let now = points(figures, &scene.world, figure);
        most = most.max(largest(apart(&shown, &now)));
        shown = now;
    }
    most
}

#[test]
fn no_limb_jumps_around_the_body_when_the_pose_of_the_clip_moves() {
    let figures = figures(MODELS[0].1);
    for (what, start) in [("stands up", 7), ("covered", 7), ("covered", 12)] {
        let [around, straight] = [true, false].map(|around| moved_over(&figures, start, what, around));
        assert!(around < straight * 1.1, "{what} {start}: {around} m in a tick instead of {straight}");
    }
}

#[test]
fn a_blow_during_the_fade_lets_it_fall_from_the_picture_shown() {
    let figures = figures(MODELS[0].1);
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    let limbs = |world: &World| -> Vec<Vec3> {
        let all = points(&figures, world, world.first::<Animator>().unwrap().0);
        plan.limbs.iter().map(|limb| all[limb.bone]).collect()
    };
    for (ticks, early) in [(1, false), (15, false), (15, true)] {
        let (mut scene, figure) = fallen(&figures, "idle", 1);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        for _ in 0..=ticks {
            scene.tick(&figures);
        }
        assert!(scene.world.get::<Animator>(figure).unwrap().playing[0].time < 0.);
        let shown = limbs(&scene.world);
        let mut plain = scene.world.clone();
        plain.get_mut::<Doll>(figure).unwrap().kept.clear();
        assert!(largest(apart(&shown, &limbs(&plain))) > 0.2, "the clip alone has to look different");
        begin(&mut scene.world, &figures, figure, Blow::default()).unwrap();
        assert_eq!(limbs(&scene.world), shown);
        if early {
            scene.animate(&figures);
            step(&mut scene.world, &mut scene.solver, &figures, true, 0);
        } else {
            scene.tick(&figures);
        }
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert_eq!((doll.phase, doll.limbs.len()), (DollPhase::Falling, plan.limbs.len()));
        let bodies: Vec<_> =
            doll.limbs.iter().map(|&limb| scene.world.get::<Transform>(limb).unwrap().position).collect();
        // One tick of the fade and one of the solver.
        assert!(largest(apart(&shown, &bodies)) < 0.05, "{}", largest(apart(&shown, &bodies)));
        assert!(largest(apart(&bodies, &limbs(&scene.world))) < 0.05);
        for _ in 0..480 {
            assert!(!scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
            scene.tick(&figures);
        }
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Lying);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        let doll = scene.world.get::<Doll>(figure).unwrap();
        assert_eq!(doll.phase, DollPhase::Rising, "{}", doll.problem);
    }
}

#[test]
fn the_clip_begins_along_the_limbs_that_lie_there() {
    let figures = figures(MODELS[0].1);
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    for start in [1, 3] {
        let (mut scene, figure) = fallen(&figures, "idle", start);
        let lay = points(&figures, &scene.world, figure);
        request_rise(&mut scene.world, &figures, figure).unwrap();
        scene.tick(&figures);
        assert_eq!(scene.world.get::<Doll>(figure).unwrap().phase, DollPhase::Rising);
        scene.world.get_mut::<Doll>(figure).unwrap().kept.clear();
        let clip = points(&figures, &scene.world, figure);
        let hips = plan.limbs[0].bone;
        // No other turn about the hips would bring them closer.
        let (mut along, mut across) = (0., 0.);
        for limb in &plan.limbs {
            let (a, b) = (lay[limb.bone] - lay[hips], clip[limb.bone] - clip[hips]);
            along += a.x() * b.x() + a.z() * b.z();
            across += a.z() * b.x() - a.x() * b.z();
        }
        assert!(along > 0. && (across / along).abs() < 0.02, "{start}: {along} {across}");
    }
}

/// Ground on which a capsule has no room right over the hips of most who lie there.
fn rough(place: &str) -> Scene {
    let mut scene = Scene::new();
    let world = &mut scene.world;
    let mut put = |at: Vec3, turn: Quat, size: Vec3| {
        let solid = world.spawn("solid");
        world.with(solid, Transform { rotation: turn, ..Transform::at(at) }).with(solid, Collider::cuboid(size));
    };
    let ahead = |k: i32, way: f64| Vec3::BACK * (f64::from(k) * way);
    match place {
        "stairs" => (-20..=20).for_each(|k| {
            put(ahead(k, 0.3) + Vec3::UP * (f64::from(k) * 0.17 - 1.), Quat::IDENTITY, Vec3::new(8., 2., 0.3));
        }),
        "kerbs" => (-8..=8).for_each(|k| put(ahead(k, 0.8), Quat::IDENTITY, Vec3::new(12., 0.12, 0.15))),
        "tiles" => (0..289).for_each(|k| {
            let (x, z) = (k % 17 - 8, k / 17 - 8);
            let axis = if k % 2 == 0 { Vec3::RIGHT } else { Vec3::BACK };
            let turn = Quat::from_axis_angle(axis, 6_f64.to_radians());
            put(ahead(z, 0.6) + Vec3::RIGHT * (f64::from(x) * 0.6), turn, Vec3::new(0.6, 0.1, 0.6));
        }),
        _ => (0..4).for_each(|k| {
            let turn = Quat::from_axis_angle(Vec3::UP, f64::from(k) * std::f64::consts::FRAC_PI_2);
            put(turn * Vec3::new(0., 1.5, 1.05), turn, Vec3::new(2.2, 3., 0.1));
        }),
    }
    if place == "stairs" {
        world.despawn(world.find("floor").unwrap());
    }
    scene
}

/// Why some of the sixteen that fell there do not get up within ten seconds.
fn risen(figures: &animation::Library, place: &str) -> Vec<String> {
    let mut faults = Vec::new();
    for start in 0..16 {
        let above = if place == "walls" { 0. } else { 0.3 };
        let (mut scene, figure) = fallen_in(rough(place), above, figures, MOVES[start], start);
        request_rise(&mut scene.world, figures, figure).unwrap();
        let rises = (0..600).any(|_| {
            scene.tick(figures);
            scene.world.get::<Doll>(figure).is_none_or(|doll| doll.phase == DollPhase::Rising)
        });
        if !rises {
            faults.push(format!("{start}: {}", scene.world.get::<Doll>(figure).unwrap().problem));
        }
    }
    faults
}

#[test]
fn figures_get_up_on_stairs_between_kerbs_on_tiles_and_near_walls() {
    let figures = figures(MODELS[0].1);
    for place in ["stairs", "kerbs", "tiles", "walls"] {
        let faults = risen(&figures, place);
        assert!(faults.len() <= 1, "{place}: {faults:?}");
    }
}
