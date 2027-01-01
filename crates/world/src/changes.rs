//! What may have changed since somebody looked. It is no part of the state: saves, hashes and the network know nothing of it.
use std::sync::atomic::{AtomicU64, Ordering};

/// Every change has a number, and each word of 64 places knows that of its last one.
pub(crate) struct Stamps {
    /// Who has the same line has the same past, up to the smaller one of the two counts.
    line: u64,
    count: u64,
    /// Another one has the same line and count, or nothing has changed yet. So the next change begins a new line.
    shared: bool,
    /// The count when somebody asked last. Until then a word gathers its places, and then it begins anew.
    asked: AtomicU64,
    words: Vec<Word>,
}

/// The places that have changed after the change `from`, up to the change `at`.
#[derive(Clone, Copy, Default)]
struct Word {
    from: u64,
    at: u64,
    bits: u64,
}

impl Default for Stamps {
    fn default() -> Self {
        Self::new()
    }
}
impl Clone for Stamps {
    fn clone(&self) -> Self {
        let asked = AtomicU64::new(self.asked.load(Ordering::Relaxed));
        Self { asked, words: self.words.clone(), shared: true, ..*self }
    }
}

/// Where the versions of a line begin. They are only compared, so their order does not matter. The multiples of this
/// number lie so far apart that no line counts into those of another.
fn begin() -> u64 {
    static LINES: AtomicU64 = AtomicU64::new(1);
    LINES.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl Stamps {
    /// For a copy that is not the same in everything: a line of its own from the beginning.
    pub fn other() -> Self {
        Self { line: begin(), ..Self::new() }
    }
    const fn new() -> Self {
        Self { line: 0, count: 0, shared: true, asked: AtomicU64::new(0), words: Vec::new() }
    }
    #[inline]
    pub fn mark(&mut self, place: usize) {
        if self.shared || place / 64 >= self.words.len() {
            self.prepare(place / 64 + 1);
        }
        self.count += 1;
        let word = &mut self.words[place / 64];
        if word.at <= *self.asked.get_mut() {
            (word.from, word.bits) = (word.at, 0);
        }
        word.at = self.count;
        word.bits |= 1 << (place % 64);
    }
    #[cold]
    fn prepare(&mut self, words: usize) {
        if std::mem::take(&mut self.shared) {
            (self.line, self.count, self.asked) = (begin(), 0, AtomicU64::new(0));
            self.words.fill(Word::default());
        }
        self.words.resize(words.max(self.words.len()), Word::default());
    }
    /// Another number after every change.
    pub fn version(&self) -> u64 {
        self.line.wrapping_add(self.count)
    }
    pub fn now(&self) -> Seen {
        Seen { line: self.line, at: self.count }
    }
    /// See [`World::changes`](crate::World::changes).
    pub fn since(&self, seen: &mut Seen) -> Option<impl Iterator<Item = (usize, u64)> + use<'_>> {
        let old = std::mem::replace(seen, self.now());
        self.asked.store(self.count, Ordering::Relaxed);
        let same = old.line == self.line && old.at <= self.count;
        let changed = move |(i, word): (usize, &Word)| {
            // Somebody else has asked since then, so the word has forgotten what this one has missed.
            let bits = if old.at < word.from { u64::MAX } else { word.bits };
            (word.at > old.at).then_some((i, bits))
        };
        same.then(|| self.words.iter().enumerate().filter_map(changed))
    }
}

/// Of a type that nobody has.
pub(crate) static NONE: Stamps = Stamps::new();

/// What one reader has seen of one type of component, or of the family. A new one has seen an empty world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    line: u64,
    at: u64,
}

impl Seen {
    /// Whether `self` has seen all that `other` has, and maybe more that came after it.
    pub fn is_after(&self, other: &Self) -> bool {
        self.line == other.line && self.at >= other.at
    }
}
