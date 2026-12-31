//! Who comes in, and who comes first, when a guest could see more than fits. In a room below the limits nothing here
//! runs but [`look`] and [`Watch`].
use super::plan::{Names, NetId, Plan};
use super::replicate::{Objects, ROOTS};
use super::{Multiplayer, PeerId};
use crate::Mesh;
use crate::library::Library;
use agentengine_animation::Animator;
use agentengine_core::{Aabb, Fault, Transform3D, Vec3};
use agentengine_net::stream::FRAME;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::collections::BTreeSet;

/// A change that waits longer than this many ticks is told to the host. It is also how long a room must be calm before
/// the same is told again.
pub(super) const PATIENCE: u64 = 300;

/// What a guest sees already counts as this much nearer, squared. So nothing flickers at the edge.
const SEEN: f64 = 0.8 * 0.8;

fn own(world: &World, entity: Entity) -> Option<Transform3D> {
    world.get::<Transform>(entity).map(Transform::matrix).or_else(|| {
        let flat = world.get::<Transform2>(entity)?.matrix();
        let raise = |v: agentengine_core::Vec2| Vec3::new(v.x, v.y, 0.);
        Some(Transform3D::from_columns(raise(flat.x), raise(flat.y), Vec3::BACK, raise(flat.origin)))
    })
}

fn above(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    std::iter::successors(Some(entity), |&e| world.parent(e))
}

/// Where it is in the world, flat or not. Nothing if neither it nor what it hangs on has a place.
fn place(world: &World, entity: Entity) -> Option<Transform3D> {
    above(world, entity).filter_map(|e| own(world, e)).reduce(|place, parent| parent * place)
}

/// The box around the points.
#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn hull(points: impl Iterator<Item = Vec3>) -> Option<Aabb> {
    points.fold(None, |all: Option<Aabb>, p| Some(all.map_or(Aabb::new(p, Vec3::ZERO), |all| all.expand(p))))
}

#[cfg(any(feature = "physics", feature = "physics-flat"))]
fn middle(size: Vec3) -> Option<Aabb> {
    Some(Aabb::new(size * -0.5, size))
}

/// What a named model is made of only the physics of the game knows.
#[cfg(feature = "physics")]
fn solid(shape: &crate::physics::Shape) -> Option<Aabb> {
    use crate::physics::Shape;
    let round = |radius: f32, height: f32| middle(Vec3::new(radius * 2., height, radius * 2.));
    match shape {
        Shape::Box { size } => middle(*size),
        Shape::Ball { radius } => round(*radius, radius * 2.),
        Shape::Capsule { radius, height } => round(*radius, height.max(radius * 2.)),
        Shape::Cylinder { radius, height } | Shape::Cone { radius, height } => round(*radius, *height),
        Shape::Hull { points } | Shape::Mesh { points, .. } => hull(points.iter().copied()),
        Shape::Heights { size, heights, .. } => {
            hull(heights.iter().flat_map(|&y| [-0.5, 0.5].map(|side| Vec3::new(size.x * side, y, size.y * side))))
        }
        Shape::Compound { parts } => parts
            .iter()
            .filter_map(|part| {
                Some(Transform3D::new(part.rotation.normalized().into(), part.offset) * solid(&part.shape)?)
            })
            .reduce(Aabb::merge),
        Shape::Model { .. } => None,
    }
}

#[cfg(feature = "physics-flat")]
fn flat(shape: &crate::physics::Shape2) -> Option<Aabb> {
    use crate::physics::Shape2;
    match shape {
        Shape2::Box { size } => middle(Vec3::new(size.x, size.y, 0.)),
        Shape2::Ball { radius } => middle(Vec3::new(radius * 2., radius * 2., 0.)),
        Shape2::Capsule { radius, height } => middle(Vec3::new(radius * 2., height.max(radius * 2.), 0.)),
        Shape2::Hull { points } | Shape2::Line { points } | Shape2::Mesh { points, .. } => {
            hull(points.iter().map(|p| Vec3::new(p.x, p.y, 0.)))
        }
        Shape2::Heights { width, heights } => {
            hull(heights.iter().flat_map(|&y| [-0.5, 0.5].map(|side| Vec3::new(width * side, y, 0.))))
        }
        Shape2::Compound { parts } => parts
            .iter()
            .filter_map(|part| Some(turn(part.degrees, part.offset) * flat(&part.shape)?))
            .reduce(Aabb::merge),
        Shape2::Model { .. } => None,
    }
}

