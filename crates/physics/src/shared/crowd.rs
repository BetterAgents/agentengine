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
use super::physics::{Physics, State};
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
    groups: InteractionGroups,
    walks: bool,
    /// Simple shapes in it.
    parts: u32,
    /// The box around it, from its middle.
    middle: Vector,
    turn: Rotation,
    half: Vector,
    long: f32,
}
/// Its box in the world: half of each side, and of the upright box around it.
struct Turned {
    sides: Sides,
    around: Vector,
}

impl One {
    fn new(state: &State, solid: ColliderHandle, walks: bool) -> Option<Self> {
        let seen = state.colliders.get(solid)?;
        let bounds = seen.shape().compute_local_aabb();
        let (middle, half) = (*seen.position() * bounds.center(), bounds.half_extents());
        let long = half.max_element();
        (middle.is_finite() && long.is_finite() && long > 0.).then_some(Self {
            solid,
            body: seen.parent()?,
            groups: seen.collision_groups(),
            walks,
            parts: seen.shape().as_compound().map_or(1, |all| all.shapes().len() as u32),
            middle,
            turn: seen.position().rotation,
            half,
            long,
        })
    }
    fn turned(&self) -> Turned {
        let mut sides = sides(self.half).map(|side| self.turn * side);
        // Two rods mostly pass each other between their long sides, so ask there first.
        sides.sort_by(|a, b| b.length_squared().total_cmp(&a.length_squared()));
        Turned { around: sides.iter().map(|side| side.abs()).sum(), sides }
    }
}

/// Whether two boxes meet that are so far apart.
fn meet(way: Vector, a: &Turned, b: &Turned) -> bool {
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
    let first = level(&all[0]);
    let mut mixed = false;
    for one in all {
        let level = level(one);
        mixed |= level != first;
        let key = key(one, level);
        let at = find(&table, key);
        table[at] = (key, table[at].1 + 1, table[at].2 + one.parts);
        if is_full(table[at].1, table[at].2) {
            return true;
        }
    }
    // Also with those that are up to twice as large.
    mixed
        && all.iter().any(|one| {
            let level = level(one);
            let near = (level..level + 3).map(|level| table[find(&table, key(one, level))]);
            let (count, parts) = near.fold((0, 0), |sum, cell| (sum.0 + cell.1, sum.1 + cell.2));
            is_full(count, parts)
        })
}

/// The most that all pairs of a step may cost, if so many have the core of another one in their own.
fn most_pairs(deep: u32, sensors: bool, limit: u32) -> u64 {
    let most = (PAIRS.0 + PAIRS.1 * deep) * if sensors { SENSORS } else { 1 };
    u64::from(most) * u64::from(limit) / u64::from(LIMIT)
}

