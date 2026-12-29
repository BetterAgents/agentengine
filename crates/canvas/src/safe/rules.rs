//! What the layout rules of a font can cost. HarfRust gives up after half a million steps, but it starts anew for each
//! run and does not say how many it took, so a font can stay just below that in every word. Here the rules are read
//! once, to count how often each lookup can compare a glyph. [`Meter`] adds that up while a run is shaped.
use super::Bytes;
use harfrust as hr;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicUsize, Ordering::Relaxed},
    },
};

/// Steps to read the rules of one font.
const VISITS: usize = 2 << 20;
/// Lookups inside of lookups, as many as HarfRust follows.
const DEPTH: usize = 64;
/// What a lookup costs before it looks at a glyph.
const START: u64 = 8;
/// What it costs to apply a rule, with the messages about it.
const APPLY: u32 = 16;
/// Features that the Indic shapers also try for each syllable.
const SYLLABLES: [&[u8]; 5] = [b"blwf", b"pref", b"pstf", b"rphf", b"vatu"];

// Flags of a lookup for the glyphs that it leaves out, and the classes that belong to them.
const BASES: u16 = 2;
const LIGATURES: u16 = 4;
const MARKS: u16 = 0xff18;
const MARK: u8 = 3;

/// Of one glyph in one lookup. Every rule for it may be compared, but only one is applied.
#[derive(Clone, Copy, Default)]
struct Cost {
    tries: u32,
    apply: u32,
}
impl Cost {
    fn or(self, other: Self) -> Self {
        Self { tries: self.tries.saturating_add(other.tries), apply: self.apply.max(other.apply) }
    }
}
#[derive(Clone, Copy, Default)]
struct Weight {
    /// Comparisons at the glyph that costs most, and at one that no subtable covers.
    most: u32,
    other: u32,
    /// What this lookup, or one inside of it, leaves out.
    flags: u16,
    /// Glyphs that it can add at one place, with the lookups inside of it.
    adds: u32,
}
/// One glyph that takes the place of another. Several can do that together, up to the one that is the last.
struct Put {
    old: u16,
    new: u16,
    last: bool,
}
/// What is found while the subtables of one lookup are read.
struct Found {
    weight: Weight,
    costs: HashMap<u16, Cost>,
    puts: Vec<Put>,
    inner: Vec<u16>,
}
impl Found {
    fn add(&mut self, glyph: u16, cost: Cost) {
        let sum = self.costs.entry(glyph).or_default();
        *sum = sum.or(cost);
    }
}
struct Lookup {
    weight: Weight,
    /// By glyph, in order.
    costs: Vec<(u16, u32)>,
    /// The glyphs that it puts in the place of others, by itself.
    puts: Vec<Put>,
    /// The lookups that its rules name.
    inner: Vec<u16>,
    /// Glyphs that it can change into some that are left out, while it is still at work. In order.
    turned: Vec<u16>,
}
impl Lookup {
    fn at(&self, glyph: u16) -> u64 {
        let found = self.costs.binary_search_by_key(&glyph, |c| c.0);
        u64::from(found.map_or(self.weight.other, |i| self.costs[i].1))
    }
}

