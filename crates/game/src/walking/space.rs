//! Walkers in space: the ground is made of colliders that stand still.
mod stream;

use super::others::goes;
use super::{OFTEN, WalkArea, WalkLink};
use crate::physics::{Character, Collider, Heights, Physics, Scenery, Shape};
use agentengine_core::{Aabb, Fault, Result, Vec3};
use agentengine_nav::{Link, NavMesh, NavSettings, Options, Piece, Walker};
use agentengine_reflect::{Reflect, StateHash};
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, BTreeSet};

/// Where walkers can go in space: on the colliders that stand still. Keep it in the state and give it to
/// [`Step::navigate`](crate::Step::navigate).
///
/// Links and pieces of your own can be put into `mesh`. A piece of scenery has the name of its entity, and so has a
/// [`WalkLink`].
#[derive(Clone, Debug, Reflect)]
#[reflect(default)]
pub struct Navigation {
    pub mesh: NavMesh,
    /// How many places the searches for paths of all walkers may look at in one tick, see
    /// [`Options::work`](agentengine_nav::Options::work). Who gets no path yet stands and waits for the next tick. More lets
    /// a large army begin to walk sooner, less keeps each tick short.
    #[reflect(added)]
    pub work: u32,
    /// Which scenery it was made of, by name, and the hash of each.
    #[reflect(memory)]
    made: BTreeMap<String, u64>,
    /// The links that come from entities.
    links: BTreeSet<String>,
    /// Tiles of ground that have changed, until their turn comes.
    #[reflect(added, default, memory)]
    waiting: Vec<(String, Entity, [i32; 3])>,
    /// What has arrived or left. It says something between two ticks only after a failed edit, and is saved only then.
    #[reflect(added, default, memory)]
    arriving: stream::Arriving,
}

impl Default for Navigation {
    fn default() -> Self {
        let (made, links, waiting, arriving) = Default::default();
        Self { mesh: NavMesh::default(), work: Options::default().work, made, links, waiting, arriving }
    }
}

impl Navigation {
    /// For walkers of another size, or steeper ground. The defaults suit a person.
    pub fn new(settings: NavSettings) -> Result<Self> {
        Ok(Self { mesh: NavMesh::build(settings, Vec::<(String, Piece)>::new())?, ..Self::default() })
    }
    pub(crate) fn is_new(&self) -> bool {
        self.made.is_empty() && self.mesh.stream_source().is_none()
    }
    /// Take over the scenery, the areas and the links that have come, gone or changed.
    pub(crate) fn look(&mut self, world: &World, physics: &Physics, tick: u64) -> Vec<Fault> {
        let mut faults = Vec::new();
        let due = self.is_new() || tick.is_multiple_of(OFTEN);
        if due {
            faults.extend(self.ground(world, physics).err());
        } else if !self.waiting.is_empty() {
            faults.extend(self.some_tiles(physics, OFTEN - tick % OFTEN).err());
        }
        self.connect(world, due, &mut faults);
        if due {
            let own = |fault: &Fault| self.links.iter().any(|link| fault.cause.starts_with(&format!("link `{link}`")));
            faults.extend(self.mesh.problems().into_iter().filter(own));
        }
        faults
    }

    fn ground(&mut self, world: &World, physics: &Physics) -> Result<(), Fault> {
        let mut now: BTreeMap<String, (Entity, Option<[i32; 3]>, u64)> = physics
            .scenery()
            .into_iter()
            .filter(|one| !goes(world, one.entity))
            .map(|one| (name_of(world, &one), (one.entity, one.tile, one.hash)))
            .collect();
        for (entity, area) in world.all::<WalkArea>().filter(|(entity, _)| world.has::<Transform>(*entity)) {
            now.insert(world.label(entity) + AREA, (entity, None, area_hash(world, entity, area)));
            let known = self.mesh.settings().areas.get(&kind(world, entity, area));
            if let Some(cost) = area.cost.filter(|cost| known != Some(cost)) {
                self.mesh.set_area_cost(&kind(world, entity, area), cost);
            }
        }
        let is_new = self.is_new();
        self.waiting.clear();
        let gone = self.made.keys().filter(|name| !now.contains_key(*name)).map(|name| (name.clone(), None));
        let mut changes: Vec<(String, Option<Piece>)> = gone.collect();
        for (name, (entity, tile, hash)) in &now {
            if self.made.get(name) != Some(hash) {
                if let Some(tile) = tile.filter(|_| !is_new) {
                    self.waiting.push((name.clone(), *entity, tile));
                    continue;
                }
                let area = world.get::<WalkArea>(*entity).filter(|_| name.ends_with(AREA));
                let zone = area.map(|area| zone(world, *entity, area));
                changes.push((name.clone(), zone.or_else(|| ground(physics, *entity, *tile))));
            }
        }
        // One that waits is still as it was, so that the next look finds it again if its turn never comes.
        for (name, ..) in &self.waiting {
            match (self.made.get(name), now.get_mut(name)) {
                (Some(before), Some((.., hash))) => *hash = *before,
                _ => drop(now.remove(name)),
            }
        }
        if !changes.is_empty() {
            self.made = now.into_iter().map(|(name, (.., hash))| (name, hash)).collect();
            self.mesh.put_all(changes)?;
        }
        Ok(())
    }

