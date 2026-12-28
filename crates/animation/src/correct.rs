//! Shapes that follow the final angles of the bones.
use crate::machine::Machine;
use crate::{Graph, Library, Overlay, Pose, Rig};
use agentengine_assets::Model;
use agentengine_core::Fault;
use agentengine_reflect::Reflect;
use agentengine_world::World;
use std::collections::BTreeMap;

/// Each named table in `[correct]` adds one morph weight.
pub type Rules = BTreeMap<String, Corrective>;

#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Corrective {
    pub bone: String,
    pub shape: String,
    /// Degrees at which the shape begins and reaches full strength.
    pub bend: [f32; 2],
}

pub(crate) fn apply(_: &Machine, _: &mut Pose) {}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn overlay(_: &World, _: &Library, _: &mut Overlay) {}

pub(crate) fn check(_: &Rules, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
