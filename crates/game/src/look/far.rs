//! The still meshes of a file world, placed relative to a common origin.
use super::{Finish, Look, Material, Mesh};
use crate::library::Library;
use crate::{scenery, shapes, stage};
use agentengine_assets::Stationary;
use agentengine_core::{Aabb, Basis, Color, Fault, Result, Transform3D, Vec2, Vec3, closest};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use std::sync::Arc;

mod model;
#[cfg(test)]
mod tests;

#[derive(Debug, Default)]
struct Geometry {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    colors: Vec<[u8; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    fn of(part: &agentengine_world::MeshPart) -> Self {
        Self {
            positions: part.points.clone(),
            normals: part.normals.clone(),
            colors: part.colors.iter().map(|color| color.to_rgba32().to_be_bytes()).collect(),
            indices: part.triangles.iter().flat_map(|[a, b, c]| [*a, *c, *b]).collect(),
        }
    }
}

// A cache is local to the cell or to one model. The parts keep only the streams they use.
fn shared<K: Eq + std::hash::Hash>(
    cache: &mut HashMap<K, Arc<Geometry>>,
    key: K,
    make: impl FnOnce() -> Result<Geometry>,
) -> Result<Arc<Geometry>> {
    Ok(match cache.entry(key) {
        Entry::Occupied(entry) => entry.get().clone(),
        Entry::Vacant(entry) => entry.insert(Arc::new(make()?)).clone(),
    })
}

#[derive(Clone, Debug)]
struct Paint {
    material: String,
    color: Color,
}

#[derive(Debug)]
pub(crate) struct Part {
    name: String,
    paint: Paint,
    transform: Transform3D,
    geometry: Arc<Geometry>,
    /// Error already spent on a whole level of the source model, in metres.
    pub(crate) edge: f32,
}

impl Part {
    pub(crate) fn surface(&self) -> Stationary<'_> {
        Stationary {
            name: &self.name,
            material: &self.paint.material,
            color: self.paint.color,
            transform: self.transform,
            positions: &self.geometry.positions,
            normals: &self.geometry.normals,
            colors: &self.geometry.colors,
            indices: &self.geometry.indices,
        }
    }
}

struct Collector<'a> {
    world: &'a World,
    library: &'a Library,
    origin: Vec3,
    max_edge: f32,
    parts: Vec<Part>,
    doors: BTreeMap<Entity, Door>,
}

/// Use the file poses, after settling the ground. Subtract the largest returned edge
/// from the target error for the subsequent join. A heavy model's first reduction
/// may already exceed the target. Always charge the full edge in the result.
pub(crate) fn collect(
    world: &World,
    library: &Library,
    origin: Vec3,
    doors: &[Entity],
    max_edge: f32,
) -> Result<Vec<Part>> {
    if !origin.is_finite() || !max_edge.is_finite() || max_edge < 0. {
        return Err(Fault::new("invalid origin or error for distant geometry")
            .fix("use finite coordinates and an error of zero metres or more"));
    }
    let mut out = Collector {
        world,
        library,
        origin,
        max_edge,
        parts: Vec::new(),
        doors: doors.iter().map(|&id| (id, Door::default())).collect(),
    };
    // Load even a large file only once for all its copies, then let go of its original streams.
    let mut models = BTreeMap::<&str, Vec<_>>::new();
    let mut shapes = HashMap::new();
    let mut described_shapes = HashMap::new();
    let materials = library.materials();
    let described = crate::made::described(world, library);
    let made = described.iter().map(|(entity, mesh)| (*entity, mesh));
    for (entity, mesh) in world.all::<Mesh>().chain(made) {
        if stage::hidden(world, entity)
            || scenery::is_mover(world, entity)
            || stage::marked::<agentengine_animation::Attached>(world, entity)
            || stage::marked::<agentengine_nav::Walker>(world, entity)
            || world.has::<crate::Sway>(entity)
            || world.has::<crate::Water>(entity)
        {
            continue;
        }
        let paint_of = |own: &Material| {
            if let Some(name) = &own.like
                && !materials.names().any(|known| known == name)
            {
                let advice = closest(name, materials.names().map(String::as_str));
                let cause = format!("the material `{name}` of `{}` is missing", world.label(entity));
                let fix = if advice.is_empty() { format!("write assets/materials/{name}.toml") } else { advice };
                return Err(Fault::new(cause).fix(fix));
            }
            let look = materials.whole(own);
            if crate::functions::is_clear(&look, library)
                || look.cut > 0.
                || look.color.a < 1.
                || look.flow != Vec2::ZERO
            {
                return Ok(None);
            }
            let material = match (&own.like, &look.texture, look.finish) {
                (Some(name), _, _) => format!("material/{name}"),
                (_, Some(file), _) => format!("texture/{file}"),
                (_, _, Finish::Unshaded) => "unshaded".into(),
                _ => "lit".into(),
            };
            let color = swatch(library, look.color, look.texture.as_deref());
            Ok(Some(Paint { material, color }))
        };
        if let Mesh::Model { file, .. } = mesh
            && crate::made::is_made(file)
        {
            let Some(made) = crate::made::named(file, library) else { continue };
            let name = world.label(entity);
            let bounds = stage::box_of(mesh, library);
            let place = world.global(entity).translated(-origin);
            let mut drawn = Vec::new();
            for portion in made.portions() {
                let own = portion.look.as_deref().or(world.get::<Material>(entity)).cloned().unwrap_or_default();
                let Some(paint) = paint_of(&own)? else { continue };
                drawn.push((
                    paint,
                    shared(&mut described_shapes, (portion.of.to_owned(), portion.nth), || {
                        Ok(Geometry::of(portion.mesh))
                    })?,
                ));
            }
            if drawn.is_empty() {
                continue;
            }
            let Some((transform, parts)) = out.target(entity, place, bounds, &name) else { continue };
            let part = |(paint, geometry)| Part { name: name.clone(), paint, transform, geometry, edge: 0. };
            parts.extend(drawn.into_iter().map(part));
            continue;
        }
        let paint = match world.get::<Material>(entity).map(paint_of).transpose()? {
            Some(None) => continue,
            painted => painted.flatten(),
        };
        if let Mesh::Model { file, part } = mesh {
            models.entry(file).or_default().push((entity, part.as_str(), paint));
            continue;
        }
        let name = world.label(entity);
        let place = world.global(entity).translated(-origin);
        let bounds = stage::box_of(mesh, library);
        let Some((transform, parts)) = out.target(entity, place, bounds, &name) else { continue };
        // Only rounded boxes and rings need more than the dimensions of their box.
        let radius = match mesh {
            Mesh::RoundedBox { radius, .. } | Mesh::Torus { radius, .. } => *radius,
            _ => 0.,
        };
        let key = (std::mem::discriminant(mesh), bounds.size.to_array().map(f32::to_bits), radius.to_bits());
        let geometry = shared(&mut shapes, key, || shape(mesh, bounds.size))
            .map_err(|fault| Fault { cause: format!("mesh of `{name}`: {}", fault.cause), ..fault })?;
        let paint = paint.unwrap_or_else(|| {
            // As in Stage::arrange, an unpainted plane is darker than other shapes.
            let color = if matches!(mesh, Mesh::Plane { .. }) {
                Color::rgb(0.6, 0.62, 0.64)
            } else {
                Material::default().color
            };
            Paint { material: "lit".into(), color }
        });
        parts.push(Part { name, paint, transform, geometry, edge: 0. });
    }
    for (file, copies) in models {
        out.model(file, copies)?;
    }
    for door in out.doors.into_values() {
        out.parts.extend(door.parts);
    }
    Ok(out.parts)
}

