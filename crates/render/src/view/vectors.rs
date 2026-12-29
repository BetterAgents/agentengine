use crate::{NodeId, Pose};
use std::collections::HashMap;

/// Motion of each pixel. Request it independently for diagnosis, or with temporal reconstruction.
/// Use a distinct view for an independent capture. Only a presented frame becomes history.
#[derive(Clone, Debug, Default)]
pub struct MotionVectors {
    /// Stable identities in this view. Changing either starts a new history.
    pub camera: u64,
    pub subject: Option<u64>,
    /// Displacement of the geometry in render pixels, positive right and down.
    pub jitter: [f32; 2],
    /// Ignore earlier pictures on a cut, teleport, reload or lapse in presentation.
    pub cut: bool,
    /// Paint the displacement and rejection mask over the picture.
    pub overlay: bool,
    /// For groups that repack instances, identify the owner of each (node, copy).
    /// A change of owner invalidates that copy even when its transform is unchanged.
    pub owners: HashMap<(NodeId, u32), u64>,
    /// Individual copies placed discontinuously since the last picture.
    pub cuts: Vec<(NodeId, u32)>,
    /// For an isolated shot, the previous tick instead of a presented picture.
    pub previous: Option<MotionSample>,
}

/// Previous tick of an independent capture. Poses are in world space.
#[derive(Clone, Debug)]
pub struct MotionSample {
    pub camera: Pose,
    pub time: f32,
    /// Node, zero-based copy number (zero for a single mesh) and its earlier pose.
    pub instances: Vec<(NodeId, u32, Pose)>,
}
