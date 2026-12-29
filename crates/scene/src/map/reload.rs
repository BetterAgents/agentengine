//! Replace the map atomically. File changes override the same fields in sleeping and live entities.
use super::files::Index;
use super::{Budget, Cell, Map, Scenes};
use crate::reload::{Derived, obsolete, same_save};
use crate::{Edits, is_warning};
use agentengine_core::{Fault, Result, Tick};
use agentengine_reflect::{Change, Value};
use agentengine_world::{AnyComponent, Entity};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

impl Scenes {
    /// Apply edits to a running map. The old files, world, promises and worker results survive a bad edit.
    /// Removing a cell intentionally requires changing the map in the same edit.
    pub fn reload_map(&mut self, map: &mut Map, edits: &Edits) -> Result<Vec<Change>, Vec<Fault>> {
        self.reload_map_with_derived(map, edits, |_, _| None)
    }

    /// Like [Self::reload_map], applying [Self::reload_with_derived] to
    /// both live entities and their saved changes in sleeping cells.
    pub fn reload_map_with_derived(
        &mut self,
        map: &mut Map,
        edits: &Edits,
        derive: fn(&[AnyComponent], &[AnyComponent]) -> Option<AnyComponent>,
    ) -> Result<Vec<Change>, Vec<Fault>> {
        let new = self.edited(edits)?;
        let types = map.world.types();
        let mut faults: Vec<_> = new.check_files(types, false).into_iter().filter(|fault| !is_warning(fault)).collect();
        for name in new.maps().filter(|&name| name != map.name()) {
            if let Err(other) = Index::read(&new, types, name) {
                faults.extend(other);
            }
        }
        let path = crate::Kind::Map.path(map.name());
        for source in map.index.sources.values() {
            let file = &source.template.file;
            if !new.files.contains_key(file) && !edits.0.contains_key(&path) {
                faults.push(
                    Fault::new("a scene of the running map is missing")
                        .at(file, 0)
                        .fix("restore it or edit the map together with the scene"),
                );
            }
        }
        let index = Index::read(&new, types, map.name());
        if let Err(other) = &index {
            faults.extend(other.iter().cloned());
        }
        if !faults.is_empty() {
            faults.sort_by(|a, b| (&a.file, a.line, &a.cause).cmp(&(&b.file, b.line, &b.cause)));
            faults.dedup_by(|a, b| (&a.file, a.line, &a.cause) == (&b.file, b.line, &b.cause));
            return Err(faults);
        }
        let index = index?;
        if map.files_hash() == index.hash {
            *self = new;
            return Ok(Vec::new());
        }
        let mut changes = Vec::new();
        let mut changed = BTreeSet::new();
        if let (Some(before), Some(after)) = (self.files.get(&path), new.files.get(&path))
            && !Arc::ptr_eq(before, after)
        {
            let (before, after) = (before.root.value(), after.root.value());
            if before != after {
                changes.push(Change { path: path.clone(), before, after });
            }
        }
        for (cell, source) in &index.sources {
            if let Some(old) = map.index.sources.get(cell) {
                if old.hash == source.hash {
                    continue;
                }
                let diff =
                    self.diff(types, &old.template.file, &new, &source.template.file).map_err(|fault| vec![fault])?;
                changes.extend(diff);
            } else {
                changes.push(Change {
                    path: cell.to_string(),
                    before: Value::Null,
                    after: source.template.file.clone().into(),
                });
            }
            changed.insert(cell.clone());
        }
        for (cell, source) in &map.index.sources {
            if index.sources.contains_key(cell) {
                continue;
            }
            if map.holds(cell) > 0 {
                return Err(vec![
                    Fault::new(format!("cell {cell} is held"))
                        .at(&path, 0)
                        .fix("release it before taking it out of the map"),
                ]);
            }
            changes.push(Change {
                path: cell.to_string(),
                before: source.template.file.clone().into(),
                after: Value::Null,
            });
            changed.insert(cell.clone());
        }
        if changes.is_empty() {
            // The order of declarations can change the file hash even if every field compares equal.
            changes.push(Change { path, before: map.files_hash().into(), after: index.hash.into() });
        }
        let mut staged = map.clone();
        staged.replace(index, &changed, derive).map_err(|fault| vec![fault])?;
        *map = staged;
        *self = new;
        Ok(changes)
    }
}

