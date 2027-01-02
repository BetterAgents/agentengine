//! All in one program: each more would link the crate once more.
#[cfg(feature = "space")]
mod agile;
#[cfg(feature = "space")]
mod bodies;
#[cfg(feature = "space")]
mod changes;
#[cfg(feature = "space")]
mod characters;
#[cfg(feature = "space")]
mod common;
#[cfg(feature = "space")]
mod crowds;
#[cfg(feature = "flat")]
mod flat;
#[cfg(feature = "space")]
mod heights;
#[cfg(feature = "space")]
mod joints;
#[cfg(all(feature = "space", feature = "flat"))]
mod overlay;
#[cfg(feature = "space")]
mod prepared;
#[cfg(feature = "space")]
mod state;
#[cfg(all(feature = "flat", feature = "space"))]
mod stride;
#[cfg(any(feature = "space", feature = "flat"))]
mod threads;
#[cfg(feature = "space")]
mod tiles;
