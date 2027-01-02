//! What a body does in water, on ladders and walls and at ledges. The game says where it is and how far it has got, and
//! everything else follows from that: the arms and legs are bent to where hands and feet are. So each figure with arms and
//! legs can do it, whatever clips its model has. A state or a clip with the name of the motion takes the place of that.
use crate::animator::Playing;
use crate::library::Own;
use crate::machine::Machine;
use crate::retarget::{limb_of, part};
use crate::skeleton::{Pose, Skeleton};
use crate::space::{By, conjugate, direction, dot, length, mix, turn, turn_to};
use crate::value::Parameter;
use agentengine_core::math::real;
use agentengine_core::{Quat, Transform3D, Vec2, Vec3};
use agentengine_reflect::Reflect;
use std::collections::BTreeMap;
use std::f32::consts::PI;

/// What the whole body is busy with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Motion {
    /// Nothing but what its graph says.
    #[default]
    Free,
    Swim,
    Dive,
    Ladder,
    Climb,
    Hang,
    PullUp,
    Vault,
}

impl Motion {
    /// The state or the clip of a model that is played instead.
    pub fn name(self) -> &'static str {
        match self {
            Self::Free => "",
            Self::Swim => "swim",
            Self::Dive => "dive",
            Self::Ladder => "ladder",
            Self::Climb => "climb",
            Self::Hang => "hang",
            Self::PullUp => "pull_up",
            Self::Vault => "vault",
        }
    }
}

/// Where it is in that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Moment {
    pub motion: Motion,
    /// What it holds, in the world: an edge, a place on a wall, or the middle of a ladder at the height of the feet.
    pub hold: Vec3,
    /// Level and away from that.
    pub away: Vec3,
    /// How far it has got, in metres: up, and along to the left of somebody who looks at what it holds. In water the second
    /// one is the way that it has swum. On a ladder the first one counts from its foot.
    pub gone: Vec2,
    /// How far a ladder goes on above its feet, in metres.
    pub above: f32,
    /// Metres per second in the world.
    pub velocity: Vec3,
}

/// A figure that swims or climbs. `step.physics` of `agentengine-game` writes it for those who are `agile`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Traversal {
    pub now: Moment,
    /// What fades away.
    pub before: Moment,
    /// Seconds that it had taken when the change came.
    pub lasted: f64,
    /// Seconds since the change.
    pub since: f64,
    /// Seconds in all, for strokes and breath. Nothing of that goes on while the figure stands frozen.
    pub time: f64,
    /// `step.physics` has written it, so it ends when the character is no longer `agile`.
    pub by_physics: bool,
}

/// Seconds from one motion to the next.
const CHANGE: f64 = 0.22;

impl Traversal {
    /// Take the moment of a new step. Gives `None` when there is nothing to see any more.
    pub fn next(old: Option<&Self>, now: Moment, seconds: f64) -> Option<Self> {
        let Some(mut own) = old.copied() else {
            return (now.motion != Motion::Free).then_some(Self { now, ..Self::default() });
        };
        own.since += seconds;
        own.time += seconds;
        if own.now.motion != now.motion {
            (own.before, own.lasted, own.since) = (own.now, own.since, 0.);
        }
        own.now = now;
        (now.motion != Motion::Free || own.since < CHANGE).then_some(own)
    }
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
fn sin(turns: f32) -> f32 {
    real::sincosf(turns * 2. * PI).0
}
fn cos(turns: f32) -> f32 {
    real::sincosf(turns * 2. * PI).1
}
/// From one value to the next, soft at each of them, in a circle of 1.
fn circle<const N: usize>(points: [(f32, [f32; 3]); N], t: f32) -> [f32; 3] {
    let t = t.rem_euclid(1.);
    let next = points.iter().position(|(at, _)| *at > t);
    let (a, b) = match next {
        Some(0) | None => (points[N - 1], points[0]),
        Some(next) => (points[next - 1], points[next]),
    };
    let long = (b.0 - a.0).rem_euclid(1.).max(1e-4);
    let part = ease((t - a.0).rem_euclid(1.) / long);
    [0, 1, 2].map(|i| a.1[i] + (b.1[i] - a.1[i]) * part)
}

/// One that goes hand over hand: where a hand or a foot is, compared to the middle of its reach, and how far it is off
/// what it holds. It stays at its place while the body goes on, and then goes two rungs further.
fn reach(at: f32, rung: f32, second: bool) -> (f32, f32) {
    let cycle = at / (2. * rung) - if second { 0.5 } else { 0. };
    let part = cycle - cycle.floor();
    let swing = ((part - 0.62) / 0.38).clamp(0., 1.);
    (2. * rung * (ease(swing) - part), sin(swing * 0.5))
}

/// The bones that it takes, and how long they are in this figure.
struct Body<'a> {
    skeleton: &'a Skeleton,
    hips: usize,
    trunk: &'a [usize],
    head: Option<usize>,
    /// The left one and the right one.
    hands: [usize; 2],
    feet: [usize; 2],
    shoulders: [usize; 2],
    thighs: [usize; 2],
    rest: &'a Pose,
    /// How high the hips and the shoulders are at rest, and the length of an arm and a leg.
    hip: f32,
    shoulder: f32,
    arm: f32,
    leg: f32,
    /// From the ankle down to the sole.
    sole: f32,
}

