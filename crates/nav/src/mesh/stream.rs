//! Preparing and installing ground one map cell at a time.
mod route;

use super::{Link, MOST_TILES, NavMesh, NavSettings, Piece, Plan, SIDES, Tile, plan};
use agentengine_core::{Fault, Result, Vec2, Vec3};
use agentengine_reflect::{Reflect, StateHash, state_hash};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

type Cell = [i32; 2];

/// A square grid in world X and Z and the cells that exist on it. Clone it for workers.
/// The cache has weak references only. Neither a job nor its completion changes a mesh.
#[derive(Clone, Debug)]
pub struct NavMap {
    layout: Arc<Layout>,
    cache: Arc<Mutex<BTreeMap<u64, Weak<Batch>>>>,
}

#[derive(Debug)]
struct Layout {
    settings: NavSettings,
    width: f32,
    cells: BTreeSet<Cell>,
    hash: u64,
    plan: Plan,
}

/// The tiles of one map cell, immutable and independent of the order of installation.
#[derive(Clone, Debug)]
pub struct PreparedTiles(Arc<Batch>);

#[derive(Debug)]
struct Batch {
    key: u64,
    cell: Cell,
    plan: Plan,
    width: f32,
    pieces: BTreeMap<String, Piece>,
    links: BTreeMap<String, Link>,
    areas: Vec<String>,
    tiles: Arc<[Tile]>,
}

impl PreparedTiles {
    pub fn cell(&self) -> Cell {
        self.0.cell
    }
    /// Includes the build settings, cell, named pieces (including all heights) and links.
    pub fn hash(&self) -> u64 {
        self.0.key
    }
    pub fn tile_count(&self) -> usize {
        self.0.tiles.len()
    }
}

impl NavMap {
    /// Cells are `[x, z]` from the origin. A cell starts at its coordinate times `width`
    /// in metres, rounded to the nearest edge of a navigation tile.
    pub fn new(settings: NavSettings, width: f32, cells: impl IntoIterator<Item = Cell>) -> Result<Self> {
        let mut plan = plan(&settings)?;
        if !width.is_finite() || width < plan.cell || !plan.tile().is_finite() || plan.cell <= 0. {
            return Err(Fault::new(format!(
                "a map cell of {width} m does not fit a navigation cell of {} m",
                plan.cell
            ))
            .fix("give the map a finite width of at least one navigation cell"));
        }
        plan.size = plan.size.min((width / plan.cell).floor() as i32);
        let mut known = BTreeSet::new();
        for cell in cells {
            if !known.insert(cell) {
                return Err(Fault::new(format!("map cell {cell:?} occurs twice")).fix("list each coordinate once"));
            }
            let far = cell.map(|i| f64::from(i).abs().max((f64::from(i) + 1.).abs()) * f64::from(width));
            let wide = (f64::from(width) / f64::from(plan.tile())).ceil();
            if wide * wide > MOST_TILES as f64 || far.iter().any(|&v| v > 4e6 * f64::from(plan.cell)) {
                return Err(Fault::new(format!(
                    "map cell {cell:?} is too large or far from the origin for navigation"
                ))
                .fix("check its coordinates, reduce the map cell width or increase the navigation cell size"));
            }
        }
        // A change to one cell should not have to hash every place on a large map.
        let mut hash = StateHash::new();
        hash.float32(width);
        hash.word(known.len() as u64);
        for cell in &known {
            cell.hash_state(&mut hash);
        }
        let layout = Layout { settings, width, cells: known, hash: hash.finish(), plan };
        Ok(Self { layout: Arc::new(layout), cache: Arc::default() })
    }

    /// A new mesh with no cells present yet.
    pub fn mesh(&self) -> NavMesh {
        let mut mesh = NavMesh {
            settings: self.layout.settings.clone(),
            plan: self.layout.plan,
            stream: Some(Arc::new(Stream { layout: self.layout.clone(), live: BTreeMap::new() })),
            ..NavMesh::default()
        };
        mesh.finish();
        mesh
    }

