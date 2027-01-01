//! Where each member of a group should be in this tick. The group has one way, and everybody a place in a row on it. So
//! the members search for no way of their own as long as they see their place.
use super::crowd::Body;
use super::follow::{BESIDE, Member};
use super::{Edge, Event, Happened, Places, Side};
use crate::group::{Block, GroupMemory, right, usual};
use crate::walker::from_map;
use crate::{Goal, Ground, Group, GroupState, NoPath, Stop, Stuck, Walker, WalkerState, flat};
use agentengine_core::{Vec2, Vec3};
use agentengine_world::{Entity, World};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// What the group wants of a member.
#[derive(Clone, Copy)]
pub(super) struct Lead {
    /// Where it should be.
    pub to: Vec3,
    /// A place on the way there that it can go straight to, so that it needs no search.
    pub clear: Option<Vec3>,
    /// On the way: how it should walk now. At the end everybody goes to `to` by itself.
    pub march: Option<Vec2>,
    /// The rest of the way behind `to`.
    pub left: f64,
    /// At most so fast.
    pub speed: f64,
    /// Where it looks when it is there, or zero.
    pub face: Vec2,
    /// From one member to the next.
    pub gap: f64,
    /// Somebody or something else stands at its place.
    pub full: bool,
    pub part: Part,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    /// The group has no goal or is not ready.
    Rests,
    /// It goes along with the others.
    Marches,
    /// It goes to its place at the end, or is there.
    Ends,
}

/// How soon somebody wants to be where it should be, in seconds.
pub(super) const SOON: f64 = 0.6;
/// The group waits for so many of ten. For one more of them it slows down, and not for who is still farther behind.
const OF_TEN: usize = 8;
/// After so many seconds in which these do not get nearer the group goes on, but slowly.
const WAITS: f32 = 4.;
/// A way over hills is looked at in steps of so many metres.
const LEG: f64 = 3.;
/// So far ahead a group looks for narrow places, and in such steps.
const AHEAD: f64 = 30.;
const LOOK: f64 = 1.;
/// So far before a narrow place a group waits for its turn, with room for those who come out.
const HOLD: f64 = 5.;
/// So much room is left beside a waiting group for one that comes out.
const ASIDE: f64 = 2.5;
/// Nobody waits longer for a place where somebody or something else stands, in seconds.
pub(super) const FULL: f32 = 1.;

/// Tell all members of groups where to go. Adds the places that the searches looked at to `work`.
pub(super) fn lead(
    world: &mut World,
    members: &mut [Member],
    scene: &Scene,
    (work, most): (&mut u32, u32),
    events: &mut Vec<Event>,
) {
    let ids = world.having::<(&Group,)>();
    if ids.is_empty() {
        return;
    }
    let mut groups: BTreeMap<Entity, Vec<usize>> = ids.into_iter().map(|id| (id, Vec::new())).collect();
    for (i, member) in members.iter().enumerate() {
        if let Some(Goal::Entity(goal)) = member.walker.goal
            && let Some(group) = groups.get_mut(&goal)
        {
            group.push(i);
        }
    }
    let fronts: Vec<Front> = groups
        .iter()
        .filter_map(|(id, who)| Front::new(*id, world.get::<Group>(*id)?, members[*who.first()?].walker.radius))
        .collect();
    let places = Places::new(world, scene.bodies, scene.ground, scene.edge);
    let goals: Vec<_> = groups
        .iter()
        .map(|(id, who)| {
            let who: Vec<&Member> = who.iter().map(|i| &members[*i]).collect();
            let group = world.get::<Group>(*id).filter(|_| !who.is_empty());
            group.map_or((None, None), |group| goal_of(&places, *id, group, &who))
        })
        .collect();
    for ((id, who), (goal, side)) in groups.into_iter().zip(goals) {
        if who.is_empty() {
            let others = || world.all::<Walker>().any(|(_, other)| other.goal == Some(Goal::Entity(id)));
            // On another ground, or while they lie there, it may have some.
            if world.get::<Group>(id).is_some_and(|group| group.members > 0) && !others() {
                let group = world.get_mut::<Group>(id).unwrap();
                (group.members, group.there, group.state) = (0, 0, GroupState::Idle);
            }
            continue;
        }
        let Some(mut group) = world.get_mut::<Group>(id).map(std::mem::take) else { continue };
        let before = group.state;
        let is_map = members[who[0]].walker.memory.flat;
        group.memory.side = side;
        // Only now one of them can begin, so two never do.
        let own = fronts.iter().find(|front| front.id == id);
        let (hold, aside) = own.map_or((f64::INFINITY, 0.), |own| own.hold(&fronts, world));
        group.memory.turn |= own.is_some_and(|own| own.left <= HOLD) && hold == f64::INFINITY;
        let mut band = Band { id, members: &mut *members, scene, who, is_map, hold, aside };
        band.step(&mut group, goal, work, most);
        let happened = match group.state {
            GroupState::Arrived => Some(Happened::Arrived),
            GroupState::Stuck(why) => Some(Happened::Stuck(why)),
            _ => None,
        };
        if let Some(happened) = happened.filter(|_| group.state != before) {
            events.push(Event { entity: id, happened });
        }
        *world.get_mut::<Group>(id).unwrap() = group;
    }
}

