//! Prepare movements for a matching state.
use crate::{Context, Result};
use agentengine_core::Fault;

pub fn run(_: &mut Context, _: &[String]) -> Result<()> {
    Err(Fault::new("`motions` is not built yet").fix("use `clip` or `clips` in the animation graph for now").into())
}
