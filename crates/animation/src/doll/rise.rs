//! Give the limbs back to the animator without losing the last physical pose.
use super::{Doll, DollPhase, DollPlan, fall};
use crate::animator::cover;
use crate::library::Own;
use crate::machine::Machine;
use crate::space::unit;
use crate::{Animator, Library, Playing, Pose, Skeleton};
use agentengine_core::{Fault, Quat, Result, Tick, Transform3D, Vec3, math::real};
use agentengine_world::{Entity, Transform, World};

/// Whether the clip begins where it is closest to the gathered limbs, within its first third, and the seconds
/// in which the rest of the difference fades. Both follow from the middle distance after gathering.
const NEAREST: bool = true;
const FADE: f64 = 0.8;

/// A physical pose, and where the wearer was meanwhile.
#[doc(hidden)]
pub struct Fallen {
    frame: Transform3D,
    pose: Pose,
}

/// How to place the wearer, and where to aim each joint while gathering.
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
    /// Between the limbs and the clip, in heights of the hips.
    pub distance: f64,
    pub aims: Vec<Quat>,
    /// How well the side it lies on agrees, from -1 to 1.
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
    /// Check the request now. The direction of the hips only decides the
    /// actual clip when the fall has come to rest.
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

    /// Who lies gets the clip for that side. While gathering, the clip stays, and `release` asks for
    /// the time at which to begin it.
    #[doc(hidden)]
    pub fn rise_frame(
        &self,
        world: &World,
        figure: Entity,
        doll: &Doll,
        tick: u64,
        release: bool,
    ) -> Option<RiseFrame> {
        let a = world.get::<Animator>(figure)?;
        let m = self.machine(&a.model, &a.graph).ok()?;
        let plan = self.doll_plan(&a.model, &a.graph)?;
        if !doll.intact(world, figure, plan) {
            return None;
        }
        let own = Own { feet: None, ..Own::of(world, figure, self, tick) };
        let actual = doll.limbs.iter().map(|&e| world.get::<Transform>(e).copied()).collect::<Option<Vec<_>>>()?;
        if a.down && doll.phase == DollPhase::Lying {
            return closest_start(&m, &own, plan, &actual);
        }
        let mut best = frame_at(&m, &own, plan, &actual, &doll.clip, 0.)?;
        if release && NEAREST && a.down {
            // However long the clip is, look at no more than two seconds.
            let steps = (duration(&m, &doll.clip)? / 3. / Tick::DT).min(120.) as u32;
            for i in 1..=steps {
                let frame = frame_at(&m, &own, plan, &actual, &doll.clip, f64::from(i) * Tick::DT)?;
                if frame.distance < best.distance {
                    best = frame;
                }
            }
        }
        Some(best)
    }
}

// Compare up in the two hip frames. Turning the actor around world up
// cannot change which side it is lying on. Break ties by clip name.
fn closest_start(machine: &Machine, own: &Own, plan: &DollPlan, actual: &[Transform]) -> Option<RiseFrame> {
    candidates(machine)
        .filter_map(|name| frame_at(machine, own, plan, actual, name, 0.))
        .min_by(|a, b| b.side.total_cmp(&a.side).then_with(|| a.clip.cmp(&b.clip)))
}

