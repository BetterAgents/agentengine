//! BVH in centimetres. Read the hierarchy once, then consume one exact row per sample.
use super::{HZ, LIMIT, too_long};
use crate::{Clip, Rig, retarget, rig::side, skeleton::plain, space};
use agentengine_assets::{Interpolation, Model, Node, Path};
use agentengine_core::{Fault, Quat, Result, Transform3D, Vec3, closest};

const CHANNELS: [&str; 6] = ["Xposition", "Yposition", "Zposition", "Xrotation", "Yrotation", "Zrotation"];

struct Text<'a> {
    rest: &'a str,
    line: u32,
}

impl<'a> Text<'a> {
    fn bad(&self, why: impl Into<String>) -> Fault {
        Fault::new(why).at("", self.line).fix("check the BVH hierarchy, channel order and frame rows")
    }

    fn word(&mut self) -> Result<&'a str> {
        let rest = self.rest.trim_start();
        self.line += self.rest[..self.rest.len() - rest.len()].bytes().filter(|&b| b == b'\n').count() as u32;
        if rest.is_empty() {
            return Err(self.bad("unexpected end of BVH"));
        }
        let n = rest.find(|c: char| c.is_whitespace() || matches!(c, '{' | '}')).unwrap_or(rest.len()).max(1);
        let (word, rest) = rest.split_at(n);
        self.rest = rest;
        if word.len() > 256 {
            return Err(self.bad("a BVH word exceeds 256 bytes").fix("use shorter joint names and ordinary numbers"));
        }
        Ok(word)
    }

    fn expect(&mut self, wanted: &str) -> Result<()> {
        let word = self.word()?;
        if word != wanted {
            return Err(self.bad(format!("expected `{wanted}`, found `{word}`")).fix(format!("write `{wanted}`")));
        }
        Ok(())
    }

    fn count(&mut self) -> Result<usize> {
        let word = self.word()?;
        word.parse().map_err(|_| self.bad(format!("invalid count `{word}`")).fix("give a whole number"))
    }

    fn number(&mut self) -> Result<f32> {
        let word = self.word()?;
        number(word).ok_or_else(|| self.bad(format!("invalid BVH number `{word}`")).fix("write a finite number"))
    }

    fn offset(&mut self) -> Result<Vec3> {
        self.expect("OFFSET")?;
        Ok(Vec3::new(self.number()?, self.number()?, self.number()?) * 0.01)
    }

    fn joint(&mut self, joints: &mut Vec<Joint>, parent: Option<u32>, depth: usize) -> Result<()> {
        if depth >= 64 || joints.len() >= 256 {
            return Err(self.bad("the BVH skeleton is too large").fix("export at most 256 joints and 64 levels"));
        }
        let name = self.word()?;
        if joints.iter().any(|j| j.node.name == name) {
            return Err(self.bad(format!("two BVH joints are called `{name}`")).fix("give each joint its own name"));
        }
        self.expect("{")?;
        let transform = Transform3D { origin: self.offset()?, ..Transform3D::IDENTITY };
        self.expect("CHANNELS")?;
        let count = self.count()?;
        if count > 6 {
            return Err(self
                .bad("more than six channels on one joint")
                .fix("give each axis at most one position and one rotation"));
        }
        let mut channels = Vec::new();
        for _ in 0..count {
            let word = self.word()?;
            let Some(c) = CHANNELS.iter().position(|&known| known == word) else {
                return Err(self.bad(format!("unknown BVH channel `{word}`")).fix(closest(word, CHANNELS.into_iter())));
            };
            if channels.contains(&c) {
                return Err(self.bad(format!("two `{word}` channels on `{name}`")).fix("give each channel only once"));
            }
            channels.push(c);
        }
        let index = joints.len() as u32;
        let node = Node { name: name.into(), parent, transform, id: None, visible: true, mesh: None };
        joints.push(Joint { node, channels, positions: Vec::new(), rotations: Vec::new() });
        loop {
            match self.word()? {
                "JOINT" => self.joint(joints, Some(index), depth + 1)?,
                "End" => {
                    self.expect("Site")?;
                    self.expect("{")?;
                    self.offset()?;
                    self.expect("}")?;
                }
                "}" => return Ok(()),
                word => {
                    return Err(self
                        .bad(format!("expected JOINT, End Site or }}, found `{word}`"))
                        .fix(closest(word, ["JOINT", "End", "}"].into_iter())));
                }
            }
        }
    }
}

