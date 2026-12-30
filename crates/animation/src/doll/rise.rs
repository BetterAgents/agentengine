//! Give the limbs back to the animator without losing the last physical pose.
use super::floor::Way;
use super::{Doll, DollPhase, DollPlan, LimbPlan, fall};
use crate::animator::cover;
use crate::library::Own;
use crate::machine::Machine;
use crate::space::{self, unit};
use crate::{Animator, Library, Playing, Pose, Skeleton};
use agentengine_core::{Fault, Quat, Result, Tick, Transform3D, Vec3, math::real};
use agentengine_world::{Entity, Transform, World};

/// The seconds in which the difference fades, and the metres it may move a joint in a tick meanwhile. The longest
/// fade is for limbs that lie so differently that even more time would look like gliding.
pub(super) const FADE: [f64; 2] = [0.4, 2.2];
const STEP: f64 = 0.025;

/// A physical pose, and where the wearer was meanwhile.
#[doc(hidden)]
pub struct Fallen {
    frame: Transform3D,
    pose: Pose,
}

/// How to place the wearer over its limbs, and the clip that it gets.
#[doc(hidden)]
pub struct RiseFrame {
    entity: Entity,
    tick: u64,
    pub clip: String,
    /// About the vertical axis, for the whole wearer.
    pub turn: Quat,
    /// Where the clip has the hips before that turn.
    pub hip: Vec3,
    /// How high the hips stand.
    pub height: f64,
    /// A point of the ground under the wearer, and the way up from there.
    pub ground: Option<[Vec3; 2]>,
    /// How far the limbs are from the first pose of the clip, in square metres.
    far: f64,
    /// How well the side on which the hips lie agrees, from -1 to 1.
    side: f64,
    player: Animator,
    fade: f64,
}

fn candidates(machine: &Machine) -> impl Iterator<Item = &str> {
    machine.rig.clips.iter().enumerate().filter_map(|(index, clip)| {
        let name = clip.name.as_str();
        if !name.starts_with("rise") || duration(machine, name).is_none() {
            return None;
        }
        let state = machine.states.get(machine.find(name)?)?;
        (state.layer.is_empty() && matches!(&*state.clips, [(i, _)] if *i == index)).then_some(name)
    })
}

fn duration(machine: &Machine, name: &str) -> Option<f64> {
    let state = machine.states.get(machine.find(name)?)?;
    let length = machine.clips.get(state.clips.first()?.0)?.length;
    (state.speed > 0. && length > 0. && length.is_finite()).then_some(length)
}

impl Library {
    /// Check the request now. Which clip it is decides the pose in which the fall comes to rest.
    #[doc(hidden)]
    pub fn rise_clip(&self, animator: &Animator) -> Result<String> {
        let machine = self.machine(&animator.model, &animator.graph)?;
        if let Some(name) = candidates(&machine).min() {
            return Ok(name.to_owned());
        }
        let names = machine.rig.clips.iter().map(|clip| clip.name.as_str()).collect::<Vec<_>>();
        let list = if names.is_empty() { "none".into() } else { names.join(", ") };
        Err(Fault::new(format!("{} has no clip to stand up with. Its clips are: {list}", animator.model))
            .fix("add a clip named `rise`, or call `stand_up(\"idle\", 0.6)` with a standing state"))
    }

    /// Capture before changing either the wearer or the limb entities.
    #[doc(hidden)]
    pub fn fallen(&self, world: &World, figure: Entity, doll: &Doll, tick: u64) -> Option<Fallen> {
        let a = world.get::<Animator>(figure)?;
        let plan = self.doll_plan(&a.model, &a.graph)?;
        let m = self.machine(&a.model, &a.graph).ok()?;
        let own = Own::of(world, figure, self, tick);
        let mut pose = m.body_pose(a, &own);
        fall::apply(&m.rig.skeleton, &own, &mut pose, doll, plan);
        Some(Fallen { frame: own.place, pose })
    }

    /// Who lies gets the clip that begins closest to it, or the state that the game has named itself.
    #[doc(hidden)]
    pub fn rise_frame(&self, world: &World, figure: Entity, doll: &Doll, tick: u64) -> Option<RiseFrame> {
        let a = world.get::<Animator>(figure)?;
        let m = self.machine(&a.model, &a.graph).ok()?;
        let plan = self.doll_plan(&a.model, &a.graph)?;
        if !doll.intact(world, figure, plan) {
            return None;
        }
        let own = Own { feet: None, ..Own::of(world, figure, self, tick) };
        let actual = doll.limbs.iter().map(|&e| world.get::<Transform>(e).copied()).collect::<Option<Vec<_>>>()?;
        if a.down { closest_start(&m, &own, plan, &actual) } else { frame_at(&m, &own, plan, &actual, &doll.clip) }
    }
}

