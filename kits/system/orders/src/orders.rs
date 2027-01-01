//! Orders to many at once: a box and clicks to choose them, numbers for groups, walking in a formation that the player
//! drags, attacking, marks on the ground, and a view from above that moves at the edges of the picture.
use super::health::{self, Blow, Health, Hit};
use super::moves;
use agentengine_game::land::{Mark, Played};
use agentengine_game::math::real;
use agentengine_game::nav::{Goal, Ground, GroupState, Stuck, WalkerState};
use agentengine_game::physics::{Filter, Physics};
use agentengine_game::prelude::*;
use agentengine_game::{Device, Toward, Turns};
use std::collections::{BTreeMap, BTreeSet};

/// What the player wants in this tick, as a command. An agent can send the same: `{ choose = { who = [..] } }`.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Wish {
    /// Where the view goes, up to 1: x to the right of the picture and y up in it.
    pub pan: Vec2,
    /// The button is held, and this is what was dragged so far.
    pub drag: Option<Drag>,
    pub choose: Option<Choose>,
    pub number: Option<Number>,
    /// To those who are chosen.
    pub order: Option<Order>,
    /// The mouse has been in the picture, so from now on its edges count.
    pub points: bool,
}

/// From one place on the ground to another.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct Drag {
    pub what: Hand,
    pub from: Vec3,
    pub to: Vec3,
    /// The pointer has not been moved, so it is a click as long as nothing else happens.
    #[reflect(default)]
    pub is_click: bool,
    /// Where on the canvas it began, and for how many ticks it is held. It counts no further than a click lasts.
    #[reflect(default)]
    pub at: Vec2,
    #[reflect(default)]
    pub ticks: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum Hand {
    /// A box in the picture around those who are to be chosen.
    Box,
    /// The front of a formation.
    Front,
}

/// Choose these in place of the others. With `add` they come to the others, or leave them if all are among them already.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Choose {
    pub who: Vec<Entity>,
    pub add: bool,
}

