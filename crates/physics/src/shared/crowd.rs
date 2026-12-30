//! Many bodies in one place. Each touches all others there, so their pairs grow with the square of their number and one
//! step takes seconds. If the game sets [`Physics::crowd_limit`], each step limits them before Rapier makes any of them.
//!
//! The **core** of a collider is the box around its shape, turned with it and half as large, or smaller if the shape fills
//! little of it. Solid things do not get so deep into each other that their cores meet, except for a few in a pile of
//! thin things. So whoever has many cores of others in its own is **crowded**: it was put there. Two crowded ones pass
//! through each other. All else still stops them: the ground, walls and whoever is not crowded. The first few of a crowd
//! stay solid as long as that does not cost too much, and so it comes apart.
//!
//! Something in a hollow thing, such as somebody in a lift, is not deep in it: only two simple shapes or two hollow ones
//! have cores for each other.
//!
//! While a crowd comes apart few cores meet, but the boxes still do by the ten thousands. So the pairs are counted too.
//! If there are too many, fewer cores are enough to be crowded in the heaps that cost the most. Whoever has no other core
//! in its own is never crowded. So a heap stays as it is, however large, and also beside a crowd elsewhere.
//!
//! All of it follows from where things are, and not from who was crowded before: a crowd does not flicker.
use super::dim::*;
use super::events::owner;
use super::extra::root;
use super::physics::{Physics, State};
use crate::common::Problem;
use agentengine_world::Entity;
use rapier::geometry::{Aabb, Collider as Solid};
use rapier::parry::partitioning::{Bvh, BvhBuildStrategy, BvhWorkspace};
use rapier::pipeline::PairFilterContext;
use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};

/// The default of [`Physics::crowd_limit`], which is off. Only this has to change for another one.
pub(super) const DEFAULT: u32 = 0;
/// The recommended limit, which [`PAIRS`] are for. Another one allows more or fewer.
const USUAL: u32 = 24;
/// Of a crowd so many stay solid for each of the others, if the step can take it.
const FIRST: u32 = 4;
/// So many pairs are always fine, and so many more for each collider that has the core of another one in its own. A pile
/// of thin rods that were put into each other at random has 8.
const PAIRS: (u32, u32) = (3000, 8);
/// Pairs of simple shapes inside of two compound ones that cost as much as a pair of bodies.
const PARTS: u32 = 8;
/// More middles than this in one cell, and somebody can be crowded. The heaps of boxes, balls and rubble have up to 8.
const FULL: u32 = 8;

/// What two crowded ones no longer do.
const AMONG: ActiveCollisionTypes = ActiveCollisionTypes::DYNAMIC_DYNAMIC
    .union(ActiveCollisionTypes::DYNAMIC_KINEMATIC)
    .union(ActiveCollisionTypes::KINEMATIC_KINEMATIC);

/// What a collider notices as long as it is not crowded. A sensor notices whatever moves. Scenery does not enter scenery.
pub(super) fn notices(sensor: bool, walks: bool) -> ActiveCollisionTypes {
    if sensor || walks {
        ActiveCollisionTypes::all() & !ActiveCollisionTypes::FIXED_FIXED
    } else {
        ActiveCollisionTypes::default()
    }
}
pub(super) fn is_crowded(solid: &Solid) -> bool {
    !solid.active_collision_types().contains(ActiveCollisionTypes::DYNAMIC_DYNAMIC)
}

/// A collider that moves.
struct One {
    solid: ColliderHandle,
    body: RigidBodyHandle,
    awake: bool,
    /// Kinematic and no character. Two of them do not notice each other, so they are no pair.
    still: bool,
    /// Something can be in it without being in what it is made of.
    hollow: bool,
    /// Simple shapes in it.
    parts: u32,
    /// Of the box around it, and half of its longest side.
    middle: Vector,
    long: f32,
}
/// Its box in the world: half of each side, and of the upright box around it.
struct Turned {
    sides: Sides,
    around: Vector,
    /// How large its core is as a part of this box.
    core: f32,
    /// Half of its longest and its shortest side.
    ends: [f32; 2],
    groups: InteractionGroups,
}

