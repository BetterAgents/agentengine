//! Looks for mods that cost much and keep all limits. A mod is made from a row of bytes, so whatever is found can be run
//! again alone, and a change of some bytes gives one that is nearly the same. The replies come from a list and not from
//! code, as what a mod computes is counted as fuel. All that the engine does with them is the usual way.
use super::*;
use agentengine_mods::pack::Encoder;
use agentengine_mods::{Call, Instance, Limits, Module, Spent, Trap};
use agentengine_nav::{Grid, NavMesh, NavSettings, Piece};
use agentengine_physics::{Body, Collider, Physics};
use agentengine_platform::{instructions, processor_time};
use agentengine_reflect::Map;
use agentengine_sprite::{Cells, Frames};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[path = "bodies.rs"]
mod bodies;

static NOW: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// What this thread has asked for since it began. Other tests run beside this one.
    static ALL: Cell<u64> = const { Cell::new(0) };
}
/// Whoever takes more ends at once. Only a search sets it.
static CEILING: AtomicUsize = AtomicUsize::new(usize::MAX);

struct Counted;
// SAFETY: It gives each request to the system as it is.
#[expect(unsafe_code, reason = "an allocator")]
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        MOST.fetch_max(now, Relaxed);
        // A thread that ends still allocates.
        let _ = ALL.try_with(|all| all.set(all.get() + layout.size() as u64));
        if now > CEILING.load(Relaxed) {
            std::process::abort();
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counted = Counted;

#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Sign {
    size: f32,
    text: String,
    pages: Vec<u32>,
    cells: Cells,
    frames: Frames,
    more: BTreeMap<String, Vec<String>>,
}
#[derive(Clone, Default, Reflect)]
#[reflect(default)]
struct Node {
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
    all: Vec<Node>,
}
#[derive(Clone, Reflect)]
struct Zoo {
    world: World,
    physics: Physics,
    grid: Grid,
    mesh: NavMesh,
    lists: BTreeMap<String, Vec<f32>>,
    tree: Node,
    text: String,
    price: f32,
}
#[derive(Clone, Reflect)]
enum Order {
    Say(String),
    Show(Frames),
    Mark(Vec<Cells>),
    Grow(Node),
    Clear,
    Ask(u32),
}
impl Game for Zoo {
    const NAME: &str = "town";
    type Command = Order;
    fn settings(settings: &mut Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["**"],
            sends: &["*"],
            does: &[
                "write:world/**",
                "write:world/*/parent",
                "write:lists/**",
                "write:tree/**",
                "write:text",
                "spawn:*",
                "remove:*",
                "play",
                "tell",
            ],
            answers: &[("price", f32::describe), ("look", Sign::describe), ("way", Node::describe)],
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>().add::<Sign>();
        agentengine_physics::types(types);
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for name in ["hall", "gate", "big"] {
            let one = world.spawn(name);
            world.insert(one, Lamp { power: 1. });
            world.insert(one, Sign::default());
        }
        let big = world.find("big").unwrap();
        let cells = &mut world.get_mut::<Sign>(big).unwrap().cells;
        for (x, y) in (0..256).flat_map(|x| (0..256).map(move |y| (x, y))) {
            cells.set([x, y], ((x * 7 + y * 13) % 50) as u32);
        }
        let floor = world.spawn("floor");
        world.insert(floor, Transform::at(Vec3::new(0., -0.5, 0.)));
        world.insert(floor, Collider::cuboid(Vec3::new(90., 1., 90.)));
        for at in 0..300 {
            let one = world.spawn(&format!("lamp-{at}"));
            world.insert(one, Lamp { power: 1. });
            world.insert(one, Transform::at(Vec3::new((at % 20) as f32 * 2., 0.5, (at / 20) as f32 * 2.)));
            if at < 40 {
                world.insert(one, Collider::cuboid(Vec3::ONE));
                world.insert(one, Body::dynamic());
            }
        }
        let ground = Piece::block(agentengine_core::Aabb::new(Vec3::new(-20., -1., -20.), Vec3::new(20., 0., 20.)));
        let mesh = NavMesh::build(NavSettings::default(), [("floor", ground)])?;
        Ok(Self {
            world,
            physics: Physics::new(),
            grid: Grid::new(128, 128),
            mesh,
            lists: BTreeMap::new(),
            tree: Node::default(),
            text: String::new(),
            price: 0.,
        })
    }
    fn step(&mut self, step: &mut Step<Order>) {
        // Once is enough, however many ask for it: to look through its own world is the work of the game.
        if step.commands.iter().any(|order| matches!(order, Order::Clear)) {
            let own = |world: &World, one: &Entity| world.name(*one).is_some_and(|name| name.starts_with("zoo"));
            let all: Vec<Entity> = self.world.entities().filter(|one| own(&self.world, one)).collect();
            all.into_iter().for_each(|one| _ = self.world.despawn(one));
        }
        for order in step.commands {
            match order {
                Order::Ask(count) => {
                    self.price = (0..1024.min(*count)).map(|_| step.ask("price", 1_f32)).sum();
                    for _ in 0..1024.min(*count) / 64 {
                        self.price += step.ask("look", Sign::default()).size;
                        self.price += step.ask("way", Node::default()).all.len() as f32;
                    }
                }
                Order::Clear | Order::Say(_) | Order::Show(_) | Order::Mark(_) | Order::Grow(_) => {}
            }
        }
        // It takes away what a mod has written there.
        if let Some(sign) = self.world.find("hall").and_then(|hall| self.world.get_mut::<Sign>(hall)) {
            sign.text.clear();
        }
        self.lists.remove("a");
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// Reads a trial. After the last byte there are zeros.
struct Draw<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Draw<'_> {
    fn byte(&mut self) -> usize {
        self.at += 1;
        self.bytes.get(self.at - 1).copied().unwrap_or(0).into()
    }
    fn is_over(&self) -> bool {
        self.at >= self.bytes.len()
    }
    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.byte() % all.len()]
    }
    /// From 1 to 63,488, and small ones as often as large ones.
    fn size(&mut self) -> usize {
        let byte = self.byte();
        (1 << (byte >> 4)) + (((byte & 15) << (byte >> 4)) >> 4)
    }
    fn number(&mut self) -> Value {
        const ALL: [f64; 10] = [0., 1., -1., 7., 0.5, 1e9, -1e9, 1e38, 1e308, 4_294_967_295.];
        let one = self.pick(&ALL);
        if one.fract() == 0. && one.abs() < 1e10 { json!(one as i64) } else { json!(one) }
    }
    /// What stands for more than it says.
    fn short(&mut self) -> String {
        let much = self.pick(&[1, 31, 32, 100, 1568, 5000, 50_000, 1_000_000, 4_000_000_000_u32]);
        match self.byte() % 5 {
            0 => format!("{much}*1"),
            1 => format!("0-{much}"),
            2 => format!("{much}*0 1"),
            3 => format!("{much}*{}", "a".repeat(self.size().min(100))),
            _ => format!("1 2*3 {much}*4 0*1"),
        }
    }
    /// So many times, but no more than a packet can have.
    fn some(&mut self, one: &Value) -> usize {
        let (values, bytes) = weight(one);
        self.size().min(20_000 / values).min(1_000_000 / bytes).max(1)
    }
    fn value(&mut self, deep: usize) -> Value {
        match self.byte() % if deep > 3 { 6 } else { 14 } {
            0 => self.number(),
            1 => json!("x".repeat(self.size())),
            2 => json!(self.short()),
            3 => Value::Null,
            4 => json!({}),
            5 => json!(""),
            6 | 7 => {
                let one = self.value(deep + 1);
                let many = self.some(&one);
                json!(vec![one; many])
            }
            // Rows of a map, and the last one can be wrong.
            8 => {
                let (row, many, last) = (self.short(), self.size().min(4096), self.short());
                let mut rows = vec![row; many];
                rows.push(last);
                json!(rows)
            }
            9 => {
                let one = self.value(deep + 1);
                let many = self.some(&one);
                Value::Object((0..many).map(|at| (format!("{at}"), one.clone())).collect())
            }
            10 | 11 => {
                let mut sign = Map::new();
                for key in ["cells", "frames", "text", "pages", "more", "size"] {
                    if !self.byte().is_multiple_of(3) {
                        sign.insert(key.to_owned(), self.value(deep + 1));
                    }
                }
                Value::Object(sign)
            }
            12 => {
                let (side, many) = (self.pick(&["left", "right"]), self.byte() % 60);
                (0..many).fold(json!({}), |inner, _| json!({ side: inner }))
            }
            _ => json!({ "all": self.value(deep + 1), "at": self.short() }),
        }
    }
    fn path(&mut self) -> Path {
        let many = self.pick(&[1, 2, 40, 300]);
        let one = self.pick(&["hall", "gate", "big", "lamp-%", "nobody-%", "MOD:f%", "#%", "zoo0:f%"]);
        let part = self.pick(&[
            "sign",
            "sign/text",
            "sign/cells",
            "sign/cells/%,0",
            "sign/cells/%,99999",
            "sign/cells/rows/%",
            "sign/pages",
            "sign/pages/%",
            "sign/frames",
            "sign/more",
            "sign/more/%",
            "sign/more/a/%",
            "sign/size",
            "lamp",
            "lamp/power",
            "parent",
            "transform",
            "transform/at",
            "collider",
            "body",
            "body/velocity",
        ]);
        let other =
            self.pick(&["", "", "", "lists/a", "lists/%", "lists/a/%", "tree", "tree/left", "tree/all", "text"]);
        let text = if other.is_empty() { format!("world/{one}/{part}") } else { other.to_owned() };
        Path { text, many }
    }
}
struct Path {
    text: String,
    many: usize,
}
impl Path {
    fn at(&self, at: usize) -> String {
        self.text.replace('%', &(at % self.many).to_string())
    }
}

