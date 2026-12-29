//! Shapes that follow the final angles of the bones.
use crate::machine::Machine;
use crate::{Animator, Graph, Library, Overlay, Pose, Rig, Skeleton, retarget, space, twist};
use agentengine_core::table::Problems;
use agentengine_core::{Color, Fault, Result, Vec3, math::real};
use agentengine_reflect::{Reflect, closest};
use agentengine_world::World;
use std::collections::BTreeMap;

/// Each named table in `[correct]` adds one morph weight.
pub type Rules = BTreeMap<String, Corrective>;

#[derive(Clone, Debug, PartialEq, Reflect)]
pub struct Corrective {
    /// The name in the file, or the usual one such as `forearm.l`.
    pub bone: String,
    pub shape: String,
    /// Degrees at which the shape begins and reaches full strength.
    pub bend: [f32; 2],
}

/// The bone with the name in the file or with the usual name, such as `forearm.l` for `LeftLowerArm`.
pub fn bone(skeleton: &Skeleton, name: &str) -> Result<usize> {
    skeleton.find(name).or_else(|| retarget::named(skeleton, name)).ok_or_else(|| {
        let advice = skeleton.advice(name);
        let fix = if advice.is_empty() { "name a bone that `check --model` lists".into() } else { advice };
        Fault::new(format!("the model has no bone `{name}`")).fix(fix)
    })
}

/// How far a bone is bent from its rest. A turn around the bone itself does not count.
#[derive(Debug)]
pub struct Bend {
    bone: usize,
    /// The way to the end of the bone in its own coordinates.
    pub along: Vec3,
    rest: Vec3,
}

impl Bend {
    /// Nothing for a bone without a length.
    pub fn of(skeleton: &Skeleton, bone: usize) -> Option<Self> {
        let rest = &skeleton.rest.bones;
        let own = rest[bone];
        let way = |child: usize| space::times(own.scale, rest[child].position);
        // An arm ends at its hand, however long the thing is that hangs on it.
        let next = twist::limbs(skeleton).into_iter().find(|chain| chain[0] == bone).map(|chain| way(chain[1]));
        let longest =
            || skeleton.children(bone).map(way).max_by(|a, b| space::length(*a).total_cmp(&space::length(*b)));
        // The last bone of a chain goes on in the direction of the one before.
        let before = space::turn(space::conjugate(own.rotation), own.position);
        let along = space::direction(next.or_else(longest).unwrap_or_default(), space::direction(before, Vec3::ZERO));
        (along != Vec3::ZERO).then(|| Self { bone, along, rest: space::turn(own.rotation, along) })
    }

    pub fn degrees(&self, pose: &Pose) -> f32 {
        let now = space::turn(pose.bones[self.bone].rotation, self.along);
        real::atan2f(space::length(self.rest.cross(now)), space::dot(self.rest, now)).to_degrees()
    }
}

/// A rule whose names are indices.
#[derive(Debug)]
pub(crate) struct Driver {
    bend: Bend,
    shape: usize,
    range: [f32; 2],
}

impl Driver {
    fn weight(&self, pose: &Pose) -> f32 {
        let [start, end] = self.range;
        ((self.bend.degrees(pose) - start) / (end - start)).clamp(0.0, 1.0)
    }
}

/// Several meshes can have a target of the same name. A rule with a wrong name is left out.
pub(crate) fn compile(rig: &Rig, graph: &Graph) -> Vec<Driver> {
    let mut drivers = Vec::new();
    for rule in graph.correct.values() {
        let Ok(bone) = bone(&rig.skeleton, &rule.bone) else { continue };
        for (shape, _) in rig.morphs.iter().enumerate().filter(|(_, name)| **name == rule.shape) {
            drivers.extend(Bend::of(&rig.skeleton, bone).map(|bend| Driver { bend, shape, range: rule.bend }));
        }
    }
    drivers
}

pub(crate) fn apply(machine: &Machine, pose: &mut Pose) {
    for driver in &machine.correct {
        pose.morphs[driver.shape] += driver.weight(pose);
    }
}

