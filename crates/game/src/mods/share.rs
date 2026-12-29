//! What one mod may cost in a tick. Everything is counted and nothing is timed, so every computer decides the same.
use agentengine_mods::{Limits, pack};

/// What all mods together may cost in a tick: what they compute, and what the engine does for them. Measured together
/// by `the_lasting_cost_of_mods_below_their_limits`.
const FUEL: u64 = 8_000_000;
/// Bytes of memory. With more of it than the caches of a processor hold, each load takes much longer.
const MEMORY: usize = 8 << 20;
/// But none has less than a mod in Rust needs, which is a little more than 1 MB for its stack and what it holds.
const LEAST: usize = 24 << 16;
/// Parts of the state to look at.
const PARTS: usize = 1 << 13;
/// Bytes to read, and as many to say.
const BYTES: usize = 1 << 20;
/// Parts of the state to copy, because something in them changes or is made.
const CHANGED: usize = 1 << 12;
/// Parts by which the state may grow for good, see [`Share::store`], and what comes back in each tick.
const STORE: i64 = 4_000_000;
const FILLED: i64 = 16;
/// Entities to add and remove.
const MOVED: usize = 256;
/// Requests.
const ACTS: usize = 256;
/// Questions to answer.
const QUESTIONS: usize = 1024;
/// Values and keys in all that they say.
const VALUES: usize = 1 << 14;
/// Bytes of what they do in [`WINDOW`] ticks, as a recording has them.
const TEXT: usize = 2 << 20;
pub(super) const WINDOW: u64 = 64;
/// A list of rights that is longer than this makes a request count for more than one, as each is compared with them.
const COMPARED: usize = 512;

// A mod can get so many values in a tick, so nobody has to count them.
const _: () = assert!(PARTS < pack::MAX_READS);

/// The part of one mod. It depends only on how many have code that is on, so none can take anything from another.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Share {
    mods: usize,
    pub parts: usize,
    pub bytes: usize,
    pub changed: usize,
    pub entities: usize,
    pub acts: usize,
    pub text: usize,
    /// A mod begins with so many parts, and what it adds to the state takes from them until it is gone. Without this one
    /// that stays below all other limits could fill the memory of a computer in minutes.
    pub store: i64,
    pub filled: i64,
    pub limits: Limits,
}

impl Share {
    pub fn of(mods: usize) -> Self {
        let mods = mods.max(1);
        let bytes = BYTES / mods;
        let limits = Limits {
            fuel: FUEL / mods as u64,
            memory: (MEMORY / mods).max(LEAST),
            // A tick and a new beginning are calls too.
            calls: QUESTIONS / mods + (pack::MAX_CALLS - QUESTIONS),
            values: VALUES / mods,
            bytes,
            answer: Limits::default().answer.min(bytes),
        };
        Self {
            mods,
            parts: PARTS / mods,
            bytes,
            changed: CHANGED / mods,
            entities: MOVED / mods,
            acts: ACTS / mods,
            text: TEXT / mods,
            store: STORE / mods as i64,
            filled: (FILLED / mods as i64).max(1),
            limits,
        }
    }

    /// Whether this one may be started again in this tick after a mistake. That takes new memory, so there is one start
    /// in a tick, and each has its turn.
    /// `turn` counts the mods with code that is on.
    pub fn may_start(&self, turn: usize, tick: u64) -> bool {
        tick % self.mods as u64 == turn as u64
    }
}

/// For how many requests one counts that is compared with so many bytes of rights.
pub(super) fn weight(rights: usize) -> usize {
    1 + rights / COMPARED
}
