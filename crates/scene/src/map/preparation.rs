//! The immutable input to cell jobs. Results belong to the live set, never to a save or a hash.
use super::{Budget, Cell, Index, Map, Prepared, World};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Reader, json};
use agentengine_world::{AnyComponent, Entity};
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) type Product = Arc<dyn Any + Send + Sync>;
type Run = dyn Fn(&Cell, &Arc<Prepared>) -> Result<Product> + Send + Sync;
pub(super) type Worker = Arc<Preparation>;
pub(super) struct Preparation {
    context: Product,
    pub run: Box<Run>,
}

/// A snapshot of the files and stable handles of a map. Copies share the input.
#[derive(Clone)]
pub struct CellFiles {
    index: Arc<Index>,
    empty: Arc<World>,
    originals: Option<Arc<Prepared>>,
}

impl CellFiles {
    pub fn name(&self) -> &str {
        &self.index.name
    }
    pub fn hash(&self) -> u64 {
        self.index.hash
    }
    pub fn cell_size(&self) -> f64 {
        self.index.settings.cell
    }
    /// Door entities at the entrances of places, in stable handle order.
    pub fn doors(&self) -> impl Iterator<Item = Entity> + '_ {
        self.index.doors.keys().copied()
    }
    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.index.sources.keys()
    }
    pub fn cell_hash(&self, cell: &Cell) -> Option<u64> {
        self.index.sources.get(cell).map(|s| s.hash)
    }
    pub fn entities(&self, cell: &Cell) -> &[Entity] {
        self.index.sources.get(cell).map_or(&[], |s| &s.ids)
    }
    /// Test a template before instantiating its scenery.
    pub fn contains(&self, cell: &Cell, name: &str) -> bool {
        self.index.sources.get(cell).is_some_and(|s| s.template.pieces.iter().any(|p| p.get(name).is_some()))
    }
    /// The owner in the files, before any moves in play.
    pub fn owner(&self, id: Entity) -> Option<&Cell> {
        self.index.by_id.get(&id).map(|(cell, _)| cell)
    }

    /// File inputs that can influence another cell. Keep just their owners
    /// and parents, with the same handles and transforms as in a worker.
    pub fn margin(&self, include: impl Fn(&Cell, &[AnyComponent]) -> bool) -> Result<Option<Arc<World>>> {
        let mut selected = Vec::new();
        for (cell, source) in &self.index.sources {
            for (piece, &id) in source.template.pieces.iter().zip(&source.ids[1..]) {
                if include(cell, &piece.components) {
                    selected.push(id);
                }
            }
        }
        if selected.is_empty() {
            return Ok(None);
        }
        let mut map = Map::from_index((*self.empty).clone(), self.index.clone(), Default::default());
        while let Some(id) = selected.pop() {
            if !map.world.is_reserved(id) {
                continue;
            }
            let original = self.index.original(id)?;
            selected.extend(original.parent);
            map.insert(id, Arc::new(original))?;
        }
        map.bind()?;
        Ok(Some(Arc::new(map.world)))
    }

    /// A working world of selected scenes in their original places, including their
    /// prefabs and links. No saved changes, gameplay spawns, or active workers follow.
    pub fn world<'a>(&self, cells: impl IntoIterator<Item = &'a Cell>) -> Result<World> {
        let mut map = Map::from_index((*self.empty).clone(), self.index.clone(), Default::default());
        for cell in cells {
            map.known(cell)?;
            if !map.state.live.insert(cell.clone()) {
                continue;
            }
            for &id in self.entities(cell) {
                let original = match self.originals.as_ref().and_then(|data| data.get(&id)) {
                    Some(ready) => ready.clone(),
                    None => Arc::new(self.index.original(id)?),
                };
                map.insert(id, original)?;
            }
        }
        map.bind()?;
        Ok(map.world)
    }
}

