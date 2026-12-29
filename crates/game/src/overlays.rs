//! Overlays for the light of a scene.
use crate::{Marks, places::Places, stage::Stage};
use agentengine_world::World;

mod blockers;
pub(crate) mod cover;
mod mirrors;
mod motion;
mod polish;
mod rays;
mod soft_shadows;
mod textures;

pub(crate) fn draw(name: &str, world: &World, places: &Places, weight: f64, stage: &Stage, marks: &mut Marks) {
    let draw = match name {
        "soft-shadows" => soft_shadows::draw,
        "mirrors" => mirrors::draw,
        "polish" => polish::draw,
        "blockers" => blockers::draw,
        "motion" => motion::draw,
        "rays" => rays::draw,
        "textures" => textures::draw,
        _ => return,
    };
    draw(world, places, weight, stage, marks);
}
