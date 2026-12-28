//! Conservative occlusion from the current camera.
//! All positions count from the same origin as the view.

use super::View;
use crate::pose::{Bounds, Pose, V3, add, cross, dot, length, scale, sub};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;

// Allow for narrowing, the model and view products, projection and depth interpolation.
const ROUND: f64 = 32. * f32::EPSILON as f64;

/// Pick a bounded set of large faces, after frustum, room and range tests.
/// Repeated objects use their own positions, even when sharing a draw.
pub(super) fn raster(
    view: &View,
    pixels: u32,
    batch: &super::Batch,
    nodes: &[super::Node],
    seen: &[[bool; 4]],
) -> Option<Depth> {
    enum Face<'a> {
        Box(&'a crate::BlockerBox),
        Ground(&'a Bounds),
    }
    const LIMIT: usize = 64;
    let blockers = batch.blockers.as_deref()?;
    let eye = view.pose.origin;
    let axis = view.pose.axes[2];
    let mut candidates = Vec::new();
    let frustum = view.frustum(view.near, view.far);
    for ((node, passes), source) in nodes.iter().zip(seen).zip(&batch.instances) {
        // The blocker describes the latest mesh. A deferred replacement
        // still draws the old one, which may no longer cover the same area.
        if !passes[0] || node.coverage != 0 || node.followup || source.waiting {
            continue;
        }
        let bounds = &node.bounds;
        if blockers.ground.contains(&node.id) && eye[1] > bounds.max[1] {
            let size = sub(bounds.max, bounds.min);
            let score = size[0] * size[2] / bounds.distance(eye).max(1.).powi(2);
            candidates.push((score, Face::Ground(bounds)));
        }
        let Some(boxes) = blockers.boxes.get(&node.id) else { continue };
        let nearest =
            -dot(axis, sub(bounds.center(), eye)) - 0.5 * dot(axis.map(f64::abs), sub(bounds.max, bounds.min));
        for shape in boxes {
            if shape.inset && nearest <= view.near + 0.01 {
                continue;
            }
            let [x, y, z] = shape.size;
            let b = Bounds::new(&shape.pose, &[-x * 0.5, -y * 0.5, -z * 0.5, x, y, z], 0.);
            if !b.inside(&frustum.planes) {
                continue;
            }
            let [a, b, c] = sub(b.max, b.min);
            let delta = sub(shape.pose.origin, eye);
            let score = (a * b).max(b * c).max(a * c) / dot(delta, delta).max(1.);
            if score > 0.001 {
                candidates.push((score, Face::Box(shape)));
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() > LIMIT {
        candidates.select_nth_unstable_by(LIMIT, |a, b| b.0.total_cmp(&a.0));
        candidates.truncate(LIMIT);
    }
    let mut depth = Depth::new(view, pixels)?;
    for (_, face) in candidates {
        match face {
            Face::Box(b) => depth.block(&b.pose, b.size),
            Face::Ground(b) => depth.ground(b),
        }
    }
    depth.values().iter().any(|z| z.is_finite()).then_some(depth)
}

fn fits_f32(p: V3) -> bool {
    p.into_iter().all(|v| (v as f32).is_finite())
}

pub struct Depth {
    eye: Pose,
    near: f64,
    far: f64,
    // The ray through the top left corner at unit depth, then the step per column and row.
    corner: V3,
    step: [f64; 2],
    pixel: f64,
    error: f64,
    values: Vec<f32>,
}

impl Depth {
    /// `pixels` is the width of the full picture.
    pub fn new(view: &View, pixels: u32) -> Option<Self> {
        let [x, y, z] = view.pose.axes;
        let [w, h] = [view.width, view.height];
        let [u, v] = view.shift;
        if view.parallel
            || view.mirror.is_some()
            || pixels == 0
            || ![w, h, view.near, view.far].into_iter().all(|v| v > 0. && (v as f32).is_normal())
            || view.near >= view.far
            || !fits_f32(view.pose.origin)
            || !fits_f32([u / w, v / h, view.near * view.far / (view.far - view.near)])
            || ![dot(x, x), dot(y, y), dot(z, z), dot(cross(x, y), z)].into_iter().all(|v| (v - 1.).abs() < 1e-4)
        {
            return None;
        }
        Some(Self {
            eye: view.pose,
            near: view.near,
            far: view.far,
            corner: [u - w, v + h, -1.],
            step: [2. * w / WIDTH as f64, -2. * h / HEIGHT as f64],
            // One full picture pixel for rasterisation, plus rounding of the off-axis projection.
            pixel: 2. * w / f64::from(pixels) + ROUND * (w + h + u.abs() + v.abs()),
            // The shader subtracts the narrowed camera and model origins before rotating.
            error: 4. * f32::EPSILON as f64 * (1. + length(view.pose.origin)),
            values: vec![f32::INFINITY; WIDTH * HEIGHT],
        })
    }

    /// Upper bounds on distance along -Z, in rows from the top. Infinity unless
    /// a single face covers the entire cell.
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    fn point(&self, p: V3) -> V3 {
        let relative = sub(p, self.eye.origin);
        self.eye.axes.map(|axis| dot(axis, relative))
    }

    /// Project a rectangle below a continuous height field. Both the
    /// highest and lowest crossing on each ray must lie within this
    /// patch. Somewhere between them the ray meets the ground.
    fn ground(&mut self, bounds: &Bounds) {
        let eye = self.eye.origin;
        let error = self.error + ROUND * (1. + length(sub(bounds.max, bounds.min)) + length(sub(bounds.center(), eye)));
        let high = bounds.max[1] + error;
        let low = bounds.min[1] - error;
        let t = (eye[1] - high) / (eye[1] - low);
        if !(eye[1] > high && low < high && t > 0. && t < 1.) {
            return;
        }
        let span = |i: usize| {
            let (a, b) = (bounds.min[i] + error, bounds.max[i] - error);
            (a.max(eye[i] + (a - eye[i]) / t), b.min(eye[i] + (b - eye[i]) / t))
        };
        let ((x, right), (z, back)) = (span(0), span(2));
        if x >= right || z >= back {
            return;
        }
        let points = [[x, low, z], [right, low, z], [right, low, back], [x, low, back]];
        if points.iter().any(|&p| -self.point(p)[2] * t <= self.near + error) {
            return;
        }
        let [a, b, c, d] = points;
        self.triangle([a, b, c]);
        self.triangle([a, c, d]);
    }

    /// A solid box of full local extents `size` around the origin of `pose`.
    /// Only the faces towards the eye can block. From inside there are none.
    pub fn block(&mut self, pose: &Pose, size: V3) {
        if !size.into_iter().all(|s| s > 0. && (s as f32).is_normal())
            || !fits_f32(pose.origin)
            || !pose.axes.into_iter().all(fits_f32)
        {
            return;
        }
        let center = self.point(pose.origin);
        let axes = [0, 1, 2].map(|i| scale(self.eye.axes.map(|a| dot(a, pose.axes[i])), size[i] * 0.5));
        let sides = axes.map(length);
        let volume = dot(cross(axes[0], axes[1]), axes[2]);
        if volume <= ROUND * sides.iter().product::<f64>() {
            return;
        }
        let error = self.error + ROUND * (length(center) + sides.iter().sum::<f64>());
        for i in 0..3 {
            let (u, v) = (axes[(i + 1) % 3], axes[(i + 2) % 3]);
            let normal = cross(u, v);
            let side = dot(normal, center);
            if side.abs() <= volume {
                continue;
            }
            let face = sub(center, scale(axes[i], side.signum()));
            // Keep the quad whole. Testing two triangles would leave a gap on the diagonal.
            let (a, b) = (sub(face, u), add(face, u));
            self.face(&[sub(a, v), sub(b, v), add(b, v), add(a, v)], normal, error);
        }
    }

    /// A visible opaque face, in either winding.
    pub fn triangle(&mut self, vertices: [V3; 3]) {
        if !vertices.into_iter().all(fits_f32) {
            return;
        }
        let [a, b, c] = vertices.map(|v| self.point(v));
        let error = self.error + ROUND * length(a).max(length(b)).max(length(c));
        self.face(&[a, b, c], cross(sub(b, a), sub(c, a)), error);
    }

    /// The least dot product with a ray anywhere in cell (x, y), as ax + by + c.
    /// Expand the cell on all four sides before testing an edge or depth.
    fn minimum(&self, n: V3) -> V3 {
        let (a, b) = (n[0] * self.step[0], n[1] * self.step[1]);
        let inset = self.pixel * (n[0].abs() + n[1].abs());
        [a, b, dot(n, self.corner) + a.min(0.) + b.min(0.) - inset]
    }

    fn face(&mut self, points: &[V3], normal: V3, error: f64) {
        let d = dot(normal, points[0]);
        let slack = error * length(normal);
        if !d.is_finite() || !slack.is_finite() || d.abs() <= slack {
            return;
        }
        // On the plane, distance along a ray r is d / dot(n, r). Even after rounding,
        // every point lies between the planes at d - slack and d + slack.
        let n = scale(normal, d.signum());
        let close = (d.abs() - slack) * (1. - ROUND);
        let away = (d.abs() + slack) * (1. + ROUND);
        let [dx, dy, base] = self.minimum(n);
        let mut near = self.minimum(scale(n, -1.));
        near[2] += close / self.near;
        let far = [dx, dy, base - away / self.far];

        // A ray must lie inside every edge plane through the eye. At the closest
        // possible hit, close / dot(n, r), it must clear each edge by 'error' metres.
        let inset = error / close;
        let edges = points.iter().enumerate().map(|(i, &a)| {
            let edge = scale(cross(a, points[(i + 1) % points.len()]), d.signum());
            self.minimum(sub(edge, scale(n, inset * length(edge))))
        });

        // Intersect ax + by + c >= 0 with the screen. The two depth planes clip
        // even a face that crosses the eye, without projecting a vertex behind it.
        let mut lines = [[0.; 3]; 6];
        let mut count = 0;
        let (mut top, mut bottom) = (0_f64, HEIGHT as f64);
        for [a, b, c] in edges.chain([near, far]) {
            let best = c + a.max(0.) * WIDTH as f64;
            if best + b.max(0.) * HEIGHT as f64 <= 0. {
                return;
            }
            if c + a.min(0.) * WIDTH as f64 + b.min(0.) * HEIGHT as f64 >= 0. {
                continue;
            }
            if b > 0. {
                top = top.max(-best / b);
            } else if b < 0. {
                bottom = bottom.min(-best / b);
            }
            if a != 0. {
                lines[count] = [1. / a, b, c];
                count += 1;
            }
        }
        for y in top.ceil() as usize..bottom.ceil() as usize {
            let (mut left, mut right) = (0_f64, WIDTH as f64);
            for &[inverse, b, c] in &lines[..count] {
                let x = -(c + b * y as f64) * inverse;
                if inverse > 0. {
                    left = left.max(x);
                } else {
                    right = right.min(x);
                }
            }
            let (left, right) = (left.ceil() as usize, right.ceil() as usize);
            if left >= right {
                continue;
            }
            let row = &mut self.values[y * WIDTH + left..y * WIDTH + right];
            let start = base + dy * y as f64;
            if dx == 0. {
                let z = (away / start) as f32;
                for value in row {
                    *value = value.min(z);
                }
            } else {
                for (x, value) in (left..right).zip(row) {
                    *value = value.min((away / (start + dx * x as f64)) as f32);
                }
            }
        }
    }

    /// Every cell touched by the projection must be nearer than the closest corner.
    pub fn hides(&self, bounds: &Bounds) -> bool {
        // Enclose the turned box with a box in camera space, then project its
        // nearest and farthest rectangles. Round outwards on all six sides.
        let center = self.point(bounds.center());
        let half = scale(sub(bounds.max, bounds.min), 0.5);
        if !half.into_iter().all(|v| v >= 0. && v.is_finite()) {
            return false;
        }
        let error = self.error + ROUND * (length(center) + length(half));
        let reach = self.eye.axes.map(|axis| dot(axis.map(f64::abs), half) + error);
        let near = -center[2] - reach[2];
        let far = -center[2] + reach[2];
        if !(near > self.near && near < self.far) {
            return false;
        }
        let extent = |i: usize, limit: usize| {
            let sign = self.step[i].signum();
            let (a, b) = (sign * center[i] - reach[i], sign * center[i] + reach[i]);
            let lo = a / if a < 0. { near } else { far };
            let hi = b / if b > 0. { near } else { far };
            let at = |u: f64| (u - sign * self.corner[i]) / self.step[i].abs();
            let first = at(lo - self.pixel).floor() as usize;
            let end = (at(hi + self.pixel).floor() + 1.) as usize;
            first..end.min(limit)
        };
        let columns = extent(0, WIDTH);
        let mut rows = extent(1, HEIGHT);
        !columns.is_empty()
            && !rows.is_empty()
            && rows.all(|y| {
                let start = y * WIDTH;
                self.values[start + columns.start..start + columns.end].iter().all(|&z| z < near as f32)
            })
    }
}

#[cfg(test)]
mod tests;
