//! What touches what, and when it began.
use super::dim::*;
use super::physics::{Physics, State};
use agentengine_reflect::Reflect;
use agentengine_world::Entity;
use rapier::geometry::{Collider as Solid, ContactData, ContactPair, TrackedContact};
use rapier::parry::query::{ShapeCastOptions, cast_shapes};
use rapier::pipeline::{ContactModificationContext, EventHandler, ModifiableContacts, PairFilterContext, PhysicsHooks};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

/// Two colliders that touch. The entities are those with the colliders, which can be below the
/// one with the body.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Touch {
    #[serde(with = "one")]
    pub a: Entity,
    #[serde(with = "one")]
    pub b: Entity,
    /// One of them is a sensor. There is no place and no impulse then.
    pub sensor: bool,
    /// The place in the world where they are deepest in each other.
    pub point: Point,
    /// Away from `b`.
    pub normal: Point,
    /// How far they are in each other. Below 0 there is still a gap.
    pub depth: f32,
    /// How hard they pushed each other in this step: kilograms times metres per second. Tells
    /// how loud a hit is.
    pub impulse: f32,
}

/// Something that began or ended in the last step.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
pub enum Event {
    /// They began to touch.
    Enter(Touch),
    /// They touch no longer, or one is gone. There is no place.
    Leave(Touch),
    /// The joint of this entity was pulled too hard, or what it held is gone.
    Broke {
        #[serde(with = "one")]
        joint: Entity,
    },
}

mod one {
    use agentengine_world::Entity;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(entity: &Entity, to: S) -> Result<S::Ok, S::Error> {
        entity.to_bits().serialize(to)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Entity, D::Error> {
        Ok(Entity::from_bits(u64::deserialize(from)?))
    }
}

impl Touch {
    fn of(a: u64, b: u64, sensor: bool) -> Self {
        let (a, b) = (Entity::from_bits(a), Entity::from_bits(b));
        Self { a, b, sensor, point: Point::ZERO, normal: Point::ZERO, depth: 0., impulse: 0. }
    }
    fn turned(self) -> Self {
        Self { a: self.b, b: self.a, normal: outward(-inward(self.normal)), ..self }
    }
    /// Seen from one of the two, which is then `a`.
    fn from(self, entity: Entity) -> Option<Self> {
        if self.a == entity {
            Some(self)
        } else if self.b == entity {
            Some(self.turned())
        } else {
            None
        }
    }
    /// Another place where the same two touch, as on two tiles of one ground. `false` if it is of others.
    fn takes(&mut self, other: &Self) -> bool {
        if (self.a, self.b, self.sensor) != (other.a, other.b, other.sensor) {
            return false;
        }
        let impulse = self.impulse + other.impulse;
        *self = Self { impulse, ..if other.depth > self.depth { *other } else { *self } };
        true
    }
    fn sorted(self) -> Self {
        if self.b < self.a { self.turned() } else { self }
    }
}

fn number(handle: ColliderHandle) -> u64 {
    let (index, generation) = handle.into_raw_parts();
    u64::from(generation) << 32 | u64::from(index)
}
fn key(a: ColliderHandle, b: ColliderHandle) -> (u64, u64) {
    (number(a).min(number(b)), number(a).max(number(b)))
}
pub(super) fn owner(solid: &Solid) -> u64 {
    solid.user_data as u64
}

/// Collects what Rapier tells while it steps. It can tell it from several threads.
#[derive(Default)]
pub(super) struct Listener(Mutex<Vec<(ColliderHandle, ColliderHandle, bool)>>);

impl EventHandler for Listener {
    fn handle_collision_event(
        &self,
        _: &RigidBodySet,
        _: &ColliderSet,
        event: CollisionEvent,
        _: Option<&ContactPair>,
    ) {
        let told = (event.collider1(), event.collider2(), event.started());
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(told);
    }
    fn handle_contact_force_event(&self, _: Real, _: &RigidBodySet, _: &ColliderSet, _: &ContactPair, _: Real) {}
    fn handle_soft_body_tear_event(&self, _: &SoftBodySet, _: &SoftBodyTearEvent) {}
}

/// One-way platforms, limbs that look ahead, and pairs that pass through each other.
pub(super) struct Rules<'a> {
    pub step: IntegrationParameters,
    pub groups: &'a Groups,
    /// Limbs that go through a one-way platform in this step. Rapier's sweep for fast bodies comes last and knows
    /// only the filter of pairs. It would hold such a limb back while its neighbours go on.
    pub through: Mutex<BTreeSet<(u64, u64)>>,
}

