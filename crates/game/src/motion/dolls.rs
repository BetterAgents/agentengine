//! One sample per physics tick, even off camera. Keep the peaks, not a copy of every limb at every tick.
use super::record::Beat;
use super::{About, Fall, Finding, JointAngle, LimbPeak, Recovery};
use crate::physics::{Body, BodyKind, Character, Collider, Filter, Joint, JointKind, Physics};
use agentengine_animation::{Animator, Doll, DollPhase, Library, Limb, LimbPlan, Overlay};
use agentengine_core::{Tick, Vec3};
use agentengine_world::{Entity, ObservationToken, Transform, World};
use std::collections::{BTreeMap, HashMap};

#[cfg(test)]
mod tests;

const REST: u32 = 360;
const END: f32 = 5.;
const GAP: f64 = 80.;
/// A limb that moves almost a metre in a single tick may have been shot away at handover.
const FAST: f64 = 50.;

/// What can only be seen inside Step::physics. These samples belong to one tick, never to a save.
#[derive(Default)]
pub(crate) struct DollObservation {
    // Reuse the storage, but match each tick against the world on display at its end.
    worlds: Vec<WorldStep>,
}

#[derive(Default)]
struct WorldStep {
    token: Option<ObservationToken>,
    paused: bool,
    lost: Vec<Lost>,
    // Lookups only. The order of measurements comes from the world and the limb plan.
    solved: HashMap<Entity, Solved>,
    // The two ends of each joint that was still held while physics stood still.
    frozen: HashMap<(Entity, Entity), Held>,
    // Only a refusal of the very same request still applies after a game edit.
    refused: HashMap<Entity, Joint>,
}

struct Solved {
    anchors: Option<(Vec3, Vec3)>,
    asleep: bool,
    depth: Option<f64>,
}

struct Lost {
    figure: Entity,
    plan: u64,
    limbs: Vec<Entity>,
    joint: Missing,
}

#[derive(Clone, Debug)]
struct Missing {
    bone: String,
    problem: &'static str,
    angles: Option<(f32, f32)>,
}

const DISCONNECTED: &str = "is missing or disconnected";
const UNFASTENED: &str = "was not fastened by the solver";

fn observed(doll: &Doll) -> bool {
    doll.physical() && matches!(doll.phase, DollPhase::Falling | DollPhase::Lying)
}

fn limb(world: &World, figure: Entity, doll: &Doll, i: usize) -> Option<(Entity, Transform)> {
    let entity = *doll.limbs.get(i)?;
    let tag = world.get::<Limb>(entity)?;
    if tag.of != figure || usize::from(tag.part) != i {
        return None;
    }
    Some((entity, *world.get::<Transform>(entity)?))
}

fn disconnected(world: &World, figure: Entity, doll: &Doll, i: usize, part: &LimbPlan) -> Option<&'static str> {
    let Some((entity, _)) = limb(world, figure, doll, i) else { return Some(DISCONNECTED) };
    if world.parent(entity).is_some() {
        return Some("has a limb attached to another entity");
    }
    if world.has::<Character>(entity) {
        return Some("has a limb driven by a character controller");
    }
    if world.get::<Body>(entity).is_none_or(|b| b.group != Some(figure) || b.kind != BodyKind::Dynamic) {
        return Some("has lost its dynamic body");
    }
    if !world.has::<Collider>(entity) {
        return Some("has lost its collider");
    }
    let parent = part.parent?;
    let connected = world.get::<Joint>(entity).is_some_and(|joint| {
        matches!(joint.kind, JointKind::Limb { .. })
            && joint.to.is_some()
            && joint.to.as_ref() == doll.limbs.get(usize::from(parent))
    });
    (!connected).then_some(DISCONNECTED)
}

