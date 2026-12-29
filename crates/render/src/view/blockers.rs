use crate::{
    Environment, Pose, ProbeGrid, Probes,
    pose::{cross, dot, sub},
};
use agentengine_core::{Fault, Result};

/// A turned box that stops light in the probes and throws it back.
/// Leave the mesh out of the static probe layers so the rays also see what lies behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blocker {
    /// Stable across pictures while this box moves. Breaks ties between equally near boxes.
    pub key: u64,
    /// World position and unit axes. Put the scale into `half`.
    pub place: Pose,
    /// Half lengths in metres along the axes of the box.
    pub half: [f32; 3],
    /// Linear reflectance.
    pub color: [f32; 3],
}

impl Blocker {
    /// Boxes per picture. A grid takes the nearest 32.
    pub const MAX: usize = 64;

    /// Whether this box can block light in at least one of the grids.
    pub fn check(&self, probes: Option<&Probes>) -> Result<()> {
        let problem = |cause: &str| Fault::new(format!("light blocker {} {cause}", self.key));
        let axes = self.place.axes;
        if !self.half.iter().all(|&n| n.is_finite() && n > 0.)
            || !self.place.origin.iter().all(|&n| (n as f32).is_finite())
            || !axes
                .iter()
                .enumerate()
                .all(|(i, &a)| (dot(a, a) - 1.).abs() < 1e-4 && axes[..i].iter().all(|&b| dot(a, b).abs() < 1e-4))
        {
            return Err(problem("has an invalid place or size")
                .fix("give it three positive half lengths and perpendicular unit axes at a finite position"));
        }
        if !self.color.iter().all(|n| (0. ..=1.).contains(n)) {
            return Err(problem("has a color outside 0 to 1").fix("give each channel a linear reflectance from 0 to 1"));
        }
        if !probes.is_some_and(|p| p.grids.iter().any(|grid| self.touches(grid))) {
            return Err(problem("lies outside every grid of probes")
                .fix("add a grid of probes around the path of the box, or extend an existing grid"));
        }
        Ok(())
    }

    // Two boxes are apart if their projections separate along a face normal or a pair of crossed edges.
    fn touches(&self, grid: &ProbeGrid) -> bool {
        let delta = sub(grid.center.to_array().map(f64::from), self.place.origin);
        let size = grid.size.to_array().map(f64::from);
        let axes = self.place.axes;
        let world = Pose::default().axes;
        let edges = axes.into_iter().flat_map(|a| world.map(|b| cross(a, b)));
        world.into_iter().chain(axes).chain(edges).all(|axis| {
            let reach = (0..3)
                .map(|i| size[i] * 0.5 * axis[i].abs() + f64::from(self.half[i]) * dot(axis, axes[i]).abs())
                .sum::<f64>();
            dot(delta, axis).abs() <= reach
        })
    }
}

impl Environment {
    pub(crate) fn check_blockers(&self) -> Result<()> {
        let Some(boxes) = &self.blockers else { return Ok(()) };
        if boxes.len() > Blocker::MAX {
            return Err(Fault::new(format!("{} light blockers in one view", boxes.len()))
                .fix("combine nearby boxes or keep at most 64 visible"));
        }
        boxes.iter().try_for_each(|one| one.check(self.probes.as_deref()))
    }
}
