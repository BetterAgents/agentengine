//! Joints between bodies.
use super::dim::*;
use super::events::Event;
use super::physics::{Link, Physics};
use super::sync::{global, relative};
use super::{Joint, JointKind};
use crate::common::{Motor, Refusal, refuse};
use agentengine_world::{Entity, World};
use serde::{Deserialize, Serialize};

/// How hard a motor holds its speed.
const GRIP: f32 = 1000.;
/// How fast a motor with a target goes there: the part of the way per second.
const EAGER: f32 = 10.;

/// What a motor should have done in the last step.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) struct Drive {
    at: f32,
    wish: f32,
    extra: f32,
}

/// The motor of a joint and the axis that it drives.
fn motor(kind: &JointKind) -> Option<(JointAxis, &Motor)> {
    match kind {
        JointKind::Hinge { motor: Some(motor), .. } => Some((JointAxis::AngX, motor)),
        JointKind::Slider { motor: Some(motor), .. } => Some((JointAxis::LinX, motor)),
        _ => None,
    }
}

/// What decides where the two are fastened. The rest can change while they hold.
fn same_place(a: &Joint, b: &Joint) -> bool {
    let axis = |kind: &JointKind| axis_of(kind).map(inward);
    a.to == b.to
        && a.anchor == b.anchor
        && a.to_anchor == b.to_anchor
        && std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
        && axis(&a.kind) == axis(&b.kind)
}

impl Physics {
    /// Make, change and remove joints until they are like the components.
    pub(super) fn fasten(&mut self, world: &mut World) -> bool {
        let mut unchanged = true;
        for index in 0..self.state.links.len() {
            let Some(link) = &self.state.links[index] else { continue };
            let entity = Entity::from_bits(link.entity);
            let wanted = world.get::<Joint>(entity);
            if wanted.is_none() && link.joint.is_none() && link.fastened.is_none() {
                continue;
            }
            // A joint on the body itself, still going to the same body, needs
            // no work. In particular this leaves sleeping chains alone.
            if let Some(wanted) = wanted
                && let Some(held) = link.fastened.and_then(|handle| self.state.joints.get(handle))
                && link.rigid == Some(held.body2())
                && link.joint.as_deref() == Some(wanted)
                && wanted.to.map_or(self.state.world, |to| self.link(to)?.rigid) == Some(held.body1())
            {
                continue;
            }
            // Look up both bodies before taking the link out of the table.
            unchanged = false;
            let carrier = self.carrier(world, entity);
            let other = wanted.and_then(|joint| joint.to).and_then(|to| self.carrier(world, to));
            let mut link = self.state.links[index].take().expect("it was just there");
            let made = wanted.map(|wanted| self.join(world, &mut link, entity, wanted, carrier, other));
            match made {
                Some(Ok(())) => {}
                Some(Err((cause, fix))) => {
                    link.problems.retain(|problem| problem.cause != cause);
                    link.problems.push(link.problem(cause, fix));
                    self.loosen(&mut link);
                }
                None => self.loosen(&mut link),
            }
            match wanted {
                Some(wanted) if link.joint.as_deref() != Some(wanted) => {
                    **link.joint.get_or_insert_default() = wanted.clone();
                }
                None => link.joint = None,
                _ => {}
            }
            // It broke because the other one is gone.
            if link.joint.is_some() && link.fastened.is_none() && link.length < 0. {
                world.remove::<Joint>(entity);
                link.joint = None;
                link.length = 0.;
                self.state.upcoming.push(Event::Broke { joint: entity });
            }
            self.state.links[index] = Some(link);
        }
        unchanged
    }

    fn loosen(&mut self, link: &mut Link) {
        if let Some(handle) = link.fastened.take() {
            remove_joint(&mut self.state.joints, handle);
            self.forget_steps(link.entity);
        }
    }

