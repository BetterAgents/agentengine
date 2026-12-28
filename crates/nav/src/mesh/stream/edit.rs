//! Live changes are separate from the worker's input. Only touched tiles and their seams change.
use super::{Batch, Cell, Link, NavMesh, Piece, PreparedTiles, Stream, Tile, Tiles, check_link};
use agentengine_core::{Fault, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug)]
pub(super) struct Edited {
    tiles: Arc<[Tile]>,
    areas: Vec<String>,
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
        changed: impl Fn(Cell, &Batch) -> bool,
    ) -> Result<()> {
        if pieces.is_empty() && self.removed.is_empty() {
            self.edited.clear();
            return Ok(());
        }
        self.edited.retain(|cell, _| self.live.contains_key(cell));
        for (&cell, (batch, _)) in &self.live {
            if !changed(cell, &batch.0) {
                continue;
            }
            if let Some(edit) = self.rebuild(cell, &batch.0, pieces)? {
                self.edited.insert(cell, Arc::new(edit));
            } else {
                self.edited.remove(&cell);
            }
        }
        Ok(())
    }

    fn rebuild(&self, cell: Cell, base: &Batch, pieces: &BTreeMap<String, Piece>) -> Result<Option<Edited>> {
        let ([x, z], [right, back]) = self.layout.span(cell)?;
        let mut work = NavMesh {
            plan: base.plan,
            low: (x, z),
            count: (right - x, back - z),
            tiles: Tiles::Grid(base.tiles.clone()),
            areas: base.areas.clone(),
            ..NavMesh::default()
        };
        let mut dirty = BTreeSet::new();
        let mut touch = |piece: &Piece| {
            let Some((low, high)) = piece.bounds() else { return false };
            let (a, b) = (work.tile_at(low, 1), work.tile_at(high, -1));
            let (x0, x1) = (a.0.max(x), b.0.min(right - 1));
            let (z0, z1) = (a.1.max(z), b.1.min(back - 1));
            for j in z0..=z1 {
                for i in x0..=x1 {
                    dirty.insert(((j - z) * (right - x) + i - x) as usize);
                }
            }
            x0 <= x1 && z0 <= z1
        };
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
        used.extend(
            base.pieces.iter().filter(|(name, _)| !pieces.contains_key(*name) && !self.removed.contains(*name)),
        );
        let again: Vec<_> = dirty.into_iter().collect();
        let parts = work.parts(&again, used.into_values());
        work.rebuild_parts(&again, &parts);
        let near: BTreeSet<usize> =
            again.iter().flat_map(|&i| work.around(i).into_iter().flatten().chain([i])).collect();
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
        self.refresh_edits(&pieces, |_, _| true)?;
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
            // Revisit the prepared input by name and both ends of a live move by
            // extent. A distant edit keeps every tile of an already edited cell.
            let bounds: Vec<_> = changed
                .iter()
                .flat_map(|name| [self.pieces.get(name), pieces.get(name)])
                .flatten()
                .filter_map(Piece::bounds)
                .map(|(a, b)| (self.tile_at(a, 1), self.tile_at(b, -1)))
                .collect();
            stream.refresh_edits(&pieces, |_, batch| {
                let low = batch.tiles[0].at;
                let high = batch.tiles[batch.tiles.len() - 1].at;
                changed.iter().any(|name| batch.pieces.contains_key(name))
                    || bounds.iter().any(|(a, b)| a.0 <= high.0 && b.0 >= low.0 && a.1 <= high.1 && b.1 >= low.1)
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