const SIDES: [f32; 2] = [-1., 1.];

impl<'a> Body<'a> {
    /// `None` for an animal or a thing.
    fn of(machine: &'a Machine, rest: &'a Pose) -> Option<Self> {
        let (skeleton, parts) = (&machine.rig.skeleton, &machine.parts);
        let both = |name: &str| Some([part(skeleton, name, Some(0))?, part(skeleton, name, Some(1))?]);
        let (hands, feet) = (both("hand")?, both("foot")?);
        let (shoulders, thighs) = (both("upper_arm")?, both("thigh")?);
        let at = |bone: usize| rest.position(skeleton, bone);
        let long = |end: usize| {
            let (upper, lower) = limb_of(skeleton, end)?;
            Some(length(at(lower) - at(upper)) + length(at(end) - at(lower)))
        };
        Some(Self {
            skeleton,
            hips: parts.hips?,
            trunk: &parts.trunk,
            head: parts.head,
            hands,
            feet,
            shoulders,
            thighs,
            rest,
            hip: at(thighs[0]).y,
            shoulder: at(shoulders[0]).y,
            arm: long(hands[0])?,
            leg: long(feet[0])?,
            sole: at(feet[0]).y.max(0.),
        })
        // One of a size without sense goes on as it does.
        .filter(|body| [body.hip, body.shoulder, body.arm, body.leg].iter().all(|far| (1e-4..1e6).contains(far)))
    }

    fn shift(&self, by: Vec3, pose: &mut Pose) {
        let above = self.skeleton.bones[self.hips].parent;
        let above = above.map_or(Transform3D::IDENTITY, |parent| pose.place(self.skeleton, parent));
        let at = above * pose.bones[self.hips].position + by;
        pose.bones[self.hips].position = above.affine_inverse() * at;
    }
    /// Lean by so many degrees, forward above 0, with a part of it in the hips and the rest along the back.
    fn lean(&self, hips: f32, back: f32, pose: &mut Pose) {
        let by = |degrees: f32| Quat::from_axis_angle(Vec3::RIGHT, f64::from(-degrees).to_radians());
        pose.turn_bone(self.skeleton, self.hips, by(hips));
        for bone in self.trunk {
            pose.turn_bone(self.skeleton, *bone, by(back / self.trunk.len() as f32));
        }
    }
    fn nod(&self, up: f32, pose: &mut Pose) {
        if let Some(head) = self.head {
            pose.turn_bone(self.skeleton, head, Quat::from_axis_angle(Vec3::RIGHT, f64::from(up).to_radians()));
        }
    }
    /// Bring a hand or a foot to a place, with the elbow or the knee towards `bend`, and point it somewhere.
    fn bring(&self, end: usize, to: Vec3, bend: Vec3, points: Option<Vec3>, pose: &mut Pose) {
        let skeleton = self.skeleton;
        let Some((upper, lower)) = limb_of(skeleton, end) else { return };
        crate::ik::joints(skeleton, [upper, lower, end], to, Some(bend), 1., pose);
        let rest = self.rest.heading(skeleton, Some(end));
        let now = pose.heading(skeleton, Some(end));
        let is_foot = self.feet.contains(&end);
        // Which way the fingers or the toes point, at rest and now.
        let at = |bone: usize| self.rest.position(skeleton, bone);
        let own = if is_foot { Vec3::FORWARD } else { direction(at(end) - at(lower), Vec3::DOWN) };
        let now_points = turn(now * conjugate(rest), own);
        let Some(points) = points else { return };
        pose.turn_bone(skeleton, end, turn_to(now_points, direction(points, now_points)));
    }
    fn sides(&self, bones: [usize; 2], pose: &Pose) -> [Vec3; 2] {
        bones.map(|bone| pose.position(self.skeleton, bone))
    }
}

