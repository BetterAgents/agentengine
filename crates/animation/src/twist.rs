//! How a figure bends its mesh. Extra joints belong to the picture alone.
use crate::space::{self, By};
use crate::{Clip, Figure, Graph, Pose, Rig, Shown, Skeleton, correct, retarget};
use agentengine_assets::Model;
use agentengine_core::math::real;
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
/// quarter, half and three quarters of the twist of the next bone. [`Rig::show`] puts their matrices after those of
/// the model, and [`Self::spread`] gives them their part of the skin while loading.
#[derive(Clone, Debug)]
pub struct Palette {
    joints: usize,
    limbs: Vec<Limb>,
}

/// One for each entry of the bone in [`Model::joints`], for each skin has its own bind.
#[derive(Clone, Debug)]
struct Limb {
    joint: usize,
    bone: usize,
    next: usize,
    bind: Transform3D,
    /// Along the bone, in its own coordinates.
    axis: Vec3,
    length: f32,
    rest: Quat,
}

/// The arms and legs that a body has: each bone with the one that begins at its end.
pub(crate) fn limbs(skeleton: &Skeleton) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for side in [Some(0), Some(1), None] {
        for (bone, next) in [("upper_arm", "forearm"), ("forearm", "hand"), ("thigh", "shin"), ("shin", "foot")] {
            let part = |name| retarget::part(skeleton, name, side);
            let Some((bone, next)) = part(bone).zip(part(next)) else { continue };
            let length = space::length(skeleton.rest.bones[next].position);
            if skeleton.bones[next].parent == Some(bone) && length > 1e-6 {
                found.push((bone, next));
            }
        }
    }
    found
}

impl Palette {
    /// Nothing for a model without a skinned arm or leg.
    pub fn of(rig: &Rig) -> Option<Self> {
        let mut own = Self { joints: rig.joints.len(), limbs: Vec::new() };
        for (bone, next) in limbs(&rig.skeleton) {
            let local = rig.skeleton.rest.bones[next];
            let length = space::length(local.position);
            let entries = rig.joints.iter().enumerate().filter(|(_, entry)| entry.node as usize == bone);
            own.limbs.extend(entries.map(|(joint, entry)| Limb {
                joint,
                bone,
                next,
                bind: entry.inverse_bind,
                axis: local.position.by(length.recip()),
                length,
                rest: local.rotation,
            }));
        }
        (!own.limbs.is_empty() && own.joints() <= 1 << 16).then_some(own)
    }

    /// How many matrices [`Rig::show`] gives, with those of the model.
    pub fn joints(&self) -> usize {
        self.joints + 3 * self.limbs.len()
    }

    /// Divide the weight of each limb between the two joints beside the vertex. The painted joints are the first four
    /// and count from the start of [`Model::joints`], and each has the slot four places on for its second part.
    pub fn spread(&self, point: Vec3, joints: &mut [u16; 8], weights: &mut [f32; 8]) {
        for slot in 0..4 {
            let found = self.limbs.iter().position(|limb| limb.joint == usize::from(joints[slot]));
            let Some(i) = found.filter(|_| weights[slot] > 0.0) else { continue };
            let limb = &self.limbs[i];
            let along = space::dot(limb.bind * point, limb.axis) / limb.length;
            let at = (4.0 * along).clamp(0.0, 3.0);
            let step = (at as usize).min(2);
            let (far, weight) = (at - step as f32, weights[slot]);
            let first = self.joints + 3 * i;
            joints[slot + 4] = (first + step) as u16;
            weights[slot + 4] = weight * far;
            weights[slot] = weight * (1.0 - far);
            if step > 0 {
                joints[slot] = (first + step - 1) as u16;
            }
        }
    }
}

impl Limb {
    /// The part of the turn of the next bone that goes around this one, the shorter way.
    fn twist(&self, pose: &Pose) -> Quat {
        let change = self.change(pose);
        let v = self.axis.by(space::dot(Vec3::new(change.x, change.y, change.z), self.axis));
        let q = space::unit(Quat::new(v.x, v.y, v.z, change.w));
        if q.w < 0.0 { -q } else { q }
    }

