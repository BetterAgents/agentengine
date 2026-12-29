//! Sixteen falls each of three figures with the clips of the kits, and what getting up adds to the movement of the clip.
use super::super::rise::request_rise;
use super::*;
use agentengine_assets::{Model, read_gltf};

const PERSON: &str = "kits/animation/person/assets/animations/person.glb";
const MODELS: [(&str, &str, [&str; 16]); 3] = [
    ("mannequin", "crates/animation/assets/mannequin.glb", MOVES),
    ("knight", "kits/character/knight/assets/models/knight.glb", MOVES),
    (
        "robot",
        "kits/character/robot/assets/models/robot.glb",
        [
            "idle",
            "walk",
            "walk_back",
            "run",
            "turn_left",
            "turn_right",
            "jump",
            "fall",
            "land",
            "strike",
            "strike_2",
            "heavy",
            "hurt",
            "hurt_hard",
            "die",
            "wave",
        ],
    ),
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

fn figures(name: &str, path: &str) -> animation::Library {
    let mut figures = animation::Library::new();
    let mesh = model(path);
    figures.add("mannequin", &mesh);
    let mut graph = "[clips.rise]\nroot = 'keep'\n[doll]\n".to_owned();
    if name != "robot" {
        figures.share_clips("person", &model(PERSON));
        graph = format!("clips_from = 'person'\n[clips.rise_back]\nroot = 'keep'\n{graph}");
    }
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
fn middle(all: impl IntoIterator<Item = f64>) -> f64 {
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by(f64::total_cmp);
    (all[(all.len() - 1) / 2] + all[all.len() / 2]) * 0.5
}

/// Metres in a tick for each bone.
fn moves(from: &[Vec3], to: &[Vec3]) -> Vec<Vec3> {
    from.iter().zip(to).map(|(a, b)| *b - *a).collect()
}
fn apart(a: &[Vec3], b: &[Vec3]) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| a.distance_to(*b)).collect()
}

/// The largest change of the velocity of each bone in the whole clip.
fn changes(figures: &animation::Library, clip: &str) -> Vec<f64> {
    let mut world = World::new();
    let figure = world.spawn("figure");
    let mut animator = Animator::with_graph("mannequin", "move");
    animator.play_once(clip, 0.);
    let length = figures.movement(&animator, clip).unwrap().length;
    world.with(figure, animator).with(figure, Transform::default());
    let mut all = Vec::new();
    // A state that has nothing before it shows its first picture without an own fade.
    for _ in 0..(length / Tick::DT).ceil() as usize + 1 {
        all.push(points(figures, &world, figure));
        figures.animate_collect(&mut world, Tick::DT, 0);
    }
    let moves: Vec<_> = all.windows(2).map(|two| moves(&two[0], &two[1])).collect();
    let mut most = vec![0_f64; all[0].len()];
    for two in moves.windows(2) {
        for (most, now) in most.iter_mut().zip(apart(&two[0], &two[1])) {
            *most = most.max(now * 60.);
        }
    }
    most
}

#[derive(Default)]
struct Rise {
    clip: String,
    ticks: usize,
    /// Seconds until the clip has the figure alone.
    fade: f64,
    /// Degrees of the hips to the clip, once the figure is turned to its heading.
    turned: f64,
    /// Metres in a tick: the first picture against its last velocity, and all others against the clip.
    first: f64,
    added: f64,
    /// Where that was: pictures after the handover, and the bone.
    at: (usize, String),
    /// Metres between figure and clip once the difference should be gone.
    left: f64,
    /// How far the lowest joint came below the floor while the difference faded, against the clip and the fall.
    below: f64,
    /// Metres a second: the largest change, and by how much one is above the largest of that bone in the clip.
    change: f64,
    over: f64,
    /// The same as `over`, where the clip starts to move after its first pose has stood still.
    begins: f64,
}

