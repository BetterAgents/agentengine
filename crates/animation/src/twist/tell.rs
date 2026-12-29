//! What `check --model` says about limbs that get thin and about joints that are left out.
use super::{Limb, Palette, around};
use crate::space::{self, By};
use crate::{Clip, Graph, Pose, Rig, correct};
use agentengine_assets::Model;
use agentengine_core::math::real;
use agentengine_core::{Quat, Transform3D, Vec3};
use std::sync::Arc;

pub(crate) fn tell(model: &Model, rig: &Rig, graph: Option<&Graph>) -> Vec<String> {
    let mut lines = widths(model, rig);
    lines.extend(dropped(model, rig, graph.map_or(1.0, |graph| graph.figure.scale)));
    lines
}

/// Moments of a clip, so many for each second.
fn times(clip: &Clip, rate: f32) -> impl Iterator<Item = f32> + use<> {
    let (length, count) = (clip.length, ((clip.length * rate).ceil() as usize).clamp(1, 4096));
    (0..=count).map(move |i| length * i as f32 / count as f32)
}

/// A vertex between two bones of a limb, with its painted joints and with those of a [`Palette`].
struct Row {
    limb: usize,
    painted: ([u16; 8], [f32; 8]),
    spread: ([u16; 8], [f32; 8]),
}

type Moment<'a> = Option<(&'a Clip, f32)>;

/// Where a limb twists and bends the most in the clips.
#[derive(Clone, Default)]
struct Most<'a> {
    /// All of the twist, then the part of each bone below.
    twists: Vec<(f32, Moment<'a>)>,
    bend: (f32, Moment<'a>),
    /// Where the twist goes past a half turn, which gives it the other sign.
    jump: Moment<'a>,
}

impl Limb {
    /// How far each bone below turns around this limb, in degrees and in the coordinates of the bone before it.
    fn twists(&self, rest: &Pose, pose: &Pose) -> Vec<(f32, Quat)> {
        let mut axis = self.axis;
        let twist = |&bone: &usize| {
            let own = space::conjugate(rest.bones[bone].rotation);
            let twist = around(axis, pose.bones[bone].rotation * own);
            let angle = degrees(axis, twist);
            axis = space::turn(own, axis);
            (angle, twist)
        };
        self.below.iter().map(twist).collect()
    }
}

fn larger<'a>(most: &mut (f32, Moment<'a>), angle: f32, moment: (&'a Clip, f32)) {
    if angle > most.0 {
        *most = (angle, Some(moment));
    }
}

/// Between -180 and 180.
fn degrees(axis: Vec3, twist: Quat) -> f32 {
    2.0 * real::atan2f(space::dot(Vec3::new(twist.x, twist.y, twist.z), axis), twist.w).to_degrees()
}

