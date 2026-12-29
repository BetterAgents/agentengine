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
        let guests = self.coarse_shadows();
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

impl ScenePass {
    /// How far a mesh may be off in each of the two maps, in metres. 0 keeps the detail of the camera.
    pub(super) fn sun_errors(&self, frames: &[Frame; 4]) -> [f64; 2] {
        let error = self.batch.environment.shadows.map_or(0., |s| f64::from(s.error.clamp(0., 2.)));
        // The narrower texel is across the atlas, also when two cascades share its height.
        [1, 2].map(|i| {
            let scale = f64::from(frames[i].clip[0][0]);
            if error > 0. && scale > 0. { 2. * error / (scale * f64::from(self.quality.shadow_size)) } else { 0. }
        })
    }
}