impl Rules<'_> {
    fn through(&self) -> std::sync::MutexGuard<'_, BTreeSet<(u64, u64)>> {
        self.through.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether a collider is a one-way platform, and where it is solid.
pub(super) fn one_way(solid: &Solid) -> Option<Vector> {
    (solid.user_data >> 64 & 1 == 1).then(|| solid.position().rotation * Vector::Y)
}

impl PhysicsHooks for Rules<'_> {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        let goes_through = has_limb(context.bodies, [context.rigid_body1, context.rigid_body2])
            && self.through().contains(&key(context.collider1, context.collider2));
        (!passes(self.groups, context) && !goes_through).then(SolverFlags::default)
    }

    fn filter_intersection_pair(&self, context: &PairFilterContext) -> bool {
        !passes(self.groups, context)
    }

    fn modify_solver_contacts(&self, context: &mut ContactModificationContext) {
        /// The contact is one from above. Without a mark it is new.
        const SOLID: u32 = 1;
        /// It came from somewhere else, and goes through until it is out again.
        const THROUGH: u32 = 2;
        let limb = has_limb(context.bodies, [context.rigid_body1, context.rigid_body2]);
        if limb
            && passes_by(context, &self.step)
            && let Some(contact) = context.rigid_mut()
        {
            contact.solver_contacts.clear();
        }
        let up = |handle| context.colliders.get(handle).and_then(one_way);
        // The normal points from the first to the second.
        let up = match (up(context.collider1), up(context.collider2)) {
            (Some(up), _) => up,
            (None, Some(up)) => -up,
            (None, None) => return,
        };
        let Some(contact) = context.rigid_mut() else { return };
        let above = contact.normal.dot(up) > 0.7;
        let out = contact.solver_contacts.iter().all(|contact| contact.dist > -0.01 * self.step.length_unit);
        if contact.solver_contacts.is_empty() {
            *contact.user_data = 0;
        } else if *contact.user_data == SOLID || (above && (out || *contact.user_data == 0)) {
            *contact.user_data = SOLID;
        } else {
            *contact.user_data = THROUGH;
            contact.solver_contacts.clear();
            if limb {
                self.through().insert(key(context.collider1, context.collider2));
            }
        }
    }
}

/// Only limbs look ahead, see `configure_limb`.
pub(super) fn is_limb(body: &RigidBody) -> bool {
    body.soft_ccd_prediction() > 0.
}

fn has_limb(bodies: &RigidBodySet, pair: [Option<RigidBodyHandle>; 2]) -> bool {
    pair.into_iter().flatten().filter_map(|handle| bodies.get(handle)).any(is_limb)
}