    /// The rectangle of input needed by [`prepare`](Self::prepare), in X and Z. Include
    /// ground, walls and areas from neighbours in this margin even while they are away.
    pub fn bounds(&self, cell: Cell) -> Result<(Vec2, Vec2)> {
        let (low, high) = self.layout.span(cell)?;
        let plan = self.layout.plan;
        let extra = Vec2::splat(plan.cell);
        Ok((plan.reach(low.into()).0 - extra, plan.reach((high[0] - 1, high[1] - 1)).1 + extra))
    }

    /// Prepare a cell on a worker. Give it pieces in world space covering [`bounds`](Self::bounds),
    /// and exactly the named links owned by this cell. A link can end in another cell.
    /// Empty tiles are valid. Install the result at the tick chosen by the simulation.
    pub fn prepare<N: Into<String>>(
        &self,
        cell: Cell,
        pieces: impl IntoIterator<Item = (N, Piece)>,
        links: BTreeMap<String, Link>,
    ) -> Result<PreparedTiles> {
        let ([x, z], [right, back]) = self.layout.span(cell)?;
        let mut input = BTreeMap::new();
        for (name, piece) in pieces {
            let name = name.into();
            piece.check(&name)?;
            if input.contains_key(&name) {
                return Err(Fault::new(format!("piece `{name}` occurs twice in map cell {cell:?}"))
                    .fix("give each piece of a cell its own name"));
            }
            input.insert(name, piece);
        }
        for (name, link) in &links {
            if !link.from.is_finite()
                || !link.to.is_finite()
                || link.cost.is_some_and(|cost| cost.is_nan() || cost < 0.)
            {
                return Err(Fault::new(format!("link `{name}` in map cell {cell:?} has a bad end or cost"))
                    .fix("use finite coordinates and a nonnegative cost"));
            }
        }

        let mut hash = StateHash::new();
        cell.hash_state(&mut hash);
        // Costs and the minimum island size are applied by the receiving mesh.
        // A save may change both without changing the input of a worker.
        let Plan { body, cell: unit, size, border } = self.layout.plan;
        for n in [self.layout.width, unit, body.radius, body.height, body.step, body.upright] {
            hash.float32(n);
        }
        hash.int(i64::from(size));
        hash.int(i64::from(border));
        input.hash_state(&mut hash);
        for piece in input.values() {
            piece.grid.hash_state(&mut hash);
        }
        links.hash_state(&mut hash);
        let key = hash.finish();
        let same = |made: &Batch| {
            made.cell == cell
                && made.pieces == input
                && made.links == links
                && made.width == self.layout.width
                && made.plan == self.layout.plan
        };
        if let Some(ready) = self.get(key).filter(|ready| same(&ready.0)) {
            return Ok(ready);
        }

        // Use the same triangle selection, rasterisation and joining as a complete mesh.
        let mut work = NavMesh {
            plan: self.layout.plan,
            low: (x, z),
            count: (right - x, back - z),
            // Costs belong to the live mesh. Only the relative order of names matters here.
            pieces: input,
            ..NavMesh::default()
        };
        work.areas = work.names(&work.pieces)?;
        work.tiles = (z..back).flat_map(|j| (x..right).map(move |i| Tile::empty((i, j)))).collect();
        let all: Vec<_> = (0..work.tiles.len()).collect();
        work.rebuild(&all);
        work.connect(&all);
        let batch = Arc::new(Batch {
            key,
            cell,
            plan: work.plan,
            width: self.layout.width,
            pieces: work.pieces,
            links,
            areas: work.areas,
            tiles: work.tiles,
        });
        // If two workers finished together, keep just one result. Do no building under the lock.
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(other) = cache.get(&key).and_then(Weak::upgrade) {
            drop(cache);
            if other.cell != cell || other.pieces != batch.pieces || other.links != batch.links {
                return Err(Fault::new(format!("two different inputs for map cell {cell:?} have the same hash"))
                    .fix("rename one of their pieces and prepare the cell again"));
            }
            return Ok(PreparedTiles(other));
        }
        cache.retain(|_, old| old.strong_count() != 0);
        cache.insert(key, Arc::downgrade(&batch));
        Ok(PreparedTiles(batch))
    }