/// What each mod does, one after the other and then from the beginning again. The second begins one tick later.
#[derive(Debug)]
struct Plan {
    mods: usize,
    rights: String,
    ticks: Vec<Vec<Value>>,
    kept: Value,
    answers: Vec<Value>,
    asks: usize,
    has_bodies: bool,
}
/// How many values and bytes a value has.
fn weight(value: &Value) -> (usize, usize) {
    let add = |(a, b): (usize, usize), (c, d): (usize, usize)| (a + c, b + d);
    match value {
        Value::String(text) => (1, 3 + text.len()),
        Value::Array(all) => all.iter().map(weight).fold((1, 3), add),
        Value::Object(all) => all.iter().map(|(key, value)| add(weight(value), (1, 3 + key.len()))).fold((1, 3), add),
        _ => (1, 9),
    }
}

/// A row that begins like this is about bodies: other acts and other prefabs. So the older rows mean what they did.
const BODIES: [u8; 2] = [0xb0, 0xd1];
/// It adds nothing more when the world has so many more. How much more of them cost is known, see `bodies.rs`.
const ADDED: usize = 200;

impl Plan {
    fn new(bytes: &[u8]) -> Self {
        let rest = bytes.strip_prefix(&BODIES);
        let (has_bodies, bytes) = (rest.is_some(), rest.unwrap_or(bytes));
        let mut draw = Draw { bytes, at: 0 };
        let mods = draw.pick(&[1, 16, 4]);
        let share = Share::of(mods);
        let many = 1 + draw.byte() % 4;
        let reads: Vec<String> = (0..draw.byte() % 5)
            .flat_map(|_| {
                let one = draw.pick(&[
                    "world/*/lamp/power",
                    "world/*/*",
                    "world/**",
                    "world/*/sign/cells",
                    "world/big/**",
                    "lists/**",
                    "tree/**",
                    "physics/**",
                    "physics/bodies/lamp-%",
                    "physics/counts",
                    "grid",
                    "mesh/**",
                    "mesh/settings",
                    "**",
                    "world/lamp-%/transform",
                    "world/*%/lamp",
                    "world/big/sign/cells/rows/%",
                    "world/#%/**",
                ]);
                let count = if one.contains('%') { draw.size().min(400) } else { 1 };
                (0..count).map(move |at| format!("'{}'", one.replace('%', &at.to_string())))
            })
            .collect();
        let reads = &reads[..reads.len().min(256)];
        let long = draw.pick(&[0, 0, 0, 40, 200]);
        let long: String = (0..long).map(|at| format!(", 'write:world/nobody-{at}/lamp/power'")).collect();
        let rights = format!(
            "reads = [{}]\nsends = ['*']\nanswers = ['price', 'look', 'way']\nevery = {}\ndoes = ['write:world/*/sign/**',
                'write:world/*/lamp/**', 'write:world/*/transform/**', 'write:world/*/collider/**',
                'write:world/*/body/**', 'write:world/*/character/**', 'write:world/*/joint', 'write:world/*/parent', 'write:lists/**', 'write:tree/**', 'write:text', 'spawn:*', 'remove:*', 'play',
                'tell'{long}]",
            reads.join(", "),
            draw.pick(&[1, 1, 1, 2, 7]),
        );
        // Whatever can never be said fails each time, and that has been tried enough.
        let fits = |value: Value, most: usize| {
            let (values, bytes) = weight(&value);
            if values * 8 < share.limits.values && bytes < most { value } else { json!(2) }
        };
        let most = share.limits.answer.min(share.limits.bytes / 4) * 9 / 10;
        let answers = (0..1 + draw.byte() % 3).map(|_| fits(draw.value(0), most)).collect();
        let asks = draw.pick(&[0, 64, 1024]);
        let kept = if draw.byte().is_multiple_of(2) { Value::Null } else { fits(draw.value(0), 60_000) };
        let mut ticks = vec![Vec::new(); many];
        let mut left = vec![(share.limits.values * 9 / 10, share.limits.answer * 9 / 10, 900_000); many];
        while !draw.is_over() {
            let tick = draw.byte() % many;
            let (values, bytes, text) = &mut left[tick];
            for (at, act) in
                if has_bodies { Self::moves(&mut draw) } else { Self::acts(&mut draw) }.into_iter().enumerate()
            {
                let (count, size) = weight(&act);
                // The same text once more is short on its way.
                let sent = if at == 0 { size } else { 40 + count };
                if count > *values || sent > *bytes || size > *text || ticks[tick].len() == share.acts {
                    break;
                }
                (*values, *bytes, *text) = (*values - count, *bytes - sent, *text - size);
                ticks[tick].push(act);
            }
        }
        Self { mods, rights, ticks, kept, answers, asks, has_bodies }
    }

    /// Bodies are made, put somewhere, or changed, some at a time.
    fn moves(draw: &mut Draw) -> Vec<Value> {
        let (kind, many) = (draw.byte() % 8, (4 * draw.size()).min(256));
        let far = draw.pick(&[0., 0., 0., 0.3, 0.51, 0.9, 1.1, 4.]);
        let wide = draw.pick(&[1, 4, 8, 24]);
        let together = draw.pick(&[1, 1, 4, 8, 24]);
        let high = draw.pick(&[0.5, 5., 0.]);
        let first = draw.pick(&[0, 0, 64, 128, 256]);
        let place = move |at: usize| {
            let at = at / together;
            json!([(at % wide) as f64 * far, high + (at / wide / wide) as f64 * far, (at / wide % wide) as f64 * far])
        };
        let whose = draw.pick(&["MOD:f%", "MOD:f%", "MOD:f%", "lamp-%", "zoo0:f%"]);
        let name = move |at: usize| whose.replace('%', &(first + at).to_string());
        let one: Box<dyn Fn(usize) -> Value> = match kind {
            0 | 1 => {
                const ALL: [&str; 12] = [
                    "stone", "stone", "slow", "lump", "man", "ghost", "rock", "slab", "rod", "locked", "pebble", "pack",
                ];
                let what = [draw.pick(&ALL), draw.pick(&ALL)];
                Box::new(move |at| json!(["spawn", what[at % 2], format!("f{}", first + at), place(at)]))
            }
            2 | 3 => Box::new(move |at| json!(["write", format!("world/{}/transform/position", name(at)), place(at)])),
            4 => {
                let turn = draw.pick(&[[0., 0., 0., 1.], [0., 0.6, 0., 0.8], [0.6, 0., 0., 0.8]]);
                Box::new(move |at| json!(["write", format!("world/{}/transform/rotation", name(at)), turn]))
            }
            5 => {
                let size = draw.pick(&[1., 0.1, 3., 50.]);
                let long = draw.pick(&[1., 1., 20.]);
                Box::new(move |at| {
                    json!(["write", format!("world/{}/transform/scale", name(at)), [size * long, size, size]])
                })
            }
            6 => {
                let (key, value) = draw.pick(&[
                    ("body/velocity", "[0,30,0]"),
                    ("body/velocity", "[5,0,0]"),
                    ("body/iterations", "100"),
                    ("body/kind", "\"fixed\""),
                    ("body/kind", "\"dynamic\""),
                    ("body/kind", "\"kinematic\""),
                    ("body/continuous", "true"),
                    ("body/can_sleep", "false"),
                    ("collider/sensor", "true"),
                    ("collider/restitution", "1"),
                    ("collider/shape", "{\"ball\":{\"radius\":0.5}}"),
                    ("collider/shape", "{\"cylinder\":{\"radius\":0.5,\"height\":1}}"),
                    ("character/walk", "[-3,0,-3]"),
                    ("character/jump", "5"),
                ]);
                let value: Value = serde_json::from_str(value).unwrap();
                Box::new(move |at| json!(["write", format!("world/{}/{key}", name(at)), value]))
            }
            _ => {
                let (kind, next) = (draw.pick(&["ball", "fixed"]), draw.pick(&[1, 1, 7]));
                Box::new(move |at| {
                    let joint = json!({ "to": name(at + next), "kind": kind });
                    json!(["write", format!("world/{}/joint", name(at)), joint])
                })
            }
        };
        (0..many).map(one).collect()
    }

    /// The same thing some times.
    fn acts(draw: &mut Draw) -> Vec<Value> {
        let (kind, many) = (draw.byte() % 12, draw.size().min(256));
        let one: Box<dyn Fn(usize) -> Value> = match kind {
            0..=4 => {
                let (path, value) = (draw.path(), draw.value(0));
                Box::new(move |at| json!(["write", path.at(at), value]))
            }
            // There and back.
            5 => {
                let (path, value, other) = (draw.path(), draw.value(0), draw.value(0));
                Box::new(move |at| json!(["write", path.at(at / 2), if at % 2 == 0 { &value } else { &other }]))
            }
            6 | 7 => {
                let what = draw.pick(&["firefly", "leaf", "nest", "crowd", "poster", "row", "nothing"]);
                let name = draw.pick(&[
                    "f%",
                    "",
                    "%",
                    "a long name that is cut somewhere behind its first sixty-four letters%",
                ]);
                Box::new(move |at| json!(["spawn", what, name.replace('%', &at.to_string()), [at % 9, 1, 0]]))
            }
            8 => {
                let name = draw.pick(&["MOD:f%", "MOD:%", "lamp-%", "zoo0:f%", "#%"]);
                Box::new(move |at| json!(["remove", name.replace('%', &at.to_string())]))
            }
            9 => {
                let (what, value) = (draw.pick(&["say", "show", "mark", "grow", "clear", "ask"]), draw.value(0));
                let value = if what == "clear" { json!(what) } else { json!({ what: value }) };
                Box::new(move |_| json!(["send", value]))
            }
            10 => {
                let text = "y".repeat(draw.size());
                Box::new(move |at| json!(["tell", format!("{at}{text}")]))
            }
            _ => {
                let path = draw.path();
                let to = draw.pick(&["hall", "gate", "lamp-%", "MOD:f%"]);
                Box::new(move |at| match at % 3 {
                    2 => json!(["write", path.at(at), null]),
                    _ => json!([
                        "write",
                        format!("world/lamp-{}/parent", at % 40),
                        to.replace('%', &(at + 1).to_string())
                    ]),
                })
            }
        };
        (0..many).map(one).collect()
    }
}

