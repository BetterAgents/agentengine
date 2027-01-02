//! The order in which a figure takes its pose. Only the last three stages are for pictures alone.
use crate::animator::{Animator, GoalKind, Mix, Playing, cover, mix};
use crate::body::Build;
use crate::graph::Root;
use crate::library::Own;
use crate::machine::{Machine, Ready};
use crate::skeleton::Pose;
use crate::space::{self, By};
use crate::value::Amount;
use crate::{correct, doll, face, ik, matching};
use agentengine_core::{Quat, Transform3D, Vec3};
use agentengine_world::{Entity, World};
use std::cmp::Reverse;

/// What can be read beside the figure, including the tick of the picture.
pub(crate) struct Above<'a> {
    pub world: &'a World,
    pub entity: Entity,
    pub tick: u64,
}

impl Machine {
    pub(crate) fn pose(&self, animator: &Animator, own: &Own) -> Pose {
        let mut pose = self.physical_pose(animator, own);
        face::apply(self, own, &mut pose);
        correct::apply(self, &mut pose);
        // Twist joints come last, only in Rig::show.
        pose
    }

    pub(crate) fn physical_pose(&self, animator: &Animator, own: &Own) -> Pose {
        let mut pose = self.body_pose(animator, own);
        doll::apply(self, own, &mut pose);
        pose
    }

    pub(crate) fn body_pose(&self, animator: &Animator, own: &Own) -> Pose {
        let mut pose = self.base(animator, own);
        let pitch = self.layers(animator, own, &mut pose);
        self.body(animator, own, pitch, &mut pose);
        pose
    }

    fn playing(&self, animator: &Animator, own: &Own, playing: &Playing) -> Pose {
        let skeleton = &self.rig.skeleton;
        let mut pose = skeleton.rest.clone();
        if let Some(state) = self.find(&playing.state).map(|state| &self.states[state]) {
            if let Some(matched) = &state.matching {
                matching::base(self, matched, playing, &mut pose);
            } else {
                let size = own.build.map_or(1.0, Build::stride);
                let mix = mix(self, state, playing.at, self.pace(state, &animator.parameters, size));
                self.sample(playing, state, &mix, &mut pose);
                self.parts.warp(skeleton, playing.warp, &mut pose);
            }
        }
        pose
    }

    fn base(&self, animator: &Animator, own: &Own) -> Pose {
        let sample = |playing: &Playing| self.playing(animator, own, playing);
        let mut pose = animator.playing.first().map_or_else(|| self.rig.skeleton.rest.clone(), &sample);
        for playing in animator.playing.iter().skip(1) {
            pose.blend(&sample(playing), cover(playing) as f32);
        }
        pose
    }

    fn layers(&self, animator: &Animator, own: &Own, pose: &mut Pose) -> f64 {
        let skeleton = &self.rig.skeleton;
        let given = &animator.parameters;
        let sample = |playing: &Playing| self.playing(animator, own, playing);
        // How far up it aims, in degrees, with everything that it plays.
        let mut pitch = 0.0;
        let mut aim = |playing: &Playing, weight: f64| {
            let state = self.find(&playing.state).map(|state| &self.states[state]);
            let name = state.and_then(|state| state.pitch.as_ref());
            pitch += name.map_or(0.0, |name| weight * playing.weight * self.parameter(name, given));
        };
        animator.playing.iter().for_each(|playing| aim(playing, 1.0));

        for (name, track) in &animator.layers {
            if track.playing.iter().all(|playing| playing.state.is_empty()) {
                continue;
            }
            let rules = self.layers.get(name);
            let mask = self.mask(name);
            if mask.is_none() && rules.is_none() {
                continue;
            }
            let additive = rules.is_some_and(|rules| rules.additive);
            let weight = rules.map_or(1.0, |rules| match &rules.weight {
                Amount::Number(number) => *number,
                Amount::Parameter(name) => self.parameter(name, given),
            });
            let during = rules.map_or(&[][..], |rules| &rules.during);
            let seen = animator.playing.iter().filter(|playing| during.contains(&playing.state));
            let seen = if during.is_empty() { 1.0 } else { seen.map(|playing| playing.weight).sum::<f64>() };
            let weight = weight.clamp(0.0, 1.0) * seen.min(1.0);
            track.playing.iter().for_each(|playing| aim(playing, weight));
            let below = pose.clone();
            for playing in &track.playing {
                let mut target = below.clone();
                if let Some(state) = self.find(&playing.state).map(|state| &self.states[state]) {
                    let mut own = sample(playing);
                    for top in rules.iter().flat_map(|rules| &rules.tops) {
                        let above = below.heading(skeleton, skeleton.bones[*top].parent);
                        own.bones[*top].rotation =
                            space::unit(space::conjugate(above) * own.heading(skeleton, Some(*top)));
                    }
                    let weight = weight as f32;
                    if additive {
                        let mut first = skeleton.rest.clone();
                        if let Some(matched) = &state.matching {
                            matching::first(matched, playing, &mut first);
                        } else {
                            let start = Playing { at: playing.at, once: true, ..Playing::default() };
                            self.sample(&start, state, &mix(self, state, playing.at, None), &mut first);
                        }
                        target.add(&first, &own, weight, mask.as_ref());
                    } else if let Some(mask) = &mask {
                        target.blend_masked(&own, weight, mask);
                    } else {
                        target.blend(&own, weight);
                    }
                }
                pose.blend(&target, cover(playing) as f32);
            }
        }

        pitch
    }

