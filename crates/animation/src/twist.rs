//! How a figure bends its mesh. Extra joints belong to the picture alone.
mod tell;
pub(crate) use tell::tell;

use crate::space::{self, By};
use crate::{Figure, Pose, Rig, Shown, Skeleton, retarget};
use agentengine_core::{Basis, Fault, Quat, Transform3D, Vec3};
use agentengine_reflect::Reflect;
use std::sync::Arc;

/// How to blend the joints of a vertex.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Skin {
    #[default]
    Linear,
    Dual,
    Mixed,
}

/// Three more joints along each upper arm, forearm, thigh and shin of a figure with `twist = true`. They turn by a
/// quarter, half and three quarters of the twist of the next bone. A bone between, such as a wrist above a hand, has one
/// more that takes all of it. [`Rig::show`] puts their matrices after those of the model, and [`Self::spread`] gives
/// them their part of the skin while loading.
#[derive(Clone, Debug)]
pub struct Palette {
    joints: usize,
    limbs: Vec<Limb>,
}

/// One for each entry of the bone in [`agentengine_assets::Model::joints`], for each skin has its own bind.
#[derive(Clone, Debug)]
struct Limb {
    joint: usize,
    bone: usize,
    /// The bones after it, down to the one that begins the next part of the body.
    below: Vec<usize>,
    /// It stands between the two ends and turns as a whole.
    between: bool,
    bind: Transform3D,
    /// Along the bone, in its own coordinates.
    axis: Vec3,
    length: f32,
    rest: Quat,
    /// The first of its extra joints.
    first: usize,
}

/// The arms and legs that a body has: each bone with those below it down to the one that begins at its end.
pub(crate) fn limbs(skeleton: &Skeleton) -> Vec<Vec<usize>> {
    let mut found = Vec::new();
    for side in [Some(0), Some(1), None] {
        for (bone, next) in [("upper_arm", "forearm"), ("forearm", "hand"), ("thigh", "shin"), ("shin", "foot")] {
            let part = |name| retarget::part(skeleton, name, side);
            let Some((bone, mut last)) = part(bone).zip(part(next)) else { continue };
            // A wrist and an ankle have the same usual name as the hand and the foot below them.
            let same = |child: &usize| {
                ["hand", "foot"].contains(&next) && retarget::role(&skeleton.bones[*child].name) == Some((next, side))
            };
            while let Some(child) = skeleton.children(last).find(same) {
                last = child;
            }
            let above = std::iter::successors(Some(last), |bone| skeleton.bones[*bone].parent);
            let mut chain: Vec<usize> = above.collect();
            chain.reverse();
            // Without the bones above, and without one that begins where the next does.
            let start = chain.iter().position(|own| *own == bone).unwrap_or(chain.len());
            let begins = |own: &usize| space::length(skeleton.rest.bones[*own].position) > 1e-6;
            if let Some(way) = chain.iter().skip(start + 1).position(begins) {
                found.push(chain.split_off(start + way));
            }
        }
    }
    found
}

impl Palette {
    /// Nothing for a model without a skinned arm or leg.
    pub fn of(rig: &Rig) -> Option<Self> {
        let mut own = Self { joints: rig.joints.len(), limbs: Vec::new() };
        let bones = &rig.skeleton.rest.bones;
        // A mesh that only hangs on a bone is stiff.
        let skinned = &rig.joints[..rig.skinned];
        for chain in limbs(&rig.skeleton) {
            let mut axis = Vec3::ZERO;
            for (i, &bone) in chain.iter().enumerate().take(chain.len() - 1) {
                let (below, between) = (&chain[i + 1..], i > 0);
                let way = bones[below[0]].position;
                // A hand that begins with its wrist goes on in the direction of the forearm.
                axis = space::direction(way, space::turn(space::conjugate(bones[bone].rotation), axis));
                let rest = below.iter().fold(Quat::IDENTITY, |rest, bone| rest * bones[*bone].rotation);
                for (joint, entry) in skinned.iter().enumerate().filter(|(_, entry)| entry.node as usize == bone) {
                    let (below, first, bind) = (below.to_vec(), own.joints, entry.inverse_bind);
                    let length = space::length(way);
                    own.limbs.push(Limb { joint, bone, below, between, bind, axis, length, rest, first });
                    own.joints += if between { 1 } else { 3 };
                }
            }
        }
        (!own.limbs.is_empty() && own.joints <= 1 << 16).then_some(own)
    }

    /// How many matrices [`Rig::show`] gives, with those of the model.
    pub fn joints(&self) -> usize {
        self.joints
    }

