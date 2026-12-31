//! The files supply every unchanged value. The world supplies ordinary spawns and the free list.
//! Only occupancy, the schedule, changes and tombstones need to travel with a map.
use super::changes::{Patch, damaged};
use super::files::Index;
use super::schedule::{Run, State};
use super::{Map, Scenes};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Kind, Part, Reader, Reflect, Shape, Shapes, StateHash, Value};
use agentengine_world::{Entity, Types, World};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Reflect)]
struct Saved {
    map: String,
    hash: u64,
    /// Empty unless a reload has changed the order of entities.
    layout: Vec<Run>,
    state: State,
    present: Vec<Run>,
    removed: BTreeSet<Entity>,
    changes: BTreeMap<Entity, Patch>,
    world: Value,
}

fn expand(runs: &[Run], max: usize) -> Result<Vec<Entity>> {
    let mut ids = Vec::new();
    for run in runs {
        if run.len == 0 || run.len as usize > max - ids.len() || run.first.index() as u64 + u64::from(run.len) > 1 << 32
        {
            return Err(damaged());
        }
        ids.extend(run.ids());
    }
    Ok(ids)
}

impl Index {
    fn validate(&self, state: &State) -> Result<()> {
        let cells = state
            .live
            .iter()
            .chain(state.held.keys())
            .chain(state.left.keys())
            .chain(state.work.keys())
            .chain(state.moved.values());
        if cells.into_iter().any(|cell| !self.sources.contains_key(cell))
            || state.held.values().any(|count| *count == 0)
            || state.moved.keys().any(|id| !self.by_id.contains_key(id))
            || state.left.values().any(|tick| Some(*tick) > state.tick)
        {
            return Err(damaged());
        }
        let limit = self.settings.budget;
        for (cell, &(colliders, tiles)) in &state.work {
            limit.check_work(cell, colliders, tiles)?;
        }
        for (&id, hidden) in &state.hidden {
            let Some(&last) = hidden.last() else { return Err(damaged()) };
            if !self.by_id.contains_key(&id) || last >= self.original(id)?.links.len() {
                return Err(damaged());
            }
        }
        let mut finished = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for (&at, batches) in &state.future {
            if state.tick.is_some_and(|tick| at <= tick.0)
                || batches.is_empty()
                || batches.windows(2).any(|pair| pair[0].cell >= pair[1].cell)
            {
                return Err(damaged());
            }
            let mut room = limit;
            for batch in batches {
                let key = (&batch.cell, batch.arriving);
                if batch.tick.0 != at
                    || !self.sources.contains_key(&batch.cell)
                    || finished.contains(&key)
                    || batch.from.entities.checked_add(batch.count.entities).is_none()
                    || batch.from.colliders.checked_add(batch.count.colliders).is_none()
                    || batch.from.tiles.checked_add(batch.count.tiles).is_none()
                {
                    return Err(damaged());
                }
                seen.insert(key);
                if batch.last {
                    finished.insert(key);
                }
                let ids = expand(&batch.members, self.by_id.len())?;
                if ids.len() != batch.count.entities as usize || ids.iter().any(|id| !self.by_id.contains_key(id)) {
                    return Err(damaged());
                }
                room.entities = room.entities.checked_sub(batch.count.entities).ok_or_else(damaged)?;
                room.colliders = room.colliders.checked_sub(batch.count.colliders).ok_or_else(damaged)?;
                room.tiles = room.tiles.checked_sub(batch.count.tiles).ok_or_else(damaged)?;
            }
        }
        if seen != finished {
            return Err(damaged());
        }
        Ok(())
    }
}

impl Map {
    fn saved(&self) -> Saved {
        let supplied = |id: Entity| self.index.by_id.contains_key(&id);
        let mut changes: BTreeMap<_, _> = self.away.iter().map(|(&id, patch)| (id, (**patch).clone())).collect();
        for (&id, original) in &self.active {
            if !self.world.contains(id) {
                continue;
            }
            let patch = self.difference(id, &self.visible(id, original), false);
            if !patch.edits.is_empty() {
                changes.insert(id, patch);
            }
        }
        let removed = self
            .index
            .by_id
            .keys()
            .copied()
            .filter(|&id| !self.world.contains(id) && !self.world.is_reserved(id))
            .collect();
        Saved {
            map: self.index.name.clone(),
            hash: self.files_hash(),
            layout: self.index.layout.clone(),
            state: self.state.clone(),
            present: Run::of(self.world.entities().filter(|&id| supplied(id))),
            removed,
            changes,
            world: self.world.save_except(supplied),
        }
    }

