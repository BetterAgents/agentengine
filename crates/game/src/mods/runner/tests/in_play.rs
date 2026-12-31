//! The bodies that mods bring into play have a limit, by whatever way they come.
use super::*;
use crate::mods::bodies::WALKS;
use crate::mods::code::{Fits, Keeps, Live};
use crate::physics::{Body, Body2, Character, Collider, Collider2, Joint, JointKind, Physics, Physics2, Shape, Shape2};
use agentengine_core::Vec2;
use agentengine_mods::action;
use agentengine_world::Transform2;

/// All that mods may have in play here.
const MOST: usize = 24;

#[derive(Clone, Reflect)]
struct Pen {
    world: World,
    physics: Physics,
    flat: Physics2,
}
#[derive(Clone, Reflect)]
enum Order {
    /// The game takes the bodies away, or gives them back.
    Bare(bool),
    /// It lays another ground.
    Lay(String),
    /// It has a limit of its own for many bodies in one place.
    Crowd(u32),
}
impl Game for Pen {
    const NAME: &str = "town";
    type Command = Order;
    fn settings(settings: &mut Settings) {
        let does = &["spawn:*"];
        settings.mods =
            crate::Mods { files: true, code: true, reads: &["**"], does, bodies: MOST, ..crate::Mods::off() };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        types.add::<Lamp>();
    }
    /// Forty boxes above wide ground, a pile of ten below one entity without a body, a rope, somebody who walks and a figure.
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let mut crate_at = |name: &str, x: f32, z: f32| {
            let one = world.spawn(name);
            world.insert(one, Transform::at(Vec3::new(x, 0., z)));
            world.insert(one, Collider::cuboid(Vec3::ONE));
            world.insert(one, Body { gravity_scale: 0., ..Body::dynamic() });
            one
        };
        for at in 0..40 {
            crate_at(&format!("box-{at}"), at as f32 * 3., 0.);
        }
        let piled: Vec<_> = (0..10).map(|at| crate_at(&format!("piled-{at}"), at as f32 * 3., 10.)).collect();
        let rope: Vec<_> = (0..3).map(|at| crate_at(&format!("rope-{at}"), at as f32 * 3., 20.)).collect();
        for two in rope.windows(2) {
            world.insert(two[0], Joint::new(JointKind::Ball, two[1]));
        }
        let pile = world.spawn("pile");
        world.insert(pile, Transform::default());
        for one in piled {
            world.attach(one, Some(pile))?;
        }
        for name in ["lamp", "guard"] {
            let one = world.spawn(name);
            world.insert(one, Transform::at(Vec3::new(0., 50., 0.)));
            world.insert(one, Lamp { power: 1. });
        }
        let guard = world.find("guard").unwrap();
        world.insert(guard, Character { gravity_scale: 0., ..Character::default() });
        // Ground of 100 by 100 cells of 10 m, far below them all.
        let floor = world.spawn("floor");
        world.insert(floor, Transform::at(Vec3::new(0., -900., 0.)));
        let size = agentengine_core::Vec2::splat(1000.);
        world.insert(floor, Collider::from(Shape::Heights { size, columns: 101, heights: vec![0.; 101 * 101] }));
        for at in 0..3 {
            let one = world.spawn(&format!("disc-{at}"));
            world.insert(one, Transform2::at(Vec2::new(at as f32 * 3., 0.)));
            world.insert(one, Collider2::from(Shape2::Ball { radius: 0.5 }));
            world.insert(one, Body2 { gravity_scale: 0., ..Body2::dynamic() });
        }
        Ok(Self { world, physics: Physics::new(), flat: Physics2::new() })
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for order in step.commands {
            let bare = match order {
                Order::Bare(bare) => bare,
                Order::Lay(ground) => {
                    lay(&mut self.world, ground);
                    continue;
                }
                Order::Crowd(limit) => {
                    (self.physics.crowd_limit, self.flat.crowd_limit) = (*limit, *limit);
                    continue;
                }
            };
            for at in 0..40 {
                let one = self.world.find(&format!("box-{at}")).unwrap();
                if *bare {
                    self.world.remove::<Collider>(one);
                    self.world.remove::<Body>(one);
                } else {
                    self.world.insert(one, Collider::cuboid(Vec3::ONE));
                    self.world.insert(one, Body::dynamic());
                }
            }
        }
        step.physics(&mut self.world, &mut self.physics);
        step.physics2(&mut self.world, &mut self.flat);
        step.animate(&mut self.world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// A ball of 1 m, of so many rows with as many squares.
pub(super) fn ball(rows: u32) -> Shape {
    let wide = rows + 1;
    let point = |at: u32| {
        let (a, b) = ((at / wide) as f32 / rows as f32, (at % wide) as f32 / rows as f32 * 2.);
        let (a, b) = (a * std::f32::consts::PI, b * std::f32::consts::PI);
        Vec3::new(a.sin() * b.cos(), a.cos(), a.sin() * b.sin()) * 0.5
    };
    let square = |n: u32| [[n, n + 1, n + wide], [n + 1, n + wide + 1, n + wide]];
    let triangles = (0..rows * wide).filter(|n| n % wide < rows).flat_map(square).collect();
    Shape::Mesh { points: (0..wide * wide).map(point).collect(), triangles }
}

/// Ground of 100 by 100 parts or more, far below or beside all others.
fn lay(world: &mut World, what: &str) {
    if what == "floor" {
        return lay_floor(world);
    }
    let ground = world.spawn("ground");
    if what == "statue" {
        // A ball of 2,048 triangles in the air, and below it a floor with triangles of 5 cm.
        world.insert(ground, Transform::at(Vec3::new(0., 100., 0.)));
        world.insert(ground, Collider::from(ball(32)));
        let at = |n: u32| Vec3::new((n % 101) as f32 - 50., 0., (n / 101) as f32 - 50.) * 0.05;
        let square = |n: u32| [[n, n + 101, n + 1], [n + 1, n + 101, n + 102]];
        let triangles = (0..100 * 101).filter(|n| n % 101 < 100).flat_map(square).collect();
        let small = world.spawn("small");
        world.insert(small, Transform::at(Vec3::new(0., 120., 0.)));
        world.insert(small, Collider::from(ball(16)));
        let floor = world.spawn("fine");
        world.insert(floor, Transform::at(Vec3::new(0., 80., 0.)));
        world.insert(floor, Collider::from(Shape::Mesh { points: (0..101 * 101).map(at).collect(), triangles }));
        return;
    }
    if ["triangles", "rocks", "model"].contains(&what) {
        world.insert(ground, Transform::at(Vec3::new(0., -2000., 0.)));
    } else {
        world.insert(ground, Transform2::at(Vec2::new(0., -9000.)));
    }
    let row = || (0..=2000).map(|at| Vec2::new(at as f32, 0.)).collect::<Vec<_>>();
    match what {
        "triangles" => {
            let at = |n: u32| Vec3::new((n % 101) as f32 - 50., 0., (n / 101) as f32 - 50.);
            let square = |n: u32| [[n, n + 101, n + 1], [n + 1, n + 101, n + 102]];
            let triangles = (0..100 * 101).filter(|n| n % 101 < 100).flat_map(square).collect();
            world.insert(ground, Collider::from(Shape::Mesh { points: (0..101 * 101).map(at).collect(), triangles }));
        }
        "rocks" => {
            let plant = agentengine_land::Plant::Rock;
            let own = agentengine_land::Scatter { plant, density: 100., radius: Some(50.), ..Default::default() };
            world.insert(ground, own);
        }
        "model" => {
            world.insert(ground, Collider::from(Shape::Model { name: "mannequin".into(), hull: false }));
        }
        "tiles" => {
            let mut map = agentengine_sprite::Tilemap::new("hill.png");
            (0..10_000).for_each(|n| map.set(0, [n % 100, n / 100], 0));
            world.insert(ground, map);
            world.insert(ground, crate::Solid {});
        }
        "line" => {
            world.insert(ground, Collider2::from(Shape2::Line { points: row() }));
        }
        "hills" => {
            world.insert(ground, Collider2::from(Shape2::Heights { width: 2000., heights: vec![0.; 2001] }));
        }
        _ => unreachable!("{what}"),
    }
}

/// Pairs of 1 m on two triangles of 1 km.
fn lay_floor(world: &mut World) {
    lay(world, "triangles");
    let ground = world.find("ground").unwrap();
    let mut own = world.get::<Collider>(ground).unwrap().clone();
    let Shape::Mesh { points, triangles } = &mut own.shape else { panic!("another shape") };
    let first = points.len() as u32;
    points.extend([[-500., -500.], [500., -500.], [-500., 500.], [500., 500.]].map(|[x, z]| Vec3::new(x, 0., z)));
    triangles.extend([[0, 2, 1], [1, 2, 3]].map(|three| three.map(|at| at + first)));
    world.insert(ground, own);
}

const ONE: &str = "spawned = true\ncollider.shape.box.size = [1.0, 1.0, 1.0]\nbody.gravity_scale = 0.0\n";

/// Acts of one mod in each tick. The last ones come again and again.
pub(super) type Ticks = Vec<Vec<Value>>;

fn pen(mods: &[(&str, Ticks)]) -> (TempDir, Play<Pen>) {
    let root = folder();
    let parts = |count: usize| vec!["{ shape = { ball = { radius = 0.5 } } }"; count].join(", ");
    let hung = ["left", "right", "top", "front", "back"];
    let below: String = hung.iter().map(|part| format!("[parts.{part}]\ncollider = {{}}\n")).collect();
    for (name, text) in [
        ("one", ONE.to_owned()),
        ("wall", "spawned = true\ncollider = {}".into()),
        ("bare", "spawned = true\ntransform = {}".into()),
        ("many", format!("spawned = true\nbody = {{}}\ncollider.shape.compound.parts = [{}]", parts(7))),
        ("hung", format!("spawned = true\nbody = {{}}\n{below}")),
        ("wide", "spawned = true\nbody.gravity_scale = 0.0\ncollider.shape.box.size = [300.0, 1.0, 300.0]".into()),
        ("field", {
            let heights = vec!["0.0"; 17 * 17].join(", ");
            let shape = "collider.shape.heights = { size = [1.6, 1.6], columns = 17, heights";
            format!("spawned = true\ntransform = {{}}\n{shape} = [{heights}] }}")
        }),
        ("shell", {
            let three = "points = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]], triangles = [[0, 1, 2]]";
            format!("spawned = true\nbody = {{}}\ncollider.shape.mesh = {{ {three} }}")
        }),
        ("ball", {
            let Shape::Mesh { points, triangles } = ball(16) else { unreachable!() };
            let points: Vec<_> = points.iter().map(|point| point.to_array()).collect();
            format!("spawned = true\ncollider.shape.mesh = {{ points = {points:?}, triangles = {triangles:?} }}")
        }),
        ("man", "spawned = true\ncharacter.gravity_scale = 0.0".into()),
        ("doll", "spawned = true\nanimator = { model = 'mannequin', graph = 'falls' }".into()),
        ("stands", "spawned = true\nanimator = { model = 'mannequin' }".into()),
    ] {
        fs::write(root.path().join(format!("assets/prefabs/{name}.toml")), text).unwrap();
    }
    fs::create_dir_all(root.path().join("assets/animations")).unwrap();
    let falls = "[states.idle]\nclip = 'idle'\n[states.drop]\nclip = 'fall'\nlimp = 0.05\n[doll]";
    fs::write(root.path().join("assets/animations/falls.toml"), falls).unwrap();
    for (name, _) in mods {
        install(root.path(), name, "", &fixed(json!([]), json!(1)));
    }
    let active = mods.iter().map(|(name, _)| Choice::with_code(*name)).collect();
    let mut play = Play::with_mods(root.path(), 1, None, &Selection { active }).unwrap();
    play.host.session.loud = false;
    let names: Vec<_> = mods.iter().map(|(name, _)| (*name).to_owned()).collect();
    let script = Script(mods.iter().map(|(_, ticks)| ticks.clone()).collect());
    play.host.session.run_mods(&names, Box::new(script));
    (root, play)
}
/// Stands for the code of the mods. It only knows the tick, so it goes on after a load.
pub(super) struct Script(pub Vec<Ticks>);
impl Live for Script {
    fn tick(&mut self, tick: Tick, _: &dyn AnyGame, _: &Base) -> Vec<(u8, Act)> {
        let mut acts = Vec::new();
        for (who, ticks) in self.0.iter().enumerate() {
            let now = &ticks[(tick.0 as usize - 1).min(ticks.len() - 1)];
            acts.extend(now.iter().map(|act| (who as u8, action(act.clone()).unwrap())));
        }
        acts
    }
    fn answers(&mut self, _: &str) -> bool {
        false
    }
    fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
        asked.clone()
    }
    fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
        Vec::new()
    }
    fn restore(&mut self, _: &Keeps) {}
}
fn spawn(prefab: &str, name: impl Into<String>) -> Value {
    json!(["spawn", prefab, name.into(), [0, 9, 0]])
}
pub(super) fn put(name: &str) -> Value {
    json!(["write", format!("world/{name}/transform/position"), [0, 5, 0]])
}
/// How much each mod has in play.
fn used(play: &Play<Pen>) -> BTreeMap<String, usize> {
    play.host.session.state.mods_memory().unwrap().bodies.used()
}
fn all(play: &Play<Pen>) -> usize {
    used(play).values().sum()
}
const REFUSED: &str = "may bring 24 bodies into play together";