    /// Look up an input still held by a worker, a mesh or one of their copies.
    pub fn get(&self, hash: u64) -> Option<PreparedTiles> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(&hash)?.upgrade().map(PreparedTiles)
    }
}

impl Layout {
    fn edge(&self, i: i32) -> i32 {
        (f64::from(i) * f64::from(self.width) / f64::from(self.plan.tile())).round() as i32
    }

    fn span(&self, cell: Cell) -> Result<(Cell, Cell)> {
        if !self.cells.contains(&cell) {
            return Err(Fault::new(format!("there is no map cell {cell:?} for navigation"))
                .fix("choose one of the coordinates passed to NavMap::new"));
        }
        Ok((cell.map(|i| self.edge(i)), cell.map(|i| self.edge(i + 1))))
    }

    fn owner(&self, tile: (i32, i32)) -> Cell {
        [tile.0, tile.1].map(|i| {
            let middle = (f64::from(i) + 0.5) * f64::from(self.plan.tile());
            let near = (middle / f64::from(self.width)).floor() as i32;
            // An edge may have been rounded onto the middle of the tile.
            if i < self.edge(near) {
                near.saturating_sub(1)
            } else if i >= self.edge(near.saturating_add(1)) {
                near.saturating_add(1)
            } else {
                near
            }
        })
    }
}

/// Map width, coordinates, installed work (including partial arrivals) and deleted links.
pub(super) type Saved = (f32, Vec<Cell>, Vec<(Cell, u64, usize)>, Vec<String>);

#[derive(Clone, Debug)]
pub(super) struct Stream {
    layout: Arc<Layout>,
    live: BTreeMap<Cell, (PreparedTiles, usize)>,
}

impl PartialEq for Stream {
    fn eq(&self, other: &Self) -> bool {
        self.layout.width == other.layout.width
            && self.layout.cells == other.layout.cells
            && self.batches().eq(other.batches())
    }
}

impl Stream {
    fn batches(&self) -> impl Iterator<Item = (Cell, u64, usize)> + '_ {
        self.live.iter().map(|(&cell, (tiles, count))| (cell, tiles.hash(), *count))
    }

    pub(super) fn hash(&self, hash: &mut StateHash) {
        hash.word(self.layout.hash);
        hash.word(self.live.len() as u64);
        for batch in self.batches() {
            batch.hash_state(hash);
        }
    }

    fn links(&self) -> impl Iterator<Item = (&String, &Link)> {
        self.live.values().flat_map(|(tiles, _)| &tiles.0.links)
    }

    pub(super) fn save(&self, changes: &mut BTreeMap<String, Link>) -> Saved {
        let mut removed = Vec::new();
        for (name, link) in self.links() {
            match changes.get(name) {
                None => removed.push(name.clone()),
                Some(known) if known == link && state_hash(known) == state_hash(link) => {
                    changes.remove(name);
                }
                _ => {}
            }
        }
        (self.layout.width, self.layout.cells.iter().copied().collect(), self.batches().collect(), removed)
    }

    pub(super) fn restore(
        settings: NavSettings,
        (width, cells, batches, removed): Saved,
        cache: Option<Arc<NavMap>>,
    ) -> Result<NavMesh> {
        let map = NavMap::new(settings, width, cells)?;
        let mut live = BTreeMap::new();
        let mut links = BTreeMap::new();
        for (cell, hash, count) in batches {
            let ready = cache.as_ref().and_then(|map| map.get(hash)).ok_or_else(|| {
                Fault::new(format!("missing navigation input {hash:016x} for map cell {cell:?}"))
                    .fix("prepare the saved cells from the same sources, hold the results and give their NavMap to the Reader")
            })?;
            map.layout.check(cell, &ready, count)?;
            if live.contains_key(&cell) {
                return Err(Fault::new(format!("duplicate navigation cell {cell:?} in the save"))
                    .fix("restore a save with each cell listed once"));
            }
            add_links(&mut links, &ready)?;
            live.insert(cell, (ready, count));
        }
        for name in removed {
            if links.remove(&name).is_none() {
                return Err(Fault::new(format!("the save removes an unknown link `{name}`"))
                    .fix("restore the matching map and save"));
            }
        }
        let mut mesh = map.mesh();
        mesh.replace(Stream { layout: map.layout, live }, links)?;
        Ok(mesh)
    }
}