/// Who is crowded.
fn crowded(state: &State, all: &[One], sensors: bool, limit: u32) -> Vec<bool> {
    let boxes: Vec<_> = all.iter().map(One::turned).collect();
    let around = |(one, shape): (&One, &Turned)| Aabb::from_half_extents(one.middle, shape.around);
    let around: Vec<_> = all.iter().zip(&boxes).map(around).collect();
    let mut pairs = Vec::new();
    // Each pair once. What cannot touch, or is of quite another size, does not count: a tub is not full of its own kind.
    Bvh::from_leaves(BvhBuildStrategy::Binned, &around).traverse_bvtt_single_tree::<false>(
        &mut BvhWorkspace::default(),
        &mut |a, b| {
            let (i, j) = (a.min(b), a.max(b));
            let (one, other) = (&all[i as usize], &all[j as usize]);
            let alike = one.long <= 2. * other.long && other.long <= 2. * one.long;
            if alike && one.body != other.body && one.groups.test(other.groups) && !state.apart(one, other) {
                pairs.push((i, j));
            }
        },
    );

    // Nobody has more than all.
    let last = limit.min(all.len() as u32);
    // The cores of others in each, and how many of those come first.
    let mut cores = vec![(0, 0); all.len()];
    let is_last = |(near, before): (u32, u32)| near > last && before >= FIRST;
    for (i, j) in pairs.iter().map(|&(i, j)| (i as usize, j as usize)) {
        // Cores that are half as large meet where whole ones would that are twice as far apart.
        if !(is_last(cores[i]) && is_last(cores[j])) && meet((all[j].middle - all[i].middle) * 2., &boxes[i], &boxes[j])
        {
            cores[i].0 += 1;
            cores[j].0 += 1;
            cores[j].1 += 1;
        }
    }
    // The higher, the sooner it is crowded: first the last ones of a crowd, then the first ones, then who has fewer cores.
    let rank = |cores: &(u32, u32)| if is_last(*cores) { last + 2 } else { cores.0.min(last + 1) };
    let ranks: Vec<u32> = cores.iter().map(rank).collect();

    // A pair goes if both are crowded, so it goes with the lower rank of the two. Find the highest rank that is enough.
    let deep = ranks.iter().filter(|rank| **rank > 0).count() as u32;
    let most = most_pairs(deep, sensors, limit);
    let mut least = last + if sensors { 3 } else { 2 };
    let mut costs = vec![0_u64; least as usize];
    let mut sum = 0;
    for (i, j) in pairs.into_iter().map(|(i, j)| (i as usize, j as usize)) {
        let rank = ranks[i].min(ranks[j]);
        if rank > 0 && rank < least && meet(all[j].middle - all[i].middle, &boxes[i], &boxes[j]) {
            let cost = 1 + u64::from(all[i].parts) * u64::from(all[j].parts) / u64::from(PARTS);
            costs[rank as usize] += cost;
            sum += cost;
            while sum > most {
                least -= 1;
                sum -= costs[least as usize];
            }
        }
    }
    ranks.into_iter().map(|rank| rank >= least).collect()
}

impl State {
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

    /// Look who is crowded, before anything moves in this step.
    pub(super) fn part_crowds(&mut self) {
        // All that is multiplied with it still fits.
        let limit = self.crowd_limit.min(10_000);
        let state = &mut *self.state;
        // Loaded or never looked at.
        let known = state.crowds.unwrap_or_else(|| state.colliders.iter().any(|(_, solid)| is_crowded(solid)));
        let (mut solids, mut sensors, mut others) = (Vec::new(), Vec::new(), false);
        for link in state.links.iter().flatten() {
            let Some(body) = link.rigid.and_then(|body| state.bodies.get(body)) else { continue };
            if body.is_fixed() || body.is_sleeping() {
                // They stay as they are until they move again.
                others |= known && body.colliders().iter().any(|&solid| is_crowded(&state.colliders[solid]));
                continue;
            }
            for &solid in body.colliders() {
                let list = if state.colliders[solid].is_sensor() { &mut sensors } else { &mut solids };
                list.extend(One::new(state, solid, link.walks));
            }
        }
        state.crowds = Some(others);
        for (all, sensor) in [(solids, false), (sensors, true)] {
            let full = limit > 0 && is_full(&all, sensor, limit);
            if !(full || known) {
                continue;
            }
            let crowded = if full { crowded(state, &all, sensor, limit) } else { vec![false; all.len()] };
            for (one, crowded) in all.iter().zip(crowded) {
                state.crowds = Some(state.crowds == Some(true) || crowded);
                if crowded == is_crowded(&state.colliders[one.solid]) {
                    continue;
                }
                let solid = state.colliders.get_mut(one.solid).expect("it was just there");
                let notices = notices(sensor, one.walks);
                solid.set_active_collision_types(if crowded { notices & !AMONG } else { notices });
                // Rapier only looks for new pairs when the groups change.
                let groups = solid.collision_groups();
                solid.set_collision_groups(InteractionGroups::none());
                solid.set_collision_groups(groups);
            }
        }
    }
}
