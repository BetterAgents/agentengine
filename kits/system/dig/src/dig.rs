//! Digging and building in ground of blocks: kinds that take their time or a tool, a bag, charges that blow a hole, and
//! what shows all of it.
use super::moves;
use agentengine_game::canvas::{Canvas, Image};
use agentengine_game::physics::{Body, BodyKind, Character, Filter, Physics, Shape};
use agentengine_game::prelude::*;
use agentengine_game::reflect::closest;
use agentengine_game::{Block, Blocks, Eye, Material, Toward};
use std::collections::{BTreeMap, BTreeSet};

/// What the player wants in this tick, as a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
#[reflect(default)]
pub struct Wish {
    /// The button is held.
    pub dig: bool,
    pub build: bool,
    /// So many kinds further in the bag, or back.
    pub next: i32,
    /// The kind at this place of the bar as it is shown, from 1. 0 changes nothing.
    pub take: u32,
}

impl Wish {
    /// Adds the keys, beside the wheel of the mouse that always chooses, except for those that the game has already.
    pub fn keys(bindings: &mut Bindings) {
        let all = [
            ("dig", "Dig", ["mouse left", "pad right trigger"]),
            ("build", "Build", ["mouse right", "pad left trigger"]),
            ("block_next", "Next block", ["bracketright", "pad right shoulder"]),
            ("block_back", "Block before", ["bracketleft", "pad left shoulder"]),
        ];
        for (name, label, keys) in all {
            if !bindings.actions().contains_key(name) {
                bindings.action(name, keys).label(name, label);
            }
        }
        for at in 1..=BAR {
            let name = format!("block_{at}");
            if !bindings.actions().contains_key(&name) {
                bindings.action(&name, [&at.to_string()]).label(&name, &format!("Block {at}"));
            }
        }
    }
    /// What the keys say, or `None` if they say nothing or nobody digs for the player.
    pub fn read(world: &World, input: &Controls) -> Option<Self> {
        player(world)?;
        let wish = Self {
            dig: input.held("dig"),
            build: input.held("build"),
            next: i32::from(input.pressed("block_next"))
                - i32::from(input.pressed("block_back"))
                - input.wheel().y().round() as i32,
            take: (1..=BAR).find(|at| input.pressed(&format!("block_{at}"))).unwrap_or(0),
        };
        (wish != Self::default()).then_some(wish)
    }
    /// To whoever digs for the player. Several in one tick add up, as keys and a click on the bar.
    pub fn give(self, world: &mut World) {
        world.each::<&mut Digger>(|_, own| {
            if own.player {
                let Self { dig, build, next, take } = own.wish;
                own.wish = Self {
                    dig: dig || self.dig,
                    build: build || self.build,
                    next: next.saturating_add(self.next),
                    take: if self.take > 0 { self.take } else { take },
                };
            }
        });
    }
}

/// Places in the bar. Whoever has more kinds sees the part with the one that is chosen.
const BAR: u32 = 9;

/// Somebody who digs in ground with `blocks` and builds with what is in the bag: `digger = { player = true }`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Digger {
    /// What it wants in this tick. It is empty again afterwards.
    #[reflect(wish)]
    pub wish: Wish,
    /// The keys move this one, and `draw` and `bar` show it.
    pub player: bool,
    /// Where it digs: `Camera` is the middle of the picture, and `{ Point = [..] }` and `{ Entity = ".." }` say it exactly.
    pub at: Toward,
    /// Metres from its eyes.
    #[reflect(min = 0.)]
    pub reach: f32,
    /// How high its eyes are. Only needed without the camera.
    pub eyes: f32,
    /// How many times as fast as others.
    #[reflect(min = 0.)]
    pub speed: f32,
    /// What it has to dig with, and how many times as fast each is: `tools = { pick = 1, shovel = 3 }`.
    pub tools: BTreeMap<String, f32>,
    /// How many it has of each kind.
    pub bag: BTreeMap<String, u32>,
    /// The most of one kind that the bag takes. What is more is lost, so nobody is stuck.
    pub most: u32,
    /// Builds without an end, and the bag never gets less.
    pub free: bool,
    /// The movement of its figure while it digs: `mine`, `dig` or `chop` of `animation/person`. Empty for none.
    pub shows: String,
    /// The kind that it builds with. If it is not in the bag, the first one there takes its place.
    pub chosen: String,
    #[reflect(live)]
    pub now: Now,
}
impl Default for Digger {
    fn default() -> Self {
        Self {
            wish: Wish::default(),
            player: false,
            at: Toward::Camera,
            reach: 5.,
            eyes: 1.6,
            speed: 1.,
            tools: BTreeMap::new(),
            bag: BTreeMap::new(),
            most: 999,
            free: false,
            shows: "mine".into(),
            chosen: String::new(),
            now: Now::default(),
        }
    }
}