pub(crate) fn overlay(world: &World, library: &Library, out: &mut Overlay) {
    for (entity, animator) in world.all::<Animator>() {
        let Ok(machine) = library.machine(&animator.model, &animator.graph) else { continue };
        let Some(pose) = library.pose(world, entity).filter(|_| !machine.correct.is_empty()) else { continue };
        for driver in &machine.correct {
            let at = world.global(entity) * pose.position(&machine.rig.skeleton, driver.bend.bone);
            let (degrees, percent) = (driver.bend.degrees(&pose), 100.0 * driver.weight(&pose));
            let text = format!("{} {degrees:.0}° {percent:.0} %", machine.rig.morphs[driver.shape]);
            out.labels.push((at, text, Color::rgb(0.45, 1.0, 0.45)));
        }
    }
}

/// What can be wrong with the rules for one model.
pub(crate) fn check(rules: &Rules, rig: &Rig, problems: &mut Problems) {
    for (name, rule) in rules {
        match bone(&rig.skeleton, &rule.bone) {
            Err(fault) => problems.at(format!("correct.{name}.bone"), fault.cause, fault.fix),
            Ok(bone) if Bend::of(&rig.skeleton, bone).is_none() => problems.at(
                format!("correct.{name}.bone"),
                format!("`{}` has no length, so nothing tells its bend", rule.bone),
                "name a bone with some distance to its parent or its child",
            ),
            Ok(_) => {}
        }
        if !rig.morphs.contains(&rule.shape) {
            let advice = closest(&rule.shape, rig.morphs.iter().map(String::as_str));
            let make = "make it with `cargo run -p agentengine-animation --example correct`, or name one that it has";
            let fix = if advice.is_empty() { make.into() } else { advice };
            problems.at(format!("correct.{name}.shape"), format!("the model has no shape `{}`", rule.shape), fix);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_assets::read_gltf;
    use agentengine_core::Quat;
    use std::sync::Arc;

    fn rig() -> Rig {
        let source = br#"{"asset":{"version":"2.0"},"nodes":[
            {"name":"LeftLowerArm","children":[1,2]},
            {"name":"LeftHand","translation":[1,0,0],"children":[3]},
            {"name":"shield","translation":[0,3,0]},
            {"name":"LeftPalm","translation":[0,2,0]}]}"#;
        let mut rig = Rig::of(&read_gltf("arm.gltf", source, |_| None).unwrap().model);
        rig.morphs = ["elbow".into(), "sleeve".into(), "elbow".into()].into();
        Arc::make_mut(&mut rig.skeleton).rest.morphs = vec![0.2, 0.3, 0.0];
        rig
    }

    fn graph() -> Graph {
        Graph::parse("arm.toml", "[correct.left]\nbone = 'forearm.l'\nshape = 'elbow'\nbend = [30, 120]").unwrap()
    }

    #[test]
    fn a_bend_adds_to_each_shape_of_that_name_and_a_turn_around_the_arm_does_not() {
        let machine = Machine::new(&Library::new(), Arc::new(rig()), Arc::new(graph()), &mut Problems::default());
        for (degrees, expected) in [(0f64, 0.0), (15.0, 0.0), (75.0, 0.5), (120.0, 1.0), (140.0, 1.0)] {
            let mut pose = machine.rig.skeleton.rest.clone();
            let swing = Quat::from_axis_angle(Vec3::BACK, degrees.to_radians());
            // The shield is longer than the hand, and the twist goes around the way to the hand.
            pose.bones[0].rotation = swing * Quat::from_axis_angle(Vec3::RIGHT, 2.8);
            apply(&machine, &mut pose);
            for (own, want) in pose.morphs.iter().zip([0.2 + expected, 0.3, expected]) {
                assert!((own - want).abs() < 1e-5, "{degrees}: {:?}", pose.morphs);
            }
        }
    }

    #[test]
    fn a_wrong_name_is_told_with_its_line_and_left_out() {
        let text = "[correct.left]\nbone = 'LeftLowerAm'\nshape = 'elbw'\nbend = [30, 120]";
        let graph = Graph::parse("arm.toml", text).unwrap();
        let mut problems = Problems::default();
        graph.check_rig(&rig(), &mut problems);
        let faults = problems.faults("arm.toml", text);
        assert_eq!([faults[0].line, faults[1].line], [2, 3]);
        assert!(faults[0].fix.contains("LeftLowerArm") && faults[1].fix.contains("elbow"), "{faults:?}");
        assert!(compile(&rig(), &graph).is_empty());
    }
}
