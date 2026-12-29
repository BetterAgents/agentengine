//! File-only work shared by the cell worker and the save reader. Only the
//! diagnostic timer sees a clock. Its result is read by the wait log alone.
#[cfg(feature = "physics")]
mod solids;
#[cfg(feature = "physics")]
pub(crate) use solids::Active;

use crate::Settings;
use crate::base::Base;
use crate::library::{self, Library};
use agentengine_core::Result;
use agentengine_land::{Clearing, Stamp, Terrain, TerrainTile};
use agentengine_reflect::{Reflect, StateHash};
use agentengine_scene::map::CellFiles;
use agentengine_scene::{Cell, Map, Scenes};
use agentengine_world::World;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

#[derive(Clone)]
pub(crate) struct Jobs(Option<Arc<Cache>>);

struct Cache {
    #[cfg(feature = "physics")]
    navigation: Option<agentengine_nav::NavSettings>,
    geometry: Mutex<BTreeMap<u64, Weak<Geometry>>>,
    grids: crate::scenery::Grids,
}

/// Held by the worker closure for exactly as long as its input files.
#[derive(Clone)]
struct Layout {
    files: CellFiles,
    margin: Option<Arc<World>>,
    margin_hash: u64,
    library: library::Common,
    version: u32,
    cache: Arc<Cache>,
    #[cfg(feature = "physics")]
    navigation: Option<agentengine_nav::NavMap>,
    #[cfg(feature = "physics")]
    key: String,
}

struct Geometry {
    // Keep live fields and vegetation even when the store evicts a result.
    land: agentengine_land::Prepared,
    #[cfg(feature = "physics")]
    solids: solids::Solids,
}

struct Product {
    elapsed: std::time::Duration,
    #[cfg_attr(not(feature = "physics"), allow(dead_code))]
    geometry: Arc<Geometry>,
    terrain: Vec<(u64, Arc<crate::scenery::Maps>)>,
    #[cfg(feature = "physics")]
    tiles: Option<agentengine_nav::PreparedTiles>,
    #[cfg(feature = "physics")]
    key: String,
}

pub(crate) fn preparation_ms(map: &Map, cell: &Cell) -> Option<f64> {
    let (_, product) = map.prepared::<Product>().find(|(id, _)| *id == cell)?;
    Some(product.elapsed.as_secs_f64() * 1e3)
}

/// Only reuse the worker's textures while the live terrain and all its
/// stamps still have the same inputs. A game can edit either during play.
pub(crate) fn terrain(map: &Map, hash: u64) -> Option<Arc<crate::scenery::Maps>> {
    map.prepared::<Product>()
        .find_map(|(_, product)| product.terrain.iter().find(|(key, _)| *key == hash).map(|(_, maps)| maps.clone()))
}

#[cfg(feature = "physics")]
fn grid(cell: &Cell) -> Option<[i32; 2]> {
    match cell {
        Cell::Grid(x, z) => Some([*x, *z]),
        _ => None,
    }
}

impl Jobs {
    pub fn new(_settings: &Settings, scenes: &Scenes) -> Self {
        Self(scenes.maps().next().map(|_| {
            Arc::new(Cache {
                #[cfg(feature = "physics")]
                navigation: _settings.map_navigation.clone(),
                geometry: Mutex::default(),
                grids: crate::scenery::Grids::default(),
            })
        }))
    }

    /// Before any calls to hold, and again when files have changed or a save
    /// has supplied a schedule. Previously promised batches keep their ticks.
    pub fn attach(&self, base: &Base, map: &mut Map) -> Result<bool> {
        if map.has_worker() {
            return Ok(false);
        }
        self.prepare(base, map)
    }

    pub(crate) fn prepare(&self, base: &Base, map: &mut Map) -> Result<bool> {
        let Some(cache) = &self.0 else { return Ok(false) };
        let layout = Layout::new(cache, map, base.cell_library(), base.library.version())?;
        let pending: BTreeSet<_> = map.pending().map(|batch| batch.cell.clone()).collect();
        for cell in layout.files.cells().filter(|cell| !pending.contains(cell)) {
            if map.is_live(cell) {
                continue;
            }
            let (colliders, tiles) = map.work(cell)?;
            #[cfg(feature = "physics")]
            let tiles = match (&layout.navigation, grid(cell)) {
                (Some(nav), Some(at)) => nav.tile_count(at)? as u32,
                _ => tiles,
            };
            if colliders != 0 || tiles != 0 {
                map.set_work(cell.clone(), colliders, tiles)?;
            }
        }
        let margin = layout.margin.clone();
        map.prepare_with(Arc::new(layout), Layout::prepare)?;
        map.world.set_margin(margin);
        Ok(true)
    }
}

