//! A world whose scenes can come and go on fixed ticks. See [the map format](../Map.md).
mod changes;
mod files;
mod preparation;
mod reload;
mod save;
mod schedule;

use crate::{Origin, Scenes};
use agentengine_core::{Fault, Result, Tick, Vec3, jobs};
use agentengine_reflect::{Component, Key, Reflect, StateHash};
use agentengine_world::{Entity, Transform, Types, World};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};

use files::Index;
pub use preparation::CellFiles;
use preparation::{Product, Worker};
pub use schedule::{Batch, Budget, Event};

/// Keep nearby cells around this entity, in world space.
#[derive(Clone, Copy, Debug, Default, Component, Reflect)]
pub struct Anchor;

/// Keep the entity and its attachments when its cell leaves.
#[derive(Clone, Copy, Debug, Default, Component, Reflect)]
pub struct Stays(pub bool);

/// What would cause a request at the current positions. An earlier
/// booking still runs to completion even after the anchors move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interest {
    Always,
    Held,
    Near(Entity),
    /// A live cell stays in the band just beyond the arrival radius.
    Margin(Entity),
    Away,
}

/// The address of a scene on a map. Grid coordinates are the lower X and Z corner in units of `cell`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Reflect)]
pub enum Cell {
    Always(String),
    Grid(i32, i32),
    Place(String),
}

impl Cell {
    fn grid(name: &str) -> Option<Self> {
        let (x, z) = name.split_once('_')?;
        Some(Self::Grid(x.parse().ok()?, z.parse().ok()?))
    }
}

impl Key for Cell {
    fn text(&self) -> String {
        match self {
            Self::Always(name) => format!("always:{name}"),
            Self::Grid(x, z) => format!("{x}_{z}"),
            Self::Place(name) => format!("place:{name}"),
        }
    }
    fn parse(text: &str) -> Option<Self> {
        if let Some(name) = text.strip_prefix("always:") {
            Some(Self::Always(name.into()))
        } else if let Some(name) = text.strip_prefix("place:") {
            Some(Self::Place(name.into()))
        } else {
            Self::grid(text)
        }
    }
}

impl std::fmt::Display for Cell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

use changes::{Original, Patch, Prepared};
use schedule::State;

/// A result belongs to a file index and a particular list of handles. A copy requesting the
/// same cell can join the job. The index holds only a weak reference, even if a map is dropped.
struct Job {
    index: Arc<Index>,
    ids: Vec<Entity>,
    work: Option<(Cell, Worker)>,
    due: AtomicU64,
    started: AtomicBool,
    result: OnceLock<Result<(Arc<Prepared>, Option<Product>)>>,
}

impl Job {
    fn start(index: &Arc<Index>, cell: &Cell, ids: Vec<Entity>, worker: &Option<Worker>, due: Tick) -> Arc<Self> {
        let mut slot = index.sources[cell].job.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(job) = slot.upgrade().filter(|job| {
            job.ids == ids
                && match (worker, &job.work) {
                    (Some(a), Some((_, b))) => Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        }) {
            // A copy can request the same work at an earlier tick. The old
            // wake remains harmless because only one thread can claim the job.
            if job.due.fetch_min(due.0, Ordering::Relaxed) > due.0 && !job.started.load(Ordering::Relaxed) {
                job.queue(due);
            }
            return job;
        }
        let work = worker.as_ref().map(|worker| (cell.clone(), worker.clone()));
        let job = Arc::new(Self {
            index: index.clone(),
            ids,
            work,
            due: AtomicU64::new(due.0),
            started: AtomicBool::new(false),
            result: OnceLock::new(),
        });
        *slot = Arc::downgrade(&job);
        job.queue(due);
        job
    }

    fn queue(self: &Arc<Self>, due: Tick) {
        let pending = Arc::downgrade(self);
        // Dropping the last map or replacing the files cancels unclaimed work.
        drop(jobs::Pending::loading(due, move || {
            if let Some(job) = pending.upgrade() {
                job.run();
            }
        }));
    }

    /// If a step has already taken this job, the queued copy must leave the
    /// worker free for any parallel work that the step itself needs.
    fn run(&self) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let result = jobs::attempt(|| {
            let originals =
                self.ids.iter().map(|&id| Ok((id, Arc::new(self.index.original(id)?)))).collect::<Result<_>>()?;
            let originals = Arc::new(originals);
            let product = self.work.as_ref().map(|(cell, worker)| (worker.run)(cell, &originals)).transpose()?;
            Ok((originals, product))
        })
        .unwrap_or_else(|| {
            Err(Fault::new("the job preparing a cell did not finish").fix("check its components and retry the step"))
        });
        let _ = self.result.set(result);
    }