    fn body(&self, animator: &Animator, own: &Own, pitch: f64, pose: &mut Pose) {
        let skeleton = &self.rig.skeleton;
        let figure = self.graph.figure;
        let Own { feet, build, place, .. } = own;
        let build = build.filter(|build| **build != Build::default());
        let fit = |pose: &mut Pose| {
            if figure.scale != 1.0 || figure.turn != 0.0 {
                let turn = Quat::from_axis_angle(Vec3::UP, figure.turn.to_radians());
                for (_, own) in skeleton.bones.iter().zip(&mut pose.bones).filter(|(bone, _)| bone.parent.is_none()) {
                    own.position = space::turn(turn, own.position).by(figure.scale as f32);
                    own.rotation = space::unit(turn * own.rotation);
                    own.scale = own.scale.by(figure.scale as f32);
                }
            }
            if let Some(build) = build {
                self.parts.build(skeleton, build, pose);
            }
        };
        fit(pose);
        if pitch != 0.0 {
            let up = Quat::from_axis_angle(Vec3::RIGHT, pitch.clamp(-80.0, 80.0).to_radians());
            self.parts.bend(skeleton, up, pose);
        }
        if let Some(sway) = &animator.sway {
            sway.apply(skeleton, &self.parts, place, pose);
        }
        if let Some(feet) = feet {
            crate::feet::stand(&self.rig, feet, build.map_or(1.0, |build| build.legs), place, pose);
        }
        if let Some(traversal) = &animator.traversal {
            crate::traverse::apply(self, own, (traversal, &animator.parameters), &fit, pose);
        }
        // A look turns the chest and a long chain the arms, so hands and feet come last.
        let mut goals: Vec<_> = animator.goals.iter().collect();
        goals.sort_by_key(|(_, goal)| (goal.kind == GoalKind::Reach, Reverse(goal.bones)));
        for (name, goal) in goals {
            if let Some(bone) = skeleton.find(name) {
                ik::pursue(skeleton, bone, goal, place, pose);
            }
        }
        for (name, grip) in &animator.grips {
            if let Some(bone) = skeleton.find(name) {
                ik::grip(skeleton, bone, grip, pose);
            }
        }
    }

    /// The clips of a state, blended by weight. `pose` is the rest pose before.
    pub(crate) fn sample(&self, playing: &Playing, state: &Ready, mix: &Mix, pose: &mut Pose) {
        let ends = playing.once || state.once;
        let mut sum = 0.0;
        // Half a step to the side by half of a turn of each joint is not half as far. Where the way over the ground
        // counts, the feet go between those of the clips themselves.
        let skeleton = &self.rig.skeleton;
        let mut feet =
            self.rig.feet.filter(|_| state.pace.len() == 2 && mix.clips.len() > 1).map(|f| (f, [Vec3::ZERO; 2]));
        let mut add = |pose: &Pose, weight: f64| {
            if let Some((feet, places)) = &mut feet {
                for (foot, place) in feet.iter().zip(places) {
                    *place += pose.position(skeleton, foot.ankle).by(weight as f32);
                }
            }
        };
        for (clip, weight) in &mix.clips {
            let facts = &self.clips[*clip];
            let second = playing.second(facts, ends) as f32;
            sum += weight;
            if sum <= *weight {
                self.sample_clip(*clip, second, pose);
                add(pose, *weight);
            } else {
                let mut own = self.rig.skeleton.rest.clone();
                self.sample_clip(*clip, second, &mut own);
                add(&own, *weight);
                pose.blend(&own, (weight / sum) as f32);
            }
        }
        for (foot, place) in feet.into_iter().flat_map(|(feet, places)| feet.into_iter().zip(places)) {
            let heading = pose.heading(skeleton, Some(foot.ankle));
            ik::limb(skeleton, foot.ankle, place, None, 1.0, pose);
            let now = pose.heading(skeleton, Some(foot.ankle));
            pose.turn_bone(skeleton, foot.ankle, heading * space::conjugate(now));
        }
    }

    /// One clip, without the way along the ground if that is not to be seen.
    fn sample_clip(&self, clip: usize, second: f32, pose: &mut Pose) {
        let (skeleton, facts) = (&self.rig.skeleton, &self.clips[clip]);
        self.rig.clips[clip].sample(second, pose);
        let Some(bone) = facts.carrier.filter(|_| facts.root != Root::Keep && !facts.travel.is_still()) else { return };
        let back = facts.travel.at(second, facts.length as f32).affine_inverse();
        let above = skeleton.bones[bone].parent.map_or(Transform3D::IDENTITY, |parent| pose.place(skeleton, parent));
        let place = above.affine_inverse() * (back * (above * pose.bones[bone].position));
        pose.turn_bone(skeleton, bone, back.basis.get_rotation_quaternion());
        pose.bones[bone].position = place;
    }
}
