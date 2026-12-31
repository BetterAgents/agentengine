//! One bake per surface, in the local frame so instances share it even on sloping ground. The
//! signed bend distinguishes pockets from raised edges. Exposure is how much of the outer surface
//! sees past the rest of the mesh. For upwardness keep a geometric normal, separate from the one
//! an artist painted for lighting. Project it onto world Y after transforming each copy.
use agentengine_core::{Result, Vec2, Vec3};
use agentengine_render::{Mesh, Primitive, Surface};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
pub(super) struct Masks {
    shapes: HashMap<u64, Vec<(Mesh, Mesh)>>,
    // The source is retained in shapes, so its surface slice keeps the same address.
    copies: HashMap<usize, Mesh>,
}

impl Masks {
    pub fn on(&mut self, mesh: &Mesh) -> Result<Mesh> {
        let identity = mesh.surfaces().as_ptr() as usize;
        if let Some(copy) = self.copies.get(&identity) {
            return Ok(copy.clone());
        }
        let mut hash = DefaultHasher::new();
        for part in mesh.surfaces() {
            std::mem::discriminant(&part.primitive).hash(&mut hash);
            for point in part.positions.iter().chain(&part.normals) {
                point.to_array().map(f32::to_bits).hash(&mut hash);
            }
            part.indices.hash(&mut hash);
        }
        let known = self.shapes.entry(hash.finish()).or_default();
        // A second import of the same shape may have different paint, texture UVs or levels.
        let same = |(old, _): &&(Mesh, Mesh)| {
            old.surfaces().len() == mesh.surfaces().len()
                && old.surfaces().iter().zip(mesh.surfaces()).all(|(a, b)| {
                    a.primitive == b.primitive
                        && a.positions == b.positions
                        && a.normals == b.normals
                        && a.indices == b.indices
                })
        };
        let previous = known.iter().find(same);
        let mut parts = mesh.surfaces().to_vec();
        for (i, part) in parts.iter_mut().enumerate() {
            part.uv2 = match previous {
                Some((_, made)) => made.surfaces()[i].uv2.clone(),
                None => bake(part).into_iter().map(Mask::packed).collect(),
            };
        }
        let made = Mesh::new(parts)?;
        self.copies.insert(identity, made.clone());
        known.push((mesh.clone(), made.clone()));
        Ok(made)
    }
    /// Nobody draws this mesh any more.
    pub fn forget(&mut self, mesh: &Mesh) {
        let identity = mesh.surfaces().as_ptr() as usize;
        if self.copies.remove(&identity).is_some() {
            self.shapes.retain(|_, known| {
                known.retain(|(own, _)| own.surfaces().as_ptr() as usize != identity);
                !known.is_empty()
            });
        }
    }
}

/// The renderer accepts indexed and unindexed triangles. The finest level describes the shape.
fn faces(part: &Surface) -> impl Iterator<Item = [usize; 3]> + '_ {
    let count = if part.indices.is_empty() { part.positions.len() } else { part.indices.len() };
    let strip = part.primitive == Primitive::TriangleStrip;
    let triangles = if strip { count.saturating_sub(2) } else { count / 3 };
    (0..triangles).map(move |i| {
        let start = if strip { i } else { i * 3 };
        std::array::from_fn(|j| {
            let n = start + if strip && i % 2 == 1 { 2 - j } else { j };
            part.indices.get(n).map_or(n, |&index| index as usize)
        })
    })
}

#[derive(Clone, Copy)]
struct Mask {
    bend: f32,
    open: f32,
    normal: Vec3,
}

impl Mask {
    /// Each f32 can hold a three-byte integer exactly. Decode before interpolation in weather.wgsl.
    fn packed(self) -> Vec2 {
        let signed = |v: f32| (v.clamp(-1., 1.) * 127.).round() as i32 + 127;
        let axes = self.normal.to_array().map(signed);
        let shape = signed(self.bend) + ((self.open * 255.).round() as i32) * 256;
        Vec2::new(shape as f32, (axes[0] + axes[1] * 256 + axes[2] * 65536) as f32)
    }
}

