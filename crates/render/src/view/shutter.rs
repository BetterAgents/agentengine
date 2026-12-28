//! What moves during the exposure of one picture.
use super::{Fault, Pose, Result};
use agentengine_core::{Aabb, Transform3D};

/// The two world-space camera poses of the simulation step around this view, and the
/// part of that step for which the shutter is open. No earlier picture is needed.
/// Give equal poses and no movers for a still view, including at a cut.
#[derive(Clone, Debug)]
pub struct Motion {
    pub camera: [Pose; 2],
    pub movers: Vec<Mover>,
    /// From 0 (closed) to 1 (a whole step).
    pub fraction: f32,
    /// Height of this part of the picture divided by the whole height, normally 1.
    pub part: f32,
}

/// A rigid subject. Only visible points inside the local box are moved. Give the pose
/// at the instant of the picture as well as the two poses that it lies between.
#[derive(Clone, Copy, Debug)]
pub struct Mover {
    pub bounds: Aabb,
    pub place: Transform3D,
    pub samples: [Transform3D; 2],
}

impl Motion {
    /// A positive shutter time alone loads the pipelines. Only a change needs the passes.
    pub fn moving(&self) -> bool {
        self.fraction > 0. && (self.camera[0] != self.camera[1] || !self.movers.is_empty())
    }

    pub(super) fn check(&self) -> Result<()> {
        if !(0. ..=1.).contains(&self.fraction) || !(self.part > 0. && self.part <= 1.) {
            return Err(Fault::new(format!("Motion blur of {} with part {}", self.fraction, self.part))
                .fix("Give a fraction from 0 to 1 and a part above 0 and at most 1"));
        }
        if !self.camera.iter().all(|p| p.matrix().into_iter().flatten().all(f64::is_finite)) {
            return Err(Fault::new("A camera pose for motion blur is not finite")
                .fix("Give the eye's world pose at each end of this tick"));
        }
        Ok(())
    }
}
