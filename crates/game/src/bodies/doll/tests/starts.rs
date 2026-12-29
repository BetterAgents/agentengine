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
    let mut scene = Scene::new();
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
    world.get_mut::<Transform>(figure).unwrap().position.y -= low as f32;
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

fn points(figures: &animation::Library, world: &World, figure: Entity) -> Vec<Vec3> {
    let places = figures.pose(world, figure).unwrap().places(&figures.rig("mannequin").unwrap().skeleton);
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
    for _ in 0..(length / Tick::DT) as usize {
        figures.animate_collect(&mut world, Tick::DT, 0);
        all.push(points(figures, &world, figure));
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
    /// In heights of the hips, when it lies and after 42 ticks.
    before: f64,
    after: f64,
    ticks: usize,
    begin: f64,
    fade: f64,
    /// Metres in a tick: the first picture against its last velocity, and all others against the clip.
    first: f64,
    added: f64,
    /// Metres a second: the largest change, and by how much one is above the largest of that bone in the clip.
    change: f64,
    over: f64,
}

/// `show` gets each picture from the request on.
fn rise(figures: &animation::Library, mut scene: Scene, figure: Entity, mut show: impl FnMut(&World)) -> Rise {
    let mut told = Rise::default();
    let distance = |scene: &Scene| {
        let doll = scene.world.get::<Doll>(figure).unwrap();
        figures.rise_frame(&scene.world, figure, doll, 0, false).unwrap().distance
    };
    told.before = distance(&scene);
    request_rise(&mut scene.world, figures, figure).unwrap();
    let mut seen = vec![points(figures, &scene.world, figure)];
    let phase = |scene: &Scene| scene.world.get::<Doll>(figure).map(|d| d.phase);
    while phase(&scene) != Some(DollPhase::Rising) {
        if phase(&scene) == Some(DollPhase::Gathering) {
            told.after = distance(&scene);
        }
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
    (told.clip, told.begin, told.fade) = (rise.state, rise.time, rise.fade);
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
        assert!(seen.len() < 400);
    }
    assert_eq!(rose, 1);
    let shown: Vec<_> = seen.windows(2).map(|two| moves(&two[0], &two[1])).collect();
    let meant: Vec<_> = clip.windows(2).map(|two| moves(&two[0], &two[1])).collect();
    told.first = largest(apart(&shown[released], &shown[released - 1]));
    told.added = largest(meant.iter().enumerate().skip(1).flat_map(|(i, meant)| apart(&shown[released + i], meant)));
    let most = changes(figures, &told.clip);
    for i in released..shown.len() {
        for (change, most) in apart(&shown[i], &shown[i - 1]).into_iter().zip(&most) {
            told.change = told.change.max(change * 60.);
            told.over = told.over.max(change * 60. - most);
        }
    }
    told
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
                "{name} {start:2} {:9} {:.3} -> {:.3} in {:2}, from {:.2} s fade {:.2} s, first {:5.1} mm, added {:5.1} mm, change {:.2} m/s, over {:.2}",
                rise.clip,
                rise.before,
                rise.after,
                rise.ticks,
                rise.begin,
                rise.fade,
                rise.first * 1e3,
                rise.added * 1e3,
                rise.change,
                rise.over,
            );
            rises.push(rise);
        }
        println!(
            "{name}: distance {:.3} -> {:.3}, worst {:.3}; first {:.1} mm, added {:.1} mm; change {:.2} m/s, over {:.2}; clips change {:.2} m/s",
            middle(rises.iter().map(|r| r.before)),
            middle(rises.iter().map(|r| r.after)),
            largest(rises.iter().map(|r| r.after)),
            largest(rises.iter().map(|r| r.first)) * 1e3,
            largest(rises.iter().map(|r| r.added)) * 1e3,
            largest(rises.iter().map(|r| r.change)),
            largest(rises.iter().map(|r| r.over)),
            largest(rises.iter().flat_map(|r| changes(&figures, &r.clip))),
        );
        all.extend(rises);
    }
    println!("all {}: middle distance after gathering {:.3}", all.len(), middle(all.iter().map(|r| r.after)));
}

#[test]
#[ignore = "it measures"]
fn all_starts() {
    measure(0..16);
}