#[cfg(feature = "physics-flat")]
fn turn(degrees: f32, offset: agentengine_core::Vec2) -> Transform3D {
    let turn = agentengine_core::Quat::from_axis_angle(Vec3::BACK, f64::from(degrees).to_radians());
    Transform3D::new(turn.into(), Vec3::new(offset.x, offset.y, 0.))
}

/// The box around a root and all that hangs on it, in its own frame: the colliders and the models. What hangs on it and
/// is a root as well has its own. Without either the root counts as a point at its origin.
pub(super) fn size(world: &World, library: &Library, root: Entity, is_root: impl Fn(Entity) -> bool) -> Aabb {
    let mut all: Option<Aabb> = None;
    let mut left = vec![(root, Transform3D::IDENTITY)];
    while let Some((one, place)) = left.pop() {
        let model =
            crate::made::mesh_of(world, one, library).map(|mesh| crate::stage::box_of(&mesh, library)).or_else(|| {
                let file = world.get::<Animator>(one)?.model.clone();
                Some(crate::stage::box_of(&Mesh::Model { file, part: String::new() }, library))
            });
        #[cfg_attr(not(any(feature = "physics", feature = "physics-flat")), allow(unused_mut))]
        let mut boxes = vec![model];
        #[cfg(feature = "physics")]
        if let Some(own) = world.get::<crate::physics::Collider>(one) {
            boxes.push(solid(&own.shape).map(|b| Transform3D::new(own.rotation.normalized().into(), own.offset) * b));
        }
        #[cfg(feature = "physics-flat")]
        if let Some(own) = world.get::<crate::physics::Collider2>(one) {
            boxes.push(flat(&own.shape).map(|b| turn(own.degrees, own.offset) * b));
        }
        for one in boxes.into_iter().flatten().map(|b| place * b).filter(|b| b.is_finite()) {
            all = Some(all.map_or(one, |all| all.merge(one)));
        }
        let parts = world.children(one).iter().filter(|&&part| !is_root(part));
        left.extend(parts.map(|&part| (part, place * own(world, part).unwrap_or(Transform3D::IDENTITY))));
    }
    all.unwrap_or_default()
}

/// From a point to the edge of a root, squared.
fn distance(place: Transform3D, size: Aabb, from: Vec3) -> f64 {
    let edge = place * (place.affine_inverse() * from).clamp(size.position, size.end());
    // A scale of zero has no inverse.
    let far = if edge.is_finite() { edge } else { place.origin }.distance_squared_to(from);
    if far.is_finite() { far } else { f64::MAX }
}

/// The roots that one of these names, stands on or hangs on, those that hang on one of these, and those at the other end
/// of a joint. One step, no chains. Who only names one of these is not among them, for that can be everybody.
fn linked<G: Multiplayer>(world: &World, plan: &Plan<G>, objects: &Objects, own: &[Entity]) -> BTreeSet<Entity> {
    let own: BTreeSet<_> = own.iter().copied().collect();
    let root = |e: Entity| above(world, e).find(|&e| objects.owner(e).is_some());
    let mut pairs = Vec::new();
    for &one in &own {
        pairs.extend(above(world, one).skip(1).map(|e| (one, Some(e))));
        let fields = objects.kind(one).map_or(&[][..], |kind| &plan.kinds[kind].fields);
        pairs.extend(fields.iter().filter_map(|field| Some((one, field.target.as_ref()?(world, one)))));
        #[cfg(feature = "physics")]
        pairs.extend(world.get::<crate::physics::Character>(one).map(|c| (one, c.ground)));
        #[cfg(feature = "physics-flat")]
        pairs.extend(world.get::<crate::physics::Character2>(one).map(|c| (one, c.ground)));
    }
    #[cfg(feature = "physics")]
    pairs.extend(world.all::<crate::physics::Joint>().map(|(e, joint)| (e, joint.to)));
    #[cfg(feature = "physics-flat")]
    pairs.extend(world.all::<crate::physics::Joint2>().map(|(e, joint)| (e, joint.to)));
    for entity in objects.entities() {
        pairs.extend(above(world, entity).skip(1).map(|e| (entity, Some(e))));
    }
    let mut all = BTreeSet::new();
    for (a, b) in pairs {
        let Some((a, b)) = root(a).zip(b.and_then(root)) else { continue };
        if own.contains(&a) {
            all.insert(b);
        } else if own.contains(&b) {
            all.insert(a);
        }
    }
    all
}

