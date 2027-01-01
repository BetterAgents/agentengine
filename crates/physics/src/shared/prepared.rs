//! Immutable parts of colliders, before there are entities or handles in the receiving world.
use super::dim::*;
use super::shape::{is_near, same_model, scaled};
use super::sync::{global, relative};
use super::{Body, Character, Collider, Physics, Shape};
use crate::common::{Model, Models};
use agentengine_core::Fault;
use agentengine_world::World;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) type Key = (u64, [u32; Vector::ZERO.to_array().len()]);

/// The expensive part of making colliders. Clones share it. Only [`Physics::sync_prepared`]
/// gives anything a handle or learns a layer, in the same order as [`Physics::sync`].
#[derive(Clone, Debug, Default)]
pub struct PreparedColliders {
    pub(super) shapes: BTreeMap<Key, Arc<Prepared>>,
    /// The last version of each name, in the order that the caller combined the cells.
    pub(super) models: Models<Point>,
    pub(super) tiles: super::tiles::Sheets,
    /// See [`may_change`](Self::may_change).
    pub(super) may_change: bool,
}

#[derive(Debug)]
pub(super) struct Prepared {
    source: Shape,
    pub(super) models: Models<Point>,
    pub(super) made: SharedShape,
}

impl Physics {
    /// On a worker, give a local physics the models of a cell and prepare its colliders.
    /// Entity numbers in this world need have nothing to do with those at installation.
    pub fn prepare_colliders(&self, world: &World) -> agentengine_core::Result<PreparedColliders> {
        let mut ready = PreparedColliders::default();
        for (entity, collider) in world.all::<Collider>() {
            let carrier = std::iter::successors(Some(entity), |e| world.parent(*e))
                .find(|e| world.has::<Body>(*e) || world.has::<Character>(*e));
            let (_, scale) = carrier.map_or_else(|| global(world, entity), |parent| relative(world, entity, parent));
            let turn = || global(world, entity).0.rotation * offset(collider).rotation;
            let scale = self.upright(&collider.shape, turn(), scale).map_or(scale, |(_, scale)| scale);
            ready.add(self, collider, outward(scale)).map_err(|fault| Fault {
                cause: format!("collider of `{}`: {}", world.label(entity), fault.cause),
                ..fault
            })?;
        }
        Ok(ready)
    }
}

impl PreparedColliders {
    /// Prepare one collider at its scale in the world. The physics supplies any named models.
    /// The same shape at the same scale only needs building once.
    pub fn add(&mut self, physics: &Physics, collider: &Collider, scale: Point) -> agentengine_core::Result<()> {
        let (pose, scale) = scaled(inward(scale), &offset(collider));
        if !(pose.is_finite() && is_near(pose.translation) && scale.is_finite()) {
            return Err(
                Fault::new("the place of a collider is too far away or not a number").fix("check its offset and scale")
            );
        }
        if self.add_tiles_of(physics, &collider.shape, scale)? {
            return Ok(());
        }
        self.build(physics, &collider.shape, scale)
    }
    pub(super) fn build(&mut self, physics: &Physics, source: &Shape, scale: Vector) -> agentengine_core::Result<()> {
        let hash = physics.full_figure(source);
        let models = &physics.state.models;
        let mut used = Models::new();
        let mut keep = |shape: &Shape| {
            if let Shape::Model { name, .. } = shape
                && let Some(model) = models.get(name)
            {
                used.insert(name.clone(), model.clone());
            }
        };
        keep(source);
        // A compound can contain simple shapes, including a model's hull, but no other compound.
        if let Shape::Compound { parts } = source {
            parts.iter().for_each(|piece| keep(&piece.shape));
        }
        if self.get(source, hash, scale, models).is_none() {
            let made = physics.make_shape(source, scale).map_err(|(cause, fix)| Fault::new(cause).fix(fix))?;
            let prepared = Prepared { source: source.clone(), models: used.clone(), made };
            self.shapes.insert((hash, scale.to_array().map(f32::to_bits)), Arc::new(prepared));
        }
        self.models.extend(used);
        Ok(())
    }

    /// The points and triangles of a model without any collider. Those that use it are built when they are needed.
    pub fn add_model(&mut self, name: &str, points: Vec<Point>, triangles: Vec<[u32; 3]>) {
        self.models.insert(name.to_owned(), Model::new(points, triangles).into());
    }

    /// For models that a function of the game makes, both when they are installed and in the answer of a
    /// [`ColliderResolver`](super::ColliderResolver): it can be another function than when the save was made. Then the models of now count, or none, the reader has a note in place of
    /// a fault, and the next sync gives their colliders the new shape.
    pub fn may_change(mut self) -> Self {
        self.may_change = true;
        self
    }

    /// The same without some of its models, for which another batch is the source.
    pub fn without(mut self, is_other: impl Fn(&str) -> bool) -> Self {
        self.models.retain(|name, _| !is_other(name));
        self.tiles.leave(&is_other);
        self
    }