#[derive(Default)]
pub(super) struct Rules {
    /// Of GSUB and of GPOS.
    tables: [Vec<Lookup>; 2],
    /// Of each glyph. Empty if the font does not say.
    classes: Vec<u8>,
    /// Steps to make a plan for one script.
    pub plan: i64,
    /// Comparisons for each syllable outside of the lookups.
    pub syllable: i64,
    /// The most that all lookups together compare for one glyph.
    pub total: i64,
    /// The total does not hold for every run: glyphs can be left out or added.
    pub open: bool,
}
impl Rules {
    /// `None` if the rules run in a circle, or are too many to be read.
    pub fn read(gsub: &[u8], gpos: &[u8], gdef: &[u8]) -> Option<Self> {
        let mut out = Self::default();
        let mut visits = VISITS;
        let gdef = Bytes(gdef);
        let classes = match gdef.u16(4) {
            0 => HashMap::new(),
            at => class_def(gdef, at, &mut visits)?,
        };
        if let Some(&last) = classes.keys().max() {
            out.classes = vec![0; usize::from(last) + 1];
            classes.iter().for_each(|(&glyph, &class)| out.classes[usize::from(glyph)] = class.min(255) as u8);
        }
        for (table, data) in [gsub, gpos].into_iter().enumerate() {
            let data = Bytes(data);
            let (features, list) = (data.u16(6), data.u16(8));
            let count = if list == 0 { 0 } else { data.u16(list) };
            let mut reader = Reader {
                data,
                substitutes: table == 0,
                list,
                visits,
                busy: vec![false; count],
                done: (0..count).map(|_| None).collect(),
            };
            for index in 0..count {
                reader.lookup(index, 0)?;
            }
            visits = reader.visits;
            let mut lookups: Vec<Lookup> = reader.done.into_iter().flatten().collect();
            for index in 0..count {
                lookups[index].turned = turned(&lookups, index, &out.classes, &mut visits)?;
            }
            out.tables[table] = lookups;
            let mut seen = HashSet::new();
            let mut used = vec![false; count];
            for i in 0..if features == 0 { 0 } else { data.u16(features) } {
                let record = features + 2 + i * 6;
                let tag = data.0.get(record..record + 4).unwrap_or_default();
                let at = features + data.u16(record + 4);
                for j in 0..data.u16(at + 2) {
                    visits = visits.checked_sub(8)?;
                    out.plan += 1;
                    let index = data.u16(at + 4 + j * 2);
                    if index < count && seen.insert((tag, index)) {
                        used[index] = true;
                        out.total = out.total.saturating_add(out.lookup_cost(table, index));
                        if table == 0 && SYLLABLES.contains(&tag) {
                            out.syllable = out.syllable.saturating_add(out.lookup_cost(table, index));
                        }
                    }
                }
            }
            // A font can also name lookups for some of its variations only.
            for index in (0..count).filter(|&i| !used[i]) {
                out.total = out.total.saturating_add(out.lookup_cost(table, index));
            }
        }
        out.open = out.tables.iter().flatten().any(|l| l.weight.flags != 0 || l.weight.adds > 0);
        Some(out)
    }
    fn lookup_cost(&self, table: usize, index: usize) -> i64 {
        self.tables[table].get(index).map_or(0, |l| i64::from(l.weight.most) + START as i64)
    }
    /// Comparisons of one pass over the glyphs. `silent` is the longest row of characters that a rule may leave out in
    /// any font.
    fn pass(&self, table: usize, index: usize, glyphs: &[hr::GlyphInfo], silent: usize) -> u64 {
        let Some(lookup) = self.tables[table].get(index) else { return START };
        let weight = lookup.weight;
        // It starts at every glyph that it does not leave out, and passes over the others between them.
        let adds = weight.adds as usize;
        let (mut tries, mut now, mut row) = (0u64, 0, silent);
        for glyph in glyphs.iter().map(|g| g.glyph_id as u16) {
            let left_out = is_left_out(&self.classes, weight.flags, glyph);
            if !left_out {
                tries += 1 + lookup.at(glyph);
            }
            now = match left_out {
                true => now + 1,
                false if lookup.turned.binary_search(&glyph).is_ok() => now + 1 + adds,
                false => 0,
            };
            row = row.max(now);
        }
        if weight.flags != 0 {
            // The rules at both ends of a row can make it longer.
            row += adds * 2;
        }
        // Without classes HarfRust finds out by itself what is a mark, but every other glyph can be a base.
        if self.classes.is_empty() && weight.flags & (BASES | LIGATURES) != 0 {
            row = glyphs.len();
        }
        // To step over a glyph costs a fraction of a comparison.
        START.saturating_add(tries).saturating_add(tries.saturating_mul(row as u64) / 8)
    }
}

/// Whether a lookup with these flags passes over a glyph.
fn is_left_out(classes: &[u8], flags: u16, glyph: u16) -> bool {
    match classes.get(usize::from(glyph)).copied() {
        Some(1) => flags & BASES != 0,
        Some(2) => flags & LIGATURES != 0,
        Some(MARK) => flags & MARKS != 0,
        _ => false,
    }
}

