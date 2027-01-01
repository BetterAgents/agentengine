//! Several walkers with one order: where they stand, and a component for it.
use crate::navigate::Side;
use crate::walker::{from_map, on_map};
use crate::{Goal, Ground, NoPath, Stop, Stuck, Walker, flat};
use agentengine_core::{Vec2, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::{Entity, World};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Walkers that go somewhere together: in rows, at one pace, and around corners and through gates as one group. At the
/// goal each has a place of its own, in front of walls and not in them.
///
/// It is an entity of its own, and every [`Walker`] whose goal is this entity belongs to it:
///
/// ```
/// # use agentengine_nav::*; use agentengine_world::*; use agentengine_core::Vec3;
/// # let mut world = World::new();
/// # let soldiers: Vec<Entity> = (0..3).map(|_| world.spawn("soldier")).collect();
/// # soldiers.iter().for_each(|one| drop(world.with(*one, Walker::default())));
/// # let (place, foe) = (Vec3::new(9., 0., 4.), world.spawn("foe"));
/// let squad = Group::to(place).send(&mut world, &soldiers);
/// // Later. `navigate` moves them.
/// if world.get::<Group>(squad).is_some_and(Group::has_arrived) {
///     world.get_mut::<Walker>(soldiers[0]).unwrap().go(foe); // It leaves the group. `go(squad)` brings it back.
/// }
/// ```
///
/// All of them walk on one ground. Who calls `navigate_with` for several, with `only`, makes a group for each.
///
/// In a file: `[entities.patrol]` with `group = { goal.point = [40, 0, 3] }`, and `walker.goal.entity = "patrol"`.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Group {
    /// The middle of the place where they are to stand, or somebody or something to stand in front of. Without one
    /// everybody stands where they are.
    pub goal: Option<Goal>,
    /// Which way the front looks when they are there. Without it, the way they came.
    pub facing: Option<Vec3>,
    /// How wide the front is, in metres. Without it, about twice as wide as deep.
    #[reflect(min = 0)]
    pub wide: Option<f32>,
    /// From one to the next, middle to middle. Without it, half as much again as the widest of them.
    #[reflect(min = 0)]
    pub gap: Option<f32>,
    /// How fast the group walks. Without it, as fast as the slowest of them. Who is behind goes as fast as it can.
    #[reflect(min = 0)]
    pub speed: Option<f32>,
    #[reflect(live)]
    pub state: GroupState,
    /// How many belong to it, and how many of them are at their places.
    #[reflect(live)]
    pub members: u32,
    #[reflect(live)]
    pub there: u32,
    /// What `navigate` remembers between two ticks.
    #[reflect(memory)]
    pub memory: GroupMemory,
}

/// What a group is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub enum GroupState {
    /// It has no goal, or nobody belongs to it.
    #[default]
    Idle,
    Moving,
    /// Everybody who can get there is at their place, or beside it if something stands there.
    Arrived,
    /// There is no way to the goal, and the group is as near as it gets.
    Stuck(Stuck),
}

/// What [`navigate`](crate::navigate()) remembers about a group.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct GroupMemory {
    /// [`Group::send`] made it, so the next one may remove it when nobody is in it any more.
    pub(crate) sent: bool,
    /// The order that the rest is about.
    pub(crate) order: Option<Order>,
    /// Goes up when all numbers and places are given anew. Who was away meanwhile has those of an earlier round.
    pub(crate) round: u32,
    /// The goal when the way was found, and the version of the ground.
    pub(crate) planned: Vec3,
    pub(crate) version: u64,
    /// The way of the middle of the group, always on the ground and never flat.
    pub(crate) stops: Vec<Stop>,
    /// How far on it the middle is, and how fast, in metres and seconds.
    pub(crate) along: f32,
    pub(crate) speed: f32,
    /// So many are in a row on the way, and so many numbers were given out.
    pub(crate) columns: u32,
    pub(crate) count: u32,
    /// Everybody has a place at the end and goes there.
    pub(crate) placing: bool,
    /// Where the front looks at the end, on the map and with length 1.
    pub(crate) look: Vec2,
    /// For so many seconds the group has been waiting for those behind without any of them getting nearer.
    pub(crate) waits: f32,
    pub(crate) behind: f32,
    /// How far along the way it is known how wide it is, and where it is next so narrow that only one group gets through.
    pub(crate) looked: f32,
    pub(crate) narrow: Option<[f32; 2]>,
    /// It is the turn of this group there, and how far the last ones are.
    pub(crate) turn: bool,
    pub(crate) rear: f32,
    /// How far it stands to the right of its way, or to the left if less than 0, for a group that comes out there.
    pub(crate) aside: f32,
    /// The goal cannot be reached, and the way leads only near it.
    pub(crate) near: Option<NoPath>,
    /// Where the edge of the goal is, if that is an entity with one.
    pub(crate) side: Option<Side>,
}

#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub(crate) struct Order {
    pub goal: Goal,
    pub facing: Option<Vec3>,
    pub wide: Option<f32>,
    pub gap: Option<f32>,
}

