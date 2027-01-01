//! A model has two large representations, the original points and Rapier's built shape.
//! Keep all the state around the shape, including the arena slots and pending changes.
use super::dim::*;
use super::look::{Packed, damaged};
use super::physics::{Origin, Outfit, State};
use super::prepared::Key;
use super::shape::{build, same_model};
use super::sync::figure;
use super::tiles::Laid;
use super::{Body, Physics, PreparedColliders, Shape};
use crate::codec;
use crate::common::{BodyKind, Model, Models};
use agentengine_core::{Fault, Result, jobs};
use agentengine_reflect::{Reader, StateHash, closest};
use agentengine_world::Entity;
use rapier::geometry::Collider as Solid;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    /// Those of batches that [may change](PreparedColliders::may_change). A load builds their shapes anew. The shapes of
    /// all others have to be prepared, as they were when saving.
    #[serde(skip)]
    changing: BTreeSet<String>,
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
                if ready.may_change {
                    self.changing.insert(name.clone());
                }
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

    /// What a save can name for a shape that no worker has prepared, but that was built from a model with a source.
    fn origin<'a>(&self, id: &Key, origin: Option<&'a Origin>) -> Option<&'a str> {
        let is_known = |name: &String| self.owners.contains_key(name) && self.changing.contains(name);
        let origin = origin.filter(|origin| is_known(&origin.name))?;
        let known = self.all.get(&origin.name)?;
        (std::ptr::eq(Arc::as_ptr(known), origin.model.as_ptr())
            && id.0 == figure_of(&origin.name, origin.hull) ^ known.hash)
            .then_some(origin.name.as_str())
    }
}

fn figure_of(name: &str, hull: bool) -> u64 {
    figure(&Shape::Model { name: name.to_owned(), hull }, false)
}

impl PreparedColliders {
    /// Like [`install_models`](Self::install_models), but save a stable key in place of
    /// unchanged geometry. Install each complete batch with its own key before combining
    /// batches for [`Physics::sync_prepared`]. A [`ColliderResolver`] must be able to prepare
    /// the same batch from that key. Repeating an active key does nothing, even after edits.
    /// Use a new key for changed inputs. A new version of a name replaces its old sources.
    pub fn install_models_from(&self, physics: &mut Physics, key: &str) {
        if self.models.is_empty() || physics.state.models.sources.contains_key(key) {
            return;
        }
        self.install_models(physics);
        let table = &mut physics.state.models;
        let models = self.models.iter().map(|(name, model)| {
            let matches = table.all.get(name).is_some_and(|known| same_model(known, model));
            (name.clone(), matches.then_some(model.hash))
        });
        table.remember(Arc::from(key), models.collect(), self);
    }
}

impl Physics {
    /// Active keys of [`PreparedColliders::install_models_from`], once each, in sorted order.
    pub fn model_sources(&self) -> impl Iterator<Item = &str> {
        self.state.models.sources.keys().map(AsRef::as_ref)
    }