/// What the numbers do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub enum Number {
    /// Those who are chosen get this number, and whoever had it has none any more.
    Keep(u32),
    /// Choose those with this number. Twice in a row also brings the view to them.
    Take(u32),
    /// The same beside those who are chosen.
    Add(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub enum Order {
    Go {
        to: Vec3,
        /// Where the front looks at the end, and how wide it is in metres. Without them they stand as they came.
        #[reflect(default)]
        facing: Option<Vec3>,
        #[reflect(default)]
        wide: Option<f32>,
        /// They stop on the way to fight whomever they see, and go on afterwards.
        #[reflect(default)]
        fight: bool,
    },
    Attack(Entity),
    /// Stand here.
    Stop,
}

/// The numbers that have a key.
const NUMBERS: u32 = 9;
/// A drag that is shorter than this is a click, in units of the canvas.
const CLICK: f64 = 8.;
/// For so many ticks a pointer that is not moved clicks, also while the view moves below it. After that it drags.
const TAP: u32 = 15;
/// So near to somebody, in units of the canvas, is on them, however small they are.
const NEAR: f64 = 14.;

impl Wish {
    /// Adds the keys, except for those that the game has already.
    pub fn keys(bindings: &mut Bindings) {
        let axes = [
            ("view_right", "View to the side", ["a/d", "left/right", "pad left x"]),
            ("view_up", "View up and down", ["s/w", "down/up", "pad left y"]),
        ];
        for (name, label, keys) in axes {
            if !bindings.axes().contains_key(name) {
                bindings.axis(name, keys).label(name, label);
            }
        }
        let all: [(&str, &str, &[&str]); 6] = [
            ("choose", "Choose", &["mouse left", "pad south"]),
            ("order", "Go or attack", &["mouse right", "pad west"]),
            ("choose_more", "Choose more", &["shift", "pad right shoulder"]),
            ("order_fight", "Fight on the way", &["ctrl", "pad left trigger"]),
            ("number_keep", "Give a number", &["ctrl", "pad left shoulder"]),
            ("order_stop", "Stop", &["x", "pad north"]),
        ];
        for (name, label, keys) in all {
            if !bindings.actions().contains_key(name) {
                let [one, other] = [keys[0], keys[1]];
                bindings.action(name, [one, other]).label(name, label);
            }
        }
        let pads = ["pad up", "pad right", "pad down", "pad left"];
        for at in 1..=NUMBERS {
            let name = format!("number_{at}");
            if !bindings.actions().contains_key(&name) {
                let key = at.to_string();
                match pads.get(at as usize - 1) {
                    Some(pad) => bindings.action(&name, [&key, pad]),
                    None => bindings.action(&name, [key.as_str()]),
                };
                bindings.label(&name, &format!("Group {at}"));
            }
        }
    }

    /// What the keys and the mouse say, or `None` if they say nothing or nobody commands for the player. With a gamepad
    /// the middle of the picture is the pointer.
    pub fn read(world: &World, input: &Controls, physics: &Physics) -> Option<Self> {
        let (me, own) = player(world)?;
        let by_pad = input.device() == Device::Pad;
        let middle = world.global(me).origin;
        let pointer = if by_pad { input.at(middle)? } else { input.pointer() };
        let more = input.held("choose_more");
        let mut wish = Self { pan: input.vector("view_right", "view_up"), ..Self::default() };
        wish.points = !own.points && !by_pad && pointer != Vec2::ZERO;
        if !by_pad && own.points && input.focused() {
            wish.pan = (wish.pan + own.push(pointer, input.size())).limit_length(1.);
        }

        let spot = if by_pad { Some(middle) } else { ground(input, physics, middle.y()) };
        // During a hit-stop the last one still waits in the wish.
        let now = own.wish.drag.or(own.drag);
        for (what, key) in [(Hand::Box, "choose"), (Hand::Front, "order")] {
            let before = now.filter(|drag| drag.what == what);
            let begins = now.is_none() && wish.drag.is_none() && input.pressed(key);
            let Some(from) = before.map(|drag| drag.from).or(spot.filter(|_| begins)) else { continue };
            // Over the sky it stays where it was.
            let to = spot.or(before.map(|drag| drag.to)).unwrap_or(from);
            let (at, ticks) = before.map_or((pointer, 0), |drag| (drag.at, (drag.ticks + 1).min(TAP)));
            let is_near = |at: Vec2| at.distance_to(pointer) < CLICK;
            let is_click = is_near(at) && (ticks < TAP || input.at(from).is_some_and(is_near));
            let drag = Drag { what, from, to, is_click, at, ticks };
            if !input.released(key) {
                // Whoever let go while a menu was open, or has loaded a saved game, wants nothing of it any more.
                wish.drag = input.held(key).then_some(drag);
                continue;
            }
            match what {
                Hand::Box => {
                    let ours = |one: Entity| own.commands(world, one);
                    let who = if is_click {
                        under(world, input, physics, pointer, by_pad, &ours).into_iter().collect()
                    } else {
                        let start = corner(from, to, |place| input.at(place)).unwrap_or(pointer);
                        within(world, input, start, pointer, &ours)
                    };
                    // A click with Shift that misses changes nothing.
                    if !(more && who.is_empty()) {
                        wish.choose = Some(Choose { who, add: more });
                    }
                }
                Hand::Front if own.chosen.is_empty() => {}
                Hand::Front => {
                    let foes = |one: Entity| own.fights(world, one);
                    let foe = under(world, input, physics, pointer, by_pad, &foes).filter(|_| is_click);
                    let fight = input.held("order_fight");
                    wish.order = Some(match foe {
                        Some(foe) => Order::Attack(foe),
                        None if is_click => Order::Go { to, facing: None, wide: None, fight },
                        None => front(world, &own.chosen, drag, fight),
                    });
                }
            }
        }
        if input.pressed("order_stop") {
            wish.order = Some(Order::Stop);
        }
        if let Some(at) = (1..=NUMBERS).find(|at| input.pressed(&format!("number_{at}"))) {
            wish.number = Some(match (input.held("number_keep"), more) {
                (true, _) => Number::Keep(at),
                (_, true) => Number::Add(at),
                _ => Number::Take(at),
            });
        }
        (wish != Self::default() || own.drag.is_some()).then_some(wish)
    }

    /// To whoever commands for the player. Several in one tick add up, as keys and a button of the interface.
    pub fn give(&self, world: &mut World) {
        world.each::<&mut Commander>(|_, own| {
            if own.player {
                let old = std::mem::take(&mut own.wish);
                own.wish = Self {
                    pan: (old.pan + self.pan).limit_length(1.),
                    drag: self.drag.or(old.drag),
                    choose: self.choose.clone().or(old.choose),
                    number: self.number.or(old.number),
                    order: self.order.or(old.order),
                    points: old.points || self.points,
                };
            }
        });
    }
}

/// Somebody who gives orders. Its entity is the place that the camera looks at, with a `rig` of the kind `top`:
/// `commander = { player = true, team = "us" }`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Commander {
    /// What it wants in this tick. It is empty again afterwards.
    #[reflect(wish)]
    pub wish: Wish,
    /// The keys and the mouse are for this one.
    pub player: bool,
    /// It commands every `unit` whose `health.team` this is, and attacks the others.
    pub team: String,
    /// How fast the view moves, in metres per second. It stays within the `limits` of the rig that looks at it.
    #[reflect(min = 0.)]
    pub speed: f32,
    /// So near to the edge of the picture the mouse moves the view, in units of the canvas, and also while it is beyond that
    /// edge. 0 leaves it to the keys.
    #[reflect(min = 0.)]
    pub edge: f32,
    /// Of the rings below those who are chosen and of their places, and of the ring around whom they attack.
    pub color: Color,
    pub danger: Color,
    /// Those who get the next order.
    pub chosen: Vec<Entity>,
    /// Those who were given a number.
    pub numbers: BTreeMap<u32, Vec<Entity>>,
    #[reflect(live)]
    pub drag: Option<Drag>,
    /// The mouse has been in the picture.
    #[reflect(live)]
    pub points: bool,
    /// The number that was taken last, and when.
    #[reflect(live)]
    pub taken: Option<(u32, u64)>,
}
impl Default for Commander {
    fn default() -> Self {
        Self {
            wish: Wish::default(),
            player: false,
            team: "us".into(),
            speed: 24.,
            edge: 10.,
            color: Color::hex(0x8dff9aff),
            danger: Color::hex(0xff5a46ff),
            chosen: Vec::new(),
            numbers: BTreeMap::new(),
            drag: None,
            points: false,
            taken: None,
        }
    }
}

