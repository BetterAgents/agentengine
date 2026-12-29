//! Resolve names once, when a graph meets a model. Posing a face needs only a few indexed weights.
use super::{Rules, SHAPES};
use crate::skeleton::plain;
use crate::{Pose, Rig, space};
use agentengine_core::{Fault, Quat, Vec3, closest};
use std::collections::BTreeMap;

// ARKit, grouped by which part of the expression a blink, a look or speech replaces.
const LIDS: [&str; 6] =
    ["eyeBlinkLeft", "eyeBlinkRight", "eyeWideLeft", "eyeWideRight", "eyeSquintLeft", "eyeSquintRight"];
// One pair for each direction, right, left, up and down, as seen by the figure.
const LOOK: [[&str; 2]; 4] = [
    ["eyeLookInLeft", "eyeLookOutRight"],
    ["eyeLookOutLeft", "eyeLookInRight"],
    ["eyeLookUpLeft", "eyeLookUpRight"],
    ["eyeLookDownLeft", "eyeLookDownRight"],
];
const UPPER: [&str; 10] = [
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "noseSneerLeft",
    "noseSneerRight",
];
const LIPS: [&str; 28] = [
    "jawOpen",
    "jawForward",
    "jawLeft",
    "jawRight",
    "mouthClose",
    "mouthFunnel",
    "mouthPucker",
    "mouthLeft",
    "mouthRight",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "tongueOut",
];
const JAW: usize = LIDS.len() + 2 * LOOK.len() + UPPER.len();
const FIRST: usize = JAW + LIPS.len();
const COUNT: usize = FIRST + SHAPES.len();

fn names() -> impl Iterator<Item = &'static str> {
    LIDS.into_iter().chain(LOOK.into_iter().flatten()).chain(UPPER).chain(LIPS).chain(SHAPES)
}

/// Namespaces, mesh names and common prefixes such as `viseme_` may stand before the control.
/// Only split at a boundary: a final "e" in an unrelated word must never turn into the vowel E.
fn index(name: &str) -> Option<usize> {
    let find = |s: &str| names().position(|n| n.eq_ignore_ascii_case(s));
    let key = plain(name);
    find(&key).or_else(|| key.strip_prefix("viseme").and_then(find)).or_else(|| {
        name.rmatch_indices(['_', '.', '-', '/', ' ']).take(6).find_map(|(i, _)| find(&plain(&name[i + 1..])))
    })
}

pub(crate) fn key(name: &str) -> String {
    index(name).and_then(|i| names().nth(i)).map_or_else(|| plain(name), str::to_owned)
}

/// In SHAPES order. Each entry also works with just the jaw. PP and silence close it.
const SPEECH: [(f32, &[(&str, f32)]); 15] = [
    (0., &[]),
    (0., &[("mouthClose", 1.), ("mouthPressLeft", 0.9), ("mouthPressRight", 0.9)]),
    (0.08, &[("mouthRollLower", 0.85), ("mouthUpperUpLeft", 0.4), ("mouthUpperUpRight", 0.4)]),
    (0.22, &[("tongueOut", 0.65)]),
    (0.25, &[("tongueOut", 0.18), ("mouthStretchLeft", 0.2), ("mouthStretchRight", 0.2)]),
    (0.42, &[("mouthLowerDownLeft", 0.25), ("mouthLowerDownRight", 0.25)]),
    (0.19, &[("mouthFunnel", 0.6), ("mouthPucker", 0.22)]),
    (0.09, &[("mouthStretchLeft", 0.65), ("mouthStretchRight", 0.65)]),
    (0.14, &[("mouthClose", 0.15), ("tongueOut", 0.08)]),
    (0.34, &[("mouthPucker", 0.32), ("mouthFunnel", 0.32)]),
    (1., &[("mouthLowerDownLeft", 0.4), ("mouthLowerDownRight", 0.4)]),
    (0.57, &[("mouthStretchLeft", 0.8), ("mouthStretchRight", 0.8)]),
    (0.3, &[("mouthSmileLeft", 0.5), ("mouthSmileRight", 0.5)]),
    (0.68, &[("mouthFunnel", 0.95)]),
    (0.26, &[("mouthPucker", 0.9), ("mouthFunnel", 0.35)]),
];

type Expression = Vec<(usize, f32)>;

#[derive(Debug)]
enum Output {
    Shape(usize),
    Bone(usize, Quat),
}

#[derive(Debug)]
pub(crate) struct Controls {
    outputs: Vec<(usize, Output)>,
    moods: BTreeMap<String, Expression>,
    mouths: [Expression; SHAPES.len()],
    gaze: [bool; 4],
}

fn control(name: &str, faults: &mut Vec<Fault>) -> Option<usize> {
    let found = index(name);
    if found.is_none() {
        faults.push(Fault::new(format!("unknown face control `{name}`")).fix(closest(name, names())));
    }
    found
}

