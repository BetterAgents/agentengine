//! Takes over what the game has changed in the world: compares each entity with how it was last
//! seen. Nothing here may depend on more than the two, so that a loaded save goes on in the same way.
use super::crowd::notices;
use super::dim::*;
use super::events::is_limb;
use super::physics::{Link, Origin, Outfit, Physics, State};
use super::shape::{build, is_near, scaled};
use super::{Body, Character, Collider, Joint, PreparedColliders, Shape};
use crate::common::BodyKind;
use agentengine_reflect::{Reflect, StateHash};
use agentengine_world::{AnyOf, Entity, World};
use rapier::geometry::Collider as Solid;
use std::collections::{BTreeSet, HashMap};

/// Metres. Above it, the numbers are too coarse to find when something `THIN` that moves meets a triangle. Rapier then
/// looks for seconds on a mesh with many of them.
const LONGEST: f32 = 1e5;
/// So many times longer than thick. A planet may be larger.
const THIN: f32 = 1e3;

fn own(world: &World, entity: Entity) -> Place {
    world.get::<Place>(entity).copied().unwrap_or_default()
}

/// Where an entity is in the world with all of its parents, and its scale there.
pub(super) fn global(world: &World, entity: Entity) -> (Pose, Vector) {
    let place = own(world, entity);
    let Some(mut above) = world.parent(entity) else { return (pose_of(&place), inward(place.scale)) };
    let mut all = place.matrix();
    loop {
        all = own(world, above).matrix() * all;
        match world.parent(above) {
            Some(next) => above = next,
            None => return split(all),
        }
    }
}

/// The transform with which an entity is at a pose in the world.
pub(super) fn seen_from_parent(world: &World, entity: Entity, pose: &Pose, mut place: Place) -> Place {
    let Some(parent) = world.parent(entity) else {
        put(&mut place, pose);
        return place;
    };
    let (above, scale) = global(world, parent);
    let (local, _) = split(matrix(&above, scale).affine_inverse() * matrix(pose, Vector::ONE));
    // A parent with a scale of 0 has no inside.
    if local.is_finite() {
        put(&mut place, &local);
    }
    place
}

/// Where an entity is seen from one above it, and its scale in the world. Only what is between
/// the two counts, so it stays the same to the last digit while they move together.
pub(super) fn relative(world: &World, entity: Entity, carrier: Entity) -> (Pose, Vector) {
    let (_, scale) = global(world, carrier);
    if entity == carrier {
        return (Pose::IDENTITY, scale);
    }
    let place = own(world, entity);
    let mut above = world.parent(entity);
    if above == Some(carrier) && scale == Vector::ONE {
        return (pose_of(&place), inward(place.scale));
    }
    let mut all = place.matrix();
    while let Some(next) = above.filter(|next| *next != carrier) {
        all = own(world, next).matrix() * all;
        above = world.parent(next);
    }
    split(matrix(&Pose::IDENTITY, scale) * all)
}

/// All that decides how a collider is, but not its shape.
fn look(collider: &Collider) -> u64 {
    let mut hash = StateHash::new();
    collider.each_part(&mut |part| {
        if part.key != "shape" {
            part.item.hash_state(&mut hash);
        }
    });
    hash.finish()
}

/// The shape. With `glance` only a few of many points, to notice another level at once.
pub(super) fn figure(shape: &Shape, glance: bool) -> u64 {
    let mut hash = StateHash::new();
    let mut points = |points: &[Point]| {
        hash.word(points.len() as u64);
        let step = if glance { points.len().div_ceil(16).max(1) } else { 1 };
        points.iter().step_by(step).chain(points.last()).for_each(|point| point.hash_state(&mut hash));
    };
    match shape {
        Shape::Hull { points: list } => points(list),
        Shape::Mesh { points: list, triangles } if glance => {
            points(list);
            hash.word(triangles.len() as u64);
            triangles.last().hash_state_of(&mut hash);
        }
        Shape::Heights { heights, .. } if glance => {
            hash.word(heights.len() as u64);
            heights.iter().step_by(heights.len().div_ceil(32).max(1)).for_each(|height| hash.float32(*height));
        }
        other => other.hash_state(&mut hash),
    }
    hash.finish()
}

trait HashOption {
    fn hash_state_of(&self, hash: &mut StateHash);
}
impl HashOption for Option<&[u32; 3]> {
    fn hash_state_of(&self, hash: &mut StateHash) {
        self.iter().for_each(|triangle| triangle.hash_state(hash));
    }
}

/// What is above an entity, kept for the next one: most parts of a thing come one after the other.
#[derive(Default)]
struct Above {
    parent: Option<Entity>,
    /// The places from the parent upwards. `None` if one of them has a body or is a character.
    places: Option<Vec<Matrix>>,
}

impl Above {
    /// Whether an attached entity, whose own parts are as they were, still stands where it stood. Only for a wall or the
    /// like, which has nothing but a collider of its own: whatever belongs to a body is looked at in every step.
    fn keeps(&mut self, world: &World, link: &Link) -> bool {
        let entity = Entity::from_bits(link.entity);
        let parent = world.parent(entity);
        if link.rigid.is_some()
            || link.joint.is_some()
            || link.collider.as_ref().is_some_and(|outfit| outfit.carrier.is_some())
            || !link.problems.is_empty()
            || parent.map(Entity::to_bits) != link.parent
            || world.name(entity).map_or_else(|| link.name != world.label(entity), |name| link.name != name)
        {
            return false;
        }
        if self.parent != parent {
            let all = || std::iter::successors(parent, |one| world.parent(*one));
            let moves = |one| world.has::<Body>(one) || world.has::<Character>(one);
            self.places = (!all().any(moves)).then(|| all().map(|one| own(world, one).matrix()).collect());
            self.parent = parent;
        }
        // In the same order as `global`, so that it is the same to the last digit.
        let Some(places) = &self.places else { return false };
        split(places.iter().fold(link.place.matrix(), |all, above| *above * all)) == (link.pose, link.scale)
    }
}

