use super::*;
use crate::matching::{
    Motions,
    cook::{Input, make},
};
use crate::{Rig, mannequin};
use agentengine_assets::{Event, Interpolation, Model, Path, read_gltf};
use agentengine_core::Quat;
use serde_json::json;
use std::sync::Arc;

const RECIPE: &str = r#"
from = ["all"]
mirror = true
[loops.transitions]
idle = "rig#rest"
walk = ["rig#a", "rig#b", "rig#c", "rig#d"]
run = ["rig#e", "rig#f", "rig#g", "rig#h"]
"#;

// Make nine tiny clips on the engine skeleton. Each foot pushes back on the
// floor for half a cycle and passes through the air for the other half.
fn loops() -> Model {
    loops_with(&[0.1], None)
}

fn loops_with(forward_lifts: &[f32], idle_yaw: Option<[f64; 5]>) -> Model {
    let rig = Rig::of(mannequin());
    let sk = &rig.skeleton;
    let nodes: Vec<_> = sk
        .bones
        .iter()
        .enumerate()
        .map(|(i, bone)| {
            let children: Vec<_> =
                sk.bones.iter().enumerate().filter_map(|(j, b)| (b.parent == Some(i)).then_some(j)).collect();
            let rest = sk.rest.bones[i];
            json!({"name":bone.name,"translation":rest.position.to_array(),"rotation":rest.rotation.to_array(),
            "scale":rest.scale.to_array(),"children":children})
        })
        .collect();
    let mut bytes = Vec::new();
    let mut accessors = Vec::new();
    let mut animations = Vec::new();
    for (index, name) in ["rest", "a", "b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
        let lifts = if index == 1 { forward_lifts } else { &[0.1][..] };
        let strides = lifts.len();
        let count = 4 * strides + 1;
        let input = accessors.len();
        accessors.push(json!({"bufferView":0,"byteOffset":bytes.len(),"componentType":5126,
            "type":"SCALAR","count":count,"min":[0],"max":[strides]}));
        bytes.extend((0..count).flat_map(|i| (0.25 * i as f32).to_le_bytes()));
        if let Some(yaw) = idle_yaw.filter(|_| index == 0) {
            let hips = sk.find("hips").unwrap();
            animations.push(json!({"name":name,
                "channels":[{"sampler":0,"target":{"node":hips,"path":"rotation"}}],
                "samplers":[{"input":input,"output":accessors.len(),"interpolation":"LINEAR"}]}));
            accessors.push(
                json!({"bufferView":0,"byteOffset":bytes.len(),"componentType":5126,"type":"VEC4","count":count}),
            );
            for angle in yaw {
                let rotation = Quat::from_axis_angle(Vec3::UP, angle.to_radians());
                bytes.extend(rotation.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
            continue;
        }
        let way = [Vec3::FORWARD, Vec3::LEFT, Vec3::BACK, Vec3::RIGHT][(index + 3) % 4];
        let reach = if index > 4 { 0.37 } else { 0.23 };
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for (side, foot) in rig.feet.unwrap().into_iter().enumerate() {
            let pos = sk.rest.bones[foot.ankle].position;
            channels.push(json!({"sampler":side,"target":{"node":foot.ankle,"path":"translation"}}));
            samplers.push(json!({"input":input,"output":accessors.len(),"interpolation":"LINEAR"}));
            accessors.push(
                json!({"bufferView":0,"byteOffset":bytes.len(),"componentType":5126,"type":"VEC3","count":count}),
            );
            for i in 0..count {
                // Run begins on the opposite leg. A blend needs the measured phase.
                let step = (i + side * 2 + if index > 4 { 2 } else { 0 }) % 4;
                let travel = way.by([reach, 0., -reach, 0.][step]);
                let lift = if step == 3 { Vec3::UP.by(lifts[i / 4]) } else { Vec3::ZERO };
                let at = if index == 0 { pos } else { pos + travel + lift };
                bytes.extend(at.to_array().into_iter().flat_map(f32::to_le_bytes));
            }
        }
        animations.push(json!({"name":name,"channels":channels,"samplers":samplers}));
    }
    let file = json!({"asset":{"version":"2.0"},"nodes":nodes,"animations":animations,
        "buffers":[{"byteLength":bytes.len(),"uri":"keys.bin"}],
        "bufferViews":[{"buffer":0,"byteLength":bytes.len()}],"accessors":accessors});
    read_gltf("rig.gltf", file.to_string().as_bytes(), |_| Some(bytes.clone())).unwrap().model
}

fn cook(recipe: &str, source: &Arc<Model>) -> Result<Vec<u8>> {
    make("motions/test.toml", recipe, |group| {
        assert_eq!(group, "all");
        Ok(source
            .animations
            .iter()
            .rev()
            .map(|a| Input::Model {
                name: "rig".into(),
                model: source.clone(),
                clip: a.name.clone(),
                blob: "one".into(),
            })
            .collect())
    })
    .map(|(bytes, _)| bytes)
}

#[test]
fn phases_follow_explicit_roles_and_the_mirror_keeps_the_path() {
    let model = Arc::new(loops());
    let bytes = cook(RECIPE, &model).unwrap();
    assert!(bytes == cook(RECIPE, &model).unwrap());
    let set = Motions::read("test", &bytes).unwrap();
    assert_eq!(set.clips.len(), 2 * (9 + 74));
    assert_eq!(set.clips[0].name, "rig#h");
    assert_eq!(set.clips[16].name, "rig#rest");
    let changes = &set.clips[18..];
    let rig = Rig::of(mannequin());
    let sk = &rig.skeleton;
    let feet = rig.feet.unwrap();
    let mut lifted = [false; 2];
    let mut planted = [0; 2];
    let frames = |i: usize| set.frames.iter().filter(move |f| f.clip as usize == i + 18).collect::<Vec<_>>();
    for i in (0..changes.len()).step_by(2) {
        let (a, b) = (frames(i), frames(i + 1));
        assert!(a.len() >= 33 && a.len() == b.len());
        assert_eq!(a.iter().filter(|f| f.last).count(), 32);
        assert!(changes[i].events.iter().any(|e| e.name == "footstep"));
        for (x, y) in a.iter().zip(b) {
            assert_eq!((x.index, x.root.x, x.root.z, x.yaw), (y.index, -y.root.x, y.root.z, -y.yaw));
            assert_eq!(x.planted, [y.planted[1], y.planted[0]]);
            let pose = rig.sample(&changes[i], x.index as f32 / HZ);
            for (k, foot) in feet.iter().enumerate() {
                let mut sole = f32::INFINITY;
                for joint in [foot.toe, foot.ankle] {
                    let at = pose.position(sk, joint);
                    let side = if k == 0 { -at.x } else { at.x };
                    assert!(side >= 0.06, "{} frame {} {at:?}", changes[i].name, x.index);
                    sole = sole.min(at.y - sk.rest.position(sk, joint).y);
                }
                assert!(sole >= -0.001, "{} frame {} floor {sole}", changes[i].name, x.index);
                lifted[k] |= sole > 0.05;
                if x.planted[k] && sole.abs() < 0.001 {
                    planted[k] += 1;
                }
            }
        }
    }
    assert_eq!(lifted, [true; 2]);
    assert!(planted.iter().all(|&n| n > changes.len()));
    let end = |kind: &str| {
        let i = changes.iter().position(|c| c.name.starts_with(kind)).unwrap();
        **frames(i).last().unwrap()
    };
    let diagonal = end("steer");
    assert_eq!(diagonal.yaw, 0.0);
    assert!(diagonal.root.x < -0.5 && diagonal.root.z < -0.5);
    let reverse = end("reverse-180");
    assert!((reverse.yaw.to_degrees() - 180.0).abs() < 0.01);
    let accel = frames(changes.iter().position(|c| c.name.starts_with("accel")).unwrap());
    let speed = |i: usize| space::length(accel[i + 1].root - accel[i].root) * HZ;
    assert!(speed(accel.len() - 2) > speed(0) + 0.05);
}

#[test]
fn names_must_be_distinct_and_already_selected() {
    let source = Arc::new(loops());
    for (bad, needle) in [
        (RECIPE.replace("rig#d", "rig#b"), "two roles"),
        (RECIPE.replace("rig#d", "rig#none"), "rig#none"),
        (RECIPE.replace("rig#d", "all"), "several clips"),
        (RECIPE.replace(", \"rig#h\"", ""), "list of 4"),
        (RECIPE.replace("rig#b", "rig#d").replace("rig#d\"]", "rig#b\"]"), "direction"),
    ] {
        let fault = cook(&bad, &source).unwrap_err();
        assert!(fault.cause.contains(needle) && !fault.fix.is_empty(), "{fault:?}");
        if needle != "direction" {
            assert!(fault.line > 0 && fault.file == "motions/test.toml", "{fault:?}");
        }
    }
}

#[test]
fn a_static_clip_cannot_fill_a_gait_slot() {
    let mut model = loops();
    model.animations[1].channels = model.animations[0].channels.clone();
    let fault = cook(RECIPE, &Arc::new(model)).unwrap_err();
    assert!(fault.cause.contains("`a`") && fault.fix.contains("moving"), "{fault:?}");
}

#[test]
fn turns_and_speeds_vary_only_the_moving_sources() {
    let mut model = loops();
    model.animations[8].events.push(Event { name: "bell".into(), time: 0.2 });
    let recipe = RECIPE.replace("mirror = true", "[loops]\nturns = [30]\nspeeds = [1.1]");
    let bytes = cook(&recipe, &Arc::new(model)).unwrap();
    let set = Motions::read("test", &bytes).unwrap();
    assert_eq!(set.clips.len(), 8 * 4 + 1 + 74);
    assert_eq!(set.clips[32].name, "rig#rest");
    assert!(set.clips[..4].iter().all(|c| c.events.iter().any(|e| e.name == "bell")));
    assert!(set.clips[33..].iter().all(|c| c.events.iter().all(|e| e.name == "footstep")));
    assert!(set.clips.iter().all(|c| !c.name.ends_with(" mirrored")));
    let speeds = |clip| {
        let frames: Vec<_> = set.frames.iter().filter(|f| f.clip == clip).collect();
        space::length(frames[21].root - frames[20].root) * HZ
    };
    // A lateral stride is shortened and quickened by the same factor.
    assert!((speeds(0) - 4.0 * 0.37).abs() < 0.001);
    assert!((speeds(1) - speeds(0) * 1.1).abs() < 0.001);
}

#[test]
fn an_alias_cannot_hide_a_different_model() {
    let model = Arc::new(loops());
    let fault = make("motions/test.toml", RECIPE, |_| {
        Ok(model
            .animations
            .iter()
            .map(|a| Input::Model {
                name: "rig".into(),
                model: model.clone(),
                clip: a.name.clone(),
                blob: if a.name == "c" { "two" } else { "one" }.into(),
            })
            .collect())
    })
    .unwrap_err();
    assert!(fault.cause.contains("rig#c") && fault.fix.contains("one model") && fault.line > 0, "{fault:?}");
}

#[test]
fn generated_changes_reserve_a_full_look_ahead_and_fit_the_remaining_rows() {
    let body = Body::new().unwrap();
    let change = changes().remove(0);
    let render = |seconds, remaining| {
        let family = || {
            std::array::from_fn(|_| Loop {
                clip: Clip::empty("step", seconds),
                gait: Gait { left: 0., run: 0., seconds, distance: 1., stride: 1. },
            })
        };
        let bank = Bank { idle: Clip::empty("rest", 1.0), walk: family(), run: family() };
        change.render(&body, &bank, remaining).map(|v| v.len())
    };
    assert!(render(0.15, LIMIT).unwrap_err().fix.contains("look ahead"));
    let n = render(1.0, LIMIT).unwrap();
    assert_eq!(render(1.0, n).unwrap(), n);
    assert!(render(1.0, n - 1).unwrap_err().cause.contains("60 minutes"));
}

#[test]
fn a_returning_root_cannot_supply_a_transition() {
    let mut model = loops();
    // Move the hip carrier out and back with the same closed keys as the foot.
    let rig = Rig::of(&model);
    let hips = rig.skeleton.find("hips").unwrap();
    let root = rig.skeleton.bones[hips].parent.unwrap_or(hips);
    model.animations[8].channels[0].node = root as u32;
    let fault = cook(RECIPE, &Arc::new(model)).unwrap_err();
    assert!(fault.cause.contains("`h` travels") && fault.fix.contains("in-place"), "{fault:?}");
}

#[test]
fn a_single_entry_can_name_a_role_and_unrelated_clips_keep_their_turns() {
    let mut model = loops();
    let mut extra = model.animations[0].clone();
    extra.name = "pause".into();
    model.animations.push(extra);
    let model = Arc::new(model);
    let recipe = RECIPE
        .replace("from = [\"all\"]", "from = [\"still\", \"others\"]")
        .replace("rig#rest", "still")
        .replace("mirror = true", "[loops]\nturns = [30]");
    let mut calls = Vec::new();
    let (bytes, _) = make("motions/test.toml", &recipe, |group| {
        calls.push(group.to_owned());
        Ok(model
            .animations
            .iter()
            .filter(|a| (group == "still") == (a.name == "rest"))
            .map(|a| Input::Model {
                name: "rig".into(),
                model: model.clone(),
                clip: a.name.clone(),
                blob: "one".into(),
            })
            .collect())
    })
    .unwrap();
    assert_eq!(calls, ["still", "others"]);
    let set = Motions::read("test", &bytes).unwrap();
    assert_eq!(set.clips[0].name, "rig#rest");
    assert_eq!(set.clips[17].name, "rig#pause");
    assert_eq!(set.clips[18].name, "rig#pause turn +30");
    assert_eq!(set.clips.len(), 1 + 8 * 2 + 2 + 74);
}

#[test]
fn a_transition_gait_needs_one_stride_per_loop() {
    let model = Arc::new(loops_with(&[0.1, 0.1], None));
    let rig = Rig::of(&model);
    let clip = rig.clip("a").unwrap();
    assert_eq!(clip.length, 2.0);
    assert_eq!(rig.steps(clip).map(|s| s.len()), [2, 2]);
    let fault = cook(RECIPE, &model).map(|_| ()).unwrap_err();
    assert_eq!(fault.file, "rig");
    assert!(fault.cause.contains("`a`") && fault.cause.contains("2 left and 2 right"), "{fault:?}");
    assert!(fault.fix.contains("one stride"), "{fault:?}");
}

#[test]
fn a_transition_checks_hip_heading_even_without_translation_keys() {
    let model = Arc::new(loops_with(&[0.1], Some([0., 15., 30., 45., 60.])));
    let rig = Rig::of(&model);
    assert!(rig.clip("rest").unwrap().carrier(&rig.skeleton).is_none());
    let fault = cook(RECIPE, &model).map(|_| ()).unwrap_err();
    assert_eq!(fault.file, "rig");
    assert!(fault.cause.contains("`rest`") && fault.fix.contains("heading"), "{fault:?}");
}

#[test]
fn the_idle_cannot_face_away_from_the_gaits() {
    let model = Arc::new(loops_with(&[0.1], Some([179., 188., 205., 188., -179.])));
    let fault = cook(RECIPE, &model).map(|_| ()).unwrap_err();
    assert!(fault.cause.contains("`rest`") && fault.fix.contains("facing"), "{fault:?}");
}

#[test]
fn ordinary_sources_can_still_turn_or_span_several_strides() {
    let model = Arc::new(loops_with(&[0.1, 0.1], Some([0., 15., 30., 45., 60.])));
    let bytes = cook("from = [\"all\"]\n[loops]", &model).unwrap();
    let set = Motions::read("test", &bytes).unwrap();
    assert_eq!(set.clips.len(), 9);
    assert_eq!(set.clips[7].name, "rig#a");
    assert_eq!(set.clips[8].name, "rig#rest");
}

#[test]
fn a_low_second_step_still_counts_as_another_stride() {
    let model = Arc::new(loops_with(&[0.1, 0.03], None));
    let rig = Rig::of(&model);
    // The second lift is too small to trigger the height detector alone.
    assert_eq!(rig.steps(rig.clip("a").unwrap()).map(|s| s.len()), [1, 1]);
    let fault = cook(RECIPE, &model).map(|_| ()).unwrap_err();
    assert!(fault.cause.contains("`a`") && fault.fix.contains("one stride"), "{fault:?}");
}

#[test]
fn a_single_low_step_keeps_its_cadence() {
    let model = Arc::new(loops_with(&[0.003], None));
    let set = Motions::read("test", &cook(RECIPE, &model).unwrap()).unwrap();
    let forward = set.clips.iter().find(|clip| clip.name == "rig#a").unwrap();
    assert_eq!(forward.length, 4.0 + 32.0 / HZ);
}

#[test]
fn a_closed_parent_cannot_hide_hip_displacement() {
    let body = Body::new().unwrap();
    let mut source = Rig::of(mannequin());
    let root = source.skeleton.bones[body.hips].parent.unwrap();
    let y = source.skeleton.rest.bones[body.hips].position.y;
    let mut clip = Clip::empty("shift", 1.);
    clip.push(
        vec![0., 0.5, 1.],
        root,
        Path::Translation,
        Interpolation::Linear,
        &[0., 0., 0., 0., 0.01, 0., 0., 0., 0.],
        3,
    );
    clip.push(vec![0., 1.], body.hips, Path::Translation, Interpolation::Linear, &[0., y, 0., 0.2, y, 0.], 3);
    assert_eq!(clip.carrier(&source.skeleton), Some(root));
    assert!(clip.travel(&source.skeleton).is_still());
    source.add_clip(clip);
    let fault = body.in_place(&source, "shift").unwrap_err();
    assert!(fault.cause.contains("`shift`") && fault.fix.contains("hip"), "{fault:?}");
}

fn turned_loops(yaw: [f64; 5]) -> Motions {
    let mut model = loops_with(&[0.1], Some(yaw));
    let turn = model.animations[0].channels[0];
    for clip in &mut model.animations[1..] {
        clip.channels.push(turn);
    }
    // All roles now face the opposite way, including the feet pushing on the floor.
    let recipe = RECIPE
        .replace("\"rig#a\", \"rig#b\", \"rig#c\", \"rig#d\"", "\"rig#c\", \"rig#d\", \"rig#a\", \"rig#b\"")
        .replace("\"rig#e\", \"rig#f\", \"rig#g\", \"rig#h\"", "\"rig#g\", \"rig#h\", \"rig#e\", \"rig#f\"");
    Motions::read("test", &cook(&recipe, &Arc::new(model)).unwrap()).unwrap()
}

#[test]
fn compatible_headings_stay_continuous_across_the_yaw_seam() {
    let set = turned_loops([179., 181., 180., 181., -179.]);
    let rig = Rig::of(mannequin());
    let hips = rig.skeleton.find("hips");
    for frame in &set.frames {
        let clip = &set.clips[frame.clip as usize];
        let pose = rig.sample(clip, frame.index as f32 / HZ);
        let facing = space::turn(pose.heading(&rig.skeleton, hips), Vec3::FORWARD);
        assert!(facing.z > 0.999, "{} frame {} {facing:?}", clip.name, frame.index);
    }
}

#[test]
fn flattening_keeps_the_ankle_continuous_across_the_yaw_seam() {
    let set = turned_loops([179., 181., 180., 189., -179.]);
    let rig = Rig::of(mannequin());
    // Check the cooked ankles after foot placement and the leg solve, including
    // the swing across the direction opposite the flat foot in the rest pose.
    let mut previous = [Quat::IDENTITY; 2];
    for frame in &set.frames {
        let clip = &set.clips[frame.clip as usize];
        let pose = rig.sample(clip, frame.index as f32 / HZ);
        for (i, foot) in rig.feet.unwrap().into_iter().enumerate() {
            let now = pose.heading(&rig.skeleton, Some(foot.ankle));
            if frame.index > 0 {
                let change = previous[i].angle_to(now).to_degrees();
                assert!(change < 10.0, "{} frame {} ankle {i} turned {change} degrees", clip.name, frame.index);
            }
            previous[i] = now;
        }
    }
}

#[test]
fn opposing_parent_and_child_rotations_are_checked_between_the_ends() {
    let body = Body::new().unwrap();
    let mut source = Rig::of(mannequin());
    let root = source.skeleton.bones[body.hips].parent.unwrap();
    let mut clip = Clip::empty("twist", 1.);
    for (bone, sign) in [(root, 1.), (body.hips, -1.)] {
        let rotations: Vec<_> =
            [0., 2.0 * sign, 0.].into_iter().flat_map(|a| Quat::from_axis_angle(Vec3::UP, a).to_array()).collect();
        clip.push(vec![0., 0.5, 1.], bone, Path::Rotation, Interpolation::Linear, &rotations, 4);
    }
    source.add_clip(clip);
    let clip = body.in_place(&source, "twist").unwrap();
    let fault = body.check_cycle(&clip, &clip, None).unwrap_err();
    assert!(fault.cause.contains("`twist`") && fault.fix.contains("facing"), "{fault:?}");
}

#[test]
fn another_bone_cannot_reverse_its_blend_halfway_through_a_loop() {
    let mut model = loops_with(&[0.1], Some([179., 188., 205., 188., -179.]));
    let spine = Rig::of(&model).skeleton.find("spine").unwrap();
    model.animations[0].channels[0].node = spine as u32;
    let fault = cook(RECIPE, &Arc::new(model)).map(|_| ()).unwrap_err();
    assert!(fault.cause.contains("spine") && !fault.fix.is_empty(), "{fault:?}");
}

#[test]
fn two_feet_landing_together_are_not_an_alternating_gait() {
    let mut model = loops();
    // Start the right foot on the same phase as the left, with a longer reach.
    model.animations[1].channels[1] = model.animations[5].channels[1];
    let rig = Rig::of(&model);
    let [left, right] = rig.steps(rig.clip("a").unwrap());
    assert_eq!(left.len(), 1);
    assert_eq!(left, right);
    let fault = cook(RECIPE, &Arc::new(model)).map(|_| ()).unwrap_err();
    assert!(fault.cause.contains("`a`") && fault.fix.contains("alternat"), "{fault:?}");
}

#[test]
fn a_returning_pelvis_cannot_hide_a_joint_seam() {
    let body = Body::new().unwrap();
    let mut source = Rig::of(mannequin());
    let spine = source.skeleton.find("spine").unwrap();
    let mut clip = Clip::empty("lean", 1.);
    let keys: Vec<_> =
        [Quat::IDENTITY, Quat::from_axis_angle(Vec3::RIGHT, 0.4)].into_iter().flat_map(Quat::to_array).collect();
    clip.push(vec![0., 1.], spine, Path::Rotation, Interpolation::Linear, &keys, 4);
    source.add_clip(clip);
    let fault = body.in_place(&source, "lean").unwrap_err();
    assert!(fault.cause.contains("spine") && fault.cause.contains("lean") && !fault.fix.is_empty());
}

#[test]
fn a_blend_between_two_gaits_checks_both_joint_arcs() {
    let body = Body::new().unwrap();
    let spine = body.rig.skeleton.find("spine").unwrap();
    let family = |angle| {
        std::array::from_fn(|_| {
            let mut clip = Clip::empty("step", 1.0);
            let key = Quat::from_axis_angle(Vec3::UP, angle).to_array();
            clip.push(vec![0.], spine, Path::Rotation, Interpolation::Linear, &key, 4);
            Loop { clip, gait: Gait { left: 0., run: 0., seconds: 1., distance: 1., stride: 1. } }
        })
    };
    let bank = Bank { idle: Clip::empty("rest", 1.), walk: family(1.8), run: family(-1.8) };
    let blends = Blends::new(&body, &bank.idle, "mix");
    bank.pose(&blends, Motion::default(), 0., 0., 1.).unwrap();
    let fault = bank.pose(&blends, Motion { direction: 0., run: 0.5 }, 0., 0., 1.).unwrap_err();
    assert!(fault.cause.contains("spine") && !fault.fix.is_empty());
}

#[test]
fn stroke_count_ignores_small_reversals_regardless_of_scale_and_start_phase() {
    for scale in [0.1, 1.0, 2.0] {
        for (path, expected) in [([0., 0.5, 0.47, 0.56, 0., -0.4, 0.], 1), ([0., 0.5, 0., -0.4, 0., 0.15, -0.15], 2)] {
            let mut samples = path.map(|v| v * scale);
            for _ in 0..samples.len() {
                assert_eq!(cycles(&samples), expected, "{samples:?}");
                samples.rotate_left(1);
            }
        }
    }
}

#[test]
fn feet_stay_on_their_own_side_of_the_pelvis() {
    let rig = Rig::of(mannequin());
    let sk = &rig.skeleton;
    let legs = rig.feet.unwrap().map(|foot| {
        let knee = sk.bones[foot.ankle].parent.unwrap();
        [sk.bones[knee].parent.unwrap(), knee, foot.ankle, foot.toe]
    });
    for swing in [181., 189.] {
        let set = turned_loops([179., 181., 180., swing, -179.]);
        for frame in &set.frames {
            let clip = &set.clips[frame.clip as usize];
            let pose = rig.sample(clip, frame.index as f32 / HZ);
            let [left, right] = legs.map(|leg| leg.map(|joint| pose.position(sk, joint)));
            // Use the actual line between the hip sockets after solving both legs.
            // In these clips the figure's right points towards negative model X.
            let side = (right[0] - left[0]).normalized();
            for j in 1..4 {
                let width = space::dot(right[j] - left[j], side);
                assert!(width > 0.10, "{} frame {} joint {j} width {width}", clip.name, frame.index);
            }
        }
    }
}
