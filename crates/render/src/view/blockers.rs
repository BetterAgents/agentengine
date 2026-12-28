use crate::Pose;

/// A turned box that stops light in the probes and throws it back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blocker {
    /// Stable across pictures while this box moves.
    pub key: u64,
    pub place: Pose,
    /// Half lengths in metres along the axes of the box.
    pub half: [f32; 3],
    /// Linear reflectance.
    pub color: [f32; 3],
}
