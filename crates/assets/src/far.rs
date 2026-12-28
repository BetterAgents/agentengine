//! One model for distant scenery. All measurements are made after placement, in the space of the joined model.
mod codec;

use crate::{Material, Mesh, Model, Node, Texture, gltf::Streams, levels, texture};
use agentengine_core::{Aabb, Color, Fault, Result, Transform3D, Vec2i, Vec3};
use std::collections::BTreeSet;

const MAX_COLORS: usize = 4096;

/// One stationary, opaque surface. Several placements can borrow the same triangles.
#[derive(Clone, Copy, Debug)]
pub struct Stationary<'a> {
    /// Stable and unique within this material, for ordering and faults.
    pub name: &'a str,
    /// Surfaces of the same material become one, even when their colors differ.
    pub material: &'a str,
    /// Representative sRGB color, with components from 0 to 1.
    pub color: Color,
    /// From local space to that of the joined model.
    pub transform: Transform3D,
    pub positions: &'a [Vec3],
    /// One per position, or empty for the normal of each face.
    pub normals: &'a [Vec3],
    /// Vertex colors in sRGB, multiplied by the color above. Empty for white.
    pub colors: &'a [[u8; 4]],
    /// Local indices in clockwise triples, or empty to take the positions in order.
    pub indices: &'a [u32],
}

/// A single mesh and its color atlas. Both are ordinary assets.
#[derive(Clone, Debug, PartialEq)]
pub struct FarModel {
    pub model: Model,
    pub atlas: Texture,
    /// Largest measured error in metres after placement. Zero if all surfaces kept their full geometry.
    pub edge: f32,
}

/// Join the original geometry of one cell or a group of cells. Pass transforms relative to their common origin.
/// `image` is the asset path to give the returned atlas. Each material names it and uses plain opaque lighting.
///
/// For each material take the coarsest level within `max_edge` metres, or keep the full surface. Zero only joins.
/// Input order does not matter. An empty list gives `None`. The atlas holds up to 4096 distinct RGBA8 colors.
///
/// ```
/// use agentengine_assets::{Stationary, far_model};
/// use agentengine_core::{Color, Transform3D, Vec3};
///
/// let wall = Stationary {
///     name: "west", material: "brick", color: Color::hex(0xad603bff),
///     transform: Transform3D::IDENTITY,
///     positions: &[Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
///     normals: &[], colors: &[], indices: &[],
/// };
/// let east = Stationary { name: "east", transform: wall.transform.translated(Vec3::RIGHT), ..wall };
/// let far = far_model("block#colors", &[wall, east], 0.25)?.unwrap();
/// assert_eq!(far.model.meshes[0].surfaces.len(), 1);
/// assert_eq!(far.atlas.regions.len(), 1);
/// # Ok::<_, agentengine_core::Fault>(())
/// ```
pub fn far_model(image: &str, surfaces: &[Stationary<'_>], max_edge: f32) -> Result<Option<FarModel>> {
    check_edge(max_edge)?;
    check_image(image)?;
    if surfaces.is_empty() {
        return Ok(None);
    }
    let mut ordered: Vec<_> = surfaces.iter().collect();
    ordered.sort_unstable_by_key(|s| (s.material, s.name));
    let atlas = palette(&ordered)?;
    let mut model = join(&ordered, image, &atlas)?;
    let edge = if max_edge > 0. { select(&mut model, max_edge) } else { 0. };
    Ok(Some(FarModel { model: model.checked()?, atlas, edge }))
}

fn check_edge(edge: f32) -> Result {
    if !edge.is_finite() || edge < 0. {
        return Err(Fault::new(format!("invalid distance {edge} for a far model"))
            .fix("give a finite error in metres, zero or more"));
    }
    Ok(())
}

fn check_image(image: &str) -> Result {
    if image.trim().is_empty()
        || image.contains(['\\', ':'])
        || image.contains(char::is_control)
        || image.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(Fault::new(format!("invalid atlas path `{image}`"))
            .fix("give a relative asset path with / between folders"));
    }
    Ok(())
}