/// Things to do after all entities were looked at.
#[derive(Default)]
pub(super) struct Later {
    /// Bodies whose mass has to be shared out again.
    pub heavy: BTreeSet<usize>,
    /// What questions have to see at its new place before the next step.
    bodies: Vec<RigidBodyHandle>,
    pub colliders: Vec<ColliderHandle>,
    /// Colliders that an entity has given up, maybe for others.
    left: HashMap<ColliderHandle, u64>,
    iterations_changed: bool,
}

impl Physics {
    /// Take over what has changed in the world without simulating. [`step`](Self::step) does it by
    /// itself. Call it when a question has to see something that was made in the same step.
    ///
    /// Joints and bodies that are gone wait in the state for the step: Rapier keeps a list of such
    /// changes that it does not save, so a save made here would lose them.
    pub fn sync(&mut self, world: &mut World) {
        self.sync_prepared(world, &PreparedColliders::default());
    }

    /// The same as [`sync`](Self::sync), with shapes built earlier on a worker. What changed
    /// since [`prepare_colliders`](Self::prepare_colliders) or was left out is built here.
    /// Put the components and any models into place first. No work is kept for a later step.
    pub fn sync_prepared(&mut self, world: &mut World, prepared: &PreparedColliders) {
        self.update(world, prepared);
    }

    /// True if the links already matched the world, including names and parents.
    pub(super) fn update(&mut self, world: &mut World, prepared: &PreparedColliders) -> bool {
        self.work.unchanged = None;
        let careful = self.colliders_seen != Some(world.version::<Collider>());
        let (todo, gone) = self.compare(world, careful);
        let unchanged = todo.is_empty() && gone.is_empty();
        let recount = (self.colliders_seen.is_none() && !self.state.links.is_empty())
            || (self.most_extra != 0 && !gone.is_empty());
        if !gone.is_empty() {
            forget_pairs(&mut self.state.groups, world);
        }
        gone.into_iter().for_each(|index| self.forget(index));
        let mut later = Later::default();
        todo.iter().for_each(|entity| self.adopt(world, *entity, &mut later));
        if !FLAT && (recount || later.iterations_changed) {
            self.most_extra = self.largest_extra();
        }
        todo.iter().for_each(|entity| self.dress(world, *entity, careful, prepared, &mut later));
        for index in std::mem::take(&mut later.heavy) {
            self.weigh(index);
        }
        self.colliders_seen = Some(world.version::<Collider>());
        if !later.left.is_empty() {
            // Who stands on an entity still does when it gets other colliders.
            let now = |(old, entity)| Some((old, self.handles(Entity::from_bits(entity)).next()?));
            let now: HashMap<_, _> = std::mem::take(&mut later.left).into_iter().filter_map(now).collect();
            for walker in self.state.links.iter_mut().flatten().map(|link| &mut link.walker) {
                for handle in [&mut walker.ground, &mut walker.through].into_iter().flatten() {
                    *handle = now.get(handle).copied().unwrap_or(*handle);
                }
            }
        }

        let gravity = inward(self.gravity);
        let parameters = self.parameters();
        let State { bodies, colliders, islands, broad, felt, .. } = &mut *self.state;
        if *felt != gravity && gravity.is_finite() {
            *felt = gravity;
            let all: Vec<_> = bodies.iter().map(|(handle, _)| handle).collect();
            all.into_iter().for_each(|handle| islands.wake_up(bodies, handle, true));
        }
        for body in later.bodies {
            later.colliders.extend(bodies.get(body).into_iter().flat_map(|body| body.colliders()));
        }
        for handle in later.colliders {
            let Some(solid) = colliders.get_mut(handle) else { continue };
            if let (Some(body), Some(offset)) = (solid.parent(), solid.position_wrt_parent().copied()) {
                solid.set_position(*bodies[body].position() * offset);
            }
            let bounds = solid.compute_broad_phase_aabb(&parameters, bodies);
            broad.set_aabb(&parameters, handle, bounds);
        }
        unchanged
    }

    /// Remove what `sync` has left for the step.
    pub(super) fn clear_away(&mut self) {
        let multibodies = &mut self.work.multibodies;
        let (state, soft) = (&mut *self.state, &mut self.work.soft);
        for joint in std::mem::take(&mut state.loose) {
            remove_joint(&mut state.joints, joint);
        }
        for body in std::mem::take(&mut state.gone) {
            let (islands, colliders, joints) = (&mut state.islands, &mut state.colliders, &mut state.joints);
            state.bodies.remove(body, islands, colliders, joints, multibodies, soft, true);
        }
    }