impl Commander {
    fn commands(&self, world: &World, one: Entity) -> bool {
        world.has::<Unit>(one) && world.get::<Health>(one).is_some_and(|own| own.team == self.team && !own.is_down())
    }
    fn fights(&self, world: &World, one: Entity) -> bool {
        world.get::<Health>(one).is_some_and(|own| own.team != self.team && !own.is_down())
    }
    /// Where the pointer pushes the view at the edge of the picture.
    fn push(&self, at: Vec2, size: Vec2) -> Vec2 {
        let side = |at: f32, size: f32| f32::from(i8::from(at >= size - 1. - self.edge) - i8::from(at <= self.edge));
        if self.edge > 0. { Vec2::new(side(at.x, size.x), -side(at.y, size.y)) } else { Vec2::ZERO }
    }
}

/// Somebody who takes orders and fights, beside its `walker` and `health`: `unit = { reach = 1, harm = 8 }`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Unit {
    /// Whoever stands, or fights on the way, attacks those of other teams that come so near, in metres. 0 never.
    #[reflect(min = 0.)]
    pub sight: f32,
    /// How far it strikes or shoots, from its own edge to that of the other.
    #[reflect(min = 0.)]
    pub reach: f32,
    /// What one blow takes, and its kind, such as `fire`. With 0 the game hurts by itself: [`Told::blows`] has all blows.
    #[reflect(min = 0.)]
    pub harm: f32,
    pub kind: String,
    /// Seconds from one blow to the next, and from its beginning until it lands.
    #[reflect(min = 0.05)]
    pub every: f32,
    #[reflect(min = 0.)]
    pub lands: f32,
    /// The movement of its figure, if that has it, and the sound.
    pub shows: String,
    pub sound: String,
    #[reflect(live)]
    pub now: Task,
}
impl Default for Unit {
    fn default() -> Self {
        Self {
            sight: 10.,
            reach: 0.8,
            harm: 8.,
            kind: String::new(),
            every: 1.3,
            lands: 0.35,
            shows: "strike".into(),
            sound: "swing".into(),
            now: Task::default(),
        }
    }
}

/// What a [`Unit`] is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Task {
    pub does: Does,
    /// Whom it fights at the moment.
    pub foe: Option<Entity>,
    /// The group that got the order with it, and where that stands or goes to.
    pub group: Option<Entity>,
    pub to: Option<Vec3>,
    /// It has left the group to fight, and comes back.
    pub away: bool,
    /// Seconds until it can strike again, and until the blow lands.
    pub rests: f32,
    pub lands: Option<f32>,
    /// Seconds in which it runs after nobody, because there was no way to the last one.
    pub shuns: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Does {
    /// It attacks who comes near, and goes back to its place.
    #[default]
    Stand,
    /// It fights nobody on the way.
    Go,
    /// It fights whomever it sees on the way.
    March,
    /// Until that one is down, or a friend.
    Attack(Entity),
}

/// What came of a [`step`].
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
pub struct Told {
    /// Somebody of the player's was chosen, and an order was given, for a voice that answers.
    pub chosen: bool,
    pub order: Option<Order>,
    /// Who begins to strike or shoot at whom, for an arrow that flies as long as the `lands` of the unit, and whose blow
    /// lands on whom in this tick.
    pub begins: Vec<(Entity, Entity)>,
    pub blows: Vec<(Entity, Entity)>,
    /// For `hit::show` and `numbers::show`.
    pub hits: Vec<Hit>,
}

/// On the ring below somebody who is chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
pub struct Ring {}
/// On the mark of a place, while the player still drags the front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
pub struct Spot {}

/// Its walker, while it is down. It gets it back with `health.revive`.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
pub struct Down {
    pub walker: Walker,
}

fn player(world: &World) -> Option<(Entity, &Commander)> {
    world.all::<Commander>().find(|(_, own)| own.player)
}

/// What the pointer is on, behind everybody who stands there.
fn ground(input: &Controls, physics: &Physics, height: f64) -> Option<Vec3> {
    let (from, way) = input.ray()?;
    let hit = physics.ray(from, way, 1000., &Filter::all().still());
    hit.map(|hit| hit.point).or_else(|| input.ground(height))
}

/// Feet, head and half the width of somebody.
fn body(world: &World, one: Entity) -> (Vec3, Vec3, f64) {
    let (tall, radius, lift) =
        world.get::<Walker>(one).map_or((1.5, 0.5, 0.), |own| (own.height.max(0.2), own.radius, own.lift));
    let feet = world.global(one).origin - Vec3::UP * f64::from(lift);
    (feet, feet + Vec3::UP * f64::from(tall), f64::from(radius))
}