/// Whether contacts of a limb lie ahead of it, but not on its way. Rapier makes one with anything that the box
/// around the limb sweeps over, which would stop it in the air as it passes an edge.
/// Rapier has merged the contacts with the parts of one collider here. So a limb that passes one part and hits
/// another in the same step keeps both, and can be turned a few centimetres aside in that step.
fn passes_by(context: &ContactModificationContext, step: &IntegrationParameters) -> bool {
    let body = |handle: Option<RigidBodyHandle>| handle.and_then(|handle| context.bodies.get(handle));
    let (one, other) = (body(context.rigid_body1), body(context.rigid_body2));
    let ModifiableContacts::Rigid(part) = &context.contacts else { return false };
    let Some(next) = part.solver_contacts.iter().min_by(|a, b| a.dist.total_cmp(&b.dist)) else { return false };
    if next.dist <= step.prediction_distance() {
        return false;
    }
    let (Some(a), Some(b)) = (context.colliders.get(context.collider1), context.colliders.get(context.collider2))
    else {
        return false;
    };
    let speed = |body: Option<&RigidBody>, at| body.map_or(Vector::ZERO, |body| body.velocity_at_point(at));
    let options = ShapeCastOptions { max_time_of_impact: step.dt, ..Default::default() };
    let (v, w) = (speed(one, next.anchor1), speed(other, next.anchor2));
    matches!(cast_shapes(a.position(), v, a.shape(), b.position(), w, b.shape(), options), Ok(None))
}

impl Physics {
    pub(super) fn take_events(&mut self, listener: Listener) {
        let near = self.parameters().prediction_distance();
        let state = &mut *self.state;
        let mut events = std::mem::take(&mut state.upcoming);
        // An entity is one thing for a game. Who goes on from one tile of the ground to the next has not left it, and
        // nobody lands on it when it gets another collider for its new shape.
        let who = |touch: &Touch| (touch.a, touch.b, touch.sensor);
        let touch = |&(a, b, sensor): &(u64, u64, bool)| who(&Touch::of(a, b, sensor).sorted());
        let tiled = state.touching.values().filter(|(a, b, _)| state.tiles.has(*a) || state.tiles.has(*b));
        let mut before: BTreeSet<_> = tiled.map(touch).collect();
        for (a, b, started) in listener.0.into_inner().unwrap_or_else(PoisonError::into_inner) {
            let key = key(a, b);
            if !started {
                let Some((one, other, sensor)) = state.touching.remove(&key) else { continue };
                let touch = Touch::of(one, other, sensor).sorted();
                if !(state.colliders.contains(a) && state.colliders.contains(b)) {
                    before.insert(who(&touch));
                }
                events.push(Event::Leave(touch));
                continue;
            }
            let (Some(one), Some(other)) = (state.colliders.get(a), state.colliders.get(b)) else { continue };
            let sensor = one.is_sensor() || other.is_sensor();
            let pair = state.narrow.contact_pair(a, b);
            if pair.is_some_and(|pair| state.looks_ahead(pair) && !state.meets(pair, near)) {
                continue;
            }
            state.touching.insert(key, (owner(one), owner(other), sensor));
            let touch = pair.and_then(|pair| state.contact(pair));
            events.push(Event::Enter(touch.unwrap_or_else(|| Touch::of(owner(one), owner(other), sensor)).sorted()));
        }
        let State { limbs, bodies, .. } = state;
        if *limbs.get_or_insert_with(|| bodies.iter().any(|(_, body)| is_limb(body))) {
            state.limb_events(near, &mut events);
        }
        if !before.is_empty() {
            let goes_on: BTreeSet<_> = state.touching.values().map(touch).filter(|now| before.contains(now)).collect();
            events.retain(|event| match event {
                Event::Leave(touch) | Event::Enter(touch) => !goes_on.contains(&who(touch)),
                Event::Broke { .. } => true,
            });
        }
        events.sort_by_key(|event| match event {
            Event::Leave(touch) => (0, touch.a, touch.b, touch.sensor),
            Event::Enter(touch) => (1, touch.a, touch.b, touch.sensor),
            Event::Broke { joint } => (2, *joint, *joint, false),
        });
        events.dedup_by(|next, last| match (next, last) {
            (Event::Leave(next), Event::Leave(last)) | (Event::Enter(next), Event::Enter(last)) => last.takes(next),
            _ => false,
        });
        state.events = events;
    }