fn bake(part: &Surface) -> Vec<Mask> {
    let points = &part.positions;
    let low = points.iter().copied().fold(points[0], Vec3::min);
    let high = points.iter().copied().fold(points[0], Vec3::max);
    let scale = (high - low).length().max(1e-6);
    // Weld seams for measurement only. Keep split vertices, normals and colours for display.
    let mut joints = HashMap::new();
    let joint: Vec<usize> = points
        .iter()
        .map(|&p| {
            let cell = ((p - low) * (1e6 / scale)).round().to_array().map(|x| x as i32);
            let next = joints.len();
            *joints.entry(cell).or_insert(next)
        })
        .collect();
    let mut normals = vec![Vec3::ZERO; points.len()];
    let mut normal = vec![Vec3::ZERO; joints.len()];
    let mut towards = vec![Vec3::ZERO; joints.len()];
    let mut weight = vec![0.; joints.len()];
    for face in faces(part) {
        let [a, b, c] = face.map(|i| points[i]);
        // Front faces run clockwise. Ignore collapsed triangles at poles.
        let side = (c - a).cross(b - a).normalized();
        if side == Vec3::ZERO || !side.is_finite() {
            continue;
        }
        for k in 0..3 {
            let (i, j, h) = (face[k], face[(k + 1) % 3], face[(k + 2) % 3]);
            let left = (points[j] - points[i]).normalized();
            let right = (points[h] - points[i]).normalized();
            // Angle weighting keeps a diagonal across a quad from counting its face twice.
            let angle = left.angle_to(right);
            let n = joint[i];
            normals[i] += side * angle;
            normal[n] += side * angle;
            towards[n] += (left + right).normalized() * angle;
            weight[n] += angle;
        }
    }
    let mut masks: Vec<_> = joint
        .iter()
        .enumerate()
        .map(|(i, &n)| {
            let turn = normal[n].normalized().dot(towards[n]) / weight[n].max(1e-6);
            let facing = normals[i].normalized();
            let normal = if facing == Vec3::ZERO { part.normals.get(i).copied().unwrap_or(Vec3::UP) } else { facing };
            Mask { bend: (turn * 3.8).clamp(-1., 1.) as f32, open: 1., normal }
        })
        .collect();
    // Three pairs of projection maps find overhangs even where no adjacent face forms a crease.
    for axis in 0..3 {
        exposure(part, low, high, axis, &mut masks);
    }
    masks
}