/// Where the player looks from: each own root with a place. Somebody without one looks from the anchor of the map, and
/// without that still from where the last one was. It is asked in every tick, because a figure can be lost in any.
pub(super) fn look<G: Multiplayer>(objects: &Objects, game: &G, peer: PeerId, eyes: &mut Vec<Vec3>) {
    let Some(world) = game.world() else { return };
    let origin = |entity| Some(place(world, entity)?.origin);
    let mut now = objects.owned(peer).iter().filter_map(|&e| origin(e)).peekable();
    if now.peek().is_some() {
        eyes.clear();
        eyes.extend(now);
    } else if let Some(anchor) = game.map_anchor(peer).and_then(origin) {
        *eyes = vec![anchor];
    }
}

/// The one place that decides who comes in and who comes first: the roots of this player, what they hold, stand on or
/// name, the roots of other players, those that are always shown, those without a place, and then all others. The last
/// and the roots of players and of what is always shown go by distance. `known` for those that the guest sees already.
/// `eyes` are from [`look`]. The figure that the player moves comes before the other own roots.
pub(super) fn order<G: Multiplayer>(
    objects: &Objects,
    game: &G,
    plan: &Plan<G>,
    peer: PeerId,
    names: &Names,
    known: impl Fn(NetId) -> bool,
    eyes: &[Vec3],
) -> Vec<(Entity, NetId)> {
    let Some(world) = game.world() else { return Vec::new() };
    let own = objects.owned(peer);
    let linked = linked(world, plan, objects, own);
    let mut all: Vec<_> = names
        .iter()
        .map(|(&entity, &id)| {
            let owner = objects.owner(entity).unwrap_or_default();
            let class = if owner == peer {
                0
            } else if linked.contains(&entity) {
                1
            } else if owner != 0 {
                2
            } else if objects.kind(entity).is_some_and(|kind| plan.kinds[kind].always) {
                3
            } else {
                4
            };
            let Some(place) = (if class < 2 { None } else { place(world, entity) }) else {
                let kind = objects.kind(entity).map(|kind| plan.kinds[kind].marker);
                let moves = class == 0 && plan.rules.iter().any(|rule| Some(rule.marker) == kind);
                return (class, if moves { -1. } else { 0. }, id, entity);
            };
            let size = objects.size(entity);
            let far = eyes.iter().map(|&eye| distance(place, size, eye)).min_by(f64::total_cmp).unwrap_or(0.);
            (if class == 4 { 5 } else { class }, if known(id) { far * SEEN } else { far }, id, entity)
        })
        .collect();
    all.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    all.into_iter().map(|(_, _, id, entity)| (entity, id)).collect()
}

/// How close the view of one guest is to the limits, after one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Load {
    /// All that it could see, and the kind with the most of them, known from four fifths of the limit.
    pub roots: usize,
    pub common: usize,
    /// How many of them are left out.
    pub out: usize,
    /// What wants to go in this tick, and the kind that takes the most of it, known from four fifths of the limit or
    /// while something waits.
    pub bytes: usize,
    pub heavy: usize,
    /// Roots that wait with a change or to be shown, and for how many ticks the first of them does.
    pub late: usize,
    pub since: u64,
    /// The kind of a root that needs more than a whole frame.
    pub large: Option<usize>,
}