    /// At the promised tick do any unclaimed work here. Only a consumer of
    /// the result can wait. Copies arriving together share the same result.
    fn collect(&self) -> Result<&(Arc<Prepared>, Option<Product>)> {
        if self.result.get().is_none() {
            self.run();
        }
        self.result.wait().as_ref().map_err(Clone::clone)
    }
}

/// Copies may ask for the same job on different ticks. Keep the start of
/// this request with its map, outside the save and the state hash.
#[derive(Clone)]
struct Request {
    requested: Tick,
    job: Arc<Job>,
}

/// A live world together with the decisions and differences that bring its cells back.
/// Use one field of this type in a reflected state. Supply both [`Types`] and [`Scenes`] to the save reader.
#[derive(Clone)]
pub struct Map {
    pub world: World,
    index: Arc<Index>,
    state: State,
    /// Shared originals for live entities only. What the game has changed is in the world itself.
    active: BTreeMap<Entity, Arc<Original>>,
    linked: BTreeSet<Entity>,
    /// Only changed entities of cells that are away.
    away: BTreeMap<Entity, Arc<Patch>>,
    jobs: BTreeMap<Cell, Request>,
    worker: Option<Worker>,
    prepared: BTreeMap<Cell, Product>,
    /// Derived from the final batches. A step need only inspect the schedule for its own tick.
    deadlines: BTreeMap<Cell, [Option<Tick>; 2]>,
    /// What went wrong and did not stop the map, outside the save and the state hash.
    warnings: Vec<Fault>,
}

/// So many warnings wait for somebody who takes them.
const WARNINGS: usize = 64;

/// Offer the components of maps for tools that describe them. A map does this automatically.
pub fn types(types: &mut Types) {
    types.offer::<Anchor>().offer::<Stays>();
}

impl Scenes {
    pub(crate) fn with_map_types<'a>(&self, known: &'a Types) -> std::borrow::Cow<'a, Types> {
        if self.mapped.is_empty() || (known.contains(Anchor::NAME) && known.contains(Stays::NAME)) {
            return std::borrow::Cow::Borrowed(known);
        }
        let mut extended = known.clone();
        types(&mut extended);
        std::borrow::Cow::Owned(extended)
    }

    /// Read a map, reserve stable handles and load its `always` scenes. Other cells are requested by
    /// [`Map::step`] or [`Map::hold`].
    pub fn map(&self, types: &Types, name: &str) -> Result<Map> {
        let types = self.with_map_types(types);
        let index = Index::read(self, &types, name).map_err(crate::one)?;
        let mut world = World::sparse(types.into_owned());
        for _ in 0..index.by_id.len() {
            world.reserve();
        }
        let mut map = Map::empty(world, index, State::default());
        let always: Vec<_> = map.cells().filter(|cell| matches!(cell, Cell::Always(_))).cloned().collect();
        for cell in always {
            for id in map.members(&cell) {
                map.insert(id, Arc::new(map.index.original(id)?))?;
            }
            map.state.live.insert(cell);
        }
        map.bind()?;
        Ok(map)
    }
}

/// Which cell each entity belonged to at some time.
pub struct Owners {
    index: Arc<Index>,
    moved: BTreeMap<Entity, Cell>,
}
impl Owners {
    /// Whether all of them still belong to the same.
    pub fn are_of(&self, map: &Map) -> bool {
        Arc::ptr_eq(&self.index, &map.index) && self.moved == map.state.moved
    }
}