/// These acts bring so many into play, and then something is refused, and it is no mistake.
fn ends_at(count: usize, ticks: Ticks) -> Play<Pen> {
    let steps = ticks.len() as u64 + 4;
    let (_root, mut play) = pen(&[("lamps", ticks)]);
    for _ in 0..steps {
        play.step(1);
        let left = &play.host.session.state.mods.as_ref().unwrap().left;
        assert!(left.iter().all(|left| left[2] == 0), "{left:?}, {:?}", play.log());
    }
    let log = play.log().join("\n");
    assert_eq!(all(&play), count, "{log}");
    assert!(log.contains(REFUSED) && log.contains("settings.mods.bodies") && !log.contains("disabled"), "{log}");
    play.check().unwrap();
    play
}

#[test]
fn what_a_mod_makes_counts_with_all_its_parts() {
    let play = ends_at(MOST, vec![(0..40).map(|at| spawn("one", format!("a{at}"))).collect()]);
    assert!(play.game().world.find("lamps:a23").is_some() && play.game().world.find("lamps:a24").is_none());
    // Without a body it is in the way of others all the same.
    ends_at(MOST, vec![vec![spawn("wall", ""); 30]]);
    ends_at(21, vec![vec![spawn("many", ""); 4]]);
    // The body has no shape of its own, but five below it.
    ends_at(24, vec![vec![spawn("hung", ""); 5]]);
    ends_at(WALKS, vec![vec![spawn("man", ""); 2]]);
    // What touches nothing does not count.
    let (_root, mut play) = pen(&[("lamps", vec![vec![spawn("bare", ""); 60], vec![]])]);
    play.step(3);
    assert!(used(&play).is_empty() && !play.log().join("\n").contains(REFUSED));
}

