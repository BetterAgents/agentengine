//! Limbs that follow a figure or take over from its clips.
use crate::library::Own;
use crate::machine::Machine;
use crate::{Graph, Library, Names, Overlay, Pose, Rig};
use agentengine_assets::Model;
use agentengine_core::{Fault, Quat, Vec3};
use agentengine_reflect::{Component, Reflect};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

/// What the graph asks for in `[doll]`.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Rules {
    /// Kilograms for the whole figure.
    #[reflect(min = 0.000001)]
    pub mass: f32,
    #[reflect(min = 0)]
    pub tone: f32,
    pub leave_out: Names,
    pub limits: BTreeMap<String, Limit>,
}

impl Default for Rules {
    fn default() -> Self {
        Self { mass: 70., tone: 20., leave_out: Names::default(), limits: BTreeMap::new() }
    }
}

/// In degrees. What is left out comes from the clips.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Limit {
    #[reflect(min = 0, max = 180)]
    pub swing: Option<f32>,
    pub twist: Option<[f32; 2]>,
}

/// What the figure remembers while its limbs move as bodies.
#[derive(Clone, Debug, Default, PartialEq, Component, Reflect)]
#[reflect(default)]
pub struct Doll {
    pub phase: DollPhase,
    /// Ticks since the phase began.
    pub since: u32,
    pub quiet: u32,
    pub grips: Vec<f32>,
    /// Differences from the pose of the clip, for getting up.
    pub kept: Vec<[f32; 4]>,
    pub hips: Vec3,
    pub clip: String,
    pub problem: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum DollPhase {
    #[default]
    Held,
    Falling,
    Lying,
    Gathering,
    Rising,
}

/// On a separate entity for each limb, pointing back to its figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Component, Reflect)]
pub struct Limb {
    pub of: Entity,
    pub part: u16,
}

/// What is shared by all figures with the same model and graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DollPlan {
    pub limbs: Vec<LimbPlan>,
    /// Pairs of limbs that do not collide.
    pub apart: Vec<(u16, u16)>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimbPlan {
    pub bone: usize,
    pub parent: Option<u16>,
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    pub mass: f32,
    pub inertia: f32,
    pub middle: Quat,
    pub axis: Vec3,
    pub swing: f32,
    pub twist: [f32; 2],
}

/// An impulse in newton seconds and where in the world it hits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blow {
    pub way: Vec3,
    pub at: Vec3,
}

impl Library {
    /// Supply the plan once, after loading the model's own and shared clips.
    pub fn add_doll_plan(&mut self, model: &str, graph: &str, plan: DollPlan) -> &mut Self {
        self.dolls.entry(model.into()).or_default().insert(graph.into(), plan);
        self
    }

    pub fn doll_plan(&self, model: &str, graph: &str) -> Option<&DollPlan> {
        self.dolls.get(model)?.get(graph)
    }
}

pub(crate) fn apply(_: &Machine, _: &Own, _: &mut Pose) {}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn overlay(_: &World, _: &Library, _: &mut Overlay) {}

pub(crate) fn check(_: &Rules, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
