//! A model has two large representations, the original points and Rapier's built shape.
//! Keep all the state around the shape, including the arena slots and pending changes.
use super::dim::*;
use super::look::{Packed, damaged};
use super::physics::State;
use super::prepared::Key;
use super::shape::same_model;
use super::{Body, Physics, PreparedColliders};
use crate::codec;
use crate::common::{BodyKind, Model, Models};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Reader, StateHash, closest};
use agentengine_world::Entity;
use rapier::geometry::Collider as Solid;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

// The first word of a body in the packed solver used to be BodyKind. Keep those
// three tags, and with them the exact bytes and hashes of ordinary bodies. Only
// the fourth tag carries the new settings. The world saves Body through Reflect.
#[derive(Serialize, Deserialize)]
enum BodyTag {
    Dynamic,
    Kinematic,
    Fixed,
    Tuned { kind: BodyKind, iterations: u32, inertia: f32, group: Option<u64> },
}

pub(super) mod stored_body {
    use super::*;

    pub fn serialize<S: Serializer>(body: &Option<Body>, to: S) -> std::result::Result<S::Ok, S::Error> {
        body.as_ref()
            .map(|body| {
                let tag = if body.iterations == 0 && body.inertia.to_bits() == 0 && body.group.is_none() {
                    match body.kind {
                        BodyKind::Dynamic => BodyTag::Dynamic,
                        BodyKind::Kinematic => BodyTag::Kinematic,
                        BodyKind::Fixed => BodyTag::Fixed,
                    }
                } else {
                    BodyTag::Tuned {
                        kind: body.kind,
                        iterations: body.iterations,
                        inertia: body.inertia,
                        group: body.group.map(Entity::to_bits),
                    }
                };
                (
                    tag,
                    body.velocity,
                    body.spin,
                    body.mass,
                    body.density,
                    body.gravity_scale,
                    body.damping,
                    body.spin_damping,
                    &body.lock,
                    body.continuous,
                    body.can_sleep,
                )
            })
            .serialize(to)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Option<Body>, D::Error> {
        let Some((
            tag,
            velocity,
            spin,
            mass,
            density,
            gravity_scale,
            damping,
            spin_damping,
            lock,
            continuous,
            can_sleep,
        )) = Option::deserialize(from)?
        else {
            return Ok(None);
        };
        let (kind, iterations, inertia, group) = match tag {
            BodyTag::Dynamic => (BodyKind::Dynamic, 0, 0., None),
            BodyTag::Kinematic => (BodyKind::Kinematic, 0, 0., None),
            BodyTag::Fixed => (BodyKind::Fixed, 0, 0., None),
            BodyTag::Tuned { kind, iterations, inertia, group } => {
                (kind, iterations, inertia, group.map(Entity::from_bits))
            }
        };
        Ok(Some(Body {
            kind,
            velocity,
            spin,
            mass,
            density,
            gravity_scale,
            damping,
            spin_damping,
            lock,
            continuous,
            can_sleep,
            iterations,
            inertia,
            group,
        }))
    }
}

/// Rebuilds the batch identified by the key of [`PreparedColliders::install_models_from`].
/// Give the save reader an `Arc<ColliderResolver>` with [`Reader::give`].
pub struct ColliderResolver(Box<dyn Fn(&str) -> Result<PreparedColliders> + Send + Sync>);

impl ColliderResolver {
    /// Called once per distinct key with omitted data when a physics is read. Return a fault
    /// if the inputs are missing or have changed. Copying never calls the resolver.
    pub fn new(resolve: impl Fn(&str) -> Result<PreparedColliders> + Send + Sync + 'static) -> Self {
        Self(Box::new(resolve))
    }
}

/// A key stays active after an edit, so a repeated install cannot undo it. None
/// means the model has been replaced and its geometry is no longer supplied here.
type Batch = BTreeMap<String, Option<u64>>;
type Sources = BTreeMap<Arc<str>, Batch>;

/// Identical models can arrive in several batches, each with different scales or hulls.
#[derive(Clone)]
struct Built {
    keys: BTreeSet<Arc<str>>,
    names: Arc<[String]>,
    made: SharedShape,
}

/// All models at run time. Serialize only the ones for which there is no source.
/// The compact format puts the sources first so they are known before the collider arena.
#[derive(Clone, Default, Deserialize)]
#[serde(transparent)]
pub(super) struct ModelTable {
    all: Models<Point>,
    #[serde(skip)]
    sources: Sources,
    /// How many batches still supply each unchanged model.
    #[serde(skip)]
    owners: BTreeMap<String, usize>,
    #[serde(skip)]
    shapes: BTreeMap<Key, Built>,
}

impl std::ops::Deref for ModelTable {
    type Target = Models<Point>;
    fn deref(&self) -> &Self::Target {
        &self.all
    }
}

impl Serialize for ModelTable {
    fn serialize<S: Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        if self.owners.is_empty() {
            return self.all.serialize(to);
        }
        let count = self.all.len() - self.owners.len();
        let mut map = to.serialize_map(Some(count))?;
        if count != 0 {
            for (name, model) in &self.all {
                if !self.owners.contains_key(name) {
                    map.serialize_entry(name, model)?;
                }
            }
        }
        map.end()
    }
}

