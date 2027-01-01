//! The expensive shapes are made from immutable files. The live physics
//! supplies layer numbers, handles and any differences made during play.
use super::{Cache, Jobs, Layout, Product, grid};
use crate::Navigation;
use crate::base::{Base, shown};
use crate::library::{self, Library};
use agentengine_core::{Fault, Result};
#[cfg(feature = "mods")]
use agentengine_nav::NavMesh;
use agentengine_nav::{NavMap, PreparedTiles, TileResolver};
use agentengine_physics::{Collider, ColliderResolver, Physics, PreparedColliders, Shape};
use agentengine_reflect::{Key, Reader};
use agentengine_scene::map::{Batch, CellFiles};
use agentengine_scene::{Cell, Map, Scenes};
use agentengine_world::{Entity, Transform, Types, World};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

pub(super) struct Solids {
    ready: PreparedColliders,
    /// The part of it for which a save has the key of the cell. A mesh that a component describes has a key of its own.
    own: PreparedColliders,
    names: BTreeSet<String>,
    fitted: Vec<(Entity, Collider)>,
    stood: Vec<(Entity, Transform)>,
}

impl Solids {
    pub(super) fn new(world: &mut World, library: &Library, land: &agentengine_land::Prepared) -> Result<Self> {
        agentengine_land::stand(world, &land.grounds, crate::ground::lowest, crate::ground::moves);
        crate::bodies::fit(world);
        crate::ground::fit_prepared(world, library, Some(land));
        crate::made::fit(world, library);
        let mut physics = Physics::new();
        crate::bodies::give_models(world, &mut physics, library, Some(land), None);
        let ready = physics.prepare_colliders(world)?;
        let mut names = BTreeSet::new();
        let mut fitted = Vec::new();
        for (id, collider) in world.all::<Collider>() {
            if let Shape::Model { name, .. } = &collider.shape
                && !crate::made::is_made(name)
            {
                names.insert(name.clone());
            }
            fitted.push((id, collider.clone()));
        }
        let stood = world
            .all::<agentengine_land::OnGround>()
            .filter_map(|(id, _)| Some((id, *world.get::<Transform>(id)?)))
            .collect();
        let own = ready.clone().without(|name: &str| crate::made::is_made(name) || crate::blocks::is_solid(name));
        Ok(Self { ready, own, names, fitted, stood })
    }

    fn apply(&self, world: &mut World, combined: &mut PreparedColliders) {
        for &(id, at) in &self.stood {
            world.insert(id, at);
        }
        for (id, collider) in &self.fitted {
            world.insert(*id, collider.clone());
        }
        combined.extend(&self.ready);
    }
}

impl Layout {
    pub(super) fn tiles(&self, files: &CellFiles, nav: &NavMap, at: [i32; 2]) -> Result<PreparedTiles> {
        let (low, high) = nav.bounds(at)?;
        let width = nav.width();
        let sources: Vec<_> = files
            .cells()
            .filter(|cell| {
                let Some([x, z]) = grid(cell) else { return false };
                let (x, z) = (x as f32 * width, z as f32 * width);
                x <= high.x && x + width >= low.x && z <= high.y && z + width >= low.y
            })
            .collect();
        let mut world = files.world(sources.iter().copied())?;
        let mut combined = PreparedColliders::default();
        let mut physics = Physics::new();
        // Build the independent parts of the walking margin together.
        // Apply their colliders in file order, even on the collecting step.
        for geometry in agentengine_core::jobs::map(&sources, |source| self.geometry(files, source)) {
            geometry?.solids.apply(&mut world, &mut combined);
        }
        combined.install_models(&mut physics);
        physics.sync_prepared(&mut world, &combined);
        Navigation::prepare(nav, at, &world, &physics, |id| files.owner(id).and_then(grid) == Some(at))
    }
}

/// The step sees a snapshot of the prepared data, including partially installed
/// cells. It can borrow the world mutably without also borrowing the map.
pub(crate) struct Active {
    layout: Arc<Layout>,
    cells: Vec<(Arc<Product>, usize, bool)>,
    moved: BTreeMap<Entity, Cell>,
    changed: bool,
}