impl Map {
    fn empty(world: World, index: Index, state: State) -> Self {
        Self::from_index(world, Arc::new(index), state)
    }
    fn from_index(world: World, index: Arc<Index>, state: State) -> Self {
        Self {
            world,
            index,
            state,
            active: BTreeMap::new(),
            linked: BTreeSet::new(),
            away: BTreeMap::new(),
            jobs: BTreeMap::new(),
            worker: None,
            prepared: BTreeMap::new(),
            deadlines: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }
    fn warn(&mut self, warning: Fault) {
        if self.warnings.len() < WARNINGS {
            self.warnings.push(warning);
        }
    }
    /// What went wrong since the last call and did not stop the map. Sessions of a game put it in their log.
    pub fn take_warnings(&mut self) -> Vec<Fault> {
        std::mem::take(&mut self.warnings)
    }
    pub fn name(&self) -> &str {
        &self.index.name
    }
    /// Only this map and the files its scenes use count.
    pub fn files_hash(&self) -> u64 {
        self.index.hash
    }
    /// Which of its entities has which handle. A save tells them only by these, so it means the same with other files only
    /// if they give the same here.
    pub fn handles_hash(&self) -> u64 {
        let mut hash = StateHash::new();
        for (name, id) in &self.index.names {
            hash.bytes(name.as_bytes());
            id.hash_state(&mut hash);
        }
        hash.finish()
    }
    pub fn tick(&self) -> Tick {
        self.state.tick.unwrap_or_default()
    }
    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.index.sources.keys()
    }
    pub fn live(&self) -> impl Iterator<Item = &Cell> {
        self.state.live.iter()
    }
    pub fn is_live(&self, cell: &Cell) -> bool {
        self.state.live.contains(cell)
    }
    pub fn holds(&self, cell: &Cell) -> u32 {
        self.state.held.get(cell).copied().unwrap_or_default()
    }
    pub fn budget(&self) -> Budget {
        self.index.settings.budget
    }
    pub fn cell_size(&self) -> f64 {
        self.index.settings.cell
    }
    /// Arrival and departure distances in metres.
    pub fn radii(&self) -> [f64; 2] {
        let near = self.index.settings.near;
        [near, near + 64.]
    }
    /// Ticks allowed for preparation before the first batch is due.
    pub fn ahead(&self) -> u32 {
        self.index.settings.ahead
    }
    /// Current demand, including one anchor that explains it when applicable.
    pub fn interest(&self, cell: &Cell) -> Result<Interest> {
        self.known(cell)?;
        if matches!(cell, Cell::Always(_)) {
            return Ok(Interest::Always);
        }
        if self.holds(cell) != 0 {
            return Ok(Interest::Held);
        }
        let [near, far] = self.radii();
        let mut why = Interest::Away;
        for (id, _) in self.world.all::<Anchor>() {
            let squared = self.distance_squared(cell, &[self.world.global(id).origin]);
            if squared <= near * near {
                return Ok(Interest::Near(id));
            }
            if self.is_live(cell) && why == Interest::Away && squared <= far * far {
                why = Interest::Margin(id);
            }
        }
        Ok(why)
    }
    /// Entities assigned to a cell, including reserved handles and moved roots.
    pub fn assigned(&self, cell: &Cell) -> Result<Vec<Entity>> {
        self.known(cell)?;
        Ok(self.members(cell))
    }
    pub fn scene(&self, cell: &Cell) -> Option<&str> {
        Some(crate::file::short(&self.index.sources.get(cell)?.template.file))
    }
    pub fn cell_hash(&self, cell: &Cell) -> Option<u64> {
        self.index.sources.get(cell).map(|source| source.hash)
    }
    /// Entry markers for a place, in file order. A marker may be reserved
    /// while its own scene is away. Check that it is present before using it.
    pub fn entrances(&self, cell: &Cell) -> impl Iterator<Item = Entity> + '_ {
        self.named_entrances(cell).map(|(_, id)| id)
    }
    /// The file name of an entrance stays available even when its handle is reserved.
    pub fn named_entrances(&self, cell: &Cell) -> impl Iterator<Item = (&str, Entity)> + '_ {
        let place = match cell {
            Cell::Place(name) => self.index.settings.places.get(name),
            _ => None,
        };
        place.into_iter().flat_map(|p| &p.doors).map(|name| (name.as_str(), self.index.names[name]))
    }
    /// The cell that currently owns an entity, including a reserved handle in a cell that is away.
    pub fn owner(&self, id: Entity) -> Option<&Cell> {
        self.state.moved.get(&id).or_else(|| self.index.by_id.get(&id).map(|(cell, _)| cell))
    }
    /// For who keeps what [`owner`](Self::owner) has told.
    pub fn owners(&self) -> Owners {
        Owners { index: self.index.clone(), moved: self.state.moved.clone() }
    }
    /// A grid cell contains its lower X and Z edges. A gap in the grid gives `None`.
    pub fn at(&self, position: Vec3) -> Option<Cell> {
        if !position.x.is_finite() || !position.z.is_finite() {
            return None;
        }
        let coordinate = |v: f32| (f64::from(v) / self.cell_size()).floor() as i32;
        let cell = Cell::Grid(coordinate(position.x), coordinate(position.z));
        self.index.sources.contains_key(&cell).then_some(cell)
    }

    fn known(&self, cell: &Cell) -> Result<()> {
        if self.index.sources.contains_key(cell) {
            return Ok(());
        }
        let names: Vec<_> = self.cells().map(Key::text).collect();
        let fix = agentengine_reflect::closest(&cell.text(), names.iter().map(String::as_str));
        Err(Fault::new(format!("map `{}` has no cell {cell}", self.name())).fix(fix))
    }

    fn members(&self, cell: &Cell) -> Vec<Entity> {
        let home = self.index.sources[cell].ids.iter().filter(|id| !self.state.moved.contains_key(id));
        let guests = self.state.moved.iter().filter_map(|(id, owner)| (owner == cell).then_some(id));
        home.chain(guests).copied().collect()
    }

    fn launch(&mut self, cell: Cell, ids: Vec<Entity>, requested: Tick, due: Tick) {
        let job = Job::start(&self.index, &cell, ids, &self.worker, due);
        self.jobs.insert(cell, Request { requested, job });
    }

    fn restart_jobs(&mut self) {
        let mut jobs: BTreeMap<Cell, (Tick, Vec<Entity>)> = BTreeMap::new();
        self.deadlines.clear();
        for batch in self.state.future.values().flatten() {
            if batch.last {
                self.deadlines.entry(batch.cell.clone()).or_default()[usize::from(batch.arriving)] = Some(batch.tick);
            }
            if batch.arriving {
                jobs.entry(batch.cell.clone()).or_insert_with(|| (batch.tick, Vec::new())).1.extend(batch.entities());
            }
        }
        self.jobs.clear();
        for (cell, (due, ids)) in jobs {
            self.launch(cell, ids, self.tick(), due);
        }
    }

    /// Current position of an entrance, or its file position while its cell is away.
    /// A destroyed entrance no longer attracts an anchor.
    pub fn door_position(&self, id: Entity) -> Option<Vec3> {
        let original = self.index.doors.get(&id)?;
        if self.world.contains(id) {
            Some(self.world.global(id).origin)
        } else {
            self.world.is_reserved(id).then_some(*original)
        }
    }

    fn distance_squared(&self, cell: &Cell, anchors: &[Vec3]) -> f64 {
        let squared = |dx: f64, dz: f64| dx * dx + dz * dz;
        match cell {
            Cell::Always(_) => 0.,
            Cell::Grid(x, z) => {
                let side = self.cell_size();
                let gap = |position: f32, number: i32| {
                    let offset = f64::from(position) - f64::from(number) * side;
                    offset - offset.clamp(0., side)
                };
                anchors.iter().map(|at| squared(gap(at.x, *x), gap(at.z, *z))).fold(f64::INFINITY, f64::min)
            }
            Cell::Place(name) => self.index.settings.places[name]
                .doors
                .iter()
                .filter_map(|name| self.door_position(self.index.names[name]))
                .flat_map(|at| {
                    anchors
                        .iter()
                        .map(move |p| squared(f64::from(p.x) - f64::from(at.x), f64::from(p.z) - f64::from(at.z)))
                })
                .fold(f64::INFINITY, f64::min),
        }
    }

    /// Reassign a moved root and all its parts together. An item held by something outside the map
    /// follows its holder. A marker on a part keeps the whole attachment tree.
    fn ownership(&mut self) -> BTreeSet<Entity> {
        self.state.moved.retain(|&id, _| self.world.contains(id) || self.world.is_reserved(id));
        let root = |mut id| {
            while let Some(parent) = self.world.parent(id) {
                id = parent;
            }
            id
        };
        let anchors = self.world.all::<Anchor>().map(|(id, _)| id);
        let stays = self.world.all::<Stays>().filter_map(|(id, stays)| stays.0.then_some(id));
        let mut pinned: BTreeSet<_> = anchors.chain(stays).map(root).collect();
        let mut attached = Vec::new();
        let mut gone = Vec::new();
        let mut home_of = self.index.by_home(|cell| cell);
        for (&id, original) in &self.active {
            if !self.world.contains(id) {
                gone.push(id);
                continue;
            }
            let top = root(id);
            if top != id {
                attached.push((id, top));
                continue;
            }
            if self.state.waiting.contains_key(&id) {
                continue;
            }
            let at = self.world.get::<Transform>(id).map(|t| t.position);
            if at == original.position || at.is_none() {
                self.state.moved.remove(&id);
                continue;
            }
            let Some(home) = home_of(id) else { continue };
            if !matches!(home, Cell::Grid(..)) {
                self.state.moved.remove(&id);
            } else if let Some(cell) = at.and_then(|position| self.at(position)) {
                self.state.move_to(id, cell, home);
            }
        }
        for id in gone {
            self.active.remove(&id);
        }
        self.linked.retain(|id| self.active.contains_key(id));
        self.state.hidden.retain(|id, _| self.active.contains_key(id));
        // A part can precede its parent in the file. Decide every root before moving the parts.
        for (id, top) in attached {
            if pinned.contains(&top) || !self.active.contains_key(&top) {
                pinned.insert(id);
            }
            if let Some(owner) = self.state.moved.get(&top).or_else(|| home_of(top)) {
                if Some(owner) == home_of(id) {
                    self.state.moved.remove(&id);
                } else if self.state.moved.get(&id) != Some(owner) {
                    self.state.moved.insert(id, owner.clone());
                }
            }
        }
        pinned
    }

    /// Decide what comes now, then apply only the work due at this tick. A late job blocks here.
    /// The last 64 metres outside the entry radius keep a cell that has already arrived.
    pub fn step(&mut self, tick: Tick) -> Result<Vec<Event>> {
        self.step_with(tick, |_| {})
    }

    /// As [`step`](Self::step), reporting each batch at its fixed boundary for other systems.
    pub fn step_with(&mut self, tick: Tick, visit: impl FnMut(&Batch)) -> Result<Vec<Event>> {
        self.step_observed(tick, visit, |_, _| {})
    }

    /// As [`step_with`](Self::step_with), with a diagnostic callback around collection of
    /// unfinished work. `waiting(cell, true)` begins an interval and `waiting(cell, false)`
    /// ends it, including on failure. Never use these observations to choose simulation work.
    pub fn step_observed(
        &mut self,
        tick: Tick,
        visit: impl FnMut(&Batch),
        mut waiting: impl FnMut(&Cell, bool),
    ) -> Result<Vec<Event>> {
        self.step_diagnosed(tick, visit, |cell, begin, _| waiting(cell, begin))
    }

    /// Like [Self::step_observed], also reporting how many ticks the job had
    /// from its last request to collection. A batch may start later than
    /// `ahead` allows, or a reload may have restarted the job more recently.
    pub fn step_diagnosed(
        &mut self,
        tick: Tick,
        visit: impl FnMut(&Batch),
        waiting: impl FnMut(&Cell, bool, u64),
    ) -> Result<Vec<Event>> {
        self.advance(tick, None, visit, waiting)
    }

    /// Advance a local presentation copy around one player. Other players may still
    /// carry anchors for drawing, but only this one requests cells. Explicit holds
    /// still apply. An authoritative simulation uses [`step`](Self::step) instead.
    pub fn step_for(&mut self, tick: Tick, anchor: Entity, visit: impl FnMut(&Batch)) -> Result<Vec<Event>> {
        if self.world.get::<Anchor>(anchor).is_none() {
            return Err(Fault::new(format!("{} has no map anchor", self.world.label(anchor)))
                .fix("use a present player with the Anchor component"));
        }
        self.advance(tick, Some(anchor), visit, |_, _, _| {})
    }

    fn advance(
        &mut self,
        tick: Tick,
        local: Option<Entity>,
        mut visit: impl FnMut(&Batch),
        mut waiting: impl FnMut(&Cell, bool, u64),
    ) -> Result<Vec<Event>> {
        if self.state.tick.is_some_and(|last| tick <= last)
            || self.state.future.first_key_value().is_some_and(|(at, _)| *at < tick.0)
        {
            return Err(Fault::new(format!("tick {} would repeat or skip cell work", tick.0))
                .fix("step the map once per tick, in order"));
        }
        let kept = self.ownership();
        let anchors: Vec<_> = match local {
            Some(id) => vec![self.world.global(id).origin],
            None => self.world.all::<Anchor>().map(|(id, _)| self.world.global(id).origin).collect(),
        };
        let mut decisions: Vec<_> = self
            .cells()
            .filter(|cell| !self.deadlines.contains_key(cell))
            .filter_map(|cell| {
                let live = self.is_live(cell);
                let distance = self.radii()[usize::from(live)];
                let squared = self.distance_squared(cell, &anchors);
                let wanted = self.holds(cell) > 0 || squared <= distance * distance;
                (live != wanted).then(|| (cell.clone(), wanted, if wanted { squared } else { f64::INFINITY }))
            })
            .collect();
        // Reserve the nearest ground before spending its tile slots on
        // departures. Already promised batches keep their place. The step
        // still applies everything due together in coordinate order.
        decisions.sort_unstable_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        for (cell, arriving, _) in decisions {
            self.book(tick, cell, arriving)?;
        }
        // Resolve all results due now before touching the world.
        let due = self.state.future.get(&tick.0).into_iter().flatten().filter(|b| b.arriving);
        let mut helped = false;
        for batch in due.clone() {
            let Request { job, requested } = &self.jobs[&batch.cell];
            if let Some(result) = job.result.get() {
                result.as_ref().map_err(Clone::clone)?;
            } else {
                let lead = tick.0.saturating_sub(requested.0);
                waiting(&batch.cell, true, lead);
                // A teleport can fill several workers and leave many more
                // cells queued for this tick. The frame is already blocked.
                // Claim the remaining work together without waiting on the pool
                // for anything another thread has already taken.
                if !helped {
                    helped = true;
                    let queued: Vec<_> = due
                        .clone()
                        .map(|b| &self.jobs[&b.cell].job)
                        .filter(|j| !j.started.load(Ordering::Relaxed))
                        .collect();
                    match queued.as_slice() {
                        [] => (),
                        [one] => one.run(),
                        many => {
                            jobs::map(many, |j| j.run());
                        }
                    }
                }
                let result = job.collect();
                waiting(&batch.cell, false, lead);
                result?;
            }
        }
        let mut events = Vec::new();
        let mut room = self.budget();
        for batch in self.state.future.remove(&tick.0).unwrap_or_default() {
            room = room.less(batch.count);
            let cell = &batch.cell;
            if batch.last
                && let Some(ends) = self.deadlines.get_mut(cell)
            {
                ends[usize::from(batch.arriving)] = None;
                if ends == &[None, None] {
                    self.deadlines.remove(cell);
                }
            }
            if batch.arriving {
                let job = self.jobs[cell].job.clone();
                let (ready, extra) = job.collect()?;
                if let Some(data) = extra {
                    self.prepared.insert(cell.clone(), data.clone());
                }
                for id in batch.entities() {
                    if self.world.is_reserved(id) && self.owner(id) == Some(cell) {
                        self.insert(id, ready[&id].clone())?;
                    }
                }
                if batch.last {
                    self.jobs.remove(cell);
                    self.state.live.insert(cell.clone());
                    let ticks_away = self.state.left.remove(cell).map_or(0, |left| tick.0 - left.0);
                    events.push(Event::Came { cell: cell.clone(), ticks_away });
                }
            } else {
                let leaving: Vec<_> =
                    batch.entities().filter(|id| !kept.contains(id) && self.owner(*id) == Some(cell)).collect();
                self.suspend_batch(&leaving);
                if batch.last {
                    self.prepared.remove(cell);
                    self.state.live.remove(cell);
                    self.state.left.insert(cell.clone(), tick);
                    events.push(Event::Left { cell: cell.clone(), tick });
                }
            }
            visit(&batch);
        }
        self.suspend_batch(&self.strays(room, &kept));
        self.bind()?;
        self.state.tick = Some(tick);
        Ok(events)
    }

    /// A moved or released object can belong to a cell that had already left.
    fn strays(&self, mut room: Budget, kept: &BTreeSet<Entity>) -> Vec<Entity> {
        let covered = |cell: &Cell| self.is_live(cell) || self.deadlines.contains_key(cell);
        let mut covered_at_home = self.index.by_home(covered);
        let mut strays = Vec::new();
        for &id in self.active.keys() {
            if room.entities == 0 {
                break;
            }
            let present = self.state.moved.get(&id).map_or_else(|| covered_at_home(id).unwrap_or(true), covered);
            if present || kept.contains(&id) {
                continue;
            }
            if self.world.component(id, "solid").is_some() || self.world.component(id, "collider").is_some() {
                if room.colliders == 0 {
                    continue;
                }
                room.colliders -= 1;
            }
            strays.push(id);
            room.entities -= 1;
        }
        strays
    }
}