/// A module that is only its replies.
struct Listed {
    ticks: Mutex<Vec<Value>>,
    /// Which of them it has said last.
    last: AtomicUsize,
    answers: Vec<Value>,
    kept: Value,
    first: usize,
}
impl Listed {
    /// From now on it adds nothing.
    fn full(&self) {
        for tick in self.ticks.lock().unwrap().iter_mut() {
            if let Some(acts) = tick[0].as_array_mut() {
                acts.retain(|act| act[0] != "spawn");
            }
        }
    }
    /// Eight mistakes in a tick would switch it off, so from now on it stops before the last of so many acts.
    fn cut(&self, count: usize) {
        let mut ticks = self.ticks.lock().unwrap();
        if let Some(acts) = ticks[self.last.load(Relaxed)][0].as_array_mut() {
            acts.truncate(count.saturating_sub(1));
        }
    }
}
struct Lister {
    all: Arc<Listed>,
    send: Encoder,
    limits: Limits,
    at: usize,
    asked: usize,
    received: usize,
}
struct Plays(Arc<Listed>);
impl Module for Plays {
    fn start(&self, limits: Limits) -> Result<Box<dyn Instance>> {
        let (all, at) = (self.0.clone(), self.0.first);
        Ok(Box::new(Lister { all, send: Encoder::default(), limits, at, asked: 0, received: 0 }))
    }
}
impl Instance for Lister {
    fn call(&mut self, what: Call, _: &[u8]) -> Result<Vec<u8>, Trap> {
        let ticks = self.all.ticks.lock().unwrap();
        let value = match what {
            Call::Begin => &Value::Null,
            Call::Tick => {
                (self.at, self.asked, self.received) = (self.at + 1, 0, 0);
                self.all.last.store(self.at % ticks.len(), Relaxed);
                &ticks[self.at % ticks.len()]
            }
            Call::Answer => {
                self.asked += 1;
                &self.all.answers[self.asked % self.all.answers.len()]
            }
            Call::Keep => &self.all.kept,
        };
        let bytes = self.send.encode(value).map_err(|error| Fault::new(error.to_string()))?;
        self.received += bytes.len();
        let most =
            if what == Call::Answer { self.limits.answer.min(self.limits.bytes / 4) } else { self.limits.answer };
        if bytes.len() > most || self.received > self.limits.bytes {
            return Err(Fault::new("too much"));
        }
        Ok(bytes)
    }
    fn spent(&self) -> Spent {
        Spent::default()
    }
    fn has_room(&self, _: usize) -> bool {
        self.asked + 3 < self.limits.calls
            && self.received + self.limits.answer.min(self.limits.bytes / 4) <= self.limits.bytes
    }
    fn restart(&mut self) -> Result<()> {
        self.send = Encoder::default();
        Ok(())
    }
}