/// What does not change while the groups are led.
pub(super) struct Scene<'a> {
    pub bodies: &'a [Body],
    pub ground: &'a dyn Ground,
    pub seconds: f64,
    pub edge: Option<&'a Edge<'a>>,
}

/// The goal of a group on the ground, and how far its middle stays away from that.
fn goal_of(places: &Places, id: Entity, group: &Group, who: &[&Member]) -> (Option<(Vec3, f32)>, Option<Side>) {
    let same = group.memory.order.is_some_and(|order| Some(order.goal) == group.goal);
    let mut side = group.memory.side.filter(|_| same);
    let goal = match group.goal {
        Some(Goal::Point(point)) => places.point(point, who[0].walker.memory.flat).map(|at| (at, 0.)),
        // Nobody in it can show the way to itself.
        Some(Goal::Entity(entity)) if entity != id && !who.iter().any(|member| member.entity == entity) => {
            let middle = who.iter().fold(Vec3::ZERO, |all, member| all + member.at) / who.len() as f64;
            places.entity(entity, middle, &mut side)
        }
        _ => None,
    };
    (goal, side)
}

/// The way of a group, and how far it is to each of its stops.
struct Way {
    points: Vec<Vec3>,
    far: Vec<f64>,
}

impl Way {
    fn new(stops: &[Stop]) -> Self {
        let points: Vec<Vec3> = stops.iter().map(|stop| stop.at).collect();
        let mut far = Vec::with_capacity(points.len());
        let mut all = 0.;
        for (i, point) in points.iter().enumerate() {
            all += if i > 0 { flat(points[i - 1]).distance_to(flat(*point)) } else { 0. };
            far.push(all);
        }
        Self { points, far }
    }
    fn length(&self) -> f64 {
        self.far.last().copied().unwrap_or(0.)
    }
    /// The place so far along the way, or its end.
    fn at(&self, along: f64) -> Vec3 {
        let next = self.far.partition_point(|far| *far <= along);
        let (Some(from), Some(to)) = (next.checked_sub(1), self.points.get(next)) else {
            return if next == 0 { self.points[0] } else { self.points[self.points.len() - 1] };
        };
        self.points[from].lerp(*to, (along - self.far[from]) / (self.far[next] - self.far[from]))
    }
    /// Where it leads to there, with length 1. Around a corner it turns slowly, over so many metres.
    fn look(&self, along: f64, over: f64) -> Vec2 {
        let (from, to) = ((along - over).max(0.), (along + over).min(self.length()));
        let way = flat(self.at(to)) - flat(self.at(from));
        if way.length() > 0.01 {
            return way.normalized();
        }
        let legs = self.points.windows(2).rev().map(|leg| flat(leg[1]) - flat(leg[0]));
        legs.into_iter().find(|leg| leg.length() > 0.01).map_or(Vec2::ZERO, Vec2::normalized)
    }
    /// How far along the place nearest to a point is, between two others.
    fn nearest(&self, point: Vec3, from: f64, to: f64) -> f64 {
        let mut best = (f64::INFINITY, from);
        for (i, leg) in self.points.windows(2).enumerate() {
            if self.far[i + 1] < from || self.far[i] > to {
                continue;
            }
            let (start, way) = (flat(leg[0]), flat(leg[1]) - flat(leg[0]));
            let long = way.length();
            let on = if long > 0. { (flat(point) - start).dot(way) / long } else { 0. };
            let along = (self.far[i] + on.clamp(0., long)).clamp(from, to);
            let off = flat(self.at(along)).distance_to(flat(point));
            if off < best.0 {
                best = (off, along);
            }
        }
        best.1
    }
}

/// A group on its way to a narrow place, as a rectangle on the map.
struct Front {
    id: Entity,
    turn: bool,
    /// Both ends of the narrow place, and how far the front is from the first and how far behind it the last ones are.
    ends: [Vec2; 2],
    left: f64,
    through: f64,
    middle: Vec2,
    look: Vec2,
    /// Where it leads to in the narrow place.
    into: Vec2,
    half: [f64; 2],
}

impl Front {
    fn new(id: Entity, group: &Group, radius: f32) -> Option<Self> {
        let memory = &group.memory;
        let narrow = memory.narrow.filter(|_| !memory.placing && memory.columns > 0)?.map(f64::from);
        let (way, gap) = (Way::new(&memory.stops), f64::from(group.gap_for(radius)));
        let rows = memory.count.div_ceil(memory.columns);
        let half = [memory.columns, rows].map(|count| (f64::from(count) - 1.) / 2. * gap + f64::from(radius));
        let along = f64::from(memory.along);
        Some(Self {
            id,
            turn: memory.turn && memory.waits < WAITS,
            ends: narrow.map(|end| flat(way.at(end))),
            left: narrow[0] - along - half[1],
            through: f64::from(memory.rear) - narrow[0],
            middle: flat(way.at(along)),
            look: way.look(along, LEG),
            into: way.look((narrow[0] + narrow[1]) / 2., LOOK),
            half,
        })
    }

