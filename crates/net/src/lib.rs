#![doc = include_str!("../README.md")]
mod input;
mod link;
#[cfg(feature = "p2p")]
pub mod peer;
pub mod predict;
mod space;
pub mod stream;
mod wire;

#[doc(hidden)]
pub use agentengine_core::Result;
pub use input::{Arrival, History, InputStats, Inputs, WINDOW};
pub use link::{Conditions, Delivery, Link, Traffic};
pub use wire::{DATAGRAM, Wire, decode, encode, take};

/// Assigned by the host for the lifetime of an admitted connection. Zero is unassigned.
pub type PeerId = u32;
pub const HOST: PeerId = 1;
/// Including the host.
pub const PLAYERS: usize = 8;
/// Packet type reserved for a sample of the state after a host tick.
pub const SNAPSHOT: u8 = 2;
