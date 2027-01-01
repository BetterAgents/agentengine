//! Ground made of blocks, all of one size, that a game can dig away and build up: which block lies where, and the faces
//! that can be seen of them. The component with the looks of the kinds belongs to the game crate.
mod cells;
mod faces;
mod patch;

pub use cells::{Cell, Cells, SIDE};
pub use faces::{Face, Faces, Seen, hash};
pub use patch::{Heard, Told};