    /// The entities that differ from how they were last seen, and the places of those that are gone.
    fn compare(&self, world: &mut World, careful: bool) -> (Vec<Entity>, Vec<usize>) {
        type Parts<'a> = (Option<&'a Place>, AnyOf<(Body, Collider, Joint, Character)>);
        let links = &self.state.links;
        let (mut todo, mut gone, mut next) = (Vec::new(), Vec::new(), 0);
        let mut attached = Vec::new();
        // Merge the occupied component slots with the old links in index order. A gap can
        // mean either a despawn or an entity that lost its last physics component.
        let missing = |from: usize, to: usize| (from..to.min(links.len())).filter(|&i| links[i].is_some());
        world.each::<Parts>(|entity, (place, (body, collider, joint, character))| {
            let index = entity.index();
            gone.extend(missing(next, index));
            next = index + 1;
            let Some(link) = links.get(index).and_then(Option::as_deref) else {
                return todo.push(entity);
            };
            if link.entity != entity.to_bits() {
                gone.push(index);
                return todo.push(entity);
            }
            let suits = |collider: &Collider| {
                link.collider.as_ref().is_some_and(|outfit| {
                    // The column version covers shape and material alike. A replacement
                    // model can change the shape outside the world, so add_model clears glance.
                    if !careful && outfit.glance != 0 {
                        return true;
                    }
                    outfit.glance == figure(&collider.shape, true)
                        && outfit.look == look(collider)
                        && (!careful || outfit.shape == self.full_figure(&collider.shape))
                })
            };
            let same = place == Some(&link.place)
                && body == link.body.as_ref()
                && joint == link.joint.as_deref()
                && character.is_some() == link.walks
                && collider.map_or(link.collider.is_none(), suits);
            if !same {
                todo.push(entity);
            } else if link.parent.is_some() {
                attached.push((entity, link));
            }
        });
        // Those above it can have moved.
        let mut above = Above::default();
        todo.extend(attached.into_iter().filter(|(_, link)| !above.keeps(world, link)).map(|(entity, _)| entity));
        gone.extend(missing(next, links.len()));
        for link in links.iter().flatten().filter(|link| link.parent.is_none()) {
            let entity = Entity::from_bits(link.entity);
            let name = world.name(entity);
            if (world.parent(entity).is_some() || name.is_some_and(|name| name != link.name))
                && gone.binary_search(&entity.index()).is_err()
            {
                todo.push(entity);
            }
        }
        todo.sort_unstable();
        todo.dedup();
        (todo, gone)
    }

    pub(super) fn full_figure(&self, shape: &Shape) -> u64 {
        let State { models, tiles, .. } = &*self.state;
        let model = |name: &str| models.get(name).map_or_else(|| tiles.hash_of(name, models), |model| model.hash);
        let figure = figure(shape, false);
        match shape {
            Shape::Model { name, .. } => figure ^ model(name),
            // A compound may use hulls of named models. Replacing one must also
            // invalidate an existing collider, even without a component edit.
            Shape::Compound { parts } => {
                let mut hash = StateHash::new();
                hash.word(figure);
                let mut named = false;
                for part in parts {
                    if let Shape::Model { name, .. } = &part.shape {
                        named = true;
                        hash.word(model(name));
                    }
                }
                if named { hash.finish() } else { figure }
            }
            _ => figure,
        }
    }

    pub(super) fn make_shape(&self, shape: &Shape, scale: Vector) -> Result<SharedShape, crate::common::Refusal> {
        match &self.work.shapes {
            Some(shapes) => shapes.make(shape, scale, &self.state.models),
            None => build(shape, scale, &self.state.models),
        }
    }

    /// Remove all that stands for an entity.
    fn forget(&mut self, index: usize) {
        if let Some(link) = &self.state.links[index] {
            self.take_up(link.entity);
        }
        let (state, soft) = self.split();
        let Some(link) = state.links[index].take() else { return };
        state.loose.extend(link.fastened);
        if let Some(handle) = link.collider.as_ref().and_then(|outfit| outfit.handle) {
            state.wake_around(handle);
            state.colliders.remove(handle, &mut state.islands, &mut state.bodies, soft, true);
        }
        if let Some(handle) = link.rigid {
            state.remove_body(handle, soft);
        }
        if link.fastened.is_some() {
            self.forget_steps(link.entity);
        }
    }

    /// The body of an entity and its place.
    fn adopt(&mut self, world: &mut World, entity: Entity, later: &mut Later) {
        let index = entity.index();
        let gravity_scale = |walks: bool, body: &Body| if walks { 0. } else { body.gravity_scale };
        let (state, soft) = self.split();
        if state.links.len() <= index {
            state.links.resize_with(index + 1, || None);
        }
        let known = state.links[index].take();
        let new = known.is_none();
        let mut link = known.unwrap_or_else(|| Box::new(Link::new(entity)));
        link.problems.clear();
        link.name = world.label(entity);
        if !world.has::<Place>(entity) {
            world.insert(entity, Place::default());
        }
        let place = own(world, entity);
        let parent = world.parent(entity).map(Entity::to_bits);
        let moved = new || parent != link.parent || place != link.place;
        link.parent = parent;
        link.place = place;
        let (mut pose, scale) = global(world, entity);
        if !(place_is_finite(&place) && pose.is_finite() && is_near(pose.translation) && scale.is_finite()) {
            let fix = "check how the transform is calculated; until then the physics keeps the old place";
            let cause = "its transform is too far away or has a value that is not a number";
            link.problems.push(link.problem(cause, fix));
            pose = link.pose;
        } else {
            link.scale = scale;
        }

        let walks = world.has::<Character>(entity);
        let body = world.get::<Body>(entity).cloned();
        later.iterations_changed |=
            body.as_ref().map_or(0, extra_iterations) != link.body.as_ref().map_or(0, extra_iterations);
        if walks && body.is_some() {
            let fix = "remove the body: a character moves by itself";
            link.problems.push(link.problem("it has a character and a body", fix));
        }
        let kind = if walks { Some(BodyKind::Kinematic) } else { body.as_ref().map(|body| body.kind) };
        link.walks = walks;
        if kind.is_none()
            && let Some(handle) = link.rigid.take()
        {
            state.remove_body(handle, soft);
        }
        if let Some(kind) = kind {
            let handle = *link.rigid.get_or_insert_with(|| {
                state.bodies.insert(RigidBodyBuilder::fixed().pose(pose).user_data(entity.to_bits().into()))
            });
            let rigid = &mut state.bodies[handle];
            let kind = match kind {
                BodyKind::Dynamic => RigidBodyType::Dynamic,
                BodyKind::Kinematic => RigidBodyType::KinematicPositionBased,
                BodyKind::Fixed => RigidBodyType::Fixed,
            };
            if rigid.body_type() != kind {
                rigid.set_body_type(kind, true);
                later.heavy.insert(index);
                link.awake = true;
            }
            let group = body.as_ref().and_then(group_of);
            if group != link.body.as_ref().and_then(group_of) {
                rigid.user_data = u128::from(link.entity) | u128::from(group.map_or(0, Entity::to_bits)) << 64;
                let limb = is_limb(rigid);
                for &handle in rigid.colliders() {
                    if let Some(solid) = state.colliders.get_mut(handle) {
                        set_hooks(solid, group.is_some(), limb);
                        // Changing hooks alone does not invalidate an existing contact.
                        solid.set_shape(solid.shared_shape().clone());
                    }
                }
            }
            if let Some(now) = &body
                && link.body != body
            {
                // Whatever has changed, let it show what it does.
                rigid.wake_up(true);
                let was = link.body.as_ref();
                let still = Point::ZERO;
                let velocity = if now.velocity.is_finite() { now.velocity } else { still };
                let spin = if spin_is_finite(now.spin) { now.spin } else { Spin::default() };
                if velocity != now.velocity || spin != now.spin {
                    let fix = "check how the velocity is calculated; until then it counts as 0";
                    link.problems.push(link.problem("the velocity of its body is not a number", fix));
                }
                if kind == RigidBodyType::Dynamic {
                    let locks = was.is_none_or(|was| was.lock != now.lock);
                    let (free, turn) = unlocked(now, velocity, spin);
                    if locks || was.map_or(still, |was| was.velocity) != velocity {
                        rigid.set_linvel(inward(free), true);
                    }
                    if locks || was.map_or(Spin::default(), |was| was.spin) != spin {
                        rigid.set_angvel(spin_inward(turn), true);
                    }
                }
                rigid.set_gravity_scale(gravity_scale(walks, now), true);
                rigid.set_linear_damping(now.damping.max(0.));
                rigid.set_angular_damping(now.spin_damping.max(0.));
                rigid.set_locked_axes(locked(now), true);
                rigid.enable_ccd(now.continuous);
                rigid.set_additional_solver_iterations(extra_iterations(now));
                let rest = rigid.activation_mut();
                let (slow, turning) = if now.can_sleep {
                    (
                        RigidBodyActivation::default_normalized_linear_threshold(),
                        RigidBodyActivation::default_angular_threshold(),
                    )
                } else {
                    (-1., -1.)
                };
                (rest.normalized_linear_threshold, rest.angular_threshold) = (slow, turning);
                if was.is_none_or(|was| {
                    was.mass != now.mass || was.density != now.density || inertia(was) != inertia(now)
                }) {
                    later.heavy.insert(index);
                }
                link.awake = true;
            }
            match kind {
                RigidBodyType::Dynamic if !moved => {
                    // Those above it moved. A body is where the world is: only its transform changes.
                    let place = seen_from_parent(world, entity, rigid.position(), place);
                    if place != link.place {
                        link.place = place;
                        world.insert(entity, place);
                    }
                }
                // `drive` brings it there in the next step, so that it pushes what is in its way.
                RigidBodyType::KinematicPositionBased if !walks && !new => {}
                _ if moved || pose != link.pose => {
                    rigid.set_position(pose, true);
                    link.pose = pose;
                    link.awake = true;
                    later.bodies.push(handle);
                    let solids = rigid.colliders().to_vec();
                    solids.into_iter().for_each(|solid| state.wake_around(solid));
                }
                _ => {}
            }
        }
        link.body = body;
        if link.rigid.is_none() {
            link.pose = pose;
        }
        self.state.links[index] = Some(link);
    }

    /// The nearest body at or above an entity.
    pub(super) fn carrier(&self, world: &World, entity: Entity) -> Option<Entity> {
        let mut next = Some(entity);
        while let Some(entity) = next {
            if self.link(entity).is_some_and(|link| link.rigid.is_some()) {
                return Some(entity);
            }
            next = world.parent(entity);
        }
        None
    }

    /// The collider of an entity.
    fn dress(
        &mut self,
        world: &mut World,
        entity: Entity,
        careful: bool,
        prepared: &PreparedColliders,
        later: &mut Later,
    ) {
        let carrier = self.carrier(world, entity);
        let rigid = carrier.and_then(|carrier| self.link(carrier)?.rigid);
        let index = entity.index();
        let Some(mut link) = self.state.links[index].take() else { return };
        if link.walks && !world.has::<Collider>(entity) {
            world.insert(entity, Collider::capsule(0.35 * self.unit, 1.8 * self.unit));
        }
        let mut outfit = link.collider.take();
        if let Some(collider) = world.get::<Collider>(entity) {
            let place = carrier.map_or_else(|| (link.pose, link.scale), |carrier| relative(world, entity, carrier));
            link.collider =
                Some(self.fit(&mut link, collider, outfit.take(), (carrier, rigid), place, careful, prepared, later));
        }
        // It has no collider any more.
        if let Some(old) = outfit {
            self.undress(link.entity, &old, later);
        }
        self.state.links[index] = Some(link);
    }

    fn undress(&mut self, entity: u64, outfit: &Outfit, later: &mut Later) {
        self.leave_tiles(entity, later);
        self.take_off(entity, outfit, later);
    }
    fn leave_tiles(&mut self, entity: u64, later: &mut Later) {
        later.left.extend(self.take_up(entity).into_iter().map(|tile| (tile, entity)));
    }
    fn take_off(&mut self, entity: u64, outfit: &Outfit, later: &mut Later) {
        later.left.extend(outfit.handle.map(|handle| (handle, entity)));
        later.heavy.extend(outfit.carrier.map(|carrier| Entity::from_bits(carrier).index()));
        let (state, soft) = self.split();
        if let Some(handle) = outfit.handle {
            state.wake_around(handle);
            state.colliders.remove(handle, &mut state.islands, &mut state.bodies, soft, true);
        }
    }

    /// For ground below a mirrored parent: what turns it, and the scale that is left.
    pub(super) fn upright(&self, shape: &Shape, turn: Rotation, scale: Vector) -> Option<(Rotation, Vector)> {
        let Shape::Model { name, .. } = shape else { return None };
        upright(self.state.models.get(name)?, turn, scale)
    }

    #[allow(clippy::too_many_arguments)]
    fn fit(
        &mut self,
        link: &mut Link,
        collider: &Collider,
        old: Option<Outfit>,
        (carrier, rigid): (Option<Entity>, Option<RigidBodyHandle>),
        (seen, scale): (Pose, Vector),
        careful: bool,
        prepared: &PreparedColliders,
        later: &mut Later,
    ) -> Outfit {
        let (mut within, mut scale) = scaled(scale, &offset(collider));
        if let Some((half, now)) = self.upright(&collider.shape, link.pose.rotation * within.rotation, scale) {
            (within.rotation, scale) = (within.rotation * half, now);
        }
        let pose = seen * within;
        let glance = figure(&collider.shape, true);
        let carrier_bits = carrier.map(Entity::to_bits);
        let shape = match &old {
            Some(old) if old.glance == glance && !careful => old.shape,
            _ => self.full_figure(&collider.shape),
        };
        let mut outfit =
            Outfit { glance, shape, look: look(collider), scale, carrier: carrier_bits, handle: None, origin: None };
        let known = |handle: &ColliderHandle| self.state.colliders.contains(*handle);
        let handle = old.as_ref().and_then(|old| old.handle).filter(known);
        // A collider cannot go over to another body.
        let handle = match &old {
            Some(old) if old.carrier != carrier_bits => {
                self.undress(link.entity, old, later);
                None
            }
            _ => handle,
        };
        let refuse = |this: &mut Self, link: &mut Link, cause: String, fix: String, later: &mut Later| {
            link.problems.push(link.problem(cause, fix));
            this.undress(link.entity, &Outfit { handle, ..outfit.clone() }, later);
        };
        if !(pose.is_finite() && is_near(pose.translation) && scale.is_finite()) {
            let fix = "check how its offset and transform are calculated".to_owned();
            refuse(self, link, "the place of its collider is too far away or not a number".into(), fix, later);
            return outfit;
        }

        let is_tiled = self.has_tiles_of(&collider.shape);
        let shaped = old.as_ref().is_some_and(|old| old.shape == shape && old.scale == scale);
        let make = || {
            prepared
                .get(&collider.shape, shape, scale, &self.state.models)
                .map_or_else(|| self.make_shape(&collider.shape, scale), Ok)
        };
        let made = match build_if(!is_tiled && (handle.is_none() || !shaped), make) {
            Ok(made) => made,
            Err((cause, fix)) => {
                refuse(self, link, cause, fix, later);
                return outfit;
            }
        };
        let origin = match (&collider.shape, &old) {
            (_, Some(old)) if made.is_none() => old.origin.clone(),
            (Shape::Model { name, hull }, _) => self.state.models.get(name).map(|model| {
                Origin { name: name.clone(), hull: *hull, model: std::sync::Arc::downgrade(model) }.into()
            }),
            _ => None,
        };
        let kind = rigid.map_or(RigidBodyType::Fixed, |rigid| self.state.bodies[rigid].body_type());
        if kind == RigidBodyType::Dynamic && !is_hollow(&collider.shape) {
            let shape = made.as_ref().or_else(|| Some(self.state.colliders.get(handle?)?.shared_shape()));
            let size = shape.map_or(Vector::ZERO, |shape| shape.compute_local_aabb().extents());
            let (long, thick) = (size.max_element(), size.min_element());
            let most = LONGEST * self.parameters().length_unit;
            if long > most && long > THIN * thick {
                let fix = format!("make it shorter than {most}, or give it a fixed or kinematic body");
                refuse(self, link, format!("its body moves, but is {long} long and only {thick} thick"), fix, later);
                return outfit;
            }
        }
        if is_hollow(&collider.shape) && !collider.sensor {
            if link.walks {
                let fix = "give it a capsule, a box or a hull";
                link.problems.push(link.problem("a character cannot walk with a hollow shape", fix));
            } else if kind == RigidBodyType::Dynamic {
                let fix =
                    "use a hull, or attached entities with simple colliders: others get stuck inside a hollow shape";
                link.problems.push(link.problem("its body moves, but the shape is hollow", fix));
            }
        }
        let mut bits = |layers| {
            self.state.layers.learn(layers).unwrap_or_else(|name| {
                let fix = "use fewer names: there can be 32";
                link.problems.push(link.problem(format!("there is no place for the layer `{name}`"), fix));
                0
            })
        };
        let (on, hits) = (bits(&collider.layers), bits(&collider.hits));
        self.state.layers.used |= on;

        let grouped = if carrier_bits == Some(link.entity) {
            link.body.as_ref()
        } else {
            carrier.and_then(|owner| self.link(owner)?.body.as_ref())
        }
        .and_then(group_of)
        .is_some();
        if is_tiled {
            if let Some(handle) = handle {
                self.take_off(link.entity, &Outfit { handle: Some(handle), ..outfit.clone() }, later);
            }
            let same = old.as_ref().is_some_and(|old| old.look == outfit.look && old.scale == scale);
            self.lay(link, collider, rigid, (pose, scale), (on, hits), (grouped, same), prepared, later);
            return outfit;
        }
        self.leave_tiles(link.entity, later);
        let state = &mut *self.state;
        let fresh = handle.is_none();
        let handle = handle.unwrap_or_else(|| {
            let solid = ColliderBuilder::new(made.clone().expect("a new collider has a new shape")).density(0.);
            match rigid {
                Some(rigid) => state.colliders.insert_with_parent(solid.position(pose), rigid, &mut state.bodies),
                None => state.colliders.insert(solid.position(pose)),
            }
        });
        (outfit.handle, outfit.origin) = (Some(handle), origin);
        let changed = fresh || !shaped || old.as_ref().is_none_or(|old| old.look != outfit.look);
        let solid = state.colliders.get_mut(handle).expect("it was just found or made");
        let place = solid.position_wrt_parent().unwrap_or(solid.position());
        let moved = old.is_some() && *place != pose;
        if moved && rigid.is_some() {
            solid.set_position_wrt_parent(pose);
        } else if moved {
            solid.set_position(pose);
        }
        if changed {
            // Also when only the friction is new: Rapier keeps that of a contact until the shape changes.
            match made {
                Some(made) if !fresh => state.reshaped.set(handle, solid, made),
                made => solid.set_shape(made.unwrap_or_else(|| solid.shared_shape().clone())),
            }
            dress_solid(solid, collider, link, (on, hits));
            let limb = rigid.is_some_and(|rigid| is_limb(&state.bodies[rigid]));
            if grouped || limb {
                set_hooks(solid, grouped, limb);
            }
        }
        if changed || moved {
            later.colliders.push(handle);
            later.heavy.extend(carrier.map(Entity::index));
            state.wake_around(handle);
        }
        outfit
    }

    /// Share the mass of a body out over its colliders.
    fn weigh(&mut self, index: usize) {
        let unit = self.unit;
        let state = &mut *self.state;
        let Some(link) = state.links.get_mut(index).and_then(Option::as_deref_mut) else { return };
        let Some(rigid) = link.rigid.and_then(|handle| state.bodies.get_mut(handle)) else { return };
        let Some(body) = link.body.as_ref().filter(|_| rigid.is_dynamic()) else { return };
        let mut volumes = Vec::new();
        let mut radius = 0f32;
        for handle in rigid.colliders() {
            let solid = &state.colliders[*handle];
            let hollow = solid.shape().as_composite_shape().is_some() && solid.shape().as_compound().is_none();
            let volume = if solid.is_sensor() || hollow { 0. } else { solid.shape().mass_properties(1.).mass() };
            volumes.push((*handle, volume));
            radius = radius.max(solid.shape().compute_local_bounding_sphere().radius);
        }
        let volume: f32 = volumes.iter().map(|(_, volume)| volume).sum();
        let sane = |value: f32| value.is_finite() && value > 0.;
        let given = body.density.unwrap_or(body.mass);
        let given = if sane(given) {
            given
        } else {
            link.problems.push(link.problem(format!("a mass of {given} is not possible"), "give it a mass above 0"));
            1.
        };
        let solid = sane(volume);
        let density = if !solid { 0. } else { body.density.map_or(given / volume, |_| given) };
        for (handle, volume) in volumes {
            let density = if volume > 0. { density } else { 0. };
            if state.colliders[handle].density() != density {
                state.colliders.get_mut(handle).expect("it is there").set_density(density);
            }
        }
        let radius = if radius > 0. { radius } else { unit / 2. };
        let mut extra = if solid { MassProperties::default() } else { like_a_ball(given, radius) };
        let spin = inertia(body);
        if !spin.is_finite() || spin < 0. {
            link.problems
                .push(link.problem(format!("its extra inertia is {spin}"), "use zero or a positive number in kg m²"));
        } else if spin > 0. {
            add_inertia(&mut extra, spin);
        }
        rigid.set_additional_mass_properties(extra, true);
        rigid.recompute_mass_properties_from_colliders(&state.colliders);
    }
}

