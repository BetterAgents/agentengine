//! Preparing and installing ground one map cell at a time.
mod edit;
mod install;
mod route;
mod rows;

pub(super) use rows::Rows;

use edit::Edited;

use super::piece::Grid;
use super::pieces::Pieces;
use super::{Link, MOST_TILES, NavMesh, NavSettings, Piece, Plan, SIDES, Tile, Tiles, plan};
use agentengine_core::{Fault, Result, Vec2};
use agentengine_reflect::{Reader, Reflect, StateHash, state_hash};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

type Cell = [i32; 2];

type Resolve = dyn Fn(&str, &NavMap, Cell, u64) -> Result<PreparedTiles> + Send + Sync;

/// Give one to the save reader with `Reader::give(Arc::new(resolver))`. It rebuilds
/// missing inputs, even in a process that has never seen this map.
pub struct TileResolver {
    resolve: Box<Resolve>,
    may_change: bool,
}

impl TileResolver {
    /// The arguments are the key passed to [`NavMesh::stream`] (empty for an unnamed
    /// map), the saved layout and settings, the cell and the expected input hash.
    /// The reader checks the result before it installs anything.
    pub fn new(resolve: impl Fn(&str, &NavMap, Cell, u64) -> Result<PreparedTiles> + Send + Sync + 'static) -> Self {
        Self { resolve: Box::new(resolve), may_change: false }
    }
    /// Take the tiles of now, if a function of the game makes some of the ground. It can be another one than when the save
    /// was made. Then the mesh has a new [`version`](NavMesh::version), so that everybody looks for a way again.
    pub fn may_change(mut self) -> Self {
        self.may_change = true;
        self
    }
}

/// A square grid in world X and Z and the cells that exist on it. Clone it for workers.
/// The cache has weak references only. Neither a job nor its completion changes a mesh.
#[derive(Clone, Debug)]
pub struct NavMap {
    layout: Arc<Layout>,
    cache: Arc<Mutex<Cache>>,
}

#[derive(Debug, Default)]
struct Cache {
    batches: BTreeMap<u64, Weak<Batch>>,
    grids: BTreeMap<u64, Weak<Grid>>,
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
    pieces: Pieces,
    links: BTreeMap<String, Link>,
    owned: BTreeMap<String, u64>,
    costs: BTreeMap<String, f32>,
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

    /// Source versions of pieces owned by this cell. Inputs from the margin have no entry here.
    pub fn owned(&self) -> &BTreeMap<String, u64> {
        &self.0.owned
    }

    /// Links owned by this cell, before any live edits.
    pub fn links(&self) -> &BTreeMap<String, Link> {
        &self.0.links
    }