// Only unparented limb transforms are in the same space.
fn missing_angles(world: &World, figure: Entity, doll: &Doll, i: usize, part: &LimbPlan) -> Option<(f32, f32)> {
    let (child, here) = limb(world, figure, doll, i)?;
    let (parent, up) = limb(world, figure, doll, usize::from(part.parent?))?;
    (world.parent(child).is_none() && world.parent(parent).is_none())
        .then(|| part.angles(up.rotation.inverse() * here.rotation))
}

impl DollObservation {
    pub(super) fn clear(&mut self) {
        for step in &mut self.worlds {
            step.token = None;
            step.paused = false;
            step.lost.clear();
            step.solved.clear();
            step.frozen.clear();
            step.refused.clear();
        }
    }

    fn sample(&mut self, world: &World) -> &mut WorldStep {
        let token = world.observation_token();
        // Fill the empty slots in order. A second physics call for the same world shares its slot.
        let index =
            self.worlds.iter().position(|step| step.token.is_none_or(|t| t == token)).unwrap_or(self.worlds.len());
        if index == self.worlds.len() {
            self.worlds.push(WorldStep::default());
        }
        let step = &mut self.worlds[index];
        step.token = Some(token);
        step
    }

    fn recorded(&self, world: &World) -> Option<&WorldStep> {
        self.worlds.iter().find(|step| step.token.is_some_and(|token| token == world.observation_token()))
    }

    pub(super) fn lost_joint(&self) -> bool {
        self.worlds.iter().any(|step| !step.lost.is_empty())
    }

    /// A broken chain is discarded before the solver runs. A removed figure has no chain to check.
    pub(crate) fn before(&mut self, world: &World, library: &Library) {
        for (figure, doll) in world.all::<Doll>().filter(|(_, d)| observed(d)) {
            let Some(animator) = world.get::<Animator>(figure) else { continue };
            let Some(plan) = library.doll_plan(&animator.model, &animator.graph).filter(|p| p.id == doll.plan) else {
                continue;
            };
            for (i, part) in plan.limbs.iter().enumerate() {
                let Some(problem) = disconnected(world, figure, doll, i, part) else { continue };
                let Some(bone) = library.rig(&animator.model).and_then(|r| r.skeleton.bones.get(part.bone)) else {
                    break;
                };
                let angles = missing_angles(world, figure, doll, i, part);
                let joint = Missing { bone: bone.name.clone(), problem, angles };
                self.sample(world).lost.push(Lost { figure, plan: plan.id, limbs: doll.limbs.clone(), joint });
                break;
            }
        }
    }

    /// A recording can start in the middle of a freeze. Read the held frames without
    /// counting another solve or replaying sleep, contacts or the initial handover.
    pub(crate) fn frozen(&mut self, world: &World, physics: &Physics) {
        if world.first::<Doll>().is_none() {
            return;
        }
        let token = world.observation_token();
        let step = self.sample(world);
        step.paused = true;
        step.frozen.clear();
        step.refused.clear();
        for (_, doll) in world.all::<Doll>().filter(|(_, d)| observed(d)) {
            for &entity in &doll.limbs {
                let Some(joint) = world.get::<Joint>(entity) else { continue };
                let (Some(parent), JointKind::Limb { axis, .. }) = (joint.to, &joint.kind) else { continue };
                let Some(offsets) = physics.joint_anchors(entity, joint) else {
                    if physics.joint_refused(entity, joint) {
                        step.refused.insert(entity, joint.clone());
                    }
                    continue;
                };
                let held =
                    Held { world: token, axis: *axis, anchor: joint.anchor, to_anchor: joint.to_anchor, offsets };
                step.frozen.insert((entity, parent), held);
            }
        }
    }

