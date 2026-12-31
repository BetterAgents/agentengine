//! No mod lets prefabs grow. Each would be an entity that nobody has allowed, paid for or counted. And what is refused has
//! left nothing behind.
use super::in_play::{Script, Ticks, put};
use super::*;
use crate::physics::{Body, Collider, Joint, JointKind, Physics};
use agentengine_land::{Landform, Planted, Scatter, Terrain};

/// All that mods may have in play here.
const MOST: usize = 24;

/// Flat land with posts of the game in one place, which a cart carries, and a hill where nothing grows.
#[derive(Clone, Reflect)]
struct Grove {
    world: World,
    physics: Physics,
}
impl Game for Grove {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        let does = &["write:world/*/scatter/**", "write:world/*/transform/**", "spawn:bare", "spawn:one"];
        settings.mods =
            crate::Mods { files: true, code: true, reads: &["**"], does, bodies: MOST, ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let mut at = |name: &str, x: f32| {
            let one = world.spawn(name);
            world.insert(one, Transform::at(Vec3::new(x, 0., 0.)));
            one
        };
        let [land, cart, grove, _hill] =
            [("land", 0.), ("cart", -30.), ("grove", 0.), ("hill", 30.)].map(|(n, x)| at(n, x));
        let boxes: Vec<_> = (0..30).map(|n| at(&format!("box-{n}"), n as f32 * 3.)).collect();
        let flat =
            Terrain { size: Vec2::splat(128.), kind: Landform::Flat, rough: 0., height: 0., ..Terrain::default() };
        world.insert(land, flat);
        world.insert(
            grove,
            Scatter { prefabs: vec!["post".into()], radius: Some(12.), density: 4., ..Scatter::default() },
        );
        world.attach(grove, Some(cart))?;
        for one in &boxes {
            world.insert(*one, Collider::cuboid(Vec3::ONE));
            world.insert(*one, Body { gravity_scale: 0., ..Body::dynamic() });
        }
        world.insert(boxes[28], Joint::new(JointKind::Ball, boxes[29]));
        Ok(Self { world, physics: Physics::new() })
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.physics(&mut self.world, &mut self.physics);
        step.animate(&mut self.world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const POSTS: &str = "prefabs = ['post'], radius = 12, density = 4";

fn files(wants: &str, wasm: &[u8]) -> TempDir {
    let root = folder();
    for (name, text) in [
        ("post", "spawned = true\nbody.gravity_scale = 0.0\ncollider.shape.box.size = [0.2, 1.0, 0.2]".to_owned()),
        ("one", "spawned = true\nbody.gravity_scale = 0.0\ncollider = {}".into()),
        ("man", "spawned = true\ncharacter.gravity_scale = 0.0".into()),
        ("bare", "spawned = true\ntransform = {}".into()),
        ("wood", format!("spawned = true\nscatter = {{ {POSTS} }}")),
        ("glade", format!("spawned = true\ntransform = {{}}\n[parts.wood]\nscatter = {{ {POSTS} }}")),
        ("trees", "spawned = true\nscatter = { radius = 12, density = 4 }".into()),
    ] {
        fs::write(root.path().join(format!("assets/prefabs/{name}.toml")), text).unwrap();
    }
    fs::create_dir_all(root.path().join("assets/animations")).unwrap();
    let falls = "[states.idle]\nclip = 'idle'\n[states.drop]\nclip = 'fall'\nlimp = 0.05\n[doll]";
    fs::write(root.path().join("assets/animations/falls.toml"), falls).unwrap();
    install(root.path(), "lamps", wants, wasm);
    root
}
fn begin(root: &TempDir) -> Play<Grove> {
    let active = vec![Choice::with_code("lamps")];
    let mut play = Play::with_mods(root.path(), 1, None, &Selection { active }).unwrap();
    play.host.session.loud = false;
    play
}
/// Acts in ticks, without the checks of the rights.
fn grove(ticks: &Ticks) -> (TempDir, Play<Grove>) {
    let root = files("", &fixed(json!([]), json!(1)));
    let mut play = begin(&root);
    play.host.session.run_mods(&["lamps".to_owned()], Box::new(Script(vec![ticks.clone()])));
    (root, play)
}
/// What has grown.
fn grown(play: &Play<Grove>) -> Vec<Entity> {
    let world = &play.game().world;
    world.all::<Planted>().map(|(one, _)| one).filter(|one| !world.has::<Scatter>(*one)).collect()
}
fn write(path: &str, value: Value) -> Value {
    json!(["write", format!("world/{path}"), value])
}
fn scatter() -> Value {
    json!({"prefabs": ["post"], "radius": 12, "density": 4})
}
const WHY: &str = "only the game lets prefabs grow";

#[test]
fn no_act_of_a_mod_lets_prefabs_grow_or_go() {
    let ways: Vec<(&str, Ticks)> = vec![
        ("a new scatter", vec![vec![write("hill/scatter", scatter())]]),
        (
            "prefabs in one that had none",
            vec![
                vec![write("hill/scatter", json!({"radius": 12}))],
                vec![write("hill/scatter/prefabs", json!(["post"]))],
            ],
        ),
        ("other prefabs", vec![vec![write("grove/scatter/prefabs", json!(["one"]))]]),
        ("none any more", vec![vec![write("grove/scatter/prefabs", json!([]))]]),
        ("no scatter any more", vec![vec![write("grove/scatter", json!(null))]]),
        ("more of them", vec![vec![write("grove/scatter/density", json!(9))]]),
        ("another seed", vec![vec![write("grove/scatter/seed", json!(7))]]),
        ("a seed in each tick", (0..20).map(|n| vec![write("grove/scatter/seed", json!(n + 1))]).collect()),
        ("another place", vec![vec![write("grove/transform/position", json!([9, 0, 9]))]]),
        ("another place of what carries it", vec![vec![write("cart/transform/position", json!([9, 0, 9]))]]),
        ("another parent", vec![vec![write("grove/parent", json!("hill"))]]),
        ("what has grown is forgotten", vec![vec![write("grove/planted", json!(null))]]),
        ("a prefab with one", vec![vec![json!(["spawn", "wood", "a", [30, 0, 30]])]]),
        ("a prefab with one below it", vec![vec![json!(["spawn", "glade", "a", [30, 0, 30]])]]),
        (
            "one from the air, which comes down",
            vec![
                vec![json!(["spawn", "wood", "a", [900, 0, 0]])],
                vec![write("lamps:a/transform/position", json!([30, 0, 30]))],
            ],
        ),
    ];
    let mut wrong = String::new();
    for (way, ticks) in ways {
        let (_root, mut play) = grove(&ticks);
        let before = grown(&play);
        assert!(before.len() > 9, "{}", before.len());
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..ticks.len() + 3 {
            let began = std::time::Instant::now();
            play.step(1);
            worst = worst.max(began.elapsed());
        }
        let (after, log) = (grown(&play), play.log().join("\n"));
        let new = after.iter().filter(|one| !before.contains(one)).count();
        if after != before || !log.contains(WHY) && !log.contains("no mod writes `planted`") {
            let counted = play.host.session.state.mods_memory().unwrap().bodies.used();
            writeln!(
                wrong,
                "{way}: {} before, {} after, {new} new, counted {counted:?}, {worst:?}: {log}",
                before.len(),
                after.len()
            )
            .unwrap();
        }
        play.check().unwrap();
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn the_right_to_write_a_scatter_is_none_to_make_entities() {
    let acts = json!([["write", "world/hill/scatter", scatter()]]);
    let root = files("does = ['write:world/*/scatter/**']", &fixed(acts, json!(1)));
    let mut play = begin(&root);
    let (before, all) = (grown(&play).len(), play.game().world.len());
    play.step(2);
    let now = (grown(&play).len(), play.game().world.len());
    assert_eq!(now, (before, all), "{:?}", play.log());
    assert!(play.log().join("\n").contains(WHY));
}

#[test]
fn a_scatter_without_prefabs_is_free() {
    let acts = vec![
        vec![json!(["spawn", "trees", "a", [30, 0, 30]]), write("hill/scatter", json!({"radius": 9}))],
        vec![write("hill/scatter/density", json!(9)), write("lamps:a/scatter/seed", json!(3))],
        vec![write("hill/transform/position", json!([35, 0, 9]))],
        vec![write("hill/scatter", json!(null))],
        vec![],
    ];
    let (_root, mut play) = grove(&acts);
    play.step(8);
    assert!(play.log().is_empty(), "{:?}", play.log());
}

/// A long and narrow area has few plants, and the engine looks for a place for them in very many squares.
#[test]
fn what_grows_has_a_limit_on_the_squares_that_it_needs() {
    const WHY: &str = "may look for a place in 1048576 squares";
    let wood = |radius: f32, density: f32| write("hill/scatter", json!({"radius": radius, "density": density}));
    let dense = |name: &str| write(&format!("{name}/scatter"), json!({"radius": 12, "density": 1e6, "solid": false}));
    let half = |name: &str| {
        write(&format!("{name}/scatter"), json!({"area": [500_000, 0.01], "density": 100, "solid": false}))
    };
    let ways: Vec<(&str, Ticks, usize)> = vec![
        ("an ordinary one", vec![vec![wood(12., 30.)]], 0),
        ("a narrow one", vec![vec![write("hill/scatter", json!({"area": [1e9, 1e-6], "density": 1}))]], 1),
        (
            "one that becomes narrow",
            vec![vec![wood(12., 30.)], vec![write("hill/scatter/area", json!([1e9, 1e-6]))]],
            1,
        ),
        // Each has no more squares than things, so the engine takes 0.2 million for it.
        ("four dense ones", vec![(0..4).map(|n| dense(&format!("box-{n}"))).collect()], 1),
        ("three halves", vec![vec![half("hill"), half("box-0"), half("box-1")]], 1),
        (
            "a half in place of another",
            vec![vec![half("hill"), half("box-0")], vec![write("hill/scatter", json!(null))], vec![half("box-1")]],
            0,
        ),
        ("a meadow", vec![vec![write("hill/grass", json!({"radius": 20}))]], 0),
    ];
    for (way, ticks, refused) in ways {
        let (_root, mut play) = grove(&ticks);
        play.step(ticks.len() as u64 + 2);
        let log = play.log();
        assert_eq!(log.iter().filter(|line| line.contains(WHY)).count(), refused, "{way}: {log:?}");
        assert_eq!(log.iter().filter(|line| line.contains("mod `lamps`")).count(), refused, "{way}: {log:?}");
        play.check().unwrap();
    }
}

/// The largest ground that there is counts, also for a prefab that brings none.
#[test]
fn squares_are_counted_on_the_ground_of_the_world() {
    use crate::mods::cells::Ground;
    let (_root, play) = grove(&vec![]);
    let world = &play.game().world;
    let ground = Ground::of(world, play.host.session.base());
    let mut other = World::with_types(world.types().clone());
    let one = other.spawn("one");
    let mut count = |scatter: Scatter| {
        other.insert(one, scatter);
        ground.squares(&other, one)
    };
    // The land has 128 m, and with this density a square has 1 m.
    let dense = Scatter { density: 100., ..Scatter::default() };
    assert_eq!(count(dense.clone()), 128 * 128);
    assert_eq!(count(Scatter { radius: Some(10.), ..dense.clone() }), 24 * 24);
    assert_eq!(count(Scatter { density: 0., ..dense.clone() }), 0);
    // One without an end is only on the land.
    assert_eq!(count(Scatter { area: Some(Vec2::splat(f32::INFINITY)), ..dense }), 128 * 128);
    other.remove::<Scatter>(one);
    other.insert(one, agentengine_land::Grass::default());
    assert_eq!(ground.squares(&other, one), 128 * 128 / 16);
}

/// Whatever is refused, the state goes on as if nobody had asked for it, and so does all that is counted.
#[test]
fn what_is_refused_leaves_nothing_behind() {
    let full: Vec<Value> = (0..MOST).map(|n| put(&format!("box-{n}"))).collect();
    let parts = json!({"compound": {"parts": vec![json!({"shape": {"ball": {"radius": 1}}}); 30]}});
    let refused = [
        ("a scatter", write("hill/scatter", scatter())),
        ("a seed", write("grove/scatter/seed", json!(7))),
        ("no scatter", write("grove/scatter", json!(null))),
        ("a wood", json!(["spawn", "wood", "a", [30, 0, 30]])),
        ("a glade", json!(["spawn", "glade", "", [30, 0, 30]])),
        ("a body", json!(["spawn", "one", "a", [30, 9, 30]])),
        ("somebody", json!(["spawn", "man", "", [30, 9, 30]])),
        ("a place", put("box-25")),
        ("a turn", write("box-25/transform", json!({"rotation": [0, 1, 0, 0]}))),
        ("a parent", write("box-25/parent", json!("hill"))),
        ("a speed", write("box-25/body/velocity", json!([1, 2, 3]))),
        ("no body", write("box-25/body", json!({"kind": "fixed"}))),
        ("a shape", write("box-25/collider/shape", parts)),
        ("a new body", write("hill/body", json!({}))),
        ("a new collider", write("hill/collider", json!({}))),
        ("something solid", write("hill/solid", json!({}))),
        ("a joint", write("hill/joint", json!({"kind": "ball", "to": "box-26"}))),
        ("another joint", write("box-28/joint/to", json!("box-27"))),
        ("a figure", write("hill/animator", json!({"model": "mannequin", "graph": "falls"}))),
        ("a walk", write("hill/character", json!({}))),
    ];
    let state = |play: &Play<Grove>| {
        let state = &play.host.session.state;
        (play.host.session.hash(), state.mods_memory().unwrap().bodies)
    };
    let ticks = |more: Option<&Value>| vec![full.clone(), more.into_iter().cloned().collect(), vec![put("box-3")]];
    let (_root, mut without) = grove(&ticks(None));
    let wanted: Vec<_> = (0..12).map(|_| state(without.step(1))).collect();
    let mut wrong = String::new();
    for (what, act) in &refused {
        let (_root, mut play) = grove(&ticks(Some(act)));
        for (at, wanted) in wanted.iter().enumerate() {
            let now = state(play.step(1));
            if now != *wanted {
                writeln!(wrong, "{what} at {at}: {}, {}", now.0 == wanted.0, now.1 == wanted.1).unwrap();
                break;
            }
        }
        let log = play.log().join("\n");
        if !log.contains(WHY) && !log.contains("bodies into play together") {
            writeln!(wrong, "{what} was not refused: {log}").unwrap();
        }
        if let Err(fault) = play.check() {
            writeln!(wrong, "{what} in a replay: {fault}").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// How long a tick takes in which a mod changes the ground under many prefabs of the game. `SIDE` is that of the land.
#[test]
#[ignore = "a measurement"]
fn ground_that_a_mod_changes_in_each_tick() {
    let side = std::env::var("SIDE").map_or(128., |side| side.parse().unwrap());
    let ways: [(&str, fn(usize) -> Value); 10] = [
        ("nothing", |_| write("hill/look", json!({}))),
        ("the seed of the land", |n| write("land/terrain/seed", json!(n))),
        ("its height", |n| write("land/terrain/height", json!(n % 7))),
        ("its look", |n| write("land/terrain_look", json!({"grain": n % 7}))),
        ("the place of the land", |n| write("land/transform/position", json!([0, n % 7, 0]))),
        ("a stamp", |n| write("hill/stamp", json!({"flatten": {"size": [9, 9 + n % 7]}}))),
        ("the place of a stamp", |n| write("dent/transform/position", json!([n % 7, 0, 0]))),
        ("a clearing", |n| write("hill/clearing", json!({"radius": 1 + n % 7}))),
        ("the place of a clearing", |n| write("glade/transform/position", json!([n % 7, 0, 0]))),
        ("wind", |n| write("hill/wind", json!({"strength": n % 3}))),
    ];
    for (way, act) in ways {
        let ticks: Ticks = (0..90).map(|n| vec![act(n)]).collect();
        let (_root, mut play) = grove(&ticks);
        let world = &mut play.host.session.state.game.world;
        let [land, grove] = ["land", "grove"].map(|name| world.find(name).unwrap());
        world.get_mut::<Terrain>(land).unwrap().size = Vec2::splat(side);
        let many = Scatter { prefabs: vec!["post".into()], radius: Some(62.), density: 30., ..Scatter::default() };
        world.insert(grove, many);
        let [dent, glade] = ["dent", "glade"].map(|name| world.spawn(name));
        for one in [dent, glade] {
            world.insert(one, Transform::default());
        }
        world.insert(dent, agentengine_land::Stamp::Raise { at: Vec2::ZERO, radius: 9., height: 1. });
        world.insert(glade, agentengine_land::Clearing { radius: 3., ..agentengine_land::Clearing::default() });
        let mut all: Vec<f64> = (0..90)
            .map(|_| {
                let began = std::time::Instant::now();
                play.step(1);
                began.elapsed().as_secs_f64() * 1000.
            })
            .skip(30)
            .collect();
        all.sort_by(f64::total_cmp);
        let log = play.log().first().cloned().unwrap_or_default();
        println!("{way}: {:.1}/{:.1} ms, {} prefabs {log}", all[30], all[59], grown(&play).len());
    }
}