/// What a [`Digger`] is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Now {
    /// What it looks at, as far as it reaches.
    pub block: Option<Block>,
    /// How much of it is dug, from 0 to 1.
    pub done: f32,
    /// Ticks to the next blow, and to the next block that is laid while the button is held.
    pub waits: u32,
    pub lays: u32,
    /// It was told already that this block cannot be dug.
    pub refused: bool,
    /// Its figure shows it.
    pub digs: bool,
}

/// How hard the kinds of a ground are, beside its `blocks`: `hardness.kinds.stone = { seconds = 1.2, tool = "pick" }`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Hardness {
    /// For all kinds that are not below. 0 digs at once.
    #[reflect(min = 0.)]
    pub seconds: f32,
    pub kinds: BTreeMap<String, Hard>,
    /// Its names were compared with those of the ground.
    #[reflect(live)]
    pub checked: bool,
}
impl Default for Hardness {
    fn default() -> Self {
        Self { seconds: 0.4, kinds: BTreeMap::new(), checked: false }
    }
}

/// One kind of a [`Hardness`].
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Hard {
    #[reflect(min = 0.)]
    pub seconds: f32,
    /// The tool of a [`Digger`] that it takes. Empty for bare hands.
    pub tool: String,
    /// How fast it goes without the tool: 0 is not at all, 0.2 five times as long.
    #[reflect(min = 0.)]
    pub bare: f32,
    /// Nothing digs it, and no charge blows it away: the floor of the world.
    pub never: bool,
    /// What comes into the bag, if it is not the kind itself, and how many. It can be something that nobody builds with,
    /// such as `coin`.
    pub gives: String,
    pub count: u32,
    /// For each blow.
    pub sound: String,
    /// The color of its crumbs. Without it that of its look, which a look with `like` or a picture does not know.
    pub crumbs: Option<Color>,
    /// What the bar shows on its sides: a picture such as `textures/rock/color.webp`. Without it that of its look.
    pub picture: String,
}
impl Default for Hard {
    fn default() -> Self {
        Self {
            seconds: 0.4,
            tool: String::new(),
            bare: 0.,
            never: false,
            gives: String::new(),
            count: 1,
            sound: "dig".into(),
            crumbs: None,
            picture: String::new(),
        }
    }
}