    /// Whether both batches supply the same named points and triangles.
    /// A reloaded batch can keep its active model sources only in that case.
    pub fn same_models(&self, other: &Self) -> bool {
        self.models.len() == other.models.len()
            && self.models.iter().all(|(name, model)| other.models.get(name).is_some_and(|it| same_model(model, it)))
    }

    /// The same as [`Physics::model_hash`] for a model of this batch.
    pub fn model_hash(&self, name: &str) -> Option<u64> {
        self.models.get(name).map(|model| model.hash)
    }

    /// Give a physics the named models used here. Like [`Physics::add_model`], this replaces
    /// an older model of the same name. Omit this when the physics already has its own models.
    pub fn install_models(&self, physics: &mut Physics) {
        for (name, model) in &self.models {
            physics.put_model(name, model.clone());
        }
        self.tiles.install(physics);
    }

    /// Combine the work of several cells for one sync. The cells can be dropped afterwards.
    /// For [`install_models`](Self::install_models), the last version added for each name wins.
    pub fn extend(&mut self, other: &Self) {
        self.models.extend(other.models.clone());
        self.tiles.extend(&other.tiles);
        self.shapes.extend(other.shapes.iter().map(|(key, shape)| (*key, shape.clone())));
    }

    pub(super) fn get(&self, shape: &Shape, hash: u64, scale: Vector, models: &Models<Point>) -> Option<SharedShape> {
        let found = self.shapes.get(&(hash, scale.to_array().map(f32::to_bits)))?;
        let same = |(name, model)| models.get(name).is_some_and(|current| same_model(current, model));
        (found.source == *shape && found.models.iter().all(same)).then(|| found.made.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::{save, state_hash};
    use agentengine_world::Entity;

    fn installed(physics: &Physics, entity: Entity) -> &SharedShape {
        let handle = physics.link(entity).unwrap().collider.as_ref().unwrap().handle.unwrap();
        physics.state.colliders[handle].shared_shape()
    }

    #[test]
    fn only_geometry_and_scale_decide_what_can_be_shared() {
        let mut worker = World::new();
        for name in ["one", "two"] {
            let entity = worker.spawn(name);
            worker.with(entity, Collider::ball(1.));
        }
        let source = Physics::new();
        let ready = source.prepare_colliders(&worker).unwrap();
        assert_eq!(ready.shapes.len(), 1);
        let held = &ready.shapes.values().next().unwrap().made;
        let mut both = PreparedColliders::default();
        both.extend(&ready);
        let mut world = World::new();
        world.spawn("elsewhere");
        let parent = world.spawn("parent");
        let a = world.spawn("attached");
        let b = world.spawn("still");
        world.with(parent, Body::dynamic());
        world.attach(a, Some(parent)).unwrap();
        world.with(a, Collider::ball(1.).at(Point::RIGHT).on("prop"));
        world.with(b, Collider::ball(1.).sensor().on("sensor"));
        let (mut physics, mut other) = (Physics::new(), Physics::new());
        other.sync(&mut world.clone());
        physics.sync_prepared(&mut world, &both);
        for entity in [a, b] {
            assert!(Arc::ptr_eq(&held.0, &installed(&physics, entity).0));
        }
        assert_eq!(save(&physics), save(&other));
        assert_eq!(state_hash(&physics), state_hash(&other));

        world.get_mut::<Place>(parent).unwrap().scale = Point::ONE * 2.;
        world.insert(b, Collider::ball(0.5));
        other.sync(&mut world.clone());
        physics.sync_prepared(&mut world, &ready);
        for entity in [a, b] {
            assert!(!Arc::ptr_eq(&held.0, &installed(&physics, entity).0));
        }
        assert_eq!(save(&physics), save(&other));
    }

    #[test]
    fn model_equality_checks_names_points_and_triangle_order() {
        let batch = |name: &str, width, triangle| {
            let mut physics = Physics::new();
            physics.add_model(name, vec![Point::ZERO, Point::RIGHT * width, Point::UP], vec![triangle]);
            let mut ready = PreparedColliders::default();
            ready.models.insert(name.to_owned(), physics.state.models[name].clone());
            ready
        };
        let first = batch("floor", 1., [0, 1, 2]);
        assert!(first.same_models(&batch("floor", 1., [0, 1, 2])));
        assert!(!first.same_models(&batch("wall", 1., [0, 1, 2])));
        assert!(!first.same_models(&batch("floor", 2., [0, 1, 2])));
        assert!(!first.same_models(&batch("floor", 1., [0, 2, 1])));
        assert!(!first.same_models(&PreparedColliders::default()));
    }

    #[test]
    fn geometry_faults_name_the_entity_and_reject_the_batch() {
        let mut world = World::new();
        let bad = world.spawn("bad");
        world.with(bad, Collider::ball(-1.));
        let fault = Physics::new().prepare_colliders(&world).unwrap_err();
        assert!(fault.cause.contains("bad") && fault.cause.contains("radius") && !fault.fix.is_empty());
    }
}
