//! Ways marked on the walking mesh.
use super::rays::Rays;
use super::ways::{Finder, Route};
use agentengine_core::Vec3;

#[derive(Default)]
pub struct Mesh;

impl Finder for Mesh {
    fn routes(&mut self, _ask: &Rays, _ear: Vec3, _sound: Vec3, _range: f32) -> Option<Route> {
        None
    }
}