    /// Divide the weight of each limb between the two joints beside the vertex. The painted joints are the first four
    /// and count from the start of [`agentengine_assets::Model::joints`]. Each has the slot four places on for its second
    /// part.
    pub fn spread(&self, point: Vec3, joints: &mut [u16; 8], weights: &mut [f32; 8]) {
        for slot in 0..4 {
            let found = self.limbs.iter().find(|limb| limb.joint == usize::from(joints[slot]));
            let Some(limb) = found.filter(|_| weights[slot] > 0.0) else { continue };
            if limb.between {
                joints[slot] = limb.first as u16;
                continue;
            }
            let along = space::dot(limb.bind * point, limb.axis) / limb.length;
            let at = (4.0 * along).clamp(0.0, 3.0);
            let step = (at as usize).min(2);
            let (far, weight) = (at - step as f32, weights[slot]);
            joints[slot + 4] = (limb.first + step) as u16;
            weights[slot + 4] = weight * far;
            weights[slot] = weight * (1.0 - far);
            if step > 0 {
                joints[slot] = (limb.first + step - 1) as u16;
            }
        }
    }
}

impl Limb {
    /// The part of the turn of the bones below that goes around this one.
    fn twist(&self, pose: &Pose) -> Quat {
        let turn = self.below.iter().fold(Quat::IDENTITY, |turn, bone| turn * pose.bones[*bone].rotation);
        around(self.axis, turn * space::conjugate(self.rest))
    }
}

/// The part of a turn that goes around an axis, the shorter way.
fn around(axis: Vec3, turn: Quat) -> Quat {
    let v = axis.by(space::dot(Vec3::new(turn.x, turn.y, turn.z), axis));
    let q = space::unit(Quat::new(v.x, v.y, v.z, turn.w));
    if q.w < 0.0 { -q } else { q }
}

/// Only a graph that asks for extra joints needs its own copy of the rig.
pub(crate) fn prepare(rig: &mut Arc<Rig>, figure: &Figure) {
    if figure.twist {
        let palette = Palette::of(rig);
        Arc::make_mut(rig).twist = palette.map(Arc::new);
    }
}

pub(crate) fn apply(rig: &Rig, pose: &Pose, places: &[Transform3D], shown: &mut Shown) {
    for limb in rig.twist.iter().flat_map(|palette| &palette.limbs) {
        let full = limb.twist(pose);
        let half = space::unit(Quat::IDENTITY + full);
        let parts = [space::unit(Quat::IDENTITY + half), half, space::unit(half + full), full];
        for turn in &parts[if limb.between { 3..4 } else { 0..3 }] {
            let turn = Transform3D { basis: Basis::from(*turn), origin: Vec3::ZERO };
            shown.matrices.push(space::join(&places[limb.bone], &space::join(&turn, &limb.bind)));
        }
    }
}

