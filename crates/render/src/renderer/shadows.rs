//! Directional light. Both maps share one reversed-depth atlas.
use super::*;

impl ScenePass {
    /// The space one of the two shadow maps covers.
    pub(super) fn cascade(&self, view: &View, sun: &Directional, shadows: &Shadows, far: f64, limit: f64) -> Cascade {
        let light = sun.pose.orthonormal();
        let size = f64::from(self.quality.shadow_size);
        let frustum = view.frustum(view.near.min(limit), far);
        let center = frustum.center();
        // Move in steps of whole texels so that shadow edges do not crawl. Two of them, because with two maps they are
        // twice as high as wide, and those of smoke are larger.
        let guests = self.batch.environment.smoke();
        let step = if guests { f64::from(2 * smoke::COARSE).min(0.5 * size) } else { 2.0 };
        let radius = frustum.corners.iter().map(|c| length(sub(*c, center))).fold(0.0, f64::max) * size / (size - step);
        let unit = radius * (2.0 * step) / size;
        let snap = |v: f64| (v / unit + 0.5).floor() * unit;
        let origin = sub(self.batch.origin, view.shadow_anchor);
        let [x, y, z] = light.axes;
        let side = |axis: V3| {
            // In the world, or they would jump whenever the origin moves.
            let (at, home) = (dot(axis, center), dot(axis, origin));
            (snap(at + home - radius) - home, snap(at + home + radius) - home)
        };
        let ((left, right), (bottom, top)) = (side(x), side(y));
        let z_far = dot(z, center) - radius;
        let z_near = dot(z, center) + radius + shadows.pancake;
        let depth = z_near - z_far;
        let origin = add(add(scale(x, (left + right) * 0.5), scale(y, (bottom + top) * 0.5)), scale(z, z_near));
        let clip = [
            [2.0 / (right - left), 0.0, 0.0, 0.0],
            [0.0, 2.0 / (top - bottom), 0.0, 0.0],
            [0.0, 0.0, 1.0 / depth, 0.0],
            [0.0, 0.0, 1.0, 1.0],
        ];
        let mut planes = view.frustum(view.near, view.far).casters(z);
        for axis in [x, y] {
            for sign in [1.0, -1.0] {
                let normal = scale(axis, sign);
                let d = frustum.corners.iter().map(|c| dot(normal, *c)).fold(f64::MIN, f64::max);
                planes.push(Plane { normal, d });
            }
        }
        let normal = scale(z, -1.0);
        let d = frustum.corners.iter().map(|c| dot(normal, *c)).fold(f64::MIN, f64::max);
        planes.push(Plane { normal, d });
        Cascade {
            view: Pose { axes: light.axes, origin },
            clip,
            bias: shadows.bias / 100.0 * depth,
            normal_bias: shadows.normal_bias * radius * 2.0 / size,
            planes,
        }
    }

    /// The height of one shadow map of the sun.
    pub(super) fn shadow_lines(&self) -> u32 {
        let whole = self.batch.environment.shadows.is_some_and(|s| s.one_map());
        if whole { self.quality.shadow_size } else { self.quality.shadow_size / 2 }
    }

    pub(super) fn sun_shadows(&self, graph: &mut Graph, plan: &Plan) {
        let (width, lines) = (self.quality.shadow_size, self.shadow_lines());
        {
            let mut pass = graph.render("shadow", &[], Some(depth(&self.shadow, LoadOp::Clear(0.0), StoreOp::Store)));

            for (i, calls) in plan.shadow[..2].iter().enumerate().filter(|(_, calls)| !calls.is_empty()) {
                let i = i as u32;
                pass.set_viewport(0.0, (i * lines) as f32, width as f32, lines as f32, 0.0, 1.0);
                pass.set_scissor_rect(0, i * lines, width, lines);
                pass.set_bind_group(0, &self.frame_groups[i as usize + 1], &[]);
                self.calls(&mut pass, calls, true);
            }
        }
    }
}

/// Metres of allowed geometric error and the two actual texel footprints.
/// The far map normally has half as many rows as the atlas has columns.
#[derive(Clone, Copy)]
pub(super) struct Map {
    pub limit: f64,
    rows: [V3; 2],
    rounding: [f64; 2],
    diameter: f64,
}

