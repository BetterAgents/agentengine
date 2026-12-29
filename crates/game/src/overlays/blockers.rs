use super::{Marks, Places, Stage, World};
use crate::{BlocksLight, probes::blockers, stage::hidden};
use agentengine_core::Color;

pub(super) fn draw(world: &World, places: &Places, weight: f64, _stage: &Stage, marks: &mut Marks) {
    for (entity, mark) in world.all::<BlocksLight>() {
        if hidden(world, entity) {
            continue;
        }
        let at = places.global(world, entity, weight);
        let Ok(boxes) = blockers::boxes(world, entity, at, mark) else { continue };
        let ink = Color::rgb(0.12, 0.95, 1.);
        for (place, half) in &boxes {
            marks.cuboid(*place, -*half, *half, ink);
        }
        marks.label(at.origin, format!("{} ×{}", world.label(entity), boxes.len()), ink);
    }
}