/// Of a pose in the space of the model.
struct Frame {
    /// The place that is held, and the way out from there, to the right of who looks at it and up.
    hold: Vec3,
    out: Vec3,
    right: Vec3,
    velocity: Vec3,
}

const UP: Vec3 = Vec3::UP;

/// Let the body do what the moment asks for, on top of all that its graph plays.
/// `fit` gives a pose the size and the build of this figure.
pub(crate) fn apply(
    machine: &Machine,
    own: &Own,
    (traversal, parameters): (&Traversal, &BTreeMap<String, Parameter>),
    fit: &dyn Fn(&mut Pose),
    pose: &mut Pose,
) {
    let mut rest = machine.rig.skeleton.rest.clone();
    fit(&mut rest);
    let rest = &rest;
    let time = traversal.time;
    let shape = |moment: &Moment, since: f64| -> Option<Pose> {
        if moment.motion == Motion::Free {
            return None;
        }
        if let Some(mut pose) = clip(machine, moment, since, parameters) {
            fit(&mut pose);
            return Some(pose);
        }
        let body = Body::of(machine, rest)?;
        let inward = own.place.affine_inverse();
        // Also in a mirror each way has to lead to where the place is.
        let within = |way: Vec3| inward.basis * way;
        let size = length(own.place.basis.column(1)).max(1e-3);
        let out = within(moment.away);
        let out = direction(Vec3::new(out.x, 0., out.z), Vec3::BACK);
        let frame =
            Frame { hold: inward * moment.hold, out, right: out.by(-1.).cross(UP), velocity: within(moment.velocity) };
        let gone = [moment.gone.x / size, moment.gone.y / size];
        let mut pose = rest.clone();
        match moment.motion {
            Motion::Swim | Motion::Dive => {
                body.swim(&frame, moment.motion == Motion::Dive, gone[1], time as f32, &mut pose)
            }
            Motion::Ladder => {
                body.climb(&frame, [gone[0], 0.], Some([0.3, moment.above].map(|far| far / size)), &mut pose)
            }
            Motion::Climb => body.climb(&frame, gone, None, &mut pose),
            Motion::Hang => body.hang(&frame, gone[1], time as f32, &mut pose),
            _ => body.pull_up(&frame, moment.motion == Motion::Vault, &mut pose),
        }
        Some(pose)
    };
    let from = shape(&traversal.before, traversal.lasted + traversal.since);
    let to = shape(&traversal.now, traversal.since);
    let part = ease((traversal.since / CHANGE) as f32);
    match (from, to) {
        (None, None) => {}
        (None, Some(to)) => pose.blend(&to, part),
        (Some(from), None) => pose.blend(&from, 1. - part),
        (Some(mut from), Some(to)) => {
            from.blend(&to, part);
            *pose = from;
        }
    }
}

/// What the model itself has for this.
fn clip(machine: &Machine, moment: &Moment, since: f64, given: &BTreeMap<String, Parameter>) -> Option<Pose> {
    let state = machine.find(moment.motion.name())?;
    let facts = &machine.states[state];
    // What climbs or swims goes on as far as the body does, and the rest by the clock.
    let way = f64::from(moment.gone.x.abs() + moment.gone.y.abs());
    let once = matches!(moment.motion, Motion::PullUp | Motion::Vault);
    let seconds = if matches!(moment.motion, Motion::Ladder | Motion::Climb) { way / 1.2 } else { since };
    if facts.matching.is_some() {
        return None;
    }
    let name = moment.motion.name().into();
    let mut playing = Playing { state: name, time: seconds * facts.speed, once, ..Playing::default() };
    playing.at = playing.target(machine, facts, given);
    let mix = crate::animator::mix(machine, facts, playing.at, None);
    // A clip with steps goes by these.
    let phase = playing.time * mix.cycles;
    playing.phase = if once || facts.once { phase.min(1.) } else { phase.rem_euclid(1.) };
    let mut pose = machine.rig.skeleton.rest.clone();
    machine.sample(&playing, facts, &mix, &mut pose);
    Some(pose)
}

