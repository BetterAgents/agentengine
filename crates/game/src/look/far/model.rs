//! Choose a whole level before expanding any corners or vertex streams.
use super::{Collector, Geometry, Library, Look, Material, Paint, Part, shared, swatch};
use agentengine_assets::{Alpha, Lod, Model, Surface, octahedral_decode};
use agentengine_core::{Aabb, Basis, Color, Fault, Result, Transform3D};
use agentengine_world::Entity;
use std::collections::HashMap;

impl Collector<'_> {
    pub(super) fn model(&mut self, file: &str, copies: Vec<(Entity, &str, Option<Paint>)>) -> Result {
        // This built-in figure has joints and is not a file.
        if file == "mannequin" {
            return Ok(());
        }
        let (path, model) = self.library.find::<Model>(file)?;
        if model.bends
            || model.keys != 0
            || model.offsets != 0
            || !model.skins.is_empty()
            || !model.animations.is_empty()
            || !model.morphs.is_empty()
        {
            return Ok(());
        }
        let mut known = HashMap::new();
        for (entity, part, paint) in copies {
            let root = self.world.global(entity).translated(-self.origin);
            let label = self.world.label(entity);
            let look = self.world.get::<Look>(entity);
            // Like Stage::shown_nodes, a named part starts at the entity's own origin.
            let mut places: Vec<Option<Transform3D>> = Vec::with_capacity(model.nodes.len());
            for (index, node) in model.nodes.iter().enumerate() {
                let place = if !part.is_empty() && node.name == part {
                    Some(Transform3D::IDENTITY)
                } else if let Some(parent) = node.parent {
                    places[parent as usize].map(|above| above * node.transform)
                } else {
                    part.is_empty().then_some(node.transform)
                };
                places.push(place);
                let (Some(place), Some(mesh)) = (place, node.mesh.filter(|_| node.visible)) else { continue };
                let mesh = &model.meshes[mesh as usize];
                let surfaces = mesh.surfaces.iter().enumerate().filter_map(|(i, s)| {
                    let paint = paint.clone().or_else(|| imported(&model, &path, s.material, look, self.library))?;
                    Some((i, s, paint))
                });
                let surfaces: Vec<_> = surfaces.collect();
                let Some(bounds) = surfaces.iter().map(|(_, s, _)| s.bounds).reduce(Aabb::merge) else { continue };
                let name = format!("{label}/{index}");
                let max_edge = self.max_edge;
                let Some((transform, parts)) = self.target(entity, root * place, bounds, &name) else { continue };
                for (i, s, paint) in surfaces {
                    let level = level(s, transform.basis, max_edge);
                    let key = (s.first_vertex, level.first_index, level.indices);
                    let geometry = shared(&mut known, key, || read(&model, s, level))
                        .map_err(|e| e.at(format!("assets/{path}"), 0))?;
                    parts.push(Part { name: format!("{name}/{i}"), paint, transform, geometry, edge: level.edge });
                }
            }
            if !part.is_empty() && places.iter().all(Option::is_none) {
                let names = model.nodes.iter().map(|node| node.name.as_str());
                let advice = agentengine_reflect::closest(part, names);
                return Err(Fault::new(format!("the model of `{label}` has no part `{part}`"))
                    .at(format!("assets/{path}"), 0)
                    .fix(format!("choose a node in the file or leave out `part`. {advice}")));
            }
        }
        Ok(())
    }
}

/// A named recoloring already gives the target mean. Sampling the original
/// triangles to recover the variations around it would expand even the finest level.
fn imported(model: &Model, file: &str, index: Option<u32>, look: Option<&Look>, library: &Library) -> Option<Paint> {
    let Some(i) = index else {
        return Some(Paint { material: "lit".into(), color: Material::default().color });
    };
    let m = &model.materials[i as usize];
    if m.shader.is_some()
        || m.lens.is_some()
        || model.finishes.get(i as usize).is_some_and(|f| f.alpha != Alpha::Opaque)
    {
        return None;
    }
    let texture = m.image.as_deref().map(|file| look.and_then(|l| l.texture.as_deref()).unwrap_or(file));
    let tint = look.map_or(Color::WHITE, |look| look.tint);
    if m.color.a * tint.a < 1. {
        return None;
    }
    let base =
        look.and_then(|look| look.colors.get(&m.name)).copied().unwrap_or_else(|| swatch(library, m.color, texture));
    let color = (base.with_alpha(1.) * tint).clamp(Color::ZERO, Color::WHITE);
    Some(Paint { material: format!("model/{file}/{i}"), color })
}

