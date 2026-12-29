//! Ways to the ear through marked openings, gaps and the walking mesh.
use super::rays::Rays;
use agentengine_core::Vec3;
use agentengine_world::Entity;

/// Where a sound seems to be and how it got there. Distances in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub from: Vec3,
    pub length: f32,
    pub detour: f32,
    pub open: f32,
    pub via: [Option<Entity>; 4],
}

pub trait Finder {
    fn routes(&mut self, ask: &Rays, ear: Vec3, sound: Vec3, range: f32) -> Option<Route>;
}

#[derive(Default)]
pub struct Doors;

impl Finder for Doors {
    fn routes(&mut self, _ask: &Rays, _ear: Vec3, _sound: Vec3, _range: f32) -> Option<Route> {
        None
    }
}