    /// Take over the next tiles that wait. Each costs something, and a world that is dug in many places at once has many. So
    /// some come in each tick, and as many as it takes to be through in so many ticks, when the next look is due.
    fn some_tiles(&mut self, physics: &Physics, ticks: u64) -> Result<(), Fault> {
        let count = self.waiting.len().div_ceil(ticks as usize).max(AT_ONCE).min(self.waiting.len());
        let next: Vec<_> = self.waiting.drain(..count).collect();
        let mut changes = Vec::new();
        for (name, entity, tile) in next {
            // As it is now. It can have changed again since the look.
            let now = physics.tile_scenery(entity, tile);
            match now {
                Some(now) => self.made.insert(name.clone(), now.hash),
                None => self.made.remove(&name),
            };
            changes.push((name, now.and_then(|_| ground(physics, entity, Some(tile)))));
        }
        self.mesh.put_all(changes)
    }

    /// The links of entities. One that opens or closes is seen at once. One without ground is tried again when it is `due`.
    fn connect(&mut self, world: &World, due: bool, faults: &mut Vec<Fault>) {
        let mut now = BTreeSet::new();
        for (entity, link) in world.all::<WalkLink>().filter(|(entity, _)| world.has::<Transform>(*entity)) {
            let name = world.label(entity);
            let link = connection(world, entity, link);
            let known = self.mesh.links().get(&name);
            let same = |known: &Link| Link { open: link.open, ..known.clone() } == link;
            if known.is_some_and(same) {
                self.mesh.open_link(&name, link.open);
            } else if known.is_some() || due {
                self.mesh.remove_link(&name);
                faults.extend(self.mesh.put_link(&name, link).err());
            }
            now.insert(name);
        }
        for name in self.links.difference(&now) {
            self.mesh.remove_link(name);
        }
        if self.links != now {
            self.links = now;
        }
    }
}

/// How many tiles a tick takes at least. A block at the side of a chunk changes two. With more, the work on a world that is
/// dug everywhere falls into a few long ticks after each look, and in a window those miss a refresh.
const AT_ONCE: usize = 2;

/// What follows the name of an entity for its area: it can have a collider too.
const AREA: &str = " (area)";

fn connection(world: &World, entity: Entity, link: &WalkLink) -> Link {
    let place = world.global(entity);
    Link {
        from: place.origin,
        to: place * link.to,
        both_ways: link.both_ways,
        area: link.area.clone(),
        cost: link.cost,
        open: link.open,
        wait: link.wait,
    }
}

fn area_hash(world: &World, entity: Entity, area: &WalkArea) -> u64 {
    let mut hash = StateHash::new();
    (area.size, area.name.clone(), world.global(entity).origin).hash_state(&mut hash);
    hash.finish()
}

fn kind(world: &World, entity: Entity, area: &WalkArea) -> String {
    if area.name.is_empty() { world.label(entity) } else { area.name.clone() }
}

fn zone(world: &World, entity: Entity, area: &WalkArea) -> Piece {
    // One without a height would only touch the ground.
    let size = area.size.abs().max(Vec3::new(0., 0.5, 0.));
    Piece::zone(Aabb::new(world.global(entity).origin - size / 2., size), &kind(world, entity, area))
}

/// The name of a piece. Each tile of an entity is one, so that a change to it costs as much as that tile.
fn name_of(world: &World, one: &Scenery) -> String {
    let label = world.label(one.entity);
    one.tile.map_or_else(|| label.clone(), |[x, y, z]| format!("{label} ({x}, {y}, {z})"))
}

fn ground(physics: &Physics, entity: Entity, tile: Option<[i32; 3]>) -> Option<Piece> {
    if let Some(Heights { place, size, columns, mut heights }) = physics.heights(entity) {
        // A mesh to walk on is not more exact than this, and whole millimetres are short to save.
        heights.iter_mut().for_each(|height| *height = (*height * 1000.).round() / 1000.);
        return Some(Piece::heights(place, size, columns, heights));
    }
    let surface = match tile {
        Some(tile) => physics.tile_surface(entity, tile)?,
        None => physics.surface(entity)?,
    };
    let corners: Vec<u32> = surface.triangles.into_iter().flatten().collect();
    let piece = Piece::triangles(&surface.points, &corners);
    Some(if surface.solid { piece.solid() } else { piece })
}

/// How far the feet of a character are below its origin.
pub fn feet(world: &World, entity: Entity) -> Option<f32> {
    world.get::<Character>(entity)?;
    let Some(collider) = world.get::<Collider>(entity) else { return Some(0.9) };
    let half = match &collider.shape {
        Shape::Box { size } => size.y / 2.,
        Shape::Ball { radius } => *radius,
        Shape::Capsule { height, .. } | Shape::Cylinder { height, .. } | Shape::Cone { height, .. } => height / 2.,
        _ => 0.,
    };
    Some(half - collider.offset.y)
}

pub fn lead(world: &mut World) {
    let mut ways = Vec::new();
    for (entity, walker) in world.all::<Walker>() {
        if world.get::<Character>(entity).is_some_and(|character| character.walk != walker.wanted) {
            ways.push((entity, walker.wanted));
        }
    }
    for (entity, walk) in ways {
        if let Some(character) = world.get_mut::<Character>(entity) {
            character.walk = walk;
        }
    }
}

#[cfg(test)]
mod tests;
