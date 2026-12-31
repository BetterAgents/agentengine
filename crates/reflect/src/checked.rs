//! Changes to a part of something whose whole has a `check`.
use crate::reader::Problem;
use crate::{Reader, Reflect};

/// What a reader does when a change to a part makes a whole that its `check` does not like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checks {
    /// It is a problem, and the old value stays.
    Refuse,
    /// The same on a copy, which nobody needs afterwards.
    Try,
    /// The change went well on a copy, with all that is inside.
    Passed,
    /// See [`Reader::only_tell`].
    Tell,
}

fn wrong<T>(item: &T, reader: &Reader, check: impl Fn(&T, &mut Reader)) -> Vec<Problem> {
    let mut own = reader.aside(Checks::Refuse);
    check(item, &mut own);
    own.take_problems()
}

/// Change a part of `item` with `set`, unless its `check` finds something wrong afterwards that was right before. What was
/// wrong already, because code made it so, does not stand in the way of a change elsewhere in it.
///
/// `set` works on a copy first, one for all that is inside too, because a change cannot be taken back: a part can be added
/// to a list, and a type need not be `Clone`. The copy is what a save would give, and so is what counts for the check.
#[doc(hidden)]
pub fn set_checked<T: Reflect>(
    item: &mut T,
    reader: &mut Reader,
    set: impl Fn(&mut T, &mut Reader),
    check: impl Fn(&T, &mut Reader),
) {
    match reader.checks {
        Checks::Passed => set(item, reader),
        Checks::Tell => {
            let was_right = wrong(item, reader, &check).is_empty();
            set(item, reader);
            if was_right {
                let told = wrong(item, reader, &check);
                reader.told.extend(told);
            }
        }
        Checks::Try => {
            let was_right = wrong(item, reader, &check).is_empty();
            let before = reader.problems().len();
            set(item, reader);
            if was_right && reader.problems().len() == before {
                let found = wrong(item, reader, &check);
                reader.add_all(found);
            }
        }
        Checks::Refuse => {
            let copy = |item: &T| item.copy_state(&mut reader.saved());
            if let Some(mut trial) = copy(item) {
                let mut own = reader.aside(Checks::Try);
                set(&mut trial, &mut own);
                if own.problems().is_empty() {
                    let found = wrong(&trial, reader, &check);
                    if !found.is_empty() && copy(item).is_some_and(|old| wrong(&old, reader, &check).is_empty()) {
                        reader.pay(&own);
                        return reader.add_all(found);
                    }
                    reader.checks = Checks::Passed;
                    set(item, reader);
                    reader.checks = Checks::Refuse;
                    return;
                }
            }
            // The change itself has a problem, which the reader is told now. What is inside and has a check looks again.
            set(item, reader);
        }
    }
}