pub(super) fn is_close(now: usize, most: usize) -> bool {
    now * 5 >= most * 4
}

/// Tells the host what its guests miss, once until the room has been calm again.
#[derive(Default)]
pub(super) struct Watch {
    /// For each of the faults below for how many ticks it has been calm since it was told.
    told: [Option<u64>; 5],
}

impl Watch {
    fn tell(&mut self, which: usize, happens: bool, calm: bool) -> bool {
        let told = &mut self.told[which];
        let first = told.is_none() && happens;
        *told = match *told {
            None => first.then_some(0),
            Some(_) if !calm => Some(0),
            Some(ticks) => (ticks < PATIENCE).then_some(ticks + 1),
        };
        first
    }

    pub fn look<G: Multiplayer>(&mut self, plan: &Plan<G>, guests: &[(PeerId, Load)]) -> Vec<Fault> {
        let most = |of: fn(&Load) -> u64| guests.iter().copied().max_by_key(|(_, load)| of(load)).unwrap_or_default();
        let name = |kind: usize| plan.kinds.get(kind).map_or("", |kind| kind.marker);
        let mut faults = Vec::new();

        let (peer, load) = most(|load| load.roots as u64);
        let (roots, kind) = (load.roots, name(load.common));
        let calm = roots * 2 < ROOTS;
        let out = self.tell(0, load.out > 0, calm);
        // Whoever hears that some are left out knows that there are many.
        if self.tell(1, is_close(roots, ROOTS), calm) && !out {
            faults.push(
                Fault::new(format!(
                    "warning: player {peer} sees {roots} of at most {ROOTS} roots, most of them `{kind}`"
                ))
                .fix(format!(
                    "show fewer `{kind}` at a time with `visible`. Beyond the limit the farthest are left out, but \
                         never a kind with `always()`"
                )),
            );
        }
        if out {
            faults.push(
                Fault::new(format!(
                    "warning: player {peer} could see {roots} roots, and the farthest {} are left out. Most are `{kind}`",
                    load.out
                ))
                .fix(format!(
                    "show fewer `{kind}` at a time with `visible`, and give kinds that must never be missing `always()`"
                )),
            );
        }

        let (peer, load) = most(|load| load.bytes as u64);
        let (bytes, kind) = (load.bytes, name(load.heavy));
        if self.tell(2, is_close(bytes, FRAME), bytes * 2 < FRAME) {
            faults.push(
                Fault::new(format!(
                    "warning: the changes of one tick for player {peer} take {bytes} of at most {FRAME} bytes, most of \
                     them for `{kind}`"
                ))
                .fix(format!(
                    "give `{kind}` fewer or smaller `on_change` fields, or change fewer of them in one tick. What does \
                     not fit comes in later ticks, also for somebody who joins"
                )),
            );
        }

        let (peer, load) = most(|load| load.since);
        let (late, kind) = (load.late, name(load.heavy));
        if self.tell(3, load.since > PATIENCE, load.since == 0) {
            faults.push(
                Fault::new(format!(
                    "warning: player {peer} has waited more than {PATIENCE} ticks for changes of {late} roots. `{kind}` \
                     takes the most bytes"
                ))
                .fix(format!(
                    "give `{kind}` fewer or smaller `on_change` fields, change them less often, or look at the connection \
                     with `stats({peer})`"
                )),
            );
        }

        let large = guests.iter().find_map(|(peer, load)| Some((peer, name(load.large?))));
        if self.tell(4, large.is_some(), large.is_none())
            && let Some((peer, kind)) = large
        {
            faults.push(
                Fault::new(format!(
                    "warning: a root `{kind}` needs more than {FRAME} bytes, so player {peer} does not get its changes"
                ))
                .fix("split it into several roots, or give it smaller fields"),
            );
        }
        faults
    }
}
