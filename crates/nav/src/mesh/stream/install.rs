//! Apply all planned prefixes at once, in an order independent of the workers.
use super::{
    Cell, Layout, Link, NavMap, NavMesh, Piece, PreparedTiles, SIDES, Stream, Tile, add_links, check_count, check_total,
};
use agentengine_core::{Fault, Result, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

impl Layout {
    pub(super) fn check(&self, cell: Cell, ready: &PreparedTiles, count: usize) -> Result<()> {
        self.span(cell)?;
        if ready.cell() != cell || self.plan != ready.0.plan || self.width != ready.0.width {
            return Err(Fault::new(format!("the tiles for cell {cell:?} do not fit this map"))
                .fix("prepare them with the same map width and navigation settings"));
        }
        check_count(cell, count, ready.tile_count())
    }
}

impl NavMesh {
    /// Put all the ground and links of a cell in place, or replace the previous version.
    pub fn install(&mut self, ready: &PreparedTiles) -> Result<()> {
        self.install_prefix(ready, ready.tile_count())
    }

    /// Keep only the first `count` tiles of the cell, in increasing Z then X.
    /// Increase the count on planned ticks to spread out a large arrival.
    pub fn install_prefix(&mut self, ready: &PreparedTiles, count: usize) -> Result<()> {
        let Some(old) = &self.stream else {
            return Err(Fault::new("a mesh built from pieces cannot take prepared cells")
                .fix("start with NavMap::mesh() for a map, or call put() for a piece"));
        };
        let cell = ready.cell();
        old.layout.check(cell, ready, count)?;
        let previous = old.live.get(&cell);
        let same = previous.is_some_and(|(before, _)| before.hash() == ready.hash());
        if same && previous.is_some_and(|(_, n)| *n == count) {
            return Ok(());
        }
        let mut stream = (**old).clone();
        stream.live.insert(cell, (ready.clone(), count));
        self.update(stream)
    }

    /// Remove a cell and its links. Returns false when it was already away.
    pub fn uninstall(&mut self, cell: Cell) -> bool {
        let Some(old) = &self.stream else { return false };
        if !old.live.contains_key(&cell) {
            return false;
        }
        let mut stream = (**old).clone();
        stream.live.remove(&cell);
        self.update(stream).is_ok()
    }

    /// Set all the prefixes that should be present this tick, removing omitted cells.
    /// The key tells a [`TileResolver`](crate::TileResolver) which sources to use after a save. The whole
    /// change is checked and joined once, in cell order. Returns whether anything changed.
    pub fn stream<'a>(
        &mut self,
        key: &str,
        map: &NavMap,
        cells: impl IntoIterator<Item = (&'a PreparedTiles, usize)>,
    ) -> Result<bool> {
        let same_map = self.stream.as_ref().is_some_and(|old| {
            old.source.as_deref() == Some(key)
                && old.layout.hash == map.layout.hash
                && old.layout.plan == map.layout.plan
                && old.layout.settings.smallest == map.layout.settings.smallest
        });
        let mut stream = Stream::new(map, Some(key.to_owned()));
        for (ready, count) in cells {
            let cell = ready.cell();
            map.layout.check(cell, ready, count)?;
            if stream.live.insert(cell, (ready.clone(), count)).is_some() {
                return Err(Fault::new(format!("duplicate navigation prefix for map cell {cell:?}"))
                    .fix("give the final count of each cell just once"));
            }
        }
        if same_map {
            if self.stream.as_ref().is_some_and(|old| old.batches().eq(stream.batches())) {
                return Ok(false);
            }
            self.update(stream)?;
        } else {
            let mut mesh = map.mesh();
            mesh.version = self.version;
            mesh.links = self.links.clone();
            if let Some(old) = &self.stream {
                for (name, _) in old.links() {
                    Arc::make_mut(&mut mesh.links).remove(name);
                }
            } else {
                mesh.settings.areas.extend(self.settings.areas.clone());
            }
            mesh.update(stream)?;
            *self = mesh;
        }
        Ok(true)
    }

    /// Installed inputs, including partial cells, in coordinate order.
    pub fn batches(&self) -> impl Iterator<Item = (&PreparedTiles, usize)> {
        self.stream.iter().flat_map(|s| s.live.values().map(|(batch, n)| (batch, *n)))
    }

    /// The key of a named stream, even before its first cell arrives.
    pub fn stream_source(&self) -> Option<&str> {
        self.stream.as_ref()?.source.as_deref()
    }

    /// A change of count alone must keep edits to links. Even a deleted link
    /// still belongs to its cell, so that a save can replay the deletion.
    fn update(&mut self, mut stream: Stream) -> Result<()> {
        let old = self.stream.as_ref().expect("updating a map");
        let same = |cell: &Cell, batch: &PreparedTiles| {
            stream.live.get(cell).is_some_and(|(new, _)| batch.hash() == new.hash())
        };
        let mut links = self.links.clone();
        for (cell, (batch, _)) in &old.live {
            if !same(cell, batch) {
                for name in batch.links().keys() {
                    Arc::make_mut(&mut links).remove(name);
                }
            }
        }
        let mut owners = BTreeSet::new();
        for (cell, (batch, _)) in &stream.live {
            if let Some(name) = batch.links().keys().find(|name| !owners.insert(*name)) {
                return Err(Fault::new(format!("link `{name}` of map cell {cell:?} belongs to two cells"))
                    .fix("give each link a unique name and include it in only its own cell"));
            }
            if !batch.links().is_empty() && !old.live.get(cell).is_some_and(|(before, _)| same(cell, before)) {
                add_links(Arc::make_mut(&mut links), batch)?;
            }
        }
        stream.costs.clone_from(&old.costs);
        stream.removed.clone_from(&old.removed);
        stream.edited.clone_from(&old.edited);
        stream.refresh_edits(&self.pieces, |cell, batch| {
            old.live.get(&cell).is_none_or(|(before, _)| before.hash() != batch.key)
        })?;
        self.replace(stream, links, self.pieces.clone())
    }

    /// How many tiles of a map cell are here, including empty tiles.
    pub fn installed(&self, cell: Cell) -> usize {
        self.stream.as_ref().and_then(|s| s.live.get(&cell)).map_or(0, |(_, n)| *n)
    }

    /// Keep tile numbers in world order, even for widely separated islands with no tiles in between.
    pub(super) fn replace(
        &mut self,
        stream: Stream,
        links: Arc<BTreeMap<String, Link>>,
        pieces: Arc<BTreeMap<String, Piece>>,
    ) -> Result<()> {
        let total: usize = stream.live.values().map(|(_, count)| count).sum();
        check_total(total)?;
        let areas = Self::area_names(stream.ground().flat_map(|(_, names)| names))?;
        let tiles = self.join(&stream, &areas, total);
        let extent = |f: fn(&Tile) -> i32| {
            let low = tiles.iter().map(f).min().unwrap_or(0);
            let count = tiles.iter().map(f).max().map_or(0, |high| high - low + 1);
            (low, count)
        };
        ((self.low.0, self.count.0), (self.low.1, self.count.1)) = (extent(|t| t.at.0), extent(|t| t.at.1));
        self.tiles = tiles.into();
        self.areas = areas;
        self.stream = Some(Arc::new(stream));
        self.links = links;
        self.pieces = pieces;
        self.version = self.version.wrapping_add(1);
        self.finish();
        Ok(())
    }

    /// Tile and polygon numbers are dense in world order. Merge whole rows of
    /// descriptors, then walk the four ordered neighbour lists once. A worker
    /// already joined the interior of its batch. Only the changed seams need work.
    fn join(&self, stream: &Stream, areas: &[String], total: usize) -> Vec<Tile> {
        let mut rows = Vec::new();
        for (here, names) in stream.ground() {
            let changed = (names != areas).then(|| {
                names.iter().map(|name| areas.iter().position(|n| n == name).unwrap_or(0) as u8).collect::<Arc<[_]>>()
            });
            for row in here.chunk_by(|a, b| a.at.1 == b.at.1) {
                rows.push((row, changed.clone()));
            }
        }
        rows.sort_unstable_by_key(|(row, _)| (row[0].at.1, row[0].at.0));
        let mut tiles = Vec::with_capacity(total);
        for (row, areas) in rows {
            tiles.extend(row.iter().map(|tile| Tile { areas: areas.clone(), ..tile.clone() }));
        }

        let mut cursors = [0; 4];
        let mut previous = 0;
        for i in 0..tiles.len() {
            let tile = &tiles[i];
            let (x, z) = tile.at;
            let near: [_; 4] = std::array::from_fn(|side| {
                let (dx, dz) = SIDES[side];
                find(&tiles, &mut cursors[side], (x + dx, z + dz))
            });
            let seam = (0..4).any(|side| near[side].is_some() != (tile.beside[side] != u32::MAX));
            if seam {
                let unchanged = |old: &&Tile| {
                    Arc::ptr_eq(&old.geometry, &tile.geometry)
                        && (0..4).all(|side| match (near[side], self.tiles.get(old.beside[side] as usize)) {
                            (None, None) => true,
                            (Some(j), Some(before)) => Arc::ptr_eq(&tiles[j].geometry, &before.geometry),
                            _ => false,
                        })
                };
                let old = find(&self.tiles, &mut previous, tile.at).map(|j| &self.tiles[j]).filter(unchanged);
                let join = || tile.connect(&self.plan, near.map(|j| j.map(|j| &tiles[j]))).into();
                tiles[i].links = old.map_or_else(join, |tile| tile.links.clone());
            }
            let [a, b, c, d] = near.map(|n| n.map_or(u32::MAX, |n| n as u32));
            tiles[i].beside = [a, b, c, d, i as u32];
        }
        tiles
    }

    /// A point belongs to the map, but its tile has not been installed yet.
    pub(in crate::mesh) fn missing(&self, point: Vec3) -> bool {
        let Some(stream) = &self.stream else { return false };
        let (x, z) = self.tile_at(point, 0);
        stream.layout.cells.contains(&stream.layout.owner((x, z)))
            && self.tiles.binary_search_by_key(&(z, x), |tile| (tile.at.1, tile.at.0)).is_err()
    }
}

/// Every request on a cursor has a larger (Z, X) than the last one.
fn find(tiles: &[Tile], cursor: &mut usize, (x, z): (i32, i32)) -> Option<usize> {
    while let Some(tile) = tiles.get(*cursor) {
        if (tile.at.1, tile.at.0) >= (z, x) {
            return (tile.at == (x, z)).then_some(*cursor);
        }
        *cursor += 1;
    }
    None
}