    /// How the next bone is turned from its rest.
    fn change(&self, pose: &Pose) -> Quat {
        pose.bones[self.next].rotation * space::conjugate(self.rest)
    }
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
        for turn in [space::unit(Quat::IDENTITY + half), half, space::unit(half + full)] {
            let turn = Transform3D { basis: Basis::from(turn), origin: Vec3::ZERO };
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

/// Moments of all clips, 15 for each second.
fn moments(rig: &Rig) -> impl Iterator<Item = (&Clip, f32)> {
    rig.clips.iter().flat_map(|clip| {
        let count = ((clip.length * 15.0).ceil() as usize).clamp(1, 4096);
        (0..=count).map(move |i| (&**clip, clip.length * i as f32 / count as f32))
    })
}

pub(crate) fn tell(model: &Model, rig: &Rig, graph: Option<&Graph>) -> Vec<String> {
    let mut lines = widths(model, rig);
    lines.extend(dropped(model, rig, graph.map_or(1.0, |graph| graph.figure.scale)));
    lines
}

/// A vertex that follows a limb and the bone after it, with its painted joints and with those of a [`Palette`].
struct Row {
    limb: usize,
    painted: ([u16; 8], [f32; 8]),
    spread: ([u16; 8], [f32; 8]),
}

/// The thinnest place that each limb has in the clips, where it twists and bends the most.
fn widths(model: &Model, rig: &Rig) -> Vec<String> {
    let Some(palette) = Palette::of(rig) else { return Vec::new() };
    let skeleton = &rig.skeleton;
    let mut rows = Vec::new();
    for (i, node) in model.nodes.iter().enumerate().filter(|(_, node)| node.visible) {
        let (Some(mesh), (Some(first), _)) = (node.mesh, model.joints_of(i as u32)) else { continue };
        for surface in &model.meshes[mesh as usize].surfaces {
            for (point, (joints, weights)) in model.points(surface).into_iter().zip(model.influences(surface)) {
                let joints = joints.map(|joint| first as usize + usize::from(joint));
                let follows = |fits: &dyn Fn(usize) -> bool| (0..4).any(|i| weights[i] > 0.0 && fits(joints[i]));
                for (limb, own) in palette.limbs.iter().enumerate() {
                    let below = |joint: usize| skeleton.is_below(rig.joints[joint].node as usize, own.next);
                    if follows(&|joint| joint == own.joint) && follows(&below) {
                        let mut row = ([0; 8], [0.0; 8]);
                        for i in 0..4 {
                            (row.0[i], row.1[i]) = (joints[i] as u16, weights[i]);
                        }
                        let painted = row;
                        palette.spread(point, &mut row.0, &mut row.1);
                        rows.push(Row { limb, painted, spread: row });
                    }
                }
            }
        }
    }
    // For each limb its largest twist, and the largest bend of the bone after it, with the moment.
    let bends: Vec<_> = palette.limbs.iter().map(|limb| correct::Bend::of(skeleton, limb.next)).collect();
    let mut most = vec![[(0.0, None); 2]; palette.limbs.len()];
    for (clip, time) in moments(rig) {
        let pose = rig.sample(clip, time);
        for ((limb, bend), most) in palette.limbs.iter().zip(&bends).zip(&mut most) {
            let q = limb.twist(&pose);
            let twist = 2.0 * real::atan2f(space::length(Vec3::new(q.x, q.y, q.z)), q.w).to_degrees();
            let bend = bend.as_ref().map_or(0.0, |bend| bend.degrees(&pose));
            for (most, angle) in most.iter_mut().zip([twist, bend]) {
                if angle > most.0 {
                    *most = (angle, Some((clip, time)));
                }
            }
        }
    }
    let mut twisting = rig.clone();
    twisting.twist = Some(Arc::new(palette.clone()));
    let rest = twisting.show(&skeleton.rest).matrices;
    let mut lines = Vec::new();
    for (i, (limb, most)) in palette.limbs.iter().zip(most).enumerate() {
        for (is_bend, (angle, moment)) in [false, true].into_iter().zip(most) {
            let Some((clip, time)) = moment else { continue };
            // Only this one turn, for a bent elbow is thin without any twist.
            let (mut pose, moved) = (skeleton.rest.clone(), rig.sample(clip, time));
            let twist = limb.twist(&moved);
            let turn = if is_bend { space::conjugate(twist) * limb.change(&moved) } else { twist };
            pose.bones[limb.next].rotation = turn * limb.rest;
            let now = twisting.show(&pose).matrices;
            // Across the limb a round section becomes an ellipse.
            let across = limb.axis.get_any_perpendicular();
            let back = limb.bind.basis.inverse();
            let across = [across, limb.axis.cross(across)].map(|v| back * v);
            let left = |row: &([u16; 8], [f32; 8])| narrowest(row, across, &now) / narrowest(row, across, &rest);
            let own = || rows.iter().filter(|row| row.limb == i);
            let painted = own().map(|row| left(&row.painted)).fold(1.0, f32::min);
            // A linear elbow always loses some. At 120 degrees it is half.
            if painted >= if is_bend { 0.5 } else { 0.9 } {
                continue;
            }
            let [bone, next] = [limb.bone, limb.next].map(|bone| &skeleton.bones[bone].name);
            let (what, percent) = (format!("in `{}` at {time:.2} s", clip.name), 100.0 * painted);
            lines.push(if is_bend {
                format!("  {next} bends by {angle:.0}° {what}: {percent:.0} % of the width is left")
            } else {
                let spread = 100.0 * own().map(|row| left(&row.spread)).fold(1.0, f32::min);
                let jump = if angle > 170.0 { ". Past 180° the extra joints jump to the other side" } else { "" };
                format!("  {bone} twists by {angle:.0}° {what}: {percent:.0} % of the width is left, {spread:.0} % with `twist = true`{jump}")
            });
        }
    }
    if !lines.is_empty() {
        lines.insert(0, "limbs that get thin in a clip. In [figure] of a graph `twist = true` helps a twist, a shape of [correct] a bend:".into());
    }
    lines
}

/// The shorter radius of a round section after a linear blend.
fn narrowest((joints, weights): &([u16; 8], [f32; 8]), across: [Vec3; 2], matrices: &[Transform3D]) -> f32 {
    let [a, b] = across.map(|v| {
        let parts = joints.iter().zip(weights).filter(|(_, weight)| **weight > 0.0);
        parts.fold(Vec3::ZERO, |sum, (joint, weight)| sum + (matrices[usize::from(*joint)].basis * v).by(*weight))
    });
    let (x, y, z) = (space::dot(a, a), space::dot(b, b), space::dot(a, b));
    (0.5 * (x + y - ((x - y) * (x - y) + 4.0 * z * z).sqrt())).max(0.0).sqrt()
}

/// How far a vertex with more than four joints moves because the others are left out.
fn dropped(model: &Model, rig: &Rig, scale: f64) -> Option<String> {
    let mut rows = Vec::new();
    for (i, node) in model.nodes.iter().enumerate().filter(|(_, node)| node.visible) {
        let (Some(mesh), (Some(first), _)) = (node.mesh, model.joints_of(i as u32)) else { continue };
        for surface in &model.meshes[mesh as usize].surfaces {
            let (four, eight) = (model.influences(surface), model.influences8(surface));
            for ((point, four), eight) in model.points(surface).into_iter().zip(four).zip(eight) {
                // What is left after both have the same joint is the difference.
                let mut parts: Vec<_> = eight.0.into_iter().zip(eight.1).filter(|(_, weight)| *weight > 0.0).collect();
                if parts.len() > 4 {
                    parts.extend(four.0.into_iter().zip(four.1).map(|(joint, weight)| (joint, -weight)));
                    rows.push((point, parts.into_iter().map(|(j, w)| (first as usize + usize::from(j), w)).collect()));
                }
            }
        }
    }
    let rows: Vec<(Vec3, Vec<(usize, f32)>)> = rows;
    let place = |matrices: &[Transform3D], (point, parts): &(Vec3, Vec<(usize, f32)>)| {
        space::length(parts.iter().fold(Vec3::ZERO, |sum, (j, w)| sum + (matrices[*j] * *point).by(*w)))
    };
    let mut most = (0.0, None);
    for (clip, time) in moments(rig).filter(|_| !rows.is_empty()) {
        let matrices = rig.show(&rig.sample(clip, time)).matrices;
        let far = rows.iter().map(|row| place(&matrices, row)).fold(0.0, f32::max);
        if far > most.0 {
            most = (far, Some((clip, time)));
        }
    }
    let (far, Some((clip, time))) = most else { return None };
    Some(format!(
        "joints: {} vertices have more than four. Without the others one is up to {:.1} mm off, in `{}` at {time:.2} s. `joints = 8` keeps them, but not together with `twist = true`",
        rows.len(),
        1000.0 * scale * f64::from(far),
        clip.name,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mannequin;
    use agentengine_assets::{Interpolation, Path, read_gltf};

    /// An upper arm from -1 to 0 and a forearm behind it, along X.
    fn arm() -> Model {
        let source = br#"{"asset":{"version":"2.0"},"nodes":[
            {"name":"upper_arm.l","translation":[-1,0,0],"children":[1]},
            {"name":"forearm.l","translation":[1,0,0]}],"skins":[{"joints":[0,1]}]}"#;
        let mut model = read_gltf("arm.gltf", source, |_| None).unwrap().model;
        model.skins[0].inverse_binds[0].origin = Vec3::RIGHT;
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
        // The turn of a forearm that hangs on another bone is not one against the upper arm.
        let mut model = arm();
        model.nodes.push(agentengine_assets::Node { parent: Some(1), ..model.nodes[1].clone() });
        model.nodes[1].name = "roll".into();
        model.skins[0].joints[1] = 2;
        assert!(twisting(&model).twist.is_none());
        let mut plain = Arc::new(Rig::of(&arm()));
        prepare(&mut plain, &Figure::default());
        assert!(plain.twist.is_none());
    }

    #[test]
    fn the_report_names_the_clip_that_makes_an_arm_thin_and_a_turn_that_may_jump() {
        let mut rig = Rig::of(mannequin());
        let text = tell(mannequin(), &rig, None).join("\n");
        assert!(text.contains("forearm.r twists by 116° in `wave`") && text.contains("97 % with `twist"), "{text}");
        assert!(!text.contains("jump") && !text.contains("bends by") && !text.contains("joints: "), "{text}");
        let hand = rig.skeleton.find("hand.l").unwrap();
        let along = space::direction(rig.skeleton.rest.bones[hand].position, Vec3::ZERO);
        let knee = rig.skeleton.find("shin.r").unwrap();
        let thigh = space::direction(rig.skeleton.rest.bones[knee].position, Vec3::ZERO);
        let mut clip = Clip::empty("wring", 1.0);
        // The knee turns around the thigh as well, and that is told on a line of its own.
        let turn = |axis, degrees: f64| Quat::from_axis_angle(axis, degrees.to_radians());
        for (bone, turn) in [(hand, turn(along, 175.0)), (knee, turn(Vec3::RIGHT, -130.0) * turn(thigh, 60.0))] {
            let rest = rig.skeleton.rest.bones[bone].rotation;
            let end = turn * rest;
            let keys = [rest.to_array(), end.to_array()].concat();
            clip.push(vec![0.0, 1.0], bone, Path::Rotation, Interpolation::Linear, &keys, 4);
        }
        rig.add_clip(clip);
        let text = tell(mannequin(), &rig, None).join("\n");
        let line = |start: &str| text.lines().find(|line| line.trim_start().starts_with(start)).unwrap_or(&text);
        assert!(line("forearm.l twists by 175° in `wring` at 1.00 s").contains("Past 180°"), "{text}");
        assert!(line("shin.r bends by 130° in `wring`").contains(" 42 % of the width"), "{text}");
    }

    #[test]
    fn the_report_measures_what_the_dropped_joints_move() {
        // Five joints of equal weight on every corner. The last one goes a metre up.
        let text = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1,2,3,4,5]}],"scene":0,
            "nodes":[{},{},{},{},{},{"mesh":0,"skin":0}],"skins":[{"joints":[0,1,2,3,4]}],
            "meshes":[{"primitives":[{"attributes":
                {"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
            "animations":[{"name":"lift","samplers":[{"input":5,"output":6}],
                "channels":[{"sampler":0,"target":{"node":4,"path":"translation"}}]}],
            "buffers":[{"uri":"data.bin","byteLength":188}],
            "bufferViews":[{"buffer":0,"byteLength":156,"byteStride":52},{"buffer":0,"byteOffset":156,"byteLength":32}],
            "accessors":[
                {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
                {"bufferView":0,"componentType":5121,"type":"VEC4","count":3,"byteOffset":12},
                {"bufferView":0,"componentType":5126,"type":"VEC4","count":3,"byteOffset":16},
                {"bufferView":0,"componentType":5121,"type":"VEC4","count":3,"byteOffset":32},
                {"bufferView":0,"componentType":5126,"type":"VEC4","count":3,"byteOffset":36},
                {"bufferView":1,"componentType":5126,"type":"SCALAR","count":2},
                {"bufferView":1,"componentType":5126,"type":"VEC3","count":2,"byteOffset":8}]}"#;
        let floats = |list: &[f32]| list.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let mut bytes = Vec::new();
        for point in [Vec3::ZERO, Vec3::UP, Vec3::RIGHT] {
            bytes.extend(floats(&point.to_array()));
            bytes.extend([0, 1, 2, 3]);
            bytes.extend(floats(&[0.225, 0.225, 0.225, 0.225]));
            bytes.extend([4, 0, 0, 0]);
            bytes.extend(floats(&[0.1, 0.0, 0.0, 0.0]));
        }
        bytes.extend(floats(&[0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]));
        let model = read_gltf("five.gltf", text, |_| Some(bytes.clone())).unwrap().model;
        let lines = tell(&model, &Rig::of(&model), None);
        assert!(lines[0].contains("3 vertices") && lines[0].contains("100.0 mm off, in `lift` at 1.00 s"), "{lines:?}");
        assert!(lines[0].contains("not together with `twist = true`"));
        // A graph says how large the model is in the game.
        let graph = Graph::parse("small.toml", "[figure]\nscale = 0.01").unwrap();
        assert!(tell(&model, &Rig::of(&model), Some(&graph))[0].contains(" 1.0 mm off"));
    }
}
