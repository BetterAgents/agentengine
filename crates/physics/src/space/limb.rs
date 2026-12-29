//! A cone joint whose twist stays limited even at a large swing.
use super::JointKind;
use super::dim::*;
use super::sync::set_hooks;
use crate::common::{Refusal, refuse};
use agentengine_core::{Quat, math::real};

// Rapier cannot drive coupled axes, and it limits a twist about the axis of the
// parent alone. So the twist and the tone have their own joints. Keep their two
// handles in the main joint's saved user data.
fn pack(handle: ImpulseJointHandle) -> u128 {
    let (index, generation) = handle.into_raw_parts();
    u128::from(index) | u128::from(generation) << 32
}

fn helpers(data: &GenericJoint) -> [ImpulseJointHandle; 2] {
    [data.user_data, data.user_data >> 64]
        .map(|bits| ImpulseJointHandle::from_raw_parts(bits as u32, (bits >> 32) as u32))
}

pub(super) fn remove_joint(joints: &mut ImpulseJointSet, handle: ImpulseJointHandle) {
    if let Some(joint) = joints.remove(handle, true)
        && joint.data.user_data != 0
    {
        for helper in helpers(&joint.data) {
            joints.remove(helper, true);
        }
    }
}

/// Whether one of the two bodies is a limb from now on and was none before.
pub(super) fn configure_limb(
    kind: &JointKind,
    data: &mut GenericJoint,
    (bodies, colliders, joints): (&mut RigidBodySet, &mut ColliderSet, &mut ImpulseJointSet),
    parent: RigidBodyHandle,
    child: RigidBodyHandle,
    metre: f32,
) -> Result<bool, Refusal> {
    let JointKind::Limb { middle, swing, twist: [low, high], aim, tone: [stiffness, damping], .. } = *kind else {
        return Ok(false);
    };
    let valid = |q: Quat| {
        let n = q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w;
        n.is_finite() && n > 1e-12
    };
    if !(valid(middle) && valid(aim)) {
        return refuse("its limb has no middle or aim rotation", "use a nonzero quaternion such as [0, 0, 0, 1]");
    }
    if !(0. ..=180.).contains(&swing) || !(-180. ..=180.).contains(&low) || !(low..=180.).contains(&high) {
        return refuse(
            format!("its limb has swing {swing} and twist [{low}, {high}]"),
            "give a swing from 0 to 180 degrees and two twists from -180 to 180, smaller first",
        );
    }
    if ![stiffness, damping].iter().all(|n| n.is_finite() && *n >= 0.) {
        return refuse("the tone of its limb is invalid", "give nonnegative stiffness and damping, or [0, 0]");
    }

    data.local_frame1.rotation = turn_inward(middle) * data.local_frame2.rotation;
    data.coupled_axes = JointAxesMask::ANG_Y | JointAxesMask::ANG_Z;
    data.set_limits(JointAxis::AngY, [-1., swing.to_radians()]);

    if data.user_data == 0 {
        let mut helper = || joints.insert(parent, child, GenericJoint::default(), true);
        data.user_data = pack(helper()) | (pack(helper()) << 64);
    }
    let [_, pull] = helpers(data);
    let Some(motor) = joints.get_mut(pull, false) else {
        return refuse("the motor of its limb is missing", "remove and replace the joint");
    };
    let pull = &mut motor.data;
    pull.local_frame1.rotation = turn_inward(aim);
    pull.motor_axes = JointAxesMask::empty();
    if stiffness != 0. || damping != 0. {
        for axis in [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ] {
            pull.set_motor_model(axis, MotorModel::AccelerationBased);
            pull.set_motor_position(axis, 0., stiffness, damping);
        }
    }

    // Rapier moves a fast body back alone after the solve when it would enter
    // scenery, which pulls the joints of a limb apart. Contacts that look a step
    // ahead let the solver stop it together with its neighbours instead. A body
    // keeps this when its joint is gone: a torn-off limb falls on as before.
    let mut new = false;
    for limb in [parent, child] {
        if bodies.get(limb).is_some_and(|body| body.is_dynamic() && body.soft_ccd_prediction() != metre) {
            new = true;
            bodies[limb].set_soft_ccd_prediction(metre);
            for &solid in bodies[limb].colliders() {
                set_hooks(&mut colliders[solid], false, true);
            }
        }
    }
    Ok(new)
}

pub(super) fn steer_limb(
    kind: &JointKind,
    handle: ImpulseJointHandle,
    bodies: &RigidBodySet,
    joints: &mut ImpulseJointSet,
) {
    let JointKind::Limb { twist: [low, high], .. } = *kind else { return };
    let Some(joint) = joints.get(handle) else { return };
    let (parent, child) = (&bodies[joint.body1()], &bodies[joint.body2()]);
    let awake = |body: &RigidBody| body.is_dynamic() && !body.is_sleeping();
    if !awake(parent) && !awake(child) {
        return;
    }

    // In the two joint frames the axis is X. Removing the shortest swing
    // leaves the normalized (x, w) of the relative quaternion.
    let a = parent.rotation() * joint.data.local_frame1.rotation;
    let b = child.rotation() * joint.data.local_frame2.rotation;
    let rel = a.inverse() * b;
    let rel = if rel.w < 0. { -rel } else { rel };
    let turned = 2. * real::atan2f(rel.x, rel.w);
    // The twist acts halfway between the two axes. The parent axis alone
    // gives the wrong sign once the limb swings past a right angle. With
    // both frames on that axis Rapier holds the limit in every substep, so
    // a blow cannot turn a limb far past it within one step. The motor brings
    // back one that starts outside, twice as fast as the limit would.
    let (x, y) = (a * Vector::X, b * Vector::X);
    let halfway = facing((x + y).normalize_or(x));
    let [twist, _] = helpers(&joint.data);
    if let Some(joint) = joints.get_mut(twist, false) {
        let hold = &mut joint.data;
        let range = [low.to_radians(), high.to_radians()];
        hold.local_frame1.rotation = parent.rotation().inverse() * halfway;
        hold.local_frame2.rotation = child.rotation().inverse() * halfway * Rotation::from_rotation_x(turned);
        hold.set_limits(JointAxis::AngX, range);
        hold.motor_axes = JointAxesMask::empty();
        let over = turned - turned.clamp(range[0], range[1]);
        if over != 0. {
            hold.set_motor_model(JointAxis::AngX, MotorModel::AccelerationBased);
            hold.set_motor_velocity(JointAxis::AngX, -15. * over.clamp(-0.4, 0.4), 1e6);
            hold.set_motor_max_force(JointAxis::AngX, 200.);
        }
    }
}

#[cfg(test)]
mod joints;