/// Check names and counts before building any vertex streams. One texel per color, with the packer's
/// border and no smaller levels that could mix colors. Even 4096 swatches fit in 256 by 256 texels.
fn palette(ordered: &[&Stationary<'_>]) -> Result<Texture> {
    let mut colors = BTreeSet::new();
    let mut total = 0;
    for (i, s) in ordered.iter().enumerate() {
        if s.name.trim().is_empty() || s.material.trim().is_empty() {
            return Err(s.fault("missing name", "name both the surface and its material"));
        }
        if i > 0 && (s.material, s.name) == (ordered[i - 1].material, ordered[i - 1].name) {
            return Err(s.fault("duplicate name", "give each surface of this material a distinct name"));
        }
        if s.color.to_array().iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(s.fault("invalid color", "give finite sRGB components from 0 to 1"));
        }
        colors.insert(s.color.to_rgba32());
        if colors.len() > MAX_COLORS {
            return Err(s.fault("too many colors", "share at most 4096 colors, or put variations in the vertex colors"));
        }
        // At most one vertex per corner, including flat faces. All offsets are u32.
        let count = s.corners();
        if count > u32::MAX as usize - total || s.positions.len() > u32::MAX as usize {
            return Err(s.fault("too many corners for one model", "join fewer surfaces at once"));
        }
        total += count;
    }
    let swatch = |rgba: u32| Ok((format!("{rgba:08x}"), Texture::new(1, 1, rgba.to_be_bytes().to_vec())?));
    texture::atlas(colors.into_iter().map(swatch).collect::<Result<_>>()?)
}

fn center(atlas: &Texture, p: Vec2i) -> [f32; 2] {
    [(p.x as f32 + 0.5) / atlas.width as f32, (p.y as f32 + 0.5) / atlas.height as f32]
}

fn join(ordered: &[&Stationary<'_>], image: &str, atlas: &Texture) -> Result<Model> {
    let mut streams = Streams::default();
    let mut model = Model::default();
    let mut joined = Vec::new();
    for group in ordered.chunk_by(|a, b| a.material == b.material) {
        let mut batch = Batch::default();
        for s in group {
            let rect = atlas.regions[&format!("{:08x}", s.color.to_rgba32())].rect;
            batch.add(s, center(atlas, rect.position))?;
        }
        let surface = streams.rigid(
            model.materials.len() as u32,
            batch.points,
            batch.normals,
            batch.colors,
            batch.uvs,
            batch.indices,
        )?;
        joined.push(surface);
        model.materials.push(Material {
            name: group[0].material.to_owned(),
            shader: None,
            color: Color::WHITE,
            metallic: 0.,
            roughness: 1.,
            glow: 0.,
            lens: None,
            image: Some(image.to_owned()),
            normal_map: None,
        });
    }
    let bounds = joined.iter().map(|s| s.bounds).reduce(Aabb::merge).unwrap_or_default();
    if !bounds.is_finite() || !bounds.end().is_finite() {
        return Err(Fault::new("the joined model extends beyond finite coordinates")
            .fix("use smaller scales or place the surfaces nearer the origin"));
    }
    model.meshes.push(Mesh { name: "far".into(), bounds, surfaces: joined });
    model.nodes.push(Node {
        name: "far".into(),
        id: None,
        parent: None,
        transform: Transform3D::IDENTITY,
        visible: true,
        mesh: Some(0),
    });
    streams.finish(model)
}

impl Stationary<'_> {
    fn fault(&self, cause: impl std::fmt::Display, fix: &str) -> Fault {
        Fault::new(format!("surface `{}` of material `{}`: {cause}", self.name, self.material)).fix(fix)
    }

    fn corners(&self) -> usize {
        if self.indices.is_empty() { self.positions.len() } else { self.indices.len() }
    }
}