impl State {
    fn move_to(&mut self, id: Entity, owner: Cell, home: &Cell) {
        if &owner == home {
            self.moved.remove(&id);
        } else {
            self.moved.insert(id, owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_solid_keeps_its_collider_slot_in_the_new_cell() -> Result<()> {
        #[derive(Clone, Component, Reflect)]
        struct Solid;
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Solid>();
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\"\nbudget.colliders = 1"),
            ("scenes/row/0_0.toml", "[entities.crate]\nsolid = {}"),
            ("scenes/row/1_0.toml", "[entities.floor]\nsolid = {}"),
        ]);
        let mut map = scenes.map(&types, "test")?;
        let next = Cell::Grid(1, 0);
        map.set_work(next.clone(), 1, 0)?;
        map.hold(Cell::Grid(0, 0))?;
        map.step(Tick(0))?;
        let item = map.world.find("crate").unwrap();
        map.world.insert(item, Transform::at(Vec3::new(110., 0., 1.)));
        map.step(Tick(1))?;
        assert!(map.world.is_reserved(item));
        map.hold(next)?;
        map.step(Tick(2))?;
        assert!(map.world.find("floor").is_some());
        assert!(map.world.is_reserved(item));
        map.step(Tick(3))?;
        assert_eq!(map.world.find("crate"), Some(item));
        Ok(())
    }

