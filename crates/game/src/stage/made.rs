//! The meshes that components describe, as groups of the scene.
use super::{
    Aabb, Arc, Color, Entity, Form, Library, Material, Part, Rich, Skin, Soft, Stage, Surface, Sway, Transform3D, Vec2,
    Vec3, render, surface, tangents,
};
use crate::blocks::{Blocks, Chunk};
use crate::made::{self, Made, Shape};
use agentengine_world::{MeshPart, World};
use std::collections::HashSet;

/// The chunks of an entity with blocks, from which its parts were made, and the looks of the blocks.
pub(super) struct Chunks {
    looks: Blocks,
    all: Vec<Arc<Chunk>>,
}

/// In place of what cannot be drawn: a box in a color that nobody overlooks.
pub(super) fn missing() -> (Aabb, Material) {
    (Aabb::new(Vec3::splat(-0.5), Vec3::ONE), Material::unshaded(Color::rgb(1., 0., 0.8)))
}

pub(super) fn bounds(made: &Made) -> Aabb {
    if made.shape.is_some() { made.bounds } else { missing().0 }
}

fn mesh_of(part: &MeshPart, repeat: f32) -> agentengine_core::Result<render::Mesh> {
    let uv: Vec<Vec2> = part.uv.iter().map(|at| *at * f64::from(repeat)).collect();
    // Clockwise, as the renderer wants them.
    let indices: Vec<u32> = part.triangles.iter().flat_map(|[a, b, c]| [*a, *c, *b]).collect();
    render::Mesh::single(Surface {
        tangents: tangents(&part.points, &part.normals, &uv, &indices),
        positions: part.points.clone(),
        normals: part.normals.clone(),
        // The shader `soft` has another use for the alpha.
        colors: part.colors.iter().map(|color| Color { a: 1., ..*color }).collect(),
        uv,
        indices,
        ..Surface::default()
    })
}

impl Stage {
    /// The box in place of what cannot be drawn.
    pub(super) fn missing(&mut self) -> render::Mesh {
        let make = || super::shapes::cuboid(Vec3::ONE, 1.).expect("a box is a mesh");
        self.meshes.entry(Form::Missing).or_insert_with(make).clone()
    }

    /// How often a texture repeats along a metre, if this material has one that lies on the mesh.
    pub(super) fn repeat(&self, own: &Material) -> Option<f32> {
        let textured =
            match Rich::new(own, None) {
                Some(rich) => rich.needs_uv(),
                None => own.texture.is_some() || own.normal.is_some() || own.shader.is_some(),
            } || (self.weather.current.is_some() && own.height.is_some() && own.mapping == crate::look::Mapping::Mesh);
        textured.then(|| 1. / own.tile.max(1e-3))
    }

    /// The parts of a mesh that a component describes. The material of the entity is for all parts that name none.
    pub(super) fn arrange_made(
        &mut self,
        entity: Entity,
        file: &str,
        (own, sway, bank): (&Material, Option<&Sway>, Option<&Skin>),
        place: Transform3D,
        library: &Library,
    ) -> (Arc<[Part]>, Aabb) {
        self.is_described = true;
        let made = made::named(file, library);
        let Some(made) = made.as_ref().filter(|made| made.shape.is_some()) else {
            let (bounds, look) = missing();
            let part = self.part(entity, Form::Missing, Transform3D::IDENTITY, &look, None, place, library);
            return (Arc::new([part]), bounds);
        };
        let whole = bounds(made);
        let wind = sway.map(|sway| {
            let (foot, height) = (whole.position.y.into(), whole.size.y.into());
            (sway, surface::rise(Transform3D::IDENTITY, foot, height))
        });
        let materials = library.materials();
        let portions = made.portions();
        let mut parts = Vec::with_capacity(portions.len());
        let kept = self.keep_chunks(made);
        for (portion, kept) in portions.iter().zip(kept.into_iter().chain(std::iter::repeat_with(|| None))) {
            if let Some(kept) = kept {
                parts.push(kept);
                continue;
            }
            // `problems` tells about names that do not exist.
            let named = portion.look.as_deref().map(|own| materials.whole(own));
            let look = named.as_deref().unwrap_or(own);
            let repeat = self.repeat(look).unwrap_or(1.);
            let form = Form::Made(portion.of.into(), portion.nth, repeat.to_bits());
            if !self.meshes.contains_key(&form) {
                match mesh_of(portion.mesh, repeat) {
                    Ok(made) => drop(self.meshes.insert(form.clone(), made)),
                    Err(fault) => self.faults.push(fault),
                }
            }
            parts.push(match bank.filter(|_| named.is_none()) {
                Some(skin) => {
                    let flat = Transform3D::IDENTITY;
                    let group = self.group(entity, form, flat, skin.clone(), (false, true), place, library);
                    Part { group, place: flat, color: Color::WHITE, custom: [0.; 4], look: None }
                }
                None => self.part(entity, form, Transform3D::IDENTITY, look, wind, place, library),
            });
        }
        (parts.into(), whole)
    }