    /// How far the front may still go, because others are first. Of two groups that come to the same place, that is
    /// the one that is in it, then the one that is nearer.
    /// And how far it should go to the right meanwhile, or to the left, to leave the way to who comes out.
    fn hold(&self, all: &[Self], world: &World) -> (f64, f64) {
        let rank = |front: &Self| (Reverse(front.turn), Number(front.left), front.id);
        let (mut hold, mut aside) = (f64::INFINITY, 0.);
        for other in all.iter().filter(|other| other.id != self.id) {
            let far = |a: usize, b: usize| self.ends[a].distance_to(other.ends[b]);
            let same = self.into.dot(other.into) > 0.;
            if far(0, 0).min(far(1, 1)).min(far(0, 1)).min(far(1, 0)) > HOLD || self.turn {
                continue;
            }
            // It may have got its turn just now.
            let turn = other.turn
                || world
                    .get::<Group>(other.id)
                    .is_some_and(|now| now.memory.turn && !other.turn && now.memory.waits < WAITS);
            if turn && !(same && other.through > HOLD) {
                hold = hold.min((self.left - HOLD).max(0.));
                if !same && self.left < HOLD * 3. {
                    // To the side where it is already. Two who come straight keep to the right.
                    let off = self.middle - self.ends[0];
                    let off = (off - self.into * off.dot(self.into)).dot(right(self.look));
                    aside = (self.half[0] + ASIDE).copysign(if off < -1. { -1. } else { 1. });
                }
            }
            if rank(other) < rank(self) && self.is_behind(other) {
                hold = 0.;
            }
        }
        (hold, aside)
    }

    /// Whether it would walk into the other one.
    fn is_behind(&self, other: &Self) -> bool {
        let way = other.middle - (self.middle + self.look * (HOLD / 2.));
        if (other.middle - self.middle).dot(self.look) <= 0. {
            return false;
        }
        let axes = [self.look, right(self.look), other.look, right(other.look)];
        axes.into_iter().all(|axis| {
            let wide = |front: &Self| {
                right(front.look).dot(axis).abs() * front.half[0] + front.look.dot(axis).abs() * front.half[1]
            };
            way.dot(axis).abs() < wide(self) + wide(other)
        })
    }
}

/// A group and its members for one tick.
struct Band<'a> {
    id: Entity,
    members: &'a mut [Member],
    scene: &'a Scene<'a>,
    who: Vec<usize>,
    is_map: bool,
    /// How far it may go because of other groups.
    hold: f64,
    aside: f64,
}

