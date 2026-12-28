//! No work in the mod itself. The host uses this to measure changing reads.
use agentengine_mod::*;

#[derive(Default, Keep)]
pub struct Empty;

impl Mod for Empty {}
export!(Empty);
