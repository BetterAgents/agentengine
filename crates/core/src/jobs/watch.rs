//! Hears of a panic, also when it happens on another thread that works for the one that wants to know.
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
    /// Where a panic on this thread is told. `None` if nobody watches it.
    static HERE: RefCell<Option<Slot>> = const { RefCell::new(None) };
}

fn open(slot: &Slot) -> MutexGuard<'_, Option<Fault>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `work`. A panic gives what the panic hook has told about it with [`tell`], also if it was on a thread that did a
/// part of the work for [`together`](super::together) or [`alone`](super::alone).
pub fn watched<T>(work: impl FnOnce() -> T) -> Result<T, Option<Fault>> {
    let own = OWN.with(Slot::clone);
    let before = HERE.replace(Some(own.clone()));
    let result = catch_unwind(AssertUnwindSafe(work));
    HERE.set(before);
    result.map_err(|_| open(&own).take())
}

/// Whether [`watched`] wants to know of a panic on this thread. A panic hook asks this, and then calls [`tell`].
pub fn watching() -> bool {
    slot().is_some()
}

/// Describe the panic of this thread to who watches it.
pub fn tell(fault: Fault) {
    if let Some(own) = HERE.with_borrow(Option::clone) {
        *open(&own) = Some(fault);
    } else if let Some(other) = super::team::slot() {
        // The first one is the cause. Others often follow because its result is missing.
        open(&other).get_or_insert(fault);
    }
}

/// Where a panic on this thread is told, for another one that is about to work for it.
pub(super) fn slot() -> Option<Slot> {
    HERE.with_borrow(Option::clone).or_else(super::team::slot)
}
/// On such another thread.
pub(super) fn watch_for(slot: Option<Slot>) {
    HERE.set(slot);
}
/// Before work for [`slot`] begins. What is in it now was caught and forgotten.
pub(super) fn clear(slot: &Slot) {
    open(slot).take();
}