#[test]
fn bodies_of_the_game_count_once_a_mod_moves_them_also_slowly() {
    let play = ends_at(MOST, vec![(0..40).map(|at| put(&format!("box-{at}"))).collect()]);
    assert_eq!(play.game().world.get::<Transform>(play.game().world.find("box-30").unwrap()).unwrap().position.x, 90.);
    // One in each tick, always another one.
    let slowly = (0..40).map(|at| vec![put(&format!("box-{at}"))]).collect();
    ends_at(MOST, slowly);
    // Those that count already can go on.
    let (_root, mut play) = pen(&[("lamps", vec![(0..24).map(|at| put(&format!("box-{at}"))).collect()])]);
    play.step(20);
    assert!(all(&play) == 24 && !play.log().join("\n").contains(REFUSED));
}

#[test]
fn each_part_that_moves_a_body_counts_and_no_other() {
    let writes = [
        ("transform/rotation", json!([0, 1, 0, 0])),
        ("transform/scale", json!([9, 9, 9])),
        ("transform", json!({"position": [0, 1, 0]})),
        ("body/velocity", json!([1, 0, 0])),
        ("body/spin", json!([1, 0, 0])),
        ("body/kind", json!("fixed")),
        ("body/iterations", json!(8)),
        ("collider/shape", json!({"ball": {"radius": 3}})),
        ("collider/offset", json!([1, 0, 0])),
        ("parent", json!("lamp")),
        ("joint", json!({"kind": "ball"})),
    ];
    for (part, value) in writes {
        let acts = (0..30).map(|at| json!(["write", format!("world/box-{at}/{part}"), value])).collect();
        ends_at(MOST, vec![acts]);
    }
    let (_root, mut play) = pen(&[("lamps", vec![vec![json!(["write", "world/guard/lamp/power", 3])]])]);
    play.step(3);
    assert_eq!(all(&play), 0);
}

#[test]
fn a_mod_that_moves_a_parent_or_one_end_of_a_joint_moves_the_others_too() {
    let play =
        ends_at(20, vec![vec![put("pile")], (0..10).map(|at| put(&format!("box-{at}"))).collect(), vec![put("guard")]]);
    assert_eq!(used(&play)["lamps"], 20);
    let (_root, mut play) = pen(&[("lamps", vec![vec![put("rope-0")], vec![]])]);
    play.step(3);
    assert_eq!(all(&play), 3);
    // A joint of a mod pulls whatever it is fastened to, one after the other.
    let pull =
        |at: usize| vec![json!(["write", "world/lamps:hook/joint", {"kind": "ball", "to": format!("box-{at}")}])];
    let first = vec![spawn("bare", "hook")];
    ends_at(MOST, [first].into_iter().chain((0..40).map(pull)).collect());
    // Or whatever it hangs below.
    let hook = vec![spawn("bare", "hook"), json!(["write", "world/lamps:hook/joint", {"kind": "ball"}])];
    let hang = |at: usize| vec![json!(["write", "world/lamps:hook/parent", format!("box-{at}")])];
    ends_at(MOST, [hook].into_iter().chain((0..40).map(hang)).collect());
}

#[test]
fn what_becomes_a_body_later_counts_from_then_on() {
    let bare: Vec<_> = (0..30).map(|at| spawn("bare", format!("a{at}"))).collect();
    for (part, value) in [("body", json!({})), ("collider", json!({})), ("solid", json!({})), ("joint", json!({}))] {
        let grow = (0..30).map(|at| json!(["write", format!("world/lamps:a{at}/{part}"), value])).collect();
        ends_at(MOST, vec![bare.clone(), grow]);
    }
    let men = (0..3).map(|at| json!(["write", format!("world/lamps:a{at}/character"), {"gravity_scale": 0}])).collect();
    ends_at(WALKS, vec![bare.clone(), men]);
    // On something of the game that had none.
    let play = ends_at(
        24,
        vec![(0..24).map(|at| put(&format!("box-{at}"))).collect(), vec![json!(["write", "world/lamp/body", {}])]],
    );
    assert!(play.game().world.get::<Body>(play.game().world.find("lamp").unwrap()).is_none());
}

#[test]
fn a_shape_with_more_parts_counts_for_more() {
    let shape = |count: usize| json!({"compound": {"parts": vec![json!({"shape": {"ball": {"radius": 1}}}); count]}});
    let nested = |count: usize| json!({"compound": {"parts": [{"shape": shape(count)}, {"shape": shape(count)}]}});
    let write = |path: &str, value: Value| vec![json!(["write", format!("world/lamps:a/{path}"), value])];
    let one = || vec![spawn("one", "a")];
    ends_at(1, vec![one(), write("collider/shape", shape(25))]);
    ends_at(1, vec![one(), write("collider", json!({"shape": nested(13)}))]);
    ends_at(24, vec![one(), write("collider/shape", nested(12)), vec![spawn("one", "")]]);
    let parts = |count: usize| shape(count)["compound"]["parts"].clone();
    let play =
        ends_at(8, vec![one(), write("collider/shape", shape(8)), write("collider/shape/compound/parts", parts(25))]);
    let Shape::Compound { parts: left } =
        &play.game().world.get::<Collider>(play.game().world.find("lamps:a").unwrap()).unwrap().shape
    else {
        panic!("another shape")
    };
    assert_eq!(left.len(), 8);
    // One with fewer gives its room back.
    let (_root, mut play) = pen(&[(
        "lamps",
        vec![
            one(),
            write("collider/shape", shape(24)),
            write("collider/shape", shape(2)),
            (2..MOST).map(|at| spawn("one", format!("b{at}"))).collect(),
            vec![],
        ],
    )]);
    play.step(6);
    assert!(all(&play) == MOST && !play.log().join("\n").contains(REFUSED));
}