impl Map {
    /// Entities whose current owner differs from the original file.
    pub fn moved(&self) -> impl Iterator<Item = (Entity, &Cell)> {
        self.state.moved.iter().map(|(&entity, cell)| (entity, cell))
    }
    /// Capture a table of vacant handles at load time. A reload may leave holes
    /// or give a reused slot a later generation. Preserve both in a worker world.
    pub fn inputs(&self) -> Result<CellFiles> {
        let mut reader = Reader::strict().give(Arc::new(self.world.types().clone()));
        let slots = self.index.by_id.keys().map(|e| e.index() + 1).max().unwrap_or(0);
        let mut handles: Vec<_> = (0..slots).map(|i| (Entity::from_bits(i as u64), false)).collect();
        for &id in self.index.by_id.keys() {
            handles[id.index()].0 = id;
        }
        let blank = World::restore_with(&json!({"entities": [], "free": []}), &mut reader, &handles);
        reader.finish()?;
        let empty = blank.ok_or_else(|| {
            Fault::new("the cell handles do not fit the map").fix("reload the map from the same scene files")
        })?;
        Ok(CellFiles { index: self.index.clone(), empty: Arc::new(empty), originals: None })
    }

    /// A booked departure can be several ticks away. Keep the cell's picture
    /// until the first entities are actually taken out of the world.
    pub fn fully_present(&self, cell: &Cell) -> bool {
        self.is_live(cell)
            && self
                .index
                .sources
                .get(cell)
                .is_some_and(|source| self.installed(cell).entities as usize == source.ids.len())
    }

    /// Work still installed at this tick. In the middle of a transfer the next batch
    /// says exactly how much has been installed or removed, including after a restore.
    pub fn installed(&self, cell: &Cell) -> Budget {
        let Some(source) = self.index.sources.get(cell) else { return Budget::ZERO };
        let (colliders, tiles) = self.state.work.get(cell).copied().unwrap_or((source.colliders, 0));
        let all = Budget { entities: source.ids.len() as u32, colliders, tiles };
        if self.deadlines.contains_key(cell)
            && let Some(next) = self.pending().find(|batch| &batch.cell == cell)
        {
            return if next.arriving { next.from } else { all.less(next.from) };
        }
        if self.is_live(cell) { all } else { Budget::ZERO }
    }

    /// Input work to pass to the scheduler when adding another kind of preparation.
    pub fn work(&self, cell: &Cell) -> Result<(u32, u32)> {
        self.known(cell)?;
        Ok(self.state.work.get(cell).copied().unwrap_or((self.index.sources[cell].colliders, 0)))
    }

    /// True until an edit replaces the files. A restored map needs its preparer again.
    pub fn has_worker(&self) -> bool {
        self.worker.is_some()
    }

    /// Run one pure function on the same worker as the entities of each arriving
    /// cell. Only the agreed tick may publish its result. A copy shares the result
    /// and a departure gives it back. Attach again after reading a save or new files.
    pub fn prepare_cells<T: Any + Send + Sync>(
        &mut self,
        prepare: impl Fn(&CellFiles, &Cell) -> Result<Arc<T>> + Send + Sync + 'static,
    ) -> Result<()> {
        self.prepare_with(Arc::new(()), move |_, files, cell| prepare(files, cell))
    }

    /// The shared inputs of the current cell worker, including while no cells are live.
    pub fn preparation<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.worker.as_ref()?.context.clone().downcast().ok()
    }

    /// Like [Self::prepare_cells], with shared inputs available to the step too.
    pub fn prepare_with<C: Any + Send + Sync, T: Any + Send + Sync>(
        &mut self,
        context: Arc<C>,
        prepare: impl Fn(&C, &CellFiles, &Cell) -> Result<Arc<T>> + Send + Sync + 'static,
    ) -> Result<()> {
        let files = self.inputs()?;
        let mut loaded = BTreeMap::new();
        for cell in self.cells().filter(|c| self.is_live(c) || self.installed(c) != Budget::ZERO) {
            let result: Product = prepare(&context, &files, cell)?;
            loaded.insert(cell.clone(), result);
        }
        self.worker = Some(Arc::new(Preparation {
            context: context.clone(),
            run: Box::new(move |cell, originals| {
                let files = CellFiles { originals: Some(originals.clone()), ..files.clone() };
                Ok(prepare(&context, &files, cell)?)
            }),
        }));
        self.prepared = loaded;
        self.restart_jobs();
        Ok(())
    }

    /// Only live cells and cells at a scheduled installation boundary are visible.
    pub fn prepared<T: Any + Send + Sync>(&self) -> impl Iterator<Item = (&Cell, Arc<T>)> {
        self.prepared.iter().filter_map(|(cell, product)| Some((cell, product.clone().downcast().ok()?)))
    }
}