    fn join(
        &mut self,
        world: &World,
        link: &mut Link,
        entity: Entity,
        wanted: &Joint,
        carrier: Option<Entity>,
        other: Option<Entity>,
    ) -> Result<(), Refusal> {
        let Some(carrier) = carrier else {
            return refuse("its joint has nothing to hold", "give the entity, or one above it, a `Body`");
        };
        let this = link.rigid.or_else(|| self.link(carrier)?.rigid).expect("a carrier has a body");
        let there = wanted.to.filter(|to| world.contains(*to));
        if wanted.to.is_some() && there.is_none() {
            if link.fastened.is_some() {
                self.loosen(link);
                // See above: this joint has done its work.
                link.length = -1.;
                return Ok(());
            }
            return refuse("its joint goes to an entity that does not exist", "set `to` to an entity, or remove it");
        }
        if other == Some(carrier) {
            return refuse("its joint holds a body to itself", "set `to` to an entity with another `Body`");
        }
        let axis = match axis_of(&wanted.kind) {
            Some(axis) => inward(axis).normalize_or_zero(),
            None => Vector::X,
        };
        let numbers = [Some(wanted.anchor), wanted.to_anchor].into_iter().flatten().all(|point| point.is_finite());
        if axis == Vector::ZERO || !axis.is_finite() || !numbers {
            return refuse("the axis or an anchor of its joint has no direction", "use finite numbers, not all 0");
        }

        let state = &mut *self.state;
        let that = match other {
            Some(other) => {
                state.links[other.index()].as_ref().and_then(|link| link.rigid).expect("a carrier has a body")
            }
            None => *state.world.get_or_insert_with(|| state.bodies.insert(RigidBodyBuilder::fixed())),
        };
        let old = link.fastened.and_then(|handle| Some((handle, state.joints.get(handle)?)));
        let old = old.filter(|(_, joint)| (joint.body1(), joint.body2()) == (that, this));
        let holds = link.joint.as_ref().is_some_and(|seen| same_place(seen, wanted));
        if let Some((handle, joint)) = old
            && holds
        {
            if link.joint.as_deref() != Some(wanted) {
                let mut data = rule(wanted, link.length)?;
                (data.local_frame1, data.local_frame2) = (joint.data.local_frame1, joint.data.local_frame2);
                data.user_data = joint.data.user_data;
                if data.user_data != 0 {
                    data.limits = joint.data.limits;
                }
                let new = configure_limb(
                    &wanted.kind,
                    &mut data,
                    (&mut state.bodies, &mut state.colliders, &mut state.joints),
                    that,
                    this,
                    self.unit,
                )?;
                if new {
                    state.limbs = None;
                }
                state.joints.get_mut(handle, true).expect("it was just there").data = data;
            }
            return Ok(());
        }

        let (seen, scale) = relative(world, entity, carrier);
        let own = Pose::from_parts(seen * (inward(wanted.anchor) * scale), seen.rotation * facing(axis));
        let (this_pose, that_pose) = (*state.bodies[this].position(), *state.bodies[that].position());
        let loose = matches!(wanted.kind, JointKind::Spring { .. } | JointKind::Rope { .. });
        let anchor = match (there, wanted.to_anchor) {
            (None, Some(place)) => inward(place),
            (Some(to), place) if place.is_some() || loose => {
                let (seen, scale) = other.map_or_else(|| global(world, to), |other| relative(world, to, other));
                seen * (inward(place.unwrap_or_default()) * scale)
            }
            _ => that_pose.inverse() * (this_pose * own.translation),
        };
        let far = Pose::from_parts(anchor, that_pose.rotation.inverse() * this_pose.rotation * own.rotation);
        let length = (this_pose * own.translation).distance(that_pose * anchor);
        let mut data = rule(wanted, length)?;
        (data.local_frame1, data.local_frame2) = (far, own);
        let new = configure_limb(
            &wanted.kind,
            &mut data,
            (&mut state.bodies, &mut state.colliders, &mut state.joints),
            that,
            this,
            self.unit,
        )?;
        if new {
            state.limbs = None;
        }
        let previous = link.fastened.take();
        if let Some(old) = previous {
            remove_joint(&mut state.joints, old);
        }
        (link.length, link.drive) = (length, None);
        link.fastened = Some(state.joints.insert(that, this, data, true));
        if previous.is_some() {
            self.forget_steps(link.entity);
        }
        Ok(())
    }

