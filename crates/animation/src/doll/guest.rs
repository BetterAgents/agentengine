//! A guest follows the host's joint anchors without creating any bodies.
use super::{Doll, DollPhase, DollPlan};
use crate::library::Own;
use crate::space::{join, unit};
use crate::{Library, Pose, Skeleton};
use agentengine_core::{Basis, Quat, Transform3D, Vec3};
use agentengine_world::{Entity, World};

/// Handover data for a sampled figure. Offsets start at the second limb,
/// measured in its physical parent's frame when the joint was created.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DollJoints {
    pub offsets: Vec<Vec3>,
    /// A child carries its own pose when the prefab root is stationary.
    pub child: bool,
}

impl Library {
    /// Refresh just what these remote figures carry, without advancing clips.
    /// Include the last displayed figures for their first frame back on a clip.
    pub fn follow_sampled(&self, world: &mut World, figures: &[Entity]) {
        crate::attach::follow_for(world, self, |_, e| figures.contains(&e));
        crate::attach::span_for(world, self, |_, owner| owner.is_some_and(|e| figures.contains(&e)));
    }
}

impl Doll {
    /// A pose supplied by the host. A pending local fall has a start pose
    /// instead, and a rising figure keeps local differences from its clip.
    pub fn sampled(&self) -> bool {
        self.limbs.is_empty()
            && self.start.is_none()
            && self.plan != 0
            && !self.kept.is_empty()
            && matches!(self.phase, DollPhase::Falling | DollPhase::Lying | DollPhase::Gathering)
    }
}