/// A box of 300 m lies over up to 1,869 cells more than are free, by whatever way it became so large.
#[test]
fn what_lies_over_much_ground_has_a_limit_of_its_own() {
    const FULL: &str = "may lie over 4096 cells of ground together";
    let run = |ticks: Ticks| {
        let steps = ticks.len() as u64 + 1;
        let (_root, mut play) = pen(&[("lamps", [ticks, vec![vec![]]].concat())]);
        play.step(steps);
        play.check().unwrap();
        let left = &play.host.session.state.mods.as_ref().unwrap().left;
        assert!(left.iter().all(|left| left[2] == 0), "{:?}", play.log());
        let log = play.log().join("\n");
        assert!(!log.contains(REFUSED), "{log}");
        (all(&play), log.contains(FULL), log)
    };
    let write = |path: &str, value: Value| json!(["write", format!("world/{path}"), value]);
    let wide = json!({"box": {"size": [300, 1, 300]}});
    let each = |part: &str, value: Value, count: usize| -> Vec<_> {
        (0..count).map(|at| write(&format!("box-{at}/{part}"), value.clone())).collect()
    };
    // The third one is too much, however it comes, and it is as before.
    for (part, value) in [
        ("collider/shape", wide.clone()),
        (
            "collider",
            json!({"shape": {"compound": {"parts": [{"shape": {"ball": {"radius": 1}}, "offset": [211, 0, 0]}]}}}),
        ),
        ("transform/scale", json!([245, 245, 245])),
        ("body/velocity", json!([25_400, 0, 0])),
    ] {
        let (count, is_full, log) = run(vec![each(part, value.clone(), 2)]);
        assert!(count == 2 && !is_full, "{part}: {count}, {log}");
        let (count, is_full, log) = run(vec![each(part, value, 3)]);
        assert!(count == 2 && is_full, "{part}: {count}, {log}");
    }
    let (count, is_full, log) = run(vec![(0..3).map(|at| spawn("wide", format!("a{at}"))).collect()]);
    assert!(count == 2 && is_full, "{count}, {log}");
    // One that nobody could turn, and one that is too large for a number.
    for size in [json!([2000, 1, 1]), json!([1e38, 1e38, 1e38])] {
        let (count, is_full, log) = run(vec![vec![write("box-0/collider/shape/box/size", size)]]);
        assert!(count == 0 && is_full, "{count}, {log}");
    }
    // It costs nothing while it stays where it is, and all of it once it moves.
    let fixed = [each("body/kind", json!("fixed"), 3), each("collider/shape", wide.clone(), 3)].concat();
    let (count, is_full, log) = run(vec![fixed.clone()]);
    assert!(count == 3 && !is_full, "{count}, {log}");
    let (count, is_full, log) = run(vec![fixed, each("body/kind", json!("dynamic"), 3)]);
    assert!(count == 3 && is_full, "{count}, {log}");
    // The body can be above it.
    let hangs = |at: usize| {
        let name = format!("lamps:a{at}");
        [
            spawn("bare", format!("a{at}")),
            write(&format!("{name}/collider"), json!({"shape": wide})),
            write(&format!("{name}/parent"), json!(format!("box-{at}"))),
        ]
    };
    let (_, is_full, log) = run(vec![(0..2).flat_map(hangs).collect()]);
    assert!(!is_full, "{log}");
    let (_, is_full, log) = run(vec![(0..3).flat_map(hangs).collect()]);
    assert!(is_full, "{log}");
    // Fine ground is as much for those that are there already.
    let both = each("collider/shape", wide.clone(), 2);
    let field = json!({"shape": {"heights": {"size": [1.6, 1.6], "columns": 17, "heights": vec![0; 17 * 17]}}});
    let made = vec![spawn("bare", "b"), write("lamps:b/collider", field)];
    for (what, ticks, count) in [
        ("a prefab", vec![both.clone(), vec![spawn("field", "b")]], 2),
        ("a write", vec![both.clone(), made.clone()], 2),
        ("before them", vec![made, both], 17),
    ] {
        let (now, is_full, log) = run(ticks);
        assert!(now == count && is_full, "{what}: {now}, {log}");
    }
}

/// Not only that made of heights, and in the plane too.
#[test]
fn all_ground_of_many_parts_counts() {
    let run = |ground: &str, part: &str, name: &str, value: &Value, count: usize| {
        let acts = (0..count).map(|at| json!(["write", format!("world/{name}-{at}/{part}"), value])).collect();
        let (_root, mut play) = pen(&[("lamps", vec![vec![], vec![], acts, vec![]])]);
        play.send(Order::Lay(ground.into())).step(5);
        play.check().unwrap();
        let log = play.log().join("\n");
        (all(&play), log.contains("may lie over 4096 cells of ground together"), log)
    };
    for (ground, name, part) in [
        ("triangles", "box", "collider"),
        ("rocks", "box", "collider"),
        ("model", "box", "collider"),
        ("tiles", "disc", "collider2"),
        ("line", "disc", "collider2"),
        ("hills", "disc", "collider2"),
    ] {
        let shape = format!("{part}/shape");
        let (count, is_full, log) = run(ground, &shape, name, &json!({"ball": {"radius": 1500}}), 3);
        assert!(count < 3 && is_full, "{ground}: {count}, {log}");
        let (count, is_full, log) = run(ground, &shape, name, &json!({"ball": {"radius": 0.4}}), 3);
        assert!(count == 3 && !is_full, "{ground}: {count}, {log}");
    }
}