fn frame_at(
    machine: &Machine,
    own: &Own,
    plan: &DollPlan,
    actual: &[Transform],
    name: &str,
    time: f64,
) -> Option<RiseFrame> {
    let mut player = own.above.world.get::<Animator>(own.above.entity)?.clone();
    let manual = !player.down;
    // Calling stand_up on the state that was frozen only unlocks it. The
    // original entry's fade was for a different transition.
    let fade = if manual {
        player.current().filter(|p| p.state == name && p.seconds == 0. && p.fade > 0.).map_or(0.6, |p| p.fade)
    } else {
        FADE
    };
    let phase = time / duration(machine, name)?;
    player.down = false;
    player.state = name.to_owned();
    player.playing =
        vec![Playing { state: name.to_owned(), time, phase, weight: 1., once: !manual, ..Playing::default() }];
    let skeleton = &machine.rig.skeleton;
    let places = machine.body_pose(&player, own).places(skeleton);
    let target = plan.limbs.iter().map(|p| places.get(p.bone).map(|&t| own.place * t)).collect::<Option<Vec<_>>>()?;
    let hip = *target.first()?;
    let side = (unit(hip.basis.get_rotation_quaternion()).inverse() * Vec3::UP)
        .dot(actual.first()?.rotation.inverse() * Vec3::UP);
    let aims = plan
        .limbs
        .iter()
        .zip(&target)
        .map(|(part, place)| {
            let Some(parent) = part.parent else { return Some(Quat::IDENTITY) };
            let up = unit(target.get(usize::from(parent))?.basis.get_rotation_quaternion());
            Some(unit(up.inverse() * place.basis.get_rotation_quaternion()))
        })
        .collect::<Option<Vec<_>>>()?;
    let rest = skeleton.rest.places(skeleton).get(plan.limbs.first()?.bone)?.origin.y.abs();
    let height = f64::from(rest * own.place.basis.get_scale().y.abs())
        * machine.graph.figure.scale
        * own.build.map_or(1., |b| b.height);
    let (turn, distance) = align(&target, actual, height)?;
    let (entity, tick, clip) = (own.above.entity, own.above.tick, name.to_owned());
    Some(RiseFrame { entity, tick, clip, turn, hip: hip.origin, height, distance, aims, side, player, fade })
}

// Fit yaw in the horizontal plane. The vertical differences still count in
// the distance. The root is aligned separately when the wearer stands up.
fn align(target: &[Transform3D], actual: &[Transform], height: f64) -> Option<(Quat, f64)> {
    let (a, b) = (target.first()?.origin, actual.first()?.position);
    let offsets = || target.iter().zip(actual).map(|(t, p)| (t.origin - a, p.position - b));
    let (mut along, mut across) = (0., 0.);
    for (u, v) in offsets() {
        along += f64::from(u.x * v.x + u.z * v.z);
        across += f64::from(u.z * v.x - u.x * v.z);
    }
    let yaw = if along == 0. && across == 0. { 0. } else { real::atan2(across, along) };
    let turn = Quat::from_axis_angle(Vec3::UP, yaw);
    let squared: f64 = offsets().map(|(u, v)| (turn * u - v).length_squared()).sum();
    let distance = (squared / target.len() as f64).sqrt() / height;
    distance.is_finite().then_some((turn, distance))
}