    /// Use the solver that actually stepped the limbs. A game can own several.
    pub(crate) fn after(&mut self, world: &World, physics: &Physics) {
        let step = self.sample(world);
        step.paused = false;
        for (_, doll) in world.all::<Doll>().filter(|(_, d)| observed(d)) {
            for &entity in &doll.limbs {
                let asleep = physics.is_asleep(entity);
                let depth = depth(physics, entity);
                // A refused joint can keep both its component and its target.
                let anchors = world.get::<Joint>(entity).and_then(|joint| physics.joint_anchors(entity, joint));
                step.solved.insert(entity, Solved { anchors, asleep, depth });
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Falls {
    last: BTreeMap<Entity, usize>,
    seen: Vec<Observed>,
}

#[derive(Clone, Debug, Default)]
struct Observed {
    fall: Fall,
    plan: u64,
    limbs: Vec<Entity>,
    limit: f32,
    joints: Vec<WatchedJoint>,
    broken: Option<(Missing, u64)>,
    awake: Option<(String, u64)>,
}

#[derive(Clone, Copy, Debug, Default)]
struct WatchedJoint {
    // The start and what is still left of it, separately for swing and each end of the twist.
    start: Option<[f32; 3]>,
    left: [f32; 3],
    held: Option<Held>,
}

/// A freeze leaves the joint fastened. Only the offsets survive, never sleep or contact samples.
#[derive(Clone, Copy)]
struct Held {
    world: ObservationToken,
    axis: Vec3,
    anchor: Vec3,
    to_anchor: Option<Vec3>,
    offsets: (Vec3, Vec3),
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.offsets.fmt(f)
    }
}

fn peak(best: &mut Option<LimbPeak>, bone: &str, tick: u64, size: f64) {
    if best.as_ref().is_none_or(|old| size > old.size) {
        *best = Some(LimbPeak { bone: bone.to_owned(), tick, size });
    }
}

impl Falls {
    fn previous(&self, figure: Entity, plan: u64, limbs: &[Entity], beat: &Beat) -> Option<usize> {
        self.last.get(&figure).copied().filter(|&i| {
            let old = &self.seen[i];
            !beat.broken
                && old.fall.ticks[1].checked_add(1) == Some(beat.tick)
                && old.plan == plan
                && old.limbs == limbs
        })
    }

    pub(super) fn record(
        &mut self,
        world: &World,
        library: &Library,
        observation: Option<&DollObservation>,
        beat: &Beat,
    ) {
        let tick = beat.tick;
        let observation = observation.and_then(|o| o.recorded(world));
        for lost in observation.into_iter().flat_map(|o| &o.lost) {
            if !world.has::<Animator>(lost.figure) {
                continue;
            }
            let broken = (lost.joint.clone(), tick);
            if let Some(i) = self.previous(lost.figure, lost.plan, &lost.limbs, beat) {
                self.seen[i].fall.ticks[1] = tick;
                self.seen[i].broken.get_or_insert(broken);
            } else {
                // Recording may have begun on the very tick that lost the joint.
                self.seen.push(Observed {
                    fall: Fall { name: world.label(lost.figure), ticks: [tick; 2], ..Fall::default() },
                    broken: Some(broken),
                    ..Observed::default()
                });
            }
        }
        for (figure, doll) in world.all::<Doll>().filter(|(_, d)| observed(d)) {
            let Some(animator) = world.get::<Animator>(figure) else { continue };
            let Some(plan) = library.doll_plan(&animator.model, &animator.graph) else { continue };
            if doll.plan != plan.id {
                continue;
            }
            let Some(rig) = library.rig(&animator.model) else { continue };
            let lying = doll.phase == DollPhase::Lying;
            let previous = self.previous(figure, plan.id, &doll.limbs, beat).filter(|&i| {
                let old = &self.seen[i];
                (lying || old.fall.rest_tick.is_none() && old.fall.steps <= doll.since)
                    && old.joints.len() == plan.limbs.len()
            });
            let index = previous.unwrap_or_else(|| {
                let index = self.seen.len();
                self.last.insert(figure, index);
                self.seen.push(Observed {
                    fall: Fall { name: world.label(figure), ticks: [tick; 2], ..Fall::default() },
                    plan: plan.id,
                    limbs: doll.limbs.clone(),
                    joints: vec![WatchedJoint::default(); plan.limbs.len()],
                    limit: if animator.model == "mannequin" { 40. } else { 25. },
                    ..Observed::default()
                });
                index
            });
            let own = &mut self.seen[index];
            let fall = &mut own.fall;
            fall.ticks[1] = tick;
            if lying && fall.rest_tick.is_none() {
                fall.rest_tick = Some(tick);
                if previous.is_some() {
                    fall.steps = fall.steps.saturating_add(1);
                    fall.rest_s = Some(f64::from(fall.steps) * Tick::DT);
                }
            } else if !lying {
                fall.steps = doll.since;
            }

            let token = world.observation_token();
            let mut remaining = 0_f32;
            let place = |i| limb(world, figure, doll, i);
            for (i, part) in plan.limbs.iter().enumerate() {
                let watch = &mut own.joints[i];
                let old = watch.held.take();
                let Some(bone) = rig.skeleton.bones.get(part.bone).map(|bone| bone.name.as_str()) else { continue };
                let broken = |problem, angles| (Missing { bone: bone.to_owned(), problem, angles }, tick);
                // During a freeze there is no pre-solve check. Inspect the structure on display,
                // even if the solver still holds the old joint and both transforms remain.
                if observation.is_some_and(|step| step.paused)
                    && let Some(problem) = disconnected(world, figure, doll, i, part)
                {
                    own.broken.get_or_insert_with(|| broken(problem, missing_angles(world, figure, doll, i, part)));
                    continue;
                }
                let Some((entity, here)) = place(i) else {
                    own.broken.get_or_insert_with(|| broken(DISCONNECTED, None));
                    continue;
                };
                if let Some(body) = world.get::<Body>(entity) {
                    peak(&mut fall.speed, bone, tick, body.velocity.length());
                }
                let solved = observation.and_then(|o| o.solved.get(&entity));
                if let Some(solved) = solved {
                    if lying && !solved.asleep {
                        own.awake.get_or_insert_with(|| (bone.to_owned(), tick));
                    }
                    if let Some(depth) = solved.depth {
                        peak(&mut fall.sank, bone, tick, depth * 1e3);
                    }
                }
                let Some((parent, up)) = part.parent.and_then(|p| place(usize::from(p))) else { continue };
                // Starting a watch during a freeze can show age one for a solve that happened earlier.
                let first = previous.is_none() && !lying && doll.since == 1 && solved.is_some();
                let relative = up.rotation.inverse() * here.rotation;
                let joint = world.get::<Joint>(entity).filter(|joint| joint.to == Some(parent));
                if let Some(joint @ Joint { anchor, to_anchor, kind: JointKind::Limb { aim, axis, .. }, .. }) = joint {
                    // The solver bakes the scale at fastening and can choose the parent offset itself.
                    // A new solve supersedes the old frames even when it refused the joint.
                    watch.held = if let Some(solved) = solved {
                        solved.anchors.map(|offsets| Held {
                            world: token,
                            axis: *axis,
                            anchor: *anchor,
                            to_anchor: *to_anchor,
                            offsets,
                        })
                    } else {
                        // Only a tick without a physics observation can reuse the previous frames.
                        let held = match observation {
                            Some(step) => step.frozen.get(&(entity, parent)).copied(),
                            None => old,
                        };
                        held.filter(|h| {
                            h.world == token && h.axis == *axis && h.anchor == *anchor && h.to_anchor == *to_anchor
                        })
                    };
                    if let Some(Held { offsets: (anchor, other), .. }) = watch.held {
                        let rigid = |place: Transform| place.scaled(Vec3::ONE).matrix();
                        let gap = (rigid(here) * anchor).distance_to(rigid(up) * other) * 1e3;
                        peak(&mut fall.gap, bone, tick, gap);
                        if lying {
                            peak(&mut fall.rest_gap, bone, tick, gap);
                        }
                    } else if solved.is_some()
                        || observation
                            .is_some_and(|step| step.refused.get(&entity).is_some_and(|old| old.same_request(joint)))
                    {
                        own.broken.get_or_insert_with(|| broken(UNFASTENED, Some(part.angles(relative))));
                    }
                    // Waking resets the clock, but the motor still holds the original handover pose.
                    if first && !doll.resumed {
                        let start = part.excess(*aim);
                        watch.start = Some(start);
                        watch.left = start;
                    }
                } else {
                    own.broken.get_or_insert_with(|| broken(DISCONNECTED, Some(part.angles(relative))));
                }
                let outside = part.excess(relative);
                for (side, raw) in outside.into_iter().enumerate() {
                    let initial = watch.start.map(|start| start[side]);
                    let left = &mut watch.left[side];
                    if initial.is_some_and(|start| start > 0.) {
                        remaining = remaining.max(raw);
                    }
                    // An excursion that has already shrunk cannot grow back for free.
                    *left = left.min(raw);
                    let credit = if !lying && fall.steps <= 12 { *left } else { 0. };
                    let angle = Angle { part, bone, tick, side, initial, over: raw, added: raw - credit };
                    if first {
                        if let Some(over) = initial {
                            Angle { over, added: 0., ..angle }.peak(&mut fall.initial);
                        }
                        angle.peak(&mut fall.first);
                    }
                    angle.peak(&mut fall.angle);
                    if angle.added > fall.added.as_ref().map_or(0., |a| a.added) {
                        fall.added = Some(angle.detail());
                    }
                    if fall.steps > 6 || lying {
                        angle.peak(&mut fall.after_six);
                    }
                    if lying {
                        angle.peak(&mut fall.rest_angle);
                    }
                }
            }
            if fall.initial.is_some() && own.broken.is_none() {
                let now = Recovery { tick, steps: fall.steps };
                if remaining < 25. {
                    fall.under_25.get_or_insert(now);
                }
                if remaining < END {
                    fall.under_5.get_or_insert(now);
                }
            }
        }
    }

    pub(super) fn judge(self, findings: &mut Vec<Finding>) -> Vec<Fall> {
        self.seen.into_iter().map(|seen| seen.judge(findings)).collect()
    }
}

#[derive(Clone, Copy)]
struct Angle<'a> {
    part: &'a LimbPlan,
    bone: &'a str,
    tick: u64,
    side: usize,
    over: f32,
    initial: Option<f32>,
    added: f32,
}

impl Angle<'_> {
    fn peak(self, best: &mut Option<JointAngle>) {
        if self.over > best.as_ref().map_or(0., |old| old.over) {
            *best = Some(self.detail());
        }
    }

    fn detail(self) -> JointAngle {
        let Self { part, bone, tick, side, over, initial, added } = self;
        let axis = if side == 0 { "swing" } else { "twist" };
        let limit = [part.swing, part.twist[0], part.twist[1]][side];
        let degrees = if side == 1 { limit - over } else { limit + over };
        JointAngle { bone: bone.into(), tick, axis, degrees, limit, over, initial, added }
    }
}

pub(crate) fn doll_overlay(world: &World, library: &Library) -> Overlay {
    let mut out = Overlay::default();
    agentengine_animation::doll::overlay_with(world, library, &mut out, |entity, here| {
        world.get::<Collider>(entity)?.capsule_at(here)
    });
    out
}

/// The deepest supporting face of any part. Inspect the same shapes and layer
/// masks that stopped the limb, even when a wall and the floor share a collider.
fn depth(physics: &Physics, limb: Entity) -> Option<f64> {
    let mut deepest: Option<f64> = None;
    physics.penetrations(limb, None, &Filter::all().still(), |_, normal, distance| {
        if normal.y > 0.5 {
            deepest = Some(f64::from(distance).max(deepest.unwrap_or_default()));
        }
    });
    deepest
}

impl Observed {
    fn judge(self, findings: &mut Vec<Finding>) -> Fall {
        let fall = self.fall;
        let mut bad = |fault, tick, size, unit, what, cause: &str, fix: &str| {
            findings.push(Finding {
                about: About::Dolls,
                bad: true,
                fault,
                entity: fall.name.clone(),
                ticks: [tick; 2],
                size,
                unit,
                what,
                cause: cause.into(),
                fix: fix.into(),
            });
        };
        if let Some((Missing { bone, problem, angles }, tick)) = self.broken {
            let measured =
                angles.map_or_else(String::new, |(swing, twist)| format!(", swing {swing:.1}°, twist {twist:.1}°"));
            let fix = if problem == UNFASTENED {
                "check `physics/problems` for this limb and correct the joint axis, anchors or limits"
            } else {
                "keep each limb as a separate dynamic body with its collider and joint until the figure gets up"
            };
            bad(
                "broken",
                tick,
                1.,
                "joint",
                format!("the joint at `{bone}` {problem}{measured}"),
                "the limb no longer belongs to an intact chain of bodies",
                fix,
            );
        }
        // The handover explains a peak. Every solved pose must still respect the limit.
        let moving = fall.angle.as_ref().filter(|a| a.over >= self.limit);
        let rest = fall.rest_angle.as_ref().filter(|a| a.over >= END);
        if let Some(a) = rest.or(moving) {
            let when = if rest.is_some() { "at rest" } else { "in the fall" };
            let what = format!(
                "{} of `{}` reaches {:.1}°, {:.1}° past its {:.1}° limit {when}",
                a.axis, a.bone, a.degrees, a.over, a.limit,
            );
            bad(
                "angle",
                a.tick,
                f64::from(a.over),
                "degrees",
                what,
                "the joint went outside the range learned from the clips or set in the graph",
                "look at the `dolls` overlay, check this bone in `[doll.limits]` and move the blow closer to the body",
            );
        }
        let rest = fall.rest_gap.as_ref().filter(|g| g.size >= f64::from(END));
        if let Some(gap) = rest.or_else(|| fall.gap.as_ref().filter(|g| g.size >= GAP)) {
            let when = if rest.is_some() { "at rest" } else { "in the fall" };
            bad(
                "gap",
                gap.tick,
                gap.size,
                "mm",
                format!("a gap of {:.1} mm at `{}` {when}", gap.size, gap.bone),
                "the two anchors of the joint are apart",
                "check the anchors and the starting pose for a limb caught in a wall or another body",
            );
        }
        if let Some(depth) = fall.sank.as_ref().filter(|d| d.size >= GAP) {
            bad(
                "sank",
                depth.tick,
                depth.size,
                "mm",
                format!("`{}` sank {:.1} mm into the ground", depth.bone, depth.size),
                "a limb capsule reaches far into a solid surface",
                "look at `dolls` and `physics` together and start the fall clear of the ground",
            );
        }
        if let Some(speed) = fall.speed.as_ref().filter(|s| s.size >= FAST) {
            bad(
                "flew",
                speed.tick,
                speed.size,
                "m/s",
                format!("`{}` flew at {:.1} m/s", speed.bone, speed.size),
                "the limb is moving unusually fast for a fall",
                "check the speed at handover and the impulse in newton seconds against the mass in kilograms",
            );
        }
        if let Some((bone, tick)) = self.awake {
            bad(
                "awake",
                tick,
                1.,
                "limb",
                format!("`{bone}` is still awake while the figure lies"),
                "the solver and the figure disagree about rest",
                "check for another body pushing this limb and keep stepping the physics",
            );
        } else if fall.rest_tick.is_none() && fall.steps >= REST {
            bad(
                "awake",
                fall.ticks[1],
                f64::from(fall.steps) * Tick::DT,
                "s",
                "still falling after 6 s".into(),
                "the limbs have not come to rest",
                "check for ground below the figure and call `step.physics` once per tick",
            );
        }
        fall
    }
}