/// The thinnest place that each limb has in the clips, where it twists and bends the most.
fn widths(model: &Model, rig: &Rig) -> Vec<String> {
    let Some(palette) = Palette::of(rig) else { return Vec::new() };
    let (skeleton, limbs) = (&rig.skeleton, &palette.limbs);
    let mut rows = Vec::new();
    for (i, node) in model.nodes.iter().enumerate().filter(|(_, node)| node.visible) {
        let (Some(mesh), (Some(first), _)) = (node.mesh, model.joints_of(i as u32)) else { continue };
        let skin = model.skins.iter().find(|skin| skin.nodes.contains(&(i as u32)));
        let joints = first as usize..first as usize + skin.map_or(0, |skin| skin.joints.len());
        let own = |(_, limb): &(usize, &Limb)| !limb.between && joints.contains(&limb.joint);
        let own: Vec<_> = limbs.iter().enumerate().filter(own).collect();
        for surface in &model.meshes[mesh as usize].surfaces {
            for (point, (four, weights)) in model.points(surface).into_iter().zip(model.influences(surface)) {
                let mut painted = ([0; 8], [0.0; 8]);
                for i in 0..4 {
                    (painted.0[i], painted.1[i]) = (first as u16 + four[i], weights[i]);
                }
                for (limb, own) in &own {
                    // Which bone of the limb a joint follows. Only a vertex that follows two can get thin.
                    let part = |joint: u16| {
                        let bone = rig.joints[usize::from(joint)].node as usize;
                        let below = own.below.iter().rposition(|part| skeleton.is_below(bone, *part));
                        below.map(|i| i + 1).or((bone == own.bone).then_some(0))
                    };
                    let mut parts = (0..4).filter(|i| weights[*i] > 0.0).filter_map(|i| part(painted.0[i]));
                    if parts.next().is_some_and(|one| parts.any(|other| other != one)) {
                        let mut spread = painted;
                        palette.spread(point, &mut spread.0, &mut spread.1);
                        rows.push(Row { limb: *limb, painted, spread });
                    }
                }
            }
        }
    }
    let bends: Vec<_> = limbs.iter().map(|limb| correct::Bend::of(skeleton, limb.below[0])).collect();
    let mut most = vec![Most::default(); limbs.len()];
    for clip in &rig.clips {
        let clip: &Clip = clip;
        let mut before = vec![0.0; limbs.len()];
        for time in times(clip, 60.0) {
            let pose = rig.sample(clip, time);
            for (i, (limb, most)) in limbs.iter().zip(&mut most).enumerate().filter(|(_, (limb, _))| !limb.between) {
                let all = degrees(limb.axis, limb.twist(&pose));
                if time > 0.0 && (all - before[i]).abs() > 180.0 {
                    most.jump.get_or_insert((clip, time));
                }
                before[i] = all;
                let parts = limb.twists(&skeleton.rest, &pose);
                most.twists.resize(1 + parts.len(), (0.0, None));
                let angles = std::iter::once(all).chain(parts.into_iter().map(|(angle, _)| angle));
                most.twists.iter_mut().zip(angles).for_each(|(most, angle)| larger(most, angle.abs(), (clip, time)));
                larger(&mut most.bend, bends[i].as_ref().map_or(0.0, |bend| bend.degrees(&pose)), (clip, time));
            }
        }
    }
    let mut twisting = rig.clone();
    twisting.twist = Some(Arc::new(palette.clone()));
    let rest = twisting.show(&skeleton.rest).matrices;
    let mut lines = Vec::new();
    for (i, (limb, most)) in limbs.iter().zip(most).enumerate() {
        let own: Vec<_> = rows.iter().filter(|row| row.limb == i).collect();
        // Across the limb a round section becomes an ellipse.
        let across = limb.axis.get_any_perpendicular();
        let back = limb.bind.basis.inverse();
        let across = [across, limb.axis.cross(across)].map(|v| back * v);
        // What is left of the thinnest place, as it is painted and with `twist`.
        let left = |pose: &Pose| {
            let now = twisting.show(pose).matrices;
            let left = |row: &([u16; 8], [f32; 8])| narrowest(row, across, &now) / narrowest(row, across, &rest);
            let least = |rows: &mut dyn Iterator<Item = f32>| 100.0 * rows.fold(1.0, f32::min);
            [least(&mut own.iter().map(|row| left(&row.painted))), least(&mut own.iter().map(|row| left(&row.spread)))]
        };
        // Only the twist, for a bent elbow is thin without any.
        let twists = most.twists.iter().filter_map(|(angle, moment)| {
            let ((clip, time), mut pose) = ((*moment)?, skeleton.rest.clone());
            for (&bone, (_, twist)) in limb.below.iter().zip(limb.twists(&skeleton.rest, &rig.sample(clip, time))) {
                pose.bones[bone].rotation = twist * skeleton.rest.bones[bone].rotation;
            }
            Some((left(&pose), angle, clip, time))
        });
        let name = |bone: usize| &skeleton.bones[bone].name;
        let thinnest = twists.min_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        if let Some(([painted, spread], angle, clip, time)) = thinnest.filter(|thinnest| thinnest.0[0] < 90.0) {
            lines.push(format!(
                "  {} twists by {angle:.0}° in `{}` at {time:.2} s: {painted:.0} % of the width is left, {spread:.0} % with `twist = true`",
                name(limb.bone), clip.name
            ));
        }
        let near = most.twists.first().filter(|(angle, _)| *angle > 170.0).and_then(|(_, moment)| *moment);
        if let Some((clip, time)) = most.jump.or(near) {
            let how = if most.jump.is_some() { "past" } else { "almost to" };
            lines.push(format!(
                "  {} twists {how} 180° in `{}` at {time:.2} s. Past it the extra joints of `twist = true` jump to the other side",
                name(limb.bone), clip.name
            ));
        }
        // A linear elbow always loses some. At 120 degrees it is half.
        if let (angle, Some((clip, time))) = most.bend {
            let (next, mut pose, moved) = (limb.below[0], skeleton.rest.clone(), rig.sample(clip, time));
            let twist = limb.twists(&skeleton.rest, &moved)[0].1;
            pose.bones[next].rotation = space::conjugate(twist) * moved.bones[next].rotation;
            let [painted, _] = left(&pose);
            if painted.round() < 50.0 {
                let what = format!("in `{}` at {time:.2} s: {painted:.0} % of the width is left", clip.name);
                lines.push(format!("  {} bends by {angle:.0}° {what}", name(next)));
            }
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
    let moments = rig.clips.iter().flat_map(|clip| times(clip, 15.0).map(move |time| (&**clip, time)));
    for (clip, time) in moments.filter(|_| !rows.is_empty()) {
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
    use agentengine_core::Basis;

    /// A clip of a second in which bones turn evenly from their rest.
    fn wring(rig: &mut Rig, turns: &[(usize, Quat)]) {
        let mut clip = Clip::empty("wring", 1.0);
        for (bone, turn) in turns {
            let rest = rig.skeleton.rest.bones[*bone].rotation;
            let keys = [rest, *turn * rest].map(|q| q.to_array()).concat();
            clip.push(vec![0.0, 1.0], *bone, Path::Rotation, Interpolation::Linear, &keys, 4);
        }
        rig.add_clip(clip);
    }

    #[test]
    fn the_report_names_the_clip_that_makes_an_arm_thin_and_a_turn_that_jumps() {
        let mut rig = Rig::of(mannequin());
        let text = tell(mannequin(), &rig, None).join("\n");
        assert!(text.contains("forearm.r twists by 178° in `wave`") && text.contains("% with `twist"), "{text}");
        // The hand goes around, so between two moments its twist changes from 180 to -180.
        assert!(text.contains("forearm.r twists past 180° in `wave` at 0.30 s"), "{text}");
        assert!(!text.contains("forearm.l") && !text.contains("bends by") && !text.contains("joints: "), "{text}");
        let hand = rig.skeleton.find("hand.l").unwrap();
        let along = space::direction(rig.skeleton.rest.bones[hand].position, Vec3::ZERO);
        let knee = rig.skeleton.find("shin.r").unwrap();
        let thigh = space::direction(rig.skeleton.rest.bones[knee].position, Vec3::ZERO);
        // The knee turns around the thigh as well, and that is told on a line of its own. The shin is not quite straight
        // at rest, so this takes 3 degrees from the bend.
        let turn = |axis, degrees: f64| Quat::from_axis_angle(axis, degrees.to_radians());
        wring(&mut rig, &[(hand, turn(along, 175.0)), (knee, turn(Vec3::RIGHT, -130.0) * turn(thigh, 60.0))]);
        let text = tell(mannequin(), &rig, None).join("\n");
        let line = |start: &str| text.lines().find(|line| line.trim_start().starts_with(start)).unwrap_or_default();
        assert!(line("forearm.l twists by 175° in `wring` at 1.00 s").contains(" % with `twist = true`"), "{text}");
        assert!(line("forearm.l twists almost to 180° in `wring` at 1.00 s").contains("jump"), "{text}");
        assert!(line("shin.r bends by 127° in `wring`").contains(" 42 % of the width"), "{text}");
    }

    #[test]
    fn the_report_looks_at_the_hand_below_the_wrist() {
        // One vertex halfway between the forearm and the wrist, the others between the wrist and the hand.
        let text = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0,3]}],"scene":0,
            "nodes":[{"name":"forearm.l","children":[1]},{"name":"wrist.l","translation":[1,0,0],"children":[2]},
                {"name":"hand.l","translation":[0.2,0,0]},{"mesh":0,"skin":0}],"skins":[{"joints":[0,1,2]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]}],
            "buffers":[{"uri":"data.bin","byteLength":96}],
            "bufferViews":[{"buffer":0,"byteLength":96,"byteStride":32}],
            "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
                {"bufferView":0,"componentType":5121,"type":"VEC4","count":3,"byteOffset":12},
                {"bufferView":0,"componentType":5126,"type":"VEC4","count":3,"byteOffset":16}]}"#;
        let floats = |list: &[f32]| list.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let row = |x, y, joints: [u8; 4]| [floats(&[x, y, 0.0]), joints.into(), floats(&[0.5, 0.5, 0.0, 0.0])].concat();
        let bytes = [row(1.0, 0.1, [0, 1, 0, 0]), row(1.2, 0.1, [1, 2, 0, 0]), row(1.2, -0.1, [1, 2, 0, 0])].concat();
        let mut model = read_gltf("wrist.gltf", text, |_| Some(bytes.clone())).unwrap().model;
        // At rest the wrist is bent to the side, so the hand twists around its own Y.
        let bent = Basis::from_axis_angle(Vec3::BACK, std::f64::consts::FRAC_PI_2);
        model.nodes[1].transform.basis = bent;
        model.nodes[2].transform.origin = Vec3::new(0.0, -0.2, 0.0);
        model.skins[0].inverse_binds[1..].iter_mut().for_each(|bind| bind.basis = bent.inverse());
        let turn = |axis, degrees: f64| Quat::from_axis_angle(axis, degrees.to_radians());
        // Turned against each other they do not twist together, but the wrist is thin on both sides.
        for (wrist, hand, angle, left) in [(0.0, 150.0, 150, 26), (120.0, -120.0, 120, 50)] {
            let mut rig = Rig::of(&model);
            wring(&mut rig, &[(1, turn(Vec3::RIGHT, wrist)), (2, turn(Vec3::DOWN, hand))]);
            let text = tell(&model, &rig, None).join("\n");
            let told = format!("forearm.l twists by {angle}° in `wring` at 1.00 s: {left} % of the width is left");
            assert!(text.contains(&told) && !text.contains("jump"), "{text}");
        }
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
