//! The only place that reads the values of a mod. A text can stand for more than it says, and whoever makes that pays for
//! it, whatever comes of it.
use crate::base::Base;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Reader, Reflect, Value};

/// One part of the state stands for so many bytes, see [`weigh`](agentengine_reflect::weigh).
pub(super) const PART: usize = 64;

/// How many parts something may still make now, and how many it may reserve, which is no work now.
#[derive(Clone, Copy)]
pub(super) struct Room {
    pub make: usize,
    pub place: usize,
    /// Whether a wrong name is looked for in all types.
    pub advise: bool,
}
impl Room {
    /// For what a recording has: it was paid when it came there.
    pub const ALL: Self = Self { make: usize::MAX, place: usize::MAX, advise: false };
}

/// What `read` makes with its reader goes from `left`, also after a mistake. The reader comes back to say how much it was.
pub(super) fn paid<T>(base: &Base, left: &mut usize, room: Room, read: impl FnOnce(&mut Reader) -> T) -> (T, Reader) {
    let bytes = |parts: usize| parts.saturating_mul(PART);
    let reader = Reader::strict().finite().brief(!room.advise).give(base.types.clone());
    let mut reader = reader.room(bytes(room.make.min(*left))).place(bytes(room.place));
    let read = read(&mut reader);
    *left = left.saturating_sub(reader.made().div_ceil(PART));
    (read, reader)
}

/// A value that fits as a whole, or a fault.
pub(super) fn value<T: Reflect>(value: &Value, base: &Base, left: &mut usize, room: Room) -> Result<T> {
    let read = |reader: &mut Reader| {
        let read = T::from_value(value, reader);
        reader.check()?;
        read.ok_or_else(|| Fault::new(format!("{value} does not fit here")))
    };
    paid(base, left, room, read).0
}
