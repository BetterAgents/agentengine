//! One upload budget for all views of a picture. The renderer owns the worker tickets,
//! prepared data and buffers. Only a complete buffer can replace a visible fallback.
//! Collect requests and pins from all cameras before draining to compare their priorities.
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fmt;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Kind {
    Mesh,
    Assembly,
    MultiMesh,
    Texture,
    Page,
}

/// Use a stable id for each immutable version. Different surfaces, sort variants and
/// independently loadable pages need distinct parts. Addresses must not decide ties.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Key {
    pub kind: Kind,
    pub id: u64,
    pub part: u32,
}

/// A second request after cancellation gets a fresh ticket even for the same key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Job {
    pub key: Key,
    serial: u64,
}

#[derive(Clone, Copy)]
pub struct Request {
    pub key: Key,
    pub cell: u64,
    pub door: bool,
    /// A distance rank in the same units for all views. Smaller comes first.
    pub distance: u64,
    /// Estimate until the worker reports the exact allocation in `ready`.
    pub bytes: u64,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Action {
    Evict(Key),
    /// Allocate on the first range. Publish only when `range.end == bytes`.
    Upload {
        job: Job,
        range: Range<u64>,
        bytes: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Late(Job),
    Size { key: Key, bytes: u64, limit: u64 },
    Pinned { key: Key, bytes: u64, available: u64 },
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Late(job) => write!(f, "Worker has not prepared {:?} for the exact picture", job.key),
            Self::Size { key, bytes, limit } => write!(f, "Invalid {bytes}-byte upload for {key:?} with limit {limit}"),
            Self::Pinned { key, bytes, available } => {
                write!(f, "Upload {key:?} needs {bytes} bytes, only {available} remain after pins and other uploads")
            }
        }
    }
}

impl Fault {
    pub fn fix(self) -> &'static str {
        match self {
            Self::Late(_) => "Collect this worker's result and drain again before drawing",
            Self::Size { .. } => "Submit nonempty parts that fit the resident byte limit",
            Self::Pinned { .. } => "Request fewer buffers in this picture or raise the resident byte limit",
        }
    }
}

#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes copied by this drain.
    pub uploaded: u64,
    /// Jobs still pending, including late workers.
    pub pending: usize,
    /// The first ready job held back by pins in a live picture.
    pub blocked: Option<Fault>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Bytes {
    /// Complete allocations. The hard limit covers resident plus staging.
    pub resident: u64,
    /// Full allocations for uploads in progress.
    pub staging: u64,
    /// Bytes still to copy, including unprepared jobs.
    pub queued: u64,
    /// Bytes already copied in this picture, including cancelled work.
    pub uploaded: u64,
}