    /// Hinges and sliders: how far they are from the start, in degrees or in metres.
    pub(super) fn joint_at(&self, link: &Link) -> Option<f32> {
        let joint = self.state.joints.get(link.held()?)?;
        let place = |body: RigidBodyHandle, frame: &Pose| *self.state.bodies[body].position() * *frame;
        let (a, b) = (place(joint.body1(), &joint.data.local_frame1), place(joint.body2(), &joint.data.local_frame2));
        match link.joint.as_ref()?.kind {
            JointKind::Hinge { .. } => {
                let angle = angle(a.rotation.inverse() * b.rotation).to_degrees();
                Some(if angle > 180. { angle - 360. } else { angle })
            }
            JointKind::Slider { .. } => Some((a.inverse() * b.translation).x),
            _ => None,
        }
    }

    /// Motors with a target get their speed from what is left of the way. A load makes every motor
    /// a little slower than it was told, so add what was missing in the last step.
    pub(super) fn steer(&mut self) {
        let iterations = self.parameters().num_solver_iterations;
        for index in 0..self.state.links.len() {
            let Some(link) = &self.state.links[index] else { continue };
            let Some(joint) = link.joint.as_deref() else { continue };
            let Some((axis, motor)) = motor(&joint.kind) else {
                if let Some(handle) = link.fastened {
                    steer_limb(&joint.kind, handle, &self.state.bodies, &mut self.state.joints);
                }
                continue;
            };
            let (Some(now), Some(handle)) = (self.joint_at(link), link.fastened) else { continue };
            let turns = axis == JointAxis::AngX;
            let short = |angle: f32| if turns { (angle + 180.).rem_euclid(360.) - 180. } else { angle };
            let wish = match motor.target {
                Some(target) => {
                    let fastest = if motor.speed.abs() > 0. { motor.speed.abs() } else { f32::INFINITY };
                    let limited = limits(Some(joint)).is_some();
                    let left = if limited { target - now } else { short(target - now) };
                    // Near enough. Looking for the last bit would keep it awake for ever.
                    let there = left.abs() < if turns { 0.05 } else { 1e-3 * self.unit };
                    if there { 0. } else { (left * EAGER).clamp(-fastest, fastest) }
                }
                None => motor.speed,
            };
            let joint = self.state.joints.get(handle).expect("it has a place");
            let small_step = Self::SECONDS / self.solved_steps(link.entity, iterations) as f32;
            let data = &joint.data.motors[axis as usize];
            // One that already does what it can must not store up more.
            let tired = data.impulse.abs() > 0.9 * data.max_force * small_step;
            let mut extra = 0.;
            if let Some(drive) = link.drive {
                let missing = drive.wish - short(now - drive.at) / Self::SECONDS;
                let most = if turns { 60. } else { self.unit };
                extra = (drive.extra + if tired { 0. } else { 0.3 * missing }).clamp(-most, most);
            }
            let speed = if turns { (wish + extra).to_radians() } else { wish + extra };
            // The last small corrections must not keep it awake.
            let wakes = (data.target_vel - speed).abs() > if turns { 1e-3 } else { 1e-3 * self.unit };
            if data.target_vel != speed
                && let Some(joint) = self.state.joints.get_mut(handle, wakes)
            {
                joint.data.set_motor_velocity(axis, speed, GRIP);
            }
            let link = self.state.links[index].as_mut().expect("it was just there");
            link.drive = Some(Drive { at: now, wish, extra });
        }
    }

    /// Joints that were pulled too hard go away.
    pub(super) fn break_joints(&mut self, world: &mut World) {
        for index in 0..self.state.links.len() {
            let Some(link) = &self.state.links[index] else { continue };
            let Some(strength) = link.joint.as_ref().and_then(|joint| joint.strength) else { continue };
            let entity = Entity::from_bits(link.entity);
            if self.joint_force(entity).is_none_or(|force| force <= strength) {
                continue;
            }
            // The next step takes it apart, see `sync`.
            self.state.links[index].as_mut().expect("it was just there").joint = None;
            world.remove::<Joint>(entity);
            self.state.events.push(Event::Broke { joint: entity });
        }
    }