/// It blows a hole into the ground when its time is over: `charge = { seconds = 2, radius = 3 }`. The prefab `charge` is a
/// stick of dynamite, and [`throw`] throws one.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Charge {
    /// How long it still burns.
    #[reflect(min = 0.)]
    pub seconds: f32,
    #[reflect(min = 0.)]
    pub radius: f32,
    /// How fast bodies near it fly away, in metres per second.
    pub push: f32,
    /// Who threw it, and gets the blocks.
    pub by: Option<Entity>,
    pub effect: String,
    pub sound: String,
    pub shake: f32,
}
impl Default for Charge {
    fn default() -> Self {
        Self {
            seconds: 2.,
            radius: 3.,
            push: 8.,
            by: None,
            effect: "explosion".into(),
            sound: "explosion".into(),
            shake: 0.6,
        }
    }
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Told {
    pub who: Option<Entity>,
    pub what: Deed,
    /// The block that was dug or laid, or the kind that did not work. Empty for [`Deed::Burst`].
    pub kind: String,
    /// In the world.
    pub at: Vec3,
}
#[derive(Clone, Debug, PartialEq, Reflect)]
pub enum Deed {
    /// So many of this kind came into the bag.
    Dug {
        gives: String,
        count: u32,
    },
    Built,
    Refused(No),
    /// A charge has gone off. Whom it hurts is for the game.
    Burst {
        radius: f32,
        blocks: BTreeMap<String, u32>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Reflect)]
pub enum No {
    /// It takes this tool.
    Tool(String),
    /// Nothing digs that.
    Never,
    /// Nothing is in the bag.
    Empty,
    /// Somebody or something stands there.
    Taken,
    /// This is in the bag, but it is no block: the ground has no look for it in `blocks.kinds`.
    NoBlock(String),
}
impl No {
    /// For the player.
    pub fn text(&self) -> String {
        match self {
            Self::Tool(tool) => format!("This takes a {tool}"),
            Self::Never => "Too hard".into(),
            Self::Empty => "Nothing to build with".into(),
            Self::Taken => "Something is in the way".into(),
            Self::NoBlock(what) => format!("Nobody can build with {what}"),
        }
    }
}

/// Ticks between two blows, and between two blocks that are laid while the button is held.
const BLOW: u32 = 14;
const LAY: u32 = 12;

impl Digger {
    /// Put blocks into the bag. Answers with how many it took.
    pub fn put(&mut self, kind: &str, count: u32) -> u32 {
        let own = self.bag.get(kind).copied().unwrap_or(0);
        let count = count.min(self.most.saturating_sub(own));
        if count > 0 {
            self.bag.insert(kind.into(), own + count);
        }
        self.choose_what_is_there();
        count
    }
    /// The kinds that it can build with. A game can leave one in the bag of which there is none.
    fn there(&self) -> impl Iterator<Item = &String> {
        self.bag.iter().filter(|(_, count)| self.free || **count > 0).map(|(name, _)| name)
    }
    /// The game can have changed the bag, or a scene says no kind.
    fn choose_what_is_there(&mut self) {
        let is_there = self.bag.get(&self.chosen).is_some_and(|count| *count > 0);
        if !is_there && !(self.free && !self.chosen.is_empty()) {
            let first = self.there().next().cloned();
            self.chosen = first.unwrap_or_default();
        }
    }
    /// The first place of the bag that the bar shows now.
    fn page(&self) -> usize {
        let at = self.bag.keys().position(|name| *name == self.chosen).unwrap_or(0);
        at - at % BAR as usize
    }
    /// Take so many out of it, or nothing if there are fewer.
    pub fn take(&mut self, kind: &str, count: u32) -> bool {
        let Some(own) = self.bag.get_mut(kind).filter(|own| **own >= count) else { return false };
        *own -= count;
        if *own == 0 {
            let others = || self.there().filter(|name| *name != kind);
            let after = others().find(|name| name.as_str() > kind).or_else(|| others().next()).cloned();
            self.bag.remove(kind);
            if self.chosen == kind {
                self.chosen = after.unwrap_or_default();
            }
        }
        true
    }
    fn choose(&mut self) {
        let there: Vec<&String> = self.there().collect();
        let wanted = match self.wish {
            // The bar shows every kind of the bag, so a number can be that of an empty place.
            Wish { take: take @ 1..=BAR, .. } => {
                self.bag.keys().nth(self.page() + take as usize - 1).filter(|name| there.contains(name))
            }
            Wish { next, .. } if next != 0 && !there.is_empty() => {
                let at = there.iter().position(|name| **name == self.chosen).unwrap_or(0);
                Some(there[(at as i64 + i64::from(next)).rem_euclid(there.len() as i64) as usize])
            }
            _ => None,
        };
        if let Some(name) = wanted.cloned() {
            self.chosen = name;
        }
    }
}

fn player(world: &World) -> Option<(Entity, &Digger)> {
    world.all::<Digger>().find(|(_, own)| own.player)
}

/// How hard a kind of this ground is.
fn hard(world: &World, ground: Entity, kind: &str) -> Hard {
    let own = world.get::<Hardness>(ground);
    own.and_then(|own| own.kinds.get(kind).cloned())
        .unwrap_or_else(|| Hard { seconds: own.map_or(0.4, |own| own.seconds), ..Hard::default() })
}

/// How the top and the sides of a kind look, in this ground or else in whichever has it.
fn looks<'a>(world: &'a World, ground: Option<Entity>, kind: &str) -> Option<(&'a Material, &'a Material)> {
    let own = ground.and_then(|ground| world.get::<Blocks>(ground));
    own.into_iter().chain(world.all::<Blocks>().map(|(_, blocks)| blocks)).find_map(|blocks| {
        let top = blocks.kinds.get(kind)?;
        Some((top, blocks.sides.get(kind).unwrap_or(top)))
    })
}

/// A kind in `hardness` that the ground does not have is a slip, and its rule would belong to nothing.
fn check<C>(world: &mut World, step: &mut Step<C>) {
    for ground in world.having::<&Hardness>() {
        let Some(own) = world.get::<Hardness>(ground).filter(|own| !own.checked) else { continue };
        if let Some(blocks) = world.get::<Blocks>(ground) {
            let mut known = blocks.cells.names();
            known.extend(blocks.kinds.keys().map(String::as_str));
            for name in own.kinds.keys().filter(|name| !known.contains(name.as_str())) {
                let label = world.label(ground);
                let fix = closest(name, known.iter().copied());
                step.fault(
                    Fault::new(format!("`hardness.kinds.{name}` of `{label}`: its `blocks` have no such kind"))
                        .fix(fix),
                );
            }
        }
        world.get_mut::<Hardness>(ground).into_iter().for_each(|own| own.checked = true);
    }
}

/// Once in each `step`, before `step.navigate` and `step.physics`, so that the hole is there for both in this tick. It
/// returns what was dug, laid and blown away.
#[track_caller]
pub fn step<C>(world: &mut World, step: &mut Step<C>, physics: &Physics) -> Vec<Told> {
    step.system(world, "dig").before(&["navigate", "physics"]);
    let mut told = Vec::new();
    if step.is_frozen(world) {
        // What is pressed meanwhile is not done later.
        world.each::<&mut Digger>(|_, own| own.wish = Wish::default());
        return told;
    }
    check(world, step);
    for who in world.having::<&Digger>() {
        let Some(mut own) = world.remove::<Digger>(who) else { continue };
        one(world, Some(step), physics, who, &mut own, &mut told);
        own.wish = Wish::default();
        world.insert(who, own);
    }
    for entity in world.having::<&Charge>() {
        let Some(own) = world.get_mut::<Charge>(entity) else { continue };
        own.seconds -= Tick::DT as f32;
        if own.seconds > 0. {
            continue;
        }
        let (own, at) = (own.clone(), world.global(entity).origin);
        world.despawn(entity);
        told.push(burst(world, step, physics, at, &own));
    }
    told
}

