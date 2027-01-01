//! Ground of many models beside each other, each a collider of its own. So a change to one of them costs as much as that
//! one, and only what touches it wakes.
use super::dim::*;
use super::events::is_limb;
use super::physics::{Link, Origin, Physics};
use super::shape::{ModelShapes, build};
use super::sync::{Later, dress_solid, set_hooks};
use super::{Collider, PreparedColliders, Shape};
use crate::common::{Models, Refusal};
use agentengine_core::jobs;
use agentengine_reflect::{Reflect, StateHash};
use agentengine_world::Entity;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// The number by which a game knows one of them, such as the place of a chunk.
pub(super) type Id = [i32; 3];

/// One model of [`Physics::add_tiles`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// Keep it for the same place, also when the model is another one.
    pub id: [i32; 3],
    /// Seen from the entity.
    pub at: Point,
    /// A name of [`Physics::add_model`].
    pub model: String,
}

/// All tiles of one name.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Sheet {
    /// The number, the place and the model.
    tiles: Vec<(Id, Vector, String)>,
    hash: u64,
}

/// A tile of an entity, as it was last seen.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Laid {
    /// The hash of its shape, as in an outfit.
    pub shape: u64,
    pub handle: ColliderHandle,
    #[serde(skip)]
    pub origin: Option<Arc<Origin>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Tables {
    sheets: BTreeMap<String, Arc<Sheet>>,
    laid: BTreeMap<u64, BTreeMap<Id, Laid>>,
}

/// Nothing at all in a game without tiles, so that its saves and hashes stay as they are.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename = "PhysicsTiles")]
pub(super) struct Tiles {
    #[serde(skip_serializing_if = "Option::is_none", with = "marked")]
    data: Option<Box<Tables>>,
}

/// With a number of its own in front, because the groups that follow can be missing too.
mod marked {
    use super::{Deserialize, Serialize, Tables};
    use crate::codec::TILES;