/// `show` gets each picture from the request on.
fn rise(figures: &animation::Library, mut scene: Scene, figure: Entity, mut show: impl FnMut(&World)) -> Rise {
    let mut told = Rise::default();
    request_rise(&mut scene.world, figures, figure).unwrap();
    let mut seen = vec![points(figures, &scene.world, figure)];
    let phase = |scene: &Scene| scene.world.get::<Doll>(figure).map(|d| d.phase);
    while phase(&scene) != Some(DollPhase::Rising) {
        scene.tick(figures);
        seen.push(points(figures, &scene.world, figure));
        told.ticks += 1;
        show(&scene.world);
        assert!(told.ticks < 60, "{:?}", scene.world.get::<Doll>(figure).unwrap());
    }
    // The same clip at the same place and times without what was kept of the fall.
    let mut plain = scene.world.clone();
    plain.remove::<Doll>(figure);
    plain.remove::<Feet>(figure);
    let mut clip = vec![points(figures, &plain, figure)];
    let rise = scene.world.get::<Animator>(figure).unwrap().playing[0].clone();
    (told.clip, told.fade) = (rise.state, rise.fade);
    let hips = |world: &World| {
        let skeleton = &figures.rig("mannequin").unwrap().skeleton;
        let bone = figures.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
        let place = world.global(figure) * figures.pose(world, figure).unwrap().places(skeleton)[bone];
        place.basis.get_rotation_quaternion()
    };
    told.turned = hips(&scene.world).angle_to(hips(&plain)).to_degrees();
    let mut other = scene.reload();
    let released = seen.len() - 1;
    let mut rose = 0;
    while phase(&scene).is_some() {
        scene.tick(figures);
        other.tick(figures);
        assert_eq!(state_hash(&scene), state_hash(&other));
        rose += usize::from(scene.world.get::<Animator>(figure).unwrap().has_fired("rose"));
        figures.animate_collect(&mut plain, Tick::DT, 0);
        seen.push(points(figures, &scene.world, figure));
        clip.push(points(figures, &plain, figure));
        show(&scene.world);
        assert!(seen.len() < 500);
    }
    assert_eq!(rose, 1);
    let shown: Vec<_> = seen.windows(2).map(|two| moves(&two[0], &two[1])).collect();
    let meant: Vec<_> = clip.windows(2).map(|two| moves(&two[0], &two[1])).collect();
    told.first = largest(apart(&shown[released], &shown[released - 1]));
    let bones = &figures.rig("mannequin").unwrap().skeleton.bones;
    for (picture, meant) in meant.iter().enumerate().skip(1) {
        for (bone, added) in apart(&shown[released + picture], meant).into_iter().enumerate() {
            if added > told.added {
                (told.added, told.at) = (added, (picture, bones[bone].name.clone()));
            }
        }
    }
    // Afterwards it should be the clip and nothing else.
    let fading = (told.fade / Tick::DT).ceil() as usize + 1;
    told.left = largest((fading..clip.len() - 1).flat_map(|picture| apart(&seen[released + picture], &clip[picture])));
    let lowest = |all: &[Vec3]| all.iter().map(|p| p.y()).fold(0., f64::min);
    let floor = lowest(&seen[released]).min(clip.iter().map(|all| lowest(all)).fold(0., f64::min));
    let during = seen[released..].iter().take(fading).map(|all| lowest(all)).fold(0., f64::min);
    told.below = floor - during;
    let most = changes(figures, &told.clip);
    // Until the clip has begun.
    for i in released..shown.len().min(released + fading + 2) {
        for (change, most) in apart(&shown[i], &shown[i - 1]).into_iter().zip(&most) {
            told.change = told.change.max(change * 60.);
            let over = if i + 2 < released + fading { &mut told.over } else { &mut told.begins };
            *over = over.max(change * 60. - most);
        }
    }
    told
}

const LONGEST: f64 = 1.6 - 1e-9;

fn sum_up(name: &str, rises: &[Rise], clips: f64) {
    let both = |of: &dyn Fn(&Rise) -> f64| (middle(rises.iter().map(of)), largest(rises.iter().map(of)));
    let fade = both(&|r| r.fade);
    let (first, added) = (both(&|r| r.first * 1e3), both(&|r| r.added * 1e3));
    let (change, over) = (both(&|r| r.change), both(&|r| r.over));
    let longest: Vec<_> = rises.iter().filter(|r| r.fade >= LONGEST).map(|r| format!("{:.0}", r.added * 1e3)).collect();
    println!(
        "{name} middle/worst: fade {:.2}/{:.2} s, first {:.1}/{:.1} mm, added {:.1}/{:.1} mm, change {:.2}/{:.2} m/s where clips have {clips:.2}, over {:.2}/{:.2}",
        fade.0, fade.1, first.0, first.1, added.0, added.1, change.0, change.1, over.0, over.1,
    );
    println!(
        "{name}: {} of {} add at most 30 mm, {} stay within the changes of the clip, {} take the longest fade: {longest:?} mm",
        rises.iter().filter(|r| r.added.max(r.first) <= 0.03).count(),
        rises.len(),
        rises.iter().filter(|r| r.over <= 0.).count(),
        longest.len(),
    );
}

#[test]
fn a_blow_during_the_fade_lets_it_fall_from_the_picture_shown() {
    let (name, path, _) = MODELS[0];
    let figures = figures(name, path);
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
    let (name, path, _) = MODELS[0];
    let figures = figures(name, path);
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
    let figures = figures(MODELS[0].0, MODELS[0].1);
    for place in ["stairs", "kerbs", "tiles", "walls"] {
        let faults = risen(&figures, place);
        assert!(faults.len() <= 1, "{place}: {faults:?}");
    }
}

fn measure(starts: impl Iterator<Item = usize> + Clone) {
    let mut all = Vec::new();
    for (name, path, clips) in MODELS {
        let figures = figures(name, path);
        let mut rises = Vec::new();
        for start in starts.clone() {
            let (scene, figure) = fallen(&figures, clips[start], start);
            let rise = rise(&figures, scene, figure, |_| {});
            println!(
                "{name} {start:2} {:9} in {:2}, hips {:3.0} deg, fade {:.2} s{}, first {:5.1} mm, added {:5.1} mm at {:2} {:12}, change {:.2} m/s, over {:.2} and {:.2} as the clip begins, below {:3.0} mm, left {:.1} mm",
                rise.clip,
                rise.ticks,
                rise.turned,
                rise.fade,
                if rise.fade >= LONGEST { " (longest)" } else { "" },
                rise.first * 1e3,
                rise.added * 1e3,
                rise.at.0,
                rise.at.1,
                rise.change,
                rise.over,
                rise.begins,
                rise.below * 1e3,
                rise.left * 1e3,
            );
            rises.push(rise);
        }
        sum_up(name, &rises, largest(rises.iter().flat_map(|r| changes(&figures, &r.clip))));
        all.extend(rises);
    }
    sum_up("all", &all, 0.);
}

#[test]
#[ignore = "it measures"]
fn all_starts() {
    measure(0..16);
}