pub(super) fn apply(skeleton: &Skeleton, own: &Own, pose: &mut Pose, doll: &Doll, plan: &DollPlan) {
    if doll.plan != plan.id || doll.kept.len() != plan.limbs.len() {
        return;
    }
    let mut places: Vec<Transform3D> = Vec::with_capacity(pose.bones.len());
    let mut limbs = plan.limbs.iter().zip(&doll.kept).enumerate().peekable();
    for (i, (bone, local)) in skeleton.bones.iter().zip(&mut pose.bones).enumerate() {
        let above = bone.parent.map_or(own.place, |up| places[up]);
        if let Some((part, (limb, &turn))) = limbs.next_if(|(_, (limb, _))| limb.bone == i) {
            let inverse = above.affine_inverse();
            if part == 0 {
                local.position = inverse * doll.hips;
            } else if let Some(parent) = limb.parent.map(usize::from).filter(|&p| p < part)
                && let Some(up) = places.get(plan.limbs[parent].bone)
                && let Some(&offset) = doll.guest.as_ref().and_then(|j| j.offsets.get(part - 1))
            {
                // The bone above this one in the skeleton can be unselected,
                // or even a sibling of the physical parent.
                let origin = up.origin + Quat::from(doll.kept[parent]) * offset;
                local.position = inverse * origin;
            }
            local.rotation = unit((inverse.basis * Basis::from(Quat::from(turn))).get_rotation_quaternion());
        }
        places.push(join(&above, &local.matrix()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doll::DollStart;
    use crate::{Animator, Limb, mannequin};
    use agentengine_reflect::{Reflect, state_hash};
    use agentengine_world::Transform;

    #[test]
    fn siblings_follow_their_physical_parent_instead_of_the_unselected_bone() {
        let mut library = Library::with_mannequin();
        library.add_graph("move", "move.toml", "[states.rest]\nclip = 'idle'\n[doll]").unwrap();
        let mut plan = library.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        let mut skeleton = library.rig("mannequin").unwrap().skeleton.clone();
        skeleton.bones.truncate(4);
        skeleton.rest.bones.truncate(4);
        skeleton.rest.bones.fill(crate::Local { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE });
        skeleton.rest.bones[2].position = Vec3::RIGHT;
        plan.id = 1;
        plan.limbs.truncate(3);
        for (i, limb) in plan.limbs.iter_mut().enumerate() {
            limb.bone = i + 1;
            limb.parent = [None, Some(0), Some(0)][i];
            skeleton.bones[i + 1].parent = Some(0);
        }
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.insert(figure, Transform::at(Vec3::FORWARD).turned(Vec3::UP, 35.));
        let mut doll = Doll { phase: DollPhase::Falling, plan: plan.id, hips: Vec3::BACK, ..Doll::default() };
        let turns = [Quat::from_axis_angle(Vec3::BACK, std::f64::consts::FRAC_PI_2), Quat::IDENTITY, Quat::IDENTITY];
        doll.kept = turns.map(Quat::to_array).to_vec();
        doll.guest = Some(Box::new(DollJoints { child: false, offsets: vec![Vec3::RIGHT, Vec3::UP] }));
        let expected = [doll.hips, doll.hips + Vec3::UP, doll.hips + Vec3::LEFT];
        let mut pose = skeleton.rest.clone();
        apply(&skeleton, &Own::of(&world, figure, &library, 1), &mut pose, &doll, &plan);
        let placed = pose.places(&skeleton);
        for (limb, origin) in plan.limbs.iter().zip(expected) {
            let here = world.global(figure) * placed[limb.bone];
            assert!(here.origin.distance_to(origin) < 1e-5);
        }
        assert!(world.first::<Limb>().is_none());
    }

    #[test]
    fn staging_keeps_the_guest_joints_but_saves_and_hashes_omit_them() {
        let mut world = World::new();
        let figure = world.spawn("figure");
        world.insert(figure, Doll::default());
        let saved = world.to_save();
        let hash = state_hash(&world);
        let joints = DollJoints { offsets: vec![Vec3::UP], child: true };
        world.get_mut::<Doll>(figure).unwrap().guest = Some(Box::new(joints.clone()));
        let staged = world.clone();
        world.get_mut::<Doll>(figure).unwrap().guest = None;
        assert_eq!(staged.get::<Doll>(figure).unwrap().guest.as_deref(), Some(&joints));
        assert_eq!(staged.to_save(), saved);
        assert_eq!(state_hash(&staged), hash);
    }

    #[test]
    fn world_turns_and_hips_pose_the_guest_without_limb_entities() {
        let mut library = Library::with_mannequin();
        library.add_graph("move", "move.toml", "[states.rest]\nclip = 'idle'\n[doll]").unwrap();
        let plan = library.make_doll_plan("mannequin", "move", mannequin()).unwrap();
        library.add_doll_plan("mannequin", "move", plan);
        let plan = library.doll_plan("mannequin", "move").unwrap();
        let mut world = World::new();
        let root = world.spawn("root");
        world.with(root, Transform::at(Vec3::LEFT).turned(Vec3::UP, 45.).scaled(Vec3::new(0.9, 1.25, 1.1)));
        let figure = world.spawn("figure");
        world.with(figure, Animator::with_graph("mannequin", "move")).with(figure, Transform::at(Vec3::FORWARD));
        world.attach(figure, Some(root)).unwrap();
        let before = library.pose(&world, figure).unwrap();
        let kept = (0..plan.limbs.len())
            .map(|i| Quat::from_axis_angle(Vec3::RIGHT, 0.35 + i as f64 * 0.15).to_array())
            .collect();
        let hips = Vec3::new(2., 0.3, 1.);
        let mut doll = Doll { phase: DollPhase::Falling, plan: plan.id, hips, kept, ..Doll::default() };
        assert!(!doll.physical());
        doll.start = Some(DollStart { advanced: true, ..Default::default() });
        assert!(!doll.sampled());
        doll.start = None;
        assert!(doll.sampled());
        let skeleton = &library.rig("mannequin").unwrap().skeleton;
        let item = world.spawn("belt");
        let bone = &skeleton.bones[plan.limbs[0].bone].name;
        crate::attach_to_bone(&mut world, item, figure, bone).unwrap();
        for phase in [DollPhase::Falling, DollPhase::Lying, DollPhase::Gathering] {
            doll.phase = phase;
            world.insert(figure, doll.clone());
            library.follow_limbs(&mut world);
            assert!(world.global(item).origin.distance_to(hips) < 1e-4);
            let places = library.pose(&world, figure).unwrap().places(skeleton);
            assert_eq!(library.body_pose(&world, figure).unwrap(), before);
            for (i, part) in plan.limbs.iter().enumerate() {
                let here = world.global(figure) * places[part.bone];
                if i == 0 {
                    assert!(here.origin.distance_to(hips) < 1e-4);
                }
                assert!(here.basis.get_rotation_quaternion().angle_to(doll.kept[i].into()) < 0.002);
            }
        }
        assert!(world.first::<Limb>().is_none());
        assert_eq!(world.len(), 3);
        doll.phase = DollPhase::Rising;
        assert!(!doll.sampled());
        doll.phase = DollPhase::Falling;
        doll.plan = 0;
        assert!(!doll.sampled());
        doll.plan = plan.id ^ (1 << 16);
        world.insert(figure, doll.clone());
        assert_eq!(library.pose(&world, figure).unwrap(), before);
        doll.plan = plan.id;
        doll.kept.pop();
        world.insert(figure, doll);
        assert_eq!(library.pose(&world, figure).unwrap(), before);
    }
}