/// What bodies lie in depends on their place, so it is counted there, by whatever way they come.
#[test]
fn few_bodies_may_lie_in_many_triangles() {
    const FULL: &str = "may lie in 4096 triangles together";
    // It stops so many ticks before the end.
    let run = |ticks: Ticks, left: u64| {
        let steps = ticks.len() as u64 + 3 - left;
        let (root, mut play) = pen(&[("lamps", [vec![vec![], vec![]], ticks, vec![vec![]]].concat())]);
        play.send(Order::Lay("statue".into())).step(steps);
        let left = &play.host.session.state.mods.as_ref().unwrap().left;
        assert!(left.iter().all(|left| left[2] == 0), "it is no mistake: {:?}", play.log());
        let log = play.log().join("\n");
        let is_full = log.contains(FULL);
        (is_full, log, play, root)
    };
    let there = |name: &str, place: [f32; 3]| json!(["write", format!("world/{name}/transform/position"), place]);
    let make = |prefab: &str, name: &str, place: [f32; 3]| json!(["spawn", prefab, name, place]);
    let (inside, beside) = ([0., 100., 0.], [1.02, 100., 0.]);
    let two = || vec![there("box-0", inside), there("box-1", inside)];
    let on = |at: usize| [(at % 4) as f32 * 1.2 - 1.8, 80.5, (at / 4) as f32 * 1.2 - 1.8];

    // Each of these is allowed.
    for (what, acts) in [
        ("two in it", two()),
        ("beside it", (0..12).map(|at| there(&format!("box-{at}"), beside)).collect()),
        ("on a fine floor", (0..16).map(|at| there(&format!("box-{at}"), on(at))).collect()),
        ("made on it", (0..16).map(|at| make("one", &format!("a{at}"), on(at))).collect()),
        ("walks on it", vec![there("guard", [0., 80.95, 0.])]),
        ("a statue of its own", vec![make("ball", "a", [0., 70., 0.])]),
        ("around a box", vec![there("small", [0., 0., 0.])]),
    ] {
        let (is_full, log, ..) = run(vec![acts], 0);
        assert!(!is_full && !log.contains(REFUSED), "{what}: {log}");
    }
    // The last act of each is too much, and then all is as before it.
    let guard = [0., 50., 0.];
    for (what, first, last, seen) in [
        ("a third one", two(), there("box-2", inside), "box-2"),
        ("a new one", two(), make("one", "a", inside), "lamps:a"),
        ("one that walks", vec![], there("guard", inside), "guard"),
        ("one that walks and is new", vec![], make("man", "a", inside), "lamps:a"),
        ("the statue goes to it", vec![], there("small", guard), "small"),
        ("a statue is made around it", vec![], make("ball", "a", guard), "lamps:a"),
        (
            "only the collider moves",
            [two(), vec![there("box-2", [0., 60., 0.])]].concat(),
            json!(["write", "world/box-2/collider/offset", [0, 40, 0]]),
            "box-2",
        ),
        (
            "it moves from now on",
            [two(), vec![make("wall", "a", inside)]].concat(),
            json!(["write", "world/lamps:a/body", {}]),
            "lamps:a",
        ),
    ] {
        // The last act comes one tick after all others.
        let (is_full, log, mut after, _root) = run(vec![first, vec![], vec![last]], 2);
        assert!(!is_full, "{what}: {log}");
        let of = |play: &Play<Pen>| play.get(&format!("world/{seen}")).ok();
        let before = of(&after);
        after.step(1);
        let log = after.log().join("\n");
        assert!(log.contains(FULL) && log.contains("`hull`"), "{what}: {log}");
        assert_eq!(before, of(&after), "{what}");
        // The same after a load.
        let used = used(&after);
        let save = after.save_bytes();
        after.load_bytes(&save).unwrap();
        after.step(1);
        assert_eq!(self::used(&after), used, "{what}");
        after.check().unwrap();
    }
    // Once the first one is away there is room for another.
    let (is_full, log, play, _root) = run(vec![two(), vec![there("box-0", [0., 60., 0.]), there("box-2", inside)]], 0);
    assert!(!is_full, "{log}");
    assert!((play.game().world.global(play.game().world.find("box-2").unwrap()).origin.y - 100.).abs() < 1.);
}

/// In a heap a hull with many points costs far more than a box.
#[test]
fn a_hull_counts_as_often_as_its_points_can_be_halved() {
    let round = |count: usize| {
        let point = |at: usize| {
            let (a, y) = (at as f32 * 2.4, 1. - (at as f32 + 0.5) / count as f32 * 2.);
            let r = (1. - y * y).sqrt();
            [a.cos() * r, y, a.sin() * r]
        };
        (0..count).map(point).collect::<Vec<_>>()
    };
    let hull = |points: Vec<[f32; 3]>| json!({"hull": {"points": points}});
    let cube: Vec<_> = (0..8).map(|at| [at & 1, at >> 1 & 1, at >> 2].map(|x| x as f32)).collect();
    let both = json!([{"shape": hull(cube.clone())}, {"shape": {"ball": {"radius": 1}}}, {"shape": hull(round(32))}]);
    for (what, shape, count) in [
        ("4", hull(round(4)), 2),
        ("a cube", hull(cube.clone()), 3),
        ("a cube with each corner three times", hull(cube.repeat(3)), 3),
        ("9", hull(round(9)), 4),
        ("32", hull(round(32)), 5),
        ("33", hull(round(33)), 7),
        ("200", hull(round(200)), 11),
        ("in a compound", json!({"compound": {"parts": both}}), 3 + 1 + 5),
        ("a ball", json!({"ball": {"radius": 1}}), 1),
        ("a capsule", json!({"capsule": {"radius": 0.5, "height": 2}}), 1),
    ] {
        let (_root, mut play) = pen(&[("lamps", vec![vec![json!(["write", "world/box-0/collider/shape", shape])]])]);
        play.step(3);
        assert_eq!(all(&play), count, "{what}: {:?}", play.log());
        play.check().unwrap();
    }
    // The same in the plane, also for what is drawn.
    let flat = |count: usize| {
        let turn = |at: usize| (at as f32 * std::f32::consts::TAU / count as f32).sin_cos();
        (0..count).map(|at| <[f32; 2]>::from(turn(at))).collect::<Vec<_>>()
    };
    let drawn = json!({"form": {"polygon": flat(32)}});
    for (acts, count) in [
        (vec![json!(["write", "world/disc-0/collider2/shape", {"hull": {"points": flat(4)}}])], 2),
        (vec![json!(["write", "world/disc-0/collider2/shape", {"hull": {"points": flat(200)}}])], 11),
        (vec![json!(["write", "world/disc-0/shape2", drawn]), json!(["write", "world/disc-0/solid", {}])], 5),
    ] {
        let (_root, mut play) = pen(&[("lamps", vec![acts])]);
        play.step(3);
        assert_eq!(all(&play), count, "{:?}", play.log());
    }
    // The points of a file.
    let model = json!({"model": {"name": "mannequin", "hull": true}});
    let (_root, mut play) = pen(&[("lamps", vec![vec![json!(["write", "world/box-0/collider/shape", model])]])]);
    play.step(3);
    let corners = play.host.session.base().library.solid("mannequin").corners;
    assert!(
        corners > 100 && all(&play) == corners.next_power_of_two().ilog2() as usize * 2 - 5,
        "{corners}: {}",
        all(&play)
    );
    // Too many of them are refused as too many bodies are.
    let write = |at: usize| json!(["write", format!("world/box-{at}/collider/shape"), hull(round(200))]);
    ends_at(2 * 11, vec![(0..4).map(write).collect()]);
}

/// Each triangle of a hollow body is compared with each of another one.
#[test]
fn no_mod_moves_a_hollow_body() {
    let mesh = json!({"mesh": {"points": [[0, 0, 0], [0, 0, 1], [1, 0, 0]], "triangles": [[0, 1, 2]]}});
    let flat = json!({"mesh": {"points": [[0, 0], [0, 1], [1, 0]], "triangles": [[0, 1, 2]]}});
    let write = |path: &str, value: Value| json!(["write", format!("world/{path}"), value]);
    let (bare, hollow) = (spawn("bare", "a"), write("lamps:a/collider", json!({"shape": mesh})));
    let still = vec![bare.clone(), hollow.clone()];
    let ways = [
        ("the shape of a body", vec![write("box-0/collider/shape", mesh)]),
        ("a model", vec![write("box-0/collider/shape", json!({"model": {"name": "mannequin"}}))]),
        ("a body for it", [still.clone(), vec![write("lamps:a/body", json!({}))]].concat()),
        ("a lift", [still.clone(), vec![write("lamps:a/body", json!({"kind": "kinematic"}))]].concat()),
        ("below a body", [still.clone(), vec![write("lamps:a/parent", json!("box-0"))]].concat()),
        ("somebody who walks", [still.clone(), vec![write("lamps:a/character", json!({}))]].concat()),
        ("in the plane", vec![write("disc-0/collider2/shape", flat)]),
        ("a line", vec![write("disc-0/collider2/shape", json!({"line": {"points": [[0, 0], [1, 0]]}}))]),
        ("a prefab", vec![spawn("shell", "s")]),
    ];
    for (what, acts) in ways {
        let (_root, mut play) = pen(&[("lamps", vec![acts, vec![]])]);
        play.step(3).check().unwrap();
        let log = play.log().join("\n");
        assert_eq!(log.matches("with a hollow collider, and no mod may move one").count(), 1, "{what}: {log}");
        assert!(play.game().world.find("lamps:s").is_none());
    }
    let fixed = [
        still,
        vec![write("lamps:a/body", json!({"kind": "fixed"})), write("lamps:a/transform/position", json!([0, 9, 0]))],
    ];
    let (_root, mut play) = pen(&[("lamps", vec![fixed.concat(), vec![]])]);
    play.step(3).check().unwrap();
    assert!(play.log().is_empty(), "{:?}", play.log());
}