/// Where somebody looks from: lower than usual below a ceiling under which it crouches.
fn eyes(world: &World, physics: &Physics, who: Entity, own: &Digger) -> Vec3 {
    const FEET: f32 = 0.1;
    let feet = world.global(who).origin;
    let rock = Filter { still: true, ..Filter::all().without(who) };
    let above = physics.ray(feet + Vec3::UP * f64::from(FEET), Vec3::UP, own.eyes, &rock);
    // No ceiling: what it wears on its head, and a lift that is already above its feet.
    let is_own = |it| std::iter::successors(Some(it), |one| world.parent(*one)).any(|one| one == who);
    let above = above.filter(|hit| hit.distance > 0. && !is_own(hit.entity));
    let free = above.map_or(own.eyes, |hit| (FEET + hit.distance - 0.2).clamp(FEET, own.eyes.max(FEET)));
    feet + Vec3::UP * f64::from(free)
}

/// The block that somebody looks at, where it is hit, and the way out of that side.
fn aim(world: &World, physics: &Physics, who: Entity, own: &Digger) -> Option<(Block, Vec3, Vec3)> {
    let eyes = eyes(world, physics, who, own);
    let to = |at: Vec3| (eyes, at - eyes);
    let (from, way) = match own.at {
        Toward::Camera => Eye::of(world).map(|eye| (eye.place.origin, eye.ahead()))?,
        Toward::Walk => (eyes, world.global(who).basis * Vec3::FORWARD),
        Toward::Entity(it) => to(world.contains(it).then(|| world.global(it).origin)?),
        Toward::Point(at) => to(at),
    };
    // A camera behind the figure is farther away than the figure reaches.
    let far = (from - eyes).length() as f32;
    let hit = physics.ray(from, way, far + own.reach, &Filter::all().without(who))?;
    let near = own.at != Toward::Camera || (hit.point - eyes).length() as f32 <= own.reach + far.min(1.);
    Some((Block::hit(world, &hit).filter(|_| near)?, hit.point, hit.normal))
}

/// Without a step nobody hears or sees anything of it but the blocks.
fn one<C>(
    world: &mut World,
    mut step: Option<&mut Step<C>>,
    physics: &Physics,
    who: Entity,
    own: &mut Digger,
    told: &mut Vec<Told>,
) {
    own.choose_what_is_there();
    own.choose();
    let aimed = aim(world, physics, who, own);
    let block = aimed.map(|(block, ..)| block);
    let is_same = own.now.block.zip(block).is_some_and(|(old, new)| (old.entity, old.cell) == (new.entity, new.cell));
    own.now.block = block;
    (own.now.waits, own.now.lays) = (own.now.waits.saturating_sub(1), own.now.lays.saturating_sub(1));
    if !own.wish.dig || !is_same {
        (own.now.done, own.now.refused) = (0., own.now.refused && own.wish.dig && is_same);
    }
    if !own.wish.build {
        own.now.lays = 0;
    }
    if !own.shows.is_empty() {
        let digs = own.wish.dig && aimed.is_some() && !own.now.refused;
        match &mut step {
            Some(step) if digs && !moves::shows(world, who, &own.shows) => {
                moves::play_over(world, step, who, &[&own.shows], 0.08);
            }
            Some(_) if !digs && own.now.digs => moves::stop(world, who, &own.shows, 0.15),
            _ => {}
        }
        own.now.digs = digs;
    }
    let Some((block, at, normal)) = aimed else { return };
    let mut tell = |what: Deed, kind: &str, at: Vec3| told.push(Told { who: Some(who), what, kind: kind.into(), at });

    if own.wish.dig
        && let Some(kind) = block.kind(world).map(str::to_owned)
    {
        let hard = hard(world, block.entity, &kind);
        let tool = if hard.tool.is_empty() { Some(1.) } else { own.tools.get(&hard.tool).copied() };
        let part = tool.unwrap_or(hard.bare);
        let speed = own.speed * part;
        if hard.never || part <= 0. && tool.is_none() {
            if !std::mem::replace(&mut own.now.refused, true) {
                tell(Deed::Refused(if hard.never { No::Never } else { No::Tool(hard.tool) }), &kind, at);
            }
        } else if speed > 0. {
            own.now.refused = false;
            own.now.done += if hard.seconds > 0. { Tick::DT as f32 * speed / hard.seconds } else { 1. };
            let is_dug = own.now.done >= 1.;
            let is_blow = own.now.waits == 0 || is_dug;
            if is_blow {
                own.now.waits = BLOW;
            }
            if let Some(step) = step.as_mut().filter(|_| is_blow) {
                step.sound(&hard.sound, at);
                let chips = step.effect(world, if is_dug { "dig-crumbs" } else { "dig-chips" }, at);
                let color = hard.crumbs.or_else(|| looks(world, Some(block.entity), &kind).map(|(top, _)| top.color));
                world.get_mut::<Emitter>(chips).into_iter().for_each(|emitter| {
                    emitter.tint = color.unwrap_or(Color::WHITE);
                });
                if let Some(place) = world.get_mut::<Transform>(chips) {
                    *place = place.look_at(at + normal);
                }
            }
            if is_dug {
                let middle = block.place(world, block.cell).map_or(at, |(middle, _)| middle);
                block.dig(world);
                own.now = Now { lays: own.now.lays, waits: own.now.waits, digs: own.now.digs, ..Now::default() };
                let gives = if hard.gives.is_empty() { kind.clone() } else { hard.gives };
                let count = if own.free { 0 } else { own.put(&gives, hard.count) };
                tell(Deed::Dug { gives, count }, &kind, middle);
                return;
            }
        }
    }

    if own.wish.build && own.now.lays == 0 {
        own.now.lays = LAY;
        let kind = own.chosen.clone();
        let Some((middle, size)) = block.place(world, block.beside()) else { return };
        let turned =
            Transform { rotation: world.global(block.entity).basis.get_rotation_quaternion(), ..Transform::at(middle) };
        let is_block =
            |blocks: &Blocks| blocks.kinds.contains_key(&kind) || blocks.cells.names().contains(kind.as_str());
        if kind.is_empty() {
            tell(Deed::Refused(No::Empty), "", middle);
        } else if !world.get::<Blocks>(block.entity).is_some_and(is_block) {
            tell(Deed::Refused(No::NoBlock(kind.clone())), &kind, middle);
        } else if !physics.overlap(&Shape::Box { size: Vec3::splat(size * 0.9) }, &turned, &Filter::all()).is_empty() {
            tell(Deed::Refused(No::Taken), &kind, middle);
        } else if block.build(world, &kind) {
            if !own.free {
                own.take(&kind, 1);
            }
            if let Some(step) = step {
                step.sound("put-down", middle);
            }
            tell(Deed::Built, &kind, middle);
        }
    }
}

