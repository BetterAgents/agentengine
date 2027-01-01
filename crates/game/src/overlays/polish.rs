//! Show the marked material uses in their interpolated places, including inherited materials.
use super::{Marks, Places, Stage, World};
use agentengine_core::Color;

pub(super) fn draw(world: &World, _places: &Places, _weight: f64, stage: &Stage, marks: &mut Marks) {
    let mut marked = vec![false; stage.items.len()];
    for (owners, _, material) in stage.probe_materials() {
        if material.polish {
            for &owner in owners {
                marked[owner] = true;
            }
        }
    }
    let ink = Color::rgb(0.24, 0.95, 1.);
    for (item, marked) in stage.items.iter().zip(marked) {
        let look = world.get::<crate::Material>(item.entity);
        // A surface function can be clear, and then nothing is marked.
        let own = look.filter(|m| m.shader.is_none());
        if !marked && !own.is_some_and(|m| m.polish && m.finish == crate::Finish::Lit) {
            continue;
        }
        marks.cuboid(item.place, item.bounds.position, item.bounds.end(), ink);
        let name = world.label(item.entity);
        let label = match look.filter(|m| m.like.is_none()) {
            Some(m) => format!("{name}  rough {:.2}  wet {:.2}", m.roughness, m.wet),
            None => format!("{name}  polish"),
        };
        marks.label(item.around().get_center(), label, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Material, Mesh, Sky, library::Library};
    use agentengine_core::Vec3;
    use agentengine_world::Transform;

    #[test]
    fn the_outline_follows_only_the_marked_copy() {
        let mut world = World::new();
        let (a, b) = (world.spawn("tile"), world.spawn("stone"));
        let at = Vec3::new(3., 1., -4.);
        world.with(a, Mesh::cube(1.)).with(a, Transform::at(at)).with(b, Mesh::cube(1.));
        world.with(a, Material { polish: true, wet: 0.9, ..Material::default() });
        world.with(b, Material::default());
        let mut stage = Stage::default();
        let library = Library::new(Default::default());
        let places = Places::default();
        let mut overlay = |world: &World| {
            stage.sync((world, &Sky::default()), &places, 1., &[], &library, true);
            let mut marks = Marks::default();
            draw(world, &places, 1., &stage, &mut marks);
            marks
        };
        let marks = overlay(&world);
        assert_eq!(marks.lines.len(), 12);
        assert_eq!(marks.labels.len(), 1);
        assert_eq!(marks.labels[0].0, at);
        assert!(marks.labels[0].1.contains("tile") && marks.labels[0].1.contains("wet 0.90"));
        world.get_mut::<Material>(a).unwrap().polish = false;
        assert_eq!(overlay(&world), Marks::default());
    }
}