    /// A piece, the area it paints and the cost it supplies, including in the margin.
    pub fn costs(&self) -> impl Iterator<Item = (&String, &String, f32)> {
        self.0.costs.iter().map(|(name, &cost)| (name, &self.0.pieces.all()[name].area, cost))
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
            stream: Some(Arc::new(Stream::new(self, None))),
            ..NavMesh::default()
        };
        mesh.finish();
        mesh
    }

    pub fn settings(&self) -> &NavSettings {
        &self.layout.settings
    }

    /// Width of a map cell in metres, before rounding to whole tiles.
    pub fn width(&self) -> f32 {
        self.layout.width
    }

    /// Every known cell in X, Z order, including those that have never been prepared.
    pub fn cells(&self) -> impl ExactSizeIterator<Item = Cell> + '_ {
        self.layout.cells.iter().copied()
    }

    /// Exact work to schedule before preparing a cell, including empty tiles.
    pub fn tile_count(&self, cell: Cell) -> Result<usize> {
        let ([x, z], [right, back]) = self.layout.span(cell)?;
        Ok(((right - x) * (back - z)) as usize)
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
        self.build(cell, pieces, links, None)
    }

    /// Like [`prepare`](Self::prepare), for a world that can change pieces while a cell
    /// is present. Keep just the geometry within [`bounds`](Self::bounds). Pass a version
    /// for each owned piece so a live world can recognise changes without reading the
    /// triangles again. Give neighbours no version. Key costs by the name of the
    /// piece supplying the area, even in the margin. Both count towards the hash.
    pub fn prepare_scenery(
        &self,
        cell: Cell,
        pieces: impl IntoIterator<Item = (String, Piece)>,
        links: BTreeMap<String, Link>,
        owned: BTreeMap<String, u64>,
        costs: BTreeMap<String, f32>,
    ) -> Result<PreparedTiles> {
        self.build(cell, pieces, links, Some((owned, costs)))
    }

    fn build<N: Into<String>>(
        &self,
        cell: Cell,
        pieces: impl IntoIterator<Item = (N, Piece)>,
        links: BTreeMap<String, Link>,
        scenery: Option<(BTreeMap<String, u64>, BTreeMap<String, f32>)>,
    ) -> Result<PreparedTiles> {
        let ([x, z], [right, back]) = self.layout.span(cell)?;
        let bounds = self.bounds(cell)?;
        let mut input = BTreeMap::new();
        for (name, piece) in pieces {
            let name = name.into();
            piece.check(&name)?;
            let piece = if scenery.is_some() {
                let Some(piece) = piece.crop(bounds) else { continue };
                piece
            } else {
                piece
            };
            if input.contains_key(&name) {
                return Err(Fault::new(format!("piece `{name}` occurs twice in map cell {cell:?}"))
                    .fix("give each piece of a cell its own name"));
            }
            input.insert(name, piece);
        }
        let clipped = scenery.is_some();
        let (owned, mut costs) = scenery.unwrap_or_default();
        costs.retain(|name, _| input.contains_key(name));
        if let Some((area, _)) = costs.iter().find(|(_, cost)| cost.is_nan() || **cost < 0.) {
            return Err(Fault::new(format!("area `{area}` in map cell {cell:?} has a bad cost"))
                .fix("use a nonnegative cost or infinity"));
        }
        for (name, link) in &links {
            check_link(name, link, Some(cell))?;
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
        for piece in input.values_mut() {
            hash.word(piece.grid.is_some().into());
            if let Some(grid) = &mut piece.grid {
                if clipped {
                    hash.word(self.share_grid(grid));
                } else {
                    grid.hash_state(&mut hash);
                }
            }
        }
        links.hash_state(&mut hash);
        if !owned.is_empty() || !costs.is_empty() {
            owned.hash_state(&mut hash);
            costs.hash_state(&mut hash);
        }
        let key = hash.finish();
        let same = |made: &Batch| {
            made.cell == cell
                && *made.pieces.all() == input
                && made.links == links
                && made.owned == owned
                && made.costs == costs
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
            pieces: Arc::new(input.into()),
            ..NavMesh::default()
        };
        work.areas = work.names(work.pieces())?;
        work.tiles = Tiles::Grid((z..back).flat_map(|j| (x..right).map(move |i| Tile::empty((i, j)))).collect());
        let all: Vec<_> = (0..work.tiles.len()).collect();
        work.rebuild(&all);
        work.connect(&all);
        let batch = Arc::new(Batch {
            key,
            cell,
            plan: work.plan,
            width: self.layout.width,
            pieces: Arc::unwrap_or_clone(work.pieces),
            links,
            owned,
            costs,
            areas: work.areas,
            tiles: work.tiles.into_grid(),
        });
        // If two workers finished together, keep just one result. Do no building under the lock.
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(other) = cache.batches.get(&key).and_then(Weak::upgrade) {
            drop(cache);
            if other.cell != cell
                || other.pieces != batch.pieces
                || other.links != batch.links
                || other.owned != batch.owned
                || other.costs != batch.costs
            {
                return Err(Fault::new(format!("two different inputs for map cell {cell:?} have the same hash"))
                    .fix("rename one of their pieces and prepare the cell again"));
            }
            return Ok(PreparedTiles(other));
        }
        cache.batches.retain(|_, old| old.strong_count() != 0);
        cache.grids.retain(|_, old| old.strong_count() != 0);
        cache.batches.insert(key, Arc::downgrade(&batch));
        Ok(PreparedTiles(batch))
    }

    /// Differently edited batches can have exactly the same height field.
    fn share_grid(&self, grid: &mut Arc<Grid>) -> u64 {
        let key = state_hash(grid.as_ref());
        let other = {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let weak = cache.grids.entry(key).or_default();
            let other = weak.upgrade();
            if other.is_none() {
                *weak = Arc::downgrade(grid);
            }
            other
        };
        if let Some(other) = other.filter(|known| known == grid) {
            *grid = other;
        }
        key
    }

    /// Look up an input still held by a worker, a mesh or one of their copies.
    pub fn get(&self, hash: u64) -> Option<PreparedTiles> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.batches.get(&hash)?.upgrade().map(PreparedTiles)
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
    pub(super) source: Option<String>,
    live: BTreeMap<Cell, (PreparedTiles, usize)>,
    pub(super) removed: BTreeSet<String>,
    pub(super) costs: BTreeMap<String, f32>,
    /// Derived from live inputs and edits. Unaffected cells have no second tile table.
    edited: BTreeMap<Cell, Arc<Edited>>,
}