/// An explosion at any place, as of a [`Charge`]. Bodies fly away, other charges near it go off too, and the blocks come
/// into the bag of `own.by`. What `hardness` calls `never` stays.
pub fn burst<C>(world: &mut World, step: &mut Step<C>, physics: &Physics, at: Vec3, own: &Charge) -> Told {
    let mut blocks = BTreeMap::new();
    let mut gives = BTreeMap::new();
    let mut known = BTreeMap::new();
    for (ground, cell) in Blocks::around(world, at, own.radius) {
        let Some(kind) = world.get::<Blocks>(ground).and_then(|all| all.get(cell)).map(str::to_owned) else { continue };
        let hard = known.entry((ground, kind.clone())).or_insert_with(|| hard(world, ground, &kind));
        if hard.never {
            continue;
        }
        world.get_mut::<Blocks>(ground).and_then(|all| all.clear(cell));
        let gift = if hard.gives.is_empty() { kind.clone() } else { hard.gives.clone() };
        *gives.entry(gift).or_insert(0) += hard.count;
        *blocks.entry(kind).or_insert(0) += 1;
    }
    if let Some(by) = own.by.and_then(|by| world.get_mut::<Digger>(by)).filter(|by| !by.free) {
        for (kind, count) in gives {
            by.put(&kind, count);
        }
    }
    let near = physics.overlap(&Shape::Ball { radius: own.radius * 1.5 }, &Transform::at(at), &Filter::all());
    for other in &near {
        if let Some(other) = world.get_mut::<Charge>(*other) {
            other.seconds = other.seconds.min(0.12);
        }
    }
    // A body can have its colliders on its parts. It is pushed once all the same. Who sits on it is no part.
    let moves = |one: &Entity| world.has::<Body>(*one) || world.has::<Character>(*one);
    let body_of = |part| std::iter::successors(Some(part), |one| world.parent(*one)).find(moves);
    let bodies: BTreeSet<Entity> = near.into_iter().filter_map(body_of).collect();
    for thing in bodies {
        let way = world.global(thing).origin - at;
        if let Some(body) = world.get_mut::<Body>(thing).filter(|body| body.kind == BodyKind::Dynamic) {
            let part = 1. - (way.length() / f64::from(own.radius * 1.5)).clamp(0., 1.) * 0.7;
            body.velocity += (way.normalized() + Vec3::UP * 0.5) * (f64::from(own.push) * part);
        }
    }
    step.effect(world, &own.effect, at);
    step.sound(&own.sound, at);
    step.shake(world, own.shake, at);
    Told { who: own.by, what: Deed::Burst { radius: own.radius, blocks }, kind: String::new(), at }
}

