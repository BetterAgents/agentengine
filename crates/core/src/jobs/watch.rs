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

thread_local! {
    static OWN: Slot = Slot::default();
    /// Where a panic on this thread is told, and how many attempts were around it then. `None` if nobody watches it.
    static HERE: RefCell<Option<(Slot, u32)>> = const { RefCell::new(None) };
}

fn open(slot: &Slot) -> MutexGuard<'_, Option<Fault>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `work`. A panic gives what the panic hook has told about it with [`tell`], also if it was on a thread that did a
/// part of the work for [`together`](super::together) or [`alone`](super::alone).
pub fn watched<T>(work: impl FnOnce() -> T) -> Result<T, Option<Fault>> {
    let own = OWN.with(Slot::clone);
    let result = {
        let _here = Here::enter(Some(own.clone()));
        catch_unwind(AssertUnwindSafe(work))
    };
    result.map_err(|_| open(&own).take())
}

/// Whether [`watched`] wants to know of a panic on this thread. A panic hook asks this, and then calls [`tell`].
pub fn watching() -> bool {
    slot().is_some()
}

/// Describe the panic of this thread to who watches it.
pub fn tell(fault: Fault) {
    let Some(slot) = slot() else { return };
    let mut told = open(&slot);
    if HERE.with_borrow(Option::is_some) {
        *told = Some(fault);
    } else {
        // The first one is the cause. Others often follow because its result is missing.
        told.get_or_insert(fault);
    }
}

/// Where a panic on this thread is told, for another one that is about to work for it.
pub(super) fn slot() -> Option<Slot> {
    let (slot, attempts) = HERE.with_borrow(Option::clone).or_else(|| Some((super::team::slot()?, 0)))?;
    // An attempt that began since then catches it. Whoever watches must not hear of that instead of a later one.
    Some(if ATTEMPTS.get() > attempts { Slot::default() } else { slot })
}
/// While a thread works for the one with this [`slot`].
pub(super) struct Here(Option<(Slot, u32)>);
impl Here {
    pub fn enter(slot: Option<Slot>) -> Self {
        Self(HERE.replace(slot.map(|slot| (slot, ATTEMPTS.get()))))
    }
}
impl Drop for Here {
    fn drop(&mut self) {
        HERE.set(self.0.take());
    }
}
/// Before work for [`slot`] begins. What is in it now was caught and forgotten.
pub(super) fn clear(slot: &Slot) {
    open(slot).take();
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