    /// What began and ended in the last step, sorted by entity. First what ended.
    pub fn events(&self) -> &[Event] {
        &self.state.events
    }
    /// What began to touch an entity in the last step. It is `a` in all of them:
    /// `for touch in physics.entered(coin) { if touch.b == player { .. } }`
    pub fn entered(&self, entity: Entity) -> impl Iterator<Item = Touch> + '_ {
        self.events().iter().filter_map(move |event| match event {
            Event::Enter(touch) => touch.from(entity),
            _ => None,
        })
    }
    /// What stopped touching an entity in the last step. It is `a` in all of them.
    pub fn left(&self, entity: Entity) -> impl Iterator<Item = Touch> + '_ {
        self.events().iter().filter_map(move |event| match event {
            Event::Leave(touch) => touch.from(entity),
            _ => None,
        })
    }

    /// Everything that touches now, sorted by entity.
    pub fn contacts(&self) -> Vec<Touch> {
        let state = &self.state;
        let touch = |(key, (a, b, sensor)): (&(u64, u64), &(u64, u64, bool))| {
            let handle = |number: u64| ColliderHandle::from_raw_parts(number as u32, (number >> 32) as u32);
            let pair = state.narrow.contact_pair(handle(key.0), handle(key.1));
            let touch = pair.and_then(|pair| state.contact(pair));
            touch.unwrap_or_else(|| Touch::of(*a, *b, *sensor)).sorted()
        };
        let mut all: Vec<_> = state.touching.iter().map(touch).collect();
        all.sort_by_key(|touch| (touch.a, touch.b));
        all.dedup_by(|next, last| last.takes(next));
        all
    }
    /// What touches an entity now. It is `a` in all of them.
    pub fn touching(&self, entity: Entity) -> Vec<Touch> {
        let state = &self.state;
        let pairs = self.handles(entity).flat_map(|handle| state.narrow.contact_pairs_with(handle));
        let touching = pairs.filter(|pair| state.touches(pair));
        let mut all: Vec<_> = touching.filter_map(|pair| state.contact(pair)?.from(entity)).collect();
        let sensors = self.handles(entity).flat_map(|handle| state.narrow.intersection_pairs_with(handle));
        all.extend(sensors.filter(|(.., touches)| *touches).filter_map(|(a, b, _)| {
            Touch::of(owner(state.colliders.get(a)?), owner(state.colliders.get(b)?), true).from(entity)
        }));
        all.sort_by_key(|touch| touch.b);
        all.dedup_by(|next, last| last.takes(next));
        all
    }

    /// Each solid surface that an entity is in after the last step: whose it is, the way out and the depth.
    /// Unlike [`touching`](Self::touching) this counts every part of a compound or a mesh, where the bodies are now.
    pub fn depths(&self, entity: Entity) -> impl Iterator<Item = (Entity, Point, f32)> + '_ {
        let pairs = self.handles(entity).flat_map(|handle| self.state.narrow.contact_pairs_with(handle));
        pairs
            .flat_map(move |pair| pair.solver_manifolds().iter().filter_map(move |part| self.depth(entity, pair, part)))
    }

    fn depth(&self, entity: Entity, pair: &ContactPair, part: &ContactManifold) -> Option<(Entity, Point, f32)> {
        // Without contacts the solver lets the two pass through each other.
        if part.data.solver_contacts.is_empty() {
            return None;
        }
        let (one, other) = (self.state.colliders.get(pair.collider1)?, self.state.colliders.get(pair.collider2)?);
        let normal = part.data.normal;
        let depth = -part.points.iter().map(|at| gap_now(one, other, part, at)).min_by(f32::total_cmp)?;
        let (surface, out) = if owner(one) == entity.to_bits() { (other, -normal) } else { (one, normal) };
        (depth > 0.).then(|| (Entity::from_bits(owner(surface)), outward(out), depth))
    }
}