/// All placements of one material. A vertex never straddles different colors or normals.
#[derive(Default)]
struct Batch {
    points: Vec<Vec3>,
    normals: Vec<Vec3>,
    colors: Vec<[u8; 4]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl Batch {
    fn add(&mut self, s: &Stationary<'_>, uv: [f32; 2]) -> Result {
        let count = s.positions.len();
        if s.corners() == 0 || !s.corners().is_multiple_of(3) {
            return Err(s.fault(format!("{} corners", s.corners()), "give three corners for each triangle"));
        }
        if let Some(index) = s.indices.iter().find(|v| **v as usize >= count) {
            return Err(s.fault(
                format!("index {index} with {count} positions"),
                "count indices from zero within this surface",
            ));
        }
        for (what, length) in [("normals", s.normals.len()), ("colors", s.colors.len())] {
            if length != 0 && length != count {
                return Err(
                    s.fault(format!("{length} {what} for {count} positions"), "give one value per position, or none")
                );
            }
        }
        let det = s.transform.basis.determinant();
        if !s.transform.is_finite() || !det.is_finite() || det == 0. {
            return Err(s.fault("invalid transform", "give a finite transform with an invertible basis"));
        }
        // The minima and maxima of the box must have the same zero on every processor.
        let place = |p: &Vec3| Vec3::from((s.transform * *p).to_array().map(|v| if v == 0. { 0. } else { v }));
        let points: Vec<_> = s.positions.iter().map(place).collect();
        if let Some(i) = points.iter().position(|p| !p.is_finite()) {
            return Err(
                s.fault(format!("position {i} is not finite after placement"), "check the coordinates and scale")
            );
        }
        let turn = s.transform.basis.inverse().transposed();
        let normals: Vec<_> = s.normals.iter().map(|n| (turn * *n).normalized()).collect();
        if let Some(i) = normals.iter().position(|n| !n.is_normalized()) {
            return Err(s.fault(format!("bad normal {i} after placement"), "use finite, nonzero normals and scales"));
        }
        let mut known = vec![u32::MAX; count];
        let first = self.indices.len();
        for face in 0..s.corners() / 3 {
            let mut triangle = [0, 1, 2].map(|k| {
                let i = face * 3 + k;
                if s.indices.is_empty() { i } else { s.indices[i] as usize }
            });
            if det < 0. {
                triangle.swap(1, 2);
            }
            let [a, b, c] = triangle.map(|i| points[i]);
            let normal = (c - a).cross(b - a);
            let square = normal.length_squared();
            if !square.is_finite() {
                return Err(s.fault(format!("triangle {face} is too large"), "check the coordinates and scale"));
            }
            if square == 0. {
                continue;
            }
            let normal = normal.normalized();
            for i in triangle {
                // Reuse corners of a flat face up to a crease.
                let direction = normals.get(i).copied().unwrap_or(normal);
                if known[i] == u32::MAX || self.normals[known[i] as usize] != direction {
                    known[i] = self.points.len() as u32;
                    self.points.push(points[i]);
                    self.normals.push(direction);
                    self.colors.push(s.colors.get(i).copied().unwrap_or([255; 4]));
                    self.uvs.push(uv);
                }
                self.indices.push(known[i]);
            }
        }
        if self.indices.len() == first {
            return Err(
                s.fault("no triangle has area after placement", "supply a triangle with three non-collinear points")
            );
        }
        Ok(())
    }
}

/// Keep just the chosen triangles and their vertices. The original bounds still enclose the full shape.
fn select(model: &mut Model, max_edge: f32) -> f32 {
    let chosen = levels::far(model, max_edge);
    if chosen.iter().all(Option::is_none) {
        return 0.;
    }
    let mut surfaces = std::mem::take(&mut model.meshes[0].surfaces);
    let mut edge = 0.0f32;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (s, level) in surfaces.iter_mut().zip(chosen) {
        let corners = match level {
            Some((error, corners)) => {
                edge = edge.max(error);
                s.indices = corners.len() as u32;
                corners
            }
            None => model.corners(s.first_index, s.indices),
        };
        let mut remap = vec![u32::MAX; s.vertices as usize];
        let start = vertices.len() as u32;
        s.first_index = indices.len() as u32;
        for v in corners {
            let index = &mut remap[v as usize];
            if *index == u32::MAX {
                *index = vertices.len() as u32 - start;
                vertices.push((s.first_vertex + v) as usize);
            }
            indices.push(*index);
        }
        s.first_vertex = start;
        s.vertices = vertices.len() as u32 - start;
    }
    let mut data = Vec::new();
    for source in [model.positions(), model.normals(), model.attributes()] {
        let stride = source.len() / model.vertices as usize;
        for v in &vertices {
            data.extend_from_slice(&source[v * stride..][..stride]);
        }
    }
    model.data = data;
    model.vertices = vertices.len() as u32;
    model.indices = 0;
    model.wide = surfaces.iter().any(|s| s.vertices > 1 << 16);
    model.meshes[0].surfaces = surfaces;
    model.add_corners(&indices);
    edge
}

#[cfg(test)]
mod tests;