/// What came of a trial, without what the same game costs with no mod.
#[derive(Clone, Default, Debug)]
struct Cost {
    /// In a tick, over the second half of them: time of the processor in ms, and MB that were asked for.
    time: f64,
    asked: f64,
    /// Millions of instructions, which do not depend on what else the computer does. Only a Mac counts them.
    work: f64,
    /// MB above what was there before the tick, in the worst one, and how much more there is after all.
    peak: f64,
    grown: f64,
    longest: f64,
    /// Its rights are wrong, so it did nothing.
    is_wrong: bool,
    /// What was counted in the last ticks, and what the first mod has in its store.
    counted: String,
}

fn folder_of_zoo() -> TempDir {
    let root = folder();
    let prefabs = root.path().join("assets/prefabs");
    let file = |name: &str, text: String| fs::write(prefabs.join(name), text).unwrap();
    file("leaf.toml", "spawned = true".into());
    // Nothing here has a body. What the physics does with those of a mod comes later, and nobody counts that.
    file("nest.toml", "spawned = true\nlamp.power = 2\n[parts.egg]\nlamp.power = 1".into());
    let parts: String = (0..99).map(|n| format!("[parts.p{n}]\nlamp.power = 1\n")).collect();
    file("crowd.toml", format!("spawned = true\n{parts}"));
    file("poster.toml", format!("spawned = true\nsign.text = '{}'", "x".repeat(200_000)));
    file("row.toml", "spawned = true\nsign.cells.rows = ['1000*7']".into());
    let cube = "collider.shape.box.size = [1.0, 1.0, 1.0]\n";
    let body = |more: &str| format!("spawned = true\n{cube}body.kind = 'dynamic'\n{more}");
    file("stone.toml", body(""));
    file("slow.toml", body("body.iterations = 100\nbody.can_sleep = false"));
    file("ghost.toml", body("collider.sensor = true"));
    file("locked.toml", body("body.lock = ['move_x', 'move_y', 'move_z', 'turn_x', 'turn_y', 'turn_z']"));
    file("rock.toml", format!("spawned = true\n{cube}"));
    file("man.toml", "spawned = true\ncharacter.walk = [0.1, 0.0, 0.0]".into());
    let sized = |size: &str| format!("spawned = true\ncollider.shape.box.size = {size}\nbody.kind = 'dynamic'");
    file("slab.toml", sized("[80.0, 1.0, 80.0]"));
    file("rod.toml", sized("[10.0, 0.05, 0.05]"));
    file("pebble.toml", sized("[0.2, 0.2, 0.2]"));
    let piece = |at| {
        format!("{{ shape = {{ box = {{ size = [1.0, 1.0, 1.0] }} }}, offset = [{}, 0.0, 0.0] }}", at as f32 * 0.1)
    };
    let pieces: Vec<String> = (0..16).map(piece).collect();
    file(
        "lump.toml",
        format!("spawned = true\nbody.kind = 'dynamic'\ncollider.shape.compound.parts = [{}]", pieces.join(", ")),
    );
    let parts: String = (0..15).map(|n| format!("[parts.p{n}]\n{cube}body.kind = 'dynamic'\n")).collect();
    file("pack.toml", format!("spawned = true\n{parts}"));
    root
}

