//! The echo of the scene, measured over several pictures.
use super::rays::Rays;
use agentengine_audio::{Bounce, Energy};
use agentengine_core::Vec3;

#[derive(Default)]
pub struct Tracer;

impl Tracer {
    pub fn work(&mut self, _ask: &Rays, _ear: Vec3, _budget: u32) -> Option<(Energy, Vec<Bounce>)> {
        None
    }
}
