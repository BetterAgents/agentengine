//! Ways around the edge of a wall.
use super::rays::Rays;
use super::ways::{Finder, Route};
use agentengine_core::Vec3;

#[derive(Default)]
pub struct Gaps;

impl Finder for Gaps {
    fn routes(&mut self, _ask: &Rays, _ear: Vec3, _sound: Vec3, _range: f32) -> Option<Route> {
        None
    }
}