// The clip whose first pose is the closest, so that the fade has the least to do. The hips alone would not tell: who lies
// on its side with twisted hips would turn over in the air. Ties go to the first name.
fn closest_start(machine: &Machine, own: &Own, plan: &DollPlan, actual: &[Transform]) -> Option<RiseFrame> {
    let frames: Vec<_> = candidates(machine).filter_map(|name| frame_at(machine, own, plan, actual, name)).collect();
    // Only who has no clip for its side is told to get one.
    let side = frames.iter().map(|frame| frame.side).fold(-1., f64::max);
    let best = frames.into_iter().min_by(|a, b| a.far.total_cmp(&b.far).then_with(|| a.clip.cmp(&b.clip)))?;
    Some(RiseFrame { side, ..best })
}

/// The square metres between the limbs of a clip and those that lie there, seen from the hips and with `turn` between
/// them. A limb that is tilted or rolled counts as far as that moves its other end.
fn distance(limbs: &[LimbPlan], target: &[Transform3D], actual: &[Transform], turn: Quat) -> Option<f64> {
    let (a, b) = (target.first()?.origin, actual.first()?.position);
    let one = |((limb, t), p): ((&LimbPlan, &Transform3D), &Transform)| {
        let scale = t.basis.get_scale().abs();
        let thick = 2. * f64::from(limb.radius * scale.x.max(scale.y).max(scale.z));
        let long = (*t * limb.a).distance_to(*t * limb.b) + thick;
        let up = unit(t.basis.get_rotation_quaternion()).inverse() * Vec3::UP;
        let tilt = up.distance_squared_to(p.rotation.inverse() * Vec3::UP);
        (turn * (t.origin - a)).distance_squared_to(p.position - b) + long * long * tilt
    };
    Some(limbs.iter().zip(target).zip(actual).map(one).sum())
}

fn frame_at(machine: &Machine, own: &Own, plan: &DollPlan, actual: &[Transform], name: &str) -> Option<RiseFrame> {
    let mut player = own.above.world.get::<Animator>(own.above.entity)?.clone();
    // Who names a clip to stand up with wants to get up with it, and that takes its time.
    let manual = !player.down && !candidates(machine).any(|clip| clip == name);
    // Calling stand_up on the state that was frozen only unlocks it. The
    // original entry's fade was for a different transition.
    let fade = if manual {
        player.current().filter(|p| p.state == name && p.seconds == 0. && p.fade > 0.).map_or(0.6, |p| p.fade)
    } else {
        FADE[1]
    };
    duration(machine, name)?;
    player.down = false;
    player.state = name.to_owned();
    player.playing = vec![Playing { state: name.to_owned(), weight: 1., once: !manual, ..Playing::default() }];
    let skeleton = &machine.rig.skeleton;
    let places = machine.body_pose(&player, own).places(skeleton);
    let target = plan.limbs.iter().map(|p| places.get(p.bone).map(|&t| own.place * t)).collect::<Option<Vec<_>>>()?;
    let hip = *target.first()?;
    let side = (unit(hip.basis.get_rotation_quaternion()).inverse() * Vec3::UP)
        .dot(actual.first()?.rotation.inverse() * Vec3::UP);
    let rest = skeleton.rest.places(skeleton).get(plan.limbs.first()?.bone)?.origin.y.abs();
    let height = f64::from(rest * own.place.basis.get_scale().y.abs())
        * machine.graph.figure.scale
        * own.build.map_or(1., |b| b.height);
    let turn = heading(&target, actual)?;
    let far = distance(&plan.limbs, &target, actual, turn)?;
    let (entity, tick, clip) = (own.above.entity, own.above.tick, name.to_owned());
    Some(RiseFrame { entity, tick, clip, turn, hip: hip.origin, height, ground: None, far, side, player, fade })
}

// The yaw that brings the limbs of the clip closest to those that lie there, seen from the hips.
fn heading(target: &[Transform3D], actual: &[Transform]) -> Option<Quat> {
    let (a, b) = (target.first()?.origin, actual.first()?.position);
    let (mut along, mut across) = (0., 0.);
    for (t, p) in target.iter().zip(actual) {
        let (u, v) = (t.origin - a, p.position - b);
        along += f64::from(u.x * v.x + u.z * v.z);
        across += f64::from(u.z * v.x - u.x * v.z);
    }
    let yaw = if along == 0. && across == 0. { 0. } else { real::atan2(across, along) };
    yaw.is_finite().then(|| Quat::from_axis_angle(Vec3::UP, yaw))
}

