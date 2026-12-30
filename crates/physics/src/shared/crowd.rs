//! Many bodies in one place. Each touches all others there, so their pairs grow with the square of their number and one
//! step takes seconds. Here each step limits them before Rapier makes any of them.
//!
//! The **core** of a collider is the box around its shape, turned with it and half as large. Solid things do not get so
//! deep into each other that their cores meet, except for a few in a pile of thin things. So whoever has many cores of
//! others in its own is **crowded**: it was put there. Two crowded ones pass through each other. All else still stops
//! them: the ground, walls and whoever is not crowded. The first few of a crowd are never crowded, and so it comes apart.
//!
//! While a crowd comes apart few cores meet, but the boxes still do by the ten thousands. So the pairs are counted too.
//! If there are too many, fewer cores are enough to be crowded. Whoever has no other core in its own is never crowded.
//! So a heap stays as it is, however large.
//!
//! All of it follows from where things are, and not from who was crowded before: a crowd does not flicker.
use super::dim::*;
use super::events::owner;
use super::physics::{Physics, State};
use super::spare::GROUND;
use crate::common::Problem;
use agentengine_world::Entity;
use rapier::geometry::{Aabb, Collider as Solid};
use rapier::parry::partitioning::{Bvh, BvhBuildStrategy, BvhWorkspace};
use rapier::pipeline::PairFilterContext;

/// The default of [`Physics::crowd_limit`].
pub(super) const LIMIT: u32 = 24;
/// Of a crowd so many stay solid for each of the others.
const FIRST: u32 = 4;
/// So many pairs are always fine, and so many more for each collider that has the core of another one in its own. A pile
/// of thin rods that were put into each other at random has 8.
const PAIRS: (u32, u32) = (3000, 8);
/// Pairs of simple shapes inside of two compound ones that cost as much as a pair of bodies.
const PARTS: u32 = 8;
/// Two sensors only find out whether they touch. So many cost as much as two things that push each other.
const SENSORS: u32 = 8;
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
        let fits = middle.is_finite() && long.is_finite() && long > 0.;
        fits.then_some(Self { solid, body: seen.parent()?, awake, parts, middle, long })
    }
    fn turned(&self, state: &State) -> Turned {
        let solid = &state.colliders[self.solid];
        let turn = solid.position().rotation;
        let half = solid.shape().compute_local_aabb().half_extents();
        let mut sides = sides(half).map(|side| turn * side);
        // Two rods mostly pass each other between their long sides, so ask there first.
        sides.sort_by(|a, b| b.length_squared().total_cmp(&a.length_squared()));
        let around = sides.iter().map(|side| side.abs()).sum();
        Turned { around, sides, ends: [half.max_element(), half.min_element()], groups: solid.collision_groups() }
    }
}

/// Whether two boxes meet that are so far apart.
fn meet(way: Vector, a: &Turned, b: &Turned) -> bool {
    if (way.abs() - a.around - b.around).max_element() > 0. {
        return false;
    }
    let (a, b) = (&a.sides, &b.sides);
    let apart = |axis: Vector| way.dot(axis).abs() > a.iter().chain(b).map(|side| side.dot(axis).abs()).sum();
    !(between(a, b).any(apart) || a.iter().chain(b).any(|side| apart(*side)))
}

