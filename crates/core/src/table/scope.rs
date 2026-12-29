//! An immutable set of table versions selected for the duration of a callback.
use super::{Fault, Reload, Result};
use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

type Value = dyn Any + Send + Sync;
type Key = usize;

fn key<T: ?Sized>(table: &T) -> Key {
    std::ptr::from_ref(table).cast::<()>() as usize
}

/// A checked set shared by a game and its copies. Entries are identified by the addresses
/// of their static tables, never by the thread, by file name or by a table's value type.
#[derive(Clone, Default)]
pub struct Scope(Arc<Snapshot>);

#[derive(Clone, Default)]
struct Snapshot {
    versions: BTreeMap<Key, Arc<Version>>,
    /// Set only while parsing. A dispatched job must report reads to the same parser.
    reading: Option<Arc<AtomicBool>>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Whether any thread has ever selected a set. Without one, a read costs no look at the thread-local. Relaxed is enough:
/// a thread sees its own store, and a job that carries a set enters it itself.
static USED: AtomicBool = AtomicBool::new(false);

/// Restore the calling game's tables on return or panic. Do not move it to another thread.
#[must_use]
pub struct Entered {
    previous: Option<Option<Scope>>,
    local: PhantomData<Rc<()>>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        if let Some(previous) = self.previous.take() {
            drop(ACTIVE.replace(previous));
        }
    }
}

impl Scope {
    /// Parsing, including defaults, must depend only on the table's own text. Reading
    /// another table here is a fault. Use validation rules for cross-table references.
    /// All rules, including those of unchanged tables, see the complete candidate.
    pub fn build(tables: &[(&'static dyn Reload, &str)]) -> Result<Self, Vec<Fault>> {
        let mut candidate = Self::default();
        for &(table, text) in tables {
            Self::parse(table.path(), || table.stage(text, &mut candidate))?;
        }
        let _selected = Self::enter(Some(&candidate));
        let mut faults = Vec::new();
        for &(table, text) in tables {
            faults.extend(table.validate(text, &candidate));
        }
        if faults.is_empty() { Ok(candidate) } else { Err(faults) }
    }

    // A custom Reload can read a table before calling stage. Guard that call too,
    // and check the same flag inside the parser before caching any parsed value.
    fn parse<T>(path: &str, read: impl FnOnce() -> Result<T, Vec<Fault>>) -> Result<T, Vec<Fault>> {
        let isolated = Self::current()
            .filter(|scope| scope.0.reading.is_some())
            .unwrap_or_else(|| Self(Arc::new(Snapshot { reading: Some(Arc::default()), ..Snapshot::default() })));
        let _entered = Self::enter(Some(&isolated));
        let result = read();
        if isolated.0.reading.as_ref().is_some_and(|seen| seen.load(Ordering::Acquire)) {
            return Err(vec![
                Fault::new("a table was read while parsing a table")
                    .at(path, 0)
                    .fix("use a fixed default and check other tables in Table::checked or Reload::validate"),
            ]);
        }
        result
    }

    /// Carry the caller's selection to a worker. A worker may itself dispatch more work.
    pub(crate) fn current() -> Option<Self> {
        ACTIVE.with_borrow(Clone::clone)
    }

    /// Select a snapshot for a call, or select the game's ordinary tables with `None`.
    pub fn enter(scope: Option<&Self>) -> Entered {
        if scope.is_some() {
            USED.store(true, Ordering::Relaxed);
        }
        // A final global read can also happen during thread-local teardown.
        let previous = ACTIVE
            .try_with(|active| {
                let mut active = active.borrow_mut();
                match (active.as_ref(), scope) {
                    (None, None) => None,
                    (Some(a), Some(b)) if Arc::ptr_eq(&a.0, &b.0) => None,
                    _ => Some(std::mem::replace(&mut *active, scope.cloned())),
                }
            })
            .ok()
            .flatten();
        Entered { previous, local: PhantomData }
    }

    /// Look up a table for `get` or dereference. Only requests for a permanent reference
    /// retain a version beyond the lifetime of the last scope that uses it.
    #[inline]
    pub fn get<T: 'static>(table: &impl Sized) -> Option<&'static T> {
        if USED.load(Ordering::Relaxed) { Self::selected(table) } else { None }
    }

    #[cold]
    #[inline(never)]
    fn selected<T: 'static>(table: &impl Sized) -> Option<&'static T> {
        ACTIVE
            .try_with(|active| {
                let active = active.borrow();
                let snapshot = &active.as_ref()?.0;
                if let Some(seen) = &snapshot.reading {
                    seen.store(true, Ordering::Release);
                    return None;
                }
                let version = snapshot.versions.get(&key(table))?;
                version.permanent().downcast_ref()
            })
            .ok()
            .flatten()
    }

    /// Look at a candidate without making a permanent reference.
    pub fn value<T: 'static>(&self, table: &impl Sized) -> Option<&T> {
        self.0.versions.get(&key(table))?.value.downcast_ref()
    }

    /// Insert a parsed table. A repeat of the same input shares its original value.
    pub fn stage<T: Send + Sync + 'static>(
        &mut self,
        table: &'static impl Reload,
        text: &str,
        parse: impl FnOnce() -> Result<T, Vec<Fault>>,
    ) -> Result<(), Vec<Fault>> {
        let key = key(table);
        let version = Version::for_text(key, table.path(), text, || Ok(Box::new(Self::parse(table.path(), parse)?)))?;
        Arc::make_mut(&mut self.0).versions.insert(key, version);
        Ok(())
    }