/// With no mod if there is no plan.
type Started = (TempDir, Play<Zoo>, Vec<Arc<Listed>>);
fn start(plan: Option<&Plan>, is_real: bool) -> Option<Started> {
    let root = folder_of_zoo();
    let Some(plan) = plan else {
        let play = Play::<Zoo>::in_folder(root.path(), 1, None).unwrap();
        return Some((root, play, Vec::new()));
    };
    let names: Vec<String> = (0..plan.mods).map(|at| format!("zoo{at}")).collect();
    let own = |value: &Value, name: &str| -> Value {
        serde_json::from_str(&value.to_string().replace("MOD:", &format!("{name}:"))).unwrap()
    };
    let ticks =
        |name: &str| -> Vec<Value> { plan.ticks.iter().map(|acts| own(&json!([acts, plan.kept]), name)).collect() };
    for (at, name) in names.iter().enumerate() {
        let wasm = if is_real {
            let mut replies: Vec<Vec<u8>> = ticks(name).into_iter().map(packed).collect();
            let count = replies.len();
            let mut tick = "global.get $n i32.const 1 i32.add global.set $n\n".to_owned();
            for one in 0..count {
                write!(
                    tick,
                    "global.get $n i32.const {at} i32.add i32.const {count} i32.rem_u i32.const {one} i32.eq
                    if REPLY{one} return end\n"
                )
                .unwrap();
            }
            replies.push(packed(plan.answers[0].clone()));
            replies.push(packed(plan.kept.clone()));
            let ends = [format!("REPLY{count}"), format!("REPLY{}", count + 1)];
            guest_that_keeps("24)", "", &format!("{tick} unreachable"), &ends[0], &ends[1], &replies)
        } else {
            fixed(json!([]), json!(1))
        };
        install(root.path(), name, &plan.rights, &wasm);
    }
    let active = names.iter().map(Choice::with_code).collect();
    let mut play = Play::<Zoo>::with_mods(root.path(), 1, None, &Selection { active }).ok()?;
    let session = &mut play.host.session;
    let base = session.base().clone();
    let (mut runner, _) = Runner::new(base.layers.as_ref().unwrap(), false, &session.state.game, &base);
    let mut lists = Vec::new();
    for (first, one) in runner.mods.iter_mut().enumerate().filter(|_| !is_real) {
        let (answers, kept) = (plan.answers.clone(), plan.kept.clone());
        let ticks = Mutex::new(ticks(&one.name));
        let list = Arc::new(Listed { ticks, last: AtomicUsize::new(0), answers, kept, first });
        one.module = Some(Arc::new(Plays(list.clone())));
        lists.push(list);
    }
    session.run_mods(&names, Box::new(runner));
    Some((root, play.still(), lists))
}