/// In the plane too, all others can lie on what a mod has made.
#[test]
fn a_line_counts_for_more_with_more_parts() {
    let write = |path: &str, value: Value| json!(["write", format!("world/lamps:a/{path}"), value]);
    let line = |count: usize| (0..=count).map(|at| json!([at as f32 * 0.01, 0])).collect::<Vec<_>>();
    let run = |acts: Vec<Value>| {
        let (_root, mut play) = pen(&[("lamps", vec![[vec![spawn("bare", "a")], acts].concat(), vec![]])]);
        play.step(3).check().unwrap();
        (all(&play), play.log().join("\n"))
    };
    let own = |count: usize| write("collider2", json!({"shape": {"line": {"points": line(count)}}}));
    let drawn = |count: usize| write("shape2", json!({"form": {"line": {"points": line(count), "width": 0.1}}}));
    let map = |tile: f32| {
        let mut map = agentengine_sprite::Tilemap::new("hill.png");
        map.tile_size = Vec2::splat(tile);
        (0..400).for_each(|n| map.set(0, [n % 20, n / 20], 0));
        write("tilemap", map.to_save())
    };
    let solid = write("solid", json!({}));
    for (what, acts, count) in [
        ("a short line", vec![own(32)], 1),
        ("a line", vec![own(33)], 2),
        ("a drawn line", vec![drawn(100), solid.clone()], 4),
        ("tiles", vec![map(0.5), solid.clone()], 1),
        ("fine tiles", vec![map(0.1), solid.clone()], 21),
    ] {
        let (now, log) = run(acts);
        assert!(now == count && !log.contains("mod `lamps`"), "{what}: {now}, {log}");
    }
    let (count, log) = run(vec![own(900)]);
    assert!(count == 0 && log.contains(REFUSED), "{count}, {log}");
}

/// However large a part is, the others are as small as before.
#[test]
fn a_large_triangle_hides_no_small_ones() {
    let three = |part: &str, long: f64| {
        let points = if part == "collider" {
            json!([[0, 0, 0], [0, 0, long], [long, 0, 0]])
        } else {
            json!([[0, 0], [long, 0], [0, long]])
        };
        json!(["write", format!("world/lamps:b/{part}"), {"shape": {"mesh": {"points": points, "triangles": [[0, 1, 2]]}}}])
    };
    let scale = |part: &str, by: Value| json!(["write", format!("world/lamps:b/{part}/scale"), by]);
    let space = "collider";
    let plane = "collider2";
    for (what, ground, body, side, made) in [
        ("on a floor", "floor", "box", 100., vec![]),
        ("beside a large one", "triangles", "box", 100., vec![three(space, 1e6)]),
        (
            "one that was made large",
            "triangles",
            "box",
            100.,
            vec![three(space, 1.), scale("transform", json!([1e6, 1e6, 1e6]))],
        ),
        ("in the plane", "line", "disc", 1500., vec![three(plane, 1e6)]),
        ("large in the plane", "line", "disc", 1500., vec![three(plane, 1.), scale("transform2", json!([1e6, 1e6]))]),
    ] {
        let part = if body == "box" { space } else { plane };
        let bare = match (made.is_empty(), body) {
            (true, _) => vec![],
            (_, "box") => vec![spawn("bare", "b")],
            _ => vec![spawn("bare", "b"), json!(["write", "world/lamps:b/transform2", {}])],
        };
        let shape = json!({"ball": {"radius": side}});
        let acts = (0..3).map(|at| json!(["write", format!("world/{body}-{at}/{part}/shape"), shape])).collect();
        let (_root, mut play) = pen(&[("lamps", vec![vec![], bare, made, acts, vec![]])]);
        play.send(Order::Lay(ground.into())).step(6);
        play.check().unwrap();
        let log = play.log().join("\n");
        assert!(log.contains("may lie over 4096 cells of ground together"), "{what}: {}, {log}", all(&play));
        assert_eq!(log.matches("mod `lamps`").count(), 1, "{what}: {log}");
    }
}

/// Whatever ground is added, no body counts for less than before. And without it everything is as it was.
#[test]
fn more_ground_never_makes_a_body_cheaper() {
    use crate::mods::cells::Ground;
    let (_root, play) = pen(&[]);
    let base = play.host.session.base();
    let mut dice = agentengine_world::Random::new(5);
    let sides = [0.5_f32, 2.1, 3., 4.5, 12., 60., 200., 5000.];
    for round in 0..40 {
        let mut world = World::with_types(play.game().world.types().clone());
        let mut bodies = Vec::new();
        for side in sides {
            let one = world.spawn_unnamed();
            world.insert(one, Transform::default());
            world.insert(one, Collider::cuboid(Vec3::splat(side)));
            world.insert(one, Body::dynamic());
            let two = world.spawn_unnamed();
            world.insert(two, Transform2::default());
            world.insert(two, Collider2::from(Shape2::Box { size: Vec2::splat(side) }));
            world.insert(two, Body2::dynamic());
            bodies.extend([one, two]);
        }
        let mut ground = Ground::of(&world, base);
        let mut before = vec![0; bodies.len()];
        for nth in 0..12 {
            let one = world.spawn_unnamed();
            // From 1 cm to 10 km, and many of the small ones.
            let mut long = || 10_f32.powi(dice.whole(-2, 4) as i32) * dice.range(1., 9.) as f32;
            let (first, second, scale) = (long(), long(), long());
            let count = dice.whole(1, 3000);
            let triangles = (0..count).map(|n| if n % 5 == 0 { [0, 1, 3] } else { [0, 1, 2] }).collect::<Vec<_>>();
            let scale = if dice.chance(0.5) { scale } else { 1. };
            match dice.whole(0, 4) {
                0 => {
                    let points =
                        [[0., 0.], [first, 0.], [0., first], [0., second]].map(|[x, y]| Vec2::new(x, y)).to_vec();
                    world.insert(one, Transform2 { scale: Vec2::splat(scale), ..Transform2::default() });
                    world.insert(one, Collider2::from(Shape2::Mesh { points, triangles }));
                }
                1 => {
                    let points = (0..count).map(|n| Vec2::new(n as f32 * first, 0.)).chain([Vec2::splat(second)]);
                    world.insert(one, Transform2::default());
                    world.insert(one, Collider2::from(Shape2::Line { points: points.collect() }));
                }
                2 => {
                    let part = |radius| agentengine_physics::Piece {
                        shape: Shape::Ball { radius },
                        offset: Vec3::ZERO,
                        rotation: agentengine_core::Quat::IDENTITY,
                    };
                    world.insert(one, Transform { scale: Vec3::splat(scale), ..Transform::default() });
                    let parts = vec![part(first), part(second), part(second)];
                    world.insert(one, Collider::from(Shape::Compound { parts }));
                }
                _ => {
                    let points = [[0., 0.], [first, 0.], [0., first], [0., second]].map(|[x, z]| Vec3::new(x, 0., z));
                    world.insert(one, Transform { scale: Vec3::splat(scale), ..Transform::default() });
                    world.insert(one, Collider::from(Shape::Mesh { points: points.to_vec(), triangles }));
                }
            }
            ground.sweep(&world);
            let was = format!("{ground:?}");
            let new = std::collections::BTreeSet::from([one]);
            assert!(ground.renew(&world, &new, base));
            ground.undo();
            assert_eq!(format!("{ground:?}"), was, "round {round}, {nth}");
            ground.renew(&world, &new, base);
            let now: Vec<_> = bodies.iter().map(|body| ground.under(&world, *body, base)).collect();
            assert!(
                now.iter().zip(&before).all(|(now, before)| now >= before),
                "round {round}, {nth}: {before:?}, {now:?}"
            );
            before = now;
        }
        // In whatever order they came.
        let all = Ground::of(&world, base);
        assert_eq!(bodies.iter().map(|body| all.under(&world, *body, base)).collect::<Vec<_>>(), before);
    }
}

