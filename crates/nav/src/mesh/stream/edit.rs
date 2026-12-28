//! Live changes are separate from the worker's input. Only touched tiles and their seams change.
#[cfg(test)]
mod tests;

use super::{Batch, Cell, Link, NavMesh, Piece, PreparedTiles, Stream, Tile, Tiles, check_link};
use agentengine_core::{Fault, Result, jobs};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug)]
pub(super) struct Edited {
    tiles: Arc<[Tile]>,
    areas: Vec<String>,
}

pub(super) enum Refresh {
    Keep,
    Rebuild,
    Patch(BTreeSet<usize>),
}

type TileBounds = ((i32, i32), (i32, i32));

impl Batch {
    /// Intersect a piece's tile bounds (including the border) with the full rectangle.
    fn touch(&self, (a, b): TileBounds, tiles: &mut BTreeSet<usize>) -> bool {
        let (x, z) = self.tiles[0].at;
        let (right, back) = self.tiles[self.tiles.len() - 1].at;
        let (x0, x1) = (a.0.max(x), b.0.min(right));
        let (z0, z1) = (a.1.max(z), b.1.min(back));
        if x0 > x1 || z0 > z1 {
            return false;
        }
        for j in z0..=z1 {
            for i in x0..=x1 {
                tiles.insert(((j - z) * (right - x + 1) + i - x) as usize);
            }
        }
        true
    }
}