    /// Where the solver holds a joint: the point on its own body, then that on the other body or in the world.
    /// The scale at fastening is in them. Nothing if the solver refused the joint.
    pub fn joint_anchors(&self, entity: Entity) -> Option<(Point, Point)> {
        let joint = self.state.joints.get(self.link(entity)?.held()?)?;
        Some((outward(joint.data.local_frame2.translation), outward(joint.data.local_frame1.translation)))
    }

    /// How hard the joint of an entity was pulled in the last step, in newtons.
    pub fn joint_force(&self, entity: Entity) -> Option<f32> {
        let joint = self.state.joints.get(self.link(entity)?.held()?)?;
        let mut pull = Vector::ZERO;
        for axis in 0..pull.to_array().len() {
            pull[axis] = joint.impulses[axis] + joint.data.motors[axis].impulse + joint.data.limits[axis].impulse;
        }
        // Each iteration is a small step of its own, and this is the impulse of the last one.
        let iterations = self.solved_steps(entity.to_bits(), self.parameters().num_solver_iterations);
        Some(pull.length() * iterations as f32 / Self::SECONDS)
    }

    pub(super) fn largest_extra(&self) -> u32 {
        self.state.links.iter().flatten().filter_map(|link| link.body.as_ref()).map(extra_iterations).max().unwrap_or(0)
            as u32
    }
}

fn limits(joint: Option<&Joint>) -> Option<[f32; 2]> {
    match joint?.kind {
        JointKind::Hinge { limits, .. } | JointKind::Slider { limits, .. } => limits,
        _ => None,
    }
}

/// Rapier panics some steps after a motor has made a number that is none. A value without end is well as long as
/// something holds it back: the strength, or a limit that stops a slider.
fn check(motor: &Motor, turns: bool, limited: bool) -> Result<(), Refusal> {
    let Motor { speed, target, strength } = *motor;
    let numbers = [("speed", speed), ("target", target.unwrap_or(0.)), ("strength", strength)];
    if let Some((what, _)) = numbers.into_iter().find(|(_, value)| value.is_nan()) {
        let fix = format!("check how the {what} is calculated, and give it a number");
        return refuse(format!("the {what} of its motor is not a number"), fix);
    }
    let far = target.is_some_and(f32::is_infinite);
    if far && turns && !limited {
        let fix = "give it a target in degrees, or only a `speed` to turn for ever";
        return refuse("its motor turns to a target without end", fix);
    }
    let endless = if far { speed == 0. || speed.is_infinite() } else { target.is_none() && speed.is_infinite() };
    if endless && strength == f32::INFINITY && (turns || !limited) {
        return refuse(
            "the speed and the strength of its motor are both without end",
            "give one of them a finite number",
        );
    }
    Ok(())
}

/// What a joint allows. `length` is the distance at the start.
fn rule(joint: &Joint, length: f32) -> Result<GenericJoint, Refusal> {
    let mut data: GenericJoint = match &joint.kind {
        JointKind::Spring { length: own, stiffness, damping } => {
            let (length, stiffness, damping) = (own.unwrap_or(length), stiffness.max(0.), damping.max(0.));
            SpringJoint::new(length.max(0.), stiffness, damping).into()
        }
        JointKind::Rope { length: own } => RopeJoint::new(own.unwrap_or(length).max(1e-3)).into(),
        other => GenericJoint::new(held_axes(other)),
    };
    let axis = if matches!(joint.kind, JointKind::Slider { .. }) { JointAxis::LinX } else { JointAxis::AngX };
    let inner = |value: f32| if axis == JointAxis::AngX { value.to_radians() } else { value };
    if let Some([low, high]) = limits(Some(joint)) {
        if !(low.is_finite() && high.is_finite() && low <= high) {
            return refuse(
                format!("the limits {low} and {high} of its joint leave no room"),
                "give the smaller one first",
            );
        }
        data.set_limits(axis, [inner(low), inner(high)]);
    }
    if let Some((axis, motor)) = motor(&joint.kind) {
        check(motor, axis == JointAxis::AngX, limits(Some(joint)).is_some())?;
        data.set_motor_velocity(axis, if motor.target.is_some() { 0. } else { inner(motor.speed) }, GRIP);
        data.set_motor_max_force(axis, motor.strength.max(0.));
    }
    data.set_contacts_enabled(joint.collide);
    Ok(data)
}