impl ModelTable {
    pub(super) fn insert(&mut self, name: String, model: Arc<Model<Point>>) {
        if self.owners.remove(&name).is_some() {
            for batch in self.sources.values_mut() {
                if let Some(hash) = batch.get_mut(&name) {
                    *hash = None;
                }
            }
            self.shapes.retain(|_, shape| !shape.names.contains(&name));
        }
        self.all.insert(name, model);
    }

    fn remember(&mut self, key: Arc<str>, batch: Batch, ready: &PreparedColliders) {
        for (name, hash) in &batch {
            if hash.is_some() {
                *self.owners.entry(name.clone()).or_default() += 1;
            }
        }
        // A combined batch can also have shapes for older versions of these models.
        for (&id, shape) in &ready.shapes {
            let same = |(name, model): (&String, &Arc<Model<Point>>)| {
                matches!(batch.get(name), Some(Some(_)))
                    && self.all.get(name).is_some_and(|known| same_model(known, model))
            };
            if !shape.models.is_empty() && shape.models.iter().all(same) {
                let built = self.shapes.entry(id).or_insert_with(|| Built {
                    keys: BTreeSet::new(),
                    names: shape.models.keys().cloned().collect(),
                    made: shape.made.clone(),
                });
                built.keys.insert(key.clone());
            }
        }
        self.sources.insert(key, batch);
    }
}

impl PreparedColliders {
    /// Like [`install_models`](Self::install_models), but save a stable key in place of
    /// unchanged geometry. Install each complete batch with its own key before combining
    /// batches for [`Physics::sync_prepared`]. A [`ColliderResolver`] must be able to prepare
    /// the same batch from that key. Repeating an active key does nothing, even after edits.
    /// Use a new key for changed inputs. A new version of a name replaces its old sources.
    pub fn install_models_from(&self, physics: &mut Physics, key: &str) {
        self.install_models_from_preserving(physics, key, |_| false);
    }

    /// Like [Self::install_models_from], but keep a runtime model when
    /// the caller knows its file input is unchanged. Such a model stays
    /// inline in saves even if it happens to match the prepared geometry.
    /// Models still owned by other batches share ownership as usual.
    pub fn install_models_from_preserving(&self, physics: &mut Physics, key: &str, mut keep: impl FnMut(&str) -> bool) {
        if self.models.is_empty() || physics.state.models.sources.contains_key(key) {
            return;
        }
        let models = self
            .models
            .iter()
            .map(|(name, model)| {
                let table = &physics.state.models;
                if keep(name) && table.all.contains_key(name) && !table.owners.contains_key(name) {
                    return (name.clone(), None);
                }
                physics.put_model(name, model.clone());
                let matches = physics.state.models.all.get(name).is_some_and(|known| same_model(known, model));
                (name.clone(), matches.then_some(model.hash))
            })
            .collect();
        physics.state.models.remember(Arc::from(key), models, self);
    }
}

impl Physics {
    /// Active keys of [`PreparedColliders::install_models_from`], once each, in sorted order.
    pub fn model_sources(&self) -> impl Iterator<Item = &str> {
        self.state.models.sources.keys().map(AsRef::as_ref)
    }

