//! Place feet on a changing ground path at cook time. No playback state is needed.
use super::features::turn;
use super::path::LOOP_ANGLE;
use super::{Body, Sample};
use crate::rig::Foot;
use crate::space::{self, By, mix};
use crate::{Clip, Skeleton};
use agentengine_core::{Fault, Quat, Result, Vec3, math::real};
use std::f32::consts::PI;

#[derive(Clone, Copy)]
pub(super) struct Cycle {
    /// Unwrapped stride count with zero in the middle of left support.
    pub phase: f32,
    pub run: f32,
    pub moving: f32,
    pub stride: Vec3,
}

impl Cycle {
    fn distance(self, side: usize) -> f32 {
        let phase = self.phase - 0.5 * side as f32;
        (phase - phase.round()).abs()
    }

    fn half(self) -> f32 {
        // Walking supports the body for nearly half a stride. Running leaves time in the air.
        0.24 + (0.16 - 0.24) * self.run
    }

    fn down(self, side: usize) -> bool {
        self.moving <= 0.025 || self.distance(side) <= self.half()
    }
}

fn ease(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * x * (10.0 + x * (6.0 * x - 15.0))
}

fn ground(p: Vec3) -> Vec3 {
    Vec3::new(p.x, 0.0, p.z)
}

struct Leg {
    side: usize,
    sign: f32,
    right: Vec3,
    foot: Foot,
    knee: usize,
    thigh: usize,
    ankle_height: f32,
    toe_height: f32,
}

#[derive(Clone, Copy)]
struct Step {
    toe: Vec3,
    ankle: Vec3,
    hip: Vec3,
    rotation: Quat,
    sole: f32,
    length: f32,
}

impl Leg {
    fn new(skeleton: &Skeleton, foot: Foot, side: usize, right: Vec3) -> Result<Self> {
        let parent = |bone: usize| {
            skeleton.bones[bone]
                .parent
                .ok_or_else(|| Fault::new("a mannequin foot has no leg above it").fix("restore the built-in mannequin"))
        };
        let knee = parent(foot.ankle)?;
        Ok(Self {
            side,
            sign: if side == 0 { -1.0 } else { 1.0 },
            right,
            foot,
            knee,
            thigh: parent(knee)?,
            ankle_height: skeleton.rest.position(skeleton, foot.ankle).y,
            toe_height: skeleton.rest.position(skeleton, foot.toe).y,
        })
    }

    fn rotate(&self, step: &mut Step, target: Quat, weight: f32) {
        let rotation = space::between(step.rotation, target, weight);
        let delta = rotation * space::conjugate(step.rotation);
        step.toe = step.ankle + space::turn(delta, step.toe - step.ankle);
        step.rotation = rotation;
        step.sole = (step.toe.y - self.toe_height).min(step.ankle.y - self.ankle_height);
    }

    fn trace(&self, skeleton: &Skeleton, samples: &[Sample], cycles: &[Cycle]) -> Vec<Step> {
        let rest = skeleton.rest.heading(skeleton, Some(self.foot.ankle));
        let yaw = real::atan2f(-self.right.z, self.right.x);
        let flat = Quat::from_axis_angle(Vec3::UP, f64::from(yaw) - 0.12 * f64::from(self.sign)) * rest;
        let mut steps: Vec<_> = samples
            .iter()
            .zip(cycles)
            .map(|(sample, cycle)| {
                let [toe, ankle, hip, knee] =
                    [self.foot.toe, self.foot.ankle, self.thigh, self.knee].map(|j| sample.pose.position(skeleton, j));
                let rotation = sample.pose.heading(skeleton, Some(self.foot.ankle));
                let length = space::length(knee - hip) + space::length(ankle - knee);
                let mut step = Step { toe, ankle, hip, rotation, sole: 0.0, length };
                // Flatten the sole as it approaches the floor, keeping the roll during swing.
                let half = cycle.half();
                let lift = ease((cycle.distance(self.side) - half + 0.08) / (0.58 - half));
                // For yaw about the vertical, |w/y| falls from one at a quarter turn
                // to zero at a half turn. Ease out the yaw correction so both arcs
                // meet at the authored heading while the target stays level.
                let offset = rotation * space::conjugate(flat);
                let target = if offset.y.abs() > offset.w.abs() {
                    let yaw = space::unit(Quat::new(0.0, offset.y, 0.0, offset.w));
                    space::between(yaw * flat, flat, ease((offset.w / offset.y).abs()))
                } else {
                    flat
                };
                self.rotate(&mut step, target, 0.88 * (1.0 - 0.74 * lift * cycle.moving));
                step
            })
            .collect();

        // Turn towards the middle orientation of this stance. Limit how far the
        // ankle can counter-rotate in a pivot and release over five samples.
        let mut bearings = vec![None; samples.len()];
        let mut start = 0;
        for span in cycles.chunk_by(|a, b| a.down(self.side) == b.down(self.side)) {
            let end = start + span.len();
            if span[0].down(self.side) {
                let a = (start + end - 1) / 2;
                let b = (start + end) / 2;
                let angle = 0.5 * (samples[a].yaw + samples[b].yaw);
                let rotation = space::between(steps[a].rotation, steps[b].rotation, 0.5);
                bearings[start..end].fill(Some((angle, rotation)));
            }
            start = end;
        }
        for (i, step) in steps.iter_mut().enumerate() {
            let near = (i.saturating_sub(4)..(i + 5).min(samples.len()))
                .filter_map(|j| bearings[j].map(|bearing| (j.abs_diff(i), bearing)))
                .min_by_key(|(distance, _)| *distance);
            if let Some((distance, (angle, rotation))) = near {
                let yaw = (angle - samples[i].yaw).clamp(-0.4, 0.4);
                let target = Quat::from_axis_angle(Vec3::UP, yaw.into()) * rotation;
                self.rotate(step, target, 0.7 * ease(1.0 - distance as f32 / 5.0));
            }
        }
        steps
    }

