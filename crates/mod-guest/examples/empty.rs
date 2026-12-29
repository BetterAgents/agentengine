//! No work in tick. The host uses this to measure changing reads.
#[path = "common/empty.rs"]
mod empty;
pub use empty::Empty;
agentengine_mod::export!(Empty);