impl Active {
    pub fn new(map: &Map, batches: &[Batch], first: bool) -> Option<Arc<Self>> {
        let layout = map.preparation::<Layout>()?;
        let cells = map
            .prepared::<Product>()
            .map(|(cell, product)| {
                let prefix = map.installed(cell);
                let complete = map.is_live(cell) && prefix.entities as usize == layout.files.entities(cell).len();
                (product, prefix.tiles as usize, complete)
            })
            .collect();
        let moved = map.moved().map(|(id, cell)| (id, cell.clone())).collect();
        Some(Arc::new(Self { layout, cells, moved, changed: first || !batches.is_empty() }))
    }

    /// Update saved sources on the edit tick. No physics step or navigation
    /// lookup may be required between accepting a map and saving it.
    #[cfg(feature = "mods")]
    pub(crate) fn replace(
        game: &mut dyn crate::any::AnyGame,
        previous: Option<Arc<Self>>,
        mut map: Map,
        base: &Base,
    ) -> Result<()> {
        let next = Self::new(&map, &[], true).ok_or_else(wrong)?;
        let Some(old) = previous else {
            *game.map_mut().ok_or_else(wrong)? = map;
            return Ok(());
        };
        // A scene can keep the same paths and placements while the model
        // itself changes. An unchanged source keeps any runtime replacement.
        let was: BTreeMap<_, _> =
            old.cells.iter().map(|(cell, _, _)| (cell.key.as_str(), &cell.geometry.solids.own)).collect();
        let changed: Vec<_> = next
            .cells
            .iter()
            .filter_map(|(cell, _, _)| {
                let before = was.get(cell.key.as_str());
                before.is_none_or(|batch| !batch.same_models(&cell.geometry.solids.own)).then_some(&cell.key)
            })
            .collect();

        // Preparing a set of navigation prefixes can fail. Check every stream
        // on a copy first, retaining game-owned links and the live tick state.
        let belongs = |mesh: &NavMesh| mesh.stream_source() == Some(&old.layout.key);
        let mut replacements = Vec::new();
        let mut physics_count = 0;
        game.visit_mut(&mut |item| {
            if item.is::<Physics>() {
                physics_count += 1;
            }
            if let Some(mesh) = item.downcast_ref::<NavMesh>().filter(|mesh| belongs(mesh)) {
                replacements.push(next.streamed_mesh(mesh));
            }
        });
        // Box-only cells have no model keys. A navigation already streaming
        // this map also identifies its physics when the game has just one.
        let single = physics_count == 1 && !replacements.is_empty();
        let mut replacements = replacements.into_iter().collect::<Result<Vec<_>>>()?.into_iter();
        // While frozen, a physics can still own the last model of a cell
        // that has already departed. Its source still identifies this map.
        let supplied = |key: &str| {
            was.contains_key(key)
                || key
                    .strip_prefix("map/")
                    .and_then(|text| serde_json::from_str::<[String; 2]>(text).ok())
                    .is_some_and(|[layout, _]| layout == old.layout.key)
        };
        game.visit_mut(&mut |item| {
            if let Some(mesh) = item.downcast_mut::<NavMesh>().filter(|mesh| belongs(mesh))
                && let Some(next) = replacements.next()
            {
                *mesh = next;
            }
            if let Some(physics) = item.downcast_mut::<Physics>()
                && (single || physics.model_sources().any(supplied))
            {
                for key in &changed {
                    physics.release_models_from(key);
                }
                // The navigation lookup can precede the next physics step.
                // Fit new solids and terrain before synchronizing the batch,
                // exactly as on the first tick of a freshly loaded map.
                crate::game::colliders(&mut map.world, physics, base, Some(&next), true);
            }
        });
        *game.map_mut().ok_or_else(wrong)? = map;
        Ok(())
    }

    #[cfg(feature = "mods")]
    fn streamed_mesh(&self, mesh: &NavMesh) -> Result<NavMesh> {
        let nav = self.layout.navigation.as_ref().ok_or_else(wrong)?;
        let mut mesh = mesh.clone();
        let batches = self.cells.iter().filter_map(|(product, count, _)| {
            let tiles = product.tiles.as_ref()?;
            (*count > 0).then_some((tiles, *count))
        });
        mesh.stream(&self.layout.key, nav, batches)?;
        Ok(mesh)
    }

    pub fn keeps(&self, name: &str) -> bool {
        self.cells.iter().any(|(product, _, _)| product.geometry.solids.names.contains(name))
    }