fn number(word: &str) -> Option<f32> {
    word.parse::<f32>().ok().filter(|x| x.abs() <= 1.0e7)
}

struct Joint {
    node: Node,
    channels: Vec<usize>,
    positions: Vec<f32>,
    rotations: Vec<f32>,
}

impl Joint {
    fn frame(&mut self, row: &mut std::str::SplitWhitespace<'_>, line: &Text<'_>) -> Result<()> {
        let mut position = self.node.transform.origin;
        let mut turn = Quat::IDENTITY;
        for &channel in &self.channels {
            let word =
                row.next().ok_or_else(|| line.bad(format!("missing {} of `{}`", CHANNELS[channel], self.node.name)))?;
            let value = number(word).ok_or_else(|| {
                line.bad(format!("invalid {} of `{}`", CHANNELS[channel], self.node.name))
                    .fix("give a finite position in centimetres or a rotation in degrees")
            })?;
            if channel < 3 {
                position[channel] += value * 0.01;
            } else {
                let axis = [Vec3::RIGHT, Vec3::UP, Vec3::BACK][channel - 3];
                turn *= Quat::from_axis_angle(axis, f64::from(value).to_radians());
            }
        }
        if self.channels.iter().any(|&c| c < 3) {
            self.positions.extend(position.to_array());
        }
        if self.channels.iter().any(|&c| c >= 3) {
            self.rotations.extend(space::unit(turn).to_array());
        }
        Ok(())
    }
}

/// In some BVH exports the joints are named after the hinge, not the bone below it.
fn aliases(nodes: &mut [Node]) {
    for i in 0..nodes.len() {
        let Some(side) = side(&nodes[i].name) else { continue };
        let part = plain(&nodes[i].name).replace("left", "").replace("right", "");
        let role = match part.as_str() {
            "hip" => "thigh",
            "knee" => "shin",
            "elbow" => "forearm",
            "shoulder" if nodes[i].parent.is_some_and(|p| plain(&nodes[p as usize].name).contains("collar")) => {
                "upper_arm"
            }
            _ => continue,
        };
        nodes[i].name = format!("{role}.{}", ["l", "r"][side]);
    }
}

pub(super) fn read(text: &str, hip_height: f32) -> Result<Rig> {
    let mut file = Text { rest: text.trim_start_matches('\u{feff}'), line: 1 };
    file.expect("HIERARCHY")?;
    file.expect("ROOT")?;
    let mut joints = Vec::new();
    file.joint(&mut joints, None, 0)?;
    file.expect("MOTION")?;
    file.expect("Frames:")?;
    let frames = file.count()?;
    if !(2..=864_000).contains(&frames) || frames * joints.len() > 10_000_000 {
        return Err(file
            .bad("too few or too many BVH frames")
            .fix("use 2 to 864000 frames, at most ten million joint samples per recording"));
    }
    file.expect("Frame")?;
    file.expect("Time:")?;
    let step = file.number()?;
    if step <= 0.0 {
        return Err(file.bad("invalid BVH frame time").fix("give a positive number of seconds per sample"));
    }
    let duration = (frames - 1) as f32 * step;
    if duration * HZ >= LIMIT as f32 {
        return Err(too_long().at("", file.line));
    }
    let mut seen = 0;
    for line in file.rest.lines() {
        let mut row = line.split_whitespace();
        if !line.trim().is_empty() {
            if seen >= frames {
                return Err(file.bad("extra BVH frames").fix("match the Frames count to the number of rows"));
            }
            for joint in &mut joints {
                joint.frame(&mut row, &file)?;
            }
            if row.next().is_some() {
                return Err(file.bad("extra numbers in a BVH row").fix("write one value per declared channel"));
            }
            seen += 1;
        }
        file.line += 1;
    }
    if seen != frames {
        return Err(file
            .bad(format!("found {seen} BVH frames, expected {frames}"))
            .fix("export the complete recording"));
    }
    let times: Vec<_> = (0..frames).map(|i| i as f32 * step).collect();
    let mut clip = Clip::empty("recording", duration);
    let mut model = Model::default();
    for (i, joint) in joints.into_iter().enumerate() {
        if !joint.positions.is_empty() {
            clip.push(times.clone(), i, Path::Translation, Interpolation::Linear, &joint.positions, 3);
        }
        if !joint.rotations.is_empty() {
            clip.push(times.clone(), i, Path::Rotation, Interpolation::Linear, &joint.rotations, 4);
        }
        model.nodes.push(joint.node);
    }
    aliases(&mut model.nodes);
    let mut source = Rig::of(&model);
    // A zero-offset pelvis stores its height in the rows, with or without a
    // ground root. Using the target's rest height gives a scale of one so we
    // keep those centimetres, even if the first frame is a crouch.
    if let Some(hips) = retarget::part(&source.skeleton, "hips", None)
        && source.skeleton.rest.position(&source.skeleton, hips).y == 0.0
    {
        std::sync::Arc::make_mut(&mut source.skeleton).rest.bones[hips].position.y = hip_height;
    }
    source.add_clip(clip);
    Ok(source)
}