impl Group {
    /// A group that goes to a `Vec3`, in a flat game to a `Vec2`, or up to an `Entity`.
    pub fn to(goal: impl Into<Goal>) -> Self {
        Self { goal: Some(goal.into()), ..Self::default() }
    }
    /// Which way the front looks at the end. In a flat game `Vec3::new(x, y, 0.)`.
    pub fn facing(mut self, way: Vec3) -> Self {
        self.facing = Some(way);
        self
    }
    /// How wide the front is, in metres.
    pub fn wide(mut self, metres: f32) -> Self {
        self.wide = Some(metres);
        self
    }
    /// Give all of these walkers this order, as a new entity. They leave the groups where they were, and a group that was
    /// made by `send` and has nobody left is removed.
    pub fn send(mut self, world: &mut World, who: &[Entity]) -> Entity {
        self.memory.sent = true;
        let group = world.spawn("group");
        world.with(group, self);
        for one in who {
            if let Some(walker) = world.get_mut::<Walker>(*one) {
                walker.go(group);
            }
        }
        let used: BTreeSet<Entity> = world
            .all::<Walker>()
            .filter_map(|(_, walker)| match walker.goal? {
                Goal::Entity(goal) => Some(goal),
                Goal::Point(_) => None,
            })
            .collect();
        let old = world.all::<Self>().filter(|(one, old)| old.memory.sent && *one != group && !used.contains(one));
        let old: Vec<Entity> = old.map(|(one, _)| one).collect();
        for one in old {
            world.despawn(one);
        }
        group
    }
    /// Give everybody in it another goal.
    pub fn go(&mut self, goal: impl Into<Goal>) {
        self.goal = Some(goal.into());
    }
    /// Stand still.
    pub fn stop(&mut self) {
        self.goal = None;
    }
    pub fn has_arrived(&self) -> bool {
        self.state == GroupState::Arrived
    }
    /// How far from its middle the last ones of such a radius may be, on the way and at the end, if nothing is in the
    /// way. For who makes the ground around them.
    pub fn room(&self, radius: f32) -> f32 {
        let (count, gap) = (self.members as usize, self.gap_for(radius));
        let columns = self.columns(count, gap);
        let sides = [columns, count.div_ceil(columns)].map(|places| (places as f32 * gap / 2.).powi(2));
        (sides[0] + sides[1]).sqrt() + gap
    }
    pub(crate) fn order(&self) -> Option<Order> {
        // One that is no number would be another order in each tick.
        let number = |value: Option<f32>| value.filter(|value| !value.is_nan());
        let facing = self.facing.filter(|facing| facing.is_finite());
        Some(Order { goal: self.goal?, facing, wide: number(self.wide), gap: number(self.gap) })
    }

    /// Where so many walkers of this radius would stand, the front row first and each from left to right: to draw them
    /// while the player still chooses. They look to `facing`, without one to -Z, in a flat game up. In a game `ground` is
    /// `&self.navigation.mesh` or `&self.navigation.grid`, and places on a grid are always those of a flat game. An entity
    /// as the goal has no places here.
    pub fn places(&self, ground: &dyn Ground, count: usize, radius: f32) -> Vec<Vec3> {
        let Some(Goal::Point(goal)) = self.goal else { return Vec::new() };
        let is_map = ground.is_flat();
        let space = |point: Vec3| if is_map { from_map(point) } else { point };
        let look = self.facing.map_or(Vec2::ZERO, |way| flat(space(way)).normalized());
        let look = if look == Vec2::ZERO { Vec2::new(0., 1.) } else { look };
        let Some(goal) = ground.nearest(space(goal)) else { return Vec::new() };
        let gap = self.gap_for(radius);
        let block = Block { goal, look, columns: self.columns(count, gap), gap, radius };
        let places = block.places(ground, count, &|_| true).into_iter().flatten();
        places.map(|at| if is_map { on_map(at) } else { at }).collect()
    }
    pub(crate) fn gap_for(&self, radius: f32) -> f32 {
        // Nearer than that they only push each other.
        let (least, gap) = (radius * 2.1, self.gap.filter(|gap| gap.is_finite()).unwrap_or(radius * 3.));
        gap.max(least).max(0.01)
    }
    pub(crate) fn columns(&self, count: usize, gap: f32) -> usize {
        let wide = |wide: f32| (wide / gap).round().clamp(0., 1e6) as usize + 1;
        self.wide.map_or_else(|| usual(count), wide).clamp(1, count.max(1))
    }
}

/// How many stand side by side if nobody says it: about twice as many as behind each other.
pub(crate) fn usual(count: usize) -> usize {
    ((count as f64 * 2.).sqrt().ceil() as usize).max(1)
}

/// Where the right hand is of somebody who looks there.
pub(crate) fn right(look: Vec2) -> Vec2 {
    Vec2::new(look.y, -look.x)
}

