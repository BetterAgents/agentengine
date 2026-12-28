//! Expressions, looks and the movements of the mouth.
mod mouth;
pub use mouth::{Mouth, MouthHead, SHAPES};

use crate::library::Own;
use crate::machine::Machine;
use crate::pose_order::Above;
use crate::{Graph, Library, Overlay, Pose, Rig};
use agentengine_assets::Model;
use agentengine_core::{Fault, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::World;
use std::collections::BTreeMap;

/// How the controls of a face act on this model.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Rules {
    pub shapes: BTreeMap<String, String>,
    pub bones: BTreeMap<String, Turn>,
    pub moods: BTreeMap<String, BTreeMap<String, f32>>,
}

/// How a control turns a bone, in degrees.
#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Turn {
    pub bone: String,
    pub turn: [f32; 3],
}

/// An expression over the clips, and where the eyes look in the world.
#[derive(Clone, Debug, PartialEq, Component, Reflect)]
#[reflect(default)]
pub struct Face {
    pub mood: String,
    #[reflect(min = 0, max = 1)]
    pub strength: f32,
    pub look: Option<Vec3>,
    #[reflect(min = 0)]
    pub blinks: f32,
    pub says: Option<Saying>,
}

impl Default for Face {
    fn default() -> Self {
        Self { mood: String::new(), strength: 1., look: None, blinks: 1., says: None }
    }
}

/// The name of the recording and the tick of its first sound.
#[derive(Clone, Debug, PartialEq, Eq, Reflect)]
pub struct Saying {
    pub line: String,
    pub began: u64,
}

impl Library {
    /// Every figure speaking this line follows the same keys.
    pub fn add_mouth(&mut self, name: &str, mouth: Mouth) -> &mut Self {
        self.mouths.insert(name.into(), mouth);
        self
    }

    pub fn mouth(&self, name: &str) -> Option<&Mouth> {
        self.mouths.get(name)
    }
}

pub(crate) fn apply(
    _: &Machine,
    Own { above: Above { world: _world, entity: _entity, tick: _tick }, library: _library, .. }: &Own,
    _: &mut Pose,
) {
}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn overlay(_: &World, _: &Library, _: &mut Overlay) {}

pub(crate) fn check(_: &Rules, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