impl PartialEq for Stream {
    fn eq(&self, other: &Self) -> bool {
        self.layout.width == other.layout.width
            && self.layout.cells == other.layout.cells
            && self.source == other.source
            && self.removed == other.removed
            && self.costs == other.costs
            && self.batches().eq(other.batches())
    }
}

impl Stream {
    fn new(map: &NavMap, source: Option<String>) -> Self {
        Self {
            layout: map.layout.clone(),
            source,
            live: BTreeMap::new(),
            removed: BTreeSet::new(),
            costs: BTreeMap::new(),
            edited: BTreeMap::new(),
        }
    }

    fn batches(&self) -> impl Iterator<Item = (Cell, u64, usize)> + '_ {
        self.live.iter().map(|(&cell, (tiles, count))| (cell, tiles.hash(), *count))
    }

    pub(super) fn hash(&self, hash: &mut StateHash) {
        if let Some(source) = &self.source {
            source.hash_state(hash);
            self.removed.hash_state(hash);
            self.costs.hash_state(hash);
        }
        hash.word(self.layout.hash);
        hash.word(self.live.len() as u64);
        for batch in self.batches() {
            batch.hash_state(hash);
        }
    }

    fn links(&self) -> impl Iterator<Item = (&String, &Link)> {
        self.live.values().flat_map(|(tiles, _)| &tiles.0.links)
    }

    pub(super) fn save(&self, links: &BTreeMap<String, Link>) -> (Saved, BTreeMap<String, Link>) {
        let mut removed = Vec::new();
        let mut unchanged = BTreeSet::new();
        for (name, link) in self.links() {
            match links.get(name) {
                None => removed.push(name.clone()),
                Some(known) if known == link && state_hash(known) == state_hash(link) => {
                    unchanged.insert(name);
                }
                _ => {}
            }
        }
        let changes = links
            .iter()
            .filter(|(name, _)| !unchanged.contains(name))
            .map(|(name, link)| (name.clone(), link.clone()))
            .collect();
        let map = (self.layout.width, self.layout.cells.iter().copied().collect(), self.batches().collect(), removed);
        (map, changes)
    }

    pub(super) fn restore(
        settings: NavSettings,
        (width, cells, batches, removed): Saved,
        source: Option<String>,
        reader: &Reader,
    ) -> Result<(Self, BTreeMap<String, Link>, bool)> {
        let map = NavMap::new(settings, width, cells)?;
        // Check the schedule before asking for potentially expensive input.
        let mut wanted = BTreeMap::new();
        let mut total = 0;
        for (cell, hash, count) in batches {
            check_count(cell, count, map.tile_count(cell)?)?;
            if wanted.insert(cell, (hash, count)).is_some() {
                return Err(Fault::new(format!("duplicate navigation cell {cell:?} in the save"))
                    .fix("restore a save with each cell listed once"));
            }
            total += count;
            check_total(total)?;
        }
        let cache = reader.context::<NavMap>();
        let resolver = reader.context::<TileResolver>();
        let mut stream = Stream::new(&map, source);
        let (mut links, mut others) = (BTreeMap::new(), false);
        for (cell, (hash, count)) in wanted {
            let ready = if let Some(ready) = cache.as_ref().and_then(|map| map.get(hash)) {
                ready
            } else if let Some(resolve) = &resolver {
                (resolve.resolve)(stream.source.as_deref().unwrap_or(""), &map, cell, hash)?
            } else {
                return Err(Fault::new(format!("missing navigation input {hash:016x} for map cell {cell:?}"))
                    .fix("give the reader a TileResolver or a NavMap with the prepared cells still held"));
            };
            let is_other = ready.hash() != hash;
            others |= is_other;
            if is_other && !resolver.as_ref().is_some_and(|resolver| resolver.may_change) {
                return Err(Fault::new(format!(
                    "navigation input for map cell {cell:?} has hash {:016x}, expected {hash:016x}",
                    ready.hash()
                ))
                .fix("rebuild this cell and its margins from the same sources as the save"));
            }
            map.layout.check(cell, &ready, count)?;
            add_links(&mut links, &ready)?;
            stream.live.insert(cell, (ready, count));
        }
        for name in removed {
            if links.remove(&name).is_none() {
                return Err(Fault::new(format!("the save removes an unknown link `{name}`"))
                    .fix("restore the matching map and save"));
            }
        }
        Ok((stream, links, others))
    }
}