/// Cheap, for each step of each game: whether anybody can be crowded. Counts the middles in the cells of a grid. Things
/// of another size have another grid, with cells between once and one and a half times as large as they are.
fn is_full(all: &[One], sensors: bool, limit: u32) -> bool {
    let full = FULL.min(limit);
    let most = most_pairs(0, sensors, limit);
    // Even if all of them touch each other.
    let costly = |count: u64, parts: u64| (count * count + parts * parts / u64::from(PARTS)) / 2 > most;
    let (count, parts) = (all.len(), all.iter().map(|one| u64::from(one.parts)).sum());
    if (count <= full as usize || sensors) && !costly(count as u64, parts) {
        return false;
    }
    let mut table = vec![(0_u64, 0_u32, 0_u32); (2 * all.len()).next_power_of_two()];
    let mask = table.len() - 1;
    let find = |table: &[(u64, u32, u32)], key: u64| {
        let mut at = (key >> 20) as usize & mask;
        while table[at].0 != 0 && table[at].0 != key {
            at = (at + 1) & mask;
        }
        at
    };
    // Two for each doubling.
    let level = |one: &One| {
        let bits = one.long.to_bits();
        2 * (bits >> 23) + u32::from(bits & 0x7F_FFFF >= 0x35_04F3)
    };
    let key = |one: &One, level: u32| {
        // `long` is half of the size.
        let edge = f32::from_bits((level / 2 + 1).min(254) << 23) * [std::f32::consts::SQRT_2, 2.][level as usize % 2];
        let mix = |key: u64, next: u32| (key.rotate_left(23) ^ u64::from(next)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let key = (one.middle / edge).to_array().iter().fold(mix(0, level), |key, x| mix(key, x.floor() as i32 as u32));
        // 0 is an empty place.
        (key ^ (key >> 31)) | 1
    };
    let is_full = |count: u32, parts: u32| count > full || (count > 1 && costly(count.into(), parts.into()));
    let mut levels = Vec::new();
    let mut asleep = false;
    for one in all {
        let level = level(one);
        if levels.last() != Some(&level) && !levels.contains(&level) {
            levels.push(level);
        }
        asleep |= !one.awake;
        let key = key(one, level);
        let at = find(&table, key);
        table[at] = (key, table[at].1 + 1, table[at].2 + one.parts);
        if !asleep && is_full(table[at].1, table[at].2) {
            return true;
        }
    }
    // Also with those that are larger. A crowd that sleeps costs nothing as long as nobody comes to it.
    (levels.len() > 1 || asleep)
        && all.iter().filter(|one| one.awake).any(|one| {
            let own = level(one);
            let (mut near, mut larger) = ((0, 0), 0);
            for &level in levels.iter().filter(|level| **level >= own) {
                let (_, count, parts) = table[find(&table, key(one, level))];
                // Up to twice as large is alike.
                if level < own + 3 {
                    near = (near.0 + count, near.1 + parts);
                }
                larger += count;
            }
            is_full(near.0, near.1) || larger > 2 * full
        })
}

/// The most that all pairs of a step may cost, if so many have the core of another one in their own.
fn most_pairs(deep: u32, sensors: bool, limit: u32) -> u64 {
    let most = (PAIRS.0 + PAIRS.1 * deep) * if sensors { SENSORS } else { 1 };
    u64::from(most) * u64::from(limit) / u64::from(LIMIT)
}

/// Those of a crowd that need no look at each pair of them, which would grow with the square: they are in the last place,
/// see [`crowded`]. In cells so small that the cores of all in one surely meet, that is whoever comes after the first ones
/// if there are more than `last` others. Also how many pairs these are at least.
fn sunk(state: &State, all: &[One], boxes: &[Turned], last: u32) -> (Vec<bool>, u64) {
    let mut cells: Vec<_> = (0..all.len())
        .filter_map(|i| {
            let (one, Turned { ends, groups, .. }) = (&all[i], &boxes[i]);
            let apart = state.colliders[one.solid].active_hooks().contains(ActiveHooks::FILTER_CONTACT_PAIRS);
            let alone = state.bodies[one.body].colliders().len() == 1;
            // Between these powers of two the sizes are alike.
            let [long, short] = ends.map(|end| end.to_bits() >> 23);
            // Half of the power of two below the shorter side, so no rounding.
            let edge = f32::from_bits(short.saturating_sub(1) << 23);
            let cell = (one.middle / edge).to_array().map(|x| x.floor().to_bits());
            let groups_key = (groups.memberships.bits(), groups.filter.bits());
            (alone && !apart && edge > 0. && groups.test(*groups)).then_some((long, short, cell, groups_key, i))
        })
        .collect();
    cells.sort_unstable();
    let (mut sunk, mut pairs) = (vec![false; all.len()], 0);
    for cell in cells.chunk_by(|a, b| (a.0, a.1, a.2, a.3) == (b.0, b.1, b.2, b.3)) {
        if cell.len() as u32 > last + 1 {
            let after = &cell[FIRST as usize..];
            after.iter().for_each(|one| sunk[one.4] = true);
            pairs += (after.len() * (after.len() - 1) / 2) as u64;
        }
    }
    (sunk, pairs)
}

/// Who is crowded, and what the pairs cost that are left.
fn crowded(state: &State, all: &[One], sensors: bool, limit: u32) -> (Vec<bool>, u64) {
    let boxes: Vec<_> = all.iter().map(|one| one.turned(state)).collect();
    // Nobody has more than all.
    let last = limit.min(all.len() as u32);
    let (mut sunk, pairs) = sunk(state, all, &boxes, last);
    // So many sensors pass through each other in any case, or else all their pairs count.
    let certain = !sensors || pairs > most_pairs(all.len() as u32, sensors, limit);
    if !certain {
        sunk.fill(false);
    }
    // Each pair of `some` once whose upright boxes meet at this size, but for those of two sunk ones, and no list of them.
    // What cannot touch does not count.
    let each_pair = |some: &[usize], size: f32, visit: &mut dyn FnMut(usize, usize)| {
        let around = |&i: &usize| Aabb::from_half_extents(all[i].middle, boxes[i].around * size);
        let (below, some): (Vec<_>, Vec<_>) = some.iter().partition(|i| sunk[**i]);
        let leaves: Vec<_> = some.iter().map(around).collect();
        let tree = Bvh::from_leaves(BvhBuildStrategy::Binned, &leaves);
        let mut see = |i: usize, j: usize| {
            let (i, j) = (i.min(j), i.max(j));
            let (one, other) = (&all[i], &all[j]);
            if one.body != other.body && boxes[i].groups.test(boxes[j].groups) && !state.apart(one, other) {
                visit(i, j);
            }
        };
        tree.traverse_bvtt_single_tree::<false>(&mut BvhWorkspace::default(), &mut |a, b| {
            see(some[a as usize], some[b as usize]);
        });
        for i in &below {
            tree.intersect_aabb(&around(i)).for_each(|a| see(*i, some[a as usize]));
        }
    };

    // The cores of others in each, and how many of those come first.
    let mut cores = vec![(0, 0); all.len()];
    let is_last = |(near, before): (u32, u32)| near > last && before >= FIRST;
    each_pair(&(0..all.len()).collect::<Vec<_>>(), 0.5, &mut |i, j| {
        let (one, other) = (&all[i], &all[j]);
        // A tub is not full of its own kind, and nothing in it is in a crowd because of the tub.
        let alike = one.long <= 2. * other.long && other.long <= 2. * one.long;
        // Cores that are half as large meet where whole ones would that are twice as far apart.
        if alike
            && !(is_last(cores[i]) && is_last(cores[j]))
            && meet((other.middle - one.middle) * 2., &boxes[i], &boxes[j])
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

    // A pair goes if both are crowded, so it goes with the lower rank of the two. Find the highest rank that is enough.
    let deep: Vec<_> = (0..all.len()).filter(|i| ranks[*i] > 0).collect();
    let most = most_pairs(deep.len() as u32, sensors, limit);
    let mut least = last + if certain { 2 } else { 3 };
    let mut costs = vec![0_u64; least as usize];
    let mut sum = 0;
    each_pair(&deep, 1., &mut |i, j| {
        let rank = ranks[i].min(ranks[j]);
        if rank < least && meet(all[j].middle - all[i].middle, &boxes[i], &boxes[j]) {
            let cost = 1 + u64::from(all[i].parts) * u64::from(all[j].parts) / u64::from(PARTS);
            costs[rank as usize] += cost;
            sum += cost;
            while sum > most {
                least -= 1;
                sum -= costs[least as usize];
            }
        }
    });
    (ranks.into_iter().map(|rank| rank >= least).collect(), sum)
}

/// Rapier only looks for the pairs of a collider again when its groups change.
pub(super) fn renew(solid: &mut Solid, types: ActiveCollisionTypes) {
    solid.set_active_collision_types(types);
    let groups = solid.collision_groups();
    solid.set_collision_groups(InteractionGroups::none());
    solid.set_collision_groups(groups);
}

impl State {
    /// What it does while it is neither crowded nor spare, and nobody is.
    pub(super) fn notices(&self, solid: &Solid) -> ActiveCollisionTypes {
        notices(solid.is_sensor(), self.walks(solid))
    }
    /// Whether it is the collider of a character.
    pub(super) fn walks(&self, solid: &Solid) -> bool {
        let link = self.links.get(Entity::from_bits(owner(solid)).index()).and_then(Option::as_ref);
        link.is_some_and(|link| link.walks)
    }

    /// The colliders of all bodies that can move, by entity: solid ones and sensors.
    fn moving(&self, asleep: bool) -> [Vec<One>; 2] {
        let mut all = [Vec::new(), Vec::new()];
        for link in self.links.iter().flatten() {
            let Some(handle) = link.rigid else { continue };
            let Some(body) = self.bodies.get(handle).filter(|body| !body.is_fixed()) else { continue };
            // One that was made and put to sleep before its first step still has to find its pairs.
            let is_new = || self.islands.persistent_island_of(&self.bodies, handle).is_none();
            let awake = !body.is_sleeping() || is_new();
            if awake || asleep {
                for &solid in body.colliders() {
                    let list = &mut all[usize::from(self.colliders[solid].is_sensor())];
                    list.extend(One::new(self, solid, awake));
                }
            }
        }
        all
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

    /// Look who is crowded, before anything moves in this step. Tells what the pairs of solid ones can cost if any is.
    pub(super) fn part_crowds(&mut self) -> u64 {
        // All that is multiplied with it still fits.
        let limit = self.crowd_limit.min(10_000);
        let state = &mut *self.state;
        // Loaded or never looked at.
        let known = state.crowds.unwrap_or_else(|| state.colliders.iter().any(|(_, solid)| is_crowded(solid)));
        let spares = state.spares == Some(true);
        state.crowds = Some(false);
        let mut asleep = known || spares;
        let mut all = state.moving(asleep);
        let mut pairs = 0;
        for sensors in [false, true] {
            let full = limit > 0 && is_full(&all[usize::from(sensors)], sensors, limit);
            if full && !asleep {
                // Whoever sleeps in the same place is in the crowd too.
                (asleep, all) = (true, state.moving(true));
            }
            if !(full || known || spares) {
                continue;
            }
            let all = &all[usize::from(sensors)];
            let (crowded, cost) = if full { crowded(state, all, sensors, limit) } else { Default::default() };
            if !sensors && crowded.contains(&true) {
                pairs = cost;
            }
            for (i, one) in all.iter().enumerate() {
                let solid = &state.colliders[one.solid];
                // Without a look at them the sleeping ones stay as they are.
                let crowded = crowded.get(i).copied().unwrap_or(!one.awake && is_crowded(solid));
                state.crowds = Some(state.crowds == Some(true) || crowded);
                let mut types = state.notices(solid);
                if crowded {
                    types &= !AMONG;
                }
                if spares && !sensors {
                    types &= !GROUND;
                }
                if types != solid.active_collision_types() {
                    renew(state.colliders.get_mut(one.solid).expect("it was just there"), types);
                }
            }
        }
        pairs
    }
}