    /// Release this batch when its colliders leave. Identical models supplied by a
    /// second batch stay until the last key is released. Runtime replacements stay too.
    /// Installing a released key again is a fresh install and can replace those models.
    pub fn release_models_from(&mut self, key: &str) {
        let table = &mut self.state.models;
        let Some(batch) = table.sources.remove(key) else { return };
        for (name, hash) in batch {
            if hash.is_some()
                && let Some(count) = table.owners.get_mut(&name)
            {
                *count -= 1;
                if *count == 0 {
                    table.owners.remove(&name);
                    table.all.remove(&name);
                    self.colliders_seen = None;
                    self.work.unchanged = None;
                }
            }
        }
        table.shapes.retain(|_, shape| {
            shape.keys.remove(key);
            !shape.keys.is_empty()
        });
    }

    /// Forget the models that `keep` does not want, including their sources.
    /// Existing colliders keep their shapes until the next sync.
    pub fn keep_models(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let table = &mut self.state.models;
        let before = table.all.len();
        table.all.retain(|name, _| keep(name));
        if before == table.all.len() {
            return;
        }
        self.colliders_seen = None;
        self.work.unchanged = None;
        if table.sources.is_empty() {
            return;
        }
        table.sources.retain(|_, batch| {
            batch.retain(|name, _| table.all.contains_key(name));
            !batch.is_empty()
        });
        table.owners.retain(|name, _| table.all.contains_key(name));
        table.shapes.retain(|_, shape| shape.names.iter().all(|name| table.owners.contains_key(name)));
    }
}

#[derive(Serialize, Deserialize)]
struct Saved<S = Sources> {
    sources: S,
    /// In collider arena order. Check both the generation of the handle and the
    /// link back to the entity before accepting an omitted shape.
    shapes: Vec<Option<Reference>>,
}

#[derive(Serialize, Deserialize)]
struct Reference {
    handle: ColliderHandle,
    id: Key,
    name: String,
}

impl State {
    fn shape_key(&self, handle: ColliderHandle, solid: &Solid) -> Option<Key> {
        let entity = solid.user_data as u64;
        let link = self.links.get(Entity::from_bits(entity).index())?.as_ref()?;
        let outfit = link.collider.as_ref()?;
        (link.entity == entity && outfit.handle == Some(handle))
            .then(|| (outfit.shape, outfit.scale.to_array().map(f32::to_bits)))
    }
}

impl Packed for State {
    fn prepared(&self) -> Option<(usize, Vec<u8>)> {
        let table = &self.models;
        if table.sources.is_empty() {
            return None;
        }
        let reference = |(handle, solid): (ColliderHandle, &Solid)| {
            let id = self.shape_key(handle, solid)?;
            let built = table.shapes.get(&id)?;
            let actual = solid.shared_shape();
            // A hash finds a candidate, never proof. An ordinary sync may have built
            // the same shape separately. A changed or not-yet-synced one stays inline.
            if !Arc::ptr_eq(&actual.0, &built.made.0) && codec::encode(actual) != codec::encode(&built.made) {
                return None;
            }
            Some(Reference { handle, id, name: built.names.first()?.clone() })
        };
        let shapes = self.colliders.iter().map(reference).collect();
        let saved = Saved { sources: &table.sources, shapes };
        let omit: Vec<_> = saved.shapes.iter().map(Option::is_some).collect();
        Some((table.sources.len(), codec::encode_with_shapes(&(saved, self), &omit)))
    }

    fn hash_models(&self, hash: &mut StateHash) {
        if !self.models.sources.is_empty() {
            // add_model already hashed every point and triangle once.
            codec::hash(&self.models.sources, hash);
        }
    }

