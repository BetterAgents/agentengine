//! How a figure bends its mesh. Extra joints belong to the picture alone.
use crate::{Figure, Graph, Library, Overlay, Pose, Rig, Shown};
use agentengine_assets::Model;
use agentengine_core::{Fault, Transform3D};
use agentengine_reflect::Reflect;
use agentengine_world::World;
use std::sync::Arc;

/// How to blend the joints of a vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Skin {
    #[default]
    Linear,
    Dual,
    Mixed,
}

/// Only a graph that asks for extra joints needs its own copy of the rig.
pub(crate) fn prepare(_: &mut Arc<Rig>, _: &Figure) {}

pub(crate) fn apply(_: &Rig, _: &Pose, _: &[Transform3D], _: &mut Shown) {}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn overlay(_: &World, _: &Library, _: &mut Overlay) {}

pub(crate) fn check(_: &Figure, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