/// A level has parts of all sizes, but not each size everywhere.
#[test]
fn a_car_can_drive_through_a_level_of_many_sizes() {
    use crate::mods::cells::Ground;
    let (_root, play) = pen(&[]);
    let mut world = World::with_types(play.game().world.types().clone());
    let one = world.spawn("level");
    world.insert(one, Transform::default());
    let sides = (0..20_000).map(|n| 0.2 + (n % 100) as f32 * 0.04);
    let points = sides.flat_map(|side| [Vec3::ZERO, Vec3::new(side, 0., 0.), Vec3::new(0., 0., side)]).collect();
    let triangles = (0..20_000).map(|n| [n * 3, n * 3 + 1, n * 3 + 2]).collect();
    world.insert(one, Collider::from(Shape::Mesh { points, triangles }));
    let car = world.spawn("car");
    world.insert(car, Transform::default());
    world.insert(car, Collider::cuboid(Vec3::new(2., 1.5, 4.5)));
    world.insert(car, Body::dynamic());
    let base = play.host.session.base();
    let ground = Ground::of(&world, base);
    let car = ground.under(&world, car, base);
    assert!((1..400).contains(&car), "{car}");
}

#[test]
fn what_is_gone_counts_no_more_and_nothing_else_leaves() {
    // In the same tick, and by whoever removes it.
    let turns = |at: usize| vec![json!(["remove", format!("lamps:a{at}")]), spawn("one", format!("a{}", at + 24))];
    let first = (0..24).map(|at| spawn("one", format!("a{at}"))).collect();
    let (_root, mut play) = pen(&[("lamps", [first].into_iter().chain((0..20).map(turns)).chain([vec![]]).collect())]);
    play.step(23);
    assert!(all(&play) == 24 && !play.log().join("\n").contains(REFUSED), "{:?}", play.log());
    // One that lies still for long, or that the mod leaves alone, does not leave.
    let (_root, mut play) = pen(&[("lamps", vec![(0..24).map(|at| put(&format!("box-{at}"))).collect(), vec![]])]);
    play.step(200);
    assert_eq!(all(&play), 24);
    play.send(Order::Bare(true)).step(2);
    assert_eq!(all(&play), 0);
    play.check().unwrap();
}

#[test]
fn a_figure_that_can_fall_counts_with_its_limbs() {
    let falls = json!(["write", "world/lamps:a0/animator/state", "drop"]);
    let two = vec![vec![], (0..2).map(|at| spawn("doll", format!("a{at}"))).collect(), vec![falls], vec![]];
    let (_root, mut play) = pen(&[("lamps", two)]);
    play.step(3);
    let limbs = play.host.session.base().library.figures().doll_plan("mannequin", "falls").unwrap().limbs.len();
    assert!(
        (MOST / 2 + 1..=MOST).contains(&limbs) && play.log().join("\n").contains(REFUSED),
        "{limbs}: {:?}",
        play.log()
    );
    assert_eq!(all(&play), limbs);
    play.step(20);
    // It lies there with a body for each, and they count once.
    assert_eq!(play.game().world.all::<agentengine_animation::Limb>().count(), limbs, "{:?}", play.log());
    assert_eq!(all(&play), limbs);
    play.check().unwrap();
    // One that cannot fall is only a picture, and one with another file can.
    let graph = |at: usize| json!(["write", format!("world/lamps:a{at}/animator/graph"), "falls"]);
    let stands = (0..3).map(|at| spawn("stands", format!("a{at}"))).collect();
    ends_at(limbs, vec![stands, vec![graph(0), graph(1)]]);
}

#[test]
fn it_is_the_same_after_a_load_in_a_recording_and_with_other_mods() {
    let first: Vec<_> = (0..20).map(|at| put(&format!("box-{at}"))).collect();
    let later: Vec<_> = (0..20).map(|at| spawn("one", format!("a{at}"))).collect();
    let ticks = || [vec![first.clone()], vec![vec![]; 20], vec![later.clone()]].concat();
    let (_root, mut play) = pen(&[("lamps", ticks())]);
    play.step(10);
    let save = play.save_bytes();
    let moment = play.copy();
    play.step(30);
    let end = (play.hash(), used(&play));
    assert_eq!(end.1["lamps"], 24);
    assert!(String::from_utf8_lossy(&save).contains("\"mod_bodies\":{\"lamps\":["));

    let (_other, mut other) = pen(&[("lamps", ticks())]);
    other.load_bytes(&save).unwrap();
    other.step(30);
    assert_eq!((other.hash(), used(&other)), end, "loaded");
    play.back(&moment);
    play.step(30);
    assert_eq!((play.hash(), used(&play)), end, "back");

    // A recording is played, and then the mod goes on from there. It begins in the middle of the game.
    play.back(&moment);
    play.host.session.record().unwrap();
    play.step(15);
    let tape = play.host.session.recorded().unwrap();
    let (_other, mut other) = pen(&[("lamps", ticks())]);
    other.host.session.play(tape).unwrap();
    // What was refused in it is refused again, without anybody who counts.
    other.step(15);
    assert_eq!((other.hash(), used(&other)), (play.hash(), used(&play)), "played");
    other.step(15);
    assert_eq!((other.hash(), used(&other)), end, "live again");

    // New code or other rights change nothing about what is there.
    let more = Script(vec![vec![(20..40).map(|at| spawn("one", format!("a{at}"))).collect()]]);
    other.host.session.run_mods(&["lamps".to_owned()], Box::new(more));
    other.step(3);
    assert_eq!(used(&other)["lamps"], MOST);

    // Without that mod its bodies are still there, so another one has less.
    let (_other, mut other) = pen(&[("others", vec![vec![], later.clone()])]);
    other.host.session.load_files(&save, true).unwrap();
    other.step(5);
    assert_eq!((used(&other)["lamps"], used(&other)["others"]), (20, 4), "{:?}", other.log());
    let damaged =
        String::from_utf8(save).unwrap().replace("\"mod_bodies\":{\"lamps\":[", "\"mod_bodies\":{\"lamps\":[-1,");
    assert!(other.host.session.load_files(damaged.as_bytes(), true).unwrap_err().cause.contains("`bodies`"));
}

