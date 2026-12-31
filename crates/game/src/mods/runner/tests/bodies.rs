//! What a tick costs with bodies that mods have made and moved, by their rights and inside of their budget. One kind of
//! arrangement after the other, each from a small number up, until a tick takes 250 ms or the memory 2 GB.
use super::*;
use agentengine_physics::Shape;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

/// Boxes that the game itself has.
static OWN: AtomicUsize = AtomicUsize::new(0);
/// Its ground, and two numbers of it. See [`ground`].
static GROUND: Mutex<(&str, f32, f32)> = Mutex::new(("floor", 0., 0.));
/// The kinds in the plane.
const IN_PLANE: [&str; 3] = ["tiles", "disc", "line"];
/// Fixed boxes of the game, and how many centimetres they are apart in all three directions.
static WALLS: AtomicUsize = AtomicUsize::new(0);
static APART: AtomicUsize = AtomicUsize::new(0);
/// How many of them there are where it needs some.
static THEIRS: AtomicUsize = AtomicUsize::new(200);
/// Of how many boxes a body with parts is.
static PIECES: AtomicUsize = AtomicUsize::new(64);
/// What the slow ones ask for as `iterations`.
static TURNS: AtomicUsize = AtomicUsize::new(8);
/// Moving boxes of the game in one heap, 5 by 5 wide.
static HEAP: AtomicUsize = AtomicUsize::new(0);
/// What mods may have in play.
static ROOM: AtomicUsize = AtomicUsize::new(usize::MAX);
/// Metres along each side of the large boxes.
static SIDE: AtomicUsize = AtomicUsize::new(200);
/// How many points each hull has.
static POINTS: AtomicUsize = AtomicUsize::new(200);
/// Whether real code also uses all of its fuel, on the dearest way through its memory that is known.
static IS_FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Nanoseconds of the last step of the physics.
static STEP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    physics: Physics,
    flat: Physics2,
}
#[derive(Clone, Reflect)]
enum Never {
    Nothing,
}
impl Game for Yard {
    const NAME: &str = "town";
    type Command = Never;
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["**"],
            does: &[
                "write:world/*/transform/**",
                "write:world/*/transform2/**",
                "write:world/*/joint",
                "write:world/*/collider/**",
                "spawn:*",
            ],
            // What each number costs, also one that the limit does not let in.
            bodies: ROOM.load(Relaxed),
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        agentengine_physics::types(types);
        // For the prefab in every folder of these tests.
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        ground(&mut world);
        for at in 0..OWN.load(Relaxed) {
            let one = world.spawn(&format!("box-{at}"));
            let [x, y, z] = grid(at, 2.);
            world.insert(one, Transform::at(Vec3::new(x, y, z)));
            world.insert(one, Collider::cuboid(Vec3::ONE));
            world.insert(one, Body::dynamic());
        }
        for at in 0..HEAP.load(Relaxed) {
            let one = world.spawn("");
            let place = Vec3::new((at % 5) as f32 - 2., (at / 25) as f32 + 0.5, (at / 5 % 5) as f32 - 2.);
            world.insert(one, Transform::at(place));
            world.insert(one, Collider::cuboid(Vec3::ONE));
            world.insert(one, Body::dynamic());
        }
        let (walls, apart) = (WALLS.load(Relaxed), APART.load(Relaxed) as f32 / 100.);
        let wide = (walls as f32).cbrt().ceil() as usize;
        for at in 0..walls {
            let one = world.spawn("");
            let [x, y, z] =
                [at % wide, at / wide / wide, at / wide % wide].map(|n| (n as f32 - wide as f32 / 2.) * apart);
            world.insert(one, Transform::at(Vec3::new(x, y + 5., z)));
            world.insert(one, Collider::cuboid(Vec3::ONE));
        }
        Ok(Self { world, physics: Physics::new(), flat: Physics2::new() })
    }
    fn step(&mut self, step: &mut Step<Never>) {
        let began = Instant::now();
        if IN_PLANE.contains(&GROUND.lock().unwrap().0) {
            step.physics2(&mut self.world, &mut self.flat);
        } else {
            step.physics(&mut self.world, &mut self.physics);
        }
        STEP.store(began.elapsed().as_nanos() as u64, Relaxed);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// A `sheet` is a flat `mesh`. `heights` and `mesh` have so many cells of so many metres along each side, `rocks` lie that dense on a square with so
/// many metres, a `statue` is a ball with
/// so many rows of as many squares and that radius around the point of the others. `disc` and `line` are the same in the
/// plane, with so many parts. Of `tiles` every second one is there of so many along each side.
fn ground(world: &mut World) {
    let floor = world.spawn("floor");
    let (kind, first, second) = *GROUND.lock().unwrap();
    let place = |at: u32, wide: u32| {
        let [x, z] = [at % wide, at / wide].map(|n| n as f32);
        let half = (wide - 1) as f32 / 2.;
        Vec3::new((x - half) * second, (x * 0.3).sin() * 0.2, (z - half) * second)
    };
    let wide = first as u32 + 1;
    let long = first * second;
    if !IN_PLANE.contains(&kind) {
        let at = if kind == "floor" { Vec3::new(0., -0.5, 0.) } else { Vec3::ZERO };
        world.insert(floor, Transform::at(at));
    }
    match kind {
        "floor" => {
            world.insert(floor, Collider::cuboid(Vec3::new(4000., 1., 4000.)));
        }
        "heights" => {
            let heights = (0..wide * wide).map(|at| place(at, wide).y).collect();
            let size = agentengine_core::Vec2::new(long, long);
            world.insert(floor, Collider::from(Shape::Heights { size, columns: wide, heights }));
        }
        "mesh" | "sheet" => {
            let square = |n: u32| [[n, n + wide, n + 1], [n + 1, n + wide, n + wide + 1]];
            let triangles = (0..wide * (wide - 1)).filter(|n| n % wide < wide - 1).flat_map(square).collect();
            let flat = if kind == "sheet" { Vec3::new(1., 0., 1.) } else { Vec3::ONE };
            let points = (0..wide * wide).map(|at| place(at, wide) * flat).collect();
            world.insert(floor, Collider::from(Shape::Mesh { points, triangles }));
        }
        "statue" => {
            let (rows, points) = (first as u32, |at: u32| {
                let (a, b) = ((at / wide) as f32 / first, (at % wide) as f32 / first * 2.);
                let (a, b) = (a * std::f32::consts::PI, b * std::f32::consts::PI);
                Vec3::new(a.sin() * b.cos(), a.cos(), a.sin() * b.sin()) * f64::from(second) + Vec3::new(0., 5., 0.)
            });
            let square = |n: u32| [[n, n + 1, n + wide], [n + 1, n + wide + 1, n + wide]];
            let triangles = (0..rows * wide).filter(|n| n % wide < rows).flat_map(square).collect();
            let points = (0..wide * wide).map(points).collect();
            world.insert(floor, Collider::from(Shape::Mesh { points, triangles }));
        }
        "rocks" => {
            let (plant, area) = (agentengine_land::Plant::Rock, Some(agentengine_core::Vec2::new(first, first)));
            world.insert(floor, agentengine_land::Scatter { plant, density: second, area, ..Default::default() });
        }
        "tiles" => {
            let mut map = agentengine_sprite::Tilemap::new("hill.png");
            let side = first as i32;
            let all = (0..side * side).map(|n| [n % side - side / 2, n / side - side / 2]);
            all.filter(|[x, y]| (x + y) % 2 == 0).for_each(|cell| map.set(0, cell, 0));
            world.insert(floor, map);
            world.insert(floor, crate::Solid {});
        }
        // A disc of thin triangles, and a line there and back, in the plane where all the bodies are.
        "disc" | "line" => {
            use crate::physics::Shape2 as Lines;
            let vec2 = agentengine_core::Vec2::new;
            let round = |at: u32| {
                let (sin, cos) = (f64::from(at) * std::f64::consts::TAU / f64::from(first)).sin_cos();
                vec2(cos as f32 * second, sin as f32 * second)
            };
            let across = |at: u32| vec2((at % 2) as f32 * 2. - 1., (at as f32 / first - 0.5) * 2.) * f64::from(second);
            let shape = if kind == "line" {
                Lines::Line { points: (0..wide).map(across).collect() }
            } else {
                let triangles = (0..wide - 1).map(|at| [wide - 1, at, (at + 1) % (wide - 1)]).collect();
                Lines::Mesh { points: (0..wide - 1).map(round).chain([vec2(0., 0.)]).collect(), triangles }
            };
            world.insert(floor, Transform2::at(vec2(0., 5.)));
            world.insert(floor, Collider2::from(shape));
        }
        _ => panic!("no ground `{kind}`"),
    }
}

/// So far apart on the floor.
fn grid(at: usize, apart: f32) -> [f32; 3] {
    [(at % 100) as f32 * apart - 50. * apart, 0.5, (at / 100) as f32 * apart - 20. * apart]
}

/// What all mods do together. The number says which body it is about, so which mod does it.
#[derive(Default)]
struct Plan {
    prefabs: Vec<(String, String)>,
    /// One after the other, with so many ticks of rest behind each.
    first: Vec<(Vec<(usize, Value)>, usize)>,
    again: Vec<(usize, Value)>,
    /// So many spawns in a tick for all together.
    batch: usize,
    ticks: usize,
    entities: usize,
}

const ALL: [(&str, usize, &str); 65] = [
    ("spread", 256, "boxes of 1 m, 2 m apart on the floor, none may sleep"),
    ("back", 64, "boxes of 1 m at one point, put back to it"),
    ("left", 64, "the same, left alone"),
    ("stacks", 64, "24 boxes at one point each, the points 0.51 m apart in a square, put back"),
    ("stacks left", 64, "the same, left alone"),
    ("apart 24", 64, "24 boxes at one point each, the points 10 m apart, put back"),
    ("apart 8", 64, "8 boxes at one point each, the points 10 m apart, put back"),
    ("apart 8 left", 64, "the same, left alone"),
    ("lattice", 64, "boxes of 1 m, 0.51 m apart in all three directions, put back"),
    ("lattice left", 64, "the same, left alone"),
    (
        "fence",
        32,
        "rods of 10 x 0.01 x 0.01 m, half along x and half along z, that cross in the outer quarter of each, put back",
    ),
    ("fence left", 32, "the same, left alone"),
    ("star", 32, "rods of 10 x 0.1 x 0.1 m through one point, each turned otherwise, put back"),
    ("sizes", 32, "boxes at one point, of 12 sizes from 0.05 m, each 2.1 times the one before, put back"),
    ("sizes slow", 32, "the same with `iterations = 100`"),
    ("hulls", 32, "hulls of 1 m with `POINTS` points at one point, put back"),
    ("hulls fixed", 32, "the same, half of them fixed"),
    ("fixed", 32, "half fixed and half moving boxes of 1 m at one point, the moving ones put back"),
    ("fixed sizes", 32, "the same, the fixed ones of 16 sizes from 0.6 to 2.1 m"),
    ("fixed turned", 32, "the same, the fixed ones of 16 sizes and each turned otherwise"),
    ("fixed parted", 32, "the same, in places with 8 fixed and 8 moving ones, 10 m apart"),
    ("parts", 2, "bodies of `PIECES` boxes each at one point, put back"),
    (
        "leaves",
        64,
        "half boxes at one point, put back, and for the others meshes of 256 triangles that all cross there",
    ),
    ("children", 200, "colliders of 1 m that hang below bodies, 99 below each, all at one point, the bodies put back"),
    ("slow", 32, "boxes of 1 m with `iterations = 100` at one point, put back"),
    ("slow heap", 32, "the same in a heap, 4 by 4 wide, none may sleep"),
    ("slow spread", 64, "the same 2 m apart on the floor, none may sleep"),
    ("slow one", 32, "one of them in a heap of others with `iterations = 0`, none may sleep"),
    ("chain", 32, "boxes fastened to the one before with a ball joint, with `iterations = 100`, none may sleep"),
    ("walkers", 4, "characters at one point, put back"),
    ("walkers left", 4, "the same, left alone"),
    ("walkers meet", 4, "characters that walk to one point from up to 60 m around"),
    ("walkers fixed", 4, "half characters and half fixed boxes of 1 m at one point, the characters put back"),
    (
        "walkers half",
        128,
        "so many bodies as the limit counts them: half fixed boxes, and characters at the same point, put back",
    ),
    ("walkers spread", 16, "characters 2 m apart that walk"),
    ("sensors", 64, "sensors of 1 m with a body at one point, put back"),
    ("sensors fixed", 32, "half sensors without a body and half moving boxes at one point, put back"),
    ("large", 1, "boxes of 200 x 1 x 200 m on a field of 400 x 400 cells, moved and turned in each tick"),
    ("large beside", 2, "the same, the first one a triangle of 1,000 km that lies still"),
    ("large over many", 64, "one box of 200 x 1 x 200 m over boxes of 1 m that are 2 m apart, moved and turned"),
    ("sizes left", 32, "as `sizes`, left alone"),
    ("sizes slow left", 32, "as `sizes slow`, left alone"),
    ("slow left", 32, "as `slow`, left alone"),
    ("fixed left", 32, "as `fixed`, left alone"),
    ("hulls left", 32, "as `hulls`, left alone"),
    ("hulls and boxes", 32, "a quarter such hulls, a quarter of them fixed, and the others boxes, half of them fixed"),
    ("flat", 32, "boxes of 1 m in the plane at one point, put back"),
    ("flat fixed", 32, "the same, half of them fixed"),
    ("flat hulls", 32, "hulls with `POINTS` points in the plane at one point, put back"),
    ("flat hulls fixed", 32, "the same, half of them fixed"),
    ("resting", 32, "boxes of 1 m, 1.2 m apart on a sheet of triangles, put back"),
    ("walkers resting", 4, "characters 1.2 m apart on such a sheet, put back"),
    ("edge", 4, "boxes of 1 m that hold a small `statue` right behind one side, put back"),
    ("sunk", 32, "the same, 4.5 cm deep in it"),
    ("halfway", 4, "the same, half of each below it"),
    ("hulls anew", 8, "hulls with `POINTS` points at one point, that get other points in each tick"),
    ("debris", 64, "boxes of 0.2 m at one point that do not hit each other, put back"),
    ("kinematic", 64, "kinematic boxes of 0.2 m at one point, put back"),
    ("two each", 64, "bodies with two colliders each at one point, put back"),
    ("cones", 64, "cones of 1 m at one point, put back"),
    ("hollow", 4, "balls of 264 triangles at one point, put back"),
    ("fast", 64, "boxes of 1 m that all leave one point with 200 m a second and are `continuous`, put back"),
    ("room", 32, "boxes of 0.98 m in a closed room for 27 of them, five of them its walls"),
    ("walkers in boxes", 32, "half boxes of 0.3 m at one point, and characters among them, all put back"),
    ("asleep", 32, "half boxes that sleep locked at one point, and as many put onto them again and again"),
];
/// These need a count from outside, or belong to the game.
const MORE: [(&str, usize, &str); 8] = [
    ("small", 32, "boxes with a side of `SIDE`, twice as far apart, none may sleep"),
    ("ball", 1, "balls in the plane with a radius of `SIDE`, moved in each tick"),
    ("theirs", 64, "boxes of the game, 2 m apart, put to one point in each tick"),
    ("scaled", 64, "boxes of 1 m, 3 m apart, made 100 times as large, put back"),
    ("on theirs", 32, "boxes of 1 m, put back to one point where the game has 200 fixed ones of the same size"),
    ("walkers on theirs", 4, "characters, put back to one point where the game has 200 fixed boxes of 1 m"),
    ("leaves in their heap", 64, "such meshes with triangles of 5 m, all across a heap of 250 boxes of the game"),
    ("in their heap", 32, "fixed boxes of 16 sizes from 0.6 to 2.1 m, moved about in a heap of 250 boxes of the game"),
];

/// Each has as many triangles as four bodies count for.
fn leaves(what: &str, n: usize) -> usize {
    if what == "leaves" { n / 8 } else { n / 4 }
}

fn plan(what: &str, n: usize, mods: usize) -> Plan {
    const BOX: &str = "collider.shape.box.size = [1.0, 1.0, 1.0]\n";
    const BODY: &str = "body.kind = 'dynamic'\n";
    const AWAKE: &str = "body.can_sleep = false\n";
    let slowly = format!("body.iterations = {}\n", TURNS.load(Relaxed));
    const POINT: [f32; 3] = [0., 5., 0.];
    let own = |at: usize| format!("yard{}:b{at}", at % mods);
    let put =
        |at: usize, place: [f32; 3]| (at, json!(["write", format!("world/{}/transform/position", own(at)), place]));
    let mut plan = Plan { batch: 96, ticks: 240, entities: n, ..Plan::default() };
    let mut prefab = |name: &str, text: String| plan.prefabs.push((name.to_owned(), format!("spawned = true\n{text}")));
    // The kind and the place of each.
    let mut kind: Box<dyn Fn(usize) -> String> = Box::new(|_| "one".to_owned());
    let mut place: Box<dyn Fn(usize) -> [f32; 3]> = Box::new(|_| POINT);
    let mut moves: Box<dyn Fn(usize) -> bool> = Box::new(|_| !what.ends_with("left"));
    let stack = |size: usize, apart: f32, wide: usize| {
        move |at: usize| {
            let at = at / size;
            [(at % wide) as f32 * apart, 5., (at / wide) as f32 * apart]
        }
    };
    let mut slow = 0;
    match what.strip_suffix(" left").unwrap_or(what) {
        "spread" | "scaled" => {
            prefab("one", format!("{BOX}{BODY}{AWAKE}"));
            let apart = if what == "spread" { 2. } else { 3. };
            place = Box::new(move |at| grid(at, apart));
            moves = Box::new(move |_| what == "scaled");
        }
        "back" | "left" | "on theirs" => prefab("one", format!("{BOX}{BODY}")),
        "stacks" => {
            prefab("one", format!("{BOX}{BODY}"));
            let wide = ((n / 24) as f32).sqrt().ceil().max(1.) as usize;
            place = Box::new(stack(24, 0.51, wide));
        }
        "apart 24" | "apart 8" => {
            prefab("one", format!("{BOX}{BODY}"));
            place = Box::new(stack(if what == "apart 24" { 24 } else { 8 }, 10., 30));
        }
        "lattice" => {
            prefab("one", format!("{BOX}{BODY}"));
            let wide = (n as f32).cbrt().ceil() as usize;
            place = Box::new(move |at| [at % wide, at / wide / wide, at / wide % wide].map(|x| x as f32 * 0.51 + 1.));
        }
        "fence" => {
            prefab("rod0", format!("collider.shape.box.size = [10.0, 0.01, 0.01]\n{BODY}"));
            prefab("rod1", format!("collider.shape.box.size = [0.01, 0.01, 10.0]\n{BODY}"));
            kind = Box::new(|at| format!("rod{}", at % 2));
            place = Box::new(move |at| {
                // Between 2.6 and 4.9 m from the middle of the others.
                let far = 2.6 + 2.3 * (at / 2) as f32 / (n / 2) as f32;
                if at % 2 == 0 { [0., 5., far] } else { [far, 5., 0.] }
            });
        }
        "star" => {
            for at in 0..64 {
                let (a, b) = (at as f32 * 2.4, 1. - (at as f32 + 0.5) / 64.);
                let r = (1. - b * b).sqrt();
                // From x to this way: the axis is x cross it, and the length is made right below.
                let to = [a.cos() * r, b, a.sin() * r];
                let turn = [0., -to[2], to[1], 1. + to[0]];
                let long = turn.iter().map(|x| x * x).sum::<f32>().sqrt();
                let turn = turn.map(|x| x / long);
                prefab(
                    &format!("rod{at}"),
                    format!("collider.shape.box.size = [10.0, 0.1, 0.1]\ncollider.rotation = {turn:?}\n{BODY}"),
                );
            }
            kind = Box::new(|at| format!("rod{}", at % 64));
        }
        "sizes" | "sizes slow" => {
            let more = if what == "sizes" { "" } else { &slowly };
            for at in 0..12 {
                let size = 0.05 * 2.1_f32.powi(at);
                prefab(
                    &format!("size{at}"),
                    format!("collider.shape.box.size = [{size:?}, {size:?}, {size:?}]\n{BODY}{more}"),
                );
            }
            kind = Box::new(|at| format!("size{}", at % 12));
        }
        "fixed" | "fixed sizes" | "fixed turned" | "fixed parted" => {
            prefab("one", format!("{BOX}{BODY}"));
            for at in 0..16 {
                let size = if ["fixed sizes", "fixed turned"].contains(&what) { 0.6 + 0.1 * at as f32 } else { 1. };
                let half = if what == "fixed turned" { at as f32 * 0.09 } else { 0. };
                let turn = [half.sin() * 0.6, half.sin() * 0.8, 0., half.cos()];
                let text =
                    format!("collider.shape.box.size = [{size:?}, {size:?}, {size:?}]\ncollider.rotation = {turn:?}\n");
                prefab(&format!("size{at}"), text);
            }
            kind = Box::new(|at| if at % 2 == 0 { format!("size{}", at / 2 % 16) } else { "one".into() });
            moves = Box::new(|at| at % 2 == 1 && !what.ends_with("left"));
            if what == "fixed parted" {
                place = Box::new(stack(16, 10., 30));
            }
        }
        "parts" => {
            let count = PIECES.load(Relaxed);
            let piece = |at: usize| {
                let [x, y, z] = [at % 4, at / 4 % 4, at / 16].map(|x| x as f32 * 0.05);
                format!("{{ shape = {{ box = {{ size = [1.0, 1.0, 1.0] }} }}, offset = [{x:?}, {y:?}, {z:?}] }}")
            };
            let pieces: Vec<_> = (0..count).map(piece).collect();
            prefab("one", format!("{BODY}collider.shape.compound.parts = [{}]\n", pieces.join(", ")));
            plan.batch = (128 / count).max(1);
        }
        "leaves" | "leaves in their heap" => {
            let far = if what == "leaves" { 1. } else { 3. };
            let corner = |at: usize| {
                let (leaf, a) = ((at / 3) as f32, (at % 3) as f32 * 2.0944);
                // Two ways across each other that lie in its plane, for each leaf others.
                let (b, y) = (leaf * 2.4, 1. - (leaf + 0.5) / 128.);
                let r = (1. - y * y).sqrt();
                let (one, two) = ([b.cos() * r, y, b.sin() * r], [-b.sin(), 0., b.cos()]);
                std::array::from_fn::<f32, 3, _>(|n| (a.cos() * one[n] + a.sin() * two[n]) * far)
            };
            let points: Vec<_> = (0..3 * 256).map(corner).collect();
            let triangles: Vec<_> = (0..256).map(|at| [at * 3, at * 3 + 1, at * 3 + 2]).collect();
            prefab("leaf", format!("collider.shape.mesh = {{ points = {points:?}, triangles = {triangles:?} }}\n"));
            prefab("one", format!("{BOX}{BODY}"));
            let leaves = leaves(what, n);
            kind = Box::new(move |at| if at < leaves { "leaf" } else { "one" }.into());
            if what != "leaves" {
                place = Box::new(|_| [0., 4., 0.]);
            }
            moves = Box::new(move |at| at >= leaves);
            plan.batch = 2;
        }
        "children" => {
            let parts: String = (0..99).map(|at| format!("[parts.p{at}]\n{BOX}")).collect();
            prefab("one", format!("{BODY}{parts}"));
            plan.batch = 1;
        }
        "slow" => prefab("one", format!("{BOX}{BODY}{slowly}")),
        "slow heap" | "slow one" => {
            prefab("one", format!("{BOX}{BODY}{AWAKE}{}", if what == "slow one" { "" } else { &slowly }));
            prefab("first", format!("{BOX}{BODY}{AWAKE}{slowly}"));
            kind = Box::new(|at| if at == 0 { "first" } else { "one" }.into());
            place = Box::new(|at| [(at % 4) as f32 * 0.9, (at / 16) as f32 * 0.9 + 0.5, (at / 4 % 4) as f32 * 0.9]);
            moves = Box::new(|_| false);
        }
        "slow spread" | "chain" => {
            prefab("one", format!("{BOX}{BODY}{AWAKE}{slowly}"));
            let is_chain = what == "chain";
            place =
                Box::new(
                    move |at| {
                        if is_chain { [(at % 100) as f32 * 1.1, 5., (at / 100) as f32 * 1.1] } else { grid(at, 2.) }
                    },
                );
            moves = Box::new(|_| false);
        }
        "walkers" | "walkers on theirs" => prefab("one", "character.walk = [0.1, 0.0, 0.0]\n".into()),
        "walkers meet" | "walkers spread" => {
            for at in 0..64 {
                let a = at as f32 * std::f32::consts::TAU / 64.;
                prefab(
                    &format!("way{at}"),
                    format!("character.walk = [{:?}, 0.0, {:?}]\n", -4. * a.cos(), -4. * a.sin()),
                );
            }
            kind = Box::new(|at| format!("way{}", at % 64));
            place = if what == "walkers spread" {
                Box::new(|at| grid(at, 2.))
            } else {
                Box::new(|at| {
                    let (a, far) = (at as f32 * std::f32::consts::TAU / 64., 6. + (at / 64) as f32 * 2.);
                    [far * a.cos(), 1., far * a.sin()]
                })
            };
            moves = Box::new(|_| false);
        }
        "walkers fixed" => {
            prefab("one", "character.walk = [0.1, 0.0, 0.0]\n".into());
            prefab("wall", BOX.into());
            kind = Box::new(|at| if at % 2 == 0 { "wall" } else { "one" }.into());
            moves = Box::new(|at| at % 2 == 1);
        }
        "walkers half" => {
            prefab("one", "character.walk = [0.1, 0.0, 0.0]\n".into());
            prefab("wall", BOX.into());
            kind = Box::new(move |at| if at < n / 2 { "wall" } else { "one" }.into());
            moves = Box::new(move |at| at >= n / 2);
        }
        "hulls" | "hulls fixed" | "hulls anew" | "hulls and boxes" => {
            let count = POINTS.load(Relaxed);
            let point = |at: usize| {
                let (a, y) = (at as f32 * 2.4, 1. - (at as f32 + 0.5) / count as f32 * 2.);
                let r = (1. - y * y).sqrt();
                [a.cos() * r * 0.5, y * 0.5, a.sin() * r * 0.5]
            };
            // The engine makes only so many of them in a tick.
            plan.batch = 8;
            let hull = format!("collider.shape.hull.points = {:?}\n", (0..count).map(point).collect::<Vec<_>>());
            prefab("one", format!("{hull}{BODY}"));
            prefab("wall", hull);
            if what == "hulls and boxes" {
                prefab("box", format!("{BOX}{BODY}"));
                prefab("block", BOX.into());
                kind = Box::new(|at| ["one", "box", "wall", "block"][at % 4].into());
                moves = Box::new(|at| at % 4 < 2);
            }
            if what == "hulls fixed" {
                kind = Box::new(|at| if at % 2 == 0 { "wall" } else { "one" }.into());
                moves = Box::new(|at| at % 2 == 1);
            }
        }
        "flat" | "flat fixed" | "flat hulls" | "flat hulls fixed" => {
            let count = POINTS.load(Relaxed);
            let point = |at: usize| {
                let a = at as f32 * std::f32::consts::TAU / count as f32;
                [a.cos() * 0.5, a.sin() * 0.5]
            };
            let points: Vec<_> = (0..count).map(point).collect();
            let shape = if what.contains("hulls") {
                plan.batch = 8;
                format!("transform2 = {{}}\ncollider2.shape.hull.points = {points:?}\n")
            } else {
                "transform2 = {}\ncollider2.shape.box.size = [1.0, 1.0]\n".into()
            };
            prefab("one", format!("{shape}body2.kind = 'dynamic'\n"));
            prefab("wall", shape);
            if what.ends_with("fixed") {
                kind = Box::new(|at| if at % 2 == 0 { "wall" } else { "one" }.into());
                moves = Box::new(|at| at % 2 == 1);
            }
        }
        "edge" => {
            prefab("one", format!("{BOX}{BODY}"));
            place = Box::new(|_| [0.475, 5., 0.]);
        }
        "resting" | "sunk" | "halfway" | "walkers resting" => {
            let walks = "character.walk = [0.1, 0.0, 0.0]\n".into();
            prefab("one", if what == "walkers resting" { walks } else { format!("{BOX}{BODY}") });
            let y = match what {
                "resting" => 0.5,
                "walkers resting" => 0.91,
                "sunk" => 0.455,
                _ => 0.,
            };
            place = Box::new(move |at| [(at % 8) as f32 * 1.2 - 4.2, y, (at / 8) as f32 * 1.2 - 4.2]);
        }
        "debris" => {
            let own = "collider.layers = ['debris']\ncollider.hits = ['default']\n";
            prefab("one", format!("collider.shape.box.size = [0.2, 0.2, 0.2]\n{own}{BODY}"));
        }
        "kinematic" => {
            prefab("one", "collider.shape.box.size = [0.2, 0.2, 0.2]\nbody.kind = 'kinematic'\n".into());
        }
        "two each" => {
            prefab("one", format!("{BOX}{BODY}[parts.more]\ntransform.position = [0.1, 0.0, 0.0]\n{BOX}"));
        }
        "cones" => prefab("one", format!("collider.shape.cone = {{ radius = 0.5, height = 1.0 }}\n{BODY}")),
        "hollow" => {
            plan.batch = 1;
            let points: Vec<_> = (0..13 * 12)
                .map(|at| {
                    let (a, b) = ((at / 12) as f32 * 0.2618, (at % 12) as f32 * 0.5236);
                    [a.sin() * b.cos() * 0.5, a.cos() * 0.5, a.sin() * b.sin() * 0.5]
                })
                .collect();
            let square = |at: usize| {
                let (row, next) = (at / 12 * 12, (at + 1) % 12);
                [[at, row + next, at + 12], [at + 12, row + next, row + 12 + next]]
            };
            // Without those at both ends that have no area.
            let triangles: Vec<_> = (0..12 * 12)
                .flat_map(square)
                .filter(|three| {
                    let ends = |end: std::ops::Range<usize>| three.iter().filter(|at| end.contains(at)).count();
                    ends(0..12) < 2 && ends(12 * 12..13 * 12) < 2
                })
                .collect();
            prefab(
                "one",
                format!("collider.shape.mesh = {{ points = {points:?}, triangles = {triangles:?} }}\n{BODY}"),
            );
        }
        "fast" => {
            for at in 0..64 {
                let a = at as f32 * 2.4;
                let way = [a.cos() * 200., 20., a.sin() * 200.];
                prefab(&format!("way{at}"), format!("{BOX}{BODY}body.continuous = true\nbody.velocity = {way:?}\n"));
            }
            kind = Box::new(|at| format!("way{}", at % 64));
        }
        "room" => {
            let walls = [[1., 3., 5.], [1., 3., 5.], [5., 3., 1.], [5., 3., 1.], [5., 1., 5.]];
            for (at, size) in walls.iter().enumerate() {
                prefab(&format!("wall{at}"), format!("collider.shape.box.size = {size:?}\n"));
            }
            prefab("one", format!("collider.shape.box.size = [0.98, 0.98, 0.98]\n{BODY}{AWAKE}"));
            kind = Box::new(|at| if at < 5 { format!("wall{at}") } else { "one".into() });
            place = Box::new(|at| match at {
                0 => [-2., 1.5, 0.],
                1 => [2., 1.5, 0.],
                2 => [0., 1.5, -2.],
                3 => [0., 1.5, 2.],
                4 => [0., 3.5, 0.],
                _ => [(at % 3) as f32 - 1., 0.5 + (at / 9 % 3) as f32, (at / 3 % 3) as f32 - 1.],
            });
            moves = Box::new(|_| false);
        }
        "walkers in boxes" => {
            prefab("one", "character.walk = [0.1, 0.0, 0.0]\n".into());
            prefab("small", format!("collider.shape.box.size = [0.3, 0.3, 0.3]\n{BODY}"));
            kind = Box::new(move |at| if at < n / 2 { "small" } else { "one" }.into());
        }
        "sensors" => prefab("one", format!("{BOX}{BODY}collider.sensor = true\n")),
        "sensors fixed" => {
            prefab("one", format!("{BOX}{BODY}"));
            prefab("wall", format!("{BOX}collider.sensor = true\n"));
            kind = Box::new(|at| if at % 2 == 0 { "wall" } else { "one" }.into());
            moves = Box::new(|at| at % 2 == 1);
        }
        "large" | "large over many" | "large beside" => {
            let side = SIDE.load(Relaxed);
            prefab("large", format!("collider.shape.box.size = [{side}.0, 1.0, {side}.0]\n{BODY}"));
            prefab("one", format!("{BOX}{BODY}"));
            let far = "points = [[0.0, 0.0, 0.0], [0.0, 0.0, 1e6], [1e6, 0.0, 0.0]], triangles = [[0, 1, 2]]";
            prefab("huge", format!("collider.shape.mesh = {{ {far} }}\n"));
            let only = what != "large over many";
            let is_beside = what == "large beside";
            kind = Box::new(move |at| match at {
                0 if is_beside => "huge".into(),
                _ if only || at == 0 => "large".into(),
                _ => "one".into(),
            });
            place = Box::new(move |at| {
                if is_beside && at == 0 {
                    [500., -50., 500.]
                } else if only || at == 0 {
                    [0., 0.6, 0.]
                } else {
                    grid(at, 2.)
                }
            });
            moves = Box::new(move |at| if is_beside { at > 0 } else { only || at == 0 });
        }
        "small" => {
            let side = SIDE.load(Relaxed) as f32;
            prefab("one", format!("collider.shape.box.size = [{side:?}, {side:?}, {side:?}]\n{BODY}{AWAKE}"));
            // In a square around the middle, a little above the ground.
            let wide = (n as f32).sqrt().ceil();
            place = Box::new(move |at| {
                let [x, z] = [at % wide as usize, at / wide as usize].map(|n| (n as f32 - wide / 2.) * side * 1.5);
                [x, side / 2. + 0.3, z]
            });
            moves = Box::new(|_| false);
        }
        "ball" => {
            let side = SIDE.load(Relaxed);
            let own = "transform2 = {}\nbody2.kind = 'dynamic'\ncollider2.shape.ball.radius";
            prefab("one", format!("{own} = {side}.0\n"));
        }
        "asleep" => {
            prefab("one", format!("{BOX}{BODY}"));
            prefab(
                "still",
                format!("{BOX}{BODY}body.lock = ['move_x', 'move_y', 'move_z', 'turn_x', 'turn_y', 'turn_z']\n"),
            );
            kind = Box::new(move |at| if at < n / 2 { "still" } else { "one" }.into());
            moves = Box::new(move |at| at >= n / 2);
            slow = n / 2;
        }
        "in their heap" => {
            for at in 0..16 {
                let size = 0.6 + 0.1 * at as f32;
                prefab(&format!("size{at}"), format!("collider.shape.box.size = [{size:?}, {size:?}, {size:?}]\n"));
            }
            kind = Box::new(|at| format!("size{}", at % 16));
            place =
                Box::new(|at| [(at % 3) as f32 * 0.4 - 0.4, 3. + (at / 9 % 3) as f32 * 0.4, (at / 3 % 3) as f32 * 0.4]);
        }
        "theirs" => {}
        _ => panic!("no arrangement `{what}`"),
    }
    if what == "ball" {
        plan.first.push(((0..n).map(|at| (at, json!(["spawn", "one", format!("b{at}"), [0., 0., 0.]]))).collect(), 0));
        let put = |tick: usize, at: usize| {
            (at, json!(["write", format!("world/{}/transform2/position", own(at)), [tick as f32 * 0.3, 0.]]))
        };
        plan.again = (0..16).flat_map(|tick| (0..n).map(move |at| (tick, at))).map(|(t, at)| put(t, at)).collect();
        return plan;
    }
    if what == "theirs" {
        plan.again =
            (0..n).map(|at| (at, json!(["write", format!("world/box-{at}/transform/position"), POINT]))).collect();
        return plan;
    }
    if what.ends_with("left") || what.ends_with("meet") {
        plan.ticks = 700;
    }
    let bodies = match what {
        "children" => n / 99,
        "leaves" => leaves(what, n) + n / 2,
        "leaves in their heap" => leaves(what, n),
        "walkers half" | "walkers in boxes" => n / 2 + n / 2 / crate::mods::bodies::WALKS,
        _ => n,
    };
    plan.entities = match what {
        "children" => n,
        "two each" => 2 * n,
        _ => bodies,
    };
    let spawn = |at: usize| (at, json!(["spawn", kind(at), format!("b{at}"), place(at)]));
    // Those that shall sleep come first and get a second for it.
    if slow > 0 {
        plan.first.push(((0..slow).map(spawn).collect(), 90));
    }
    plan.first.push(((slow..bodies).map(spawn).collect(), 0));
    if what == "scaled" {
        let scale = |at| (at, json!(["write", format!("world/{}/transform/scale", own(at)), [100., 100., 100.]]));
        plan.first.push(((0..n).map(scale).collect(), 0));
    }
    if what == "chain" {
        let fasten = |at: usize| {
            let joint = json!({ "to": own(at - 1), "kind": "ball", "anchor": [-0.55, 0., 0.] });
            (at, json!(["write", format!("world/{}/joint", own(at)), joint]))
        };
        plan.first.push(((1..n).filter(|at| at % 100 > 0).map(fasten).collect(), 0));
    }
    plan.again = (0..bodies).filter(|at| moves(*at)).map(|at| put(at, place(at))).collect();
    if what.starts_with("flat") {
        let put = |at: usize| (at, json!(["write", format!("world/{}/transform2/position", own(at)), [0., 5.]]));
        plan.again = (0..bodies).filter(|at| moves(*at)).map(put).collect();
    }
    if what == "hulls anew" {
        let count = POINTS.load(Relaxed);
        let round = |tick: usize, at: usize| {
            let point = |nth: usize| {
                let (a, y) = (nth as f32 * 2.4 + tick as f32 * 0.013, 1. - (nth as f32 + 0.5) / count as f32 * 2.);
                let r = (1. - y * y).sqrt() * 0.5;
                [a.cos() * r, y * 0.5, a.sin() * r]
            };
            let points: Vec<_> = (0..count).map(point).collect();
            (at, json!(["write", format!("world/{}/collider/shape", own(at)), {"hull": {"points": points}}]))
        };
        plan.again = (0..240).flat_map(|tick| (0..n).map(move |at| (tick, at))).map(|(t, at)| round(t, at)).collect();
    }
    if what.starts_with("large") {
        // Another place and another turn in each of 16 ticks.
        let all: Vec<_> = (0..bodies).filter(|at| moves(*at)).collect();
        let turned = |tick: usize, at: usize| {
            let (sin, cos) = (tick as f32 * 0.02 + 0.01).sin_cos();
            let place = [tick as f32 * 0.3, 0.6, 0.];
            let turn = json!(["write", format!("world/{}/transform/rotation", own(at)), [0., sin, 0., cos]]);
            [put(at, place), (at, turn)]
        };
        plan.again =
            (0..16).flat_map(|tick| all.iter().flat_map(move |at| turned(tick, *at)).collect::<Vec<_>>()).collect();
    }
    plan
}

/// The replies of one mod, tick after tick, and from where they begin again.
fn replies(plan: &Plan, what: &str, who: usize, mods: usize) -> (Vec<Value>, usize) {
    let mine = |acts: &[(usize, Value)]| -> Vec<Value> {
        acts.iter().filter(|(at, _)| at % mods == who).map(|(_, act)| act.clone()).collect()
    };
    let none = || json!([[], null]);
    // One tick before anything happens.
    let mut ticks = vec![none()];
    for (acts, rest) in &plan.first {
        let is_spawn = acts.first().is_some_and(|(_, act)| act[0] == "spawn");
        let size = (if is_spawn { plan.batch } else { 160 } / mods).max(1);
        ticks.extend(mine(acts).chunks(size).map(|acts| json!([acts, null])));
        ticks.extend((0..*rest).map(|_| none()));
    }
    let from = ticks.len();
    let size = match what {
        "hulls anew" => plan.again.len().div_ceil(240),
        "ball" | "large" | "large over many" | "large beside" => plan.again.len().div_ceil(16),
        _ => 240 / mods,
    };
    ticks.extend(mine(&plan.again).chunks(size.max(1)).map(|acts| json!([acts, null])));
    if from == ticks.len() {
        ticks.push(none());
    }
    (ticks, from)
}

struct Round {
    ticks: Vec<Value>,
    from: usize,
}
struct Turns {
    all: Arc<Round>,
    send: Encoder,
    at: usize,
}
struct Rounds(Arc<Round>);
impl Module for Rounds {
    fn start(&self, _: Limits) -> Result<Box<dyn Instance>> {
        Ok(Box::new(Turns { all: self.0.clone(), send: Encoder::default(), at: 0 }))
    }
}
impl Instance for Turns {
    fn call(&mut self, what: Call, _: &[u8]) -> Result<Vec<u8>, Trap> {
        let value = match what {
            Call::Tick => {
                let at = self.at;
                self.at = if at + 1 < self.all.ticks.len() { at + 1 } else { self.all.from };
                &self.all.ticks[at]
            }
            _ => &Value::Null,
        };
        self.send.encode(value).map_err(|error| Fault::new(error.to_string()))
    }
    fn spent(&self) -> Spent {
        Spent::default()
    }
    fn has_room(&self, _: usize) -> bool {
        true
    }
    fn restart(&mut self) -> Result<()> {
        self.send = Encoder::default();
        Ok(())
    }
}

struct Took {
    middle: f64,
    longest: f64,
    step: f64,
    memory: f64,
    is_wrong: bool,
}

fn arrange(what: &str, n: usize, mods: usize, is_real: bool) -> Took {
    let plan = plan(what, n, mods);
    OWN.store(if what == "theirs" { n } else { 0 }, Relaxed);
    let walls = if what.ends_with("on theirs") { THEIRS.load(Relaxed) } else { 0 };
    WALLS.store(walls, Relaxed);
    let heap = if what.ends_with("in their heap") { 250 } else { 0 };
    HEAP.store(heap, Relaxed);
    let root = folder();
    for (name, text) in &plan.prefabs {
        fs::write(root.path().join(format!("assets/prefabs/{name}.toml")), text).unwrap();
    }
    let names: Vec<String> = (0..mods).map(|at| format!("yard{at}")).collect();
    let rounds: Vec<Arc<Round>> = (0..mods)
        .map(|who| {
            let (ticks, from) = replies(&plan, what, who, mods);
            Arc::new(Round { ticks, from })
        })
        .collect();
    let share = Share::of(mods);
    let (pages, way, first) = super::pace::a_way(share.limits.memory);
    for (who, (name, round)) in names.iter().zip(&rounds).enumerate() {
        let wasm = if is_real {
            // What was said once is only a number afterwards, so the round is there twice: as it is new, and as it is known.
            let mut send = Encoder::default();
            let mut all: Vec<_> = round.ticks.iter().map(|tick| send.encode(tick).unwrap()).collect();
            all.extend(round.ticks[round.from..].iter().map(|tick| send.encode(tick).unwrap()));
            let mut text = String::new();
            for one in 0..all.len() {
                let next = if one + 1 < all.len() { one + 1 } else { round.ticks.len() };
                writeln!(
                    text,
                    "global.get $n i32.const {one} i32.eq if i32.const {next} global.set $n REPLY{one} return end"
                )
                .unwrap();
            }
            let wasm = |rounds: u64| {
                let round = "local.get $at i32.load local.set $at ".repeat(32);
                let burn = format!(
                    "i32.const {first} local.set $at i32.const 0 local.set $size loop {round}
                    local.get $size i32.const 1 i32.add local.tee $size i32.const {rounds} i32.lt_u br_if 0 end"
                );
                let tick = format!("{} {text} unreachable", if rounds > 0 { &burn } else { "" });
                guest_that_keeps(&format!("{pages}) {way}"), "", &tick, "i64.const 1", "i64.const 1", &all)
            };
            let one = super::pace::spent(&wasm(1));
            let each = super::pace::spent(&wasm(2)) - one;
            wasm(if IS_FULL.load(Relaxed) { (share.limits.fuel * 6 / 7 - one) / each } else { 0 })
        } else {
            fixed(json!([]), json!(1))
        };
        install(
            root.path(),
            name,
            &format!(
                "reads = ['world/yard{who}:b{who}/transform/position']
            does = ['write:world/*/transform/**', 'write:world/*/transform2/**', 'write:world/*/joint',
                'write:world/*/collider/**', 'spawn:*']"
            ),
            &wasm,
        );
    }
    let active = names.iter().map(Choice::with_code).collect();
    let mut play = Play::<Yard>::with_mods(root.path(), 1, None, &Selection { active }).unwrap();
    if !is_real {
        let session = &mut play.host.session;
        let base = session.base().clone();
        let (mut runner, _) = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base);
        for (one, round) in runner.mods.iter_mut().zip(&rounds) {
            one.module = Some(Arc::new(Rounds(round.clone())));
        }
        session.run_mods(&names, Box::new(runner));
    }
    let mut play = play.still();
    play.host.session.loud = false;
    let before = NOW.load(Relaxed);
    MOST.store(before, Relaxed);
    // Until all of it is there, and then.
    let made = rounds.iter().map(|round| round.from).max().unwrap();
    let (mut times, mut steps) = (Vec::new(), Vec::new());
    let (mut longest, mut late, mut above, mut refused, mut sum) = ((0., 0), 0_f64, 0, 0, 0.);
    for at in 0..made + plan.ticks {
        let began = Instant::now();
        play.step(1);
        let time = began.elapsed().as_secs_f64() * 1e3;
        if at > 0 {
            above += usize::from(time > 30.);
            if time > longest.0 {
                longest = (time, at);
            }
        }
        if at >= made {
            times.push(time);
            steps.push(STEP.load(Relaxed) as f64 / 1e6);
            late = late.max(time);
        }
        if let Some(code) = &play.host.session.state.mods {
            refused += code.left.iter().map(|left| left[2]).sum::<usize>();
        }
        sum += time;
        // A second of it says enough if each tick is long.
        if sum > plan.ticks as f64 * 25. || time > 2_000. {
            break;
        }
    }
    let memory = (MOST.load(Relaxed) - before) as f64 / MB;
    let counts = agentengine_reflect::find(&play.game().physics, "counts").unwrap()[0].1.clone();
    let there = play.game().world.len() - 1 - walls - heap;
    let count = times.len();
    times.sort_by(f64::total_cmp);
    steps.sort_by(f64::total_cmp);
    let of = |all: &[f64]| all.get(all.len() / 2).copied().unwrap_or(f64::NAN);
    let is_off = play.host.session.state.mods_broken().is_some_and(|all| !all.is_empty());
    let is_wrong =
        refused > 0 || there != plan.entities || is_off || play.log().iter().any(|line| line.contains("yard"));
    let mut wrong = String::new();
    if is_wrong {
        let log = play.log().join(" | ").replace('\n', " ");
        wrong =
            format!(" !! {refused} refused, {there} of {}: {}", plan.entities, &log[..log.floor_char_boundary(300)]);
    }
    let took = Took { middle: of(&times), longest: longest.0, step: of(&steps), memory, is_wrong };
    println!(
        "{what:15} {n:6} by {mods:2}{}: middle {:7.2} (physics {:7.2}), longest {:7.1} in tick {} (after all are there {late:.1}), {above} above 30 ms, {:6.0} MB, contacts {}, {count} ticks{wrong}",
        if is_real { " real" } else { "" },
        took.middle,
        took.step,
        took.longest,
        longest.1,
        memory,
        counts["contacts"],
    );
    took
}