impl Fallen {
    /// The same picture seen from the new place of the wearer. What is above the hips shows no part of the body, so it
    /// goes there at once. If it kept a difference too, it would turn one way and the hips under it another, and the
    /// body would swing through the air between two poses that are close together.
    fn in_frame(mut self, skeleton: &Skeleton, frame: Transform3D, clip: &Pose, hips: usize) -> Pose {
        let into = frame.affine_inverse() * self.frame;
        let (last, next) = (self.pose.places(skeleton), clip.places(skeleton));
        let above: Vec<_> = std::iter::successors(skeleton.bones[hips].parent, |&i| skeleton.bones[i].parent).collect();
        for (i, bone) in skeleton.bones.iter().enumerate() {
            let local = &mut self.pose.bones[i];
            if above.contains(&i) {
                *local = clip.bones[i];
            } else if bone.parent.is_none_or(|up| above.contains(&up)) {
                let parent = bone.parent.map_or(Transform3D::IDENTITY, |up| next[up].affine_inverse());
                let here = parent * into * last[i];
                local.position = here.origin;
                local.rotation = unit(here.basis.get_rotation_quaternion());
                local.scale = here.basis.get_scale();
            }
        }
        self.pose
    }
}

impl RiseFrame {
    /// The wearer is in its new place. Keep the difference from the clip
    /// locally, so a turn or a moving floor carries the entire transition. The limbs lay still, so there is no
    /// velocity to carry on.
    #[doc(hidden)]
    pub fn hand_over(
        mut self,
        library: &Library,
        world: &mut World,
        doll: &mut Doll,
        last: Fallen,
        animated: bool,
    ) -> Option<()> {
        let figure = self.entity;
        let m = library.machine(&self.player.model, &self.player.graph).ok()?;
        let skeleton = &m.rig.skeleton;
        let own = Own { feet: None, ..Own::of(world, figure, library, self.tick) };
        let clip = m.body_pose(&self.player, &own);
        let plan = library.doll_plan(&self.player.model, &self.player.graph)?;
        let last = last.in_frame(skeleton, own.place, &clip, plan.limbs.first()?.bone);
        let mut kept = differences(&last, &clip)?;
        // The ground too, as the wearer sees it, so that it needs none to go on from a save.
        kept.extend(self.ground.map(|[point, up]| {
            let up = (own.place.basis.transposed() * up).normalized();
            [up.x, up.y, up.z, -space::dot(up, own.place.affine_inverse() * point)]
        }));
        let first = m.body_pose(&alone(&self.player), &own);
        let playing = self.player.playing.first_mut()?;
        let waits = playing.once;
        playing.fade = self.fade.max(Tick::DT);
        // Without waiting, the pose under a detour would move, and no speed measured now would hold.
        if waits {
            let movement = super::floor::mark(skeleton, &plan.skin, &mut kept, own.place, &first)?;
            // The clip waits on its first pose while the limbs come to it. If it moved on under them, all that is
            // still turned would swing its whole movement to another side, however long the fade is.
            playing.fade = (movement / STEP).clamp(FADE[0], FADE[1]);
            let speed = self.player.speed.max(0.) * m.states.get(m.find(&self.clip)?)?.speed;
            playing.time = -playing.fade * speed;
            playing.phase = playing.time / duration(&m, &self.clip)?;
        }
        // A zero-duration pose still needs one displayed sample whether
        // animation ran before or after the solver on this step.
        if self.player.paused <= 1 {
            self.player.paused = u32::from(!animated);
        }
        self.player.moved = Vec3::ZERO;
        self.player.problem.clear();
        self.player.open.clear();
        if let Some(feet) = world.get_mut::<crate::Feet>(figure) {
            *feet = crate::Feet { reach: feet.reach, stay: feet.stay, ..Default::default() };
        }
        doll.problem.clear();
        if waits && self.side < 0. {
            let cause = format!("{} lies on the other side than where `{}` begins", self.player.model, self.clip);
            let fix = "add a clip that begins on that side, with a name like `rise_back`";
            doll.problem = Fault::new(cause).fix(fix).to_string();
        }
        world.insert(figure, self.player);
        doll.kept = kept;
        doll.clip = self.clip;
        doll.phase = DollPhase::Rising;
        doll.resumed = false;
        doll.since = 0;
        doll.quiet = 0;
        Some(())
    }
}

// Each bone keeps its difference in position, rotation and scale. Rotations use the shorter arc in the space of the
// bone. From joint to joint the body turns as one, and no joint leaves the range between its two poses.
pub(super) const ROWS: usize = 3;

fn rotation(q: Quat) -> Vec3 {
    let q = unit(q);
    let v = Vec3::new(q.x, q.y, q.z);
    let size = v.length();
    if size < 1e-8 {
        return Vec3::ZERO;
    }
    let angle = 2. * real::atan2(size, f64::from(q.w.abs()));
    v * (angle.copysign(f64::from(q.w)) / size)
}

