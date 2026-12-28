//! Sets of movements that a graph names and the paths that figures want to follow.
use crate::library::Library;
use crate::{Step, animation};
use agentengine_world::World;

/// Once per graph, before checking it against any model.
pub(crate) fn load(_: &Library, _: &mut animation::Library, _graph: &str) {}

impl<C> Step<'_, C> {
    /// Supply the wishes for this tick after the parameters of the characters are known.
    pub(crate) fn match_motions(&mut self, _world: &mut World) {}
}