/// The parts of a group can pass through each other. A limb looks ahead, and goes through one-way platforms whole.
pub(super) fn set_hooks(solid: &mut Solid, grouped: bool, limb: bool) {
    let mut hooks = solid.active_hooks();
    hooks.set(ActiveHooks::FILTER_CONTACT_PAIRS | ActiveHooks::FILTER_INTERSECTION_PAIR, grouped || limb);
    if limb {
        hooks |= ActiveHooks::MODIFY_SOLVER_CONTACTS;
    }
    solid.set_active_hooks(hooks);
}

/// `None` when it is not needed.
fn build_if<T, E>(needed: bool, make: impl FnOnce() -> Result<T, E>) -> Result<Option<T>, E> {
    if needed { make().map(Some) } else { Ok(None) }
}

pub(super) fn dress_solid(solid: &mut Solid, collider: &Collider, link: &Link, (on, hits): (u32, u32)) {
    let or = |value: f32, instead: f32| if value.is_finite() { value.max(0.) } else { instead };
    solid.set_friction(or(collider.friction, 0.6));
    solid.set_friction_combine_rule(CoefficientCombineRule::GeometricMean);
    solid.set_restitution(or(collider.restitution, 0.));
    solid.set_restitution_combine_rule(CoefficientCombineRule::Max);
    solid.set_sensor(collider.sensor);
    let (on, hits) = (Group::from_bits_retain(on), Group::from_bits_retain(hits));
    solid.set_collision_groups(InteractionGroups::new(on, hits, InteractionTestMode::And));
    solid.set_active_events(ActiveEvents::COLLISION_EVENTS);
    solid.set_active_collision_types(notices(collider.sensor, link.walks));
    let one_way = if collider.one_way { ActiveHooks::MODIFY_SOLVER_CONTACTS } else { ActiveHooks::empty() };
    solid.set_active_hooks(one_way);
    solid.user_data = u128::from(link.entity) | u128::from(collider.one_way) << 64;
}