const MB: f64 = (1 << 20) as f64;

/// Time and memory in each tick. `with_check` plays it once more from its recording too.
fn trial(plan: Option<&Plan>, count: usize, is_real: bool, with_check: bool) -> Cost {
    let Some((_root, mut play, lists)) = start(plan, is_real) else {
        return Cost { is_wrong: true, ..Cost::default() };
    };
    play.host.session.loud = false;
    let asks = plan.map_or(0, |plan| plan.asks);
    play.step(1);
    let has_bodies = plan.is_some_and(|plan| plan.has_bodies);
    let (alone, mut is_full) = (play.game().world.len(), false);
    let first = NOW.load(Relaxed);
    let (mut cost, mut counted, mut all_time) = (Cost::default(), Vec::new(), 0.);
    for at in 0..count {
        if asks > 0 {
            play.send(Order::Ask(asks as u32));
        }
        let (before, all) = (NOW.load(Relaxed), ALL.get());
        MOST.store(before, Relaxed);
        let work = instructions().unwrap_or(0);
        let began = processor_time().unwrap_or_default();
        play.step(1);
        let time = (processor_time().unwrap_or_default() - began).as_secs_f64() * 1e3;
        if at >= count / 2 {
            cost.time += time / (count - count / 2) as f64;
            cost.work += (instructions().unwrap_or(0) - work) as f64 / 1e6 / (count - count / 2) as f64;
            cost.asked += (ALL.get() - all) as f64 / MB / (count - count / 2) as f64;
        }
        cost.longest = cost.longest.max(time);
        cost.peak = cost.peak.max((MOST.load(Relaxed) - before) as f64 / MB);
        let left = play.host.session.state.mods.as_ref().map_or_else(Vec::new, |code| code.left.clone());
        for (list, [.., refused, count]) in lists.iter().zip(&left) {
            if *refused == REFUSED {
                list.cut(*count);
            }
        }
        if has_bodies && !is_full && play.game().world.len() > alone + ADDED {
            is_full = true;
            lists.iter().for_each(|list| list.full());
        }
        if at + 4 >= count {
            counted.push(left);
        }
        all_time += time;
        // One tick of this length says enough.
        if time > if has_bodies { 250. } else { 3000. } || all_time > if has_bodies { 5000. } else { 20_000. } {
            if at < count / 2 {
                (cost.time, cost.work) = (time, (instructions().unwrap_or(0) - work) as f64 / 1e6);
            }
            break;
        }
    }
    cost.grown = NOW.load(Relaxed).saturating_sub(first) as f64 / MB;
    if let Some(plan) = plan {
        let share = Share::of(plan.mods);
        let used: Vec<String> = counted
            .iter()
            .map(|left| {
                let [parts, entities, refused, _] = left.first().copied().unwrap_or_default();
                format!(
                    "{}/{}/{refused}",
                    share.changed - parts.min(share.changed),
                    share.entities.saturating_sub(entities)
                )
            })
            .collect();
        let off = play.host.session.state.mods_broken().map_or(0, BTreeMap::len);
        let store = share.store - play.host.session.state.mods_live().store(0);
        let mut log = play
            .host
            .session
            .state
            .mods_broken()
            .iter()
            .flat_map(|all| all.values())
            .map(|one| one.why.clone())
            .collect::<Vec<_>>();
        log.extend(play.log().iter().cloned());
        cost.is_wrong = log.iter().any(|line| line.contains("in its mod.toml"));
        let told: Vec<&str> = log
            .iter()
            .filter(|line| !line.contains("warn: assets") && !line.contains("info: "))
            .map(|line| &line[..line.floor_char_boundary(110)])
            .take(1)
            .collect();
        cost.counted = format!(
            "parts/entities/refused of the first {}, store {store}, {off} of {} off, {} entities, {}",
            used.join(" "),
            plan.mods,
            play.game().world.len(),
            told.join(" | ").replace('\n', " ")
        );
    }
    if with_check {
        play.check().unwrap();
    }
    cost
}
fn run(plan: Option<&Plan>, count: usize, is_real: bool) -> Cost {
    trial(plan, count, is_real, false)
}
fn without(mut cost: Cost, none: &Cost) -> Cost {
    cost.time -= none.time;
    cost.asked -= none.asked;
    cost.work -= none.work;
    cost.grown -= none.grown;
    cost
}