    #[test]
    fn strays_in_a_live_range_take_only_the_remaining_budget_in_handle_order() -> Result<()> {
        #[derive(Clone, Component, Reflect)]
        struct Solid;
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Solid>();
        let scenes = Scenes::from_texts([
            (
                "maps/test.toml",
                "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\"\nbudget = { entities = 3, colliders = 1 }",
            ),
            (
                "scenes/row/0_0.toml",
                r#"
                [entities.one]
                solid = {}
                [entities.two]
                solid = {}
                [entities.three]
                [entities.four]
            "#,
            ),
            ("scenes/row/1_0.toml", "[entities.door]"),
            ("scenes/row/2_0.toml", ""),
        ]);
        let mut map = scenes.map(&types, "test")?;
        map.hold(Cell::Grid(0, 0))?;
        map.step(Tick(0))?;
        map.step(Tick(1))?;
        let ids = ["one", "two", "three", "four"].map(|name| map.world.find(name).unwrap());
        for id in ids {
            map.world.insert(id, Transform::at(Vec3::new(110., 0., 2.)));
        }
        // One scheduled marker leaves room for two strays but only one solid.
        map.hold(Cell::Grid(2, 0))?;
        map.step(Tick(2))?;
        assert_eq!(ids.map(|id| map.world.contains(id)), [false, true, false, true]);
        assert!(ids.iter().all(|&id| map.owner(id) == Some(&Cell::Grid(1, 0))));
        map.world.insert(ids[1], Stays(true));
        map.step(Tick(3))?;
        assert_eq!(ids.map(|id| map.world.contains(id)), [false, true, false, false]);
        map.world.remove::<Stays>(ids[1]);
        map.step(Tick(4))?;
        assert!(ids.iter().all(|&id| map.world.is_reserved(id)));
        Ok(())
    }