impl Stream {
    /// The complete rectangle, including any tiles beyond the current prefix.
    pub(super) fn ground<'a>(&'a self, batch: &'a PreparedTiles) -> (&'a Arc<[Tile]>, &'a [String]) {
        match self.edited.get(&batch.cell()) {
            Some(edit) => (&edit.tiles, &edit.areas),
            None => (&batch.0.tiles, &batch.0.areas),
        }
    }

    /// A change of prefix, here or next door, costs no rasterisation.
    pub(super) fn refresh_edits(
        &mut self,
        pieces: &BTreeMap<String, Piece>,
        refresh: impl Fn(Cell, &Batch) -> Refresh,
    ) -> Result<()> {
        if pieces.is_empty() && self.removed.is_empty() {
            self.edited.clear();
            return Ok(());
        }
        self.edited.retain(|cell, _| self.live.contains_key(cell));
        // An opening can touch several cells. Each builds against its own
        // prepared border. Join the answers in cell order, even on failure.
        let mut dirty = Vec::new();
        for (&cell, (batch, _)) in &self.live {
            let change = refresh(cell, &batch.0);
            if !matches!(change, Refresh::Keep) {
                dirty.push((cell, &batch.0, change));
            }
        }
        let edits = jobs::map(&dirty, |(cell, batch, change)| {
            let previous = match change {
                Refresh::Patch(tiles) => self.edited.get(cell).map(|old| (old.as_ref(), tiles.clone())),
                _ => None,
            };
            self.rebuild(*cell, batch, pieces, previous)
        });
        for ((cell, _, _), edit) in dirty.into_iter().zip(edits) {
            if let Some(edit) = edit? {
                self.edited.insert(cell, Arc::new(edit));
            } else {
                self.edited.remove(&cell);
            }
        }
        Ok(())
    }

    fn rebuild(
        &self,
        cell: Cell,
        base: &Batch,
        pieces: &BTreeMap<String, Piece>,
        previous: Option<(&Edited, BTreeSet<usize>)>,
    ) -> Result<Option<Edited>> {
        let ([x, z], [right, back]) = self.layout.span(cell)?;
        let mut work = NavMesh {
            plan: base.plan,
            low: (x, z),
            count: (right - x, back - z),
            tiles: Tiles::Grid(base.tiles.clone()),
            areas: base.areas.clone(),
            ..NavMesh::default()
        };
        // All tiles that still differ from the prepared ground, even outside this change.
        let mut dirty = BTreeSet::new();
        let mut touch = |piece: &Piece| work.tile_bounds(piece).is_some_and(|bounds| base.touch(bounds, &mut dirty));
        // Both ends of a move matter, even when the piece now lies outside its old cell.
        for name in self.removed.iter().chain(pieces.keys()) {
            if let Some(before) = base.pieces.get(name) {
                touch(before);
            }
        }
        let mut used: BTreeMap<_, _> = pieces.iter().filter(|(_, piece)| touch(piece)).collect();
        if dirty.is_empty() {
            return Ok(None);
        }
        // Leave the worker's area numbers intact on every unchanged tile.
        let names = work.areas.iter().chain(used.values().map(|piece| &piece.area));
        for name in NavMesh::area_names(names)? {
            if !work.areas.contains(&name) {
                work.areas.push(name);
            }
        }
        let (changed, again) = if let Some((old, mut changed)) = previous {
            // A new name can shift the numbers of other live areas. Numbers break ties
            // on coincident surfaces, so revisit their inputs even where covered.
            if old.areas != work.areas {
                for piece in used.values() {
                    let area = work.area(&piece.area) as usize;
                    if area >= base.areas.len()
                        && old.areas.get(area) != Some(&piece.area)
                        && let Some(bounds) = work.tile_bounds(piece)
                    {
                        base.touch(bounds, &mut changed);
                    }
                }
            }
            work.tiles = Tiles::Grid(old.tiles.clone());
            let tiles = work.tiles.grid_mut();
            for &i in changed.difference(&dirty) {
                tiles[i] = base.tiles[i].clone();
            }
            let again: Vec<_> = changed.intersection(&dirty).copied().collect();
            (changed, again)
        } else {
            let again = dirty.iter().copied().collect();
            (dirty, again)
        };
        if !again.is_empty() {
            used.extend(
                base.pieces.iter().filter(|(name, _)| !pieces.contains_key(*name) && !self.removed.contains(*name)),
            );
            let parts = work.parts(&again, used.into_values());
            work.rebuild_parts(&again, &parts);
        }
        // A restored tile can have edited neighbours, and both sides need their new seams.
        let near: BTreeSet<usize> =
            changed.iter().flat_map(|&i| work.around(i).into_iter().flatten().chain([i])).collect();
        work.connect(&near.into_iter().collect::<Vec<_>>());
        Ok(Some(Edited { tiles: work.tiles.into_grid(), areas: work.areas }))
    }

    pub(in crate::mesh) fn restore_edits(
        mut self,
        pieces: BTreeMap<String, Piece>,
        removed: BTreeSet<String>,
        links: BTreeMap<String, Link>,
        costs: BTreeMap<String, f32>,
        version: u64,
    ) -> Result<NavMesh> {
        self.removed = removed;
        self.costs = costs;
        for (name, piece) in &pieces {
            piece.check(name)?;
        }
        if self.source.is_some() {
            for (name, link) in &links {
                check_link(name, link, None)?;
            }
        }
        self.check_edits(&pieces)?;
        self.refresh_edits(&pieces, |_, _| Refresh::Rebuild)?;
        let mut mesh = NavMesh {
            plan: self.layout.plan,
            settings: self.layout.settings.clone(),
            version: version.wrapping_sub(1),
            ..NavMesh::default()
        };
        mesh.replace(self, Arc::new(links), Arc::new(pieces))?;
        Ok(mesh)
    }

    fn check_edits(&self, pieces: &BTreeMap<String, Piece>) -> Result<()> {
        if self.source.is_none() && (!pieces.is_empty() || !self.removed.is_empty() || !self.costs.is_empty()) {
            return Err(Fault::new("a navigation save mixes a map and loose pieces")
                .fix("restore the map from its prepared cells or give live edits a source key"));
        }
        if let Some(name) = self.removed.iter().find(|name| pieces.contains_key(*name)) {
            return Err(Fault::new(format!("navigation both replaces and removes piece `{name}`"))
                .fix("choose one change for each piece"));
        }
        if let Some((area, _)) = self.costs.iter().find(|(_, cost)| cost.is_nan() || **cost < 0.) {
            return Err(Fault::new(format!("navigation area `{area}` has a bad cost"))
                .fix("use a nonnegative cost or infinity"));
        }
        Ok(())
    }
}

