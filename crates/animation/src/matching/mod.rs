//! States that choose frames of a set of movements.
pub mod cook;

use crate::animator::{Passed, Told};
use crate::clip::Travel;
use crate::machine::Machine;
use crate::{Clip, Graph, Library, Overlay, Parameter, Playing, Pose, Rig, State};
use agentengine_assets::Model;
use agentengine_core::table::Problems;
use agentengine_core::{Fault, Vec3};
use agentengine_reflect::Reflect;
use agentengine_world::World;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What moves the figure over the ground in a matching state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Lead {
    #[default]
    Game,
    Clip,
}

/// A choice of frame. The pose is made again from the cuts, even after a save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub struct Cut {
    pub clip: u16,
    pub time: f64,
    pub since: f64,
}

/// A set of clips with one row of features per frame and bounds for groups of rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motions {
    pub clips: Vec<Arc<Clip>>,
    pub frames: Vec<Frame>,
    pub features: Vec<[i16; 32]>,
    pub small: Vec<[[i16; 32]; 2]>,
    pub large: Vec<[[i16; 32]; 2]>,
    /// Mean and spread divided by weight. One unit of the latter is 4096 in `features`.
    pub scale: [[f32; 2]; 27],
    /// How strongly to prefer staying in the current clip, from 0 to 1.
    pub feel: f32,
}

/// One sample at 30 Hz. Forward is -Z.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub clip: u16,
    pub index: u32,
    pub planted: [bool; 2],
    pub last: bool,
    /// Smoothed place along the clip's path in world space, in metres.
    pub root: Vec3,
    /// Heading along that path in radians, positive to the left.
    pub yaw: f32,
}

/// Where a figure wants to go, with places and headings a third of a second apart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wish {
    pub speed: Vec3,
    pub heading: f64,
    pub path: Option<[(Vec3, f64); 3]>,
}

/// Why a frame won. Costs are for the feet, hips, path and heading, in that order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Why {
    pub frame: u32,
    pub parts: [i64; 4],
    pub others: Vec<(u32, [i64; 4])>,
    pub stayed: bool,
}

impl Library {
    /// Supply the set named by `match`. Replacing it also invalidates compiled graphs.
    pub fn add_motions(&mut self, name: &str, motions: Motions) -> &mut Self {
        self.motions.insert(name.into(), Arc::new(motions));
        self.forget(|_, _, graph| graph.states.values().any(|state| state.r#match == name));
        self
    }

    pub fn motions(&self, name: &str) -> Option<&Motions> {
        self.motions.get(name).map(Arc::as_ref)
    }

    /// The sets in the library, in name order.
    pub fn motion_sets(&self) -> impl Iterator<Item = (&str, &Motions)> {
        self.motions.iter().map(|(name, motions)| (name.as_str(), motions.as_ref()))
    }
}

/// Kept with the state, so choosing and sampling a frame need no lookup by name.
#[derive(Debug)]
pub(crate) struct Matched {
    pub name: String,
    pub lead: Lead,
    pub motions: Option<Arc<Motions>>,
}

pub(crate) fn compile(library: &Library, _name: &str, state: &State, _: &Rig, _: &mut Problems) -> Matched {
    Matched { name: state.r#match.clone(), lead: state.lead, motions: library.motions.get(&state.r#match).cloned() }
}

pub(crate) fn step(
    _: &Machine,
    Matched { name: _name, lead: _lead, motions: _motions }: &Matched,
    _: &mut Playing,
    _: &BTreeMap<String, Parameter>,
    Passed { entity: _entity, tick: _tick, .. }: Passed,
    _: Option<&mut Told>,
    _: &mut Travel,
) {
}

pub(crate) fn left(_: &Matched, _: &Playing) -> f64 {
    f64::INFINITY
}

pub(crate) fn base(_: &Machine, _: &Matched, _: &Playing, _: &mut Pose) {}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn overlay(_: &World, _: &Library, _: &mut Overlay) {}

pub(crate) fn check(_: &State, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
