#![doc = include_str!("../README.md")]
mod input;
mod link;
#[cfg(feature = "p2p")]
pub mod peer;
pub mod predict;
mod space;
pub mod stream;
#[cfg(any(test, feature = "p2p"))]
mod window;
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
/// Reserved for voice datagrams. A game input or a snapshot cannot use this kind.
pub const VOICE: u8 = 40;

#[test]
fn voice_is_refused_as_input_and_as_a_snapshot() -> Result {
    use agentengine_core::Tick;
    let mut inputs = Inputs::<u8>::new(1, Tick(1));
    let mut packet = History::new(1).packet(Tick(1), 7u8)?;
    packet[1] = VOICE;
    assert!(inputs.accept(&packet, |_| Ok(())).is_err());
    assert_eq!(inputs.stats(), InputStats::default());
    let packet = encode(VOICE, Tick(1), &7u8)?;
    assert!(decode::<u8>(SNAPSHOT, &packet).is_err());
    Ok(())
}