/// An edit must not strand an unloaded cell. Inspect only the file
/// components that can need geometry, without running the cell jobs,
/// changing pending ticks or loading the cell into the live world.
#[cfg(all(feature = "mods", not(feature = "packaged")))]
pub(crate) fn sleeping_geometry(map: &Map) -> Result<Option<Arc<World>>> {
    let Some(layout) = map.preparation::<Layout>() else { return Ok(None) };
    layout.files.margin(|cell, parts| {
        if map.is_live(cell) {
            return false;
        }
        #[cfg(feature = "physics")]
        {
            use crate::physics::{Collider, Shape};
            let solid = parts.iter().any(|part| part.get::<crate::Solid>().is_some());
            if parts.iter().any(|part| {
                (solid && matches!(part.get::<crate::Mesh>(), Some(crate::Mesh::Model { .. })))
                    || matches!(part.get::<Collider>().map(|c| &c.shape), Some(Shape::Model { .. }))
                    || part.get::<agentengine_land::Scatter>().is_some_and(|s| s.is_solid() && !s.models.is_empty())
            }) {
                return true;
            }
        }
        parts.iter().any(|part| part.get::<Terrain>().is_some_and(|terrain| terrain.picture.is_some()))
    })
}

/// Use the same land at cell edges in the cooker and in a live game.
pub(crate) fn scenery(map: &Map) -> Result<(CellFiles, Option<Arc<World>>, u64)> {
    if let Some(layout) = map.preparation::<Layout>() {
        return Ok((layout.files.clone(), layout.margin.clone(), layout.margin_hash));
    }
    let files = map.inputs()?;
    let margin = files.margin(|cell, parts| {
        !matches!(cell, Cell::Place(_))
            && (parts.iter().any(|p| p.get::<Stamp>().is_some() || p.get::<Clearing>().is_some())
                || parts.iter().any(|p| p.get::<TerrainTile>().is_some())
                    && parts.iter().any(|p| p.get::<Terrain>().is_some_and(|t| !t.stamps.is_empty())))
    })?;
    let mut hash = StateHash::new();
    if let Some(inputs) = &margin {
        inputs.hash_state(&mut hash);
    }
    Ok((files, margin, hash.finish()))
}

impl Layout {
    fn new(cache: &Arc<Cache>, map: &Map, library: library::Common, version: u32) -> Result<Self> {
        let (files, margin, margin_hash) = scenery(map)?;
        #[cfg(feature = "physics")]
        let navigation = cache
            .navigation
            .as_ref()
            .map(|settings| {
                agentengine_nav::NavMap::new(settings.clone(), files.cell_size() as f32, files.cells().filter_map(grid))
            })
            .transpose()?;
        #[cfg(feature = "physics")]
        // The map identifies the recipe. Physics and navigation separately
        // verify the actual model and tile hashes read from that recipe.
        let key = format!("map/{:016x}/{}", map.files_hash(), map.name());
        Ok(Self {
            files,
            margin,
            margin_hash,
            library,
            version,
            cache: cache.clone(),
            #[cfg(feature = "physics")]
            navigation,
            #[cfg(feature = "physics")]
            key,
        })
    }

    fn prepare(&self, files: &CellFiles, cell: &Cell) -> Result<Arc<Product>> {
        let start = std::time::Instant::now();
        let geometry = self.geometry(files, cell)?;
        // Only a requested cell needs images. The neighbouring geometry
        // included for walking supplies a margin of heights and colliders.
        let terrain = geometry
            .land
            .grounds
            .0
            .iter()
            .map(|ground| (ground.hash, Arc::new(self.cache.grids.prepare(&ground.field))))
            .collect();
        #[cfg(feature = "physics")]
        let tiles = match (&self.navigation, grid(cell)) {
            (Some(nav), Some(at)) => Some(self.tiles(files, nav, at)?),
            _ => None,
        };
        Ok(Arc::new(Product {
            elapsed: start.elapsed(),
            geometry,
            terrain,
            #[cfg(feature = "physics")]
            tiles,
            #[cfg(feature = "physics")]
            key: format!("map/{}", serde_json::json!([self.key, cell.to_string()])),
        }))
    }

    fn geometry(&self, files: &CellFiles, cell: &Cell) -> Result<Arc<Geometry>> {
        let mut hash = StateHash::new();
        hash.word(self.version.into());
        hash.word(self.margin_hash);
        cell.hash_state(&mut hash);
        hash.word(files.cell_hash(cell).unwrap_or_default());
        for id in files.entities(cell) {
            hash.word(id.to_bits());
        }
        let key = hash.finish();
        let cache = || self.cache.geometry.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = cache().get(&key).and_then(Weak::upgrade) {
            return Ok(known);
        }
        // Never hold a lock across a nested parallel job. Two workers may
        // meet at a boundary. In that case both keep the first complete copy.
        let library = Library::with(self.library.clone());
        let mut world = files.world([cell])?;
        world.set_margin(self.margin.clone());
        let land = library.land().prepare_for(&world, &library, files.entities(cell))?;
        #[cfg(feature = "physics")]
        let solids = solids::Solids::new(&mut world, &library, &land)?;
        // A missing height image otherwise turns into a procedural field.
        // The worker's private shelf is dropped as soon as this job returns.
        #[cfg(feature = "mods")]
        if library.mods().is_some()
            && let Some(fault) = library.take_faults().into_iter().next()
        {
            return Err(fault);
        }
        let ready = Arc::new(Geometry {
            land,
            #[cfg(feature = "physics")]
            solids,
        });
        let mut cache = cache();
        if let Some(known) = cache.get(&key).and_then(Weak::upgrade) {
            return Ok(known);
        }
        cache.retain(|_, weak| weak.strong_count() > 0);
        cache.insert(key, Arc::downgrade(&ready));
        Ok(ready)
    }
}