    #[test]
    fn a_reloaded_cell_can_surround_a_stray_from_another_file() -> Result<()> {
        let mut types = Types::new();
        crate::types(&mut types);
        let mut scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.first]"),
            ("scenes/row/1_0.toml", "[entities.middle]\nstays = true"),
        ]);
        let mut map = scenes.map(&types, "test")?;
        map.hold(Cell::Grid(0, 0))?;
        map.hold(Cell::Grid(1, 0))?;
        map.step(Tick(0))?;
        let middle = map.world.find("middle").unwrap();
        map.release(&Cell::Grid(1, 0))?;
        map.step(Tick(1))?;
        let edit = crate::Edits::new().write("scenes/row/0_0.toml", "[entities.first]\n[entities.last]");
        scenes.reload_map(&mut map, &edit).unwrap();
        assert!(map.world.find("first").unwrap() < middle && middle < map.world.find("last").unwrap());
        map.world.remove::<Stays>(middle);
        map.step(Tick(2))?;
        assert!(map.world.is_reserved(middle));
        Ok(())
    }

    #[test]
    fn a_holder_reusing_a_file_slot_does_not_take_ownership() -> Result<()> {
        let mut types = Types::new();
        crate::types(&mut types);
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.box.parts.lid]\n[entities.old]\n[entities.item]"),
            ("scenes/row/1_0.toml", ""),
        ]);
        let mut map = scenes.map(&types, "test")?;
        let other = Cell::Grid(1, 0);
        map.hold(Cell::Grid(0, 0))?;
        map.hold(other.clone())?;
        map.step(Tick(0))?;
        let item = map.world.find("item").unwrap();
        map.world.insert(item, Transform::at(Vec3::new(110., 0., 1.)));
        map.step(Tick(1))?;
        let old = map.world.find("old").unwrap();
        map.world.despawn(old);
        let holder = map.world.spawn("holder");
        assert_eq!(holder.index(), old.index());
        map.world.attach(item, Some(holder))?;
        map.release(&other)?;
        map.step(Tick(2))?;
        assert_eq!(map.owner(item), Some(&other));
        assert_eq!(map.world.parent(item), Some(holder));
        map.world.attach(item, None)?;
        map.step(Tick(3))?;
        assert!(map.world.is_reserved(item));
        Ok(())
    }

    #[test]
    fn a_full_queue_prioritizes_the_first_batch_and_drops_abandoned_cells() -> Result<()> {
        if std::env::var("RAYON_NUM_THREADS").as_deref() != Ok("1") {
            let out = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "map::tests::a_full_queue_prioritizes_the_first_batch_and_drops_abandoned_cells"])
                .env("RAYON_NUM_THREADS", "1")
                .output()?;
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && said.contains("1 passed"),
                "{said}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            return Ok(());
        }
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 5\nbudget = { entities = 1 }\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.box]\nat = [2, 0, 2]"),
            ("scenes/row/1_0.toml", "[entities.lamp]\nat = [107, 0, 2]"),
            ("scenes/row/2_0.toml", "[entities.mat]\nat = [209, 0, 2]"),
        ]);
        let mut types = Types::new();
        crate::types(&mut types);
        let mut map = scenes.map(&types, "test")?;
        let (report, ran) = std::sync::mpsc::channel();
        map.prepare_cells(move |_, cell| {
            report.send(cell.clone()).unwrap();
            Ok(Arc::new(()))
        })?;
        // Keep the only worker busy until all requests have been submitted.
        let (started, busy) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let occupied = jobs::Pending::loading(Tick(0), move || {
            started.send(()).unwrap();
            resume.recv().unwrap();
        });
        busy.recv().unwrap();
        let near = Cell::Grid(0, 0);
        let far = Cell::Grid(1, 0);
        let mut later = map.clone();
        later.book(Tick(20), far.clone(), true)?;
        later.book(Tick(90), near.clone(), true)?;
        let mut abandoned = map.clone();
        abandoned.hold(Cell::Grid(2, 0))?;
        drop(abandoned);
        let complete = map.hold(near.clone())?;
        let first = map.pending().next().unwrap().tick;
        assert!(first < complete);
        assert!(Arc::ptr_eq(&map.jobs[&near].job, &later.jobs[&near].job));
        assert_eq!(map.jobs[&near].job.due.load(Ordering::Relaxed), first.0);
        let drained = jobs::Pending::loading(Tick(200), || ());
        release.send(()).unwrap();
        assert_eq!(occupied.collect(), Some(()));
        assert_eq!(drained.collect(), Some(()));
        assert_eq!(ran.try_iter().collect::<Vec<_>>(), [near, far]);
        Ok(())
    }

    #[test]
    fn a_queued_copy_leaves_the_pool_free_when_the_consumer_claimed_the_job() -> Result<()> {
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 1\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.box]\nat = [2, 0, 2]"),
        ]);
        let mut types = Types::new();
        crate::types(&mut types);
        let map = scenes.map(&types, "test")?;
        let job = Job {
            index: map.index,
            ids: Vec::new(),
            work: None,
            due: AtomicU64::new(1),
            started: AtomicBool::new(true),
            result: OnceLock::new(),
        };
        job.run();
        assert!(job.result.get().is_none());
        Ok(())
    }

    #[test]
    fn only_unfinished_work_opens_a_wait_interval() -> Result<()> {
        let mut types = Types::new();
        crate::types(&mut types);
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 4\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.box]\nat = [2, 0, 2]"),
        ]);
        let cell = Cell::Grid(0, 0);
        let mut ready = scenes.map(&types, "test")?;
        let due = ready.hold(cell.clone())?;
        ready.step(Tick(2))?;
        let mut late = ready.clone();
        let job = &ready.jobs[&cell].job;
        job.collect()?;
        // Restart halfway through the lead time, as after reading a save.
        // Give this copy an unclaimed job even on an idle pool.
        late.restart_jobs();
        late.jobs.get_mut(&cell).unwrap().job = Arc::new(Job {
            index: job.index.clone(),
            ids: job.ids.clone(),
            work: None,
            due: AtomicU64::new(due.0),
            started: AtomicBool::new(false),
            result: OnceLock::new(),
        });
        let mut waits = Vec::new();
        let mut observe = |at: &Cell, begin, lead| waits.push((at.clone(), begin, lead));
        let a = ready.step_diagnosed(due, |_| {}, &mut observe)?;
        let b = late.step_diagnosed(due, |_| {}, &mut observe)?;
        assert_eq!(a, b);
        assert_eq!(waits, [(cell.clone(), true, 2), (cell, false, 2)]);
        assert_eq!(agentengine_reflect::state_hash(&ready), agentengine_reflect::state_hash(&late));
        Ok(())
    }
}