    fn restore(mut saved: Saved, reader: &mut Reader) -> Result<Self> {
        let scenes = reader.context::<Scenes>().ok_or_else(|| {
            Fault::new(format!("the files for map `{}` are missing", saved.map))
                .fix("give the save reader the Scenes and Types of the game")
        })?;
        let types = reader.context::<Types>().ok_or_else(|| {
            Fault::new("the component types for the map are missing").fix("give the save reader the Types of the game")
        })?;
        let types = Arc::new(scenes.with_map_types(&types).into_owned());
        let mut index = Index::read(&scenes, &types, &saved.map).map_err(crate::one)?;
        if saved.hash != index.hash {
            return Err(Fault::new(format!("the files of map `{}` have changed since the save", saved.map))
                .fix("use the matching files or reload the running map before saving it"));
        }
        let count = index.by_id.len();
        if !saved.layout.is_empty() {
            let layout = expand(&saved.layout, count)?;
            if layout.len() != count || layout.iter().collect::<BTreeSet<_>>().len() != count {
                return Err(damaged());
            }
            let mut ids = layout.into_iter();
            index.assign(|_| ids.next())?;
            index.locate_doors();
        }
        index.validate(&saved.state)?;
        let occupied = expand(&saved.present, count)?;
        let present: BTreeSet<_> = occupied.iter().copied().collect();
        if present
            .iter()
            .chain(saved.removed.iter())
            .chain(saved.changes.keys())
            .any(|id| !index.by_id.contains_key(id))
            || occupied.len() != present.len()
            || !present.is_disjoint(&saved.removed)
            || saved.removed.iter().any(|id| saved.changes.contains_key(id))
        {
            return Err(damaged());
        }
        let supplied: Vec<_> = index
            .by_id
            .keys()
            .filter(|id| !saved.removed.contains(id))
            .map(|&id| (id, present.contains(&id)))
            .collect();
        let world =
            reader.giving(types, |reader| World::restore_with(&saved.world, reader, &supplied)).ok_or_else(damaged)?;
        let mut map = Self::empty(world, index, saved.state);
        for (id, patch) in std::mem::take(&mut saved.changes) {
            if !present.contains(&id) {
                // Never leave a damaged change waiting to fail halfway through an arrival.
                map.index.original(id)?.changed(map.world.types(), &patch)?;
            }
            map.away.insert(id, Arc::new(patch));
        }
        for id in present {
            map.place(id, Arc::new(map.index.original(id)?), true)?;
        }
        map.restart_jobs();
        Ok(map)
    }
}

impl Reflect for Map {
    fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut dyn std::any::Any)) {
        self.world.visit_mut(visit);
    }

    fn part_kind(&self) -> Kind {
        Kind::Object
    }

    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        visit(Part { key: "map", item: &self.index.name, saved: true });
        visit(Part { key: "state", item: &self.state, saved: true });
        visit(Part { key: "world", item: &self.world, saved: true });
    }

    fn to_save(&self) -> Value {
        self.saved().to_save()
    }

    fn hash_state(&self, hash: &mut StateHash) {
        hash.bytes(self.name().as_bytes());
        hash.word(self.files_hash());
        self.index.layout.hash_state(hash);
        self.state.hash_state(hash);
        self.world.hash_state(hash);
        hash.word(self.away.len() as u64);
        for (id, patch) in &self.away {
            id.hash_state(hash);
            patch.hash_state(hash);
        }
    }

    fn copy_state(&self, reader: &mut Reader) -> Option<Self> {
        Some(Self {
            world: self.world.copy_state(reader)?,
            index: self.index.clone(),
            state: self.state.clone(),
            active: self.active.clone(),
            linked: self.linked.clone(),
            away: self.away.clone(),
            jobs: self.jobs.clone(),
            worker: self.worker.clone(),
            prepared: self.prepared.clone(),
            deadlines: self.deadlines.clone(),
            warnings: self.warnings.clone(),
        })
    }

    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        match path {
            ["world", rest @ ..] => self.world.set_at(rest, value, reader),
            [] => {
                if let Some(map) = Self::from_value(value, reader) {
                    *self = map;
                }
            }
            _ => reader
                .problem("cell decisions cannot be edited", "change an entity below world or use hold and release"),
        }
    }

    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        if reader.is_finite() {
            reader.problem("only a save has a whole map", "change what is in its world");
            return None;
        }
        let result = agentengine_reflect::parse::<Saved>(value).and_then(|saved| Self::restore(saved, reader));
        match result {
            Ok(map) => Some(map),
            Err(fault) => {
                reader.problem(fault.cause, fault.fix);
                None
            }
        }
    }

    fn describe(_: &mut Shapes) -> Shape {
        Shape::Any
    }
}