impl State {
    /// Its colliders go at once, so that no question finds them.
    fn remove_body(&mut self, handle: RigidBodyHandle, soft: &mut SoftBodySet) {
        for solid in self.bodies.get(handle).map(|body| body.colliders().to_vec()).unwrap_or_default() {
            self.wake_around(solid);
            self.colliders.remove(solid, &mut self.islands, &mut self.bodies, soft, true);
        }
        if self.bodies.get(handle).is_some_and(is_limb) {
            self.limbs = None;
        }
        self.gone.push(handle);
    }

    /// Wake what touches a collider, because it is about to change.
    pub fn wake_around(&mut self, handle: ColliderHandle) {
        for pair in self.narrow.contact_pairs_with(handle) {
            let other = if pair.collider1 == handle { pair.collider2 } else { pair.collider1 };
            if let Some(body) = self.colliders.get(other).and_then(Solid::parent) {
                self.islands.wake_up(&mut self.bodies, body, true);
            }
        }
    }
}

#[test]
fn sync_follows_sparse_parts_and_old_links() {
    let (mut world, mut physics) = (World::new(), Physics::new());
    let slots: Vec<_> = (0..257).map(|_| world.spawn_unnamed()).collect();
    let [parent, shape, walker, joint, last] = [0, 63, 64, 128, 256].map(|i| slots[i]);
    world.with(parent, Body::fixed()).with(shape, Collider::ball(1.));
    world.with(walker, Character::default()).with(joint, Joint::default()).with(last, Body::dynamic());
    physics.sync(&mut world);
    assert!(world.has::<Place>(joint) && world.has::<Collider>(walker));
    assert_eq!(physics.link(shape).unwrap().collider.as_ref().unwrap().carrier, None);
    world.attach(shape, Some(parent)).unwrap();
    world.rename(parent, "carrier");
    world.remove::<Joint>(joint);
    world.attach(joint, Some(parent)).unwrap();
    world.despawn(last);
    world.despawn(walker);
    let next = world.spawn_unnamed();
    assert_eq!(next.index(), walker.index());
    world.insert(next, Body::fixed());
    physics.sync(&mut world);
    assert_eq!(physics.link(parent).unwrap().name, "carrier");
    assert_eq!(physics.link(shape).unwrap().collider.as_ref().unwrap().carrier, Some(parent.to_bits()));
    assert!(physics.link(joint).is_none() && physics.link(last).is_none() && physics.link(walker).is_none());
    assert!(physics.link(next).unwrap().rigid.is_some() && !world.has::<Collider>(next));
    world.attach(shape, None).unwrap();
    physics.sync(&mut world);
    assert_eq!(physics.link(shape).unwrap().collider.as_ref().unwrap().carrier, None);
}