    pub fn serialize<S: serde::Serializer>(data: &Option<Box<Tables>>, to: S) -> Result<S::Ok, S::Error> {
        data.as_ref().map(|data| (TILES, data)).ok_or_else(|| serde::ser::Error::custom("no tiles"))?.serialize(to)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Box<Tables>>, D::Error> {
        <(u8, Box<Tables>)>::deserialize(from).map(|(_, data)| Some(data))
    }
}

impl Tiles {
    fn sheet(&self, name: &str) -> Option<&Arc<Sheet>> {
        self.data.as_ref()?.sheets.get(name)
    }
    /// Of the tiles that a name stands for, with their models as they are now. 0 if it stands for none.
    pub fn hash_of(&self, name: &str, models: &Models<Point>) -> u64 {
        let Some(sheet) = self.sheet(name) else { return 0 };
        let mut hash = StateHash::new();
        hash.word(sheet.hash);
        sheet.tiles.iter().for_each(|(.., model)| hash.word(models.get(model).map_or(0, |model| model.hash)));
        hash.finish()
    }
    /// Whether an entity has any.
    pub fn has(&self, entity: u64) -> bool {
        self.of(entity).is_some()
    }
    pub fn of(&self, entity: u64) -> Option<&BTreeMap<Id, Laid>> {
        self.data.as_ref()?.laid.get(&entity)
    }
    /// Every collider that is a tile.
    pub fn by_handle(&self) -> HashMap<ColliderHandle, &Laid> {
        let all = self.data.iter().flat_map(|data| data.laid.values()).flat_map(BTreeMap::values);
        all.map(|laid| (laid.handle, laid)).collect()
    }
    pub fn laid_mut(&mut self) -> impl Iterator<Item = &mut Laid> {
        self.data.iter_mut().flat_map(|data| data.laid.values_mut()).flat_map(BTreeMap::values_mut)
    }
    /// What the game has given, and nothing that was made of it.
    pub fn without_colliders(mut self) -> Self {
        self.data.iter_mut().for_each(|data| data.laid.clear());
        self.trim();
        self
    }
    fn take(&mut self, entity: u64) -> BTreeMap<Id, Laid> {
        let Some(data) = &mut self.data else { return BTreeMap::new() };
        let taken = data.laid.remove(&entity).unwrap_or_default();
        self.trim();
        taken
    }
    fn trim(&mut self) {
        if self.data.as_ref().is_some_and(|data| data.sheets.is_empty() && data.laid.is_empty()) {
            self.data = None;
        }
    }
}

/// Those of colliders that somebody has prepared.
#[derive(Clone, Debug, Default)]
pub(super) struct Sheets(BTreeMap<String, Arc<Sheet>>);

impl Sheets {
    pub fn leave(&mut self, is_other: &impl Fn(&str) -> bool) {
        self.0.retain(|name, _| !is_other(name));
    }
    pub fn install(&self, physics: &mut Physics) {
        self.0.iter().for_each(|(name, sheet)| physics.put_tiles(name, sheet.clone()));
    }
    pub fn extend(&mut self, other: &Self) {
        self.0.extend(other.0.iter().map(|(name, sheet)| (name.clone(), sheet.clone())));
    }
}

impl PreparedColliders {
    /// Prepare the colliders of all tiles that a shape names. `false` if it names none.
    pub(super) fn add_tiles_of(
        &mut self,
        physics: &Physics,
        shape: &Shape,
        scale: Vector,
    ) -> agentengine_core::Result<bool> {
        let Shape::Model { name, .. } = shape else { return Ok(false) };
        let Some(sheet) = physics.state.tiles.sheet(name) else { return Ok(false) };
        for (.., model) in &sheet.tiles {
            self.build(physics, &Shape::Model { name: model.clone(), hull: false }, scale)?;
        }
        self.tiles.0.insert(name.clone(), sheet.clone());
        Ok(true)
    }
}

impl Physics {
    /// Ground of many models beside each other, which a collider with [`Shape::Model`] gets by this name. Each model is
    /// one from [`add_model`](Self::add_model), and may stand for several tiles. After a change give all tiles again, with a new name or
    /// the same one: only those with another model or place cost anything. It is part of the save.
    pub fn add_tiles(&mut self, name: &str, tiles: impl IntoIterator<Item = Tile>) {
        let mut hash = StateHash::new();
        let tiles: Vec<_> = tiles
            .into_iter()
            .map(|tile| {
                tile.id.hash_state(&mut hash);
                tile.at.hash_state(&mut hash);
                hash.bytes(tile.model.as_bytes());
                (tile.id, inward(tile.at), tile.model)
            })
            .collect();
        hash.word(tiles.len() as u64);
        self.put_tiles(name, Sheet { tiles, hash: hash.finish() }.into());
    }
    fn put_tiles(&mut self, name: &str, sheet: Arc<Sheet>) {
        if self.state.tiles.sheet(name).is_none_or(|known| known.hash != sheet.hash) {
            let data = self.state.tiles.data.get_or_insert_default();
            data.sheets.insert(name.to_owned(), sheet);
            self.look_again();
        }
    }
    /// Whether [`add_tiles`](Self::add_tiles) was called with this name.
    pub fn has_tiles(&self, name: &str) -> bool {
        self.state.tiles.sheet(name).is_some()
    }
    /// Forget the tiles that `keep` does not want. Existing colliders stay until the next sync. Answers with the models that
    /// no tile has any more, for whoever gave them only for these.
    pub fn keep_tiles(&mut self, mut keep: impl FnMut(&str) -> bool) -> Vec<String> {
        let Some(data) = &mut self.state.tiles.data else { return Vec::new() };
        let gone: Vec<_> = data.sheets.extract_if(.., |name, _| !keep(name)).collect();
        if gone.is_empty() {
            return Vec::new();
        }
        let left: HashSet<&str> =
            data.sheets.values().flat_map(|sheet| &sheet.tiles).map(|(.., model)| &**model).collect();
        let models: BTreeSet<&str> = gone
            .iter()
            .flat_map(|(_, sheet)| &sheet.tiles)
            .map(|(.., model)| &**model)
            .filter(|model| !left.contains(model))
            .collect();
        let models = models.into_iter().map(str::to_owned).collect();
        self.colliders_seen = None;
        self.work.unchanged = None;
        self.state.tiles.trim();
        models
    }

    /// All colliders of an entity: most have one.
    pub(super) fn handles(&self, entity: Entity) -> impl Iterator<Item = ColliderHandle> + '_ {
        let link = self.link(entity);
        let own = link.and_then(|link| link.collider.as_ref()?.handle);
        let tiles = link.and_then(|link| self.state.tiles.of(link.entity));
        own.into_iter().chain(tiles.into_iter().flat_map(BTreeMap::values).map(|laid| laid.handle))
    }

    /// Take away the tiles of an entity.
    pub(super) fn take_up(&mut self, entity: u64) -> Vec<ColliderHandle> {
        let gone: Vec<_> = self.state.tiles.take(entity).into_values().map(|laid| laid.handle).collect();
        gone.iter().for_each(|handle| self.remove_tile(*handle));
        gone
    }
    fn remove_tile(&mut self, handle: ColliderHandle) {
        let (state, soft) = self.split();
        state.wake_around(handle);
        state.colliders.remove(handle, &mut state.islands, &mut state.bodies, soft, true);
    }