impl Map {
    fn new(frame: &Frame, size: [u32; 2], error: f64) -> Option<Self> {
        let scale = [0, 1].map(|i| f64::from(frame.clip[i][i]).abs() * f64::from(size[i]) * 0.5);
        if !scale.iter().all(|s| s.is_finite() && *s > 0.) || !(0. ..=2.).contains(&error) || error == 0. {
            return None;
        }
        let rows = [0, 1].map(|i| [0, 1, 2].map(|j| f64::from(frame.view[j][i]).abs() * scale[i]));
        if rows.iter().any(|r| !dot(*r, *r).is_normal()) {
            return None;
        }
        let rounding = [0, 1].map(|i| f64::from(frame.view[3][i]).abs() * scale[i]);
        Some(Self { limit: error / scale[0].max(scale[1]), rows, rounding, diameter: (2. * error).min(1.) })
    }

    /// Width of an axis-aligned box in each light axis. A thin but tall
    /// shadow still counts. Leave a little room for f32 matrix operations,
    /// especially when subtracting a large translation.
    pub(super) fn smaller(&self, bounds: &Bounds) -> bool {
        let size = sub(bounds.max, bounds.min);
        if size.iter().any(|&v| v < 0.) {
            return false;
        }
        let magnitude = add(bounds.max.map(f64::abs), bounds.min.map(f64::abs));
        (0..2).all(|i| {
            let rounding = 4e-6 * (dot(self.rows[i], magnitude) + 2. * self.rounding[i]);
            dot(self.rows[i], size) + rounding < self.diameter
        })
    }
}

impl ScenePass {
    pub(super) fn sun_maps(&self, frames: &[Frame; 4]) -> [Option<Map>; 2] {
        let env = &self.batch.environment;
        let Some(shadows) = env.shadows.filter(|s| s.error > 0. && env.sun.is_some()) else {
            return [None; 2];
        };
        let size = [self.quality.shadow_size, self.shadow_lines()];
        let map = |i: usize| Map::new(&frames[i], size, f64::from(shadows.error));
        [map(1), if shadows.one_map() { None } else { map(2) }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(scale: [f32; 2], pixels: [u32; 2], error: f64) -> Map {
        let mut frame = Frame { view: to_f32(&Pose::default().matrix()), ..Frame::default() };
        frame.clip[0][0] = scale[0];
        frame.clip[1][1] = scale[1];
        Map::new(&frame, pixels, error).unwrap()
    }

    #[test]
    fn use_the_narrower_texel_and_keep_both_boundaries() {
        let wide = map([0.25, 0.25], [64, 32], 0.5);
        let tall = map([0.25, 1.], [64, 32], 0.5);
        let single = map([0.25, 0.25], [64, 64], 0.5);
        assert_eq!([wide.limit, tall.limit, single.limit], [0.0625, 0.03125, 0.0625]);
        let bounds = |x, y| Bounds { min: [0.; 3], max: [x, y, 20.] };
        assert!(wide.smaller(&bounds(0.1249, 0.2499)));
        assert!(!wide.smaller(&bounds(0.125, 0.001)));
        assert!(!wide.smaller(&bounds(0.001, 0.25)));
        assert!(!wide.smaller(&bounds(0.001, 30.)));
        assert!(!single.smaller(&bounds(0.001, 0.2)));
        assert!(!tall.smaller(&bounds(0.001, 0.0625)));
        assert!(!map([0.25; 2], [64; 2], 0.1).smaller(&bounds(0.05, 0.05)));
        assert!(Map::new(&Frame::default(), [64; 2], 0.).is_none());
    }

    #[test]
    fn a_diagonal_box_and_an_off_camera_caster_need_both_light_axes() {
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let pose = Pose { axes: [[c, 0., c], [0., 1., 0.], [-c, 0., c]], ..Pose::default() };
        let frame = Frame {
            view: to_f32(&pose.inverse().matrix()),
            clip: to_f32(&Pose::default().matrix()),
            ..Frame::default()
        };
        let map = Map::new(&frame, [16, 8], 1.).unwrap();
        let small = [0., 0., 0., 0.06, 0.04, 0.06];
        assert!(map.smaller(&Bounds::new(&pose, &small, 0.)));
        assert!(!map.smaller(&Bounds::new(&pose, &small, 0.01)));
        assert!(!map.smaller(&Bounds { min: [3., -0.01, -1.], max: [3.01, 0.01, 1.] }));
        assert!(!map.smaller(&Bounds { min: [12_000., 0., 0.], max: [12_000.12, 0.01, 0.01] }));
    }
}