#[test]
fn sync_removes_the_last_part_even_when_the_whole_column_is_emptied() {
    let (mut world, mut physics) = (World::new(), Physics::new());
    for _ in 0..129 {
        let entity = world.spawn_unnamed();
        world.with(entity, Body::fixed()).with(entity, Collider::ball(1.));
    }
    physics.sync(&mut world);
    assert_eq!(physics.state.colliders.len(), 129);
    for entity in world.having::<&Body>() {
        world.remove::<Body>(entity);
        world.remove::<Collider>(entity);
    }
    physics.step(&mut world);
    assert!(physics.state.colliders.is_empty() && physics.state.bodies.is_empty());
    assert!(physics.state.links.iter().all(Option::is_none));
}

#[test]
fn a_wall_below_something_is_only_looked_at_when_that_changes() {
    let (mut world, mut physics) = (World::new(), Physics::new());
    let [house, floor, wall, other] = ["house", "floor", "wall", "other"].map(|name| world.spawn(name));
    let at = |metres: f64| Place { position: Point::UP * metres, ..Place::default() };
    world.with(house, at(1.)).with(floor, at(2.)).with(wall, at(3.)).with(wall, Collider::ball(1.));
    world.attach(floor, Some(house)).unwrap();
    world.attach(wall, Some(floor)).unwrap();
    physics.sync(&mut world);
    let mut looks = |change: &dyn Fn(&mut World)| {
        change(&mut world);
        let todo = physics.compare(&mut world, false).0.contains(&wall);
        physics.sync(&mut world);
        assert!(!physics.compare(&mut world, false).0.contains(&wall) || world.has::<Body>(house));
        todo
    };
    assert!(!looks(&|_| {}));
    assert!(!looks(&|world| drop(world.rename(house, "home"))));
    assert!(!looks(&|world| _ = world.insert(other, at(9.))));
    assert!(looks(&|world| _ = world.insert(house, at(4.))));
    assert!(looks(&|world| world.get_mut::<Place>(floor).unwrap().scale *= 2.));
    assert!(looks(&|world| world.attach(floor, Some(other)).unwrap()));
    assert!(looks(&|world| world.attach(wall, Some(other)).unwrap()));
    assert!(looks(&|world| world.attach(wall, Some(floor)).unwrap()));
    assert!(looks(&|world| drop(world.rename(wall, "door"))));
    assert!(looks(&|world| drop(world.rename(wall, ""))));
    world.attach(floor, Some(house)).unwrap();
    physics.sync(&mut world);
    // What belongs to a body is looked at in every step, and once more when the body goes.
    world.insert(house, Body::fixed());
    for _ in 0..2 {
        assert!(physics.compare(&mut world, false).0.contains(&wall));
        physics.sync(&mut world);
    }
    world.remove::<Body>(house);
    assert!(physics.compare(&mut world, false).0.contains(&wall));
    physics.sync(&mut world);
    assert!(physics.compare(&mut world, false).0.is_empty());
}

