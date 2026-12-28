//! Cut by triangle centres in the space of the mesh, then gather only the vertices that each page uses.
use super::{
    PER_PAGE, PageInfo, Piece, PiecePage, Pieces, TRIANGLES, VERSION, bounds, collapsed, rigid, solid, transparent,
};
use crate::{Lod, Mesh, Model, Surface, levels, sources};
use agentengine_core::{Fault, Result, Vec3, jobs};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

/// Cook a heavy, stationary, opaque model from [`crate::read_gltf`]. Calling this declares that neither
/// the model nor its vertices will move, and that its materials are solid. Keep foliage and terrain out.
/// Returns `None` for ineligible models, without writing any pages. The original model stays intact.
///
/// `save` receives each encoded page in directory order. Store it by [`PageInfo::path`] and the result
/// of [`Pieces::encode`] by [`Pieces::path`], or use the `pieces = true` model rule to do both.
pub fn cook_pieces(model: &Model, mut save: impl FnMut(&PageInfo, Vec<u8>) -> Result<()>) -> Result<Option<Pieces>> {
    model.check_geometry()?;
    let mut surfaces = model.meshes.iter().flat_map(|mesh| &mesh.surfaces);
    if !rigid(model)
        || !levels::heavy(model)
        || levels::authored(model)
        || !surfaces.all(|s| solid(model, s.material))
        || transparent(model)
    {
        return Ok(None);
    }

    let points: Vec<Vec3> = model
        .positions()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|b| bytemuck::pod_read_unaligned::<[f32; 3]>(b).into())
        .collect();
    let groups = partition(model, &points)?;
    let tangents = tangents(model)?;
    let mut shared = HashMap::new();
    // A different vertex number at a material, UV or normal seam still represents the same place.
    // The lookup order never decides the result. The table is only queried by exact position.
    let parts = groups.iter().flat_map(|g| g.parts.iter().map(move |part| (g.mesh, part)));
    for (id, (mesh, part)) in parts.enumerate() {
        for v in part.iter().flatten() {
            let key = (mesh, levels::key(points[*v as usize].into()));
            let owner = shared.entry(key).or_insert(id);
            if *owner != id {
                *owner = usize::MAX;
            }
        }
    }
    let pages: Vec<_> = groups.iter().flat_map(|g| g.parts.chunks(PER_PAGE).map(move |parts| (g, parts))).collect();
    let made = jobs::map(&pages, |(group, parts)| {
        let fixed = |key| shared.get(&(group.mesh, key)) == Some(&usize::MAX);
        let Some(page) = page(model, &points, &tangents, group.material, parts, &fixed)? else { return Ok(None) };
        let bounds = page.bounds()?;
        let (vertices, indices) = (page.streams.vertices, page.streams.indices);
        let original = page.pieces.iter().map(|p| p.levels[0].indices).sum();
        let pieces = page.pieces.len() as u32;
        let bytes = page.encode()?;
        let info = PageInfo {
            mesh: group.mesh,
            material: group.material,
            bounds,
            vertices,
            indices,
            original,
            pieces,
            blob: sources::hash(&bytes),
        };
        Ok(Some((info, bytes)))
    });
    let Some(made) = made.into_iter().collect::<Result<Option<Vec<_>>>>()? else { return Ok(None) };
    let meshes = model.meshes.iter().map(|m| Mesh { name: m.name.clone(), bounds: m.bounds, surfaces: Vec::new() });
    let mut metadata = Model {
        nodes: model.nodes.clone(),
        meshes: meshes.collect(),
        materials: model.materials.clone(),
        finishes: model.finishes.clone(),
        lights: model.lights.clone(),
        ..Model::default()
    };
    let (pages, files): (Vec<_>, Vec<_>) = made.into_iter().unzip();
    for group in pages.chunk_by(|a, b| a.mesh == b.mesh) {
        metadata.meshes[group[0].mesh as usize].bounds =
            bounds(group.iter().flat_map(|p| [p.bounds.position, p.bounds.end()]))?;
    }
    let index = Pieces { version: VERSION, model: metadata, pages };
    index.check()?;
    for (info, bytes) in index.pages.iter().zip(files) {
        save(info, bytes)?;
    }
    Ok(Some(index))
}