/// Who is under the pointer: the collider that it hits, or else the nearest one in the picture.
fn under(
    world: &World,
    input: &Controls,
    physics: &Physics,
    pointer: Vec2,
    by_pad: bool,
    is: &dyn Fn(Entity) -> bool,
) -> Option<Entity> {
    let hit = input.hit(physics).filter(|_| !by_pad).and_then(|hit| health::owner(world, hit.entity));
    if let Some(hit) = hit.filter(|one| is(*one)) {
        return Some(hit);
    }
    let far = |one: Entity| {
        let (feet, head, radius) = body(world, one);
        let (low, high) = (input.at(feet)?, input.at(head)?);
        let way = high - low;
        let on = ((pointer - low).dot(way) / way.length_squared().max(1e-6)).clamp(0., 1.);
        // Seen from above a body is as wide as it is high in the picture, so its height tells how large a metre is.
        let wide = input.at(feet + Vec3::RIGHT * radius).map_or(0., |side| side.distance_to(low));
        let off = (low + way * on).distance_to(pointer);
        (off < wide.max(NEAR)).then_some(off)
    };
    let all = world.all::<Health>().filter(|(one, _)| is(*one)).filter_map(|(one, _)| Some((far(one)?, one)));
    all.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, one)| one)
}

/// Where a box begins in the picture. If the view has gone on so far that this is behind it, the last that is seen of the
/// way from there.
fn corner(from: Vec3, to: Vec3, at: impl Fn(Vec3) -> Option<Vec2>) -> Option<Vec2> {
    at(from).or_else(|| {
        let (mut hidden, mut seen) = (0., 1.);
        for _ in 0..16 {
            let half = (hidden + seen) / 2.;
            *(if at(from.lerp(to, half)).is_some() { &mut seen } else { &mut hidden }) = half;
        }
        at(from.lerp(to, seen))
    })
}

/// Everybody whose middle lies between two corners in the picture.
fn within(world: &World, input: &Controls, a: Vec2, b: Vec2, is: &dyn Fn(Entity) -> bool) -> Vec<Entity> {
    let (x, y) = ((a.x.min(b.x), a.x.max(b.x)), (a.y.min(b.y), a.y.max(b.y)));
    let lies = |one: Entity| {
        let (feet, head, _) = body(world, one);
        input.at(feet.lerp(head, 0.5)).is_some_and(|at| x.0 <= at.x && at.x <= x.1 && y.0 <= at.y && at.y <= y.1)
    };
    world.all::<Unit>().map(|(one, _)| one).filter(|one| is(*one) && lies(*one)).collect()
}

/// The middle of some of them.
fn middle(world: &World, who: &[Entity]) -> Option<Vec3> {
    let sum = who.iter().fold(Vec3::ZERO, |sum, one| sum + world.global(*one).origin);
    (!who.is_empty()).then(|| sum / who.len() as f64)
}

/// A front from one end to the other, that looks away from where they come from.
fn front(world: &World, who: &[Entity], drag: Drag, fight: bool) -> Order {
    let way = drag.to - drag.from;
    let (to, across) = (drag.from.lerp(drag.to, 0.5), Vec3::new(way.z, 0., -way.x));
    let facing = across.normalized();
    let from = middle(world, who).unwrap_or(to);
    let facing = if facing.dot(to - from) < 0. { -facing } else { facing };
    Order::Go { to, facing: Some(facing), wide: Some(way.length() as f32), fight }
}

/// How far it is over the ground.
pub fn flat(from: Vec3, to: Vec3) -> f64 {
    Vec2::new(from.x, from.z).distance_to(Vec2::new(to.x, to.z))
}

/// Once in each `step`, before `step.navigate` and `step.physics`. `ground` is `&self.navigation.mesh`.
#[track_caller]
pub fn step<C>(world: &mut World, step: &mut Step<C>, physics: &Physics, ground: &dyn Ground) -> Told {
    step.system(world, "orders").before(&["navigate", "physics"]);
    let mut told = Told::default();
    if step.is_frozen(world) {
        return told;
    }
    for me in world.having::<&Commander>() {
        let Some(mut own) = world.remove::<Commander>(me) else { continue };
        command(world, step, ground, me, &mut own, &mut told);
        world.insert(me, own);
    }
    if player(world).is_none() {
        for one in world.having::<&Ring>().into_iter().chain(world.having::<&Spot>()) {
            world.despawn(one);
        }
    }
    fight(world, step, physics, &mut told);
    told
}