/// Between the pose of the limbs and that of the clip.
pub(super) fn differences(last: &Pose, clip: &Pose) -> Option<Vec<[f32; 4]>> {
    if last.bones.len() != clip.bones.len() {
        return None;
    }
    let mut kept = Vec::with_capacity(clip.bones.len() * ROWS);
    for (a, b) in last.bones.iter().zip(&clip.bones) {
        for v in [a.position - b.position, rotation(b.rotation.inverse() * a.rotation), a.scale - b.scale] {
            if !v.is_finite() {
                return None;
            }
            kept.push([v.x, v.y, v.z, 0.]);
        }
    }
    Some(kept)
}

// A fifth-degree curve from 1 to 0 that begins and ends without velocity or acceleration.
fn weight(seconds: f64, duration: f64) -> f64 {
    let t = (seconds / duration.max(Tick::DT)).clamp(0., 1.);
    let left = (1. - t) * (1. - t) * (1. - t);
    left * (1. + 3. * t + 6. * t * t)
}

/// Whether nothing is seen but the first pose of the clip.
fn is_alone(animator: &Animator) -> bool {
    animator.playing.len() == 1
        && animator.playing[0].time < 1e-6
        && animator.layers.is_empty()
        && animator.goals.is_empty()
        && animator.grips.is_empty()
        && animator.sway.is_none()
}

/// The same figure with the first pose of its clip and nothing else.
fn alone(animator: &Animator) -> Animator {
    let first = |rise: &Playing| Playing { time: rise.time.min(0.), phase: rise.phase.min(0.), ..rise.clone() };
    Animator {
        model: animator.model.clone(),
        graph: animator.graph.clone(),
        state: animator.state.clone(),
        parameters: animator.parameters.clone(),
        playing: animator.playing.first().map(first).into_iter().collect(),
        ..Animator::default()
    }
}

// A new blow begins on the picture of an unfinished rise. The solver takes the pending start out of the
// component before it asks for the second sample.
pub(super) fn at_blow(machine: &Machine, own: &Own, plan: &DollPlan, animator: &Animator, pose: &mut Pose) {
    let doll = own.above.world.get::<Doll>(own.above.entity);
    if let Some(doll) = doll.filter(|d| d.plan == plan.id && !d.physical()) {
        apply(&machine.rig.skeleton, plan, doll, animator, pose, |alone| machine.body_pose(alone, own));
    }
}

/// Add what is left of the difference. `body` gives the pose of an animator.
pub(super) fn apply(
    skeleton: &Skeleton,
    plan: &DollPlan,
    doll: &Doll,
    animator: &Animator,
    pose: &mut Pose,
    body: impl FnOnce(&Animator) -> Pose,
) {
    // The rise was alone when it began, so it is at the bottom until something covers it completely.
    let Some((player, above)) = animator.playing.split_first() else { return };
    if player.seconds >= player.fade
        || doll.kept.len() / ROWS != pose.bones.len()
        || (doll.phase == DollPhase::Rising && player.state != doll.clip)
    {
        return;
    }
    let left = weight(player.seconds, player.fade);
    // What the game plays over an unfinished rise covers the difference as well.
    let share: f64 = above.iter().map(|playing| 1. - cover(playing)).product();
    if !player.once || is_alone(animator) {
        return Way::new(skeleton, &plan.skin, &doll.kept, pose).go(left * share, pose);
    }
    // The way fits the first pose of the clip only. So it is worked out on that one, and what it adds there goes to the
    // pose that is shown.
    let first = body(&alone(animator));
    let mut there = first.clone();
    Way::new(skeleton, &plan.skin, &doll.kept, &first).go(left, &mut there);
    if let Some(more) = differences(&there, &first) {
        add(&more, share, pose);
    }
}

/// So much of the difference.
pub(super) fn add(kept: &[[f32; 4]], share: f64, pose: &mut Pose) {
    let vector = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
    for (local, saved) in pose.bones.iter_mut().zip(kept.chunks_exact(ROWS)) {
        let angle = vector(saved[1]) * share;
        let size = angle.length();
        if size > 1e-8 {
            local.rotation = unit(local.rotation * Quat::from_axis_angle(angle / size, size));
        }
        local.position += vector(saved[0]) * share;
        local.scale += vector(saved[2]) * share;
    }
}

/// The most metres that a fade of one second moves a joint in a tick, or `None` if that is more than `limit`. A fade of
/// `n` seconds moves it an `n`th of that, because the pose below it waits.
pub(super) fn movement(way: &Way, place: Transform3D, clip: &Pose, limit: f64) -> Option<f64> {
    let at = |tick: u32| {
        let mut pose = clip.clone();
        way.go(weight(f64::from(tick) * Tick::DT, 1.), &mut pose);
        pose.places(way.skeleton).into_iter().map(|joint| (place * joint).origin).collect::<Vec<_>>()
    };
    let ticks = (1. / Tick::DT).round() as u32;
    let middle = ticks / 2;
    let start = at(middle);
    let mut most = 0_f64;
    // From the middle to both ends, because it is fastest there.
    let halves: [&mut dyn Iterator<Item = u32>; 2] = [&mut (middle + 1..=ticks), &mut (0..middle).rev()];
    for half in halves {
        let mut last = start.clone();
        for tick in half {
            let now = at(tick);
            most = last.iter().zip(&now).map(|(a, b)| a.distance_to(*b)).fold(most, f64::max);
            if most > limit {
                return None;
            }
            last = now;
        }
    }
    Some(most)
}

