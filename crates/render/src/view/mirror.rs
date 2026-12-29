//! A reflected camera, clipped at the surface. All arithmetic stays in world units until the last row.
use super::{Color, Environment, Fault, Pose, Projection, Result, Texture, View};
use crate::pose::{Bounds, Frustum};
use agentengine_core::Aabb;

/// The reversed depth row of a view reflected in a horizontal surface. See [`View::mirror`].
#[derive(Clone, Copy, Debug)]
pub struct Mirror {
    pub(crate) depth: [f32; 4],
    /// Metres up from the reflected eye. Independent of the floating origin.
    pub(crate) lift: f64,
}

impl View {
    /// Could a box in the local coordinates of `pose` appear in the view? Includes partial intersections.
    pub fn sees(&self, size: [u32; 2], pose: &Pose, bounds: Aabb) -> bool {
        if size.contains(&0) {
            return false;
        }
        let (w, h, parallel, shift) = self.projection.shape(f64::from(size[0]) / f64::from(size[1]));
        let volume = Frustum::new(&self.camera, w, h, shift, self.near, self.far, parallel);
        let [x, y, z] = bounds.position.to_array();
        let [a, b, c] = bounds.size.to_array();
        Bounds::new(pose, &[x, y, z, a, b, c].map(f64::from), 0.).inside(&volume.planes)
    }

    /// A one-sample, solid-only view in the plane `y = level`. `size` is the original picture. The target
    /// can be smaller. A guard of 1.1 widens the field by 10% about its centre. Flip texture Y and divide
    /// centred UVs by the guard. Zero alpha leaves room for the sky. Sun, fill and fog follow the view,
    /// including overhead clouds, without local shadow maps, lamps, transparent objects or post-processing.
    /// Only for solids that use `frame.clip` and do not reconstruct scene depth.
    ///
    /// Call again when the view changes. `None` means the plane cannot be reflected from this side.
    /// Load the result like any other view before sealing the renderer. Record it before its consumer.
    pub fn mirror(&self, size: [u32; 2], level: f64, reach: f64, guard: f64, target: &Texture) -> Result<Option<Self>> {
        self.check()?;
        if size.contains(&0)
            || !level.is_finite()
            || !reach.is_finite()
            || reach <= 0.
            || !guard.is_finite()
            || guard < 1.
        {
            return Err(Fault::new("Invalid mirror size or plane")
                .fix("Use the source picture size, a finite level, positive reach and a guard of at least 1"));
        }
        let mut view = Self::to(target)?;
        let distance = self.camera.origin[1] - level;
        let far = self.far.min(reach);
        if self.environment.mirror.is_some() || distance <= 0. || far <= self.near {
            return Ok(None);
        }
        // Flip one camera axis as well as the world so that front faces remain front faces.
        let mut camera = self.camera;
        camera.origin[1] = level - distance;
        for axis in &mut camera.axes {
            axis[1] = -axis[1];
        }
        camera.axes[1] = camera.axes[1].map(|v| -v);
        let (w, h, flat, [x, y]) = self.projection.shape(f64::from(size[0]) / f64::from(size[1]));
        let half = [guard * w, guard * h];
        let centre = [x, -y];
        let [a, b, c] = camera.axes.map(|axis| axis[1]);
        if flat && c >= -1e-6 {
            return Ok(None);
        }
        // In camera space p·v is the height above the plane. At the plane Z = W. Choose the
        // far corner q furthest above the plane and set Z = 0 there. Below the plane Z > W.
        let last = if flat { 1. } else { far };
        let plane = [a, b, c, -distance];
        let corner = |i: usize| (centre[i] + plane[i].signum() * half[i]) * last;
        let above = a * corner(0) + b * corner(1) - c * far - distance;
        if !above.is_finite() || above <= 1e-6 * last {
            return Ok(None);
        }
        let mut row = plane.map(|p| -p * last / above);
        if flat {
            row[3] += 1.;
        } else {
            row[2] -= 1.;
        }
        let depth = row.map(|v| v as f32);
        if !depth.iter().all(|v| v.is_finite()) {
            return Ok(None);
        }
        let source = &self.environment;
        view.camera = camera;
        view.projection = Projection::off_axis(half, flat, centre);
        view.near = self.near.min(distance);
        view.far = far;
        view.layers = self.layers;
        view.time = self.time;
        view.shift = self.shift;
        view.environment = Environment {
            mirror: Some(Mirror { depth, lift: distance }),
            background: Color::ZERO,
            ambient: source.ambient,
            ambient_energy: source.ambient_energy,
            ambient_along: source.ambient_along,
            sun: source.sun,
            fill: source.fill,
            cover: source.cover,
            fog: source.fog,
            anisotropy: source.anisotropy,
            cull_instances: source.cull_instances,
            ..Default::default()
        };
        Ok(Some(view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shifted_lenses_keep_the_mirrored_point_at_the_same_screen_location() -> Result<()> {
        let target = Texture::target(43, 31)?;
        for lens in [Projection::Perspective { fov_y: 63. }, Projection::Orthographic { height: 8. }] {
            let mut view = View { projection: lens.part([1280., 720.], [60., 27.], [726., 403.]), ..View::default() };
            // Downward and rolled. Work far from the origin, on either side of an origin change.
            view.camera.axes = [[0.8, 0.48, -0.36], [-0.6, 0.64, -0.48], [0., 0.6, 0.8]];
            view.camera.origin = [23_470., 93_184.25, -37_800.];
            let level = view.camera.origin[1] - 1.25;
            let mirror = view.mirror([726, 403], level, 40., 1.1, &target)?.unwrap();
            assert!(!mirror.camera.mirrored());
            let screen = |v: &View, point| {
                let [x, y, z] = v.camera.inverse().apply(point);
                let (w, h, parallel, [a, b]) = v.projection.shape(1.);
                let scale = if parallel { 1. } else { -z };
                [(x / scale - a) / w, (y / scale - b) / h]
            };
            for height in [-0.25, 0., 0.5, 3.] {
                let point = [23_471., level + height, -37_804.];
                let [u, v] = screen(&view, [point[0], level - height, point[2]]);
                let [x, y] = screen(&mirror, point);
                assert!((u - 1.1 * x).abs() < 1e-8 && (v + 1.1 * y).abs() < 1e-8);
                let [a, b, c, d] = mirror.environment.mirror.unwrap().depth.map(f64::from);
                let [x, y, z] = mirror.camera.inverse().apply(point);
                let w = if mirror.projection.shape(1.).2 { 1. } else { -z };
                let depth = (a * x + b * y + c * z + d) / w;
                if height == 0. {
                    assert!((1. - depth).abs() < 1e-6);
                } else {
                    assert_eq!(depth > 1., height < 0.);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn an_eye_below_the_plane_or_looking_away_has_no_mirror() -> Result<()> {
        let target = Texture::target(20, 20)?;
        let mut view = View::default();
        assert!(view.mirror([64, 64], 1., 20., 1., &target)?.is_none());
        assert!(view.mirror([64, 64], -40., 20., 1., &target)?.is_none());
        assert!(view.mirror([64, 64], -1., 20., 1., &target)?.is_some());
        view.projection = Projection::Orthographic { height: 4. };
        assert!(view.mirror([64, 64], -1., 20., 1., &target)?.is_none());
        assert!(view.mirror([0, 0], -1., 20., 1., &target).is_err());
        Ok(())
    }
}
