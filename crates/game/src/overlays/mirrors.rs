//! The same axis-aligned volume and capture eye the surface shader receives.
use super::{Marks, Places, Stage, World};
use agentengine_core::{Color, Transform3D, Vec3};
use agentengine_world::Entity;

pub(super) fn draw(world: &World, places: &Places, weight: f64, _stage: &Stage, marks: &mut Marks) {
    let mut env = agentengine_render::Environment::default();
    crate::stage::lighting::boxes(&mut env, world, places, weight, &mut Vec::new());
    let Some(mirrors) = env.mirrors else { return };
    let edge = Color::rgb(0.15, 0.9, 1.);
    let center = Color::rgb(1., 0.76, 0.2);
    for room in mirrors.rooms {
        let point = |p: [f64; 3]| Vec3::from(p.map(|v| v as f32));
        let [low, high] = room.bounds.map(point);
        marks.cuboid(Transform3D::IDENTITY, low, high, edge);
        let border = Vec3::splat(room.soft);
        marks.cuboid(Transform3D::IDENTITY, low + border, high - border, edge.with_alpha(0.35));
        let eye = point(room.eye);
        for axis in [Vec3::RIGHT, Vec3::UP, Vec3::BACK] {
            let step = axis * f64::from(room.soft.min(0.2));
            marks.line(eye - step, eye + step, center);
        }
        let name = world.label(Entity::from_bits(room.key));
        let size = high - low;
        marks.label(eye, format!("{name} ({})  {:.1} × {:.1} × {:.1} m", room.key, size.x, size.y, size.z), center);
    }
}