struct Dice(u64);
impl Dice {
    fn of(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % count
    }
    fn fresh(&mut self, start: &[u8]) -> Vec<u8> {
        let rest: Vec<u8> = (0..12 + self.of(90)).map(|_| self.of(256) as u8).collect();
        [start, &rest].concat()
    }
    /// Nearly the same, or its beginning with the end of another.
    fn change(&mut self, bytes: &[u8], other: &[u8]) -> Vec<u8> {
        let start = if bytes.starts_with(&BODIES) { &BODIES[..] } else { &[] };
        let mut bytes = bytes[start.len()..].to_vec();
        let other = other.strip_prefix(&BODIES).unwrap_or(other);
        for _ in 0..1 + self.of(4) {
            let at = self.of(bytes.len());
            match self.of(8) {
                0..=2 => bytes[at] = self.of(256) as u8,
                3 | 4 => bytes[at] = bytes[at].wrapping_add([1, 16, 240, 255][self.of(4)]),
                5 => bytes.insert(at, self.of(256) as u8),
                6 => {
                    let end = (at + 1 + self.of(16)).min(bytes.len());
                    let some = bytes[at..end].to_vec();
                    bytes.splice(end..end, some);
                }
                _ => {
                    bytes.truncate(at + 1);
                    bytes.extend(&other[self.of(other.len())..]);
                }
            }
        }
        bytes.truncate(400);
        [start, &bytes].concat()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|at| u8::from_str_radix(&text[2 * at..][..2], 16).unwrap()).collect()
}

/// Those that take most of something, but never two of the same kind.
#[derive(Default)]
struct Worst(Vec<(f64, String, Vec<u8>, Cost)>);
impl Worst {
    const COUNT: usize = 10;
    fn least(&self) -> f64 {
        if self.0.len() < Self::COUNT { 0. } else { self.0[Self::COUNT - 1].0 }
    }
    fn add(&mut self, much: f64, bytes: &[u8], cost: &Cost) -> bool {
        let plan = Plan::new(bytes);
        let mut kinds: Vec<String> = plan.ticks.iter().flatten().map(|act| format!("{} {}", act[0], act[1])).collect();
        kinds.iter_mut().for_each(|kind| kind.retain(|c| !c.is_ascii_digit()));
        kinds.iter_mut().for_each(|kind| kind.truncate(kind.floor_char_boundary(40)));
        kinds.sort();
        kinds.dedup();
        kinds.truncate(2);
        let kind = format!("{} {}", plan.mods, kinds.join(", "));
        if self.0.iter().any(|(more, other, ..)| *other == kind && *more >= much) {
            return false;
        }
        self.0.retain(|(_, other, ..)| *other != kind);
        self.0.push((much, kind, bytes.to_vec(), cost.clone()));
        self.0.sort_by(|a, b| b.0.total_cmp(&a.0));
        self.0.truncate(Self::COUNT);
        self.0.iter().any(|(_, _, own, _)| own == bytes)
    }
}

/// The dearest that a long search has found, and some of those that were too dear once. Nothing here is timed.
#[test]
fn the_dearest_mods_stay_within_bounds() {
    const FOUND: [(&str, &str); 9] = [
        ("names of fields that belong to other components", "0100030506070000000001000000007f0303110006000118"),
        (
            "commands deep in each other",
            "020000100000ff010100890009e1030cf03700097869ff010100890009d1030cf0370009786901020501",
        ),
        (
            "the same from many mods",
            "01000000000000010000000979030c0027000969096901010000000979030c00270009690969018905019fd6d20009690102cd01",
        ),
        (
            "spawned and taken away",
            "114c3af62a65f1988ac732d906764318c7354fa83735e368e468f8380611a4380611a4bcd6458177988995d62dc60300b6730000099e8d4adc32012dc60300b6730000099e8d72dc32010003",
        ),
        (
            "prefabs that do not exist",
            "014c3af62a65f1988ac732d90677a94318c7334fa83735f3683579f368e468f8f70611a4bcd6458177988995d62dc60300b673000009352668e468f8380611a4380611a4bcd6448177980995d62dc60300b6740000099e8d72dc32112dc60300b6730000099e8d72dc32010003",
        ),
        ("long texts", "f5ee4d88c690ce37ef29733b8e280251d9d200096901028c01"),
        ("the same large prefab", "00000000000000010000000630040000083000"),
        (
            "many small entities",
            "02007d0000000001c5e68d72dc324735f36835f368e468f8f70611a4bcd6458177988995d62dc66d4ade7300d62dc66d00a673ff00099e8d72dc32010003",
        ),
        (
            "large and small writes in turn",
            "f5ed4d88c690ce37ef29733b8e280251028965e89c0b0cbec450ce2d4100090102370009690102050901023700096902020501",
        ),
    ];
    let none = run(None, 48, false);
    for (what, bytes) in FOUND {
        let cost = trial(Some(&Plan::new(&from_hex(bytes))), 48, false, true);
        assert!(!cost.is_wrong, "{what}: {}", cost.counted);
        let cost = without(cost, &none);
        println!("{what}: {:.1} MB, {:.0} million instructions, {}", cost.asked, cost.work, cost.counted);
        // Megabytes that are asked for in a tick, and millions of instructions where somebody counts them.
        assert!(cost.asked < 10. && cost.work < 200., "{what}: {cost:?}");
    }
}