/// `ONLY` names some with a comma between them, `N` and `MODS` give one number, `REAL` runs code instead of a list, `FULL`
/// lets it use its fuel too, and `ROOM` sets the limit. `SIDE` is that of the large boxes, in place of 200 m, and `POINTS`
/// is how many a hull has. `THEIRS` is how many fixed boxes the game has, `APART` how many centimetres they are apart, and
/// `TURNS` the `iterations` of the slow ones, `PIECES` how many boxes a body with parts has. `GROUND` is a kind and two numbers for [`ground`], such as `mesh,400,1`.
#[test]
#[ignore = "a measurement"]
fn bodies_that_mods_make() {
    CEILING.store(2 << 30, Relaxed);
    let var = |name: &str| std::env::var(name).ok();
    if let Some(room) = var("ROOM") {
        ROOM.store(room.parse().unwrap(), Relaxed);
    }
    if let Some(side) = var("SIDE") {
        SIDE.store(side.parse().unwrap(), Relaxed);
    }
    if let Some(points) = var("POINTS") {
        POINTS.store(points.parse().unwrap(), Relaxed);
    }
    for (name, kept) in [("THEIRS", &THEIRS), ("APART", &APART), ("TURNS", &TURNS), ("PIECES", &PIECES)] {
        if let Some(number) = var(name) {
            kept.store(number.parse().unwrap(), Relaxed);
        }
    }
    let chosen = var("GROUND").map(|text| {
        let mut parts = text.split(',');
        let name = parts.next();
        let kind = ["disc", "floor", "heights", "line", "mesh", "rocks", "sheet", "statue", "tiles"]
            .into_iter()
            .find(|kind| Some(*kind) == name);
        let mut next = || parts.next().map_or(0., |n| n.parse().unwrap());
        (kind.expect("a known ground"), next(), next())
    });
    let only = var("ONLY");
    let mods = var("MODS").map_or(1, |mods| mods.parse().unwrap());
    IS_FULL.store(var("FULL").is_some(), Relaxed);
    let is_real = var("REAL").is_some() || IS_FULL.load(Relaxed);
    let most = var("MOST").map_or(16_384, |most| most.parse().unwrap());
    for (what, first, text) in ALL.into_iter().chain(MORE) {
        if only.as_ref().is_some_and(|only| !only.split(',').any(|one| one == what)) {
            continue;
        }
        *GROUND.lock().unwrap() = chosen.unwrap_or(match what {
            "large" => ("heights", 400., 1.),
            "large beside" => ("mesh", 100., 1.),
            "ball" => ("tiles", 100., 0.),
            "resting" | "sunk" | "halfway" | "walkers resting" => ("sheet", 200., 0.05),
            what if what.starts_with("flat") => ("tiles", 2., 0.),
            _ => ("floor", 0., 0.),
        });
        println!("# {what}: {text}");
        if let Some(n) = var("N") {
            n.split(',').for_each(|n| _ = arrange(what, n.parse().unwrap(), mods, is_real));
            continue;
        }
        let mut n = first;
        while n <= most {
            let took = arrange(what, n, mods, is_real);
            // The next one has four times as many pairs.
            if took.is_wrong || took.longest > 250. || took.memory > 500. {
                break;
            }
            n *= 2;
        }
    }
}
