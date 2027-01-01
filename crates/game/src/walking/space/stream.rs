//! The step decides what is present. Worker copies see only their input worlds.
use super::{AREA, Navigation, OFTEN, WalkArea, WalkLink, area_hash, connection, goes, ground, kind, name_of, zone};
use crate::physics::Physics;
use agentengine_core::{Fault, Result};
use agentengine_nav::{Link, NavMap, Piece, PreparedTiles};
use agentengine_reflect::Reflect;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, BTreeSet};

type Cell = [i32; 2];

#[derive(Clone, Debug, Default, Reflect)]
#[reflect(default)]
pub(super) struct Arriving {
    /// Supplied with the prefixes of each tick before it is read.
    #[reflect(skip)]
    partial: BTreeSet<Cell>,
    /// Look at all scenery, whatever the tick. A failed edit leaves it set, so the next tick tries again.
    changed: bool,
}

impl Navigation {
    /// Prepare the ground of one cell from synchronised colliders. Include neighbours
    /// that reach into `map.bounds(cell)`, even when those neighbours are away.
    /// Only the cell that owns an entity can supply its links or report its removal.
    pub fn prepare(
        map: &NavMap,
        cell: Cell,
        world: &World,
        physics: &Physics,
        owns: impl Fn(Entity) -> bool,
    ) -> Result<PreparedTiles> {
        let mut colliders = Vec::new();
        let mut owned = BTreeMap::new();
        for one in physics.scenery() {
            if goes(world, one.entity) {
                continue;
            }
            let name = name_of(world, &one);
            if owns(one.entity) {
                owned.insert(name.clone(), one.hash);
            }
            colliders.push((name, one));
        }
        let mut areas = Vec::new();
        let mut costs = BTreeMap::new();
        for (entity, area) in world.all::<WalkArea>().filter(|(id, _)| world.has::<Transform>(*id)) {
            let name = world.label(entity) + AREA;
            if owns(entity) {
                owned.insert(name.clone(), area_hash(world, entity, area));
            }
            if let Some(cost) = area.cost {
                costs.insert(name.clone(), cost);
            }
            areas.push((name, zone(world, entity, area)));
        }
        let links = world
            .all::<WalkLink>()
            .filter(|(id, _)| owns(*id) && world.has::<Transform>(*id))
            .map(|(id, link)| (world.label(id), connection(world, id, link)))
            .collect();
        // Trim each surface to the cell before asking physics for the next one.
        let pieces =
            colliders.into_iter().filter_map(|(name, one)| Some((name, ground(physics, one.entity, one.tile)?)));
        map.prepare_scenery(cell, pieces.chain(areas), links, owned, costs)
    }

    /// Install the planned prefixes for this tick. Omit cells that have left.
    /// Each item gives the batch, the number of tiles present, and whether all of
    /// its entities are present. Call [`look_streamed`](Self::look_streamed) next.
    pub fn stream<'a>(
        &mut self,
        key: &str,
        map: &NavMap,
        cells: impl IntoIterator<Item = (&'a PreparedTiles, usize, bool)>,
    ) -> Result<()> {
        let mut partial = BTreeSet::new();
        let prefixes = cells.into_iter().map(|(ready, count, complete)| {
            if !complete {
                partial.insert(ready.cell());
            }
            (ready, count)
        });
        let changed = if self.mesh.stream_source().is_none() && !self.links.is_empty() {
            // An ordinary Navigation may already have picked up these scene links.
            // Let their cells own them now. Keep links put on the mesh by the game.
            let mut mesh = self.mesh.clone();
            for name in &self.links {
                mesh.remove_link(name);
            }
            mesh.stream(key, map, prefixes)?;
            self.mesh = mesh;
            self.links.clear();
            true
        } else {
            self.mesh.stream(key, map, prefixes)?
        };
        self.arriving = Arriving { partial, changed: changed || self.arriving.changed };
        Ok(())
    }

    /// Apply changes in the live world after [`stream`](Self::stream). Give the
    /// current grid cell of an entity, or `None` for extra scenery such as a room.
    pub fn look_streamed(
        &mut self,
        world: &World,
        physics: &Physics,
        tick: u64,
        owner: impl Fn(Entity) -> Option<Cell>,
    ) -> Vec<Fault> {
        let due = self.arriving.changed || tick.is_multiple_of(OFTEN);
        let present = |id| owner(id).is_none_or(|cell| self.mesh.installed(cell) != 0);
        let mut edits = Edits::default();
        if due {
            self.scenery_changes(world, physics, &present, &mut edits);
        } else {
            edits.removed.extend(self.mesh.hidden_pieces().cloned());
        }
        // Links and costs can change without changing a single triangle.
        let costs = self.area_costs(world, &present);
        self.link_changes(world, &present, &mut edits);
        if let Err(fault) = self.mesh.edit_stream(edits.pieces, edits.removed, edits.links, costs) {
            return vec![fault];
        }
        self.links = edits.changed_links;
        if due {
            self.made = edits.made;
            self.arriving.changed = false;
            return self.mesh.problems();
        }
        Vec::new()
    }