/// `TRIAL` runs one alone and `REAL` with code. In release, as other builds look longer for
/// a name that is not there. Else it goes on from the file `OUT` for `MINUTES`, with `SEED`,
/// and with `BODIES` it begins with mods that make and move bodies.
#[test]
#[ignore = "a search for hours"]
fn mods_that_cost_much() {
    CEILING.store(2 << 30, Relaxed);
    let var = |name: &str| std::env::var(name).ok();
    const LONG: usize = 256;
    if let Some(trial) = var("TRIAL") {
        for trial in trial.split(',') {
            let plan = Plan::new(&from_hex(trial));
            let none = run(None, LONG, false);
            println!("{}", &format!("{plan:?}")[..3000.min(format!("{plan:?}").floor_char_boundary(3000))]);
            for is_real in [false].into_iter().chain(var("REAL").map(|_| true)) {
                let cost = run(Some(&plan), LONG, is_real);
                println!("real {is_real}, no mod {:.2} ms, with {:.2?}", none.time, without(cost, &none));
            }
        }
        return;
    }
    let out = var("OUT").unwrap();
    let until = Instant::now() + Duration::from_secs(60 * var("MINUTES").unwrap().parse::<u64>().unwrap());
    let mut dice = Dice(var("SEED").unwrap().parse().unwrap());
    let quick = 24;
    let none = (run(None, quick, false), run(None, LONG, false));
    let (mut slow, mut large, mut busy) = (Worst::default(), Worst::default(), Worst::default());
    let mut long = Worst::default();
    let old = fs::read_to_string(&out).unwrap_or_default();
    let mut waiting: Vec<Vec<u8>> = old.lines().filter_map(|line| line.strip_prefix("    ")).map(from_hex).collect();
    let much = |cost: &Cost| cost.peak.max(cost.grown);
    let (mut count, mut wrong) = (0, 0);
    while Instant::now() < until {
        let known = [&slow.0, &large.0, &busy.0, &long.0][dice.of(4)];
        let bytes = waiting.pop().unwrap_or_else(|| {
            if known.is_empty() || dice.of(5) < 2 {
                return dice.fresh(if var("BODIES").is_some() { &BODIES } else { &[] });
            }
            let (one, other) = (dice.of(known.len()), dice.of(known.len()));
            dice.change(&known[one].2, &known[other].2)
        });
        fs::write(format!("{out}.now"), hex(&bytes)).unwrap();
        let plan = Plan::new(&bytes);
        let cost = without(run(Some(&plan), quick, false), &none.0);
        count += 1;
        wrong += usize::from(cost.is_wrong);
        if cost.time < 0.2 && much(&cost) < 0.5 {
            continue;
        }
        // The memory of a long run is more, so half of it is enough to look at it.
        if cost.time < slow.least() * 0.8
            && cost.longest < long.least() * 0.6
            && cost.work < busy.least() * 0.8
            && much(&cost) < large.least() / 2.
        {
            continue;
        }
        // One with bodies says more than one thing, and its code would have to say it shorter the second time.
        let cost = without(run(Some(&plan), LONG, count % 10 == 0 && !plan.has_bodies), &none.1);
        let is_new = slow.add(cost.time, &bytes, &cost)
            | long.add(cost.longest, &bytes, &cost)
            | busy.add(cost.work, &bytes, &cost)
            | large.add(much(&cost), &bytes, &cost);
        if is_new {
            let mut text = format!(
                "{count} trials, {wrong} with wrong rights, seed {}, no mod {:.2} ms\n",
                var("SEED").unwrap(),
                none.1.time
            );
            for (what, all) in [("time", &slow), ("longest", &long), ("instructions", &busy), ("memory", &large)] {
                writeln!(text, "\n## By {what}\n").unwrap();
                for (_, kind, bytes, cost) in &all.0 {
                    writeln!(
                        text,
                        "- {:.2} ms (longest {:.1}), {:.1} million instructions, {:.1} MB asked for in a tick, {:.1} MB at once, {:.1} MB more after \
                            {LONG} ticks. Mods: {kind}. {}\n    {}",
                        cost.time, cost.longest, cost.work, cost.asked, cost.peak, cost.grown, cost.counted, hex(bytes)
                    )
                    .unwrap();
                }
            }
            fs::write(&out, text).unwrap();
        }
    }
    println!("{count} trials, {wrong} with wrong rights");
}