impl Body<'_> {
    fn climb(&self, frame: &Frame, [high, left]: [f32; 2], ladder: Option<[f32; 2]>, pose: &mut Pose) {
        let Frame { hold, out, right, .. } = *frame;
        let [rung, most] = ladder.unwrap_or([0.17 * self.shoulder, f32::INFINITY]);
        // The plane that it holds: the hold is as high as its feet on a ladder, and as its chest on a wall.
        let wall = |aside: f32, up: f32, off: f32| {
            let at = hold + right.by(aside) + out.by(off);
            Vec3::new(at.x, up, at.z)
        };
        // Close to it, with the weight over the foot that stands.
        let (foot, _) = reach(high, rung, true);
        let near = dot(hold, out).abs() - 0.24 * self.shoulder;
        self.shift(out.by(-near.clamp(0., 0.2)) + right.by(0.1 * foot), pose);
        self.lean(4., -6., pose);
        self.nod(14., pose);
        let wide = if ladder.is_some() { 0.13 } else { 0.24 } * self.shoulder;
        for (i, side) in SIDES.into_iter().enumerate() {
            let pair = |second: bool, aside: f32, up: f32| {
                // On a ladder the rungs are where they are. The middle of the reach is at this height.
                let middle = up + 0.7 * rung;
                let (rise, lift) = reach(high + middle, rung, second);
                let (along, off) = if ladder.is_some() { (0., 0.) } else { reach(-left + aside, 0.8 * rung, second) };
                (aside + along + if ladder.is_some() { 0. } else { 0.5 * rung }, middle + rise, lift.max(off))
            };
            let (x, y, lift) = pair(i == 1, side * wide, self.shoulder + 0.22 * self.arm);
            // Over its end there is only the floor to lean on.
            let (y, over) = (y.min(most + 0.16 * self.arm), (y - most).clamp(0., 0.25 * self.arm));
            let palm = wall(x, y - 0.1 * self.arm, 0.1 * self.arm + lift * 0.12 - over);
            let elbow = right.by(side * 0.7) - UP.by(0.8) + out.by(0.5);
            self.bring(self.hands[i], palm, elbow, Some(UP.by(0.8) - out.by(0.6)), pose);
            let (x, y, lift) = pair(i == 0, side * wide * 0.8, 0.14 * self.leg);
            let ankle = wall(x, y + self.sole, 0.15 * self.leg + lift * 0.1);
            let knee = right.by(side * 0.8) + UP.by(0.5) - out.by(0.5);
            self.bring(self.feet[i], ankle, knee, Some(UP.by(-0.15) - out + right.by(side * 0.35)), pose);
        }
    }

    fn hang(&self, frame: &Frame, left: f32, time: f32, pose: &mut Pose) {
        let Frame { hold, out, right, .. } = *frame;
        let breath = sin(time * 0.35);
        let rung = 0.2 * self.arm;
        self.lean(-3. + breath, 5., pose);
        self.nod(18., pose);
        for (i, side) in SIDES.into_iter().enumerate() {
            let (along, lift) = reach(-left, rung, i == 1);
            let x = side * 0.17 * self.shoulder + along + rung * 0.7;
            let hand = hold + right.by(x) + out.by(0.06 * self.arm) + UP.by(lift * 0.08 - 0.05 * self.arm);
            let elbow = right.by(side * 0.6) - UP + out.by(0.6);
            self.bring(self.hands[i], hand, elbow, Some(UP.by(0.35) - out), pose);
            let (along, lift) = reach(-left, rung, i == 0);
            let x = side * 0.08 * self.shoulder + (along + rung * 0.7) * 0.8;
            let high = self.sole + 0.13 * self.leg + if i == 0 { 0.1 * self.leg } else { 0. };
            let at = hold + right.by(x) + out.by(0.17 * self.leg + lift * 0.08);
            let knee = right.by(side * 0.45) - out + UP.by(0.2);
            self.bring(self.feet[i], Vec3::new(at.x, high, at.z), knee, Some(UP.by(0.5) - out), pose);
        }
    }

    fn pull_up(&self, frame: &Frame, over: bool, pose: &mut Pose) {
        let Frame { hold, out, right, .. } = *frame;
        // How far the edge is above its feet, and how far the body is past it.
        let edge = hold.y;
        let past = (dot(hold, out) + 0.2 * self.shoulder).max(0.);
        let done = ease(past / (0.3 * self.shoulder));
        let high = (edge / self.shoulder).clamp(0., 1.3);
        // It bends over the edge most when that is at its waist.
        let bent = ease(1. - (high - 0.5).abs() / 0.6) * (1. - done);
        if over {
            return self.vault(frame, high, pose);
        }
        self.lean(28. * bent, 22. * bent, pose);
        self.nod(25. * bent, pose);
        let arms = self.sides(self.shoulders, pose);
        for (i, side) in SIDES.into_iter().enumerate() {
            // The hands stay at the edge as long as they get there, and then they swing down to its sides.
            let grip = hold
                + right.by(side * 0.17 * self.shoulder)
                + UP.by(-0.05 * self.arm * ease(high * 2. - 1.))
                + out.by(0.06 * self.arm * ease(high * 2. - 1.) - 0.08 * self.arm * (1. - ease(high * 2. - 1.)));
            let loose = arms[i] + right.by(side * 0.14) - UP.by(0.93 * self.arm) - out.by(0.08);
            let free = ease(1. - high / 0.38).max(done);
            let hand = mix(grip, loose, free);
            let elbow = right.by(side * 0.7) + out.by(0.8) - UP.by(0.3 * ease(high - 0.5));
            let fingers = mix(UP.by(0.5 * ease(high * 2. - 1.)) - out, UP.by(-1.), free);
            self.bring(self.hands[i], hand, elbow, Some(fingers), pose);
            let stand = self.rest.position(self.skeleton, self.feet[i]);
            let foot = if i == 0 {
                // The first one steps onto the edge as soon as it gets there.
                let on = ease((0.72 - high) / 0.34);
                let top = hold + right.by(side * 0.09 * self.shoulder) - out.by(0.2 * self.leg) + UP.by(self.sole);
                let below = hold + right.by(side * 0.09) + out.by(0.2 * self.leg);
                let below =
                    Vec3::new(below.x, self.sole + 0.18 * self.leg + 0.25 * self.leg * ease(1.3 - high), below.z);
                let way = mix(below, top, on) + (UP.by(0.1) + out.by(0.14)).by(self.leg * sin(on * 0.5));
                mix(way, stand, done.max(ease(1. - high / 0.12)))
            } else {
                let below = hold + right.by(side * 0.07) + out.by(0.24 * self.leg);
                let below =
                    Vec3::new(below.x, self.sole + 0.05 * self.leg + 0.16 * self.leg * ease(1. - high), below.z);
                mix(below, stand, done.max(ease(1. - high / 0.1)))
            };
            let knee = right.by(side * 0.35) - out + UP.by(0.3);
            let toes = mix(UP.by(-0.5) - out, out.by(-1.), done.max(ease(1. - high)));
            self.bring(self.feet[i], foot, knee, Some(toes), pose);
        }
    }

    /// On one hand over something low, with both legs beside it.
    fn vault(&self, frame: &Frame, high: f32, pose: &mut Pose) {
        let Frame { hold, out, right, .. } = *frame;
        // The body of the physics goes over it on straight legs. The hips stay just above it instead.
        let flies = ease(1. - high / 0.5);
        let turn = |axis: Vec3, degrees: f32| Quat::from_axis_angle(axis, f64::from(degrees * flies).to_radians());
        self.shift(UP.by(-0.68 * self.leg * flies), pose);
        self.lean(34. * flies, 14. * flies, pose);
        // The side with the hand goes down.
        pose.turn_bone(self.skeleton, self.hips, turn(out, 24.));
        self.nod(34. * flies, pose);
        let (arms, legs) = (self.sides(self.shoulders, pose), self.sides(self.thighs, pose));
        let grip = hold - out.by(0.06) - right.by(0.2 * self.shoulder) + UP.by(0.1 * self.arm);
        // It holds on as long as the arm gets there.
        let far = length(grip - arms[0]);
        let free = ease((far / self.arm - 1.) / 0.35);
        let back = arms[0] - UP.by(0.7 * self.arm) + out.by(0.5 * self.arm);
        self.bring(self.hands[0], mix(grip, back, free), out - right.by(0.5), Some(-out - right.by(0.4)), pose);
        let wide = arms[1] + right.by(0.75 * self.arm) - UP.by(0.35 * self.arm) - out.by(0.2 * self.arm);
        self.bring(self.hands[1], wide, out - UP, None, pose);
        for (i, side) in SIDES.into_iter().enumerate() {
            let tucked = right.by(0.52 * self.leg + 0.06 * side) - UP.by(0.14 * self.leg)
                + out.by(0.12 * self.leg * (1. - side));
            let loose = UP.by(-0.8 * self.leg) + out.by(0.2 * self.leg * side);
            let foot = legs[i] + mix(loose, tucked, flies);
            self.bring(
                self.feet[i],
                foot,
                UP.by(0.6) - out,
                Some(right.by(flies) - out.by(1.2 - flies) - UP.by(0.2)),
                pose,
            );
        }
    }

    fn swim(&self, frame: &Frame, dives: bool, gone: f32, time: f32, pose: &mut Pose) {
        let velocity = frame.velocity;
        let level = length(Vec3::new(velocity.x, 0., velocity.z));
        let speed = length(velocity);
        // How much it swims, and not only keeps its place.
        let goes = ease(if dives { speed } else { level } / 1.1);
        let ahead = ease(f32::max(0., -velocity.z) / 0.8).max(if dives { goes } else { 0. });
        let climbs = if dives { real::atan2f(velocity.y, level.max(0.15)) * 180. / PI } else { 0. };
        // At the surface the head stays above it, and in the depth the body goes where it swims.
        let (still, going) = if dives { (35., 88. - climbs.clamp(-85., 85.)) } else { (6., 70.) };
        let lean = still + (going - still) * ahead.min(goes);
        let middle = if dives { 0.5 * (self.shoulder / 0.82) } else { self.hip + 0.17 * self.shoulder * ahead };
        self.shift(UP.by(middle - self.hip + 0.012 * sin(time * 0.5)), pose);
        self.lean(lean * 0.9, lean * 0.1, pose);
        self.nod((lean * 0.75).min(62.), pose);

        // Along the body to the head, out of the chest, and to the right.
        let by = Quat::from_axis_angle(Vec3::RIGHT, f64::from(-lean).to_radians());
        let (long, front, right) = (turn(by, UP), turn(by, Vec3::FORWARD), Vec3::RIGHT);
        let stroke = gone / 1.5 + time * 0.12;
        let (arms, legs) = (self.sides(self.shoulders, pose), self.sides(self.thighs, pose));
        for (i, side) in SIDES.into_iter().enumerate() {
            // To the side, towards the head, out of the chest: glide, pull, gather, and ahead again.
            let [a, b, c] = circle(
                [
                    (0., [0.1, 0.93, 0.1]),
                    (0.2, [0.12, 0.95, 0.06]),
                    (0.42, [0.78, 0.35, 0.3]),
                    (0.58, [0.4, -0.05, 0.5]),
                    (0.74, [0.05, 0.3, 0.5]),
                ],
                stroke,
            );
            let scull = time * 0.8;
            let (d, e, f) = (0.62 + 0.16 * sin(scull), -0.42 + 0.05 * cos(2. * scull), 0.5 + 0.14 * cos(scull));
            let part = |swims: f32, treads: f32| (treads + (swims - treads) * goes) * self.arm;
            let to = arms[i] + right.by(side * part(a, d)) + long.by(part(b, e)) + front.by(part(c, f));
            let elbow = right.by(side) - front.by(0.2) - long.by(0.35);
            let fingers = direction(to - arms[i], long) + right.by(side * 0.2 * (1. - goes));
            self.bring(self.hands[i], to, elbow, Some(fingers), pose);

            // A frog kick: together and long, drawn up, out and back.
            let [a, b, c] = circle(
                [
                    (0., [0.06, -0.97, 0.]),
                    (0.5, [0.07, -0.96, 0.]),
                    (0.7, [0.2, -0.55, 0.12]),
                    (0.84, [0.48, -0.72, 0.02]),
                ],
                stroke,
            );
            let kick = time * 0.9 + 0.5 * i as f32;
            let (d, e, f) = (0.2 + 0.09 * sin(kick), -0.8 + 0.08 * cos(kick), 0.16 + 0.16 * cos(kick + 0.2));
            let part = |swims: f32, treads: f32| (treads + (swims - treads) * goes) * self.leg;
            let to = legs[i] + right.by(side * part(a, d)) + long.by(part(b, e)) + front.by(part(c, f));
            let knee = right.by(side * 0.7) + front.by(0.9);
            self.bring(self.feet[i], to, knee, Some(front.by(0.35 - 0.2 * goes) - long + right.by(side * 0.25)), pose);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Animator, Library, animate, mannequin};
    use agentengine_world::{Entity, Transform, World};

    fn scene(moment: Moment) -> (Library, World, Entity) {
        let mut world = World::new();
        let hero = world.spawn("hero");
        let traversal = Traversal { now: moment, since: 1., ..Traversal::default() };
        let animator = Animator { traversal: Some(traversal.into()), ..Animator::playing("mannequin", "idle") };
        world.with(hero, Transform::default()).with(hero, animator);
        let library = Library::with_mannequin();
        animate(&mut world, &library, 1. / 60.);
        (library, world, hero)
    }
    fn at(scene: &(Library, World, Entity), bone: &str) -> Vec3 {
        scene.0.bone(&scene.1, scene.2, bone).unwrap().origin
    }

    #[test]
    fn hands_stay_at_their_rungs_while_the_body_goes_up() {
        // Where a hand is that does not swing, counted from the foot of the ladder.
        let held = |high: f32, above: f32, hand: &str| {
            let hold = Vec3::new(0., 0., -0.42);
            let gone = Vec2::new(high, 0.);
            let moment = Moment { motion: Motion::Ladder, hold, away: Vec3::BACK, gone, above, ..Moment::default() };
            let scene = scene(moment);
            let at = at(&scene, hand);
            (at.y + high, at.z - hold.z)
        };
        for hand in ["hand.l", "hand.r"] {
            let places: Vec<_> = (0..60).map(|i| held(1. + i as f32 * 0.02, 9., hand)).collect();
            let stays = places.windows(2).filter(|w| (w[0].0 - w[1].0).abs() < 2e-3).count();
            assert!(stays > 30, "{hand}: {places:?}");
            assert!(places.iter().all(|(_, off)| (-0.02..0.25).contains(off)), "{hand}: {places:?}");
            // At the end of it there is nothing to hold any more.
            let highest = (0..30).map(|i| held(2. + i as f32 * 0.02, 1., hand).0 - 3. - i as f32 * 0.02);
            assert!(highest.fold(f32::MIN, f32::max) < 0.1);
        }
    }

    #[test]
    fn hands_are_at_the_edge_that_it_hangs_from() {
        let hold = Vec3::new(0., 1.9, -0.32);
        let scene = scene(Moment { motion: Motion::Hang, hold, away: Vec3::BACK, ..Moment::default() });
        for hand in ["hand.l", "hand.r"] {
            let off = at(&scene, hand) - hold;
            assert!(off.y.abs() < 0.12 && off.z.abs() < 0.12, "{off:?}");
        }
        assert!(at(&scene, "hand.l").x < 0. && at(&scene, "hand.r").x > 0.);
    }

    #[test]
    fn it_fades_in_and_out_and_leaves_nothing_behind() {
        let up = Moment { motion: Motion::Climb, ..Moment::default() };
        assert_eq!(Traversal::next(None, Moment::default(), 0.1), None);
        let mut own = Traversal::next(None, up, 0.1);
        assert_eq!(own.unwrap().since, 0.);
        own = Traversal::next(own.as_ref(), Moment::default(), 0.1);
        assert_eq!(own.unwrap().before.motion, Motion::Climb);
        own = Traversal::next(own.as_ref(), Moment::default(), 0.1);
        own = Traversal::next(own.as_ref(), Moment::default(), 0.1);
        assert!(own.is_some());
        assert_eq!(Traversal::next(own.as_ref(), Moment::default(), 0.1), None);
    }

    #[test]
    fn a_clip_of_the_model_takes_its_place() {
        let mut model = mannequin().clone();
        model.animations.iter_mut().find(|clip| clip.name == "wave").unwrap().name = "hang".into();
        let hang =
            Moment { motion: Motion::Hang, hold: Vec3::new(0., 1.9, -0.3), away: Vec3::BACK, ..Moment::default() };
        let (mut library, world, hero) = scene(hang);
        let plain = library.bone(&world, hero, "hand.r").unwrap().origin;
        library.add("mannequin", &model);
        let own = library.bone(&world, hero, "hand.r").unwrap().origin;
        assert!((own - plain).length() > 0.05, "{own:?} {plain:?}");
    }

    #[test]
    fn a_clip_that_has_ended_fades_from_its_end() {
        let mut model = mannequin().clone();
        model.animations.iter_mut().find(|clip| clip.name == "walk").unwrap().name = "pull_up".into();
        let up = Moment { motion: Motion::PullUp, ..Moment::default() };
        let (mut library, mut world, hero) = scene(up);
        library.add("mannequin", &model);
        let mut foot = |traversal: Traversal| {
            world.get_mut::<Animator>(hero).unwrap().traversal = Some(traversal.into());
            library.bone(&world, hero, "foot.l").unwrap().origin
        };
        let last = Traversal { now: up, since: 0.4, ..Traversal::default() };
        let next = Traversal::next(Some(&last), Moment::default(), 1. / 60.).unwrap();
        let (last, next, first) = (foot(last), foot(next), foot(Traversal { now: up, ..Traversal::default() }));
        assert!(last.distance_to(first) > 0.1, "{last:?} {first:?}");
        assert!(last.distance_to(next) < 0.06, "{last:?} {next:?}");
    }

    #[test]
    fn strange_numbers_bend_nobody_out_of_the_world() {
        for motion in
            [Motion::Swim, Motion::Dive, Motion::Ladder, Motion::Climb, Motion::Hang, Motion::PullUp, Motion::Vault]
        {
            for far in [0., 1e9, -1e9] {
                let scene = scene(Moment {
                    motion,
                    hold: Vec3::new(far, far, 0.),
                    gone: Vec2::new(far, -far),
                    velocity: Vec3::new(far, 0., far),
                    ..Moment::default()
                });
                for bone in ["hand.l", "foot.r", "head"] {
                    let at = at(&scene, bone);
                    assert!(at.length() < 4., "{motion:?} {far}: {at:?}");
                }
            }
        }
    }

    const SWIMS: Moment = Moment {
        motion: Motion::Swim,
        hold: Vec3::ZERO,
        away: Vec3::ZERO,
        gone: Vec2::new(0., 0.4),
        above: 0.,
        velocity: Vec3::new(0., 0., -2.),
    };

    #[test]
    fn a_mirror_shows_the_same_stroke_and_the_clock_changes_nothing() {
        let (library, mut world, hero) = scene(SWIMS);
        let head = library.bone(&world, hero, "head").unwrap().origin;
        assert!(head.z < -0.3, "it lies in the water: {head:?}");
        let early = library.pose_at(&world, hero, 0).unwrap();
        assert!(early == library.pose_at(&world, hero, 500).unwrap());
        for mirror in [Vec3::new(-1., 1., 1.), Vec3::new(1., 1., -1.)] {
            let parent = world.spawn_unnamed();
            world.with(parent, Transform { scale: mirror, ..Transform::default() });
            world.attach(hero, Some(parent)).unwrap();
            let seen = library.bone(&world, hero, "head").unwrap().origin;
            // With -Z turned around it swims backwards, and stands up in the water for that.
            assert!(if mirror.z < 0. { seen.y > head.y + 0.1 } else { seen.distance_to(head) < 0.02 }, "{seen:?}");
        }
    }

    #[test]
    fn a_clip_with_steps_goes_on_with_the_way() {
        let scene = |high: f32, text: &str| {
            let gone = Vec2::new(high, 0.);
            let (mut library, mut world, hero) = scene(Moment { motion: Motion::Ladder, gone, ..Moment::default() });
            library.add_graph("climber", "climber.toml", text).unwrap();
            world.get_mut::<Animator>(hero).unwrap().graph = "climber".into();
            library.bone(&world, hero, "foot.l").unwrap().origin
        };
        let text = "[states.idle]\nclip = 'idle'\n[states.ladder]\nclip = 'walk'\nspeed = 2";
        assert!(scene(0., text).distance_to(scene(0.15, text)) > 0.1);
        // So large that it has no numbers any more.
        scene(0.1, "[states.idle]\nclip = 'idle'\n[figure]\nscale = 1e50");
    }
}