impl Map {
    fn replace(&mut self, mut index: Index, changed: &BTreeSet<Cell>, derive: Derived) -> Result<()> {
        index.assign(|name| self.index.names.get(name).copied().or_else(|| Some(self.world.reserve())))?;
        index.locate_doors();
        let old = self.index.clone();
        let mut updated = BTreeSet::new();
        let mut added = BTreeSet::new();
        let mut structural = self.budget() != index.settings.budget;
        for cell in changed {
            if let Some(source) = old.sources.get(cell) {
                structural |= index.sources.get(cell).is_none_or(|next| {
                    (source.colliders != next.colliders && !self.state.work.contains_key(cell))
                        || source.ids.iter().any(|id| !index.by_id.contains_key(id))
                });
                updated.extend(source.ids.iter().copied());
            }
            if let Some(source) = index.sources.get(cell) {
                for &id in &source.ids {
                    if old.by_id.get(&id).is_none_or(|(home, _)| home != cell) {
                        added.insert(id);
                    }
                    updated.insert(id);
                }
            }
        }
        self.state.held.retain(|cell, _| index.sources.contains_key(cell));
        self.state.live.retain(|cell| index.sources.contains_key(cell));
        self.state.left.retain(|cell, _| index.sources.contains_key(cell));
        self.state.work.retain(|cell, _| index.sources.contains_key(cell));
        for (cell, (amount, _)) in &mut self.state.work {
            if old.sources.get(cell).is_some_and(|s| s.colliders == *amount) {
                *amount = index.sources[cell].colliders;
            }
        }
        for (cell, &(colliders, tiles)) in &self.state.work {
            index.settings.budget.check_work(cell, colliders, tiles)?;
        }
        self.state.moved.retain(|id, cell| index.sources.contains_key(cell) && index.by_id.contains_key(id));
        for cell in index.sources.keys().filter(|cell| matches!(cell, Cell::Always(_))) {
            self.state.live.insert(cell.clone());
        }
        structural |= !added.is_empty();
        self.index = Arc::new(index);
        // The worker captures the immutable inputs of the old index. The game
        // attaches a new one after accepting the edit and before the next step.
        self.worker = None;
        self.world.set_margin(None);
        self.prepared.clear();
        for id in updated {
            let live = self.world.contains(id);
            if !live && !self.world.is_reserved(id) {
                // A file is allowed to remove a name already despawned by the game.
                self.active.remove(&id);
                self.linked.remove(&id);
                self.state.hidden.remove(&id);
                self.state.waiting.remove(&id);
                continue;
            }
            if live {
                self.suspend(id);
            }
            let Some((home, _)) = self.index.by_id.get(&id) else {
                self.away.remove(&id);
                self.world.resume(id);
                self.world.despawn(id);
                continue;
            };
            let current = self.index.original(id)?;
            if let Some(mut patch) = self.away.remove(&id) {
                let before = old.original(id)?;
                let changes = Arc::make_mut(&mut patch);
                changes.rebase(&before, &current);
                // A generated component absent from the file is a single
                // addition. Preserve all other edits, including overrides.
                if let Some((name, value)) = obsolete(derive, &before.components, &current.components) {
                    changes.edits.retain(|edit| {
                        edit.remove
                            || !same_save(&edit.value, &value)
                            || !matches!(edit.path.as_slice(), [section, part] if section == "with" && part == name)
                    });
                }
                if !patch.edits.is_empty() {
                    current.changed(self.world.types(), &patch)?;
                    self.away.insert(id, patch);
                }
            }
            let born = added.contains(&id) && self.is_live(home) && self.finish(home, false).is_none();
            if live || born {
                self.insert(id, Arc::new(current))?;
            }
        }
        self.bind()?;
        if structural {
            self.replan(&added)?;
        } else {
            self.restart_jobs();
        }
        Ok(())
    }

    /// Reuse the first outstanding tick and the work already done. Only new members or a changed
    /// count budget can require an extra tick. A value edit leaves the old schedule byte for byte.
    fn replan(&mut self, added: &BTreeSet<Entity>) -> Result<()> {
        struct Request {
            first: Tick,
            done: Budget,
            ids: Vec<Entity>,
        }
        let mut requests = BTreeMap::new();
        for batch in std::mem::take(&mut self.state.future).into_values().flatten() {
            if !self.index.sources.contains_key(&batch.cell) {
                continue;
            }
            let request = requests.entry((batch.cell.clone(), batch.arriving)).or_insert_with(|| Request {
                first: batch.tick,
                done: batch.from,
                ids: Vec::new(),
            });
            request.ids.extend(batch.entities().filter(|id| self.index.by_id.contains_key(id) && !added.contains(id)));
        }
        self.jobs.clear();
        self.deadlines.clear();
        let mut requests: Vec<_> = requests.into_iter().collect();
        requests.sort_by_key(|(_, request)| request.first);
        for ((cell, arriving), mut request) in requests {
            if arriving {
                request.ids.extend(added.iter().filter(|id| self.owner(**id) == Some(&cell)).copied());
                if let Some(end) = self.finish(&cell, false) {
                    request.first = request.first.max(Tick(end.0.checked_add(1).ok_or_else(super::changes::damaged)?));
                }
            }
            self.schedule(self.tick(), request.first, cell, arriving, request.ids, request.done)?;
        }
        Ok(())
    }
}