/// The glyphs that the lookups inside of one can change into some that it leaves out, in one step or in several.
fn turned(lookups: &[Lookup], index: usize, classes: &[u8], visits: &mut usize) -> Option<Vec<u16>> {
    let outer = &lookups[index];
    if outer.weight.flags == 0 || outer.inner.is_empty() {
        return Some(Vec::new());
    }
    let mut inner = outer.inner.clone();
    let mut seen: HashSet<u16> = inner.iter().copied().collect();
    let mut used = Vec::new();
    while let Some(lookup) = inner.pop().and_then(|i| lookups.get(usize::from(i))) {
        *visits = visits.checked_sub(1 + lookup.inner.len())?;
        inner.extend(lookup.inner.iter().copied().filter(|&i| seen.insert(i)));
        used.push(lookup);
    }
    let mut out = HashSet::new();
    loop {
        let before = out.len();
        for lookup in &used {
            *visits = visits.checked_sub(1 + lookup.puts.len())?;
            let mut all = true;
            for put in &lookup.puts {
                all &= out.contains(&put.new) || is_left_out(classes, outer.weight.flags, put.new);
                if put.last && std::mem::replace(&mut all, true) {
                    out.insert(put.old);
                }
            }
        }
        if out.len() == before {
            break;
        }
    }
    let mut out: Vec<_> = out.into_iter().collect();
    out.sort_unstable();
    Some(out)
}

/// Counts down while HarfRust reports what it does, and lets it skip the rest at zero.
pub(super) struct Meter {
    pub rules: Arc<Rules>,
    left: AtomicI64,
    silent: AtomicUsize,
    table: AtomicUsize,
}
impl Meter {
    pub fn new(rules: Arc<Rules>) -> Self {
        Self { rules, left: AtomicI64::new(0), silent: AtomicUsize::new(0), table: AtomicUsize::new(0) }
    }
    pub fn start(&self, left: i64, silent: usize) {
        self.left.store(left, Relaxed);
        self.silent.store(silent, Relaxed);
    }
    pub fn left(&self) -> i64 {
        self.left.load(Relaxed)
    }
    /// Whether HarfRust may do what this message announces.
    pub fn allows(&self, buffer: &hr::Buffer, message: &str) -> bool {
        if self.left() < 0 {
            return false;
        }
        let cost = if let Some(rest) = message.strip_prefix("start lookup ") {
            // A message that cannot be read ends the run, so that nothing goes on uncounted.
            rest.split(' ').next().and_then(|n| n.parse().ok()).map_or(u64::MAX, |index| {
                self.rules.pass(self.table.load(Relaxed), index, buffer.glyph_infos(), self.silent.load(Relaxed))
            })
        } else {
            if message.starts_with("start table G") {
                self.table.store(usize::from(message.starts_with("start table GPOS")), Relaxed);
            }
            0
        };
        let left = self.left().saturating_sub_unsigned(cost);
        self.left.store(left, Relaxed);
        left >= 0
    }
}