#[test]
fn one_mod_has_what_the_others_leave_and_each_keeps_some() {
    let greedy = || {
        vec![
            (0..16).map(|at| spawn("one", format!("a{at}"))).collect(),
            (16..32).map(|at| spawn("one", format!("a{at}"))).collect(),
        ]
    };
    let quiet = || vec![vec![]];
    let late = || [vec![vec![]; 5], greedy()].concat();
    let counts = |mods: &[(&str, Ticks)]| {
        let (_root, mut play) = pen(mods);
        play.step(12);
        play.check().unwrap();
        used(&play).into_values().collect::<Vec<_>>()
    };
    assert_eq!(counts(&[("a", greedy())]), [24]);
    // Each of two keeps six for itself.
    assert_eq!(counts(&[("a", greedy()), ("b", quiet())]), [18]);
    assert_eq!(counts(&[("a", greedy()), ("b", late())]), [18, 6]);
    assert_eq!(counts(&[("a", greedy()), ("b", greedy())]).iter().sum::<usize>(), 24);
    // Whoever has touched something last has it, so nobody can fill the part of another.
    let own = (0..18).map(|at| spawn("one", format!("a{at}"))).collect();
    let more = (20..30).map(|at| spawn("one", format!("a{at}"))).collect();
    let grabs = vec![vec![], (0..18).map(|at| put(&format!("a:a{at}"))).collect(), vec![]];
    assert_eq!(counts(&[("a", vec![own, vec![], more, vec![]]), ("b", grabs)]), [6, 18]);
}

/// What the code can look at before it builds something.
#[test]
fn each_mod_knows_how_many_bodies_are_left_for_it() {
    #[derive(Clone, Default)]
    struct Told(Arc<std::sync::Mutex<Vec<Vec<usize>>>>);
    struct Asks(Script, Told);
    impl Live for Asks {
        fn leaves(&mut self, bodies: Vec<usize>) {
            self.1.0.lock().unwrap().push(bodies);
        }
        fn tick(&mut self, tick: Tick, game: &dyn AnyGame, base: &Base) -> Vec<(u8, Act)> {
            self.0.tick(tick, game, base)
        }
        fn answers(&mut self, _: &str) -> bool {
            false
        }
        fn answer(&mut self, _: Tick, _: &str, asked: &Value, _: Fits<'_>) -> Value {
            asked.clone()
        }
        fn keeps(&mut self) -> Vec<(u8, Vec<u8>)> {
            Vec::new()
        }
        fn restore(&mut self, _: &Keeps) {}
    }
    let first = || vec![(0..10).map(|at| spawn("one", format!("a{at}"))).collect(), vec![]];
    let other = || vec![vec![], vec![spawn("man", "b")], vec![]];
    let open = || {
        let (root, mut play) = pen(&[("a", first()), ("b", other())]);
        let told = Told::default();
        let names = ["a", "b"].map(str::to_owned);
        play.host.session.run_mods(&names, Box::new(Asks(Script(vec![first(), other()]), told.clone())));
        (root, play, told)
    };
    let (_root, mut play, told) = open();
    play.step(2);
    let save = play.save_bytes();
    play.step(2);
    // Six are kept for each of the two. The second one has 14, and somebody who walks counts for 24, so nothing comes.
    let all = told.0.lock().unwrap().clone();
    assert_eq!(all, [[18, 18], [8, 14], [8, 14], [8, 14]]);
    // It is the same after a load, when nobody has counted yet.
    let (_other, mut other, told) = open();
    other.load_bytes(&save).unwrap();
    other.step(2);
    assert_eq!(*told.0.lock().unwrap(), all[2..]);
}

#[cfg(feature = "physics-flat")]
#[test]
fn something_solid_counts_with_the_parts_of_what_is_drawn() {
    // A star is cut into triangles. The write says nothing of a collider.
    let star = |points: usize| {
        let at = |at: usize| {
            let (sin, cos) = (at as f32 * std::f32::consts::TAU / points as f32).sin_cos();
            let far = if at.is_multiple_of(2) { 1. } else { 0.4 };
            [cos * far, sin * far]
        };
        json!({"form": {"polygon": (0..points).map(at).collect::<Vec<_>>()}})
    };
    let write = |name: &str, value: Value| json!(["write", format!("world/lamps:{name}/shape2"), value]);
    let solid = |name: &str| json!(["write", format!("world/lamps:{name}/solid"), {}]);
    let bare = vec![spawn("bare", "a"), spawn("bare", "b")];
    let play =
        ends_at(18, vec![bare.clone(), vec![write("a", star(20)), solid("a")], vec![write("b", star(20)), solid("b")]]);
    let world = &play.game().world;
    let of = |name: &str| world.find(&format!("lamps:{name}")).unwrap();
    assert!(world.has::<crate::Solid>(of("a")) && !world.has::<crate::Solid>(of("b")));
    let play = ends_at(1, vec![bare, vec![solid("a")], vec![write("a", star(40))]]);
    assert!(play.get("world/lamps:a/shape2").is_err(), "it is as before");
}

/// A save has no limit if it is of before the first step, or of before the game allowed code.
#[test]
fn a_game_that_allows_code_limits_what_is_in_one_place() {
    let (_root, mut play) = pen(&[]);
    let limits = |play: &Play<Pen>| [play.game().physics.crowd_limit, play.game().flat.crowd_limit];
    assert_eq!(limits(&play), [0; 2]);
    let before = play.save_bytes();
    play.step(3);
    assert_eq!(limits(&play), [24; 2], "also without a mod");
    play.load_bytes(&before).unwrap();
    assert_eq!(limits(&play), [0; 2]);
    play.step(1);
    assert_eq!(limits(&play), [24; 2]);
    for (own, limit) in [(12, 12), (100, 24), (0, 24)] {
        play.send(Order::Crowd(own));
        play.step(1);
        assert_eq!(limits(&play), [limit; 2], "{own}");
        let saved = play.save_bytes();
        play.load_bytes(&saved).unwrap();
        play.step(1);
        assert_eq!(limits(&play), [limit; 2], "{own} after a load");
    }
    play.check().unwrap();
}