    pub(super) fn has_tiles_of(&self, shape: &Shape) -> bool {
        matches!(shape, Shape::Model { name, .. } if self.has_tiles(name))
    }

    /// Give an entity the tiles that its shape names. `same` says that nothing but the models and their places can be others
    /// than before.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lay(
        &mut self,
        link: &mut Link,
        collider: &Collider,
        rigid: Option<RigidBodyHandle>,
        (pose, scale): (Pose, Vector),
        layers: (u32, u32),
        (grouped, same): (bool, bool),
        prepared: &PreparedColliders,
        later: &mut Later,
    ) {
        let Shape::Model { name, .. } = &collider.shape else { return };
        let Some(sheet) = self.state.tiles.sheet(name).cloned() else { return };
        let mut before = self.state.tiles.take(link.entity);
        let (mut now, mut changed) = (BTreeMap::new(), Vec::new());
        for (id, at, model) in &sheet.tiles {
            let source = Shape::Model { name: model.clone(), hull: false };
            let shape = self.full_figure(&source);
            let place = pose * Pose::from_parts(*at * scale, Rotation::IDENTITY);
            let known = before.remove(id).filter(|laid| self.state.colliders.contains(laid.handle));
            let stays = |laid: &Laid| {
                let solid = &self.state.colliders[laid.handle];
                same && laid.shape == shape && *solid.position_wrt_parent().unwrap_or(solid.position()) == place
            };
            match known {
                Some(laid) if stays(&laid) => drop(now.insert(*id, laid)),
                known => changed.push((*id, place, model, source, shape, known.map(|laid| laid.handle))),
            }
        }
        before.into_values().for_each(|laid| self.remove_tile(laid.handle));

        // A whole world of them takes long.
        let (shapes, models) = (&self.work.shapes, &self.state.models);
        let made = jobs::map(&changed, |(_, _, _, source, shape, _)| {
            let known = prepared.get(source, *shape, scale, models);
            known.map_or_else(|| make(shapes.as_ref(), models, source, scale), Ok)
        });
        let limb = rigid.is_some_and(|rigid| is_limb(&self.state.bodies[rigid]));
        let mut refused = None;
        for ((id, place, model, _, shape, handle), made) in changed.into_iter().zip(made) {
            let made = match made {
                Ok(made) => made,
                Err(why) => {
                    refused.get_or_insert(why);
                    handle.into_iter().for_each(|handle| self.remove_tile(handle));
                    continue;
                }
            };
            let state = &mut *self.state;
            let origin = state
                .models
                .get(model)
                .map(|known| Arc::new(Origin { name: model.clone(), hull: false, model: Arc::downgrade(known) }));
            if let Some(handle) = handle {
                state.wake_around(handle);
            }
            let handle = handle.unwrap_or_else(|| {
                let solid = ColliderBuilder::new(made.clone()).density(0.).position(place);
                match rigid {
                    Some(rigid) => state.colliders.insert_with_parent(solid, rigid, &mut state.bodies),
                    None => state.colliders.insert(solid),
                }
            });
            let solid = state.colliders.get_mut(handle).expect("it was just found or made");
            if *solid.position_wrt_parent().unwrap_or(solid.position()) != place {
                match rigid {
                    Some(_) => solid.set_position_wrt_parent(place),
                    None => solid.set_position(place),
                }
            }
            solid.set_shape(made);
            dress_solid(solid, collider, link, layers);
            // So that a question sees whether it is the shape of before.
            solid.user_data |= u128::from(shape as u32) << 96;
            if grouped || limb {
                set_hooks(solid, grouped, limb);
            }
            later.colliders.push(handle);
            // Two with one number: the last one counts.
            if let Some(twin) = now.insert(id, Laid { shape, handle, origin }) {
                self.remove_tile(twin.handle);
            }
        }
        if let Some((cause, fix)) = refused {
            link.problems.push(link.problem(cause, fix));
        }
        if !now.is_empty() {
            self.state.tiles.data.get_or_insert_default().laid.insert(link.entity, now);
        }
    }
}

fn make(
    shapes: Option<&ModelShapes>,
    models: &Models<Point>,
    source: &Shape,
    scale: Vector,
) -> Result<SharedShape, Refusal> {
    shapes.map_or_else(|| build(source, scale, models), |shapes| shapes.make(source, scale, models))
}