fn swatch(library: &Library, color: Color, texture: Option<&str>) -> Color {
    (color * texture.map_or(Color::WHITE, |file| library.mean(file))).clamp(Color::ZERO, Color::WHITE)
}

fn shape(mesh: &Mesh, size: Vec3) -> Result<Geometry> {
    let size = size.abs().maxf(1e-5);
    let (radius, height) = (size.x() * 0.5, size.y());
    let made = match mesh {
        Mesh::Box { .. } => shapes::cuboid(size, 1.),
        Mesh::RoundedBox { radius, .. } => shapes::rounded(size, (*radius).into(), 1.),
        Mesh::Ball { .. } => shapes::ball(radius, 1.),
        Mesh::Capsule { .. } => shapes::capsule(radius, height, 1.),
        Mesh::Cylinder { .. } => shapes::cylinder(radius, height, 1.),
        Mesh::Cone { .. } => shapes::cone(radius, height, 1.),
        Mesh::Torus { radius, thickness } => shapes::torus((*radius).into(), (*thickness).into(), 1.),
        Mesh::Plane { .. } => shapes::plane(Vec2::new(size.x, size.z), 1.),
        Mesh::Screen { .. } => shapes::screen(Vec2::new(size.x, size.y)),
        Mesh::Wedge { .. } => shapes::wedge(size, 1.),
        Mesh::Model { .. } => unreachable!("models are collected by file"),
    }?;
    let s = &made.surfaces()[0];
    Ok(Geometry {
        positions: s.positions.clone(),
        normals: s.normals.clone(),
        colors: s.colors.iter().map(|color| color.to_rgba32().to_be_bytes()).collect(),
        indices: s.indices.clone(),
    })
}

#[derive(Default)]
struct Door {
    area: f64,
    name: String,
    parts: Vec<Part>,
}

impl Collector<'_> {
    /// A door marks the middle of a threshold. Close the largest upright panel
    /// there in the threshold's XY plane, leaving its hardware out of the shell.
    /// A marker alone contributes nothing.
    fn target(
        &mut self,
        entity: Entity,
        place: Transform3D,
        bounds: Aabb,
        name: &str,
    ) -> Option<(Transform3D, &mut Vec<Part>)> {
        let mut above = std::iter::successors(Some(entity), |&one| self.world.parent(one));
        let Some(id) = above.find(|one| self.doors.contains_key(one)) else {
            return Some((place, &mut self.parts));
        };
        let door = self.doors.get_mut(&id)?;
        let frame = self.world.global(id).translated(-self.origin);
        let local = frame.affine_inverse() * place;
        let size = (local.basis.get_scale() * bounds.size).abs();
        let (width, depth, across) =
            if size.x >= size.z { (size.x, size.z, local.basis.x()) } else { (size.z, size.x, local.basis.z()) };
        if width.min(size.y) <= 2. * depth || across.y().abs() > across.length() * 0.5 {
            return None;
        }
        let area = f64::from(width) * size.y();
        if area < door.area || area == door.area && name >= door.name.as_str() {
            return None;
        }
        // Swing about local Y. Keep the leaf's height above the sill.
        let x = Vec3::new(across.x, 0., across.z).normalized();
        let turn = Basis::from_rows(x, Vec3::UP, x.cross(Vec3::UP));
        let mut basis = turn * local.basis;
        let center = bounds.get_center();
        let at = local * center;
        if id != entity {
            // Let a rehung leaf overlap the jamb and lintel by half its thickness.
            basis = basis.scaled(Vec3::new(1. + depth / width, 1. + depth / size.y, 1.));
        }
        let closed = Transform3D::new(basis, Vec3::UP * at.y() - basis * center);
        door.area = area;
        door.name = name.into();
        door.parts.clear();
        Some((frame * closed, &mut door.parts))
    }
}