/// A block of people around a goal.
pub(crate) struct Block {
    /// On the ground, in space.
    pub goal: Vec3,
    pub look: Vec2,
    pub columns: usize,
    pub gap: f32,
    pub radius: f32,
}

impl Block {
    /// Rows of places, the front first and each from left to right. Where something is in the way others are taken that
    /// are connected to the goal, as near to the block as there are any. So there can be less than `count`, in a small room.
    pub fn places(&self, ground: &dyn Ground, count: usize, free: &dyn Fn(Vec2) -> bool) -> Vec<Vec<Vec3>> {
        let columns = self.columns.max(1) as i32;
        let rows = (count as i32 + columns - 1) / columns;
        // Measured from the middle, in places.
        let (left, front) = (f64::from(columns - 1) / 2., f64::from(rows - 1) / 2.);
        let last = count as i32 - columns * (rows - 1);
        let around = [Vec2::ZERO, Vec2::new(left.fract() as f32, front.fract() as f32)];
        let all = around.map(|shift| self.around(shift, (left, front), (columns, rows, last), ground, count, free));
        let [all, other] = all;
        // In a door there may be room for somebody in the middle, and for nobody beside it.
        if other.iter().flatten().count() > all.iter().flatten().count() { other } else { all }
    }

    fn around(
        &self,
        shift: Vec2,
        (left, front): (f64, f64),
        (columns, rows, last): (i32, i32, i32),
        ground: &dyn Ground,
        count: usize,
        free: &dyn Fn(Vec2) -> bool,
    ) -> Vec<Vec<Vec3>> {
        let (gap, middle) = (f64::from(self.gap), flat(self.goal));
        let spot =
            |x: f64, y: f64| middle + right(self.look) * ((x + shift.x()) * gap) - self.look * ((y + shift.y()) * gap);
        // From a place to the one beside it, along the ground.
        let step = |from: Vec3, to: Vec2| {
            let to = crate::ground(to, from.y);
            let at = ground.nearest(to)?;
            let near = flat(at).distance_to(flat(to)) < gap * 0.2;
            (near && ground.is_clear(from, at, self.radius)).then_some(at)
        };
        // The nearest to the block is next, and of those in it the nearest to the goal.
        let rate = |x: i32, y: i32| {
            let (across, back) = ((f64::from(x) - left).abs(), (f64::from(y) - front).abs());
            let mut out = (across - left).max(0.).powi(2) + (back - front).max(0.).powi(2);
            if out == 0. && y == rows - 1 && last < columns {
                // The other rows are full before the last one, and that from its middle on.
                out = if across <= f64::from(last) / 2. { 0.02 } else { 0.04 };
            }
            // Behind is better than beside or before the others.
            let side = if f64::from(y) < 0. { 0.3 } else { 0. };
            (((out + side * out.min(1.)) * 1024.) as i64, ((across * across + back * back) * 16.) as i64, y, x)
        };
        let mut seen = BTreeSet::new();
        let mut open = BinaryHeap::new();
        let (x, y) = (left.floor() as i32, front.floor() as i32);
        for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
            if let Some(at) = step(self.goal, spot(f64::from(x) - left, f64::from(y) - front)) {
                seen.insert((x, y));
                open.push(Reverse(Next(rate(x, y), at)));
            }
        }
        let (mut taken, mut looked): (BTreeMap<(i32, i32), Vec3>, usize) = Default::default();
        while let Some(Reverse(Next((_, _, y, x), at))) = open.pop() {
            looked += 1;
            if free(flat(at)) {
                taken.insert((y, x), at);
            }
            if taken.len() >= count || looked > count * 4 + 64 {
                break;
            }
            for (x, y) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if seen.insert((x, y))
                    && let Some(to) = step(at, spot(f64::from(x) - left, f64::from(y) - front))
                {
                    open.push(Reverse(Next(rate(x, y), to)));
                }
            }
        }
        let whole =
            taken.len() == count && taken.keys().all(|(y, x)| (0..rows).contains(y) && (0..columns).contains(x));
        let mut all: Vec<Vec<Vec3>> = Vec::new();
        let mut row = None;
        for ((y, _), at) in &taken {
            if row != Some(y) {
                all.push(Vec::new());
                row = Some(y);
            }
            all.last_mut().unwrap().push(*at);
        }
        // A last row with fewer stands in the middle behind the others.
        if whole && last < columns && rows > 0 {
            let back = f64::from(rows - 1) - front;
            let first = all.last().and_then(|row| row.first()).copied().unwrap_or(self.goal);
            let places = (0..last).map(|x| step(first, spot(f64::from(x) - f64::from(last - 1) / 2., back)));
            if let Some(places) = places.collect::<Option<Vec<_>>>().filter(|row| row.iter().all(|at| free(flat(*at))))
            {
                *all.last_mut().unwrap() = places;
            }
        }
        all
    }
}

/// What to look at next. Two are never equal, because each has a column and a row of its own.
struct Next((i64, i64, i32, i32), Vec3);
impl PartialEq for Next {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Next {}
impl PartialOrd for Next {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Next {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}