fn add_links(links: &mut BTreeMap<String, Link>, ready: &PreparedTiles) -> Result<()> {
    for (name, link) in &ready.0.links {
        if links.insert(name.clone(), link.clone()).is_some() {
            return Err(Fault::new(format!("link `{name}` of map cell {:?} is already on the mesh", ready.cell()))
                .fix("give each link a unique name and include it in only its own cell"));
        }
    }
    Ok(())
}

impl Layout {
    fn check(&self, cell: Cell, ready: &PreparedTiles, count: usize) -> Result<()> {
        self.span(cell)?;
        if ready.cell() != cell || self.plan != ready.0.plan || self.width != ready.0.width {
            return Err(Fault::new(format!("the tiles for cell {cell:?} do not fit this map"))
                .fix("prepare them with the same map width and navigation settings"));
        }
        if !(1..=ready.tile_count()).contains(&count) {
            return Err(Fault::new(format!(
                "cannot install {count} of {} tiles for map cell {cell:?}",
                ready.tile_count()
            ))
            .fix("choose a positive count up to tile_count(), or unload the cell"));
        }
        Ok(())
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
        // Keep edits to links while the rest of a cell comes in. A deleted link
        // still belongs to its cell, so that a save can replay the deletion.
        let mut links = self.links.clone();
        if !same {
            if let Some((before, _)) = previous {
                for name in before.0.links.keys() {
                    links.remove(name);
                }
            }
            for (owner, (other, _)) in &old.live {
                if *owner != cell
                    && let Some(name) = other.0.links.keys().find(|name| ready.0.links.contains_key(*name))
                {
                    return Err(Fault::new(format!("link `{name}` of map cell {cell:?} already belongs to {owner:?}"))
                        .fix("give each link a unique name and include it in only its own cell"));
                }
            }
            add_links(&mut links, ready)?;
        }
        let mut stream = (**old).clone();
        stream.live.insert(cell, (ready.clone(), count));
        self.replace(stream, links)
    }

    /// Remove a cell and its links. Returns false when it was already away.
    pub fn uninstall(&mut self, cell: Cell) -> bool {
        let Some(old) = &self.stream else { return false };
        let Some((before, _)) = old.live.get(&cell) else { return false };
        let mut stream = (**old).clone();
        stream.live.remove(&cell);
        let mut links = self.links.clone();
        for name in before.0.links.keys() {
            links.remove(name);
        }
        self.replace(stream, links).is_ok()
    }

    /// How many tiles of a map cell are here, including empty tiles.
    pub fn installed(&self, cell: Cell) -> usize {
        self.stream.as_ref().and_then(|s| s.live.get(&cell)).map_or(0, |(_, n)| *n)
    }

