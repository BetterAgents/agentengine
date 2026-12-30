//! Limbs that follow a figure or take over from its clips.
mod fall;
mod floor;
mod guest;
mod plan;
mod rise;
mod tell;

#[doc(hidden)]
pub use rise::{Fallen, RiseFrame};

use crate::library::Own;
use crate::machine::Machine;
use crate::{Graph, Library, Names, Overlay, Pose, Rig};
use agentengine_assets::Model;
use agentengine_core::{Fault, Quat, Vec3};
use agentengine_reflect::{Component, Reflect, StateHash};
use agentengine_world::{Entity, Transform, World};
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
    /// Start a fall only when fewer than this many figures in the world are falling.
    #[reflect(added)]
    pub limit: u32,
    pub leave_out: Names,
    pub limits: BTreeMap<String, Limit>,
}

impl Default for Rules {
    fn default() -> Self {
        Self { mass: 70., tone: 20., limit: 8, leave_out: Names::default(), limits: BTreeMap::new() }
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
    /// Differences from the pose of the clip, for getting up. On a guest that is shown the fall of
    /// its host, the rotations of the limbs in the world, in plan order.
    pub kept: Vec<[f32; 4]>,
    pub hips: Vec3,
    pub clip: String,
    pub problem: String,
    /// In plan order. Limbs live at the top of the world, outside the figure.
    #[reflect(added, memory)]
    pub limbs: Vec<Entity>,
    /// The pose saved between the request and the next physics step.
    #[reflect(added, memory)]
    pub start: Option<DollStart>,
    /// Which model, graph and physical plan these limbs belong to.
    #[reflect(added, memory)]
    pub plan: u64,
    /// A wake is waiting for a free place, or has started a fall without replaying the original tone.
    #[reflect(added, memory)]
    pub resumed: bool,
    /// A physics event waiting for the animator to clear the preceding tick.
    #[reflect(added, memory)]
    pub notice: String,
    /// Only on such a guest: where each limb after the first sits on its parent, in the frame of the parent.
    #[reflect(skip)]
    pub anchors: Vec<Vec3>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum DollPhase {
    #[default]
    Held,
    Falling,
    Lying,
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
    /// Stable identity of the mapping and its physical settings, assigned on installation.
    pub id: u64,
    pub limbs: Vec<LimbPlan>,
    /// Pairs of limbs that do not collide.
    pub apart: Vec<(u16, u16)>,
    pub notes: Vec<String>,
    /// What the ground holds up while the figure stands up again. It is worked out on installation too.
    pub skin: Skin,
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub struct Blow {
    pub way: Vec3,
    pub at: Vec3,
}

pub(crate) type LimbVersions = (u64, u64, [u64; 5]);

impl Library {
    /// Whether any graph asks for physical limbs.
    pub fn has_doll_plans(&self) -> bool {
        self.dolls.values().any(|graphs| !graphs.is_empty())
    }

    /// Supply the plan once, after loading the model's own and shared clips.
    pub fn add_doll_plan(&mut self, model: &str, graph: &str, mut plan: DollPlan) -> &mut Self {
        let mut id = StateHash::new();
        id.bytes(model.as_bytes());
        id.bytes(graph.as_bytes());
        // A reloaded graph can keep all the bone names but change a joint
        // limit. Never combine new corrections with the old solver's joints.
        let rig = self.rig(model);
        id.word(plan.limbs.len() as u64);
        for part in &plan.limbs {
            id.word(part.bone as u64);
            id.word(part.parent.map_or(0, |p| u64::from(p) + 1));
            if let Some(bone) = rig.and_then(|rig| rig.skeleton.bones.get(part.bone)) {
                id.bytes(bone.name.as_bytes());
            }
            [part.a, part.b, part.axis].hash_state(&mut id);
            part.middle.hash_state(&mut id);
            [part.radius, part.mass, part.inertia, part.swing].hash_state(&mut id);
            part.twist.hash_state(&mut id);
        }
        for &(a, b) in &plan.apart {
            id.word((u64::from(a) << 16) | u64::from(b));
        }
        plan.id = id.finish().max(1);
        if let Some((rig, hips)) = rig.zip(plan.limbs.first()) {
            plan.skin = Skin::new(rig, hips.bone);
        }
        self.dolls.entry(model.into()).or_default().insert(graph.into(), plan);
        self
    }

    pub fn doll_plan(&self, model: &str, graph: &str) -> Option<&DollPlan> {
        self.dolls.get(model)?.get(graph)
    }

    /// Reuse a successful ownership check while the limb columns and the
    /// corresponding bodies, joints and colliders are unchanged. The caller
    /// still checks each figure's current animator, plan and carrier.
    #[doc(hidden)]
    pub fn checked_limbs(&self, world: &World, parts: [u64; 5], check: impl FnOnce() -> bool) -> bool {
        let versions = (world.version::<Doll>(), world.version::<Limb>(), parts);
        let seen = || self.limbs_checked.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *seen() == Some(versions) {
            return true;
        }
        if !check() {
            return false;
        }
        *seen() = Some(versions);
        true
    }
}

/// What is needed to continue a fall that has not reached the solver yet.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
pub struct DollStart {
    /// World transforms at the instant of the request, including root travel.
    pub before: Vec<Transform>,
    pub blow: Blow,
    /// A real animation step may leave exactly the same pose.
    #[reflect(added, memory)]
    pub advanced: bool,
    /// The first frame's origin plus any travel applied by the clip itself.
    /// Other movement between samples can already include the ground's carry.
    #[reflect(added, memory)]
    pub origin: Vec3,
}

impl Doll {
    /// The limbs now control the whole figure, including its feet.
    pub fn physical(&self) -> bool {
        !self.limbs.is_empty() && matches!(self.phase, DollPhase::Falling | DollPhase::Lying)
    }

    /// A replaced graph or a streamed-out body must not move a different bone.
    pub fn intact(&self, world: &World, figure: Entity, plan: &DollPlan) -> bool {
        self.plan == plan.id
            && self.limbs.len() == plan.limbs.len()
            && self.limbs.iter().enumerate().all(|(i, &entity)| {
                world.get::<Limb>(entity).is_some_and(|tag| tag.of == figure && usize::from(tag.part) == i)
                    && world.has::<Transform>(entity)
                    && world.parent(entity).is_none()
            })
    }
}

/// Whether the clip that it stands up with has not ended yet.
pub(crate) fn rises(world: &World, entity: Entity) -> bool {
    world.get::<Doll>(entity).is_some_and(|doll| doll.phase == DollPhase::Rising)
}

pub(crate) fn on_ground(world: &World, entity: Entity) -> bool {
    world.get::<Doll>(entity).is_some_and(|doll| doll.sampled() || doll.physical())
}

pub(crate) fn apply(machine: &Machine, own: &Own, pose: &mut Pose) {
    if own.library.dolls.is_empty() {
        return;
    }
    let (world, entity) = (own.above.world, own.above.entity);
    let Some(doll) = world.get::<Doll>(entity) else {
        return;
    };
    let Some(animator) = world.get::<crate::Animator>(entity) else {
        return;
    };
    if let Some(plan) = own.library.doll_plan(&animator.model, &animator.graph)
        && plan.id == doll.plan
    {
        if doll.sampled() {
            guest::apply(&machine.rig.skeleton, own, pose, doll, plan);
        } else if !doll.physical() {
            rise::apply(&machine.rig.skeleton, plan, doll, animator, pose, |alone| machine.body_pose(alone, own));
        } else if doll.intact(world, entity, plan) {
            fall::apply(&machine.rig.skeleton, own, pose, doll, plan);
        }
    }
}

pub use floor::Skin;
pub use plan::MAX_LIMBS;
pub use tell::overlay_with;
pub(crate) use tell::{overlay, tell};

pub(crate) fn check(rules: &Rules, rig: &Rig) -> Vec<Fault> {
    let mut faults = Vec::new();
    let skeleton = &rig.skeleton;
    if !rules.mass.is_finite() || rules.mass < 0.000001 {
        faults.push(Fault::new("the mass of the doll is invalid").fix("give a positive mass in kilograms"));
    }
    if !rules.tone.is_finite() || rules.tone < 0. {
        faults.push(Fault::new("the tone of the doll is invalid").fix("give a finite, nonnegative stiffness"));
    }
    for name in rules.leave_out.0.iter().chain(rules.limits.keys()) {
        if skeleton.find(name).is_none() {
            let advice = skeleton.advice(name);
            faults.push(
                Fault::new(format!("the doll names a missing bone `{name}`"))
                    .fix(format!("choose a bone of this model. {advice}")),
            );
        }
    }
    for (name, limit) in &rules.limits {
        if let Some(swing) = limit.swing
            && !(0. ..=180.).contains(&swing)
        {
            faults.push(
                Fault::new(format!("the swing for `{name}` is {swing}")).fix("give an angle from 0 to 180 degrees"),
            );
        }
        if let Some([low, high]) = limit.twist
            && (!(-180. ..=180.).contains(&low) || !(low..=180.).contains(&high))
        {
            faults.push(
                Fault::new(format!("the twist limits for `{name}` are [{low}, {high}]"))
                    .fix("give two angles from -180 to 180 degrees, smaller first"),
            );
        }
    }
    faults
}