#[test]
fn a_moving_ground_root_keeps_the_distance_and_the_pelvis_height() {
    use std::fmt::Write;
    let body = super::Body::new().unwrap();
    let skeleton = &body.rig.skeleton;
    let height = skeleton.rest.position(skeleton, body.hips).y;
    let mut legs = String::new();
    for (side, x) in [("Left", -10), ("Right", 10)] {
        writeln!(
            legs,
            "JOINT {side}Hip {{ OFFSET {x} 0 0 CHANNELS 0
JOINT {side}Knee {{ OFFSET 0 -40 0 CHANNELS 0
JOINT {side}Ankle {{ OFFSET 0 -40 0 CHANNELS 0 }} }} }}"
        )
        .unwrap();
    }
    let sample = |header: &str, values: &str, rest: f32| {
        let mut text = format!("HIERARCHY\n{header}\nMOTION\nFrames: 61\nFrame Time: 0.03333333333333\n");
        for i in 0..61 {
            writeln!(text, "0 0 {}{values}", -160. * i as f32 / HZ).unwrap();
        }
        let source = read(&text, height).unwrap();
        let hips = retarget::part(&source.skeleton, "hips", None).unwrap();
        assert!((source.skeleton.rest.position(&source.skeleton, hips).y - rest).abs() < 1e-5);
        // Before it is brought to the floor, as these straight legs would go through it.
        let (mut clips, scale) = retarget::clips_with_scale(&source, &body.rig, true).unwrap();
        let take = super::Body::recorded(clips.remove(0), scale);
        body.sample(&take, take.variants[0], LIMIT).unwrap()
    };
    // Hips can carry the path too. A dummy ground root must not change the pose.
    let direct = format!("ROOT Hips {{ OFFSET 0 0 0 CHANNELS 4 Xposition Zrotation Zposition Yposition\n{legs}}}");
    let flat = sample(&direct, " 90", height);
    for (offset, channels, values) in
        [(90, "0", ""), (90, "1 Xrotation", " 0"), (0, "1 Yposition", " 90"), (0, "2 Xrotation Yposition", " 10 90")]
    {
        let nested = format!(
            "ROOT root {{ OFFSET 0 0 0 CHANNELS 3 Xposition Yposition Zposition
JOINT Hips {{ OFFSET 0 {offset} 0 CHANNELS {channels}
{legs}}} }}"
        );
        let samples = sample(&nested, values, if offset == 0 { height } else { 0.90 });
        let at = samples[30].pose.position(skeleton, body.hips);
        assert!((samples[30].root.z + 1.6).abs() < 1e-4, "{channels} {:?}", samples[30].root);
        let expected = if offset == 0 { 0.90 } else { height };
        assert!(at.z.abs() < 1e-4 && (at.y - expected).abs() < 1e-4, "{channels} {at:?}");
        if channels == "1 Yposition" {
            assert_eq!(samples.len(), flat.len());
            for (a, b) in samples.iter().zip(&flat) {
                assert!((a.root - b.root).length() < 1e-4);
                for bone in 0..skeleton.len() {
                    let (a, b) = (a.pose.position(skeleton, bone), b.pose.position(skeleton, bone));
                    assert!((a - b).length() < 1e-4, "{} {a:?} {b:?}", skeleton.bones[bone].name);
                }
            }
        }
    }
}