struct Reader<'a> {
    data: Bytes<'a>,
    substitutes: bool,
    /// Where the list of lookups starts.
    list: usize,
    visits: usize,
    busy: Vec<bool>,
    done: Vec<Option<Lookup>>,
}
impl Reader<'_> {
    fn visit(&mut self, count: usize) -> Option<()> {
        self.visits = self.visits.checked_sub(count)?;
        Some(())
    }
    fn lookup(&mut self, index: usize, depth: usize) -> Option<Weight> {
        match self.done.get(index) {
            None => return Some(Weight::default()),
            Some(Some(lookup)) => return Some(lookup.weight),
            Some(None) if self.busy[index] || depth > DEPTH => return None,
            Some(None) => self.busy[index] = true,
        }
        let at = self.list + self.data.u16(self.list + 2 + index * 2);
        let (kind, parts) = (self.data.u16(at), self.data.u16(at + 4));
        let flags = self.data.u16(at + 2) as u16 & (BASES | LIGATURES | MARKS);
        let weight = Weight { flags, other: parts as u32 / 8, adds: 0, most: 0 };
        let mut found = Found { weight, costs: HashMap::new(), puts: Vec::new(), inner: Vec::new() };
        for part in 0..parts {
            self.visit(8)?;
            let mut sub = at + self.data.u16(at + 6 + part * 2);
            let mut kind = kind;
            if kind == if self.substitutes { 7 } else { 9 } {
                kind = self.data.u16(sub + 2);
                sub += self.data.u32(sub + 4);
            }
            self.subtable(kind, sub, &mut found, depth)?;
        }
        let Found { mut weight, costs, puts, inner } = found;
        let sum =
            |(glyph, cost): (u16, Cost)| (glyph, cost.tries.saturating_add(cost.apply).saturating_add(weight.other));
        let mut costs: Vec<_> = costs.into_iter().map(sum).collect();
        costs.sort_unstable();
        weight.most = costs.iter().map(|c| c.1).max().unwrap_or(weight.other);
        self.done[index] = Some(Lookup { weight, costs, puts, inner, turned: Vec::new() });
        Some(weight)
    }
    fn subtable(&mut self, kind: usize, at: usize, found: &mut Found, depth: usize) -> Option<()> {
        let data = self.data;
        let format = data.u16(at);
        let chained = match (self.substitutes, kind) {
            (true, 5) | (false, 7) => Some(false),
            (true, 6) | (false, 8) => Some(true),
            _ => None,
        };
        match (chained, format) {
            (Some(chained), 1 | 2) => {
                let classes = match (format, chained) {
                    (1, _) => None,
                    (_, false) => Some(class_def(data, at + data.u16(at + 4), &mut self.visits)?),
                    (_, true) => Some(class_def(data, at + data.u16(at + 6), &mut self.visits)?),
                };
                let sets = at
                    + if format == 1 {
                        4
                    } else if chained {
                        10
                    } else {
                        6
                    };
                let mut known = HashMap::new();
                for (glyph, nth) in self.coverage(at + data.u16(at + 2))? {
                    let set = classes.as_ref().map_or(nth, |c| c.get(&glyph).copied().unwrap_or(0).into());
                    let mut cost = Cost::default();
                    if set < data.u16(sets) {
                        cost = match known.get(&set) {
                            Some(&cost) => cost,
                            None => self.set(at, data.u16(sets + 2 + set * 2), chained, found, depth)?,
                        };
                        known.insert(set, cost);
                    }
                    found.add(glyph, cost.or(Cost { tries: 1, apply: 0 }));
                }
            }
            (Some(chained), 3) => {
                let cost = self.rule(at + 2, chained, 0, found, depth)?;
                let first = if chained { at + 6 + data.u16(at + 2) * 2 } else { at + 6 };
                for (glyph, _) in self.coverage(at + data.u16(first))? {
                    found.add(glyph, cost);
                }
            }
            _ => {
                // To place a mark, the glyphs before it are searched for its letter.
                if !self.substitutes && matches!(kind, 4 | 5) {
                    found.weight.flags |= MARKS;
                }
                let before = data.u16(at + 4);
                let after = data.u16(at + 6 + before * 2);
                for (glyph, nth) in self.coverage(at + data.u16(at + 2))? {
                    let list = at + data.u16(at + 6 + nth * 2);
                    let mut put = |new: usize, last| found.puts.push(Put { old: glyph, new: new as u16, last });
                    let tries = match (self.substitutes, kind) {
                        (true, 1) => {
                            let new = data.u16(at + if format == 1 { 4 } else { 6 + nth * 2 });
                            put(if format == 1 { usize::from(glyph) + new } else { new }, true);
                            1
                        }
                        (true, 2 | 3) => {
                            let count = data.u16(list);
                            self.visit(count)?;
                            (0..count).for_each(|i| put(data.u16(list + 2 + i * 2), kind == 3 || i + 1 == count));
                            if kind == 2 {
                                found.weight.adds = found.weight.adds.max((count as u32).saturating_sub(1));
                            }
                            1 + count
                        }
                        (true, 4) => {
                            let count = data.u16(list);
                            self.visit(count)?;
                            let ligatures = (0..count).map(|i| list + data.u16(list + 2 + i * 2));
                            ligatures
                                .map(|at| {
                                    put(data.u16(at), true);
                                    1 + data.u16(at + 2) / 4
                                })
                                .sum::<usize>()
                                + 1
                        }
                        (true, 8) => {
                            put(data.u16(at + 10 + (before + after) * 2 + nth * 2), true);
                            1 + (before + after) / 4
                        }
                        _ => 2,
                    };
                    found.add(glyph, Cost { tries: tries as u32, apply: APPLY });
                }
            }
        }
        Some(())
    }
    /// All rules that start at one glyph.
    fn set(&mut self, at: usize, offset: usize, chained: bool, found: &mut Found, depth: usize) -> Option<Cost> {
        if offset == 0 {
            return Some(Cost::default());
        }
        let set = at + offset;
        (0..self.data.u16(set)).try_fold(Cost::default(), |sum, i| {
            let rule = set + self.data.u16(set + 2 + i * 2);
            Some(sum.or(self.rule(rule, chained, 1, found, depth)?))
        })
    }
    /// The glyphs that one rule compares, and all that the lookups inside of it do. A rule that leaves out its first
    /// `known` glyphs is a part of a set.
    fn rule(&mut self, at: usize, chained: bool, known: usize, found: &mut Found, depth: usize) -> Option<Cost> {
        let data = self.data;
        let (count, records, end) = if chained {
            let before = data.u16(at);
            let input = at + 2 + before * 2;
            let after = input + 2 + data.u16(input).saturating_sub(known) * 2;
            let end = after + 2 + data.u16(after) * 2;
            (before + data.u16(input) + data.u16(after), data.u16(end), end + 2)
        } else {
            let count = data.u16(at);
            (count, data.u16(at + 2), at + 4 + count.saturating_sub(known) * 2)
        };
        self.visit(1 + records)?;
        let mut cost = Cost { tries: 2 + count as u32 / 4, apply: APPLY };
        let mut adds = 0u32;
        for i in 0..records {
            let index = data.u16(end + 2 + i * 4);
            let inner = self.lookup(index, depth + 1)?;
            cost.apply = cost.apply.saturating_add(inner.most).saturating_add(APPLY);
            found.weight.flags |= inner.flags;
            found.inner.push(index as u16);
            adds = adds.saturating_add(inner.adds);
        }
        found.weight.adds = found.weight.adds.max(adds);
        Some(cost)
    }
    /// The glyphs of a coverage table, with their places in it.
    fn coverage(&mut self, at: usize) -> Option<Vec<(u16, usize)>> {
        let data = self.data;
        let mut out = Vec::new();
        for i in 0..data.u16(at + 2) {
            match data.u16(at) {
                1 => out.push((data.u16(at + 4 + i * 2) as u16, i)),
                2 => {
                    let range = at + 4 + i * 6;
                    let (first, last, nth) = (data.u16(range), data.u16(range + 2), data.u16(range + 4));
                    self.visit((last + 1).saturating_sub(first) * 4)?;
                    out.extend((first..=last).map(|g| (g as u16, nth + g - first)));
                }
                _ => {}
            }
            self.visit(4)?;
        }
        Some(out)
    }
}

/// The classes of a class definition table. A glyph that is not there has class 0.
fn class_def(data: Bytes, at: usize, visits: &mut usize) -> Option<HashMap<u16, u16>> {
    let mut out = HashMap::new();
    match data.u16(at) {
        1 => {
            let first = data.u16(at + 2);
            let count = data.u16(at + 4);
            *visits = visits.checked_sub(count * 4)?;
            out.extend((0..count).map(|i| ((first + i) as u16, data.u16(at + 6 + i * 2) as u16)));
        }
        2 => {
            for i in 0..data.u16(at + 2) {
                let range = at + 4 + i * 6;
                let (first, last) = (data.u16(range), data.u16(range + 2));
                *visits = visits.checked_sub(1 + (last + 1).saturating_sub(first) * 4)?;
                out.extend((first..=last).map(|g| (g as u16, data.u16(range + 4) as u16)));
            }
        }
        _ => {}
    }
    Some(out)
}
