use super::{Graph, ScenePass};

impl ScenePass {
    pub(super) fn step_temporal(&self, _graph: &mut Graph) {}
}

/// Geometry displacement in render pixels, positive right and down. A reconstruction
/// method supplies its sampling pattern here once it is available.
pub(super) fn jitter(_input: [u32; 2], _output: [u32; 2], _index: u32) -> [f32; 2] {
    [0.; 2]
}