    fn resolve(count: usize, mut bytes: &[u8], reader: &Reader) -> Result<Self> {
        let packed = bytes;
        let saved: Saved = codec::prefix(&mut bytes).map_err(|_| damaged())?;
        // A map would otherwise silently discard duplicate names or keys.
        if saved.sources.len() != count
            || saved.sources.values().any(Batch::is_empty)
            || codec::encode(&saved) != packed[..packed.len() - bytes.len()]
        {
            return Err(damaged());
        }
        let mut table = ModelTable::from_sources(saved.sources, reader)?;
        let mut encoded = BTreeMap::new();
        for reference in saved.shapes.iter().flatten() {
            let name = &reference.name;
            let shape =
                table.shapes.get(&reference.id).filter(|shape| shape.names.first() == Some(name)).ok_or_else(|| {
                    Fault::new(format!("the prepared collider for model `{name}` at its saved scale is missing"))
                        .fix("prepare the same models, compound parts and scales as when saving")
                })?;
            encoded.entry(reference.id).or_insert_with(|| codec::encode(&shape.made));
        }
        let shapes: Vec<_> =
            saved.shapes.iter().map(|entry| entry.as_ref().map(|r| encoded[&r.id].as_slice())).collect();
        let mut state: Self = codec::decode_with_shapes(bytes, Some(&shapes)).map_err(|_| damaged())?;
        if state.colliders.len() != saved.shapes.len() || state.models.keys().any(|name| table.all.contains_key(name)) {
            return Err(damaged());
        }
        for ((handle, solid), entry) in state.colliders.iter().zip(saved.shapes) {
            let Some(reference) = entry else { continue };
            if handle != reference.handle || state.shape_key(handle, solid) != Some(reference.id) {
                return Err(damaged());
            }
            // Keep the copy that Rapier just read, so a save after a load shares it too.
            table.shapes.get_mut(&reference.id).ok_or_else(damaged)?.made = solid.shared_shape().clone();
        }
        table.all.append(&mut state.models.all);
        state.models = table;
        Ok(state)
    }
}

impl ModelTable {
    fn from_sources(sources: Sources, reader: &Reader) -> Result<Self> {
        let resolver = reader.context::<ColliderResolver>();
        let mut table = Self::default();
        for (key, batch) in sources {
            if batch.values().all(Option::is_none) {
                table.sources.insert(key, batch);
                continue;
            }
            let resolver = resolver.as_ref().ok_or_else(|| {
                Fault::new(format!("the save needs prepared colliders for `{key}`, but has no ColliderResolver"))
                    .fix("give the save reader an Arc<ColliderResolver> with Reader::give")
            })?;
            let ready = (resolver.0)(&key).map_err(|mut fault| {
                fault.cause = format!("prepared colliders for `{key}`: {}", fault.cause);
                if fault.fix.is_empty() {
                    fault.fix = "prepare the same inputs as when saving".into();
                }
                fault
            })?;
            for (name, hash) in &batch {
                let Some(hash) = hash else { continue };
                let model = ready.models.get(name).ok_or_else(|| {
                    let near = closest(name, ready.models.keys().map(String::as_str));
                    Fault::new(format!("prepared colliders for `{key}` have no model `{name}`"))
                        .fix(format!("prepare the original batch with that model. {near}"))
                })?;
                if model.hash != *hash || table.all.get(name).is_some_and(|other| !same_model(other, model)) {
                    return Err(Fault::new(format!("model `{name}` from `{key}` changed since the save"))
                        .fix("prepare the batch from the same inputs as when saving"));
                }
                table.all.entry(name.clone()).or_insert_with(|| model.clone());
            }
            table.remember(key, batch, &ready);
        }
        Ok(table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Collider;
    use agentengine_core::{Vec2, Vec3};
    use agentengine_world::World;

    fn batch() -> PreparedColliders {
        let (mut worker, mut ready) = (Physics::new(), PreparedColliders::default());
        worker.add_heights("ground", Vec2::splat(4.), 2, &[0., 1., 2., 3.]);
        ready.add(&worker, &Collider::model("ground"), Vec3::ONE).unwrap();
        ready
    }

    #[test]
    fn copies_share_the_geometry_and_the_last_departure_drops_it() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let ground = world.spawn("floor");
        world.with(ground, Collider::model("ground"));
        let ready = batch();
        let model = Arc::downgrade(&ready.models["ground"]);
        let shape = Arc::downgrade(&ready.shapes.values().next().unwrap().made.0);
        ready.install_models_from(&mut physics, "source");
        physics.sync_prepared(&mut world, &ready);
        let mut other = physics.clone();
        drop(ready);
        world.despawn(ground);
        physics.release_models_from("source");
        physics.sync(&mut world);
        assert!(model.upgrade().is_some() && shape.upgrade().is_some());
        other.keep_models(|_| false);
        assert!(model.upgrade().is_none());
        other.sync(&mut world);
        assert!(shape.upgrade().is_none());
    }

    #[test]
    fn a_prepared_save_uses_both_the_sources_and_the_pairs() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let floor = world.spawn("floor");
        let ball = world.spawn("ball");
        let group = Some(floor);
        world.with(floor, Body { group, ..Body::fixed() }).with(floor, Collider::model("ground"));
        world.with(ball, Body { iterations: 4, group, ..Body::dynamic() }).with(ball, Collider::ball(0.3));
        physics.apart(floor, &[(ball, floor)]);
        let ready = batch();
        ready.install_models_from(&mut physics, "source");
        physics.sync_prepared(&mut world, &ready);
        let reader = Reader::tolerant().give(Arc::new(ColliderResolver::new(|_| Ok(batch()))));
        let (count, bytes) = physics.state.prepared().unwrap();
        let state = State::resolve(count, &bytes, &reader).unwrap();
        assert!(!codec::encode(&state.groups).is_empty());
        assert_eq!(codec::encode(&state), codec::encode(&*physics.state));
    }