/// Each face contributes to the two depths along one axis. Weight by squared normal components,
/// which sum to one. Leave a couple of cells of tolerance for a sloping face at the sample point.
fn exposure(part: &Surface, low: Vec3, high: Vec3, axis: usize, masks: &mut [Mask]) {
    const SIDE: usize = 64;
    let (x, y) = ((axis + 1) % 3, (axis + 2) % 3);
    let size = high - low;
    if size[x] <= 0. || size[y] <= 0. || size[axis] <= 0. {
        return;
    }
    let mut map = vec![[f32::INFINITY, f32::NEG_INFINITY]; SIDE * SIDE];
    let steps = (SIDE - 1) as f32;
    let project = |&p: &Vec3| Vec2::new((p[x] - low[x]) / size[x] * steps, (p[y] - low[y]) / size[y] * steps);
    let projected: Vec<_> = part.positions.iter().map(project).collect();
    let pixel = |x: usize, y: usize| y.min(SIDE - 1) * SIDE + x.min(SIDE - 1);
    for face in faces(part) {
        let [a, b, c] = face.map(|i| projected[i]);
        let (u, v) = (b - a, c - a);
        let area = u.cross(v);
        if area.abs() < 1e-8 {
            continue;
        }
        let [ra, rb, rc] = face.map(|i| part.positions[i][axis]);
        let lo = a.min(b).min(c).ceil();
        let hi = a.max(b).max(c).floor();
        for y in lo.y as usize..=(hi.y as usize).min(SIDE - 1) {
            for x in lo.x as usize..=(hi.x as usize).min(SIDE - 1) {
                let p = Vec2::new(x as f32, y as f32) - a;
                let (s, t) = (p.cross(v) / area, u.cross(p) / area);
                if s >= -1e-5 && t >= -1e-5 && s + t <= 1.00001 {
                    let depth = ra + (rb - ra) * s as f32 + (rc - ra) * t as f32;
                    let pair = &mut map[pixel(x, y)];
                    pair[0] = pair[0].min(depth);
                    pair[1] = pair[1].max(depth);
                }
            }
        }
    }
    let tolerance = size[x].max(size[y]) / steps;
    for (i, &p) in projected.iter().enumerate() {
        let normal = masks[i].normal[axis];
        let depth = map[pixel(p.x.round() as usize, p.y.round() as usize)][usize::from(normal > 0.)];
        let behind = (depth - part.positions[i][axis]) * normal;
        if behind > tolerance {
            masks[i].open = (masks[i].open - normal * normal).max(0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::Color;

    // Split every corner for a hard edge or a UV seam. The middle vertex lies below the rim.
    fn bowl(y: f32) -> Surface {
        let ring = [Vec3::RIGHT, Vec3::BACK, Vec3::LEFT, Vec3::FORWARD, Vec3::RIGHT];
        let points = ring.windows(2).flat_map(|pair| [Vec3::UP * f64::from(y), pair[0], pair[1]]);
        Surface { positions: points.collect(), normals: vec![Vec3::UP; 12], ..Surface::default() }
    }

    #[test]
    fn a_fold_a_ridge_and_an_overhang_are_different_even_across_a_seam() {
        let fold = bake(&bowl(-0.4));
        assert!(fold[0].bend > 0.7 && fold[0].open > 0.8);
        assert!(fold.iter().step_by(3).all(|value| value.bend == fold[0].bend));
        assert!(bake(&bowl(0.4))[0].bend < -0.7);
        let mut floor = bowl(0.);
        floor.normals.fill(Vec3::LEFT);
        let mask = bake(&floor)[0];
        assert_eq!((mask.bend, mask.open, mask.normal), (0., 1., Vec3::UP));
        floor.positions.extend([Vec3::new(-1., 0.3, -1.), Vec3::new(1., 0.3, -1.), Vec3::new(0., 0.3, 1.)]);
        floor.normals.extend([Vec3::UP; 3]);
        assert_eq!(bake(&floor)[0].open, 0.);
    }

    #[test]
    fn reusing_a_shape_keeps_the_paint_and_texture_coordinates_of_each_copy() -> Result<()> {
        let mut masks = Masks::default();
        let mut part = bowl(-0.4);
        let plain = Mesh::single(part.clone())?;
        let first = masks.on(&plain)?;
        assert!(masks.on(&plain)?.same(&first));
        part.colors = vec![Color::rgb(0.3, 0.7, 0.1).with_alpha(0.2); 12];
        part.uv = vec![Vec2::ONE; 12];
        part.uv2 = vec![Vec2::RIGHT; 12];
        let source = Mesh::single(part.clone())?;
        let painted = masks.on(&source)?;
        assert_eq!(source.surfaces()[0].uv2, part.uv2);
        assert_eq!((masks.shapes.len(), masks.copies.len()), (1, 2));
        assert!(plain.surfaces()[0].uv2.is_empty());
        let new = &painted.surfaces()[0];
        assert_eq!((&new.normals, &new.uv, &new.colors), (&part.normals, &part.uv, &part.colors));
        assert_eq!(new.uv2, first.surfaces()[0].uv2);
        Ok(())
    }
}