/// The solver has contacts of a limb up to a step before it arrives. They stop it together with its
/// neighbours, but nothing touches yet.
impl State {
    fn looks_ahead(&self, pair: &ContactPair) -> bool {
        let ahead = |handle| {
            let body = self.colliders.get(handle).and_then(|solid| self.bodies.get(solid.parent()?));
            body.is_some_and(is_limb)
        };
        ahead(pair.collider1) || ahead(pair.collider2)
    }

    pub(super) fn touches(&self, pair: &ContactPair) -> bool {
        pair.has_any_active_contact()
            && (!self.looks_ahead(pair) || self.touching.contains_key(&key(pair.collider1, pair.collider2)))
    }

    /// They were together before the step, or came together in it.
    fn meets(&self, pair: &ContactPair, near: f32) -> bool {
        let solid = pair.solver_manifolds().iter().filter(|part| !part.data.solver_contacts.is_empty());
        solid.flat_map(|part| &part.points).any(|point| point.dist <= near || point.data.impulse > 0.)
    }

    fn limb_events(&mut self, near: f32, events: &mut Vec<Event>) {
        let limbs = self.islands.active_bodies().filter_map(|handle| self.bodies.get(handle));
        let limbs = limbs.filter(|body| is_limb(body)).flat_map(|body| body.colliders());
        let mut changed = BTreeMap::new();
        for pair in limbs.flat_map(|&solid| self.narrow.contact_pairs_with(solid)) {
            let key = key(pair.collider1, pair.collider2);
            let meets = pair.has_any_active_contact() && self.meets(pair, near);
            if meets != self.touching.contains_key(&key)
                && let Some(touch) = self.contact(pair)
            {
                changed.insert(key, (meets, touch));
            }
        }
        for (key, (meets, touch)) in changed {
            let (a, b) = (touch.a.to_bits(), touch.b.to_bits());
            if meets {
                self.touching.insert(key, (a, b, false));
                events.push(Event::Enter(touch.sorted()));
            } else {
                self.touching.remove(&key);
                events.push(Event::Leave(Touch::of(a, b, false).sorted()));
            }
        }
    }

    /// The deepest place of a contact, and all of its impulse.
    fn contact(&self, pair: &ContactPair) -> Option<Touch> {
        let (one, other) = (self.colliders.get(pair.collider1)?, self.colliders.get(pair.collider2)?);
        let ahead = self.looks_ahead(pair);
        let mut touch = Touch::of(owner(one), owner(other), false);
        let mut deepest = f32::INFINITY;
        // Rapier merges the parts of a mesh, of heights or of a compound. Then only the merged ones have contacts.
        for manifold in pair.solver_manifolds().iter().filter(|manifold| !manifold.data.solver_contacts.is_empty()) {
            for point in &manifold.points {
                // From before the step a limb can have come a long way.
                let gap = if ahead { gap_now(one, other, manifold, point) } else { point.dist };
                if gap < deepest {
                    deepest = gap;
                    touch.point = outward(place_of(one, manifold, point.local_p1));
                    touch.normal = outward(-manifold.data.normal);
                }
            }
        }
        touch.depth = -deepest;
        touch.impulse = pair.total_impulse_magnitude();
        deepest.is_finite().then_some(touch)
    }
}

/// How far the two points of a contact are apart where the bodies are now.
fn gap_now(one: &Solid, other: &Solid, part: &ContactManifold, at: &TrackedContact<ContactData>) -> f32 {
    let to = part.subshape_pos2().map_or(at.local_p2, |within| within * at.local_p2);
    (*other.position() * to - place_of(one, part, at.local_p1)).dot(part.data.normal)
}

/// A place of a contact in the world, from one on the first collider.
pub(super) fn place_of(one: &Solid, manifold: &ContactManifold, local: Vector) -> Vector {
    let within = manifold.subshape_pos1().map_or(local, |part| part * local);
    *one.position() * within
}