impl One {
    fn new(state: &State, solid: ColliderHandle, awake: bool) -> Option<Self> {
        let seen = state.colliders.get(solid)?;
        let bounds = seen.shape().compute_local_aabb();
        let (middle, long) = (*seen.position() * bounds.center(), bounds.half_extents().max_element());
        let parts = seen.shape().as_compound().map_or(1, |all| all.shapes().len() as u32);
        let body = seen.parent()?;
        let still = state.bodies.get(body)?.is_kinematic() && !state.walks(seen);
        let hollow = !seen.shape().is_convex();
        let fits = middle.is_finite() && long.is_finite() && long > 0.;
        fits.then_some(Self { solid, body, awake, still, hollow, parts, middle, long })
    }
    fn turned(&self, state: &State) -> Turned {
        let solid = &state.colliders[self.solid];
        let turn = solid.position().rotation;
        let half = solid.shape().compute_local_aabb().half_extents();
        // A plate that lies askew in its own box, or a cup, fills little of it. Then the core is no thicker than the plate,
        // so those in a stack are not deep in each other. Balls, capsules and cylinders fill more than half of theirs.
        let room = sides(half).iter().map(|side| 2. * side.length()).product::<f32>();
        let fill = solid.volume() / room;
        // Some meshes have no volume.
        let core = if fill > 0. { fill.min(0.5) } else { 0. };
        let mut sides = sides(half).map(|side| turn * side);
        // Two rods mostly pass each other between their long sides, so ask there first.
        sides.sort_by(|a, b| b.length_squared().total_cmp(&a.length_squared()));
        let around = sides.iter().map(|side| side.abs()).sum();
        Turned { around, sides, core, ends: [half.max_element(), half.min_element()], groups: solid.collision_groups() }
    }
}

/// Whether two boxes meet that are so far apart, or parts of them that are so large.
fn meet(way: Vector, (a, large): (&Turned, f32), (b, large_b): (&Turned, f32)) -> bool {
    if (way.abs() - a.around * large - b.around * large_b).max_element() > 0. {
        return false;
    }
    let (a, b) = (&a.sides.map(|side| side * large), &b.sides.map(|side| side * large_b));
    let apart = |axis: Vector| way.dot(axis).abs() > a.iter().chain(b).map(|side| side.dot(axis).abs()).sum();
    !(between(a, b).any(apart) || a.iter().chain(b).any(|side| apart(*side)))
}

/// What lies in one cell of a grid.
#[derive(Clone, Copy, Default)]
struct Cell {
    /// 0 is an empty place.
    key: u64,
    count: u32,
    parts: u32,
    /// Whether any of them notices the others.
    lively: bool,
}
impl Cell {
    fn add(&mut self, other: Self) {
        self.count += other.count;
        self.parts += other.parts;
        self.lively |= other.lively;
    }
}