/// Throws a prefab with a `charge`, such as `charge` of this piece, where `who` looks. Answers with what flies.
pub fn throw<C>(world: &mut World, step: &mut Step<C>, physics: &Physics, who: Entity, prefab: &str) -> Option<Entity> {
    let own = world.get::<Digger>(who)?;
    let eyes = eyes(world, physics, who, own);
    let way = match own.at {
        Toward::Camera => Eye::of(world)?.ahead(),
        Toward::Walk => (world.global(who).basis * Vec3::FORWARD).normalized(),
        Toward::Entity(it) => (world.contains(it).then(|| world.global(it).origin)? - eyes).normalized(),
        Toward::Point(at) => (at - eyes).normalized(),
    };
    // Blocks are hollow: what begins behind the face of a near wall falls out of the world.
    let free =
        physics.ray(eyes, way, 0.75, &Filter::all().without(who)).map_or(0.5, |hit| (hit.distance - 0.25).max(0.));
    let thing = step.spawn(world, prefab, "", Transform::at(eyes + way * f64::from(free)))?;
    if let Some(body) = world.get_mut::<Body>(thing) {
        body.velocity = way * 9. + Vec3::UP * 2.5;
        body.spin = Vec3::new(way.z, 0., -way.x) * 7.;
    }
    world.get_mut::<Charge>(thing).into_iter().for_each(|charge| charge.by = Some(who));
    step.sound("whoosh", eyes);
    Some(thing)
}

/// How the cracks run over a side: from the middle to the edges, each from a part of the work on.
const CRACKS: [(f32, &[[f32; 2]]); 7] = [
    (0.02, &[[0.5, 0.5], [0.58, 0.63], [0.55, 0.78], [0.66, 0.9]]),
    (0.14, &[[0.5, 0.5], [0.37, 0.46], [0.27, 0.55], [0.12, 0.5]]),
    (0.28, &[[0.5, 0.5], [0.57, 0.36], [0.5, 0.24], [0.6, 0.08]]),
    (0.42, &[[0.58, 0.63], [0.74, 0.6], [0.84, 0.7], [0.97, 0.66]]),
    (0.56, &[[0.37, 0.46], [0.3, 0.3], [0.16, 0.24], [0.1, 0.06]]),
    (0.7, &[[0.55, 0.78], [0.4, 0.82], [0.3, 0.95]]),
    (0.82, &[[0.57, 0.36], [0.75, 0.33], [0.88, 0.2]]),
];

/// The edges of the block that the player looks at, the cracks in it, and a point in the middle of the picture. In `draw`,
/// while no menu is open: `dig::draw(&self.world, frame)`.
pub fn draw(world: &World, frame: &mut Frame) {
    let Some((_, own)) = player(world) else { return };
    let Some(eye) = frame.eye.map(|eye| eye.place.origin) else { return };
    if let Some((block, blocks)) = own.now.block.and_then(|block| Some((block, world.get::<Blocks>(block.entity)?)))
        && blocks.get(block.cell).is_some()
    {
        // A hair in front, or the picture of the block hides half of each line.
        let (place, size) = (frame.place(block.entity), f64::from(blocks.size));
        let middle = blocks.middle(block.cell);
        let point = |way: Vec3| place * (middle + way * (size * 0.502));
        let inside = place.affine_inverse() * eye - middle;
        for axis in 0..3 {
            for sign in [-1., 1.] {
                let mut out = [0.; 3];
                out[axis] = sign;
                let mut beside = block.cell;
                beside[axis] = beside[axis].saturating_add(sign as i32);
                let is_seen = inside.dot(Vec3::from(out)) > size * 0.5 && blocks.get(beside).is_none();
                if !is_seen {
                    continue;
                }
                let on = |[u, v]: [f32; 2]| {
                    let mut at = out;
                    (at[(axis + 1) % 3], at[(axis + 2) % 3]) = (u * 2. - 1., v * 2. - 1.);
                    frame.at(point(Vec3::from(at)))
                };
                let edge = [[0., 0.], [1., 0.], [1., 1.], [0., 1.], [0., 0.]].map(on);
                let mut lines: Vec<(Vec<Option<Vec2>>, f32, Color)> =
                    vec![(edge.to_vec(), 1.6, Color::hex(0x0c0c10b0))];
                for (from, points) in CRACKS.iter().filter(|(from, _)| own.now.done > *from) {
                    // It grows from one point to the next.
                    let long = ((own.now.done - from) / 0.2).min(1.) * (points.len() - 1) as f32;
                    let reach = |i: usize| (long - i as f32).clamp(0., 1.);
                    let mut all = vec![on(points[0])];
                    for (i, two) in points.windows(2).enumerate().filter(|(i, _)| reach(*i) > 0.) {
                        let part = |k: usize| two[0][k] + (two[1][k] - two[0][k]) * reach(i);
                        all.push(on([part(0), part(1)]));
                    }
                    lines.push((all, 3.2, Color::hex(0x0c0c10d8)));
                }
                for (points, width, color) in lines {
                    for two in points.windows(2) {
                        if let [Some(a), Some(b)] = two {
                            frame.line(*a, *b, width, color);
                        }
                    }
                }
            }
        }
    }
    let middle = frame.size * 0.5;
    frame.circle(middle, 4., Color::hex(0x10121690));
    frame.circle(middle, 2.4, Color::hex(if own.now.refused { 0xff7a66ff } else { 0xfffffff0 }));
}