fn level(s: &Surface, basis: Basis, max_edge: f32) -> Lod {
    let original = Lod { first_index: s.first_index, indices: s.indices, edge: 0. };
    if max_edge == 0. || s.lods.is_empty() {
        return original;
    }
    // The greatest absolute row sum of BᵀB bounds the squared stretch, even
    // for shear from rotated, unequally scaled parents. Exact for orthogonal axes.
    let gram = basis.transposed() * basis;
    let scale = gram.rows.iter().map(|row| row.x().abs() + row.y().abs() + row.z().abs()).fold(0., f64::max).sqrt();
    // Repeating the full mesh in a cell and its parent can cost more than
    // the live model. For a large surface start with its finest reduction,
    // recording the actual error even when it exceeds the target. This also
    // moves the transition farther away when the live model is available.
    let mut best = original;
    for lod in &s.lods {
        let distance = f64::from(lod.edge) * scale;
        let mut edge = distance as f32;
        if f64::from(edge) < distance {
            edge = edge.next_up();
        }
        if edge > 0.
            && edge.is_finite()
            && lod.indices > 0
            && lod.indices < best.indices
            && (edge <= max_edge || (s.indices / 3 >= 10_000 && best.edge == 0.))
        {
            best = Lod { edge, ..*lod };
        }
    }
    best
}

#[cfg(test)]
#[test]
fn a_large_surface_keeps_the_cost_of_its_first_reduction() {
    let mut surface = Surface {
        material: None,
        bounds: Default::default(),
        first_vertex: 0,
        vertices: 5_001,
        first_index: 0,
        indices: 30_000,
        lods: vec![
            Lod { first_index: 30_000, indices: 3_000, edge: 0.78 },
            Lod { first_index: 33_000, indices: 1_500, edge: 1.21 },
        ],
    };
    assert_eq!(level(&surface, Basis::IDENTITY, 0.).indices, 30_000);
    assert_eq!(level(&surface, Basis::IDENTITY, 0.06), surface.lods[0]);
    assert_eq!(level(&surface, Basis::IDENTITY, 1.25), surface.lods[1]);
    surface.indices /= 2;
    assert_eq!(level(&surface, Basis::IDENTITY, 0.06).indices, 15_000);
}

fn read(model: &Model, s: &Surface, level: Lod) -> Result<Geometry> {
    let mut indices = model.corners(level.first_index, level.indices);
    if level.edge == 0. {
        return Ok(Geometry {
            positions: model.points(s),
            normals: model.directions(s),
            colors: model.colors(s),
            indices,
        });
    }
    // A distant level may reference just a handful of a file's millions of vertices.
    // Decode only those, in order of first use, from the model's public streams.
    let points = model.positions().as_chunks::<4>().0.as_chunks::<3>().0;
    let normals = model.normals().as_chunks::<2>().0.as_chunks::<2>().0;
    let colors = model.attributes().as_chunks::<4>().0;
    let stride = model.attribute_stride() / 4;
    let mut used = HashMap::new();
    let mut geometry = Geometry::default();
    for v in &mut indices {
        if *v >= s.vertices {
            return Err(Fault::new(format!("index {v} outside a surface of {} vertices", s.vertices))
                .fix("check the level's indices and export the model again"));
        }
        *v = *used.entry(*v).or_insert_with(|| {
            let i = (s.first_vertex + *v) as usize;
            let index = geometry.positions.len() as u32;
            geometry.positions.push(points[i].map(f32::from_le_bytes).into());
            geometry.normals.push(octahedral_decode(normals[i].map(u16::from_le_bytes)));
            geometry.colors.push(colors[i * stride]);
            index
        });
    }
    geometry.indices = indices;
    Ok(geometry)
}
