//! Motion is Rg16Float at scene size, one sample. Current minus previous position in
//! fractions of the picture, Y down, without jitter. R8Unorm reactivity of 1 rejects history.
use super::{Graph, ScenePass};

impl ScenePass {
    pub(super) fn step_motion(&self, _graph: &mut Graph) {}
}