/// What is in the bag, at the lower edge of the picture: nine kinds, and with more of them those around the chosen one. In
/// `ui`, while no menu is open. What is clicked comes as a wish: `dig::bar(&self.world, ui, &mut wishes)`.
pub fn bar(world: &World, ui: &mut Ui, send: &mut Vec<Wish>) {
    let Some((_, own)) = player(world) else { return };
    ui.hud(|ui| {
        ui.anchor(Anchor::Bottom).offset(0., 14.).gap(6).id("blocks").row(|ui| {
            for (at, (kind, count)) in own.bag.iter().skip(own.page()).take(BAR as usize).enumerate() {
                let number = at as u32 + 1;
                ui.selected(*kind == own.chosen).width(56).height(56);
                let slot = ui.slot(number.into(), |ui| {
                    ui.anchor(Anchor::Center);
                    ui.canvas(44., 44., |canvas, size| picture(canvas, world, kind, size));
                    if !own.free {
                        ui.anchor(Anchor::BottomRight).offset(5., 1.).on_picture().stack(|ui| {
                            ui.strong().text_size(15).color(Color::WHITE).label(count.to_string());
                        });
                    }
                    ui.anchor(Anchor::TopLeft).offset(5., 1.).on_picture().stack(|ui| {
                        ui.text_size(12).color(Color::hex(0xffffffb0)).label(number.to_string());
                    });
                });
                if slot.clicked() {
                    send.push(Wish { take: number, ..Wish::default() });
                }
            }
            let parts = own.bag.len().div_ceil(BAR as usize);
            if parts > 1 {
                ui.label(format!("{} / {parts}", own.page() / BAR as usize + 1));
            }
        });
    });
}

/// A block of this kind from a corner, for an interface of your own.
pub fn picture(canvas: &mut Canvas, world: &World, kind: &str, size: Vec2) {
    let looks = looks(world, None, kind);
    let hard = world.all::<Hardness>().find_map(|(_, own)| own.kinds.get(kind));
    let named = hard.map(|hard| hard.picture.as_str()).filter(|file| !file.is_empty());
    let at = |x: f64, y: f64| Vec2::new((size.x() * x) as f32, (size.y() * y) as f32);
    let (top, left, right) = (
        [at(0.5, 0.06), at(0.93, 0.28), at(0.5, 0.5), at(0.07, 0.28)],
        [at(0.07, 0.28), at(0.5, 0.5), at(0.5, 0.96), at(0.07, 0.74)],
        [at(0.5, 0.5), at(0.93, 0.28), at(0.93, 0.74), at(0.5, 0.96)],
    );
    let corners = [Vec2::new(0., 0.), Vec2::new(1., 0.), Vec2::new(1., 1.), Vec2::new(0., 1.)];
    for (points, is_top, light) in [(top, true, 1.), (left, false, 0.78), (right, false, 0.58)] {
        let look = looks.map(|(top, side)| if is_top { top } else { side });
        let own = look.map_or(Color::rgb(0.6, 0.6, 0.6), |look| look.color);
        let color = Color::new(own.r * light, own.g * light, own.b * light, 1.);
        // Without an ending it is a pattern of the engine, which only surfaces have.
        let file = named.or_else(|| look?.texture.as_deref()).filter(|file| file.contains('.'));
        canvas.draw_polygon(&points, &[color], &corners, file.map(|file| Image::new(file, 1, 1)));
    }
}

pub fn types(types: &mut Types) {
    types.add::<Digger>().add::<Hardness>().add::<Charge>().add::<Ahead>();
}

/// What a guest in a room knows of its own [`Digger`] before the host has told it.
#[derive(Clone, Debug, Default, Reflect, Component)]
#[reflect(default)]
struct Ahead {
    now: Now,
    /// The kind that it has just chosen, and for how many ticks that counts.
    chosen: (String, u32),
}