impl Library {
    /// A turn in the solver after the animation step must also carry any
    /// held object into the first pose of the new clip.
    #[doc(hidden)]
    pub fn follow_rise(&self, world: &mut World, figure: Entity) {
        crate::attach::follow_for(world, self, |_, owner| owner == figure);
        crate::attach::span_for(world, self, |_, owner| owner == Some(figure));
    }

    /// Once the clip is over, or nothing of it can be seen any more because the game plays something else, forget the
    /// fall and tell that the figure `rose`. Who dies meanwhile never did.
    #[doc(hidden)]
    pub fn finish_rise(&self, world: &mut World, figure: Entity) {
        let Some((doll, animator)) = world.get::<Doll>(figure).zip(world.get::<Animator>(figure)) else { return };
        let Ok(m) = self.machine(&animator.model, &animator.graph) else { return };
        let rise = animator.playing.first().filter(|playing| playing.state == doll.clip);
        let alone = animator.state == doll.clip;
        let over = rise.is_none_or(|rise| {
            let ended = !rise.once || duration(&m, &doll.clip).is_none_or(|length| rise.time + 1e-7 >= length);
            alone && ended && rise.seconds + 1e-9 >= rise.fade
        });
        if alone && !over {
            return;
        }
        let dies = animator.down || animator.state == "die";
        let returns = alone && rise.is_some_and(|rise| rise.once);
        // A graph can say where to go. Otherwise the last pose would stay.
        let back = [m.start.as_str(), "idle"].into_iter().find(|&name| {
            let state = m.find(name).map(|i| &m.states[i]);
            name != doll.clip && state.is_some_and(|s| !s.stays && s.layer.is_empty())
        });
        let (back, clip) = (back.map(str::to_owned), doll.clip.clone());
        let Some(animator) = world.get_mut::<Animator>(figure) else { return };
        // What is played once goes back to what was there before, but nobody gets up twice.
        for playing in animator.playing.iter_mut().filter(|playing| playing.then.as_ref() == Some(&clip)) {
            playing.then.clone_from(&back);
        }
        if !over {
            return;
        }
        if !dies {
            animator.fired.push("rose".to_owned());
        }
        if let Some(state) = back.filter(|_| returns) {
            animator.stand_up(&state, 0.15);
        }
        world.remove::<Doll>(figure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Local;

    #[test]
    fn front_and_back_do_not_depend_on_heading_and_clip_order() {
        use agentengine_assets::{Interpolation, Path};
        use agentengine_core::table::Problems;
        use std::f64::consts::FRAC_PI_2;
        let lib = Library::with_mannequin();
        let mut plan = lib.make_doll_plan("mannequin", "", crate::mannequin()).unwrap();
        plan.limbs.truncate(1);
        let hip = plan.limbs[0].bone;
        let mut world = World::new();
        let actor = world.spawn("actor");
        world.with(actor, Animator { down: true, ..Animator::new("mannequin") }).with(actor, Transform::default());
        let own = Own::of(&world, actor, &lib, 0);
        let turn = |sign: f64| Quat::from_axis_angle(Vec3::RIGHT, sign * FRAC_PI_2);
        let mut order = [("rise_back", -1.), ("rise_other", 1.), ("rise", 1.)];
        for _ in 0..2 {
            let mut rig = lib.rig("mannequin").unwrap().clone();
            let rest = rig.skeleton.rest.places(&rig.skeleton);
            let above =
                rig.skeleton.bones[hip].parent.map_or(Quat::IDENTITY, |i| rest[i].basis.get_rotation_quaternion());
            for (name, sign) in order {
                let q = above.inverse() * turn(sign);
                let mut clip = crate::Clip::empty(name, 0.5);
                clip.push(vec![0.], hip, Path::Rotation, Interpolation::Step, &[q.x, q.y, q.z, q.w], 4);
                rig.add_clip(clip);
            }
            let machine = Machine::new(&lib, rig.into(), Default::default(), &mut Problems::default());
            for yaw in [0., FRAC_PI_2, 179_f64.to_radians()] {
                for (name, sign) in [("rise", 1.), ("rise_back", -1.)] {
                    let rotation = Quat::from_axis_angle(Vec3::UP, yaw) * turn(sign);
                    let actual = [Transform { rotation, ..Default::default() }];
                    let frame = closest_start(&machine, &own, &plan, &actual).unwrap();
                    assert_eq!(frame.clip, name);
                }
            }
            order.reverse();
        }
    }

    #[test]
    fn twisted_hips_do_not_choose_the_clip_for_the_whole_body() {
        use agentengine_assets::{Interpolation, Path};
        let lib = Library::with_mannequin();
        let plan = lib.make_doll_plan("mannequin", "", crate::mannequin()).unwrap();
        let mut rig = lib.rig("mannequin").unwrap().clone();
        let hip = plan.limbs[0].bone;
        let above = rig.skeleton.bones[hip]
            .parent
            .map_or(Transform3D::IDENTITY, |up| rig.skeleton.rest.places(&rig.skeleton)[up]);
        for (name, degrees) in [("rise", 90_f64), ("rise_back", -90.)] {
            let turn = Quat::from_axis_angle(Vec3::RIGHT, degrees.to_radians());
            let q = unit(above.basis.get_rotation_quaternion()).inverse() * turn;
            let mut clip = crate::Clip::empty(name, 0.5);
            clip.push(vec![0.], hip, Path::Rotation, Interpolation::Step, &[q.x, q.y, q.z, q.w], 4);
            rig.add_clip(clip);
        }
        let machine = Machine::new(&lib, rig.into(), Default::default(), &mut Default::default());
        let mut world = World::new();
        let actor = world.spawn("actor");
        world.with(actor, Animator { down: true, ..Animator::new("mannequin") }).with(actor, Transform::default());
        let own = Own::of(&world, actor, &lib, 0);
        let skeleton = &machine.rig.skeleton;
        for (name, other) in [("rise", "rise_back"), ("rise_back", "rise")] {
            let mut pose = skeleton.rest.clone();
            machine.rig.clip(name).unwrap().sample(0., &mut pose);
            let places = pose.places(skeleton);
            // Somewhere else and turned to another side.
            let away = Quat::from_axis_angle(Vec3::UP, 2.);
            let mut actual: Vec<_> = plan
                .limbs
                .iter()
                .map(|limb| Transform {
                    rotation: away * unit(places[limb.bone].basis.get_rotation_quaternion()),
                    ..Transform::at(away * places[limb.bone].origin + Vec3::new(3., 1., 2.))
                })
                .collect();
            let first = closest_start(&machine, &own, &plan, &actual).unwrap();
            assert_eq!(first.clip, name);
            assert!(first.far < 1e-6 && first.side > 0.999, "{} {}", first.far, first.side);
            // More than half over, about their own length.
            actual[0].rotation *= Quat::from_axis_angle(Vec3::UP, 100_f64.to_radians());
            let side = |name| frame_at(&machine, &own, &plan, &actual, name).unwrap().side;
            assert!(side(name) < 0. && side(other) > 0.);
            let twisted = closest_start(&machine, &own, &plan, &actual).unwrap();
            assert_eq!(twisted.clip, name);
            assert!(twisted.side > 0., "there is a clip for that side, so nobody is told to add one");
        }
    }

    #[test]
    fn another_blow_uses_both_displayed_poses_without_changing_the_muscle_target() {
        use crate::doll::{Blow, DollStart};
        let mut lib = Library::with_mannequin();
        let plan = lib.make_doll_plan("mannequin", "", crate::mannequin()).unwrap();
        lib.add_doll_plan("mannequin", "", plan);
        let plan = lib.doll_plan("mannequin", "").unwrap();
        let skel = &lib.rig("mannequin").unwrap().skeleton;
        let hip = plan.limbs[0].bone;
        let mut world = World::new();
        let figure = world.spawn("actor");
        world.with(figure, Transform::at(Vec3::RIGHT)).with(figure, Animator::playing("mannequin", "idle"));
        lib.animate_collect(&mut world, Tick::DT, 1, &Default::default());
        let player = &mut world.get_mut::<Animator>(figure).unwrap().playing[0];
        (player.seconds, player.fade) = (0.3, 0.8);
        let wanted = lib.limb_places(&world, figure).unwrap();
        let mut kept = vec![[0.; 4]; skel.bones.len() * ROWS];
        kept[hip * ROWS] = [0.1, -0.2, 0.3, 0.];
        kept[hip * ROWS + 1] = [0., 0.4, 0., 0.];
        world.insert(
            figure,
            Doll {
                phase: DollPhase::Rising,
                clip: "idle".into(),
                kept: kept.clone(),
                plan: plan.id,
                ..Default::default()
            },
        );
        assert_eq!(wanted, lib.limb_places(&world, figure).unwrap());
        let visible = |w: &World| w.global(figure) * lib.pose(w, figure).unwrap().places(skel)[hip];
        let first = visible(&world);
        let start = DollStart::capture(&lib, &world, figure, Blow::default()).unwrap();
        assert!(start.before[0].position.distance_to(first.origin) < 1e-5);
        assert!(first.origin.distance_to(world.global(figure) * wanted[0].position) > 0.2);
        let mut reference = world.clone();
        lib.animate_collect(&mut reference, Tick::DT, 2, &Default::default());
        let next = visible(&reference);
        assert!(first.origin.distance_to(next.origin) > 0.001);
        for early in [false, true] {
            let mut pending = world.clone();
            pending.insert(
                figure,
                Doll {
                    phase: DollPhase::Falling,
                    plan: plan.id,
                    start: Some(start.clone()),
                    kept: kept.clone(),
                    ..Default::default()
                },
            );
            if early {
                lib.animate_collect(&mut pending, Tick::DT, 2, &Default::default());
                assert!(visible(&pending).origin.distance_to(next.origin) < 1e-5);
            }
            let start = pending.get_mut::<Doll>(figure).unwrap().start.take().unwrap();
            assert_eq!(start.advanced, early);
            let placed = start.next(&lib, &pending, figure, 2).unwrap();
            assert!(placed[0].position.distance_to(next.origin) < 1e-5);
            assert!(placed[0].rotation.angle_to(next.basis.get_rotation_quaternion()) < 0.002);
        }
    }

    #[test]
    fn the_heading_follows_the_limbs_wherever_they_lie() {
        let turn = Quat::from_axis_angle(Vec3::UP, 1.1);
        let target = [Vec3::UP, Vec3::FORWARD, Vec3::LEFT].map(|p| Transform::at(p).matrix());
        let mut actual = target.map(|p| Transform::at(Vec3::RIGHT * 6. + turn * p.origin));
        actual[1].position += Vec3::UP * 0.3;
        let got = heading(&target, &actual).unwrap();
        assert!((got * Vec3::FORWARD).distance_to(turn * Vec3::FORWARD) < 1e-5);
    }

    #[test]
    fn the_body_only_rolls_over_wherever_the_wearer_looked() {
        let lib = Library::with_mannequin();
        let plan = lib.make_doll_plan("mannequin", "", crate::mannequin()).unwrap();
        let (skeleton, hips) = (&lib.rig("mannequin").unwrap().skeleton, plan.limbs[0].bone);
        let turned = |pose: &Pose| pose.places(skeleton)[hips].basis.get_rotation_quaternion();
        assert!(skeleton.bones[hips].parent.is_some(), "a bone above the hips has to be there");
        // Lying on the back, and the same rolled a quarter about the line from the head to the feet.
        let mut clip = skeleton.rest.clone();
        clip.bones[0].rotation = Quat::from_axis_angle(Vec3::RIGHT, std::f64::consts::FRAC_PI_2);
        let roll = Quat::from_axis_angle(Vec3::FORWARD, std::f64::consts::FRAC_PI_2);
        for yaw in [0., 1.5, 3., -2.5] {
            // The wearer looked elsewhere during the fall, so its root was turned against the body.
            let frame = Transform { rotation: Quat::from_axis_angle(Vec3::UP, yaw), ..Transform::at(Vec3::RIGHT) };
            let place = Transform::at(Vec3::FORWARD).matrix();
            let mut pose = skeleton.rest.clone();
            let wanted =
                place * Transform { rotation: roll, ..Transform::default() }.matrix() * clip.places(skeleton)[hips];
            let root = pose.places(skeleton)[skeleton.bones[hips].parent.unwrap()];
            let local = (frame.matrix() * root).affine_inverse() * wanted;
            pose.bones[hips].position = local.origin;
            pose.bones[hips].rotation = unit(local.basis.get_rotation_quaternion());
            let shown = frame.matrix() * pose.places(skeleton)[hips];
            let last = Fallen { frame: frame.matrix(), pose }.in_frame(skeleton, place, &clip, hips);
            assert!((place * last.places(skeleton)[hips]).origin.distance_to(shown.origin) < 1e-5);
            assert!(turned(&last).angle_to(shown.basis.get_rotation_quaternion()) < 0.002);
            let kept = differences(&last, &clip).unwrap();
            for share in [0.2, 0.5, 0.8] {
                let mut pose = clip.clone();
                add(&kept, share, &mut pose);
                let angle = turned(&pose).angle_to(turned(&clip));
                assert!((angle - share * std::f64::consts::FRAC_PI_2).abs() < 0.01, "{yaw} {share}: {angle}");
            }
        }
    }

    #[test]
    fn the_fade_begins_and_ends_at_rest() {
        for duration in [0.4, 1.6] {
            assert_eq!((weight(0., duration), weight(duration, duration)), (1., 0.));
            assert!(1. - weight(1e-4 * duration, duration) < 1e-10);
            assert!(weight((1. - 1e-4) * duration, duration) < 1e-10);
            assert!((weight(duration / 2., duration) - 0.5).abs() < 1e-12);
        }
    }

    #[test]
    fn a_clip_that_waits_shows_its_first_pose_and_then_fires_each_marker_once() {
        let mut lib = Library::with_mannequin();
        lib.add_graph("move", "move.toml", "[clips.wave]\nevents = { first = [0.0], second = [0.1] }").unwrap();
        let mut world = World::new();
        let figure = world.spawn("actor");
        let mut animator = Animator::with_graph("mannequin", "move");
        animator.play_once("wave", 0.);
        world.with(figure, animator).with(figure, Transform::default());
        let still = lib.pose(&world, figure).unwrap();
        world.get_mut::<Animator>(figure).unwrap().playing[0].time = -5.5 * Tick::DT;
        let mut fired = Vec::new();
        for tick in 1..=20 {
            lib.animate_collect(&mut world, Tick::DT, tick, &Default::default());
            let animator = world.get::<Animator>(figure).unwrap();
            fired.extend(animator.fired.iter().filter(|name| *name != "wave").map(|name| (tick, name.clone())));
            if tick <= 5 {
                assert_eq!(lib.pose(&world, figure).unwrap(), still);
            }
        }
        assert_eq!(fired, [(6, "first".to_owned()), (12, "second".to_owned())]);
        // Its root does not go backwards meanwhile either.
        let machine = lib.machine("mannequin", "move").unwrap();
        let waits = Playing { time: -0.5, phase: -0.5, ..Playing::default() };
        assert!(machine.clips.iter().any(|facts| facts.gait) && machine.clips.iter().any(|facts| !facts.gait));
        assert!(machine.clips.iter().all(|facts| waits.second(facts, true) == 0.));
    }

    #[test]
    fn the_longest_step_of_a_fade_falls_with_its_time() {
        let skeleton = &crate::Rig::of(crate::mannequin()).skeleton;
        let clip = &skeleton.rest;
        let mut lying = clip.clone();
        for (i, bone) in lying.bones.iter_mut().enumerate() {
            bone.rotation = unit(bone.rotation * Quat::from_axis_angle(Vec3::RIGHT, 0.2 + 0.01 * i as f64));
        }
        lying.bones[0].position += Vec3::UP * -0.4;
        let kept = differences(&lying, clip).unwrap();
        let place = Transform3D::IDENTITY;
        let skin = Default::default();
        let most = movement(&Way::new(skeleton, &skin, &kept, clip), place, clip, f64::INFINITY).unwrap();
        for seconds in [0.4, 1.6] {
            let mut worst = 0_f64;
            let mut last = lying.places(skeleton);
            for tick in 1..=(seconds * 60.) as u32 {
                let mut pose = clip.clone();
                add(&kept, weight(f64::from(tick) * Tick::DT, seconds), &mut pose);
                let now = pose.places(skeleton);
                worst = last.iter().zip(&now).map(|(a, b)| a.origin.distance_to(b.origin)).fold(worst, f64::max);
                last = now;
            }
            assert!((worst * seconds / most - 1.).abs() < 0.02, "{worst} {most}");
            for (a, b) in last.iter().zip(clip.places(skeleton)) {
                assert!(a.origin.distance_to(b.origin) < 1e-5);
            }
        }
    }

    #[test]
    fn an_opposite_quaternion_sign_does_not_add_a_turn() {
        let pose = |rotation: Quat| Pose {
            bones: vec![Local { position: Vec3::UP, rotation, scale: Vec3::ONE }],
            morphs: Vec::new(),
        };
        let skeleton = &crate::Rig::of(crate::mannequin()).skeleton;
        for angle in [0., 1e-8, 1.5, std::f64::consts::PI - 1e-6] {
            let q = Quat::from_axis_angle(Vec3::RIGHT, angle);
            let clip = pose(Quat::IDENTITY);
            let kept = differences(&pose(-q), &clip).unwrap();
            assert!(kept[1].iter().all(|n| n.abs() <= std::f32::consts::PI));
            let doll = Doll { clip: "rise".into(), kept, phase: DollPhase::Rising, ..Doll::default() };
            let mut animator = Animator::default();
            animator.playing.push(Playing { state: "rise".into(), fade: 0.4, ..Playing::default() });
            let mut result = clip.clone();
            apply(skeleton, &DollPlan::default(), &doll, &animator, &mut result, |_| clip.clone());
            assert!((result.bones[0].rotation * Vec3::UP).distance_to(q * Vec3::UP) < 1e-5);
            animator.playing[0].seconds = 0.4;
            let mut result = clip.clone();
            apply(skeleton, &DollPlan::default(), &doll, &animator, &mut result, |_| clip.clone());
            assert_eq!(result, clip);
        }
    }
}