    /// Whether every registered table has the same contents.
    pub fn same(&self, other: &Self) -> bool {
        let (this, other) = (&self.0.versions, &other.0.versions);
        this.len() == other.len()
            && this.iter().all(|(key, value)| other.get(key).is_some_and(|old| Arc::ptr_eq(old, value)))
    }
}

// A table's &'static contract lets callers hold a reference past reload, even from
// inside a validation rule. Never free a value once observed that way. Bound the
// history at admission, so using an accepted scope (including a replay) cannot fail.
const VERSIONS: usize = 1024;
const TEXT: usize = 64 << 20;

struct Version {
    text: Arc<str>,
    value: Box<Value>,
    pinned: OnceLock<&'static Value>,
}

type History = BTreeMap<Arc<str>, Weak<Version>>;
static HISTORIES: Mutex<BTreeMap<Key, History>> = Mutex::new(BTreeMap::new());

impl Version {
    fn permanent(self: &Arc<Self>) -> &'static Value {
        *self.pinned.get_or_init(|| {
            let kept: &'static Arc<Self> = Box::leak(Box::new(self.clone()));
            kept.value.as_ref()
        })
    }

    fn for_text(
        key: Key,
        path: &str,
        text: &str,
        parse: impl FnOnce() -> Result<Box<Value>, Vec<Fault>>,
    ) -> Result<Arc<Self>, Vec<Fault>> {
        let histories = || HISTORIES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = histories().get(&key).and_then(|history| history.get(text)).and_then(Weak::upgrade) {
            return Ok(old);
        }
        // A reader may itself read a table. Never call user code while holding the lock.
        let value = parse()?;
        let mut histories = histories();
        let history = histories.entry(key).or_default();
        if let Some(old) = history.get(text).and_then(Weak::upgrade) {
            return Ok(old);
        }
        history.retain(|_, version| version.strong_count() != 0);
        let used = history.keys().map(|input| input.len()).sum::<usize>();
        if history.len() >= VERSIONS || text.len() > TEXT - used {
            return Err(vec![
                Fault::new("too many retained versions of this table")
                    .at(path, 0)
                    .fix("restart the game to free old references before applying another edit"),
            ]);
        }
        let next = Arc::new(Self { text: text.into(), value, pinned: OnceLock::new() });
        history.insert(next.text.clone(), Arc::downgrade(&next));
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Table;

    #[test]
    fn whole_sets_are_checked_in_both_directions_and_scopes_nest() {
        static MATERIALS: Table<Vec<String>> = Table::new("materials.json", r#"["iron"]"#);
        static TOOL: Table<String> = Table::new("tool.json", r#""iron""#).checked(|name, problems| {
            problems.known("tool", name, MATERIALS.get().contains(name));
        });
        let make = |name, list| Scope::build(&[(&TOOL, name), (&MATERIALS, list)]);
        let one = make(r#""tin""#, r#"["iron","tin"]"#).unwrap();
        let two = make(r#""lead""#, r#"["lead"]"#).unwrap();
        assert!(make(r#""tin""#, r#"["iron"]"#).is_err());
        assert_eq!(TOOL.get(), "iron");
        {
            let _selected = Scope::enter(Some(&one));
            let held = TOOL.get();
            assert_eq!(held, "tin");
            assert!(make(r#""tin""#, r#"["lead"]"#).is_err());
            {
                let _inner = Scope::enter(Some(&two));
                assert_eq!(TOOL.get(), "lead");
                assert_eq!(held, "tin");
                let _plain = Scope::enter(None);
                assert_eq!(TOOL.get(), "iron");
            }
            assert_eq!(TOOL.get(), "tin");
            let inner = std::panic::AssertUnwindSafe(|| {
                let _inner = Scope::enter(Some(&two));
                assert_eq!(TOOL.get(), "lead");
                panic!("abort an inner step");
            });
            assert!(std::panic::catch_unwind(inner).is_err());
            assert_eq!(TOOL.get(), "tin");
            let copy = two.clone();
            std::thread::spawn(move || {
                assert_eq!(TOOL.get(), "iron");
                let _active = Scope::enter(Some(&copy));
                assert_eq!(TOOL.get(), "lead");
            })
            .join()
            .unwrap();
            assert_eq!(TOOL.get(), "tin");
        }
        assert_eq!(TOOL.get(), "iron");
    }

    #[test]
    fn a_table_read_before_any_scope_still_shows_the_value_of_one() {
        static RATE: Table<u32> = Table::new("early.json", "1");
        let before = RATE.get();
        let scope = Scope::build(&[(&RATE, "2")]).unwrap();
        {
            let _selected = Scope::enter(Some(&scope));
            assert_eq!(*RATE.get(), 2);
        }
        assert!(std::ptr::eq(RATE.get(), before));
    }

    #[test]
    fn the_first_global_read_never_keeps_a_callers_selection() {
        static BASE: Table<u32> = Table::new("base.json", "1");
        fn default_rate() -> u32 {
            *BASE.get()
        }
        #[derive(serde::Deserialize)]
        struct Input {
            #[serde(default = "default_rate")]
            rate: u32,
        }
        static OUTSIDE: Table<Input> = Table::new("outside.json", "{}");
        static ON_WORKER: Table<Input> = Table::new("worker.json", "{}");
        let selected = Scope::build(&[(&BASE, "3")]).unwrap();
        {
            let _entered = Scope::enter(Some(&selected));
            let rate = OUTSIDE.get().rate;
            let worker = crate::jobs::Pending::apart(|| (ON_WORKER.get().rate, *BASE.get())).collect().unwrap();
            assert_eq!((rate, worker, *BASE.get()), (1, (1, 3), 3));
        }
        assert_eq!((OUTSIDE.get().rate, ON_WORKER.get().rate, *BASE.get()), (1, 1, 1));
        {
            let _entered = Scope::enter(Some(&selected));
            OUTSIDE.replace("{}").unwrap();
            ON_WORKER.replace("{}").unwrap();
            assert_eq!(*BASE.get(), 3);
        }
        assert_eq!((OUTSIDE.get().rate, ON_WORKER.get().rate, *BASE.get()), (1, 1, 1));
    }

    #[test]
    fn defaults_cannot_capture_tables_from_the_caller_or_a_worker() {
        static BASE: Table<u32> = Table::new("base.json", "1");
        fn local() -> u32 {
            *BASE.get()
        }
        fn worker() -> u32 {
            crate::jobs::Pending::apart(|| *BASE.get()).collect().unwrap()
        }
        #[derive(serde::Deserialize)]
        struct Input {
            #[serde(default = "local")]
            local: u32,
            #[serde(default = "worker")]
            worker: u32,
        }
        static INPUT: Table<Input> = Table::new("input.json", r#"{"local":1,"worker":1}"#);
        for outer in ["3", "5"] {
            let caller = Scope::build(&[(&BASE, outer)]).unwrap();
            let _selected = Scope::enter(Some(&caller));
            for json in ["{}", r#"{"local":4}"#, r#"{"worker":4}"#] {
                let faults = Scope::build(&[(&BASE, "7"), (&INPUT, json)]).err().unwrap();
                assert_eq!(faults[0].file, "input.json");
                assert!(faults[0].fix.contains("checked"));
                assert_eq!(*BASE.get(), outer.parse::<u32>().unwrap());
            }
            let good = Scope::build(&[(&INPUT, r#"{"local":2,"worker":4}"#), (&BASE, "7")]).unwrap();
            let _inner = Scope::enter(Some(&good));
            assert_eq!((*BASE.get(), INPUT.get().local, INPUT.get().worker), (7, 2, 4));
        }
        assert_eq!(*BASE.get(), 1);
    }

    #[test]
    fn unobserved_rejections_are_released_and_static_references_have_a_bound() {
        static RATE: Table<usize> = Table::new("rate.json", "0").checked(|n, problems| {
            if *n > VERSIONS {
                problems.at("rate", "too large", "decrease it");
            }
        });
        let make = |n: usize| Scope::build(&[(&RATE, &n.to_string())]);
        for n in VERSIONS + 1..2 * VERSIONS + 5 {
            assert!(make(n).is_err());
        }
        let first = make(0).unwrap();
        for n in 0..VERSIONS {
            let current = make(n).unwrap();
            let _selected = Scope::enter(Some(&current));
            assert_eq!(*RATE.get(), n);
            assert!(current.same(&make(n).unwrap()));
        }
        assert!(make(VERSIONS).err().unwrap()[0].fix.contains("restart"));
        assert!(first.same(&make(0).unwrap()));
        let _selected = Scope::enter(Some(&first));
        assert_eq!(*RATE.get(), 0);
    }
}