    #[test]
    fn a_kept_runtime_model_stays_inline_even_when_the_batch_matches() {
        let ready = batch();
        for height in [1., 5.] {
            let mut physics = Physics::new();
            ready.install_models_from(&mut physics, "first");
            physics.add_heights("ground", Vec2::splat(4.), 2, &[0., 7., 2., 3.]);
            physics.add_heights("ground", Vec2::splat(4.), 2, &[0., height, 2., 3.]);
            let own = physics.state.models["ground"].clone();
            ready.install_models_from_preserving(&mut physics, "next", |name| name == "ground");
            assert!(Arc::ptr_eq(&own, &physics.state.models["ground"]));
            assert_eq!(physics.state.models.sources["next"]["ground"], None);
            let (count, bytes) = physics.state.prepared().unwrap();
            // No resolver is needed for a batch containing just overrides.
            let saved = State::resolve(count, &bytes, &Reader::tolerant()).unwrap();
            assert!(same_model(&own, &saved.models["ground"]));
            physics.release_models_from("first");
            physics.release_models_from("next");
            assert!(physics.has_model("ground"));
        }
    }

    #[test]
    fn a_second_owner_still_keeps_the_prepared_model_until_both_depart() {
        let ready = batch();
        let mut physics = Physics::new();
        ready.install_models_from(&mut physics, "first");
        ready.install_models_from_preserving(&mut physics, "next", |_| true);
        ready.install_models_from_preserving(&mut physics, "next", |_| panic!("already active"));
        assert_eq!(physics.state.models.owners["ground"], 2);
        physics.release_models_from("first");
        assert!(physics.has_model("ground"));
        physics.release_models_from("next");
        assert!(!physics.has_model("ground"));
    }

    #[test]
    fn the_arena_and_saved_references_must_agree() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let floor = world.spawn("floor");
        world.with(floor, Collider::model("ground"));
        let ready = batch();
        ready.install_models_from(&mut physics, "source");
        physics.sync_prepared(&mut world, &ready);
        let reader = Reader::tolerant().give(Arc::new(ColliderResolver::new(|_| Ok(batch()))));
        let (count, bytes) = physics.state.prepared().unwrap();
        let state = State::resolve(count, &bytes, &reader).unwrap();
        assert_eq!(codec::encode(&state), codec::encode(&*physics.state));
        let check = |break_it: fn(&mut Saved)| {
            let mut rest = bytes.as_slice();
            let mut saved: Saved = codec::prefix(&mut rest).unwrap();
            break_it(&mut saved);
            let mut changed = codec::encode(&saved);
            changed.extend_from_slice(rest);
            let fault = State::resolve(count, &changed, &reader).err().unwrap();
            assert!(!fault.cause.is_empty() && !fault.fix.is_empty());
        };
        check(|saved| saved.shapes[0].as_mut().unwrap().handle = ColliderHandle::from_raw_parts(0, 8));
        check(|saved| saved.shapes[0].as_mut().unwrap().name.clear());
        check(|saved| saved.shapes[0].as_mut().unwrap().id.0 ^= 1);
        check(|saved| saved.shapes.clear());
        check(|saved| saved.shapes.push(None));
        check(|saved| saved.sources.clear());
        check(|saved| saved.sources.values_mut().next().unwrap().clear());
        // A map is encoded as a list of pairs. Write the same name twice.
        let mut rest = bytes.as_slice();
        let saved: Saved = codec::prefix(&mut rest).unwrap();
        let models = vec![("ground", saved.sources["source"]["ground"]); 2];
        let duplicate = Saved { sources: BTreeMap::from([("source", models)]), shapes: saved.shapes };
        let mut changed = codec::encode(&duplicate);
        changed.extend_from_slice(rest);
        assert!(State::resolve(count, &changed, &reader).is_err());
    }
}