/// A normal map needs the same tangent on both sides of a cut. If the file omitted tangents,
/// calculate them on the original surface while the faces on both sides are still available.
fn tangents(model: &Model) -> Result<Cow<'_, [u8]>> {
    let mut data = Cow::Borrowed(model.tangents());
    for mesh in &model.meshes {
        for surface in &mesh.surfaces {
            let Some(id) = surface.material else { continue };
            if model.materials[id as usize].normal_map.is_none() {
                continue;
            }
            let start = surface.first_vertex as usize * 4;
            let range = start..start + surface.vertices as usize * 4;
            if model.tangents && model.tangents()[range.clone()].iter().any(|b| *b != 0) {
                continue;
            }
            let bytes = data.to_mut();
            bytes.resize(model.vertices as usize * 4, 0);
            for (row, tangent) in bytes[range].chunks_exact_mut(4).zip(model.tangents_of(surface)) {
                if !tangent.into_iter().all(f32::is_finite) {
                    return Err(Fault::new(format!("the tangents of {} are not finite", mesh.name))
                        .fix("check the texture coordinates or export the tangents"));
                }
                let [u, v] = crate::model::tangent_encode(tangent);
                row[..2].copy_from_slice(&u.to_le_bytes());
                row[2..].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    Ok(data)
}

type Part = Vec<[u32; 3]>;

struct Group {
    mesh: u32,
    material: Option<u32>,
    parts: Vec<Part>,
}

struct Face {
    /// Absolute vertex numbers, even when several source surfaces contribute to the same material.
    corners: [u32; 3],
    centre: [f32; 3],
    order: usize,
}

fn partition(model: &Model, points: &[Vec3]) -> Result<Vec<Group>> {
    let mut groups = Vec::new();
    for (mesh, source) in model.meshes.iter().enumerate() {
        let mut materials = BTreeMap::<_, Vec<Face>>::new();
        for s in &source.surfaces {
            let faces = materials.entry(s.material).or_default();
            for face in model.corners(s.first_index, s.indices).as_chunks::<3>().0 {
                let corners = face.map(|v| s.first_vertex + v);
                let [a, b, c] = corners.map(|v| points[v as usize]);
                if collapsed([a, b, c]) {
                    return Err(Fault::new(format!("a triangle of {} has no area", source.name))
                        .fix("remove degenerate triangles before cooking pieces"));
                }
                let centre =
                    std::array::from_fn(|i| ((f64::from(a[i]) + f64::from(b[i]) + f64::from(c[i])) / 3.) as f32);
                faces.push(Face { corners, centre, order: faces.len() });
            }
        }
        for (material, mut faces) in materials.into_iter().filter(|(_, faces)| !faces.is_empty()) {
            let count = ((faces.len() + TRIANGLES / 2) / TRIANGLES).max(1);
            let mut parts = Vec::with_capacity(count);
            split(&mut faces, count, &mut parts);
            groups.push(Group { mesh: mesh as u32, material, parts });
        }
    }
    Ok(groups)
}

/// Cut the longest span in proportion to the number of leaves on each side. A total order at
/// every cut and source order within a leaf make the choice of partition algorithm immaterial.
fn split(faces: &mut [Face], count: usize, parts: &mut Vec<Part>) {
    if count == 1 {
        faces.sort_unstable_by_key(|f| f.order);
        parts.push(faces.iter().map(|f| f.corners).collect());
        return;
    }
    let (mut low, mut high) = (faces[0].centre, faces[0].centre);
    for f in &*faces {
        for i in 0..3 {
            low[i] = low[i].min(f.centre[i]);
            high[i] = high[i].max(f.centre[i]);
        }
    }
    let span = |i: usize| f64::from(high[i]) - f64::from(low[i]);
    let axis = (1..3).fold(0, |a, i| if span(i) > span(a) { i } else { a });
    let left = count / 2;
    let at = faces.len() * left / count;
    faces.select_nth_unstable_by(at, |a, b| a.centre[axis].total_cmp(&b.centre[axis]).then(a.order.cmp(&b.order)));
    let (a, b) = faces.split_at_mut(at);
    split(a, left, parts);
    split(b, count - left, parts);
}

/// Assign vertex numbers on first use. Copy packed attributes verbatim, including tangents, UV2
/// and distinct rows on opposite sides of a seam.
#[derive(Default)]
struct Vertices {
    source: Vec<u32>,
    local: HashMap<u32, u32>,
}

impl Vertices {
    fn add(&mut self, v: u32) -> u32 {
        *self.local.entry(v).or_insert_with(|| {
            self.source.push(v);
            self.source.len() as u32 - 1
        })
    }

    fn gather(&self, model: &Model, tangents: &[u8], corners: &[u32]) -> Model {
        let mut data = Vec::with_capacity(self.source.len() * 40 + corners.len() * 2);
        for stream in [model.positions(), model.normals(), tangents, model.attributes()] {
            let stride = stream.len() / model.vertices as usize;
            for v in &self.source {
                data.extend_from_slice(&stream[*v as usize * stride..][..stride]);
            }
        }
        let mut copy = Model {
            vertices: self.source.len() as u32,
            tangents: !tangents.is_empty(),
            uv2: model.uv2,
            data,
            ..Model::default()
        };
        copy.add_corners(corners);
        copy
    }
}

fn page(
    model: &Model,
    points: &[Vec3],
    tangents: &[u8],
    material: Option<u32>,
    parts: &[Part],
    shared: &impl Fn([u32; 3]) -> bool,
) -> Result<Option<PiecePage>> {
    let (mut vertices, mut indices, mut pieces) = (Vertices::default(), Vec::new(), Vec::new());
    for part in parts {
        let mut local = Vertices::default();
        let full: Vec<_> = part.iter().flatten().map(|v| local.add(*v)).collect();
        let mut copy = local.gather(model, tangents, &full);
        if let Some(i) = material {
            copy.materials.push(model.materials[i as usize].clone());
            copy.finishes.extend(model.finishes.get(i as usize).cloned());
        }
        let bounds = bounds(local.source.iter().map(|v| points[*v as usize]))?;
        let surface = Surface {
            material: material.map(|_| 0),
            bounds,
            first_vertex: 0,
            vertices: copy.vertices,
            first_index: 0,
            indices: copy.indices,
            lods: Vec::new(),
        };
        let Some(made) = levels::piece(&copy, &surface, shared) else { return Ok(None) };
        let to_page: Vec<_> = local.source.iter().map(|v| vertices.add(*v)).collect();
        let mut levels = Vec::new();
        let mut normal_errors = Vec::with_capacity(made.len() + 1);
        let original = levels::Half { edge: 0., normals: 0., corners: full };
        for levels::Half { edge, normals, corners } in std::iter::once(original).chain(made) {
            normal_errors.push(normals);
            levels.push(Lod { edge, first_index: indices.len() as u32, indices: corners.len() as u32 });
            indices.extend(corners.into_iter().map(|v| to_page[v as usize]));
        }
        pieces.push(Piece { bounds, levels, normal_errors, parent: None });
    }
    let streams = vertices.gather(model, tangents, &indices);
    Ok(Some(PiecePage { streams, pieces }))
}