    fn area_costs(&self, world: &World, present: &impl Fn(Entity) -> bool) -> BTreeMap<String, f32> {
        // A zone can reach into a neighbour whose own entities arrive first.
        // Its prepared cost applies until the live source can speak for itself.
        let mut waiting: BTreeMap<_, _> = self
            .mesh
            .batches()
            .flat_map(|(batch, _)| batch.costs().map(|(name, area, cost)| (name, (area, cost))))
            .collect();
        for (batch, _) in self.mesh.batches() {
            if !self.arriving.partial.contains(&batch.cell()) {
                waiting.retain(|name, _| !batch.owned().contains_key(*name));
            }
        }
        let mut costs = BTreeMap::new();
        for (id, area) in world.all::<WalkArea>() {
            if present(id) && world.has::<Transform>(id) {
                if !waiting.is_empty() {
                    waiting.remove(&(world.label(id) + AREA));
                }
                if let Some(cost) = area.cost {
                    costs.insert(kind(world, id, area), cost);
                }
            }
        }
        for (area, cost) in waiting.into_values() {
            costs.entry(area.clone()).or_insert(cost);
        }
        costs
    }

    fn scenery_changes(&self, world: &World, physics: &Physics, present: &impl Fn(Entity) -> bool, edits: &mut Edits) {
        let mut original = BTreeMap::new();
        for (batch, _) in self.mesh.batches() {
            let complete = !self.arriving.partial.contains(&batch.cell());
            for (name, &stamp) in batch.owned() {
                original.insert(name.as_str(), (stamp, complete));
            }
        }
        let mut observe = |name: String, stamp: u64, build: &dyn Fn() -> Option<Piece>| {
            if original.remove(name.as_str()).is_some_and(|(before, _)| before == stamp) {
                return;
            }
            if self.made.get(&name) != Some(&stamp) || !self.mesh.pieces().contains_key(&name) {
                let Some(piece) = build() else { return };
                edits.pieces.insert(name.clone(), Some(piece));
            }
            edits.made.insert(name, stamp);
        };
        if self.mesh.tile_count() != 0 {
            for one in physics.scenery() {
                if present(one.entity) && !goes(world, one.entity) {
                    observe(name_of(world, &one), one.hash, &|| ground(physics, one.entity, one.tile));
                }
            }
            for (id, area) in world.all::<WalkArea>() {
                if present(id) && world.has::<Transform>(id) {
                    observe(world.label(id) + AREA, area_hash(world, id, area), &|| Some(zone(world, id, area)));
                }
            }
        }
        // An absent neighbour, or an entity that has not arrived yet, is no edit.
        for (name, (_, complete)) in original {
            if complete || self.mesh.hidden_pieces().any(|known| known == name) {
                edits.removed.insert(name.to_owned());
            } else if let Some(&stamp) = self.made.get(name) {
                edits.made.insert(name.to_owned(), stamp);
            }
        }
        for name in self.mesh.pieces().keys() {
            if !edits.made.contains_key(name) {
                edits.pieces.insert(name.clone(), None);
            }
        }
    }

    fn link_changes(&self, world: &World, present: &impl Fn(Entity) -> bool, edits: &mut Edits) {
        let mut current: BTreeMap<_, _> = world
            .all::<WalkLink>()
            .filter(|(id, _)| present(*id) && world.has::<Transform>(*id))
            .map(|(id, link)| (world.label(id), connection(world, id, link)))
            .collect();
        let mut gone = self.links.clone();
        for (batch, _) in self.mesh.batches() {
            let partial = self.arriving.partial.contains(&batch.cell());
            for (name, original) in batch.links() {
                let changed = gone.remove(name);
                let link = current.remove(name);
                if partial && link.is_none() {
                    if changed {
                        edits.changed_links.insert(name.clone());
                    }
                    continue;
                }
                // A game may have edited the link directly on the mesh. Leave that
                // alone while the entity still agrees with its prepared definition.
                if link.as_ref() != Some(original) {
                    edits.changed_links.insert(name.clone());
                } else if !changed {
                    continue;
                }
                if self.mesh.links().get(name) != link.as_ref() {
                    edits.links.insert(name.clone(), link);
                }
            }
        }
        for (name, link) in current {
            gone.remove(&name);
            if self.mesh.links().get(&name) != Some(&link) {
                edits.links.insert(name.clone(), Some(link));
            }
            edits.changed_links.insert(name);
        }
        for name in gone {
            if self.mesh.links().contains_key(&name) {
                edits.links.insert(name, None);
            }
        }
    }
}

#[derive(Default)]
struct Edits {
    made: BTreeMap<String, u64>,
    pieces: BTreeMap<String, Option<Piece>>,
    removed: BTreeSet<String>,
    changed_links: BTreeSet<String>,
    links: BTreeMap<String, Option<Link>>,
}