#[test]
fn what_is_left_out_is_what_a_look_at_all_would_not_change() {
    use agentengine_reflect::state_hash;
    use agentengine_world::Random;

    let near = |random: &mut Random| Point::UP * random.range(-3., 3.) + Point::RIGHT * random.range(-3., 3.);
    let change =
        |world: &mut World, random: &mut Random| {
            let all: Vec<Entity> = world.entities().collect();
            let (one, two) = (*random.pick(&all).unwrap(), *random.pick(&all).unwrap());
            match random.whole(0, 13) {
                0 | 1 => _ = world.insert(one, Place { position: near(random), ..Place::default() }),
                2 => world.get_mut::<Place>(one).into_iter().for_each(|place| place.scale *= 1.5),
                3 | 4 => drop(world.attach(one, Some(two))),
                5 => drop(world.attach(one, None)),
                6 => drop(world.insert(one, Collider::ball(random.range(0.2, 1.) as f32))),
                7 => drop(world.remove::<Collider>(one)),
                8 => drop(world.insert(
                    one,
                    [Body::fixed(), Body::dynamic(), Body::kinematic()][random.whole(0, 2) as usize].clone(),
                )),
                9 => drop(world.remove::<Body>(one)),
                10 => drop(world.rename(one, ["", "a", "b"][random.whole(0, 2) as usize])),
                11 if random.chance(0.3) => drop(world.insert(one, Character::default())),
                12 => drop(world.remove::<Character>(one)),
                13 if all.len() > 12 => drop(world.despawn(one)),
                _ => drop(world.spawn_unnamed()),
            }
        };
    let mut left_out = 0;
    for seed in 0..40 {
        let mut random = Random::new(seed);
        let (mut world, mut physics) = (World::new(), Physics::new());
        for i in 0..24 {
            let one = world.spawn_unnamed();
            world.with(one, Place { position: near(&mut random), ..Place::default() });
            if i % 2 == 0 {
                world.insert(one, Collider::ball(0.5));
            }
        }
        let (mut other, mut thorough) = (world.clone(), physics.clone());
        let mut kept = (world.clone(), physics.clone());
        for step in 0..60 {
            let mut same = random.clone();
            (0..random.whole(0, 2)).for_each(|_| change(&mut world, &mut random));
            (0..same.whole(0, 2)).for_each(|_| change(&mut other, &mut same));
            // Another name makes it look at one again.
            let attached = thorough.state.links.iter_mut().flatten().filter(|link| link.parent.is_some());
            attached.for_each(|link| link.name.clear());
            left_out += thorough.compare(&mut other, false).0.len() - physics.compare(&mut world, false).0.len();
            if random.chance(0.5) {
                physics.sync(&mut world);
                thorough.sync(&mut other);
            } else {
                physics.step(&mut world);
                thorough.step(&mut other);
                // Before the step Rapier also knows which colliders somebody has asked for, changed or not.
                assert_eq!(state_hash(&physics), state_hash(&thorough), "seed {seed}, step {step}");
            }
            assert_eq!(state_hash(&world), state_hash(&other), "seed {seed}, step {step}");
            // Back to a moment before, as a game does that guesses ahead.
            match random.whole(0, 9) {
                0 => kept = (world.clone(), physics.clone()),
                1 => {
                    (world, physics) = (kept.0.clone(), kept.1.clone());
                    (other, thorough) = (kept.0.clone(), kept.1.clone());
                }
                _ => {}
            }
        }
    }
    assert!(left_out > 1000, "{left_out}");
}