agentengine_game::with_multiplayer! {
    net::message! {
        /// What a player in a room wants in one tick, as a field of `Multiplayer::Input`.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
        pub struct Hand { dig: bool, build: bool, next: i8, take: u8, look: [i16; 3] }
    }

    impl Hand {
        /// In `Multiplayer::input`: what the keys of this player say, and where their camera looks. It has to be at the eyes.
        pub fn read(world: &World, input: &Controls) -> Self {
            let Wish { dig, build, next, take } = Wish::read(world, input).unwrap_or_default();
            let way = Eye::of(world).map_or([0.; 3], |eye| eye.ahead().normalized().to_array());
            Self { dig, build, next: next.clamp(-99, 99) as i8, take: take as u8, look: way.map(|n| (n * 32_000.) as i16) }
        }
        /// For `Multiplayer::missing`: the button is still held, but nothing is chosen again.
        pub fn held(self) -> Self {
            Self { next: 0, take: 0, ..self }
        }
        /// In `step` of the host, in place of [`Wish::give`] and before [`step`]: to the digger of this player.
        pub fn give(self, world: &mut World, who: Entity) {
            let feet = world.global(who).origin;
            let is_host = world.get::<net::Owner>(who) == Some(&net::Owner(net::HOST));
            let Some(own) = world.get_mut::<Digger>(who) else { return };
            let way = Vec3::from(self.look.map(f32::from));
            let looks = way != Vec3::ZERO;
            own.player = is_host;
            own.at = Toward::Point(feet + Vec3::UP * f64::from(own.eyes) + way.normalized() * 1000.);
            own.wish = Wish {
                dig: self.dig && looks,
                build: self.build && looks,
                next: self.next.into(),
                take: self.take.into(),
            };
        }
    }

    /// In `Multiplayer::network`, so that the own player sees the hole in the same tick:
    /// `plan.acts(|game, physics, who, input, _| dig::ahead(&mut game.world, physics, who, input.hand));`
    pub fn ahead(world: &mut World, physics: &Physics, who: Entity, hand: Hand) {
        hand.give(world, who);
        let mut kept = world.remove::<Ahead>(who).unwrap_or_default();
        let Some(mut own) = world.remove::<Digger>(who) else { return };
        own.now = kept.now;
        if kept.chosen.1 > 0 {
            (own.chosen, kept.chosen.1) = (kept.chosen.0.clone(), kept.chosen.1 - 1);
        }
        let before = own.chosen.clone();
        own.choose_what_is_there();
        own.choose();
        if own.chosen != before {
            kept.chosen = (own.chosen.clone(), 30);
        }
        (own.wish.next, own.wish.take) = (0, 0);
        // The bag comes from the host.
        let (bag, chosen) = (own.bag.clone(), own.chosen.clone());
        one::<()>(world, None, physics, who, &mut own, &mut Vec::new());
        (own.bag, own.chosen, own.player, own.wish) = (bag, chosen, true, Wish::default());
        kept.now = own.now;
        world.with(who, kept).with(who, own);
    }

    /// For `owner_only`: whoever gets it is the player. What it does and where it looks they know before the host.
    impl net::Wire for Digger {
        fn write(&self, out: &mut Vec<u8>) -> Result {
            for number in [self.reach, self.eyes, self.speed] {
                number.write(out)?;
            }
            self.most.write(out)?;
            self.free.write(out)?;
            write_name(&self.shows, out)?;
            write_name(&self.chosen, out)?;
            (self.tools.len() as u16).write(out)?;
            for (name, speed) in &self.tools {
                write_name(name, out)?;
                speed.write(out)?;
            }
            (self.bag.len() as u16).write(out)?;
            for (name, count) in &self.bag {
                write_name(name, out)?;
                count.write(out)?;
            }
            Ok(())
        }
        fn read(bytes: &mut &[u8]) -> Result<Self> {
            let [reach, eyes, speed] = <[f32; 3]>::read(bytes)?;
            let (most, free) = (u32::read(bytes)?, bool::read(bytes)?);
            let (shows, chosen) = (read_name(bytes)?, read_name(bytes)?);
            let tools = (0..u16::read(bytes)?).map(|_| Ok((read_name(bytes)?, f32::read(bytes)?))).collect::<Result<_>>()?;
            let bag = (0..u16::read(bytes)?).map(|_| Ok((read_name(bytes)?, u32::read(bytes)?))).collect::<Result<_>>()?;
            Ok(Self { player: true, reach, eyes, speed, most, free, shows, chosen, tools, bag, ..Self::default() })
        }
    }

    fn write_name(name: &str, out: &mut Vec<u8>) -> Result {
        let long = u8::try_from(name.len()).map_err(|_| {
            Fault::new(format!("`{name}` in a `digger` is too long for a room")).fix("use a name of at most 255 bytes")
        })?;
        net::Wire::write(&long, out)?;
        out.extend(name.as_bytes());
        Ok(())
    }
    fn read_name(bytes: &mut &[u8]) -> Result<String> {
        let long = <u8 as net::Wire>::read(bytes)?;
        let name = std::str::from_utf8(net::take(bytes, long.into())?);
        Ok(name.map_err(|_| Fault::new("a name from the host is no text").fix("use the same game on both peers"))?.into())
    }
}
