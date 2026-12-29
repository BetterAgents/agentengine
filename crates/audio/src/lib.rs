//! Mixer with positional players, generated buffers and filtered buses.
//!
//! A simulation should not call this. Let it send events, and turn them into players elsewhere.

mod air;
mod clip;
mod convolve;
mod dsp;
pub use air::Air;
pub use clip::*;
pub use dsp::*;
pub type Frame = [f32; 2];
mod music;
pub use music::Music;
mod live;
pub use live::{LiveIn, live, live_room};
mod source;
pub use source::Source;
mod tap;
pub use tap::Tap;
/// The way of a player through its samples, for tests against other mixers.
#[doc(hidden)]
pub mod reference {
    pub use crate::source::Cursor;
}
mod mixer;
pub use mixer::*;
mod reverb;
pub use reverb::Reverb;
mod respond;
pub use respond::{BANDS, Bounce, Energy, Place, Response};
mod output;
pub use output::*;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod allocation;