    // Leave room between both heels and both toes even if the body turns above the foot.
    fn outward(&self, toe: Vec3, sample: &Sample, step: Step, limit: f32) -> Vec3 {
        let local = turn(toe - sample.root, -sample.yaw);
        let ankle = local + step.ankle - step.toe;
        let out = self.right.by(self.sign);
        let edge = space::dot(ankle, out).min(space::dot(local, out));
        let shift = (0.065 - edge).clamp(0.0, limit);
        toe + turn(out.by(shift), sample.yaw)
    }

    fn targets(&self, samples: &[Sample], cycles: &[Cycle], steps: &[Step]) -> Vec<Vec3> {
        let n = samples.len();
        let world = |i: usize| samples[i].root + turn(steps[i].toe, samples[i].yaw);
        let mut goals = vec![Vec3::ZERO; n];
        let mut start = 0;
        for span in cycles.chunk_by(|a, b| a.down(self.side) == b.down(self.side)) {
            let end = start + span.len();
            if span[0].down(self.side) {
                // Prefer the center of the stance to the ends where the foot rolls.
                let mut point = Vec3::ZERO;
                let mut sum = 0.0;
                for j in start..end {
                    let cycle = cycles[j];
                    let w = (1.0 - cycle.distance(self.side) * 2.0).max(0.1);
                    let width = (space::dot(cycle.stride, self.right).abs() * 0.18).min(0.21);
                    let back = Vec3::new(-self.right.z, 0.0, self.right.x);
                    let neutral = self.right.by(self.sign * (0.127 + width)) + back.by(0.035);
                    let centered = steps[j].toe + neutral - steps[j].ankle;
                    let foot = mix(steps[j].toe, centered, 0.75 * cycle.moving.clamp(0.0, 1.0));
                    point += (samples[j].root + turn(foot, samples[j].yaw)).by(w);
                    sum += w;
                }
                let mut toe = ground(point.by(1.0 / sum));
                // Project the whole anchor, so an outward correction never slides a planted foot.
                for _ in 0..2 {
                    for j in start..end {
                        toe = self.outward(toe, &samples[j], steps[j], 0.25);
                    }
                }
                goals[start..end].fill(toe);
            }
            start = end;
        }

        let mut start = 0;
        for span in cycles.chunk_by(|a, b| a.down(self.side) == b.down(self.side)) {
            let end = start + span.len();
            if !span[0].down(self.side) {
                let a = start.saturating_sub(1);
                let b = end.min(n - 1);
                let (first, last) = (ground(world(a)), ground(world(b)));
                let from = if start == 0 { first } else { goals[a] };
                let to = if end == n { last } else { goals[b] };
                let clearance = steps[a..=b].iter().map(|p| p.sole + 0.030).fold(0.0, f32::max).clamp(0.075, 0.175);
                let movement = cycles[a..=b].iter().map(|s| s.moving).fold(0.0, f32::max);
                let height = (clearance * 0.75 + 0.03) * movement;
                for i in start..end {
                    let t = (i - a) as f32 / (b - a).max(1) as f32;
                    let lift = real::sincosf(PI * t).0;
                    let u = ease(t);
                    let residual = ground(world(i)) - mix(first, last, u);
                    let arc = mix(from, to, u) + residual.by((1.0 - 0.9) * lift * lift);
                    let y = height * lift * lift * (1.0 + 0.5 * (1.0 - lift * lift));
                    goals[i] = self.outward(arc, &samples[i], steps[i], f32::INFINITY) + Vec3::UP.by(y);
                }
            }
            start = end;
        }
        // Move the ankle by the toe's horizontal correction and the sole's vertical correction.
        for (i, goal) in goals.iter_mut().enumerate() {
            let mut ankle = steps[i].ankle + turn(ground(*goal - world(i)), -samples[i].yaw);
            ankle.y += goal.y - steps[i].sole;
            *goal = ankle;
        }
        goals
    }
}