impl NavMesh {
    fn tile_bounds(&self, piece: &Piece) -> Option<TileBounds> {
        let (low, high) = piece.bounds()?;
        Some((self.tile_at(low, 1), self.tile_at(high, -1)))
    }

    /// Apply live edits to a named [`stream`](Self::stream) together. A piece replaces
    /// its prepared namesake wherever it occurs, including margins. `None` clears that
    /// replacement. Give the complete set of names to hide and area costs to override.
    /// A link can wait for either end to arrive. A `None` link removes it.
    pub fn edit_stream(
        &mut self,
        changes: BTreeMap<String, Option<Piece>>,
        removed: BTreeSet<String>,
        edits: BTreeMap<String, Option<Link>>,
        costs: BTreeMap<String, f32>,
    ) -> Result<()> {
        let Some(old) = self.stream.as_ref().filter(|s| s.source.is_some()) else {
            return Err(Fault::new("no named navigation map for live edits")
                .fix("call stream first, or change an ordinary mesh with put and remove"));
        };
        if changes.is_empty() && old.removed == removed && edits.is_empty() && old.costs == costs {
            return Ok(());
        }
        let changed: BTreeSet<_> = changes.keys().chain(old.removed.symmetric_difference(&removed)).cloned().collect();
        let mut stream = (**old).clone();
        stream.removed = removed;
        stream.costs = costs;
        let mut pieces = self.pieces.clone();
        for (name, piece) in changes {
            if let Some(piece) = piece {
                piece.check(&name)?;
                Arc::make_mut(&mut pieces).insert(name, piece);
            } else {
                Arc::make_mut(&mut pieces).remove(&name);
            }
        }
        stream.check_edits(&pieces)?;
        let mut links = self.links.clone();
        for (name, link) in edits {
            if let Some(link) = link {
                check_link(&name, &link, None)?;
                Arc::make_mut(&mut links).insert(name, link);
            } else {
                Arc::make_mut(&mut links).remove(&name);
            }
        }
        if !changed.is_empty() {
            // Both ends of a move matter. The prepared namesake changes only when it
            // becomes hidden or visible, wherever a batch has kept it in its margin.
            let bounds: Vec<_> = changed
                .iter()
                .flat_map(|name| [self.pieces.get(name), pieces.get(name)])
                .flatten()
                .filter_map(|piece| self.tile_bounds(piece))
                .collect();
            let prepared: Vec<_> = changed
                .iter()
                .filter(|name| {
                    let was_hidden = old.removed.contains(*name) || self.pieces.contains_key(*name);
                    let hidden = stream.removed.contains(*name) || pieces.contains_key(*name);
                    was_hidden != hidden
                })
                .collect();
            stream.refresh_edits(&pieces, |_, batch| {
                let mut tiles = BTreeSet::new();
                for &range in &bounds {
                    batch.touch(range, &mut tiles);
                }
                for name in &prepared {
                    if let Some(range) = batch.pieces.get(*name).and_then(|piece| self.tile_bounds(piece)) {
                        batch.touch(range, &mut tiles);
                    }
                }
                if tiles.is_empty() { Refresh::Keep } else { Refresh::Patch(tiles) }
            })?;
            return self.replace(stream, links, pieces);
        }
        self.stream = Some(Arc::new(stream));
        self.version = self.version.wrapping_add(1);
        if Arc::ptr_eq(&links, &self.links) {
            self.rehash();
        } else {
            self.links = links;
            self.finish();
        }
        Ok(())
    }

    /// Prepared pieces hidden by edits, including those in the margin of a neighbouring cell.
    pub fn hidden_pieces(&self) -> impl Iterator<Item = &String> {
        self.stream.iter().flat_map(|stream| stream.removed.iter())
    }
}