pub(crate) fn check(figure: &Figure, rig: &Rig) -> Vec<Fault> {
    if !figure.twist || Palette::of(rig).is_some() {
        return Vec::new();
    }
    let fault = Fault::new("the model has no skinned arm or leg that could twist");
    vec![
        fault
            .fix("name its bones upper_arm, forearm, hand, thigh, shin and foot, with `.l` or `.r`, or remove `twist`"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mannequin;
    use agentengine_assets::{Model, read_gltf};

    /// An upper arm from -1 to 0 and a forearm behind it, along X.
    fn arm() -> Model {
        let source = br#"{"asset":{"version":"2.0"},"nodes":[
            {"name":"upper_arm.l","translation":[-1,0,0],"children":[1]},
            {"name":"forearm.l","translation":[1,0,0]}],"skins":[{"joints":[0,1]}]}"#;
        let mut model = read_gltf("arm.gltf", source, |_| None).unwrap().model;
        model.skins[0].inverse_binds[0].origin = Vec3::RIGHT;
        model
    }

    /// The forearm from -1 to 0, another bone behind it and then the hand, each at its place along X. Both have a rest
    /// that is turned.
    fn hand_below(name: &str, middle: f32, hand: f32) -> Model {
        let mut model = arm();
        let rest = Quat::from_axis_angle(Vec3::new(0.6, 0.0, 0.8), 0.7);
        let turned = |x, turn: Quat| Transform3D { basis: turn.into(), origin: turn * Vec3::new(x, 0.0, 0.0) };
        model.nodes[0].name = "forearm.l".into();
        model.nodes[1].name = name.into();
        model.nodes[1].transform = Transform3D { basis: rest.into(), origin: Vec3::new(1.0 + middle, 0.0, 0.0) };
        let mut last = model.nodes[1].clone();
        (last.name, last.parent) = ("hand.l".into(), Some(1));
        last.transform = Transform3D { basis: rest.into(), ..turned(hand - middle, rest.inverse()) };
        model.nodes.push(last);
        model.skins[0].joints.push(2);
        model.skins[0].inverse_binds[1] = turned(-middle, rest.inverse());
        model.skins[0].inverse_binds.push(turned(-hand, (rest * rest).inverse()));
        model
    }

    fn twisting(model: &Model) -> Arc<Rig> {
        let mut rig = Arc::new(Rig::of(model));
        prepare(&mut rig, &Figure { twist: true, ..Figure::default() });
        rig
    }

    /// The painted row at a place along the arm, with a soft elbow.
    fn row(x: f32) -> ([u16; 8], [f32; 8]) {
        let t = (2.0 * x + 0.5).clamp(0.0, 1.0);
        let w = t * t * (3.0 - 2.0 * t);
        ([0, 1, 0, 0, 0, 0, 0, 0], [1.0 - w, w, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
    }

    fn bent((joints, weights): ([u16; 8], [f32; 8]), point: Vec3, shown: &Shown) -> Vec3 {
        let parts = joints.into_iter().zip(weights);
        parts.fold(Vec3::ZERO, |sum, (j, w)| sum + (shown.matrices[usize::from(j)] * point).by(w))
    }

    #[test]
    fn an_arm_twisted_by_170_degrees_keeps_nine_tenths_of_its_width() {
        let rig = twisting(&arm());
        let palette = rig.twist.as_ref().unwrap();
        let mut pose = rig.skeleton.rest.clone();
        pose.bones[1].rotation = Quat::from_axis_angle(Vec3::RIGHT, 170f64.to_radians());
        let shown = rig.show(&pose);
        assert_eq!(shown.matrices.len(), palette.joints());
        // A turn has two quaternions.
        pose.bones[1].rotation = -pose.bones[1].rotation;
        assert_eq!(rig.show(&pose).matrices[2..], shown.matrices[2..]);
        let mut least = [1.0f64; 2];
        for i in 0..=80 {
            let point = Vec3::new(i as f32 / 40.0 - 1.0, 0.1, 0.0);
            let mut own = row(point.x);
            least[0] = least[0].min(bent(own, point, &shown).cross(Vec3::RIGHT).length() / 0.1);
            palette.spread(point, &mut own.0, &mut own.1);
            assert!((own.1.iter().sum::<f32>() - 1.0).abs() < 1e-6);
            least[1] = least[1].min(bent(own, point, &shown).cross(Vec3::RIGHT).length() / 0.1);
        }
        println!("width at 170 degrees: linear {:.3}, with twist {:.3}", least[0], least[1]);
        assert!(least[0] < 0.1 && least[1] > 0.9, "{least:?}");
    }

    #[test]
    fn the_twist_of_a_hand_goes_past_its_wrist_or_a_roll_bone() {
        for (name, middle, hand) in [("wrist.l", 0.0, 0.25), ("wrist.l", 0.0, 0.0), ("roll.l", -0.5, 0.0)] {
            let model = hand_below(name, middle, hand);
            let (rig, plain) = (twisting(&model), Rig::of(&model));
            let palette = rig.twist.as_ref().unwrap();
            assert_eq!(palette.joints(), 3 + 3 + 1);
            let axis = |bone: usize| rig.skeleton.rest.places(&rig.skeleton)[bone].basis.inverse() * Vec3::RIGHT;
            let still = rig.show(&rig.skeleton.rest).matrices;
            assert!(still.iter().all(|matrix| (*matrix * Vec3::ONE - Vec3::ONE).length() < 1e-5), "{still:?}");
            // Each alone, then both the same way and against each other.
            for (first, second) in [(0f64, 150.0), (150.0, 0.0), (75.0, 75.0), (120.0, -120.0)] {
                let mut pose = rig.skeleton.rest.clone();
                for (bone, degrees) in [(1, first), (2, second)] {
                    let turn = Quat::from_axis_angle(axis(bone).normalized(), degrees.to_radians());
                    pose.bones[bone].rotation *= turn;
                }
                let shown = rig.show(&pose);
                assert_eq!(shown.matrices[..3], plain.show(&pose).matrices);
                let mut least = [1.0f64; 2];
                for i in 0..=120 {
                    let point = Vec3::new(i as f32 / 80.0 - 1.0, 0.1, 0.0);
                    let behind = |at: f32| ((point.x - at) / 0.4 + 0.5).clamp(0.0, 1.0);
                    let (a, b) = (behind(middle), behind(hand));
                    let mut own = ([0, 1, 2, 0, 0, 0, 0, 0], [1.0 - a, a * (1.0 - b), a * b, 0.0, 0.0, 0.0, 0.0, 0.0]);
                    least[0] = least[0].min(bent(own, point, &shown).cross(Vec3::RIGHT).length() / 0.1);
                    palette.spread(point, &mut own.0, &mut own.1);
                    assert!((own.1.iter().sum::<f32>() - 1.0).abs() < 1e-6);
                    let width = bent(own, point, &shown).cross(Vec3::RIGHT).length() / 0.1;
                    // The bone between turns with the hand.
                    assert!(a < 1.0 || width > 0.999, "{width} at {point:?}");
                    least[1] = least[1].min(width);
                }
                println!("{name} {middle} {hand}, {first} and {second} degrees: {least:.3?}");
                assert!(least[1] > 0.9 && least[1] > least[0], "{least:?}");
            }
        }
        // One that begins where the forearm does takes its place.
        let rig = Rig::of(&hand_below("roll.l", -1.0, 0.0));
        assert_eq!(limbs(&rig.skeleton), [[1, 2]]);
    }

    #[test]
    fn a_bend_alone_moves_no_vertex_and_the_joints_of_the_model_stay_as_they_are() {
        let mut model = arm();
        // The rest of the forearm is turned, and so is its bind.
        let rest = Quat::from_axis_angle(Vec3::new(0.6, 0.8, 0.0), 1.1);
        model.nodes[1].transform.basis = rest.into();
        model.skins[0].inverse_binds[1].basis = rest.inverse().into();
        let (rig, plain) = (twisting(&model), Rig::of(&model));
        let palette = rig.twist.as_ref().unwrap();
        for degrees in [0f64, 40.0, 140.0] {
            let mut pose = rig.skeleton.rest.clone();
            pose.bones[1].rotation = Quat::from_axis_angle(Vec3::BACK, degrees.to_radians()) * rest;
            let shown = rig.show(&pose);
            assert_eq!(shown.matrices[..2], plain.show(&pose).matrices);
            for i in 0..=80 {
                let point = Vec3::new(i as f32 / 40.0 - 1.0, 0.1, 0.0);
                let painted = row(point.x);
                let mut own = painted;
                palette.spread(point, &mut own.0, &mut own.1);
                let gap = (bent(painted, point, &shown) - bent(own, point, &shown)).length();
                assert!(gap < 1e-6, "{gap} m at {degrees} degrees");
            }
        }
    }

    #[test]
    fn each_skin_has_joints_of_its_own_and_other_bones_keep_their_weight() {
        let mut model = arm();
        let mut second = model.skins[0].clone();
        second.inverse_binds[0].origin = Vec3::new(3.0, 0.0, 0.0);
        model.skins.push(second);
        let palette = Palette::of(&Rig::of(&model)).unwrap();
        assert_eq!(palette.joints(), 4 + 6);
        let spread = |x, first: u16| {
            let mut own = ([first + 1, first, 0, 0, 0, 0, 0, 0], [0.6, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
            palette.spread(Vec3::new(x, 0.1, 0.0), &mut own.0, &mut own.1);
            (own.0[..6].to_vec(), own.1[..6].to_vec())
        };
        // Three eighths of the way, for each in its own coordinates.
        assert_eq!(spread(-0.625, 0), (vec![1, 4, 0, 0, 0, 5], vec![0.6, 0.2, 0.0, 0.0, 0.0, 0.2]));
        assert_eq!(spread(-2.625, 2), (vec![3, 7, 0, 0, 0, 8], vec![0.6, 0.2, 0.0, 0.0, 0.0, 0.2]));
        assert_eq!(spread(-1.5, 0), (vec![1, 0, 0, 0, 0, 4], vec![0.6, 0.4, 0.0, 0.0, 0.0, 0.0]));
        assert_eq!(spread(0.5, 0), (vec![1, 5, 0, 0, 0, 6], vec![0.6, 0.0, 0.0, 0.0, 0.0, 0.4]));
    }

    #[test]
    fn a_model_without_arms_or_legs_cannot_twist() {
        let figure = Figure { twist: true, ..Figure::default() };
        assert!(check(&figure, &Rig::of(mannequin())).is_empty());
        let mut model = arm();
        model.nodes[1].name = "tail".into();
        let rig = twisting(&model);
        assert!(rig.twist.is_none());
        assert!(check(&figure, &rig)[0].fix.contains("forearm"));
        assert!(check(&Figure::default(), &rig).is_empty());
        // The arms of a robot are stiff parts that hang on its bones.
        let mut model = arm();
        model.skins.clear();
        model.nodes.iter_mut().for_each(|node| node.mesh = Some(0));
        let rig = twisting(&model);
        assert_eq!(rig.joints.len(), 2);
        assert!(rig.twist.is_none() && check(&figure, &rig).len() == 1);
        let mut plain = Arc::new(Rig::of(&arm()));
        prepare(&mut plain, &Figure::default());
        assert!(plain.twist.is_none());
    }
}
