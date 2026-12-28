//! Bind each piece of work to a tick before starting a worker. No thread sees the clock.
use super::{Cell, Map};
use agentengine_core::{Fault, Result, Tick};
use agentengine_reflect::Reflect;
use agentengine_world::Entity;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum work of a tick, shared by all cells. The scene marker counts as an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
#[reflect(default)]
pub struct Budget {
    pub entities: u32,
    pub colliders: u32,
    pub tiles: u32,
}

impl Default for Budget {
    fn default() -> Self {
        Self { entities: 512, colliders: 256, tiles: 32 }
    }
}

impl Budget {
    pub(super) const ZERO: Self = Self { entities: 0, colliders: 0, tiles: 0 };
    pub(super) fn valid(self) -> bool {
        self.entities > 0 && self.colliders > 0 && self.tiles > 0
    }
    /// These counts can come from a save. A handful of bytes must not allocate billions of batches.
    pub(super) fn check_work(self, cell: &Cell, colliders: u32, tiles: u32) -> Result<()> {
        if colliders.div_ceil(self.colliders).max(tiles.div_ceil(self.tiles)) > 1_000_000 {
            return Err(Fault::new(format!("preparing {cell} would take over a million ticks"))
                .fix("check the collider and tile counts, divide the cell or increase the budget"));
        }
        Ok(())
    }
    fn portion(self, room: Self) -> Self {
        Self {
            entities: self.entities.min(room.entities),
            colliders: self.colliders.min(room.colliders),
            tiles: self.tiles.min(room.tiles),
        }
    }
    pub(super) fn less(self, used: Self) -> Self {
        Self {
            entities: self.entities.saturating_sub(used.entities),
            colliders: self.colliders.saturating_sub(used.colliders),
            tiles: self.tiles.saturating_sub(used.tiles),
        }
    }
}

/// Consecutive handles of the same generation. Save a range for a whole run of unchanged entities.
#[derive(Clone, Debug, Reflect)]
pub(super) struct Run {
    pub first: Entity,
    pub len: u32,
}

impl Run {
    pub fn of(ids: impl IntoIterator<Item = Entity>) -> Vec<Self> {
        let mut runs: Vec<Self> = Vec::new();
        for id in ids {
            if let Some(last) = runs.last_mut()
                && last.first.index() + last.len as usize == id.index()
                && last.first.to_bits() + u64::from(last.len) == id.to_bits()
            {
                last.len += 1;
            } else {
                runs.push(Self { first: id, len: 1 });
            }
        }
        runs
    }

    pub fn ids(&self) -> impl Iterator<Item = Entity> + '_ {
        (0..self.len).map(|at| Entity::from_bits(self.first.to_bits().wrapping_add(u64::from(at))))
    }
}

/// A scheduled part of an arrival or departure. `from` and `count` are the ranges into prepared data.
#[derive(Clone, Debug, Reflect)]
pub struct Batch {
    pub tick: Tick,
    pub cell: Cell,
    pub arriving: bool,
    pub from: Budget,
    pub count: Budget,
    pub last: bool,
    pub(super) members: Vec<Run>,
}

impl Batch {
    /// Handles in the order in which the step visits them.
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.members.iter().flat_map(Run::ids)
    }
}

/// Reported once, when the last part of a cell has arrived or left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Came { cell: Cell, ticks_away: u64 },
    Left { cell: Cell, tick: Tick },
}

#[derive(Clone, Default, Reflect)]
pub(super) struct State {
    pub tick: Option<Tick>,
    pub live: BTreeSet<Cell>,
    pub left: BTreeMap<Cell, Tick>,
    pub held: BTreeMap<Cell, u32>,
    pub future: BTreeMap<u64, Vec<Batch>>,
    pub work: BTreeMap<Cell, (u32, u32)>,
    pub moved: BTreeMap<Entity, Cell>,
    /// Attachments and links temporarily hidden while their target is away.
    pub waiting: BTreeMap<Entity, Entity>,
    pub hidden: BTreeMap<Entity, BTreeSet<usize>>,
}

fn later(tick: Tick, steps: u64) -> Result<Tick> {
    tick.0.checked_add(steps).map(Tick).ok_or_else(|| {
        Fault::new("the tick of a cell is beyond the last tick").fix("start a new map or use a shorter lead")
    })
}

impl Map {
    pub(super) fn finish(&self, cell: &Cell, arriving: bool) -> Option<Tick> {
        self.deadlines.get(cell)?[usize::from(arriving)]
    }

    /// Every scheduled part, in tick and coordinate order. An application can start preparing each cell
    /// on its first appearance here. The step never consults a worker to decide what to do.
    pub fn pending(&self) -> impl Iterator<Item = &Batch> {
        self.state.future.values().flatten()
    }

    /// The last scheduled tick of an arrival, or the current tick when it is already there.
    pub fn arrival(&self, cell: &Cell) -> Option<Tick> {
        self.finish(cell, true)
            .or_else(|| (self.is_live(cell) && self.finish(cell, false).is_none()).then_some(self.tick()))
    }

    /// Supply exact amounts of extra work from an index before the cell is requested.
    pub fn set_work(&mut self, cell: Cell, colliders: u32, tiles: u32) -> Result<()> {
        self.known(&cell)?;
        self.budget().check_work(&cell, colliders, tiles)?;
        if self.is_live(&cell) || self.deadlines.contains_key(&cell) {
            return Err(
                Fault::new(format!("the work for {cell} is already planned")).fix("set it before requesting the cell")
            );
        }
        self.state.work.insert(cell, (colliders, tiles));
        Ok(())
    }