impl Band<'_> {
    fn step(&mut self, group: &mut Group, goal: Option<(Vec3, f32)>, work: &mut u32, most: u32) {
        group.members = self.who.len() as u32;
        let (Some(order), Some((goal, room))) = (group.order(), goal) else {
            let gone = group.goal.is_some();
            group.state = if gone { GroupState::Stuck(Stuck::GoalGone) } else { GroupState::Idle };
            (group.there, group.memory.order) = (0, None);
            return self.rest();
        };
        let id = Goal::Entity(self.id);
        for i in &self.who {
            let memory = &mut self.members[*i].walker.memory;
            if memory.goal != Some(id) || memory.round != group.memory.round {
                (memory.number, memory.place, memory.round) = (0, None, group.memory.round);
            }
        }
        let memory = &mut group.memory;
        let is_new = memory.order != Some(order);
        // Somebody whom it follows can go a little before that matters, and more if it is far away.
        let slack = match order.goal {
            Goal::Entity(_) => 0.5 + flat(self.middle()).distance_to(flat(goal)) * 0.1,
            Goal::Point(_) => 0.,
        };
        let moved = memory.planned.distance_to(goal) > slack;
        let stale = memory.version != self.scene.ground.version();
        // Who stands there already goes on standing while something is built elsewhere.
        let again = is_new || moved || stale && (!memory.placing || memory.near.is_some() || self.lost_a_place());
        if again {
            // One of them in each tick, or nobody would ever get anywhere.
            if *work >= most && *work > 0 {
                if is_new {
                    self.rest();
                    group.state = GroupState::Moving;
                    return;
                }
            } else if !self.plan(group, goal, is_new || moved && group.memory.placing, work) {
                group.state = GroupState::Stuck(Stuck::NoPath(NoPath::NoStart));
                group.memory.order = None;
                return self.rest();
            } else {
                group.memory.order = Some(order);
            }
        } else {
            memory.version = self.scene.ground.version();
        }
        self.walk(group, room);
    }

    fn rest(&mut self) {
        for i in &self.who {
            let (to, face) = (self.members[*i].at, Vec2::ZERO);
            self.members[*i].lead = Some(Lead {
                to,
                clear: None,
                march: None,
                left: 0.,
                speed: 0.,
                face,
                gap: 0.,
                full: false,
                part: Part::Rests,
            });
        }
    }

    fn radius(&self) -> f32 {
        self.who.iter().map(|i| self.members[*i].walker.radius).fold(0., f32::max)
    }

    fn middle(&self) -> Vec3 {
        let all = self.who.iter().fold(Vec3::ZERO, |all, i| all + self.members[*i].at);
        let middle = all / self.who.len() as f64;
        let far = |i: &usize| flat(self.members[*i].at).distance_squared_to(flat(middle));
        let nearest = self.who.iter().copied().min_by(|a, b| far(a).total_cmp(&far(b)));
        // That of somebody, because between two houses there is no ground.
        nearest.map_or(middle, |i| self.members[i].at)
    }

    /// Something was built where somebody is to stand.
    fn lost_a_place(&self) -> bool {
        self.who
            .iter()
            .filter_map(|i| self.members[*i].walker.memory.place)
            .any(|place| self.scene.ground.nearest(place).is_none_or(|near| flat(near).distance_to(flat(place)) > 0.3))
    }

    /// Those from whom the way can begin: from somebody else if the one in the middle stands on a roof or in a cage.
    fn starts(&self, middle: Vec3) -> Vec<Vec3> {
        let mut all: Vec<Vec3> = self.who.iter().map(|i| self.members[*i].at).collect();
        all.sort_by(|a, b| a.distance_squared_to(middle).total_cmp(&b.distance_squared_to(middle)));
        let mut some: Vec<Vec3> =
            [1, all.len() / 2, all.len() - 1].iter().filter_map(|i| all.get(*i)).copied().collect();
        some.dedup();
        some
    }

    /// Find the way of the group. `false` if there is no ground below it.
    fn plan(&mut self, group: &mut Group, goal: Vec3, anew: bool, work: &mut u32) -> bool {
        let (ground, memory) = (self.scene.ground, &mut group.memory);
        let here = self.middle();
        let mut from = here;
        if !anew && !memory.placing && !memory.stops.is_empty() {
            from = Way::new(&memory.stops).at(f64::from(memory.along));
        }
        let costs = self.members[self.who[0]].walker.costs.clone();
        let (radius, starts) = (self.radius(), self.starts(here));
        let is_entity = matches!(group.goal, Some(Goal::Entity(_)));
        let mut find = |from: Vec3| match ground.find_path(from, goal, radius, &costs, work) {
            Ok(path) => Some((path, None)),
            Err(why) => {
                let edge = if ground.is_streamed() { ground.frontier(from, goal, why, &costs, work) } else { None };
                if let Some(path) = edge {
                    return Some((path, Some(NoPath::Unloaded)));
                }
                // Whoever is sent into a house or a rock means its edge.
                let path = ground.find_nearest(from, goal, radius, &costs, work)?;
                let end = path.stops.last().map_or(from, |stop| stop.at);
                let beside = is_entity
                    && why == NoPath::NoGoal
                    && flat(end).distance_to(flat(goal)) < BESIDE + f64::from(radius);
                Some((path, (!beside).then_some(why)))
            }
        };
        let mut found = find(from);
        let others = std::iter::once(here).filter(|here| *here != from).chain(starts);
        for other in others {
            let is_cut_off = |why: &NoPath| matches!(why, NoPath::Islands | NoPath::TooNarrow);
            if found.as_ref().is_some_and(|(_, why)| !why.as_ref().is_some_and(is_cut_off)) {
                break;
            }
            let next = find(other);
            if found.is_none() || next.as_ref().is_some_and(|(_, why)| why.is_none()) {
                found = next;
            }
        }
        let Some((path, near)) = found else { return false };
        memory.near = near;
        (memory.planned, memory.version, memory.along) = (goal, ground.version(), 0.);
        memory.stops = self.over_hills(path.stops);
        (memory.looked, memory.narrow, memory.turn, memory.rear) = (0., None, false, 0.);
        if anew || memory.placing {
            (memory.waits, memory.behind) = (0., f32::INFINITY);
            (memory.count, memory.placing) = (0, false);
            memory.round = memory.round.wrapping_add(1);
            group.there = 0;
            group.state = GroupState::Moving;
            for i in &self.who {
                let own = &mut self.members[*i].walker.memory;
                (own.number, own.place, own.round) = (0, None, memory.round);
            }
        }
        true
    }

    /// Between two stops of a way the ground goes up and down.
    fn over_hills(&self, stops: Vec<Stop>) -> Vec<Stop> {
        if self.scene.ground.is_flat() || stops.iter().any(|stop| stop.link.is_some()) {
            return stops;
        }
        let mut all: Vec<Stop> = Vec::with_capacity(stops.len());
        for stop in stops {
            let Some(from) = all.last().map(|stop| stop.at) else {
                all.push(stop);
                continue;
            };
            let legs = (flat(from).distance_to(flat(stop.at)) / LEG).ceil() as usize;
            let (mut at, mut rise) = (from, f32::NAN);
            for i in 1..legs {
                let mut to = from.lerp(stop.at, i as f64 / legs as f64);
                to.y = at.y;
                let next = self.scene.ground.walk_to(at, to, self.radius());
                if (next.y - at.y - rise).abs() > 0.05 && at != from {
                    all.push(Stop { at, link: None });
                }
                (rise, at) = (next.y - at.y, next);
            }
            if at != from {
                all.push(Stop { at, link: None });
            }
            all.push(stop);
        }
        all
    }

    fn walk(&mut self, group: &mut Group, room: f32) {
        let gap = f64::from(group.gap_for(self.radius()));
        let way = Way::new(&group.memory.stops);
        let slowest = self.who.iter().map(|i| self.members[*i].walker.speed).filter(|speed| *speed > 0.);
        let told = group.speed.filter(|speed| speed.is_finite()).map(|speed| speed.max(0.));
        let pace = f64::from(told.unwrap_or_else(|| slowest.fold(f32::INFINITY, f32::min)));
        let pace = if pace.is_finite() { pace } else { 0. };
        if !group.memory.placing {
            let n = self.who.len();
            let wide = group.columns(n, gap as f32);
            let deep = n.div_ceil(wide);
            let extent = Vec2::new(wide as f32, deep as f32).length() * gap / 2. + 2.;
            let links = group.memory.stops.iter().any(|stop| stop.link.is_some());
            if links || way.length() - f64::from(group.memory.along) <= extent {
                self.place(group, &way, gap, room);
            } else {
                // A wide front is for the end. On the way it would only be broken by each house.
                let columns = wide.min(usual(n));
                self.number(&mut group.memory, &way, columns);
                return self.march(&mut group.memory, &way, gap, pace);
            }
        }
        self.join(group, gap);
        self.arrive(group, pace, gap);
    }

    /// Give those who are new a place in a row: to all if the group is new, or so small by now that it has holes.
    fn number(&mut self, memory: &mut GroupMemory, way: &Way, columns: usize) {
        let n = self.who.len() as u32;
        if memory.count > 0 && n * 4 >= memory.count * 3 && memory.columns > 0 {
            let mut used = BTreeSet::new();
            for i in &self.who {
                // Somebody who was away for a while can have one that was given to another.
                let own = &mut self.members[*i].walker.memory.number;
                if !used.insert(*own) {
                    *own = 0;
                }
            }
            let mut free = (1..).filter(|number| !used.contains(number));
            for i in &self.who {
                let own = &mut self.members[*i].walker.memory.number;
                if *own == 0 {
                    *own = free.next().unwrap();
                    memory.count = memory.count.max(*own);
                }
            }
            return;
        }
        (memory.count, memory.columns, memory.round) = (n, columns as u32, memory.round.wrapping_add(1));
        let look = way.look(f64::from(memory.along), LEG);
        let rows = vec![columns; (n as usize).div_ceil(columns)];
        for (number, i) in self.in_rows(look, &rows).into_iter().flatten().enumerate() {
            let own = &mut self.members[i].walker.memory;
            (own.number, own.round) = (number as u32 + 1, memory.round);
        }
    }

    /// Who stands in which row, from left to right: first by rank, then as they stand now, so that nobody has to cross.
    fn in_rows(&self, look: Vec2, rows: &[usize]) -> Vec<Vec<usize>> {
        let mut all = self.who.clone();
        let at = |i: usize| flat(self.members[i].at);
        let front = |i: usize| (self.members[i].walker.rank, Reverse(Number(at(i).dot(look))));
        all.sort_by_key(|i| front(*i));
        let mut all = all.into_iter();
        let mut rows: Vec<Vec<usize>> = rows.iter().map(|count| all.by_ref().take(*count).collect()).collect();
        for row in &mut rows {
            row.sort_by(|a, b| at(*a).dot(right(look)).total_cmp(&at(*b).dot(right(look))));
        }
        rows.push(all.collect());
        rows
    }

    /// Everybody goes along the way in their row. Where there is less room, a row becomes several shorter ones.
    fn march(&mut self, memory: &mut GroupMemory, way: &Way, gap: f64, pace: f64) {
        let (columns, count) = (memory.columns as usize, memory.count as usize);
        let radius = self.radius();
        // So near they can still walk side by side.
        let close = (f64::from(radius) * 2.2).min(gap).max(0.01);
        let rows = count.div_ceil(columns);
        let step = (self.aside - f64::from(memory.aside)).clamp(-1., 1.) * pace * self.scene.seconds;
        memory.aside = (f64::from(memory.aside) + step) as f32;
        let aside = f64::from(memory.aside);
        let mut along = f64::from(memory.along) + (rows as f64 - 1.) / 2. * gap;
        // For each number where it should be, how far along, and the direction there.
        let mut spots = Vec::with_capacity(count);
        for row in 0..rows {
            let n = columns.min(count - row * columns);
            let half = (n as f64 - 1.) / 2. * gap;
            let look = |along: f64| way.look(along, LEG.max(half * 0.5));
            let (mut left, mut right) = self.room(way, along, look(along), half + aside.abs(), gap);
            let files = ((left.1 + right.1) / close).floor().min(n as f64 - 1.) as usize + 1;
            let lines = n.div_ceil(files);
            let files = n.div_ceil(lines);
            let first = spots.len();
            spots.resize(first + n, (Vec3::ZERO, 0., Vec2::ZERO));
            for line in 0..lines {
                let look = look(along);
                if line > 0 {
                    (left, right) = self.room(way, along, look, half + aside.abs(), gap);
                }
                let middle = self.before(way, along, look);
                let room = left.1 + right.1;
                let step = if files > 1 { (room / (files as f64 - 1.)).min(gap) } else { 0. };
                let wide = step * (files as f64 - 1.) / 2.;
                let shift = aside.clamp((wide - left.1).min(right.1 - wide), (right.1 - wide).max(wide - left.1));
                for file in 0..files {
                    let Some(spot) = spots.get_mut(first + file * lines + line) else { continue };
                    let x = shift + step * file as f64 - wide;
                    let side = if x < 0. { left } else { right };
                    let part = if side.1 > 0. { (x.abs() / side.1).min(1.) } else { 0. };
                    *spot = (middle.lerp(side.0, part), along, look);
                }
                along -= if line + 1 < lines { close } else { gap };
            }
        }
        let end = way.length();
        self.look_ahead(memory, way, (rows, columns, gap, close));
        let last = along;
        let mut behind = Vec::with_capacity(self.who.len());
        for i in self.who.clone() {
            let member = &self.members[i];
            let (to, along, look) = spots[member.walker.memory.number as usize - 1];
            let (at, speed) = (member.at, f64::from(member.walker.speed));
            let off = flat(to) - flat(at);
            let mut lead = Lead {
                to,
                clear: None,
                march: None,
                left: (end - along).max(0.),
                speed,
                face: Vec2::ZERO,
                gap,
                full: false,
                part: Part::Marches,
            };
            if self.scene.ground.is_clear(at, to, member.walker.radius) {
                let ahead = off.dot(look);
                behind.push(ahead.max(0.));
                let mut wish = look * f64::from(memory.speed) + off / SOON;
                // Nobody walks back to wait for the others. Who is ahead strolls on, and far ahead it stands.
                let least = pace * 0.3 * (1. + ahead / (gap * 4.)).clamp(0., 1.);
                let forward = wish.dot(look);
                if forward < least {
                    wish += look * (least - forward);
                }
                (lead.clear, lead.march) = (Some(to), Some(wish.limit_length(speed)));
            } else {
                // Nobody waits for who cannot follow at all.
                if !matches!(member.walker.state, WalkerState::Stuck(Stuck::NoPath(_))) {
                    behind.push(off.length());
                }
                // Along the way of the group to the next place that it can see.
                let near = way.nearest(at, (along - gap * 40.).max(0.), along.clamp(0., end));
                let last = along.clamp(0., end);
                let corner = way.far.iter().copied().find(|far| *far > near + 0.05).unwrap_or(last);
                let seen = [near + LEG * 2., near + LEG, near + LEG / 2., corner, near].map(|along| along.min(last));
                let clear = |along: &f64| self.scene.ground.is_clear(at, way.at(*along), member.walker.radius);
                let seen = seen.into_iter().find(clear).map(|along| (along, flat(way.at(along)) - flat(at)));
                // Somebody at a corner who sees nothing but its own feet looks for a way.
                if let Some((along, off)) = seen.filter(|(_, off)| off.length() > 0.3) {
                    (lead.clear, lead.march) = (Some(way.at(along)), Some(off.normalized() * speed));
                    lead.left = end - along;
                }
            }
            self.members[i].lead = Some(lead);
        }
        // Wait for who is behind, but not for the last ones, who may come from far away.
        behind.sort_by(f64::total_cmp);
        if behind.is_empty() {
            behind.push(0.);
        }
        let [late, last_ones] = [OF_TEN, OF_TEN + 1].map(|of_ten| behind[most_of(behind.len(), of_ten)]);
        let part = |late: f64| (1.2 - (late - gap).max(0.) / (gap * 4.)).clamp(0., 1.);
        let mut part = part(late).min(part(last_ones).max(0.6));
        if part > 0.3 || late < f64::from(memory.behind) - 0.25 {
            (memory.waits, memory.behind) = (0., late as f32);
        } else {
            memory.waits += self.scene.seconds as f32;
            if memory.waits > WAITS {
                part = part.max(0.3);
            }
        }
        memory.rear = (last - late) as f32;
        if memory.narrow.is_some_and(|[_, end]| memory.rear > end + gap as f32) {
            (memory.narrow, memory.turn) = (None, false);
        }
        part = part.min(self.hold * 1.5 / pace.max(0.01));
        let change = pace * part - f64::from(memory.speed);
        memory.speed += change.clamp(-pace * 4. * self.scene.seconds, pace * 2. * self.scene.seconds) as f32;
        memory.along = (f64::from(memory.along) + f64::from(memory.speed) * self.scene.seconds).min(end) as f32;
    }

    /// Look for the next place through which only a part of a row fits.
    fn look_ahead(&self, memory: &mut GroupMemory, way: &Way, (rows, columns, gap, close): (usize, usize, f64, f64)) {
        let front = f64::from(memory.along) + rows as f64 / 2. * gap;
        for _ in 0..4 {
            let along = f64::from(memory.looked) + LOOK;
            let known = memory.narrow.is_some_and(|[_, end]| along > f64::from(end) + LOOK * 2.);
            if along > (front + AHEAD).min(way.length()) || known {
                return;
            }
            memory.looked = along as f32;
            let half = (columns as f64 - 1.) / 2. * gap;
            let (left, right) = self.room(way, along, way.look(along, LEG), half, gap);
            let files = ((left.1 + right.1) / close).floor().min(columns as f64) as usize + 1;
            if files * 2 <= columns {
                let from = memory.narrow.map_or(along as f32, |[from, _]| from);
                memory.narrow = Some([from, along as f32]);
            }
        }
    }

    /// The middle of a row. Behind the start of the way it is as if it had come from there.
    fn before(&self, way: &Way, along: f64, look: Vec2) -> Vec3 {
        let at = way.at(along);
        if along >= 0. { at } else { self.scene.ground.walk_to(at, at + space(look * along), self.radius()) }
    }

    /// How far a row can spread to the left and to the right of the way: the last places, and how far away they are.
    /// It looks no farther than it must to have room for so much on both sides together.
    fn room(&self, way: &Way, along: f64, look: Vec2, half: f64, gap: f64) -> ((Vec3, f64), (Vec3, f64)) {
        let (middle, radius) = (self.before(way, along, look), self.radius());
        let side = |far: f64| {
            let end = self.scene.ground.walk_to(middle, middle + space(right(look) * far), radius);
            (end, flat(end).distance_to(flat(middle)))
        };
        let half = half.max(gap * 0.1);
        let (mut left, mut right) = (side(-half), side(half));
        let (no_left, no_right) = (left.1 < half * 0.99, right.1 < half * 0.99);
        if no_left && !no_right {
            right = side(half * 2. - left.1);
        } else if no_right && !no_left {
            left = side(right.1 - half * 2.);
        }
        (left, right)
    }

    /// Who stands or will stand somewhere, and does not belong to the group.
    fn others(&self) -> Vec<(Vec2, f64)> {
        let mut walkers = vec![None; self.scene.bodies.len()];
        for (i, member) in self.members.iter().enumerate() {
            walkers[member.body] = Some(i);
        }
        let ours: BTreeSet<usize> = self.who.iter().map(|i| self.members[*i].body).collect();
        let stands = |(i, body): (usize, &Body)| {
            let at = match walkers[i].map(|i| &self.members[i].walker) {
                _ if ours.contains(&i) => return None,
                // It goes away from there just now.
                Some(walker) if walker.goal.is_some() && walker.goal != walker.memory.goal => return None,
                Some(walker) if walker.memory.place.is_some() => walker.memory.place?,
                Some(walker) if matches!(walker.state, WalkerState::Moving | WalkerState::Planning) => return None,
                Some(_) => body.at,
                None if body.velocity.length() > 0.2 => return None,
                None => body.at,
            };
            Some((flat(at), f64::from(body.radius)))
        };
        self.scene.bodies.iter().enumerate().filter_map(stands).collect()
    }

    fn block(&self, group: &Group, count: usize, gap: f64) -> Block {
        let goal = group.memory.stops.last().map_or(group.memory.planned, |stop| stop.at);
        let columns = group.columns(count, gap as f32);
        Block { goal, look: group.memory.look, columns, gap: gap as f32, radius: self.radius() }
    }

    /// Everybody gets a place around the goal.
    fn place(&mut self, group: &mut Group, way: &Way, gap: f64, room: f32) {
        let n = self.who.len();
        let facing =
            group.order().and_then(|order| order.facing).map(|way| if self.is_map { from_map(way) } else { way });
        let mut look = facing.map_or(Vec2::ZERO, |way| flat(way).normalized());
        if look == Vec2::ZERO && group.memory.side.is_some() {
            // To the wall of a house, also if the way comes along it.
            let wall = flat(group.memory.planned) - flat(way.at(way.length()));
            look = if wall.length() > 0.1 { wall.normalized() } else { look };
        }
        if look == Vec2::ZERO {
            look = way.look(way.length(), LEG * 2.);
        }
        if look == Vec2::ZERO {
            look = if group.memory.look == Vec2::ZERO { Vec2::new(0., 1.) } else { group.memory.look };
        }
        group.memory.look = look;
        let mut block = self.block(group, n, gap);
        if matches!(group.goal, Some(Goal::Entity(_))) {
            // The front stands before it.
            let deep = n.div_ceil(block.columns) as f64 - 1.;
            let back = f64::from(room + block.radius) + deep / 2. * gap;
            block.goal = self.scene.ground.walk_to(block.goal, block.goal - space(look * back), block.radius);
        }
        let others = self.others();
        let free = |at: Vec2| {
            others.iter().all(|(other, radius)| at.distance_to(*other) > radius + f64::from(block.radius) * 1.1)
        };
        let places = block.places(self.scene.ground, n, &free);
        let rows: Vec<usize> = places.iter().map(Vec::len).collect();
        let mut places = places.into_iter().flatten();
        for i in self.in_rows(look, &rows).into_iter().flatten() {
            // Without a place it stands as near to the others as it can.
            let place = places.next().unwrap_or(block.goal);
            self.send(i, place);
        }
        (group.memory.placing, group.state) = (true, GroupState::Moving);
    }

    fn send(&mut self, i: usize, place: Vec3) {
        let walker = &mut self.members[i].walker;
        walker.memory.place = Some(place);
        (walker.memory.stalled, walker.memory.nearest) = (0., None);
        // The way to another place is none to this one.
        walker.memory.planned = Vec3::splat(f32::INFINITY);
        if !matches!(walker.state, WalkerState::Link { .. }) {
            (walker.state, walker.memory.next) = (WalkerState::Moving, 0);
            walker.memory.stops.clear();
        }
    }

    /// Places for those who come later, beside the others, who stay where they are.
    fn join(&mut self, group: &mut Group, gap: f64) {
        let new = |i: &&usize| self.members[**i].walker.memory.place.is_none();
        let new: Vec<usize> = self.who.iter().filter(new).copied().collect();
        if new.is_empty() {
            return;
        }
        group.state = GroupState::Moving;
        let taken: Vec<Vec2> = self.who.iter().filter_map(|i| self.members[*i].walker.memory.place).map(flat).collect();
        let others = self.others();
        let block = self.block(group, self.who.len(), gap);
        let free = |at: Vec2| {
            taken.iter().all(|other| at.distance_to(*other) > gap * 0.7)
                && others.iter().all(|(other, radius)| at.distance_to(*other) > radius + f64::from(block.radius) * 1.1)
        };
        let places = block.places(self.scene.ground, new.len(), &free);
        let mut places = places.into_iter().flatten();
        for i in new {
            self.send(i, places.next().unwrap_or(block.goal));
        }
    }

    /// Who does not get through to its place changes with somebody who stands on the way there, if that is shorter for
    /// both together. So a hole in the middle comes out to who waits beside the others.
    fn swap(&mut self, gap: f64) {
        for n in 0..self.who.len() {
            let i = self.who[n];
            let Walker { memory, state, rank, .. } = &self.members[i].walker;
            let (Some(place), false) = (memory.place, *state == WalkerState::Arrived) else { continue };
            if memory.stalled < FULL {
                continue;
            }
            let (at, rank) = (flat(self.members[i].at), *rank);
            let saves = |j: &usize| {
                let other = &self.members[*j];
                let to = flat(other.walker.memory.place.filter(|_| other.walker.rank == rank)?);
                let (place, stands) = (flat(place), flat(other.at));
                let now = at.distance_squared_to(place) + stands.distance_squared_to(to);
                let then = at.distance_squared_to(to) + stands.distance_squared_to(place);
                Some((Number(now - then), Reverse(*j), to))
            };
            let best = self.who.iter().filter(|j| **j != i).filter_map(saves).max_by_key(|(saves, j, _)| (*saves, *j));
            let Some((_, Reverse(j), _)) = best.filter(|(saves, ..)| saves.0 > gap * gap / 2.) else { continue };
            let other = self.members[j].walker.memory.place.unwrap_or(place);
            self.send(i, other);
            self.send(j, place);
        }
    }

    /// Everybody goes to their place, and nobody much before the others.
    fn arrive(&mut self, group: &mut Group, pace: f64, gap: f64) {
        self.swap(gap);
        let far = |i: &usize| {
            let Member { walker, at, .. } = &self.members[*i];
            let to = walker.memory.place.unwrap_or(*at);
            let rest = walker.memory.nearest.map_or(0., f64::from);
            rest.max(flat(to).distance_to(flat(*at)))
        };
        let far: Vec<f64> = self.who.iter().map(far).collect();
        let mut rest = far.clone();
        rest.sort_by(f64::total_cmp);
        let usual = rest[most_of(rest.len(), OF_TEN)];
        let (mut there, mut on_the_way) = (0, 0);
        let is_held = self.who.iter().any(|i| self.members[*i].walker.memory.stalled > FULL);
        let others = if is_held { self.others() } else { Vec::new() };
        for (i, far) in self.who.iter().zip(far) {
            let member = &mut self.members[*i];
            let to = member.walker.memory.place.unwrap_or(member.at);
            match member.walker.state {
                WalkerState::Arrived => there += 1,
                WalkerState::Stuck(Stuck::NoPath(_)) => {}
                // It goes on trying, but the others do not wait for it any longer.
                WalkerState::Stuck(Stuck::Blocked) if member.walker.memory.stalled > member.walker.patience * 2. => {}
                _ => on_the_way += 1,
            }
            // Who is nearer than most takes its time, so that they come together.
            let part = if usual > gap { (far / usual).clamp(0.4, 1.) } else { 1. };
            let speed = (pace * 1.25 * part).min(f64::from(member.walker.speed));
            let clear = self.scene.ground.is_clear(member.at, to, member.walker.radius).then_some(to);
            let full = member.walker.memory.stalled > FULL && {
                let radius = member.walker.radius;
                others.iter().any(|(at, other)| at.distance_to(flat(to)) < other + f64::from(radius) * 0.9)
            };
            let face = group.memory.look;
            member.lead = Some(Lead { to, clear, march: None, left: 0., speed, face, gap, full, part: Part::Ends });
        }
        group.there = there;
        if group.state == GroupState::Moving && on_the_way == 0 && there > 0 {
            group.state = match group.memory.near {
                Some(NoPath::Unloaded) => GroupState::Moving,
                Some(why) => GroupState::Stuck(Stuck::NoPath(why)),
                None => GroupState::Arrived,
            };
        }
    }
}

/// Of so many in order, the last one that counts.
fn most_of(count: usize, of_ten: usize) -> usize {
    (count * of_ten).div_ceil(10).max(1) - 1
}

fn space(map: Vec2) -> Vec3 {
    crate::ground(map, 0.)
}

/// A number that is never NaN.
#[derive(Clone, Copy, PartialEq)]
struct Number(f64);
impl Eq for Number {}
impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Number {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}