    pub fn install(&self, physics: &mut Physics, library: &Library) -> Option<PreparedColliders> {
        let wanted = |key: &str| self.cells.iter().any(|(product, _, _)| product.key == key);
        let mut current = 0;
        let mut gone = Vec::new();
        for key in physics.model_sources().filter(|key| key.starts_with("map/")) {
            if wanted(key) {
                current += 1;
            } else {
                gone.push(key.to_owned());
            }
        }
        if !self.changed
            && gone.is_empty()
            && current == self.cells.iter().filter(|(product, _, _)| !product.geometry.solids.names.is_empty()).count()
        {
            return None;
        }
        for key in gone {
            physics.release_models_from(&key);
        }
        let mut ready = PreparedColliders::default();
        for (product, _, _) in &self.cells {
            let solids = &product.geometry.solids;
            solids.own.install_models_from(physics, &product.key);
            for name in &solids.names {
                library.hand(name, solids.own.model_hash(name));
            }
            ready.extend(&solids.ready);
        }
        Some(ready)
    }

    pub fn look(&self, world: &World, physics: &Physics, navigation: &mut Navigation, tick: u64) -> Vec<Fault> {
        let Some(nav) = &self.layout.navigation else { return navigation.look(world, physics, tick) };
        let batches = self.cells.iter().filter_map(|(product, count, complete)| {
            let tiles = product.tiles.as_ref()?;
            (*count > 0).then_some((tiles, *count, *complete))
        });
        if let Err(fault) = navigation.stream(&self.layout.key, nav, batches) {
            return vec![fault];
        }
        navigation.look_streamed(world, physics, tick, |id| {
            self.moved.get(&id).or_else(|| self.layout.files.owner(id)).and_then(grid)
        })
    }
}

/// A save may read the physics or walkers before the game reads the map.
/// Rebuild their immutable input on demand, once for this reader.
struct Rebuild {
    layouts: Mutex<BTreeMap<String, Arc<Layout>>>,
    scenes: Arc<Scenes>,
    types: Arc<Types>,
    cache: Arc<Cache>,
    library: library::Common,
    version: u32,
}

fn wrong() -> Fault {
    Fault::new("the saved cell data does not match the map").fix("load the save with the same map and scene files")
}

impl Rebuild {
    fn layout(&self, key: &str) -> Result<Arc<Layout>> {
        let mut layouts = self.layouts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(layout) = layouts.get(key) {
            return Ok(layout.clone());
        }
        let (_, name) = key.strip_prefix("map/").and_then(|s| s.split_once('/')).ok_or_else(wrong)?;
        let map = self.scenes.map(&self.types, name).map_err(shown)?;
        let layout = Arc::new(Layout::new(&self.cache, &map, self.library.clone(), self.version)?);
        if key != layout.key {
            return Err(wrong());
        }
        layouts.insert(key.to_owned(), layout.clone());
        Ok(layout)
    }
}

impl Jobs {
    pub fn reader(&self, base: &Base, reader: Reader) -> Reader {
        let types = base.types.clone();
        let Some(cache) = &self.0 else {
            // Also without such a type: a save can have one that is gone.
            let colliders = ColliderResolver::new(move |key| crate::made::again(&types, key).ok_or_else(wrong));
            return reader.give(Arc::new(colliders));
        };
        let rebuild = Arc::new(Rebuild {
            layouts: Mutex::default(),
            scenes: base.scenes.clone(),
            types: base.types.clone(),
            cache: cache.clone(),
            library: base.library.common(),
            version: base.library.version(),
        });
        let shapes = rebuild.clone();
        let colliders = ColliderResolver::new(move |key| {
            if crate::made::is_made(key) || crate::blocks::is_solid(key) {
                return crate::made::again(&types, key).ok_or_else(wrong);
            }
            let [key, name]: [String; 2] =
                serde_json::from_str(key.strip_prefix("map/").ok_or_else(wrong)?).map_err(|_| wrong())?;
            let cell = Cell::parse(&name).ok_or_else(wrong)?;
            let layout = shapes.layout(&key)?;
            Ok(layout.geometry(&layout.files, &cell)?.solids.own.clone())
        });
        let tiles = TileResolver::new(move |key, nav, cell, _| {
            let layout = rebuild.layout(key)?;
            layout.tiles(&layout.files, nav, cell)
        });
        // The files are those of the save, or the key is another one. But functions of the game make some of the meshes.
        let is_fixed = base.types.mesh_types().iter().all(|kind| kind.is::<crate::Blocks>());
        let tiles = if is_fixed { tiles } else { tiles.may_change() };
        reader.give(Arc::new(colliders)).give(Arc::new(tiles))
    }
}