fn check_link(name: &str, link: &Link, cell: Option<Cell>) -> Result<()> {
    if !link.from.is_finite() || !link.to.is_finite() || link.cost.is_some_and(|v| v.is_nan() || v < 0.) {
        let where_ = cell.map_or_else(String::new, |c| format!(" in map cell {c:?}"));
        return Err(Fault::new(format!("link `{name}`{where_} has a bad end or cost"))
            .fix("use finite coordinates and a nonnegative cost"));
    }
    Ok(())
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

fn check_count(cell: Cell, count: usize, available: usize) -> Result<()> {
    if !(1..=available).contains(&count) {
        return Err(Fault::new(format!("cannot install {count} of {available} tiles for map cell {cell:?}"))
            .fix("choose a positive count up to tile_count(), or unload the cell"));
    }
    Ok(())
}

fn check_total(total: usize) -> Result<()> {
    if total > MOST_TILES as usize {
        return Err(Fault::new(format!("there would be {total} loaded navigation tiles"))
            .fix(format!("unload cells first or increase the navigation cell size to stay below {MOST_TILES} tiles")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::{Aabb, Basis, Transform3D, Vec3, jobs::Pending};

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
        assert!(Arc::ptr_eq(&copy.index, &mesh.index));
        assert!(Arc::ptr_eq(&copy.links, &mesh.links));
        assert!(Arc::ptr_eq(&copy.pieces, &mesh.pieces));
        assert!(Arc::ptr_eq(&copy.tiles[1].geometry, &a.0.tiles[1].geometry));
        assert!(!Arc::ptr_eq(&copy.tiles[1].links, &a.0.tiles[1].links));
        mesh.install(&ready(2)).unwrap();
        assert!(!Arc::ptr_eq(&copy.index, &mesh.index));
        assert!(Arc::ptr_eq(&copy.links, &mesh.links));
        assert!(Arc::ptr_eq(&copy.tiles[1].links, &mesh.tiles[1].links));
        assert!(mesh.uninstall([1, 0]));
        assert!(Arc::ptr_eq(&mesh.tiles[1].links, &a.0.tiles[1].links));
        assert!(!Arc::ptr_eq(&copy.tiles[1].links, &mesh.tiles[1].links));
    }

    #[test]
    fn a_distant_edit_keeps_an_edited_cell_and_clearing_it_reuses_the_workers_tiles() {
        let map = NavMap::new(NavSettings::default(), 25.6, [[0, 0], [1, 0]]).unwrap();
        let [a, b] = [0, 1].map(|x| {
            let floor = Piece::block(Aabb::new(Vec3::new(-2., -1., -2.), Vec3::new(56., 1., 32.)));
            map.prepare([x, 0], [("floor", floor)], BTreeMap::new()).unwrap()
        });
        let mut mesh = NavMesh::default();
        mesh.stream("plain", &map, [(&a, 4), (&b, 4)]).unwrap();
        let edit = |mesh: &mut NavMesh, name: &str, x: Option<f32>| {
            let wall = x.map(|x| Piece::block(Aabb::new(Vec3::new(x, 0., 4.), Vec3::splat(2.))));
            mesh.edit_stream([(name.to_owned(), wall)].into(), BTreeSet::new(), BTreeMap::new(), BTreeMap::new())
                .unwrap();
        };
        edit(&mut mesh, "left", Some(4.));
        let changed = mesh.tiles[0].geometry.clone();
        assert!(!Arc::ptr_eq(&changed, &a.0.tiles[0].geometry));
        edit(&mut mesh, "right", Some(30.));
        let other = mesh.tiles[2].geometry.clone();
        assert!(Arc::ptr_eq(&changed, &mesh.tiles[0].geometry));
        assert!(!Arc::ptr_eq(&other, &b.0.tiles[0].geometry));
        mesh.stream("plain", &map, [(&a, 1), (&b, 1)]).unwrap();
        assert!(Arc::ptr_eq(&changed, &mesh.tiles[0].geometry));
        edit(&mut mesh, "left", None);
        assert!(Arc::ptr_eq(&mesh.tiles[0].geometry, &a.0.tiles[0].geometry));
        assert!(Arc::ptr_eq(&mesh.tiles[1].geometry, &other));
    }

    #[test]
    fn a_shared_edge_tracks_replacement_ground_next_door() {
        let map = NavMap::new(NavSettings::default(), 25.6, [[0, 0], [1, 0]]).unwrap();
        let floor = || Piece::block(Aabb::new(Vec3::new(-2., -1., -2.), Vec3::new(56., 1., 32.)));
        let [a, b] = [0, 1].map(|x| map.prepare([x, 0], [("floor", floor())], BTreeMap::new()).unwrap());
        let wall = Piece::block(Aabb::new(Vec3::new(25.5, 0., -2.), Vec3::new(2., 4., 32.)));
        let closed = map.prepare([1, 0], [("floor", floor()), ("wall", wall)], BTreeMap::new()).unwrap();
        let mut mesh = NavMesh::default();
        let crosses = |mesh: &NavMesh| mesh.path(Vec3::new(8., 0., 5.), Vec3::new(35., 0., 5.)).is_ok();
        mesh.stream("plain", &map, [(&a, 4), (&b, 4)]).unwrap();
        assert!(crosses(&mesh));
        let before = mesh.clone();
        mesh.stream("plain", &map, [(&a, 4), (&closed, 4)]).unwrap();
        assert!(!crosses(&mesh) && crosses(&before));
        assert!(Arc::ptr_eq(&before.tiles[1].geometry, &mesh.tiles[1].geometry));
        assert!(!Arc::ptr_eq(&before.tiles[1].links, &mesh.tiles[1].links));
        assert!(Arc::ptr_eq(&before.tiles[0].links, &mesh.tiles[0].links));
        mesh.stream("plain", &map, [(&a, 4), (&b, 4)]).unwrap();
        assert_eq!(mesh.edges(), before.edges());
        assert!(crosses(&mesh));
    }

    #[test]
    fn scenery_keeps_just_the_needed_samples_at_their_original_positions() {
        let map = NavMap::new(NavSettings::default(), 25.6, [[0, 0], [-1, -1]]).unwrap();
        for basis in [Basis::IDENTITY, Basis::from_axis_angle(Vec3::RIGHT, 0.13)] {
            let field = || {
                let heights = (0..(95 * 87)).map(|i| (i % 7) as f32 * 0.013).collect();
                Piece::heights(Transform3D::new(basis, Vec3::ZERO), Vec2::splat(127.), 95, heights)
            };
            for cell in map.cells() {
                let reference = map.prepare(cell, [("land", field())], BTreeMap::new()).unwrap();
                let prepare = |stamp| {
                    let far = Piece::block(Aabb::new(Vec3::splat(500.), Vec3::ONE));
                    map.prepare_scenery(
                        cell,
                        [("land".into(), field()), ("far".into(), far)],
                        BTreeMap::new(),
                        [("land".into(), stamp)].into(),
                        BTreeMap::new(),
                    )
                    .unwrap()
                };
                let a = prepare(1);
                let b = prepare(2);
                assert_ne!(a.hash(), b.hash());
                assert_eq!(a.0.pieces.all().len(), 1);
                let land = &a.0.pieces.all()["land"];
                assert!(land.triangle_count() < field().triangle_count() / 4);
                assert!(Arc::ptr_eq(land.grid.as_ref().unwrap(), b.0.pieces.all()["land"].grid.as_ref().unwrap()));
                for (tile, full) in a.0.tiles.iter().zip(reference.0.tiles.iter()) {
                    assert!(!tile.polys.is_empty());
                    assert_eq!(tile.geometry, full.geometry);
                }
            }
        }
    }

    #[test]
    fn rounding_cells_to_whole_tiles_leaves_no_gap_or_overlap() {
        for width in [0.25, 5., 16., 17., 24., 78.3, 256.] {
            let cells = (-24..=24).map(|i| [i, -i]);
            let settings = NavSettings { cell: Some(0.25), ..NavSettings::default() };
            let map = NavMap::new(settings, width, cells.clone()).unwrap();
            for cell in cells {
                let ([x, z], [end, back]) = map.layout.span(cell).unwrap();
                assert_eq!(map.tile_count(cell).unwrap(), ((end - x) * (back - z)) as usize);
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