    /// Whether a save has a key of [`PreparedColliders::install_models_from`] for this model.
    pub fn has_source(&self, model: &str) -> bool {
        self.state.models.owners.contains_key(model)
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
                    table.changing.remove(&name);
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
        table.changing.retain(|name| table.all.contains_key(name));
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
    fn outfit(&self, solid: &Solid) -> Option<&Outfit> {
        let entity = solid.user_data as u64;
        let link = self.links.get(Entity::from_bits(entity).index())?.as_ref()?;
        link.collider.as_ref().filter(|_| link.entity == entity)
    }
    fn shape_key(&self, tiles: &HashMap<ColliderHandle, &Laid>, handle: ColliderHandle, solid: &Solid) -> Option<Key> {
        let outfit = self.outfit(solid)?;
        let shape = match tiles.get(&handle) {
            Some(laid) => laid.shape,
            None => Some(outfit).filter(|outfit| outfit.handle == Some(handle))?.shape,
        };
        Some((shape, outfit.scale.to_array().map(f32::to_bits)))
    }
}

impl Packed for State {
    fn prepared(&self) -> Option<(usize, Vec<u8>)> {
        let table = &self.models;
        if table.sources.is_empty() {
            return None;
        }
        let tiles = self.tiles.by_handle();
        let reference = |(handle, solid): (ColliderHandle, &Solid)| {
            let id = self.shape_key(&tiles, handle, solid)?;
            let origin = || {
                let origin = match tiles.get(&handle) {
                    Some(laid) => &laid.origin,
                    None => &self.outfit(solid)?.origin,
                };
                Some(table.origin(&id, origin.as_deref())?.to_owned())
            };
            let Some(built) = table.shapes.get(&id) else {
                return Some(Reference { handle, id, name: origin()? });
            };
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

    fn resolve(count: usize, mut bytes: &[u8], reader: &mut Reader) -> Result<Self> {
        let packed = bytes;
        let saved: Saved = codec::prefix(&mut bytes).map_err(|_| damaged())?;
        // A map would otherwise silently discard duplicate names or keys.
        if saved.sources.len() != count
            || saved.sources.values().any(Batch::is_empty)
            || codec::encode(&saved) != packed[..packed.len() - bytes.len()]
        {
            return Err(damaged());
        }
        let (mut table, before) = ModelTable::from_sources(saved.sources, reader)?;
        let (mut encoded, mut todo) = (BTreeMap::new(), BTreeMap::new());
        for reference in saved.shapes.iter().flatten() {
            let name = &reference.name;
            match table.shapes.get(&reference.id).filter(|shape| shape.names.first() == Some(name)) {
                Some(shape) => drop(encoded.entry(reference.id).or_insert_with(|| codec::encode(&shape.made))),
                None => drop(todo.entry(reference.id).or_insert(name)),
            }
        }
        // Nobody has prepared these. Large ones take long.
        let todo: Vec<_> = todo.into_iter().collect();
        let origins = jobs::map(&todo, |(id, name)| rebuild(id, name, &before, &table.all));
        let mut rebuilt = BTreeMap::new();
        for ((id, _), result) in todo.iter().zip(origins) {
            let (origin, shape) = result?;
            encoded.insert(*id, shape);
            rebuilt.insert(*id, origin);
        }
        let shapes: Vec<_> =
            saved.shapes.iter().map(|entry| entry.as_ref().map(|r| encoded[&r.id].as_slice())).collect();
        let mut state: Self = codec::decode_with_shapes(bytes, Some(&shapes)).map_err(|_| damaged())?;
        if state.colliders.len() != saved.shapes.len() || state.models.keys().any(|name| table.all.contains_key(name)) {
            return Err(damaged());
        }
        let mut origins = HashMap::new();
        let tiles = state.tiles.by_handle();
        for ((handle, solid), entry) in state.colliders.iter().zip(saved.shapes) {
            let Some(reference) = entry else { continue };
            if handle != reference.handle || state.shape_key(&tiles, handle, solid) != Some(reference.id) {
                return Err(damaged());
            }
            // Keep the copy that Rapier just read, so a save after a load shares it too.
            match table.shapes.get_mut(&reference.id) {
                Some(shape) if !rebuilt.contains_key(&reference.id) => shape.made = solid.shared_shape().clone(),
                _ => drop(origins.insert(handle, rebuilt.get(&reference.id).cloned().flatten())),
            }
        }
        let outfits = state.links.iter_mut().flatten().filter_map(|link| link.collider.as_mut());
        let own = outfits.filter_map(|outfit| Some((outfit.handle?, &mut outfit.origin)));
        for (handle, origin) in own.chain(state.tiles.laid_mut().map(|laid| (laid.handle, &mut laid.origin))) {
            if let Some(known) = origins.remove(&handle) {
                *origin = known;
            }
        }
        if !origins.is_empty() {
            return Err(damaged());
        }
        table.all.append(&mut state.models.all);
        state.models = table;
        Ok(state)
    }
}

/// The hash that each model had in the save, and whether another one may stand there now.
type Before = BTreeMap<String, (u64, bool)>;

/// Build a shape that a save only names.
fn rebuild(id: &Key, name: &str, before: &Before, models: &Models<Point>) -> Result<(Option<Arc<Origin>>, Vec<u8>)> {
    let missing = || {
        Fault::new(format!("the prepared collider for model `{name}` at its saved scale is missing"))
            .fix("prepare the same models, compound parts and scales as when saving")
    };
    let old = before.get(name).filter(|(_, may_change)| *may_change).ok_or_else(missing)?.0;
    let hull = [false, true].into_iter().find(|hull| id.0 == figure_of(name, *hull) ^ old).ok_or_else(missing)?;
    let made =
        build(&Shape::Model { name: name.to_owned(), hull }, Vector::from_array(id.1.map(f32::from_bits)), models);
    match (made, models.get(name)) {
        (Ok(made), Some(model)) => {
            let origin = Origin { name: name.to_owned(), hull, model: Arc::downgrade(model) };
            Ok((Some(origin.into()), codec::encode(&made)))
        }
        // The next sync takes it away, and says what is wrong if somebody still wants it.
        _ => Ok((None, codec::encode(&SharedShape::ball(1e-3)))),
    }
}

impl ModelTable {
    fn from_sources(sources: Sources, reader: &mut Reader) -> Result<(Self, Before)> {
        let resolver = reader.context::<ColliderResolver>();
        let mut table = Self::default();
        let (mut before, mut others) = (Before::new(), BTreeSet::new());
        let (edited, sources): (Vec<_>, Vec<_>) =
            sources.into_iter().partition(|(_, batch)| batch.values().all(Option::is_none));
        table.sources.extend(edited);
        // Each can be a whole cell, or a function of the game.
        let all = resolver.as_ref().map(|resolver| jobs::map(&sources, |(key, _)| (resolver.0)(key)));
        if let (None, Some((key, _))) = (&all, sources.first()) {
            return Err(Fault::new(format!(
                "the save needs prepared colliders for `{key}`, but has no ColliderResolver"
            ))
            .fix("give the save reader an Arc<ColliderResolver> with Reader::give"));
        }
        for ((key, mut batch), ready) in sources.into_iter().zip(all.into_iter().flatten()) {
            let ready = ready.map_err(|mut fault| {
                fault.cause = format!("prepared colliders for `{key}`: {}", fault.cause);
                if fault.fix.is_empty() {
                    fault.fix = "prepare the same inputs as when saving".into();
                }
                fault
            })?;
            for (name, saved) in &mut batch {
                let Some(hash) = saved else { continue };
                before.insert(name.clone(), (*hash, ready.may_change));
                if ready.may_change && ready.models.get(name).is_none_or(|model| model.hash != *hash) {
                    others.insert(name.clone());
                    *saved = ready.models.get(name).map(|model| model.hash);
                }
                let Some(hash) = saved else { continue };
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
            if !ready.may_change || batch.values().any(Option::is_some) {
                table.remember(key, batch, &ready);
            }
        }
        if let Some(first) = others.first() {
            let count = others.len();
            reader.note(format!(
                "{count} models, such as `{first}`, are others than when this was saved: their colliders take the new shape"
            ));
        }
        Ok((table, before))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Collider, Tile};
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
        let mut reader = Reader::tolerant().give(Arc::new(ColliderResolver::new(|_| Ok(batch()))));
        let (count, bytes) = physics.state.prepared().unwrap();
        let state = State::resolve(count, &bytes, &mut reader).unwrap();
        assert!(!codec::encode(&state.groups).is_empty());
        assert_eq!(codec::encode(&state), codec::encode(&*physics.state));
    }

    #[test]
    fn a_changed_shape_is_in_the_save_until_the_next_step() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let it = world.spawn("it");
        world.with(it, Collider::ball(1.));
        physics.step(&mut world);
        let size = |physics: &Physics| codec::encode(&physics.state.reshaped).len();
        assert_eq!(size(&physics), 0);
        world.insert(it, Collider::ball(2.));
        physics.sync(&mut world);
        assert_ne!(size(&physics), 0);
        physics.step(&mut world);
        assert_eq!(size(&physics), 0);
    }

    #[test]
    fn the_arena_and_saved_references_must_agree() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let floor = world.spawn("floor");
        world.with(floor, Collider::model("ground"));
        let ready = batch();
        ready.install_models_from(&mut physics, "source");
        physics.sync_prepared(&mut world, &ready);
        let mut reader = Reader::tolerant().give(Arc::new(ColliderResolver::new(|_| Ok(batch()))));
        let (count, bytes) = physics.state.prepared().unwrap();
        let state = State::resolve(count, &bytes, &mut reader).unwrap();
        assert_eq!(codec::encode(&state), codec::encode(&*physics.state));
        let mut check = |break_it: fn(&mut Saved)| {
            let mut rest = bytes.as_slice();
            let mut saved: Saved = codec::prefix(&mut rest).unwrap();
            break_it(&mut saved);
            let mut changed = codec::encode(&saved);
            changed.extend_from_slice(rest);
            let fault = State::resolve(count, &changed, &mut reader).err().unwrap();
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
        assert!(State::resolve(count, &changed, &mut reader).is_err());
    }

    /// Models as a game gives them: without any shape that a worker has built.
    fn slab(height: f32) -> PreparedColliders {
        let points = [[-2., 0., -2.], [-2., 0., 2.], [2., 0., 2.], [2., 0., -2.]];
        let points = points.map(|[x, y, z]| Point::new(x, y + height, z)).into();
        let mut ready = PreparedColliders::default();
        ready.add_model("slab", points, vec![[0, 1, 2], [0, 2, 3]]);
        ready.may_change()
    }
    /// A slab in two sizes, a hull of it that moves, and a ball that lies on the large one.
    fn yard() -> (World, Physics, [Entity; 4]) {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let all = ["small", "large", "toy", "ball"].map(|name| world.spawn(name));
        let [small, large, toy, ball] = all;
        let place = |x: f32, y: f32| Place::at(Vec3::new(x, y, 0.));
        world.with(small, place(9., 0.)).with(small, Collider::model("slab"));
        world.with(large, place(0., 0.).scaled(Vec3::splat(2.))).with(large, Collider::model("slab"));
        let hull = Collider { shape: Shape::Model { name: "slab".into(), hull: true }, ..Collider::default() };
        world.with(toy, place(-20., 5.)).with(toy, Body::dynamic()).with(toy, hull);
        world.with(ball, place(0., 1.)).with(ball, Body::dynamic()).with(ball, Collider::ball(0.5));
        slab(0.).install_models_from(&mut physics, "slab of 0");
        (0..60).for_each(|_| physics.step(&mut world));
        (world, physics, all)
    }
    fn load(physics: &Physics, now: Option<f32>) -> (Physics, Vec<String>) {
        let answer = move |_: &str| Ok(now.map_or_else(|| PreparedColliders::default().may_change(), slab));
        let reader = Reader::tolerant().give(Arc::new(ColliderResolver::new(answer)));
        agentengine_reflect::load_with(&agentengine_reflect::save(physics), reader).unwrap()
    }

    #[test]
    fn what_a_step_has_built_from_a_source_is_saved_as_its_key() {
        let (mut world, mut physics, _) = yard();
        let (_, bytes) = physics.state.prepared().unwrap();
        assert!(bytes.len() + 600 < codec::encode(&*physics.state).len(), "no shape is in it");
        let (mut other, notes) = load(&physics, Some(0.));
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(agentengine_reflect::save(&other), agentengine_reflect::save(&physics), "again the same save");
        let mut copy = world.clone();
        for _ in 0..60 {
            physics.step(&mut world);
            other.step(&mut copy);
        }
        assert_eq!(agentengine_reflect::state_hash(&other), agentengine_reflect::state_hash(&physics));
        assert!(physics.has_source("slab"));
    }

    #[test]
    fn tiles_from_a_source_are_saved_as_its_key_too() {
        let (mut world, mut physics) = (World::new(), Physics::new());
        let (floor, ball) = (world.spawn("floor"), world.spawn("ball"));
        world.with(floor, Collider::model("row"));
        world.with(ball, Place::at(Vec3::new(8., 1., 0.)));
        world.with(ball, Body::dynamic()).with(ball, Collider::ball(0.5));
        slab(0.).install_models_from(&mut physics, "slab of 0");
        let tile = |x: i32| Tile { id: [x, 0, 0], at: Vec3::new(x as f32 * 4., 0., 0.), model: "slab".into() };
        physics.add_tiles("row", (0..3).map(tile));
        (0..60).for_each(|_| physics.step(&mut world));
        let (_, bytes) = physics.state.prepared().unwrap();
        assert!(bytes.len() + 400 < codec::encode(&*physics.state).len(), "no shape is in it");

        let (mut same, notes) = load(&physics, Some(0.));
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(agentengine_reflect::save(&same), agentengine_reflect::save(&physics), "again the same save");
        let (mut lower, _) = load(&physics, Some(-1.));
        let (mut first, mut second) = (world.clone(), world.clone());
        for _ in 0..120 {
            physics.step(&mut world);
            same.step(&mut first);
            lower.step(&mut second);
        }
        assert_eq!(agentengine_reflect::state_hash(&same), agentengine_reflect::state_hash(&physics));
        assert!((second.get::<Place>(ball).unwrap().position.y + 0.5).abs() < 0.03, "it fell on the new one");
    }

    #[test]
    fn a_source_that_gives_another_model_now_changes_the_colliders_at_the_next_step() {
        let (world, physics, [_, _, _, ball]) = yard();
        let height = |world: &World| world.get::<Place>(ball).unwrap().position.y;
        assert!((height(&world) - 0.5).abs() < 0.02);
        for (now, wanted) in [(Some(0.1), 0.7), (Some(-1.), -1.5)] {
            let (mut other, notes) = load(&physics, now);
            assert!(notes.len() == 1 && notes[0].contains("1 models, such as `slab`"), "{notes:?}");
            let mut copy = world.clone();
            // A save before the next step is no lie about the shapes either.
            let (mut again, _) = load(&other, now);
            let mut second = copy.clone();
            for _ in 0..120 {
                other.step(&mut copy);
                again.step(&mut second);
            }
            assert!((height(&copy) - wanted).abs() < 0.03, "{now:?}: {}", height(&copy));
            assert_eq!(height(&copy), height(&second));
            assert_eq!(load(&other, now).1, Vec::<String>::new(), "the next save has the new one");
        }
        // It gives none any more. Nobody stands on something that is not there.
        let (mut other, notes) = load(&physics, None);
        assert_eq!(notes.len(), 1);
        let mut copy = world.clone();
        (0..60).for_each(|_| other.step(&mut copy));
        assert!(height(&copy) < -1.);
        assert!(other.problems().iter().any(|problem| problem.cause.contains("no model `slab`")));
        assert_eq!(other.model_sources().count(), 0);
    }
}