impl Controls {
    pub(crate) fn new(rules: &Rules, rig: &Rig, faults: &mut Vec<Fault>) -> Self {
        let mut outputs = Vec::new();
        let mut assigned = [false; COUNT];
        for (name, shape) in &rules.shapes {
            let Some(i) = control(name, faults) else { continue };
            assigned[i] = true;
            let wanted = key(shape);
            let before = outputs.len();
            for (target, found) in rig.morphs.iter().enumerate() {
                if key(found) == wanted {
                    outputs.push((i, Output::Shape(target)));
                }
            }
            if before == outputs.len() {
                let fix = closest(shape, rig.morphs.iter().map(String::as_str));
                let fix = if fix.is_empty() { "bind a bone in [face.bones] or add a morph target".into() } else { fix };
                faults
                    .push(Fault::new(format!("face control `{name}` names a missing morph target `{shape}`")).fix(fix));
            }
        }
        for (target, name) in rig.morphs.iter().enumerate() {
            if let Some(i) = index(name).filter(|i| !assigned[*i]) {
                outputs.push((i, Output::Shape(target)));
            }
        }
        for (name, turn) in &rules.bones {
            let Some(i) = control(name, faults) else { continue };
            if !turn.turn.iter().all(|v| v.is_finite()) {
                faults.push(Fault::new(format!("non-finite turn for `{name}`")).fix("give three angles in degrees"));
                continue;
            }
            if let Some(bone) = rig.skeleton.find(&turn.bone) {
                let rotation = Quat::from_euler(Vec3::from(turn.turn.map(f32::to_radians)));
                outputs.push((i, Output::Bone(bone, rotation)));
            } else {
                let fix = rig.skeleton.advice(&turn.bone);
                let fix = if fix.is_empty() { "add a bone or use [face.shapes]".into() } else { fix };
                faults.push(Fault::new(format!("face control `{name}` names a missing bone `{}`", turn.bone)).fix(fix));
            }
        }
        let mut bound = [false; COUNT];
        for &(i, _) in &outputs {
            bound[i] = true;
        }
        let mouths = std::array::from_fn(|i| {
            if bound[FIRST + i] {
                return vec![(FIRST + i, 1.)];
            }
            let (jaw, more) = SPEECH[i];
            let mut movement = Vec::new();
            if bound[JAW] {
                movement.push((JAW, jaw));
            }
            for &(name, value) in more {
                if let Some(j) = index(name).filter(|j| bound[*j]) {
                    movement.push((j, value));
                }
            }
            movement
        });
        let mut moods = BTreeMap::new();
        for (mood, settings) in &rules.moods {
            let mut expression = Vec::new();
            for (name, &weight) in settings {
                let Some(i) = control(name, faults) else { continue };
                if !(0.0..=1.0).contains(&weight) {
                    faults.push(
                        Fault::new(format!("mood `{mood}` gives `{name}` weight {weight}"))
                            .fix("set its weight between 0 and 1"),
                    );
                } else if i >= FIRST && !mouths[i - FIRST].is_empty() {
                    expression.extend(mouths[i - FIRST].iter().map(|(j, w)| (*j, weight * w)));
                } else if bound[i] {
                    expression.push((i, weight));
                } else {
                    faults.push(
                        Fault::new(format!("mood `{mood}` uses `{name}`, which moves nothing on this model"))
                            .fix(format!("map `{name}` in [face.shapes] or [face.bones]")),
                    );
                }
            }
            moods.insert(mood.clone(), expression);
        }
        let gaze = std::array::from_fn(|i| {
            let first = LIDS.len() + i * 2;
            bound[first] || bound[first + 1]
        });
        Self { outputs, moods, mouths, gaze }
    }

    pub(super) fn count(&self) -> (usize, usize) {
        (self.outputs.len(), self.mouths.iter().filter(|entry| !entry.is_empty()).count())
    }

    pub(super) fn eyes(&self, request: Vec3) -> Vec3 {
        let [right, left, up, down] = self.gaze;
        let x = if request.x > 0. { right } else { left };
        let y = if request.y > 0. { up } else { down };
        Vec3::new(if x { request.x } else { 0. }, if y { request.y } else { 0. }, 0.)
    }

    pub(super) fn apply(
        &self,
        face: &super::Face,
        look: Option<[f32; 2]>,
        blink: bool,
        mouth: Option<(u8, f32)>,
        pose: &mut Pose,
    ) {
        let mut weights = [0.; COUNT];
        if let Some(mood) = self.moods.get(&face.mood) {
            for &(i, w) in mood {
                weights[i] += face.strength.clamp(0., 1.) * w;
            }
        }
        if let Some([x, y]) = look {
            for (direction, weight) in [x, -x, y, -y].into_iter().enumerate() {
                let first = LIDS.len() + 2 * direction;
                weights[first..first + 2].fill(weight.max(0.));
            }
        }
        if blink {
            weights[..LIDS.len()].fill(0.);
            weights[..2].fill(1.);
        }
        if let Some((shape, strength)) = mouth
            && let Some(settings) = self.mouths.get(usize::from(shape))
        {
            weights[JAW..].fill(0.);
            for &(i, weight) in settings {
                weights[i] = weight * strength;
            }
        }
        for &(i, ref output) in &self.outputs {
            let weight = weights[i].clamp(0., 1.);
            if weight > 0. {
                match *output {
                    Output::Shape(j) => {
                        if let Some(value) = pose.morphs.get_mut(j) {
                            *value = (*value + weight).min(1.);
                        }
                    }
                    Output::Bone(bone, turn) => {
                        let rotation = &mut pose.bones[bone].rotation;
                        *rotation = space::unit(*rotation * space::between(Quat::IDENTITY, turn, weight));
                    }
                }
            }
        }
    }
}

#[test]
fn all_controls_have_distinct_names_and_ignore_a_mesh_prefix() {
    assert_eq!((FIRST, COUNT), (52, 67));
    for (i, name) in names().enumerate() {
        assert_eq!(index(&format!("mesh.{}", name.to_uppercase())), Some(i), "{name}");
    }
    assert_eq!(index("face|eye_Blink_Left"), Some(0));
    assert_eq!(index("visemeaa"), index("aa"));
    assert_eq!(index("crease"), None);
}