    /// For each portion of blocks the part from before, if its chunk is as it was. A change to one chunk of a large world so
    /// costs little more than that one.
    fn keep_chunks(&mut self, made: &Made) -> Vec<Option<Part>> {
        let before = self.before.take();
        let Some(Shape::Chunks(looks, all)) = &made.shape else { return Vec::new() };
        let mut kept = Vec::new();
        if let Some((old, parts)) = before.filter(|(old, _)| old.looks == **looks) {
            let (mut next, mut first) = (0, 0);
            for chunk in all {
                // Both are in the order of their places.
                while old.all.get(next).is_some_and(|old| old.at < chunk.at) {
                    first += old.all[next].parts.len();
                    next += 1;
                }
                let same = old.all.get(next).is_some_and(|old| Arc::ptr_eq(old, chunk));
                kept.extend((0..chunk.parts.len()).map(|nth| parts.get(first + nth).filter(|_| same).cloned()));
            }
        }
        self.chunks = Some(Box::new(Chunks { looks: (**looks).clone(), all: all.clone() }));
        kept
    }

    /// What has shown such a mesh or a page and is gone, or has none any more. Others wait until somebody takes their place.
    pub(super) fn let_go(&mut self, world: &World) {
        if !self.is_described && !self.groups.iter().any(|group| group.paged) {
            return;
        }
        let groups = &self.groups;
        let mut gone = Vec::new();
        for index in 0..self.seen.len() {
            let is_gone = |seen: &super::Seen| {
                let is_made = matches!(&seen.mesh, super::Mesh::Model { file, .. } if made::is_made(file));
                (is_made || seen.parts.iter().any(|part| groups[part.group].paged))
                    && !made::has_mesh(world, seen.entity)
            };
            gone.extend(self.seen[index].take_if(|seen| is_gone(seen)));
        }
        gone.iter().for_each(|old| self.release(&old.parts));
    }

    /// Let go of the meshes that nobody has any more. One that changes in every tick would fill the memory.
    pub(super) fn sweep(&mut self) {
        if self.stale.is_empty() {
            return;
        }
        let (mut gone, mut is_any) = (HashSet::new(), false);
        for index in std::mem::take(&mut self.stale) {
            let group = &self.groups[index];
            if group.users > 0 || self.keys.get(&group.key) != Some(&index) {
                continue;
            }
            self.keys.remove(&group.key);
            self.spare.retain(|spare| *spare != index);
            is_any = true;
            if group.paged {
                // Neither may the materials for others like it hold on to the page.
                self.skins.remove(&Skin { band: None, ..group.key.skin.clone() });
            }
            if matches!(group.key.form, Form::Made(..)) {
                gone.insert(group.key.form.clone());
            }
            self.holes.push(index);
        }
        if !is_any {
            return;
        }
        // Nothing of them is left on the card, also if nobody takes their place.
        let empty = self.missing();
        for &index in &self.holes {
            let group = &mut self.groups[index];
            (group.mesh, group.inspected) = (empty.clone(), None);
            if std::mem::take(&mut group.paged) {
                group.material = render::Material::new(Soft::default());
            }
            if let Some(node) = group.node.take() {
                self.scene.remove(node);
            }
        }
        self.holes.sort_unstable();
        while self.holes.last().is_some_and(|last| last + 1 == self.groups.len()) {
            self.holes.pop();
            self.groups.pop();
        }
        let kept: HashSet<&Form> =
            self.groups.iter().filter(|group| group.users > 0).map(|group| &group.key.form).collect();
        gone.retain(|form| !kept.contains(form));
        for mesh in gone.iter().filter_map(|form| self.meshes.remove(form)) {
            self.weather.forget(&mesh);
        }
    }

    /// The groups that are drawn, by the kind of their form, with their copies.
    #[cfg(test)]
    pub(crate) fn copies(&self) -> Vec<(String, usize)> {
        let name = |form: &Form| format!("{form:?}").split('(').next().unwrap_or_default().to_owned();
        let live = self.groups.iter().filter(|group| !group.next.is_empty());
        live.map(|group| (name(&group.key.form), group.next.len())).collect()
    }
    /// How many meshes and groups are kept.
    #[cfg(test)]
    pub(crate) fn shapes(&self) -> usize {
        self.meshes.len().max(self.groups.len())
    }

    /// The box around a mesh that a component describes. `None` for a file.
    pub(super) fn made_box(file: &str, library: &Library) -> Option<Aabb> {
        made::is_made(file).then(|| made::named(file, library).map_or_else(|| missing().0, |made| bounds(&made)))
    }
}

/// Whether anything in this world has a mesh.
pub(super) fn any(world: &World) -> bool {
    world.first::<super::Mesh>().is_some() || world.mesh_types().iter().any(|kind| kind.any(world))
}