    /// Keep tile numbers in world order, even for widely separated islands with no tiles in between.
    fn replace(&mut self, stream: Stream, links: BTreeMap<String, Link>) -> Result<()> {
        let total: usize = stream.live.values().map(|(_, count)| count).sum();
        if total > MOST_TILES as usize {
            return Err(Fault::new(format!("there would be {total} loaded navigation tiles")).fix(format!(
                "unload cells first or increase the navigation cell size to stay below {MOST_TILES} tiles"
            )));
        }
        let areas = Self::area_names(stream.live.values().flat_map(|(ready, _)| &ready.0.areas))?;
        let mut tiles = Vec::with_capacity(total);
        for (ready, count) in stream.live.values() {
            let batch = &ready.0;
            let changed = (batch.areas != areas).then(|| {
                batch
                    .areas
                    .iter()
                    .map(|name| areas.iter().position(|n| n == name).unwrap_or(0) as u8)
                    .collect::<Arc<[_]>>()
            });
            tiles.extend(batch.tiles[..*count].iter().map(|tile| Tile { areas: changed.clone(), ..tile.clone() }));
        }
        tiles.sort_unstable_by_key(|tile| (tile.at.1, tile.at.0));
        let find = |in_mesh: &[Tile], (x, z)| in_mesh.binary_search_by_key(&(z, x), |tile| (tile.at.1, tile.at.0)).ok();
        for i in 0..tiles.len() {
            let tile = &tiles[i];
            let (x, z) = tile.at;
            let near = SIDES.map(|(dx, dz)| find(&tiles, (x + dx, z + dz)));
            // The worker already joined all the interior tiles. Only a seam with another cell,
            // or the edge of an incomplete arrival, may need new walls and portals.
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
                let old = find(&self.tiles, tile.at).map(|j| &self.tiles[j]).filter(unchanged);
                let join = || tile.connect(&self.plan, near.map(|j| j.map(|j| &tiles[j]))).into();
                tiles[i].links = old.map_or_else(join, |tile| tile.links.clone());
            }
            let [a, b, c, d] = near.map(|n| n.map_or(u32::MAX, |n| n as u32));
            tiles[i].beside = [a, b, c, d, i as u32];
        }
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
        self.version = self.version.wrapping_add(1);
        self.finish();
        Ok(())
    }

    /// A point belongs to the map, but its tile has not been installed yet.
    pub(super) fn missing(&self, point: Vec3) -> bool {
        let Some(stream) = &self.stream else { return false };
        let (x, z) = self.tile_at(point, 0);
        stream.layout.cells.contains(&stream.layout.owner((x, z)))
            && self.tiles.binary_search_by_key(&(z, x), |tile| (tile.at.1, tile.at.0)).is_err()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::{Aabb, jobs::Pending};

    #[test]
    fn duplicate_jobs_and_clones_share_geometry_and_unchanged_seams() {
        let map = NavMap::new(NavSettings::default(), 25.6, [[0, 0], [1, 0], [2, 0]]).unwrap();
        let parts = || {
            let floor = Piece::block(Aabb::new(Vec3::new(-2., -1., -2.), Vec3::new(84., 1., 32.)));
            let wall = Piece::block(Aabb::new(Vec3::new(25., 0., 8.), Vec3::ONE));
            [("floor", floor), ("wall", wall)]
        };
        let job = {
            let map = map.clone();
            Pending::spawn(move || map.prepare([0, 0], parts().into_iter().rev(), BTreeMap::new()))
        };
        let ready = |x| map.prepare([x, 0], parts(), BTreeMap::new()).unwrap();
        let a = ready(0);
        let b = job.collect().unwrap().unwrap();
        assert!(Arc::ptr_eq(&a.0, &b.0));
        let mut mesh = map.mesh();
        mesh.install(&a).unwrap();
        assert!(Arc::ptr_eq(&mesh.tiles[1].links, &a.0.tiles[1].links));
        mesh.install(&ready(1)).unwrap();
        let copy = mesh.clone();
        assert!(Arc::ptr_eq(&copy.tiles[1].geometry, &a.0.tiles[1].geometry));
        assert!(!Arc::ptr_eq(&copy.tiles[1].links, &a.0.tiles[1].links));
        mesh.install(&ready(2)).unwrap();
        assert!(Arc::ptr_eq(&copy.tiles[1].links, &mesh.tiles[1].links));
        assert!(mesh.uninstall([1, 0]));
        assert!(Arc::ptr_eq(&mesh.tiles[1].links, &a.0.tiles[1].links));
        assert!(!Arc::ptr_eq(&copy.tiles[1].links, &mesh.tiles[1].links));
    }

    #[test]
    fn rounding_cells_to_whole_tiles_leaves_no_gap_or_overlap() {
        for width in [0.25, 5., 16., 17., 24., 78.3, 256.] {
            let cells = (-24..=24).map(|i| [i, -i]);
            let settings = NavSettings { cell: Some(0.25), ..NavSettings::default() };
            let map = NavMap::new(settings, width, cells.clone()).unwrap();
            for cell in cells {
                let ([x, z], [end, back]) = map.layout.span(cell).unwrap();
                assert!(x < end && z < back);
                for i in x..end {
                    for j in z..back {
                        assert_eq!(map.layout.owner((i, j)), cell);
                    }
                }
            }
        }
    }
}
