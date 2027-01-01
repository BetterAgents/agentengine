//! What mods have done since a recording began, as text.
use super::code::{Done, Keeps};
use super::record::{self, Shares};
use agentengine_core::{Fault, Tick};
use std::collections::{BTreeMap, BTreeSet};

/// A recording has what a mod keeps so many bytes at most for each tick that has passed since the time before. A mod can
/// keep 64 KB and change them in every tick.
const KEPT_IN_A_TICK: usize = 64;
/// So many bytes at most. All of it lies in memory while the game runs.
const LONGEST: usize = 256 << 20;
/// The same in the game of a player.
const LITTLE: usize = 16 << 20;

/// Shared by the recording that runs all the time and one that somebody has started.
pub(crate) struct Log {
    ticks: Vec<(u64, String)>,
    size: usize,
    pub(super) limit: usize,
    /// Bytes of it before the last start of the recording of a player.
    marked: usize,
    /// Who has written how much since no recording ran.
    shares: Shares,
    /// When what a mod keeps was written the last time.
    written: BTreeMap<String, u64>,
    /// The mods that keep something newer than that.
    unwritten: BTreeSet<String>,
    /// The tick before which the recording that runs all the time needs nothing. It can have begun later.
    begun: u64,
    /// The tick in which somebody has started a recording.
    started: u64,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            ticks: Vec::new(),
            size: 0,
            marked: 0,
            limit: LONGEST,
            shares: Shares::default(),
            written: BTreeMap::new(),
            unwritten: BTreeSet::new(),
            begun: 0,
            started: 0,
        }
    }
}

impl Log {
    /// Add a tick. Its acts and answers are always whole. What a mod keeps comes less often the more it is, so in the
    /// middle of a playback it can be older by `n / KEPT_IN_A_TICK` ticks. No mod runs there, and it is not in the hash.
    /// The end of a recording has it exactly, and so has everything but a recording.
    pub fn note(&mut self, tick: Tick, done: Option<&Done>, kept: &Keeps) {
        for (who, _) in done.into_iter().flat_map(|done| &done.did.keeps) {
            self.unwritten.extend(done.and_then(|done| done.names.get(usize::from(*who))).cloned());
        }
        let mut keeps = Keeps::new();
        for name in &self.unwritten {
            let Some(bytes) = kept.get(name) else { continue };
            let apart = bytes.len().div_ceil(KEPT_IN_A_TICK) as u64;
            if self.written.get(name).is_none_or(|before| tick.0.saturating_sub(*before) >= apart) {
                keeps.insert(name.clone(), bytes.clone());
            }
        }
        for name in keeps.keys() {
            self.unwritten.remove(name);
            self.written.insert(name.clone(), tick.0);
        }
        let did = done.is_some_and(|done| !done.did.acts.is_empty() || !done.did.answers.is_empty());
        if did || !keeps.is_empty() {
            let text = record::tick(tick.0, done, &keeps, &mut self.shares);
            self.size += text.len();
            self.ticks.push((tick.0, text));
        }
    }
    pub fn ticks(&self) -> &[(u64, String)] {
        &self.ticks
    }
    /// The last tick broke, and nothing that is kept comes from it.
    pub fn broke(&mut self) {
        self.unwritten.clear();
    }
    /// No recording runs.
    pub fn clear(&mut self) {
        self.ticks = Vec::new();
        (self.size, self.marked, self.begun) = (0, 0, 0);
        self.shares = Shares::default();
        self.written.clear();
        self.unwritten.clear();
    }
    /// The recording that runs all the time begins here.
    pub fn begin(&mut self, tick: Tick) {
        self.begun = tick.0;
    }
    /// Whether the recording of a player needs a later start, so that there is room for what was since the last one.
    pub fn wants_start(&self) -> bool {
        self.size - self.marked > self.limit / 3
    }
    /// That recording has a new start, and has forgotten what was before this tick. `runs` as for [`make_room`](Self::make_room).
    pub fn forget(&mut self, tick: Tick, runs: bool) {
        self.begun = tick.0;
        let from = if runs { self.started.min(tick.0) } else { tick.0 };
        self.ticks.retain(|(tick, _)| *tick > from);
        self.size = self.since(from);
        self.marked = self.size;
    }
    /// For the recording of a player, which nobody has asked for.
    pub fn keep_little(&mut self) {
        self.limit = self.limit.min(LITTLE);
    }
    /// Somebody starts a recording.
    pub fn start(&mut self, tick: Tick) {
        self.started = tick.0;
    }

    pub fn is_full(&self) -> bool {
        self.size > self.limit
    }
    fn since(&self, from: u64) -> usize {
        self.ticks.iter().filter(|(tick, _)| *tick > from).map(|(_, text)| text.len()).sum()
    }
    /// Forget what no recording needs. If one has too much of its own, that which runs all the time (`always`) has to
    /// begin anew after this tick, for the first reason, and that which somebody has started (`runs`) ends for the second.
    pub fn make_room(&mut self, tick: Tick, always: bool, runs: bool) -> [Option<Fault>; 2] {
        let limit = self.limit >> 20;
        let why = format!("what the mods did needs more than {limit} MB, most of it {}", self.shares.most());
        let anew = (always && self.since(self.begun) > self.limit).then(|| {
            let cause = format!("warning: the recording that always runs now begins at tick {}: {why}", tick.0);
            Fault::new(cause).fix("let the mod write only what has changed, or every few ticks")
        });
        let ended = (runs && self.since(self.started) > self.limit).then(|| {
            Fault::new(format!("the recording ends at tick {}: {why}", tick.0))
                .fix("record a shorter time, or let the mod write only what has changed, or every few ticks")
        });
        let begun = if anew.is_some() { tick.0 } else { self.begun };
        let started = (runs && ended.is_none()).then_some(self.started);
        match started.into_iter().chain(always.then_some(begun)).min() {
            Some(from) if from < tick.0 => {
                self.ticks.retain(|(tick, _)| *tick > from);
                self.size = self.since(from);
                self.marked = self.marked.min(self.size);
            }
            _ => self.clear(),
        }
        self.begun = begun;
        [anew, ended]
    }
}