// Use one horizontal frame for every role and change. Following the hips during
// the stride would move the anchors under a planted foot. Keep a small idle
// sway within the same tolerance as a closed loop on the original axes.
pub(super) fn right(body: &Body, idle: &Clip) -> Vec3 {
    let hips = body.rig.sample(idle, 0.0).heading(&body.rig.skeleton, Some(body.hips));
    let side = space::direction(ground(space::turn(hips, Vec3::RIGHT)), Vec3::RIGHT);
    if side.x > real::cosf(LOOP_ANGLE) { Vec3::RIGHT } else { side }
}

pub(super) fn apply(body: &Body, idle: &Clip, samples: &mut [Sample], cycles: &[Cycle]) -> Result<()> {
    let skeleton = &body.rig.skeleton;
    let side = right(body, idle);
    let Some([left, right]) = body.rig.feet else {
        return Err(Fault::new("the mannequin has no feet").fix("restore the built-in mannequin"));
    };
    let legs = [Leg::new(skeleton, left, 0, side)?, Leg::new(skeleton, right, 1, side)?];
    let steps = legs.each_ref().map(|leg| leg.trace(skeleton, samples, cycles));
    let goals = [0, 1].map(|k| legs[k].targets(samples, cycles, &steps[k]));
    let heights: Vec<_> = samples.iter().map(|s| s.pose.position(skeleton, body.hips).y).collect();
    // Lower the hips enough for both legs to reach, with a little bend left in each knee.
    let limits: Vec<_> = heights
        .iter()
        .enumerate()
        .map(|(i, &height)| {
            let mut cap = 2.0f32;
            for k in 0..2 {
                let step = steps[k][i];
                let goal = goals[k][i];
                let across = space::length(ground(goal - step.hip));
                let reach = step.length * 0.994;
                let up = real::sqrt(f64::from((reach * reach - across * across).max(0.0))) as f32;
                cap = cap.min(height + goal.y + up - step.hip.y);
            }
            cap.max(height - 0.12)
        })
        .collect();
    for (i, sample) in samples.iter_mut().enumerate() {
        // Ease the pelvis down before a long step and let it rise slowly after it.
        let (mut sum, mut weight, mut limit) = (0.0, 0.0, 2.0f32);
        for j in i.saturating_sub(4)..(i + 5).min(heights.len()) {
            let d = j.abs_diff(i) as f32;
            let w = 5.0 - d;
            sum += w * (heights[j] + 0.01).min(limits[j]);
            weight += w;
            limit = limit.min(limits[j] + 0.007 * d * d);
        }
        let drop = (sum / weight).min(limit) - heights[i];
        let pose = &mut sample.pose;
        pose.bones[body.hips].position.y += drop;
        let front = space::turn(pose.heading(skeleton, Some(body.hips)), Vec3::FORWARD);
        for k in 0..2 {
            let step = steps[k][i];
            let leg = &legs[k];
            let goal = goals[k][i];
            let axis = space::direction(goal - step.hip, Vec3::DOWN);
            let own = pose.position(skeleton, leg.knee) - step.hip - Vec3::UP.by(drop);
            let bend = space::direction(own - axis.by(space::dot(own, axis)), front);
            pose.reach(skeleton, leg.foot.ankle, goal, Some(mix(bend, front, 0.7)));
            let after = pose.heading(skeleton, Some(leg.foot.ankle));
            pose.turn_bone(skeleton, leg.foot.ankle, step.rotation * space::conjugate(after));
        }
    }
    Ok(())
}
