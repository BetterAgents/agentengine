//! An inner box for a closed, opaque mesh, in the space of its vertices.
use crate::{Alpha, Mesh, Model, levels};
use agentengine_core::{Aabb, Result, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// Boxes in mesh space strictly inside opaque shells, keyed by mesh number. Each surface may
/// select its own level. Models with animation or deformation and meshes too large or uncertain
/// to prove solid are skipped. Invalid geometry gives a fault.
///
/// Use a box only when drawing the whole stationary mesh beyond the near plane, with its original
/// winding and opaque materials, without fading or moving any vertices.
pub fn blocker_boxes(model: &Model) -> Result<BTreeMap<u32, Aabb>> {
    model.check_geometry()?;
    let mut boxes = BTreeMap::new();
    if model.bends
        || !model.skins.is_empty()
        || !model.animations.is_empty()
        || !model.morphs.is_empty()
        || model.offsets != 0
        || model.keys != 0
    {
        return Ok(boxes);
    }
    for (index, mesh) in model.meshes.iter().enumerate() {
        if let Some(bounds) = inside(model, mesh) {
            boxes.insert(index as u32, bounds);
        }
    }
    Ok(boxes)
}

fn opaque(model: &Model, material: Option<u32>) -> bool {
    let Some(i) = material.map(|i| i as usize) else { return true };
    let m = &model.materials[i];
    m.shader.is_none()
        && m.lens.is_none()
        && m.color.a == 1.
        && model.finishes.get(i).is_none_or(|f| f.alpha == Alpha::Opaque && !f.double_sided)
}

// Bound the work and scratch space per mesh, including all its levels.
const MAX_CORNERS: u32 = 3 * 65_536;

fn inside(model: &Model, mesh: &Mesh) -> Option<Aabb> {
    let (mut rows, mut corners) = (MAX_CORNERS, MAX_CORNERS);
    for surface in &mesh.surfaces {
        rows = rows.checked_sub(surface.vertices)?;
        corners = corners.checked_sub(surface.indices)?;
        for lod in &surface.lods {
            corners = corners.checked_sub(lod.indices)?;
        }
    }
    let mut vertices = BTreeSet::new();
    let mut planes = Vec::new();
    let mut owners = BTreeMap::new();
    for (index, surface) in mesh.surfaces.iter().enumerate() {
        if !opaque(model, surface.material) || model.colors(surface).iter().any(|c| c[3] != 255) {
            return None;
        }
        let points = model.points(surface);
        let mut outline = |first, count| {
            if count == 0 {
                return None;
            }
            let mut edges = BTreeSet::new();
            for face in model.corners(first, count).as_chunks::<3>().0 {
                let triangle = face.map(|v| points[v as usize]);
                // A material or normal seam can split vertices. Even a tiny gap must stay open.
                let [a, b, c] = triangle.map(|p| levels::key(p.into()));
                for edge in [[a, b], [b, c], [c, a]] {
                    // Each directed edge occurs at most once in any selection of levels.
                    if !edges.insert(edge) || owners.insert(edge, index).is_some_and(|old| old != index) {
                        return None;
                    }
                }
                vertices.extend([a, b, c]);
                planes.push(Plane::new(triangle));
            }
            Some(edges.iter().copied().filter(|&[a, b]| !edges.contains(&[b, a])).collect::<Vec<_>>())
        };
        // Internal pairs cancel. Replacing one surface at a time must leave the same directed seams.
        let original = outline(surface.first_index, surface.indices)?;
        for lod in &surface.lods {
            if outline(lod.first_index, lod.indices)? != original {
                return None;
            }
        }
    }
    // A seam belongs to just one surface at all its levels. Its reverse must therefore also
    // be a seam, on another surface. This closes every combination without enumerating them.
    if vertices.is_empty() || owners.keys().any(|&[a, b]| !owners.contains_key(&[b, a])) {
        return None;
    }
    fit(&vertices, &planes).filter(|b| mesh.bounds.encloses(*b))
}

type Point = [f64; 3];

struct Plane {
    at: Point,
    normal: Point,
}

impl Plane {
    fn new([a, b, c]: [Vec3; 3]) -> Self {
        // Clockwise faces. Widen before subtracting.
        let at = a.to_array().map(f64::from);
        let delta = |p: Vec3| [0, 1, 2].map(|i| f64::from(p[i]) - at[i]);
        let (u, v) = (delta(c), delta(b));
        let normal = [0, 1, 2].map(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            u[j] * v[k] - u[k] * v[j]
        });
        Self { at, normal }
    }

    fn room(&self, p: Point) -> f64 {
        (0..3).map(|i| self.normal[i] * (self.at[i] - p[i])).sum()
    }
}

// Seen from any point strictly behind every face, all triangles project onto the unit sphere
// with the same winding. Each edge has its reverse, so crossing an edge never changes the number
// covering a direction. At least one direction is covered, hence every ray meets the shell.
fn fit(vertices: &BTreeSet<[u32; 3]>, planes: &[Plane]) -> Option<Aabb> {
    // The mean of the distinct vertices is interior for a convex solid, even a tetrahedron.
    let mut sum = [0.; 3];
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for vertex in vertices {
        for i in 0..3 {
            let x = f64::from(f32::from_bits(vertex[i]));
            low[i] = low[i].min(x);
            high[i] = high[i].max(x);
            sum[i] += x;
        }
    }
    let center = sum.map(|x| x / vertices.len() as f64);
    let span = [0, 1, 2].map(|i| high[i] - low[i]);
    let width = span.into_iter().fold(0., f64::max);
    let magnitude = low.into_iter().chain(high).map(f64::abs).fold(1., f64::max);
    // Keep an inset on every axis for f32 rounding. Each of the six terms of the f64
    // scalar triple product is bounded by width cubed, even if they nearly cancel.
    let pad = 32. * f64::from(f32::EPSILON) * magnitude;
    let error = 128. * f64::EPSILON * width * width * width;
    let margin = |p: &Plane| error + pad * p.normal.iter().map(|n| n.abs()).sum::<f64>();
    let mut scale = 0.5_f64;
    for plane in planes {
        let room = plane.room(center) - 2. * margin(plane);
        let reach: f64 = (0..3).map(|i| plane.normal[i].abs() * span[i]).sum();
        if room <= 0. || reach <= 0. {
            return None;
        }
        scale = scale.min(room / reach);
    }
    let position = [0, 1, 2].map(|i| (center[i] - scale * span[i]) as f32);
    let size = span.map(|x| (2. * scale * x) as f32);
    let bounds = Aabb::new(position.into(), size.into());
    let end = bounds.end();
    if !(0..3).all(|i| low[i] < f64::from(position[i]) && position[i] < end[i] && f64::from(end[i]) < high[i]) {
        return None;
    }
    // Check the actual stored box at the corner nearest each outward plane.
    for plane in planes {
        let corner = [0, 1, 2].map(|i| f64::from(if plane.normal[i] > 0. { end[i] } else { position[i] }));
        if plane.room(corner) <= margin(plane) {
            return None;
        }
    }
    Some(bounds)
}

#[cfg(test)]
mod tests;