impl Bytes {
    fn add(&mut self, more: Self) {
        self.resident += more.resident;
        self.staging += more.staging;
        self.queued = self.queued.saturating_add(more.queued);
        self.uploaded = self.uploaded.saturating_add(more.uploaded);
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Totals {
    pub all: Bytes,
    pub by_kind: BTreeMap<Kind, Bytes>,
    /// Charge a shared allocation once to the lowest owning cell, or None for
    /// unclaimed cache entries. Uploads use the owner at the time of the copy.
    pub by_cell: BTreeMap<Option<u64>, Bytes>,
}

impl Totals {
    fn add(&mut self, item: &Item, bytes: Bytes) {
        self.all.add(bytes);
        self.by_kind.entry(item.job.key.kind).or_default().add(bytes);
        self.by_cell.entry(item.owner()).or_default().add(bytes);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Waiting,
    Ready(u64), // offset of the next copy
    Resident,
}

struct Item {
    job: Job,
    bytes: u64,
    state: State,
    last: u64,
    // For each cell, the picture and the best priority among its cameras.
    owners: BTreeMap<u64, (u64, (bool, u64))>,
}

impl Item {
    /// The lowest cell pays for what is shared.
    fn owner(&self) -> Option<u64> {
        self.owners.keys().next().copied()
    }
}

pub struct Queue {
    items: BTreeMap<Key, Item>,
    // A drain only needs to scan the resident cache under memory pressure.
    pending: BTreeSet<Key>,
    serial: u64,
    picture: u64,
    budget: u64,
    copied: Totals,
    allocated: u64,
    limit: u64,
    margin: u64,
}

impl Queue {
    /// When an upload would exceed the limit, try to leave `margin` bytes free.
    pub fn new(limit: u64, margin: u64) -> Self {
        Self {
            items: BTreeMap::new(),
            pending: BTreeSet::new(),
            serial: 0,
            picture: 0,
            budget: 0,
            copied: Totals::default(),
            allocated: 0,
            limit,
            margin,
        }
    }

    /// Once per picture. Renew pins for all views and warmups before draining.
    pub fn begin_picture(&mut self, budget: u64) {
        self.picture += 1;
        self.budget = budget;
        self.copied = Totals::default();
    }

    /// Start a worker only for Some. A claim lasts until cell release or eviction.
    /// Requesting a resident resource also pins it for this picture.
    pub fn request(&mut self, request: Request) -> Option<Job> {
        let Request { key, cell, door, distance, bytes } = request;
        let mut start = None;
        let item = self.items.entry(key).or_insert_with(|| {
            self.serial += 1;
            let job = Job { key, serial: self.serial };
            self.pending.insert(key);
            start = Some(job);
            Item { job, bytes, state: State::Waiting, last: self.picture, owners: BTreeMap::new() }
        });
        let priority = (!door, distance);
        let (picture, best) = item.owners.entry(cell).or_insert((self.picture, priority));
        if *picture != self.picture || priority < *best {
            (*picture, *best) = (self.picture, priority);
        }
        item.last = self.picture;
        start
    }

    /// False for a stale or duplicate completion. Discard that result. On a size
    /// fault, cancel the job or submit a corrected allocation before draining.
    pub fn ready(&mut self, job: Job, bytes: u64) -> Result<bool, Fault> {
        let Some(item) = self.items.get_mut(&job.key) else { return Ok(false) };
        if item.job != job || item.state != State::Waiting {
            return Ok(false);
        }
        if bytes == 0 || bytes > self.limit {
            return Err(Fault::Size { key: job.key, bytes, limit: self.limit });
        }
        item.bytes = bytes;
        item.state = State::Ready(0);
        Ok(true)
    }

    /// Abandon a failed or superseded job for all owners. If true, discard its partial buffer.
    pub fn cancel(&mut self, job: Job) -> bool {
        let Entry::Occupied(entry) = self.items.entry(job.key) else { return false };
        let item = entry.get();
        if item.job != job || item.state == State::Resident {
            return false;
        }
        if matches!(item.state, State::Ready(1..)) {
            self.allocated -= item.bytes;
        }
        entry.remove();
        self.pending.remove(&job.key);
        true
    }

    /// Drop these worker tickets and any partial buffers. Complete buffers stay
    /// cached until pressure evicts them, including ones still visible to a view.
    #[cfg(test)]
    pub fn release(&mut self, cell: u64) -> Vec<Job> {
        let mut abandoned = Vec::new();
        for item in self.items.values_mut() {
            if item.owners.remove(&cell).is_some() && item.owners.is_empty() && item.state != State::Resident {
                abandoned.push(item.job);
            }
        }
        for &job in &abandoned {
            self.cancel(job);
        }
        abandoned
    }

    /// Protect a complete allocation through this picture, even after cell release.
    pub fn pin(&mut self, key: Key) -> bool {
        let Some(item) = self.items.get_mut(&key) else { return false };
        if item.state != State::Resident {
            return false;
        }
        item.last = self.picture;
        true
    }

    /// Call before draining to protect the old draw, then again when choosing the new one.
    #[cfg(test)]
    pub fn visible(&mut self, key: Key, fallback: Option<Key>) -> Option<Key> {
        if self.pin(key) { Some(key) } else { fallback.filter(|&old| self.pin(old)) }
    }

    pub(super) fn pending(&self, key: &Key) -> bool {
        self.pending.contains(key)
    }

    /// Free space includes evictable allocations, so eviction itself leaves it unchanged.
    fn space(&self, wanted: u128) -> (u64, Vec<(u64, Key)>) {
        let mut available = self.limit - self.allocated;
        let mut cold = Vec::new();
        if wanted > u128::from(available) {
            for (&key, item) in &self.items {
                if item.state == State::Resident && item.last != self.picture {
                    cold.push((item.last, key));
                    available += item.bytes;
                }
            }
            cold.sort_unstable_by(|a, b| b.cmp(a));
        }
        (available, cold)
    }

    /// Apply each action before accounting for it. On error the same range can be retried.
    /// An exact picture ignores the copy budget and checks all jobs before making changes.
    #[cfg(test)]
    pub fn drain<E: From<Fault>>(
        &mut self,
        exact: bool,
        mut apply: impl FnMut(Action) -> Result<(), E>,
    ) -> Result<Progress, E> {
        self.copy(exact, |action| apply(action).map(|()| None))
    }

    /// A texture can finish early after a partial warmup, and all writes have a minimum
    /// alignment. Returning None means the backend consumed exactly the requested range.
    pub fn copy<E: From<Fault>>(
        &mut self,
        exact: bool,
        mut apply: impl FnMut(Action) -> Result<Option<(u64, bool)>, E>,
    ) -> Result<Progress, E> {
        let mut progress = Progress { pending: self.pending.len(), ..Progress::default() };
        let mut left = if exact { u64::MAX } else { self.budget.saturating_sub(self.copied.all.uploaded) };
        if left == 0 || self.pending.is_empty() {
            return Ok(progress);
        }
        let mut wanted = 0;
        let mut jobs = Vec::new();
        for &key in &self.pending {
            let item = &self.items[&key];
            if item.state == State::Waiting && !exact {
                continue;
            }
            if item.state == State::Ready(0) {
                wanted += u128::from(item.bytes);
            }
            let priority = item.owners.values().map(|&(_, priority)| priority).min();
            jobs.push((priority, key));
        }
        jobs.sort_unstable();
        let (mut available, mut cold) = self.space(wanted);
        if exact {
            let mut available = available;
            for &(_, key) in &jobs {
                let item = &self.items[&key];
                match item.state {
                    State::Waiting => return Err(Fault::Late(item.job).into()),
                    State::Ready(0) => {
                        let bytes = item.bytes;
                        if bytes > available {
                            return Err(Fault::Pinned { key, bytes, available }.into());
                        }
                        available -= bytes;
                    }
                    _ => (),
                }
            }
        }
        for (_, key) in jobs {
            if left == 0 {
                break;
            }
            let Item { job, bytes, state: State::Ready(start), .. } = self.items[&key] else { continue };
            if start == 0 && bytes > available {
                progress.blocked.get_or_insert(Fault::Pinned { key, bytes, available });
                continue;
            }
            if start == 0 && bytes > self.limit - self.allocated {
                let target = (self.limit - bytes).saturating_sub(self.margin);
                while self.allocated > target
                    && let Some((_, old)) = cold.pop()
                {
                    apply(Action::Evict(old))?;
                    self.allocated -= self.items.remove(&old).unwrap().bytes;
                }
            }
            let count = (bytes - start).min(left);
            let end = start + count;
            let (count, complete) =
                apply(Action::Upload { job, range: start..end, bytes })?.unwrap_or((count, end == bytes));
            if !complete && count == 0 {
                continue;
            }
            if start == 0 {
                self.allocated += bytes;
                available -= bytes;
            }
            left -= count;
            progress.uploaded += count;
            let item = self.items.get_mut(&key).unwrap();
            item.state = if complete {
                item.last = self.picture;
                self.pending.remove(&key);
                progress.pending -= 1;
                State::Resident
            } else {
                State::Ready(start + count)
            };
            self.copied.add(item, Bytes { uploaded: count, ..Bytes::default() });
        }
        Ok(progress)
    }

    /// Withdraw just the claims no camera renewed. This also catches replacement
    /// of one resource in a cell that stays visible, without cancelling its neighbours.
    #[cfg(test)]
    pub fn retire(&mut self) -> Vec<Job> {
        self.retire_except(|_| false)
    }

    /// A complete, unchanged cell renews all claims together. Only waiting
    /// cells need individual camera priorities again.
    pub(super) fn retire_except(&mut self, keep: impl Fn(u64) -> bool) -> Vec<Job> {
        let mut cancelled = Vec::new();
        for item in self.items.values_mut() {
            item.owners.retain(|&cell, (at, _)| *at == self.picture || keep(cell));
            if !item.owners.is_empty() {
                item.last = self.picture;
            }
            if item.owners.is_empty() && item.state != State::Resident {
                cancelled.push(item.job);
            }
        }
        for &job in &cancelled {
            self.cancel(job);
        }
        cancelled
    }

    /// No job or claim changed. Protect the same allocations in one pass.
    pub(super) fn keep_resident(&mut self) {
        debug_assert!(self.pending.is_empty());
        for item in self.items.values_mut().filter(|i| !i.owners.is_empty()) {
            item.last = self.picture;
        }
    }

    pub(super) fn claimed(&self) -> impl Iterator<Item = Key> + '_ {
        self.items.values().filter(|i| i.state == State::Resident && !i.owners.is_empty()).map(|i| i.job.key)
    }

    pub(super) fn waiting(&self) -> impl Iterator<Item = u64> + '_ {
        self.pending.iter().flat_map(|key| self.items[key].owners.keys().copied())
    }

    pub fn totals(&self) -> Totals {
        let mut totals = self.copied.clone();
        // Sort them once instead of looking up the cell of each.
        let mut cells = Vec::with_capacity(self.items.len());
        for item in self.items.values() {
            let mut bytes = Bytes::default();
            match item.state {
                State::Resident => bytes.resident = item.bytes,
                State::Waiting => bytes.queued = item.bytes,
                State::Ready(offset) => {
                    bytes.queued = item.bytes - offset;
                    if offset != 0 {
                        bytes.staging = item.bytes;
                    }
                }
            }
            totals.all.add(bytes);
            totals.by_kind.entry(item.job.key.kind).or_default().add(bytes);
            cells.push((item.owner(), bytes));
        }
        cells.sort_unstable_by_key(|(cell, _)| *cell);
        for same in cells.chunk_by(|a, b| a.0 == b.0) {
            let sum = totals.by_cell.entry(same[0].0).or_default();
            same.iter().for_each(|&(_, bytes)| sum.add(bytes));
        }
        totals
    }
}

#[cfg(test)]
#[path = "residency/tests.rs"]
mod tests;