fn command<C>(
    world: &mut World,
    step: &Step<C>,
    ground: &dyn Ground,
    me: Entity,
    own: &mut Commander,
    told: &mut Told,
) {
    let wish = std::mem::take(&mut own.wish);
    own.points |= wish.points;
    let obeys = |one: &Entity| own.commands(world, *one);
    let chosen: Vec<Entity> = own.chosen.iter().copied().filter(obeys).collect();
    let is_less = chosen.len() < own.chosen.len();
    own.chosen = chosen;
    // Whoever is down keeps its number, as it can be revived.
    let stays =
        |one: &Entity| world.has::<Unit>(*one) && world.get::<Health>(*one).is_some_and(|it| it.team == own.team);
    let numbers = own.numbers.iter().map(|(at, all)| (*at, all.iter().copied().filter(stays).collect()));
    own.numbers = numbers.collect();

    let mut look = None;
    let choose = match wish.number {
        Some(Number::Keep(at)) => {
            own.numbers.insert(at, own.chosen.clone());
            None
        }
        Some(Number::Take(at) | Number::Add(at)) => {
            let all = own.numbers.get(&at).into_iter().flatten().copied();
            let who: Vec<Entity> = all.filter(|one| own.commands(world, *one)).collect();
            let add = matches!(wish.number, Some(Number::Add(_)));
            let now = step.tick.0;
            if !add && own.taken.is_some_and(|(last, when)| last == at && now < when + 24) {
                look = middle(world, &who);
            }
            own.taken = Some((at, now));
            (!who.is_empty()).then_some(Choose { who, add })
        }
        None => wish.choose,
    };
    if let Some(Choose { who, add }) = choose {
        let mut known = BTreeSet::new();
        let who: Vec<Entity> = who.into_iter().filter(|one| own.commands(world, *one) && known.insert(*one)).collect();
        let is_in = |one: &Entity| own.chosen.contains(one);
        own.chosen = match add {
            false => who,
            true if who.iter().all(is_in) => own.chosen.iter().copied().filter(|one| !who.contains(one)).collect(),
            true => own.chosen.iter().copied().chain(who.iter().copied().filter(|one| !is_in(one))).collect(),
        };
        told.chosen |= own.player && !own.chosen.is_empty();
    }

    pan(world, step, ground, me, own, wish.pan, look);
    let changed = own.drag != wish.drag || is_less;
    own.drag = wish.drag;
    if let Some(order) = wish.order.filter(|_| !own.chosen.is_empty()) {
        let is_given = give(world, step, ground, own, order);
        told.order = (is_given && own.player).then_some(order).or(told.order);
    }
    // The places and rings are for the player alone.
    if !own.player {
        return;
    }
    match own.drag.filter(|drag| drag.what == Hand::Front && !drag.is_click) {
        Some(drag) if changed => {
            let places = places(world, ground, &own.chosen, front(world, &own.chosen, drag, false));
            mark(world, own, &places);
        }
        Some(_) => {}
        None => mark(world, own, &[]),
    }
    rings(world, own);
}

/// Move what the camera looks at, over hills too.
fn pan<C>(
    world: &mut World,
    step: &Step<C>,
    ground: &dyn Ground,
    me: Entity,
    own: &Commander,
    wish: Vec2,
    look: Option<Vec3>,
) {
    if wish == Vec2::ZERO && look.is_none() || !wish.is_finite() {
        return;
    }
    let way = View::of(world).along(wish.limit_length(1.)) * (f64::from(own.speed) * step.seconds);
    let limits = world.all::<Rig>().find(|(_, rig)| rig.target == Some(me)).and_then(|(_, rig)| rig.limits);
    let Some(place) = world.get_mut::<Transform>(me) else { return };
    let mut to = look.unwrap_or(place.position) + way;
    if let Some(limits) = limits {
        to = to.clamp(limits.from, limits.to);
    }
    if let Some(near) = ground.nearest(to).filter(|near| flat(*near, to) < 1.) {
        to.y = near.y;
    }
    place.position = to;
}

fn radius(world: &World, who: &[Entity]) -> f32 {
    who.iter().filter_map(|one| world.get::<Walker>(*one)).map(|own| own.radius).fold(0., f32::max)
}

/// Where they will stand after an order.
fn places(world: &World, ground: &dyn Ground, who: &[Entity], order: Order) -> Vec<Vec3> {
    let Order::Go { to, facing, wide, .. } = order else { return Vec::new() };
    let from = middle(world, who).unwrap_or(to);
    let facing = facing.or_else(|| Some(Vec3::new(to.x - from.x, 0., to.z - from.z)));
    Group { facing, wide, ..Group::to(to) }.places(ground, who.len(), radius(world, who))
}