impl Fallen {
    // Moving the wearer only affects the roots of the local pose.
    fn in_frame(mut self, skeleton: &Skeleton, frame: Transform3D) -> Pose {
        let into = frame.affine_inverse() * self.frame;
        for (bone, local) in skeleton.bones.iter().zip(&mut self.pose.bones) {
            if bone.parent.is_none() {
                let here = into * local.matrix();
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
    /// locally, so a turn or a moving floor carries the entire transition.
    /// `before` and `last` are the physical poses of two ticks in a row.
    #[doc(hidden)]
    pub fn hand_over(
        mut self,
        library: &Library,
        world: &mut World,
        doll: &mut Doll,
        (before, last): (Fallen, Fallen),
        animated: bool,
    ) -> Option<()> {
        let figure = self.entity;
        let m = library.machine(&self.player.model, &self.player.graph).ok()?;
        let skeleton = &m.rig.skeleton;
        let own = Own { feet: None, ..Own::of(world, figure, library, self.tick) };
        let before = before.in_frame(skeleton, own.place);
        let last = last.in_frame(skeleton, own.place);
        let clip = m.body_pose(&self.player, &own);
        let playing = self.player.playing.first_mut()?;
        if playing.once {
            // The difference is gone before the clip ends. Slow playback
            // does not make the fade longer.
            let speed = self.player.speed.max(1.) * m.states.get(m.find(&self.clip)?)?.speed;
            self.fade = self.fade.min((duration(&m, &self.clip)? - playing.time) / speed);
        }
        playing.fade = self.fade.max(Tick::DT);
        // Use the real next blend, including layers, changing grip weights
        // and movement parameters. Only the live pass may publish its events.
        let mut later = self.player.clone();
        later.paused = 0;
        crate::attach::hold_for(world, library, figure, &mut later);
        let size = own.build.map_or(1., crate::Build::stride);
        let _ = later.step(&m, Tick::DT, size, figure, self.tick.saturating_add(1));
        let next = m.body_pose(&later, &own);
        let kept = differences(skeleton, [&before, &last, &clip, &next])?;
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
        world.insert(figure, self.player);
        doll.kept = kept;
        doll.clip = self.clip;
        doll.phase = DollPhase::Rising;
        doll.problem.clear();
        doll.resumed = false;
        doll.since = 0;
        doll.quiet = 0;
        Some(())
    }
}

// Each bone keeps its position and rotation differences, their changes
// per step, and any change of scale. Rotations use the shorter arc, and are those in the space of the wearer: from
// joint to joint they would add up along the spine, and a hand would swing far around while it comes to its place.
const ROWS: usize = 5;

fn headings(skeleton: &Skeleton, pose: &Pose) -> Vec<Quat> {
    let mut all: Vec<Quat> = Vec::with_capacity(pose.bones.len());
    for (bone, local) in skeleton.bones.iter().zip(&pose.bones) {
        all.push(unit(bone.parent.map_or(local.rotation, |up| all[up] * local.rotation)));
    }
    all
}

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

/// Between the last two poses and the first two of the clip.
fn differences(skeleton: &Skeleton, poses: [&Pose; 4]) -> Option<Vec<[f32; 4]>> {
    let n = skeleton.bones.len();
    if poses.iter().any(|p| p.bones.len() != n) {
        return None;
    }
    let turns = poses.map(|pose| headings(skeleton, pose));
    let mut kept = Vec::with_capacity(n * ROWS);
    for i in 0..n {
        let [p, a, b, c] = poses.map(|pose| pose.bones[i]);
        let [before, last, first, next] = [0, 1, 2, 3].map(|k| turns[k][i]);
        let position = a.position - b.position;
        let velocity = a.position - p.position - (c.position - b.position);
        let angle = rotation(last * first.inverse());
        // Extrapolate the last turn before subtracting the next pose.
        // The turns need not share an axis. Near half a turn, keep the
        // equivalent angle closest to the preceding difference.
        let predicted = last * before.inverse() * last;
        let mut then = rotation(predicted * next.inverse());
        let size = then.length();
        if size > 1e-8 {
            let other = then * (1. - std::f64::consts::TAU / size);
            if (other - angle).length_squared() < (then - angle).length_squared() {
                then = other;
            }
        }
        let spin = then - angle;
        for v in [position, velocity, angle, spin, a.scale - b.scale] {
            if !v.is_finite() {
                return None;
            }
            kept.push([v.x, v.y, v.z, 0.]);
        }
    }
    Some(kept)
}

// A fifth-degree curve that starts at the given difference and velocity
// and ends with no difference, velocity or acceleration.
fn weights(seconds: f64, duration: f64) -> (f64, f64) {
    let t = (seconds / duration.max(Tick::DT)).clamp(0., 1.);
    let left = (1. - t) * (1. - t) * (1. - t);
    (left * (1. + 3. * t + 6. * t * t), left * t * (1. + 3. * t) * duration / Tick::DT)
}

// A new blow begins on the picture of an unfinished rise. The solver takes the pending start out of the
// component before it asks for the second sample.
pub(super) fn at_blow(
    skeleton: &Skeleton,
    world: &World,
    figure: Entity,
    plan: &DollPlan,
    animator: &Animator,
    pose: &mut Pose,
) {
    if let Some(doll) = world.get::<Doll>(figure).filter(|d| d.plan == plan.id && !d.physical()) {
        apply(skeleton, doll, animator, pose);
    }
}

pub(super) fn apply(skeleton: &Skeleton, doll: &Doll, animator: &Animator, pose: &mut Pose) {
    // The rise was alone when it began, so it is at the bottom until something covers it completely.
    let Some((player, above)) = animator.playing.split_first() else { return };
    if player.seconds >= player.fade
        || doll.kept.len() != pose.bones.len() * ROWS
        || (doll.phase == DollPhase::Rising && player.state != doll.clip)
    {
        return;
    }
    // The measured velocity spans a full tick. Match both the first
    // and the second discrete pictures of the transition.
    let (mut offset, mut speed) = weights(player.seconds, player.fade);
    let (first, step) = weights(Tick::DT, player.fade);
    if step > 1e-7 {
        speed /= step;
        offset += (1. - first) * speed;
    }
    // What the game plays over an unfinished rise covers the difference as well.
    let share: f64 = above.iter().map(|playing| 1. - cover(playing)).product();
    (offset, speed) = (offset * share, speed * share);
    let vector = |[x, y, z, _]: [f32; 4]| Vec3::new(x, y, z);
    let meant = headings(skeleton, pose);
    let mut turned: Vec<Quat> = Vec::with_capacity(meant.len());
    for (i, (local, saved)) in pose.bones.iter_mut().zip(doll.kept.chunks_exact(ROWS)).enumerate() {
        let angle = vector(saved[2]) * offset + vector(saved[3]) * speed;
        let size = angle.length();
        let by = if size > 1e-8 { Quat::from_axis_angle(angle / size, size) } else { Quat::IDENTITY };
        turned.push(unit(by * meant[i]));
        let above = skeleton.bones[i].parent.map_or(Quat::IDENTITY, |up| turned[up]);
        local.rotation = unit(above.inverse() * turned[i]);
        local.position += vector(saved[0]) * offset + vector(saved[1]) * speed;
        local.scale += vector(saved[4]) * offset;
    }
}

impl Library {
    /// A turn in the solver after the animation step must also carry any
    /// held object into the first pose of the new clip.
    #[doc(hidden)]
    pub fn follow_rise(&self, world: &mut World, figure: Entity) {
        crate::attach::follow_for(world, self, |_, owner| owner == figure);
        crate::attach::span_for(world, self, |_, owner| owner == Some(figure));
    }

    /// Once the clip is over, or nothing of it can be seen any more because the game plays something else,
    /// tell that the figure `rose` and forget the fall.
    #[doc(hidden)]
    pub fn finish_rise(&self, world: &mut World, figure: Entity) {
        let Some((doll, animator)) = world.get::<Doll>(figure).zip(world.get::<Animator>(figure)) else { return };
        let Ok(m) = self.machine(&animator.model, &animator.graph) else { return };
        let mut back = None;
        if let Some(rise) = animator.playing.first().filter(|p| p.state == doll.clip) {
            let over = !rise.once || duration(&m, &doll.clip).is_none_or(|length| rise.time + 1e-7 >= length);
            if animator.state != doll.clip || !over || rise.seconds + 1e-9 < rise.fade {
                return;
            }
            // A graph can say where to go. Otherwise the last pose would stay.
            back = [m.start.as_str(), "idle"].into_iter().find(|&name| {
                let state = m.find(name).map(|i| &m.states[i]);
                rise.once && name != doll.clip && state.is_some_and(|s| !s.stays && s.layer.is_empty())
            });
        }
        let back = back.map(str::to_owned);
        if let Some(animator) = world.get_mut::<Animator>(figure) {
            animator.fired.push("rose".to_owned());
            if let Some(state) = back {
                animator.stand_up(&state, 0.15);
            }
        }
        world.remove::<Doll>(figure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Local;

    fn one_bone() -> Skeleton {
        let mut skeleton = crate::Rig::of(crate::mannequin()).skeleton.clone();
        skeleton.bones.truncate(1);
        skeleton
    }

    #[test]
    fn front_and_back_depend_on_the_hips_independently_of_heading_and_clip_order() {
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
        lib.animate_collect(&mut world, Tick::DT, 1);
        let player = &mut world.get_mut::<Animator>(figure).unwrap().playing[0];
        player.fade = 0.8;
        let wanted = lib.limb_places(&world, figure).unwrap();
        let mut kept = vec![[0.; 4]; skel.bones.len() * ROWS];
        kept[hip * ROWS] = [0.1, -0.2, 0.3, 0.];
        kept[hip * ROWS + 1] = [0.01, 0., 0., 0.];
        kept[hip * ROWS + 2] = [0., 0.4, 0., 0.];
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
        lib.animate_collect(&mut reference, Tick::DT, 2);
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
                lib.animate_collect(&mut pending, Tick::DT, 2);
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
    fn the_horizontal_fit_ignores_the_origin_but_not_vertical_error() {
        let turn = Quat::from_axis_angle(Vec3::UP, 1.1);
        let target = [Vec3::UP, Vec3::FORWARD, Vec3::LEFT].map(|p| Transform::at(p).matrix());
        let mut actual = target.map(|p| Transform::at(Vec3::RIGHT * 6. + turn * p.origin));
        let (got, distance) = align(&target, &actual, 1.).unwrap();
        assert!(distance < 1e-5 && (got * Vec3::FORWARD).distance_to(turn * Vec3::FORWARD) < 1e-5);
        actual[1].position += Vec3::UP * 0.3;
        let (_, distance) = align(&target, &actual, 2.).unwrap();
        assert!((distance - 0.15 / 3_f64.sqrt()).abs() < 1e-5);
    }

    #[test]
    fn the_quintic_starts_at_the_given_velocity_and_stops_smoothly() {
        for duration in [0.4, 0.8] {
            let dt = 1e-6;
            let (a, b) = weights(0., duration);
            assert_eq!((a, b), (1., 0.));
            let (p, q) = weights(dt, duration);
            assert!(((p - a) / dt).abs() < 1e-5);
            assert!(((q - b) / dt - 1. / Tick::DT).abs() < 1e-5);
            let (p, q) = weights(duration - dt, duration);
            assert!(p.abs() < 1e-12 && q.abs() < 1e-12);
            assert_eq!(weights(duration, duration), (0., 0.));
        }
    }

    #[test]
    fn the_second_picture_continues_a_turn_across_half_a_revolution() {
        let one = |rotation, position| Pose {
            bones: vec![Local { rotation, position, scale: Vec3::ONE }],
            morphs: Vec::new(),
        };
        let q = Quat::from_axis_angle(Vec3::UP, 179_f64.to_radians());
        let advance = Quat::from_axis_angle(Vec3::UP, 3_f64.to_radians());
        let previous = one(advance.inverse() * q, Vec3::RIGHT * 0.05);
        let last = one(q, Vec3::RIGHT * 0.06);
        let clip = one(Quat::IDENTITY, Vec3::ZERO);
        let next = one(Quat::from_axis_angle(Vec3::FORWARD, 0.03), Vec3::BACK * 0.01);
        let kept = differences(&one_bone(), [&previous, &last, &clip, &next]).unwrap();
        assert!(kept[3].iter().all(|n| n.abs() < 0.1));
        let doll = Doll { phase: DollPhase::Rising, clip: "rise".into(), kept, ..Doll::default() };
        let mut animator = Animator::default();
        animator.playing.push(Playing { state: "rise".into(), seconds: Tick::DT, fade: 0.4, ..Playing::default() });
        let mut result = next;
        apply(&one_bone(), &doll, &animator, &mut result);
        let got = result.bones[0];
        assert!(got.position.distance_to(Vec3::RIGHT * 0.07) < 1e-6);
        assert!((got.rotation * Vec3::FORWARD).distance_to(advance * q * Vec3::FORWARD) < 1e-5);
    }

    #[test]
    fn an_opposite_quaternion_sign_does_not_add_a_turn() {
        let pose = |rotation: Quat| Pose {
            bones: vec![Local { position: Vec3::UP, rotation, scale: Vec3::ONE }],
            morphs: Vec::new(),
        };
        for angle in [0., 1e-8, 1.5, std::f64::consts::PI - 1e-6] {
            let q = Quat::from_axis_angle(Vec3::RIGHT, angle);
            let was = pose(-q);
            let now = pose(q);
            let clip = pose(Quat::IDENTITY);
            let kept = differences(&one_bone(), [&was, &now, &clip, &clip]).unwrap();
            assert!(kept[3].iter().all(|n| n.abs() < 1e-6));
            let doll = Doll { clip: "rise".into(), kept, phase: DollPhase::Rising, ..Doll::default() };
            let mut animator = Animator::default();
            animator.playing.push(Playing { state: "rise".into(), fade: 0.4, ..Playing::default() });
            let mut result = clip.clone();
            apply(&one_bone(), &doll, &animator, &mut result);
            assert!((result.bones[0].rotation * Vec3::UP).distance_to(q * Vec3::UP) < 1e-5);
            animator.playing[0].seconds = 0.4;
            let mut result = clip.clone();
            apply(&one_bone(), &doll, &animator, &mut result);
            assert_eq!(result, clip);
        }
    }
}
