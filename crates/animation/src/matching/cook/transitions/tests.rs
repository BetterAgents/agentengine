use super::*;
use crate::matching::{
    Motions,
    cook::{Input, make},
};
use crate::{Rig, mannequin};
use agentengine_assets::{Event, Model, read_gltf};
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
    let mut bytes: Vec<_> = [0f32, 0.25, 0.5, 0.75, 1.0].into_iter().flat_map(f32::to_le_bytes).collect();
    let mut accessors =
        vec![json!({"bufferView":0,"componentType":5126,"type":"SCALAR","count":5,"min":[0],"max":[1]})];
    let mut animations = Vec::new();
    for (index, name) in ["rest", "a", "b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
        let way = [Vec3::FORWARD, Vec3::LEFT, Vec3::BACK, Vec3::RIGHT][(index + 3) % 4];
        let reach = if index > 4 { 0.37 } else { 0.23 };
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        for (side, foot) in rig.feet.unwrap().into_iter().enumerate() {
            let pos = sk.rest.bones[foot.ankle].position;
            channels.push(json!({"sampler":side,"target":{"node":foot.ankle,"path":"translation"}}));
            samplers.push(json!({"input":0,"output":accessors.len(),"interpolation":"LINEAR"}));
            accessors
                .push(json!({"bufferView":0,"byteOffset":bytes.len(),"componentType":5126,"type":"VEC3","count":5}));
            for i in 0..5 {
                // Run begins on the opposite leg. A blend needs the measured phase.
                let step = (i + side * 2 + if index > 4 { 2 } else { 0 }) % 4;
                let travel = way.by([reach, 0., -reach, 0.][step]);
                let lift = if step == 3 { Vec3::UP.by(0.1) } else { Vec3::ZERO };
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