/// Whether it was an order that they can follow.
fn give<C>(world: &mut World, step: &Step<C>, ground: &dyn Ground, own: &Commander, order: Order) -> bool {
    let who = &own.chosen;
    let mut task = Task::default();
    match order {
        Order::Go { to, facing, wide, fight } if to.is_finite() => {
            if own.player {
                mark(world, own, &places(world, ground, who, order));
            }
            task.group = Some(send(world, Group { facing, wide, ..Group::to(to) }, who));
            (task.does, task.to) = (if fight { Does::March } else { Does::Go }, Some(to));
        }
        Order::Attack(foe) if own.fights(world, foe) => {
            task.group = Some(send(world, Group::to(foe), who));
            (task.does, task.foe) = (Does::Attack(foe), Some(foe));
            if own.player {
                let (at, _, radius) = body(world, foe);
                fade(world, at, (radius as f32 + 0.5) * 2., own.danger, step.tick);
            }
        }
        Order::Stop => who.iter().for_each(|one| {
            if let Some(walker) = world.get_mut::<Walker>(*one) {
                walker.stop();
            }
        }),
        Order::Go { .. } | Order::Attack(_) => return false,
    }
    for one in who {
        if let Some(unit) = world.get_mut::<Unit>(*one) {
            let now = unit.now;
            unit.now = if matches!(task.does, Does::March | Does::Attack(_)) && now.does == task.does {
                // The same order once more interrupts no blow.
                Task { group: task.group, to: task.to, ..now }
            } else {
                Task { rests: now.rests, ..task }
            };
        }
    }
    // The marks of the places fade now.
    for spot in world.having::<&Spot>().into_iter().filter(|_| own.player) {
        world.remove::<Spot>(spot);
        world.insert(spot, Played);
        if let Some(decal) = world.get_mut::<Decal>(spot) {
            (decal.life, decal.fade, decal.since) = (0.25, 0.5, Some(step.tick.0));
        }
    }
    true
}

/// Send them as a new group. An old one of which everybody is away to fight would go with that, so it is made again: they
/// come back to it.
fn send(world: &mut World, group: Group, who: &[Entity]) -> Entity {
    let away = world.all::<Unit>().filter(|(one, own)| own.now.away && !who.contains(one));
    let groups: BTreeSet<Entity> = away.filter_map(|(_, own)| own.now.group).collect();
    let old: Vec<(Entity, Group)> =
        groups.into_iter().filter_map(|one| Some((one, world.get::<Group>(one)?.clone()))).collect();
    let new = group.send(world, who);
    for (one, group) in old {
        if !world.contains(one) {
            let again = world.spawn("group");
            world.insert(again, group);
            world.each::<&mut Unit>(|_, own| {
                if own.now.group == Some(one) {
                    own.now.group = Some(again);
                }
            });
        }
    }
    new
}

fn ring(color: Color, size: f32, fill: f32) -> Decal {
    Decal {
        shape: Mark::Ring { width: 0.07, fill },
        color: Some(color),
        size: Vec2::splat(size),
        depth: 1.,
        glow: 0.8,
        angle: 60.,
        ..Decal::default()
    }
}

/// One that goes away by itself.
fn fade(world: &mut World, at: Vec3, size: f32, color: Color, now: Tick) {
    let new = world.spawn_unnamed();
    let look = Decal { life: 0.3, fade: 0.5, since: Some(now.0), ..ring(color, size, 0.25) };
    world.with(new, Transform::at(at)).with(new, look).with(new, Played);
}

/// A mark on each of these places, and no others.
fn mark(world: &mut World, own: &Commander, places: &[Vec3]) {
    let old = world.having::<&Spot>();
    let size = radius(world, &own.chosen) * 1.6;
    for (i, at) in places.iter().enumerate() {
        match old.get(i).and_then(|spot| world.get_mut::<Transform>(*spot)) {
            Some(place) => place.position = *at,
            None => {
                let new = world.spawn_unnamed();
                world.with(new, Transform::at(*at)).with(new, ring(own.color, size, 0.35)).with(new, Spot {});
            }
        }
    }
    for spot in old.into_iter().skip(places.len()) {
        world.despawn(spot);
    }
}

/// A ring below everybody who is chosen.
fn rings(world: &mut World, own: &Commander) {
    let chosen: BTreeSet<Entity> = own.chosen.iter().copied().collect();
    let mut ringed = BTreeSet::new();
    for one in world.having::<&Ring>() {
        match world.parent(one).filter(|parent| chosen.contains(parent)) {
            Some(parent) => _ = ringed.insert(parent),
            None => _ = world.despawn(one),
        }
    }
    for one in chosen.difference(&ringed) {
        let (size, lift) = world.get::<Walker>(*one).map_or((1., 0.), |own| (own.radius * 2.8, own.lift));
        let new = world.spawn_unnamed();
        let below = Transform::at(Vec3::new(0., -lift, 0.));
        world.with(new, below).with(new, ring(own.color, size, 0.12)).with(new, Ring {});
        if world.attach(new, Some(*one)).is_err() {
            world.despawn(new);
        }
    }
}

/// Somebody who can be attacked.
struct Target {
    who: Entity,
    at: Vec3,
    team: String,
}

/// So many ticks pass between two looks around.
const LOOK: u64 = 12;
/// For so many seconds it goes on before it tries again to come to somebody.
const SHUNS: f32 = 3.;