type Cells = HashSet<u64, BuildHasherDefault<Mixed>>;
/// The keys of cells are mixed already.
#[derive(Default)]
struct Mixed(u64);
impl Hasher for Mixed {
    fn write(&mut self, _: &[u8]) {}
    fn write_u64(&mut self, key: u64) {
        // The lowest bit is always set.
        self.0 = key.rotate_right(1);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// Cheap, for each step of each game: those who can be crowded, and all that can touch them. Counts the middles in the
/// cells of a grid. Things of another size have another grid, with cells between once and one and a half times as large as
/// they are.
fn full(all: &[One], limit: u32) -> Vec<usize> {
    let full = FULL.min(limit);
    let most = most_pairs(0, limit);
    // Even if all of them touch each other.
    let costly = |count: u64, parts: u64| (count * count + parts * parts / u64::from(PARTS)) / 2 > most;
    let (count, parts) = (all.len(), all.iter().map(|one| u64::from(one.parts)).sum());
    if count <= full as usize && !costly(count as u64, parts) {
        return Vec::new();
    }
    let mut table = vec![Cell::default(); (2 * all.len()).next_power_of_two()];
    let mask = table.len() - 1;
    let find = |table: &[Cell], key: u64| {
        let mut at = (key >> 20) as usize & mask;
        while table[at].key != 0 && table[at].key != key {
            at = (at + 1) & mask;
        }
        at
    };
    // Two for each doubling.
    let level = |one: &One| {
        let bits = one.long.to_bits();
        2 * (bits >> 23) + u32::from(bits & 0x7F_FFFF >= 0x35_04F3)
    };
    let place = |one: &One, level: u32| {
        // `long` is half of the size.
        let edge = f32::from_bits((level / 2 + 1).min(254) << 23) * [1.5, 2.][level as usize % 2];
        // Games put things at whole and half numbers, and with a seventh no border is there.
        (one.middle / edge).to_array().map(|x| (x - 1. / 7.).floor() as i32)
    };
    let key = |place: &[i32], level: u32| {
        let mix = |key: u64, next: u32| (key.rotate_left(23) ^ u64::from(next)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let key = place.iter().fold(mix(0, level), |key, x| mix(key, *x as u32));
        (key ^ (key >> 31)) | 1
    };
    let is_full = |cell: Cell| {
        cell.lively && (cell.count > full || (cell.count > 1 && costly(cell.count.into(), cell.parts.into())))
    };
    let mut levels = Vec::new();
    let mut any = false;
    for one in all {
        let level = level(one);
        if levels.last() != Some(&level) && !levels.contains(&level) {
            levels.push(level);
        }
        let key = key(&place(one, level), level);
        let at = find(&table, key);
        table[at].add(Cell { key, count: 1, parts: one.parts, lively: !one.still });
        table[at].key = key;
        any |= is_full(table[at]);
    }
    if !any && levels.len() == 1 {
        return Vec::new();
    }
    // Also with those that are larger. A crowd that sleeps costs nothing as long as nobody comes to it.
    let (mut seen, mut near_full) = (Cells::default(), Cells::default());
    for one in all.iter().filter(|one| one.awake) {
        let own = level(one);
        let (mut near, mut larger) = (Cell::default(), Cell::default());
        for &level in levels.iter().filter(|level| **level >= own) {
            let cell = table[find(&table, key(&place(one, level), level))];
            // Up to twice as large is alike.
            if level < own + 3 {
                near.add(cell);
            }
            larger.add(cell);
        }
        if !is_full(near) && !(larger.lively && larger.count > 2 * full) {
            continue;
        }
        for &level in levels.iter().filter(|level| **level >= own) {
            let place = place(one, level);
            if seen.insert(key(&place, level)) {
                // This cell and all beside it.
                for number in 0..3_i32.pow(place.len() as u32) {
                    let mut number = number;
                    let beside = place.map(|x| {
                        let step = number % 3 - 1;
                        number /= 3;
                        x.wrapping_add(step)
                    });
                    near_full.insert(key(&beside, level));
                }
            }
        }
    }
    if seen.is_empty() {
        return Vec::new();
    }
    let is_near = |one: &One| {
        let own = level(one);
        levels.iter().any(|&level| level >= own && near_full.contains(&key(&place(one, level), level)))
    };
    (0..all.len()).filter(|&i| is_near(&all[i])).collect()
}

/// The most that all pairs of a step may cost, if so many have the core of another one in their own.
fn most_pairs(deep: u64, limit: u32) -> u64 {
    (u64::from(PAIRS.0) + u64::from(PAIRS.1) * deep) * u64::from(limit) / u64::from(USUAL)
}

/// Those of a crowd that need no look at each pair of them, which would grow with the square: they are in the last place,
/// see [`crowded`]. In cells so small that the cores of all in one surely meet, that is whoever comes after the first ones
/// and has more than `last` others.
fn sunk(state: &State, all: &[&One], boxes: &[Turned], last: u32) -> Vec<bool> {
    let mut cells: Vec<_> = (0..all.len())
        .filter_map(|i| {
            let (one, Turned { ends: [long, short], core, groups, .. }) = (all[i], &boxes[i]);
            let apart = state.colliders[one.solid].active_hooks().contains(ActiveHooks::FILTER_CONTACT_PAIRS);
            let alone = state.bodies[one.body].colliders().len() == 1;
            // Between these powers of two the sizes are alike.
            let [long, short] = [*long, short * 2. * core].map(|end| end.to_bits() >> 23);
            // Half of the power of two below the shorter side of the core, so no rounding.
            let edge = f32::from_bits(short.saturating_sub(1) << 23);
            let cell = (one.middle / edge).to_array().map(|x| x.floor().to_bits());
            let kind = (long, short, one.hollow, groups.memberships.bits(), groups.filter.bits());
            (alone && !apart && edge > 0. && groups.test(*groups)).then_some((kind, cell, i))
        })
        .collect();
    cells.sort_unstable();
    let mut sunk = vec![false; all.len()];
    for cell in cells.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let still = cell.iter().filter(|one| all[one.2].still).count();
        // Those before each one that notice it.
        let (mut each, mut lively) = (0, 0);
        for &(.., i) in cell {
            let (others, before) = if all[i].still { (cell.len() - still, lively) } else { (cell.len() - 1, each) };
            sunk[i] = others > last as usize && before >= FIRST as usize;
            each += 1;
            lively += usize::from(!all[i].still);
        }
    }
    sunk
}

/// Who is crowded, and what the pairs cost that are left.
fn crowded(state: &State, all: &[&One], limit: u32) -> (Vec<bool>, u64) {
    let boxes: Vec<_> = all.iter().map(|one| one.turned(state)).collect();
    // Nobody has more than all.
    let last = limit.min(all.len() as u32);
    let sunk = sunk(state, all, &boxes, last);
    // Each pair of `some` once whose upright boxes meet, or those of their cores, but for those of two sunk ones, and no list of them.
    // What cannot touch does not count.
    let each_pair = |some: &[usize], cores: bool, visit: &mut dyn FnMut(usize, usize)| {
        let size = |i: usize| if cores { boxes[i].core } else { 1. };
        let around = |i: usize| Aabb::from_half_extents(all[i].middle, boxes[i].around * size(i));
        let list = |fits: &dyn Fn(usize) -> bool| some.iter().copied().filter(|&i| fits(i)).collect::<Vec<_>>();
        let tree = |some: &[usize]| {
            Bvh::from_leaves(BvhBuildStrategy::Binned, &some.iter().map(|&i| around(i)).collect::<Vec<_>>())
        };
        let lively = list(&|i| !sunk[i] && !all[i].still);
        let still = list(&|i| !sunk[i] && all[i].still);
        let (lively_tree, still_tree) = (tree(&lively), tree(&still));
        let mut see = |i: usize, j: usize| {
            let (i, j) = (i.min(j), i.max(j));
            let (one, other) = (all[i], all[j]);
            if one.body != other.body && boxes[i].groups.test(boxes[j].groups) && !state.apart(one, other) {
                visit(i, j);
            }
        };
        lively_tree.traverse_bvtt_single_tree::<false>(&mut BvhWorkspace::default(), &mut |a, b| {
            see(lively[a as usize], lively[b as usize]);
        });
        for i in list(&|i| sunk[i] || all[i].still) {
            lively_tree.intersect_aabb(&around(i)).for_each(|a| see(i, lively[a as usize]));
            if !all[i].still {
                still_tree.intersect_aabb(&around(i)).for_each(|a| see(i, still[a as usize]));
            }
        }
    };

    // The cores of others in each, and how many of those come first.
    let mut cores = vec![(0, 0); all.len()];
    let is_last = |(near, before): (u32, u32)| near > last && before >= FIRST;
    each_pair(&(0..all.len()).collect::<Vec<_>>(), true, &mut |i, j| {
        let (one, other) = (all[i], all[j]);
        // A tub is not full of its own kind, and nothing in it is in a crowd because of the tub.
        let alike = one.hollow == other.hollow && one.long <= 2. * other.long && other.long <= 2. * one.long;
        if alike
            && !(is_last(cores[i]) && is_last(cores[j]))
            && meet(other.middle - one.middle, (&boxes[i], boxes[i].core), (&boxes[j], boxes[j].core))
        {
            cores[i].0 += 1;
            cores[j].0 += 1;
            cores[j].1 += 1;
        }
    });
    // The higher, the sooner it is crowded: first the last ones of a crowd, then the first ones, then who has fewer cores.
    let rank = |cores: (u32, u32)| if is_last(cores) { last + 2 } else { cores.0.min(last + 1) };
    let ranks: Vec<u32> =
        cores.iter().zip(&sunk).map(|(cores, sunk)| if *sunk { last + 2 } else { rank(*cores) }).collect();

    // A pair goes if both are crowded, so it goes with the lower rank of the two.
    let deep: Vec<_> = (0..all.len()).filter(|i| ranks[*i] > 0).collect();
    let most = most_pairs(deep.len() as u64, limit);
    // Nothing if the pair goes in any case, or if the two only are near each other.
    let cost = |i: usize, j: usize| {
        let (one, other) = (all[i], all[j]);
        let stays =
            ranks[i].min(ranks[j]) < last + 2 && meet(other.middle - one.middle, (&boxes[i], 1.), (&boxes[j], 1.));
        if stays { 1 + u64::from(one.parts) * u64::from(other.parts) / u64::from(PARTS) } else { 0 }
    };
    // Whoever touches is in one heap, as a tree: each knows one that is nearer to the root, and that one what all cost.
    let mut heap: Vec<usize> = (0..all.len()).collect();
    let mut costs = vec![0; all.len()];
    each_pair(&deep, false, &mut |i, j| {
        let (a, b) = (root(&mut heap, i), root(&mut heap, j));
        // A heap that costs too much by itself needs no further look.
        if a == b && costs[a] > most {
            return;
        }
        let cost = cost(i, j);
        if cost > 0 {
            let sum = costs[a] + cost + if a == b { 0 } else { costs[b] };
            heap[a] = b;
            costs[a] = 0;
            costs[b] = sum;
        }
    });
    let sum: u64 = costs.iter().sum();
    if sum <= most {
        return (ranks.into_iter().map(|rank| rank == last + 2).collect(), sum);
    }
    // Too many. The heaps that cost the least stay as they are, so that nobody falls through a pile because of a crowd
    // elsewhere. The others share what is left.
    let mut order: Vec<_> = costs.into_iter().zip(0..).filter(|(cost, _)| *cost > 0).collect();
    order.sort_unstable();
    let (mut fine, mut fault) = (0, vec![false; all.len()]);
    for (cost, at) in order {
        fault[at] = fine + cost > most;
        fine += if fault[at] { 0 } else { cost };
    }
    let fault: Vec<bool> = (0..all.len()).map(|i| fault[root(&mut heap, i)]).collect();
    // Find the highest rank that is enough.
    let (mut least, mut sum) = (last + 2, fine);
    let mut costs = vec![0; least as usize];
    each_pair(&deep, false, &mut |i, j| {
        let rank = ranks[i].min(ranks[j]);
        if fault[i] && rank < least {
            let cost = cost(i, j);
            costs[rank as usize] += cost;
            sum += cost;
            while sum > most {
                least -= 1;
                sum -= costs[least as usize];
            }
        }
    });
    let crowded = ranks.iter().zip(fault).map(|(&rank, fault)| rank >= if fault { least } else { last + 2 });
    (crowded.collect(), sum)
}

/// Rapier only looks for the pairs of a collider again when its groups change.
fn renew(solid: &mut Solid, types: ActiveCollisionTypes) {
    solid.set_active_collision_types(types);
    let groups = solid.collision_groups();
    solid.set_collision_groups(InteractionGroups::none());
    solid.set_collision_groups(groups);
}

impl State {
    /// What it does while it is not crowded.
    fn notices(&self, solid: &Solid) -> ActiveCollisionTypes {
        notices(solid.is_sensor(), self.walks(solid))
    }
    /// Whether it is the collider of a character.
    pub(super) fn walks(&self, solid: &Solid) -> bool {
        let link = self.links.get(Entity::from_bits(owner(solid)).index()).and_then(Option::as_ref);
        link.is_some_and(|link| link.walks)
    }

    /// The solid colliders of all bodies that can move, by entity. None if all of them sleep.
    fn moving(&self) -> Vec<One> {
        let bodies = || {
            let handles = self.links.iter().flatten().filter_map(|link| link.rigid);
            let bodies = handles.filter_map(|handle| Some((handle, self.bodies.get(handle)?)));
            bodies.filter(|(_, body)| !body.is_fixed())
        };
        // One that was made and put to sleep before its first step still has to find its pairs.
        let awake = |(handle, body): &(RigidBodyHandle, &RigidBody)| {
            !body.is_sleeping() || self.islands.persistent_island_of(&self.bodies, *handle).is_none()
        };
        if !bodies().any(|body| awake(&body)) {
            return Vec::new();
        }
        let all = bodies().flat_map(|body| {
            let awake = awake(&body);
            body.1.colliders().iter().map(move |&solid| (solid, awake))
        });
        let solid = all.filter(|(solid, _)| !self.colliders[*solid].is_sensor());
        solid.filter_map(|(solid, awake)| One::new(self, solid, awake)).collect()
    }
    fn has_crowds(&self) -> bool {
        self.crowds != Some(false) && self.colliders.iter().any(|(_, solid)| is_crowded(solid))
    }

    /// Whether the game lets the two pass through each other: see [`Physics::apart`].
    fn apart(&self, one: &One, other: &One) -> bool {
        let pair = PairFilterContext {
            bodies: &self.bodies,
            colliders: &self.colliders,
            collider1: one.solid,
            collider2: other.solid,
            rigid_body1: Some(one.body),
            rigid_body2: Some(other.body),
        };
        passes(&self.groups, &pair)
    }
}

impl Physics {
    /// How many colliders have so many others in their place that they pass through each other: see
    /// [`crowd_limit`](Self::crowd_limit).
    pub fn crowded(&self) -> usize {
        self.state.colliders.iter().filter(|(_, solid)| is_crowded(solid)).count()
    }

    /// One for all of them, and the same in each step.
    pub(super) fn crowd_problem(&self) -> Option<Problem> {
        if self.state.crowds == Some(false) {
            return None;
        }
        let crowded = self.state.colliders.iter().filter(|(_, solid)| is_crowded(solid));
        let first = crowded.map(|(_, solid)| Entity::from_bits(owner(solid))).min_by_key(|one| one.index())?;
        let cause = "too many others are in the same place, so they pass through each other until they are apart";
        let fix = "spawn or put them apart: `counts/crowded` tells how many there are. A higher `crowd_limit` lets more \
                   of them push each other and takes longer, and 0 all";
        self.link(first).map(|link| link.problem(cause, fix))
    }

    /// Look who is crowded, before anything moves in this step. Tells what their pairs can cost if any is.
    pub(super) fn part_crowds(&mut self) -> u64 {
        // All that is multiplied with it still fits.
        let limit = self.crowd_limit.min(10_000);
        let state = &mut *self.state;
        let known = state.has_crowds();
        if limit == 0 && !known {
            state.crowds = Some(false);
            return 0;
        }
        if known {
            // Scenery is never crowded, also if it was no scenery before.
            let is_fixed = |solid: &Solid| solid.parent().is_none_or(|body| state.bodies[body].is_fixed());
            let fixed = state.colliders.iter().filter(|(_, solid)| is_crowded(solid) && is_fixed(solid));
            for (handle, types) in fixed.map(|(handle, solid)| (handle, state.notices(solid))).collect::<Vec<_>>() {
                renew(state.colliders.get_mut(handle).expect("it was just there"), types);
            }
        }
        let all = state.moving();
        let some = if limit > 0 { full(&all, limit) } else { Vec::new() };
        let (crowded, cost) = if some.is_empty() {
            Default::default()
        } else {
            crowded(state, &some.iter().map(|&i| &all[i]).collect::<Vec<_>>(), limit)
        };
        let mut seen: Vec<Option<bool>> = vec![None; all.len()];
        some.iter().zip(&crowded).for_each(|(&i, &crowded)| seen[i] = Some(crowded));
        let any = known || crowded.contains(&true);
        if any {
            for (i, one) in all.iter().enumerate() {
                let solid = &state.colliders[one.solid];
                // Without a look at them the sleeping ones stay as they are.
                let crowded = seen[i].unwrap_or(!one.awake && is_crowded(solid));
                let types = state.notices(solid) & if crowded { !AMONG } else { ActiveCollisionTypes::all() };
                if types != solid.active_collision_types() {
                    renew(state.colliders.get_mut(one.solid).expect("it was just there"), types);
                }
            }
        }
        // Whoever is crowded and not in the list counts too, so look at all.
        state.crowds = Some(any && state.colliders.iter().any(|(_, solid)| is_crowded(solid)));
        if crowded.contains(&true) { cost } else { 0 }
    }
}

/// One full place does not make a step look at everybody.
#[test]
fn only_those_near_a_full_place_get_a_look() {
    let one = |x: f32, size: f32| One {
        solid: ColliderHandle::invalid(),
        body: RigidBodyHandle::invalid(),
        awake: true,
        still: false,
        hollow: false,
        parts: 1,
        middle: Vector::X * x,
        long: size / 2.,
    };
    let mut all: Vec<_> = (0..200).map(|i| one(i as f32 * 1.1, 1.)).collect();
    assert!(full(&all, USUAL).is_empty());
    all.extend((0..20).map(|_| one(500., 1.)));
    // Beside them: one that touches, a large one, and a small one with nobody else in its place.
    all.extend([one(500.9, 1.), one(502., 4.), one(500.52, 0.05), one(530., 1.)]);
    assert_eq!(full(&all, USUAL), (200..223).collect::<Vec<_>>());
    // Those who sleep only count if somebody who is awake comes.
    all.iter_mut().for_each(|one| one.awake = false);
    assert!(full(&all, USUAL).is_empty());
}
