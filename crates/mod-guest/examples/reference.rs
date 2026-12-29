//! Same mod as empty, using only the general ABI 1 decoder.
#[path = "common/empty.rs"]
mod empty;
pub use empty::Empty;
agentengine_mod::export!(@entry Empty, call_full);