fn fight<C>(world: &mut World, step: &mut Step<C>, physics: &Physics, told: &mut Told) {
    let living = world.all::<Health>().filter(|(_, own)| !own.is_down() && !own.team.is_empty());
    let all: Vec<Target> =
        living.map(|(who, own)| Target { who, at: world.global(who).origin, team: own.team.clone() }).collect();
    let is_war = all.iter().any(|one| one.team != all[0].team);
    for who in world.having::<&Unit>() {
        let Some(mut own) = world.remove::<Unit>(who) else { continue };
        let down = world.get::<Health>(who).map(Health::is_down);
        if down == Some(true) {
            // Whoever lies there is in nobody's way, and has no place in a formation.
            if let Some(mut walker) = world.remove::<Walker>(who) {
                walker.stop();
                world.insert(who, Down { walker });
                face(world, who, None);
            }
            own.now = Task::default();
        } else if let Some(back) = world.remove::<Down>(who) {
            world.insert(who, back.walker);
        }
        if let Some(health) = world.get::<Health>(who).filter(|_| down == Some(false) && world.has::<Walker>(who)) {
            let team = health.team.clone();
            act(world, step, physics, who, &mut own, (&team, &all, is_war), told);
        }
        world.insert(who, own);
    }
}

/// How far it is from the edge of one to that of another, and where that is hit.
fn gap(world: &World, physics: &Physics, who: Entity, foe: Entity) -> (f64, Vec3) {
    let (feet, head, own) = body(world, who);
    // On a roof or below a bridge is not beside it.
    let apart = |flat: f64, low: f32, high: f32| {
        real::hypot(flat.max(0.), f64::from((low - head.y).max(feet.y - high).max(0.)))
    };
    if world.has::<Walker>(foe) {
        let (low, high, radius) = body(world, foe);
        return (apart(flat(feet, low) - radius - own, low.y, high.y), health::middle(world, foe));
    }
    let chest = feet + Vec3::UP * 0.8;
    let parts = std::iter::once(foe).chain(world.children(foe).iter().copied());
    let near = parts.filter_map(|part| physics.closest_on(part, chest));
    let near = near.min_by(|a, b| flat(*a, feet).total_cmp(&flat(*b, feet)));
    let near = near.unwrap_or_else(|| world.global(foe).origin);
    (apart(flat(near, feet) - own, near.y, near.y), near)
}

/// Whether it can hit that one from here. Nobody strikes or shoots through a wall.
fn hits(world: &World, physics: &Physics, who: Entity, foe: Entity, reach: f32) -> bool {
    let (far, to) = gap(world, physics, who, foe);
    let from = health::middle(world, who);
    let long = from.distance_to(to) - 0.05;
    let wall = |long: f64| physics.ray(from, (to - from).normalized(), long as f32, &Filter::all().still());
    far <= f64::from(reach)
        && (long <= 0. || wall(long).is_none_or(|wall| health::owner(world, wall.entity) == Some(foe)))
}

/// Look at somebody, or again where it goes.
fn face(world: &mut World, who: Entity, foe: Option<Entity>) {
    if let Some(turns) = world.get_mut::<Turns>(who) {
        let at = foe.map_or(Toward::Walk, Toward::Entity);
        if turns.at != at {
            turns.at = at;
        }
    } else if let Some(foe) = foe {
        let to = world.global(foe).origin;
        if let Some(place) = world.get_mut::<Transform>(who) {
            let level = Vec3::new(to.x, place.position.y, to.z);
            if level.distance_to(place.position) > 0.01 {
                *place = place.look_at(level);
            }
        }
    }
}

