//! Prepare mouth movements for recorded speech.
use crate::{Context, Result};
use agentengine_core::Fault;

pub fn run(_: &mut Context, _: &[String]) -> Result<()> {
    Err(Fault::new("`mouths` is not built yet").fix("write the keys in a `.mouth.toml` file by hand for now").into())
}
