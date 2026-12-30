//! Hears of a panic, also when it happens on another thread that works for the one that wants to know.
use super::ATTEMPTS;
use crate::Fault;
use std::{
    cell::RefCell,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// What was told about a panic.
pub(super) type Slot = Arc<Mutex<Option<Fault>>>;

/// Who hears of a panic on this thread.
#[derive(Clone)]
struct Watcher {
    slot: Slot,
    /// How many attempts were around this thread when it began. A later one catches the panic before it gets there.
    attempts: u32,
    /// Whether the watcher is on another thread, for which this one does a part.
    helps: bool,
}

thread_local! {
    static HERE: RefCell<Option<Watcher>> = const { RefCell::new(None) };
}

fn open(slot: &Slot) -> MutexGuard<'_, Option<Fault>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `work`. A panic gives what the panic hook has told about it with [`tell`], also if it was on a thread that did a
/// part of the work for [`map`](super::map), [`together`](super::together) or [`alone`](super::alone).
pub fn watched<T>(work: impl FnOnce() -> T) -> Result<T, Option<Fault>> {
    let slot = Slot::default();
    let result = {
        let _here = Here::with(Some(slot.clone()), false);
        catch_unwind(AssertUnwindSafe(work))
    };
    result.map_err(|_| open(&slot).take())
}

/// Whether [`watched`] wants to know of a panic on this thread, and no [`attempt`](super::attempt) catches it before. A
/// panic hook asks this, and then calls [`tell`].
pub fn watching() -> bool {
    slot().is_some()
}

/// Describe the panic of this thread to who watches it.
pub fn tell(fault: Fault) {
    let Some(slot) = slot() else { return };
    let mut told = open(&slot);
    if helps() {
        // The first one is the cause. Others often follow because its result is missing.
        told.get_or_insert(fault);
    } else {
        *told = Some(fault);
    }
}

fn helps() -> bool {
    HERE.with_borrow(|here| here.as_ref().is_none_or(|here| here.helps))
}

/// Where a panic on this thread is told, for another one that is about to work for it.
pub(super) fn slot() -> Option<Slot> {
    let here = HERE.with_borrow(Option::clone);
    let here = here.or_else(|| Some(Watcher { slot: super::team::slot()?, attempts: 0, helps: true }))?;
    (ATTEMPTS.get() <= here.attempts).then_some(here.slot)
}
/// The same when the work of the others begins. What the watching thread has told until now was caught and forgotten.
pub(super) fn begin() -> Option<Slot> {
    let slot = slot();
    if !helps() {
        slot.as_ref().inspect(|slot| drop(open(slot).take()));
    }
    slot
}
/// While a thread works for the one with this [`slot`].
pub(super) struct Here(Option<Watcher>);
impl Here {
    pub fn enter(slot: Option<Slot>) -> Self {
        Self::with(slot, true)
    }
    fn with(slot: Option<Slot>, helps: bool) -> Self {
        Self(HERE.replace(slot.map(|slot| Watcher { slot, attempts: ATTEMPTS.get(), helps })))
    }
}
impl Drop for Here {
    fn drop(&mut self) {
        HERE.set(self.0.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{attempt, map};

    /// Panics, and tells it as a panic hook does.
    fn fail(cause: &str) {
        if watching() {
            tell(Fault::new(cause));
        }
        std::panic::resume_unwind(Box::new(()));
    }
    fn cause(work: impl FnOnce()) -> String {
        watched(work).unwrap_err().map_or_else(|| "nothing".into(), |fault| fault.cause.to_string())
    }

    #[test]
    fn a_panic_on_a_worker_of_a_map_is_told() {
        assert_eq!(cause(|| drop(map(&[(); 8], |()| fail("on a worker")))), "on a worker");
        assert!(rayon::broadcast(|_| watching()).iter().all(|watching| !watching), "only while it works for the map");
    }

    #[test]
    fn the_first_panic_is_the_cause_and_not_those_that_follow() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        // The others fail because the first one has, as with a lock that it held.
        let all = || {
            let failed = AtomicBool::new(false);
            map(&[0, 1, 2, 3, 4, 5, 6, 7], |&item| {
                while item > 0 && !failed.load(SeqCst) {
                    std::thread::yield_now();
                }
                if item == 0 {
                    tell(Fault::new("the cause"));
                    failed.store(true, SeqCst);
                } else {
                    tell(Fault::new("follows"));
                }
                std::panic::resume_unwind(Box::new(()));
            });
        };
        let team = crate::jobs::Team::new(3);
        for _ in 0..20 {
            assert_eq!(cause(all), "the cause");
            assert_eq!(cause(|| drop(map(&[()], |()| all()))), "the cause");
            assert_eq!(cause(|| team.together(all)), "the cause");
        }
    }

    #[test]
    fn nobody_waits_for_a_panic_that_an_attempt_catches() {
        // So the usual hook prints it, or it would vanish.
        let asked = watched(|| (watching(), attempt(watching), attempt(|| watched(watching).unwrap()))).unwrap();
        assert_eq!(asked, (true, Some(false), Some(true)));
        assert_eq!(watched(|| attempt(|| map(&[(); 8], |()| watching()))).unwrap(), Some(vec![false; 8]));
    }

    #[test]
    fn a_panic_that_was_caught_is_not_told_in_place_of_a_later_one() {
        let later = || drop(map(&[(); 8], |()| fail("the later one")));
        for caught in [|| fail("caught"), || drop(map(&[(); 8], |()| fail("caught")))] {
            let told = cause(|| {
                assert!(attempt(caught).is_none());
                later();
            });
            assert_eq!(told, "the later one");
            // Nobody tells of this one.
            let told = cause(|| {
                assert!(attempt(caught).is_none());
                std::panic::resume_unwind(Box::new(()));
            });
            assert_eq!(told, "nothing");
        }
        // Who watches inside of an attempt still hears of it.
        assert_eq!(attempt(|| cause(|| fail("inside"))).unwrap(), "inside");
    }
}