fn act<C>(
    world: &mut World,
    step: &mut Step<C>,
    physics: &Physics,
    who: Entity,
    own: &mut Unit,
    (team, all, is_war): (&str, &[Target], bool),
    told: &mut Told,
) {
    let seconds = step.seconds as f32;
    let at = world.global(who).origin;
    own.now.rests = (own.now.rests - seconds).max(0.);
    own.now.shuns = (own.now.shuns - seconds).max(0.);
    let is_foe = |foe: Entity| world.get::<Health>(foe).is_some_and(|own| !own.is_down() && own.team != team);
    own.now.foe = own.now.foe.filter(|foe| is_foe(*foe));
    if let Some(lands) = own.now.lands {
        let left = lands - seconds;
        own.now.lands = Some(left).filter(|left| *left > 0. && own.now.foe.is_some());
        // Who ran away in time is not hit.
        if left <= 0.
            && let Some(foe) = own.now.foe.filter(|foe| hits(world, physics, who, *foe, own.reach + 0.8))
        {
            told.blows.push((who, foe));
            if own.harm > 0. {
                let to = health::middle(world, foe);
                let push = (to - at).normalized() * 2.;
                let (to, by, kind) = (Some(foe), Some(who), own.kind.clone());
                let blow = Blow { to, by, harm: own.harm, kind, at: health::middle(world, foe), push };
                told.hits.push(health::hurt(world, blow));
            }
        }
    }

    // Is the order done?
    let walker = world.get::<Walker>(who);
    // Who found no place any more, or has no way, is as near as it gets when the group is.
    let group = own.now.group.and_then(|group| world.get::<Group>(group));
    let is_over = group.is_some_and(|own| !matches!(own.state, GroupState::Moving | GroupState::Idle));
    // A new group has not begun, and what the walker says is of the old one.
    let is_new = group.is_some_and(|own| own.state == GroupState::Idle);
    let is_there = !is_new && (is_over || walker.is_none_or(|own| own.has_arrived() || own.goal.is_none()));
    match own.now.does {
        Does::Attack(foe) if own.now.foe != Some(foe) => {
            // Where it stands now is its place, as the group has lost its goal.
            (own.now.does, own.now.group, own.now.to, own.now.away) = (Does::Stand, None, Some(at), false);
            if let Some(walker) = world.get_mut::<Walker>(who) {
                walker.stop();
            }
        }
        Does::Go | Does::March if is_there && own.now.foe.is_none() && !own.now.away => {
            (own.now.does, own.now.to) = (Does::Stand, Some(at));
        }
        _ => {}
    }

    let home = *own.now.to.get_or_insert(at);
    let sight = f64::from(own.sight);
    match own.now.does {
        Does::Attack(foe) => own.now.foe = Some(foe),
        Does::Go => own.now.foe = None,
        Does::Stand | Does::March if own.now.lands.is_none() => {
            // Whoever stands goes no farther from its place than it sees.
            let from = if own.now.does == Does::Stand { home } else { at };
            if !is_war {
                own.now.foe = None;
            } else if (step.tick.0 + who.index() as u64).is_multiple_of(LOOK) {
                let near = all.iter().filter(|one| one.team != team && flat(one.at, from) < sight);
                let near = near.filter(|one| own.now.shuns <= 0. || hits(world, physics, who, one.who, own.reach));
                let near = near.map(|one| (flat(one.at, at), one.who));
                own.now.foe = near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, foe)| foe);
            }
        }
        _ => {}
    }

    let Some(foe) = own.now.foe else { return back(world, who, own, home) };
    if hits(world, physics, who, foe, own.reach) {
        own.now.away = true;
        if let Some(walker) = world.get_mut::<Walker>(who).filter(|walker| walker.goal.is_some()) {
            walker.stop();
        }
        face(world, who, Some(foe));
        if own.now.rests <= 0. && own.now.lands.is_none() {
            (own.now.rests, own.now.lands) = (own.every, Some(own.lands));
            told.begins.push((who, foe));
            if !own.shows.is_empty() {
                moves::play(world, step, who, &[&own.shows], 0.1);
            }
            if !own.sound.is_empty() {
                step.sound(&own.sound, at).volume = 0.5;
            }
        }
        return;
    }
    let is_ordered = own.now.does == Does::Attack(foe);
    let walker = world.get::<Walker>(who).filter(|own| own.goal == Some(Goal::Entity(foe)));
    if !is_ordered && walker.is_some_and(|own| matches!(own.state, WalkerState::Stuck(Stuck::NoPath(_)))) {
        (own.now.shuns, own.now.foe) = (SHUNS, None);
        return back(world, who, own, home);
    }
    // To attack they come as a group, until they see that one or are as near as a group gets.
    if !is_ordered || own.now.away || is_there || gap(world, physics, who, foe).0 < sight {
        own.now.away = true;
        face(world, who, None);
        if let Some(walker) = world.get_mut::<Walker>(who).filter(|walker| walker.goal != Some(Goal::Entity(foe))) {
            walker.go(foe);
        }
    }
}

/// To its place, or on with the others.
fn back(world: &mut World, who: Entity, own: &mut Unit, home: Vec3) {
    face(world, who, None);
    if std::mem::take(&mut own.now.away) {
        let group = own.now.group.filter(|group| world.has::<Group>(*group));
        if let Some(walker) = world.get_mut::<Walker>(who) {
            // The group is gone when all others got another order meanwhile.
            walker.go(group.map_or(Goal::Point(home), Goal::Entity));
        }
    }
}

/// The box that is dragged, and a cross in the middle for a gamepad. Call it in `draw`.
pub fn draw(world: &World, frame: &mut Frame) {
    let Some((me, own)) = player(world) else { return };
    let by_pad = frame.grip().device == Device::Pad;
    if by_pad && let Some(at) = frame.at(frame.place(me).origin) {
        let (long, wide) = (12. * frame.unit, 2. * frame.unit);
        for way in [Vec2::new(1., 0.), Vec2::new(0., 1.)] {
            frame.line(at - way * f64::from(long), at + way * f64::from(long), wide, Color::WHITE);
        }
    }
    let Some(drag) = own.drag.filter(|drag| drag.what == Hand::Box && !drag.is_click) else { return };
    let from = corner(drag.from, drag.to, |place| frame.at(place));
    let (Some(from), Some(to)) = (from, frame.at(drag.to)) else { return };
    let position = Vec2::new(from.x.min(to.x), from.y.min(to.y));
    let size = Vec2::new((to.x - from.x).abs(), (to.y - from.y).abs());
    frame.rect(Rect2 { position, size }, own.color.with_alpha(0.12));
    let [a, b, c, d] =
        [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(x, y)| position + Vec2::new(size.x * x, size.y * y));
    for (from, to) in [(a, b), (b, c), (c, d), (d, a)] {
        frame.line(from, to, 1.5 * frame.unit, own.color.with_alpha(0.9));
    }
}

pub fn types(types: &mut Types) {
    types.add::<Commander>().add::<Unit>().add::<Down>().add::<Ring>().add::<Spot>();
}