    /// Keep a cell even without a nearby anchor. Each caller releases one hold. The return value
    /// is the tick on which the whole cell will be present, including previously reserved work.
    pub fn hold(&mut self, cell: Cell) -> Result<Tick> {
        self.known(&cell)?;
        let count = self
            .state
            .held
            .get(&cell)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .ok_or_else(|| Fault::new(format!("too many holds on {cell}")).fix("release a previous hold"))?;
        let at = match self.arrival(&cell) {
            Some(at) => at,
            None => self.book(self.tick(), cell.clone(), true)?,
        };
        self.state.held.insert(cell, count);
        Ok(at)
    }

    /// Drop one hold. The current arrival, if any, still finishes on its promised tick.
    pub fn release(&mut self, cell: &Cell) -> Result<()> {
        let Some(count) = self.state.held.get_mut(cell) else {
            return Err(Fault::new(format!("there is no hold on {cell}")).fix("release each hold only once"));
        };
        *count -= 1;
        if *count == 0 {
            self.state.held.remove(cell);
        }
        Ok(())
    }

    pub(super) fn book(&mut self, tick: Tick, cell: Cell, arriving: bool) -> Result<Tick> {
        let mut first = tick;
        if arriving {
            first = later(tick, u64::from(self.index.settings.ahead))?;
            if let Some(done) = self.state.tick.filter(|done| *done >= first) {
                first = later(done, 1)?;
            }
            if let Some(leaving) = self.finish(&cell, false) {
                first = first.max(later(leaving, 1)?);
            }
        }
        let ids = self.members(&cell);
        self.schedule(tick, first, cell, arriving, ids, Budget::ZERO)
    }

    pub(super) fn schedule(
        &mut self,
        requested: Tick,
        first: Tick,
        cell: Cell,
        arriving: bool,
        ids: Vec<Entity>,
        done: Budget,
    ) -> Result<Tick> {
        let source = &self.index.sources[&cell];
        let (colliders, tiles) = self.state.work.get(&cell).copied().unwrap_or((source.colliders, 0));
        self.budget().check_work(&cell, colliders, tiles)?;
        // When the caller requests the indexed colliders, each one goes in
        // with the entity that uses it. A different amount denotes independent
        // work supplied by the caller, with its own index and batches.
        let indexed = self.state.work.contains_key(&cell) && colliders == source.colliders;
        // The common case has every entity in file order. A moved entity
        // still gets its flag from its original file, even after a reload.
        let reordered: Vec<bool>;
        let solid = if !indexed {
            &[][..]
        } else if ids == source.ids {
            &source.solid[..]
        } else {
            reordered = ids
                .iter()
                .map(|&id| {
                    let (home, at) = self.index.source(id);
                    home.solid[at]
                })
                .collect();
            &reordered
        };
        let total = Budget {
            entities: ids.len() as u32,
            colliders: if indexed {
                solid.iter().filter(|&&s| s).count() as u32
            } else {
                colliders.saturating_sub(done.colliders)
            },
            tiles: tiles.saturating_sub(done.tiles),
        };
        let limit = self.index.settings.budget;
        let mut remaining = total;
        let mut at = first;
        let mut plan = Vec::new();
        loop {
            let mut room = limit;
            for batch in self.state.future.get(&at.0).into_iter().flatten() {
                room = room.less(batch.count);
            }
            // The first batch collects the entire worker result. Starting
            // entities without room for even one tile would make all the
            // ground around a new anchor due at once.
            if arriving && plan.is_empty() && done == Budget::ZERO && total.tiles > 0 && room.tiles == 0 {
                at = later(at, 1)?;
                continue;
            }
            let mut count = remaining.portion(room);
            if indexed && remaining.colliders > 0 {
                let start = (total.entities - remaining.entities) as usize;
                let mut used = 0;
                for (i, &has_collider) in solid[start..start + count.entities as usize].iter().enumerate() {
                    if has_collider {
                        if used == room.colliders {
                            count.entities = i as u32;
                            break;
                        }
                        used += 1;
                    }
                }
                count.colliders = used;
            }
            if count != Budget::ZERO || remaining == Budget::ZERO {
                let mut from = total.less(remaining);
                let start = from.entities as usize;
                let members = Run::of(ids[start..start + count.entities as usize].iter().copied());
                from.entities = from.entities.checked_add(done.entities).ok_or_else(super::changes::damaged)?;
                from.colliders += done.colliders;
                from.tiles += done.tiles;
                remaining = remaining.less(count);
                let last = remaining == Budget::ZERO;
                plan.push(Batch { tick: at, cell: cell.clone(), arriving, from, count, last, members });
                if last {
                    break;
                }
            }
            at = later(at, 1)?;
        }
        if arriving {
            self.launch(cell.clone(), ids, requested, plan[0].tick);
        }
        for batch in plan {
            let batches = self.state.future.entry(batch.tick.0).or_default();
            let place = batches.partition_point(|b| b.cell < cell);
            batches.insert(place, batch);
        }
        self.deadlines.entry(cell.clone()).or_default()[usize::from(arriving)] = Some(at);
        Ok(at)
    }
}
