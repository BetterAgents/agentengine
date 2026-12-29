//! Clips of one skeleton for another one.
use crate::clip::{Clip, Seat};
use crate::rig::{Rig, side};
use crate::skeleton::{Skeleton, plain};
use crate::space::By;
use crate::space::{self, conjugate, direction, turn, turn_to};
use agentengine_assets::{Interpolation, Path};
use agentengine_core::math::real;
use agentengine_core::{Fault, Quat, Result, Vec3};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Keys per second of a clip that had to be made again.
const RATE: f32 = 30.0;

/// All clips of `from` for the skeleton of `to`.
pub(crate) fn clips(from: &Rig, to: &Rig) -> Result<Vec<Clip>> {
    clips_with_scale(from, to, false).map(|(clips, _)| clips)
}

/// Also return the multiplier applied to the recorded ground displacement.
/// A motion search compares the whole body, including unkeyed legs and feet.
/// Check their rest poses too before deciding to reuse the keys.
pub(crate) fn clips_with_scale(from: &Rig, to: &Rig, whole: bool) -> Result<(Vec<Clip>, f32)> {
    let pairs = pairs(&from.skeleton, &to.skeleton);
    let moved = from.moved();
    let any_bone = moved.iter().zip(carrying(&from.skeleton, &pairs)).any(|(moved, carries)| *moved && carries);
    if !any_bone && from.clips.iter().all(|clip| morphs(clip, from, to).is_empty()) {
        if let Some(name) = from.clips.iter().flat_map(|c| c.moving_morphs()).find_map(|i| from.morphs.get(i)) {
            let fix = agentengine_core::closest(name, to.morphs.iter().map(String::as_str));
            let fix =
                if fix.is_empty() { format!("add a morph target named `{name}` to the other model") } else { fix };
            return Err(Fault::new(format!("no moving bones or morph targets match, including `{name}`")).fix(fix));
        }
        let names: Vec<&str> = from.skeleton.bones.iter().take(8).map(|bone| &*bone.name).collect();
        return Err(Fault::new(format!("none of its moving bones is in the other model: {}, ...", names.join(", ")))
            .fix("rename the bones so that both models use the same names"));
    }
    if !any_bone || same(&from.skeleton, &to.skeleton, &pairs, |bone| whole || moved[bone]) {
        let seat = Arc::new(Seat {
            bones: turned(&pairs, from.skeleton.len()),
            rests: Arc::default(),
            morphs: Box::default(),
            size: 1.0,
        });
        return Ok((from.clips.iter().map(|clip| seated(clip, &seat, from, to)).collect(), 1.0));
    }
    let fit = Fit::new(&from.skeleton, &to.skeleton, pairs);
    let scale = fit.hips.map_or(1.0, |(_, size)| size);
    let clips = from
        .clips
        .iter()
        .map(|clip| {
            let mut made = fit.remake(clip)?;
            made.copy_morphs(clip, &morphs(clip, from, to));
            Ok(made)
        })
        .collect::<Result<_>>()?;
    Ok((clips, scale))
}

/// All clips share the bone mapping. Each one may move a different mesh with the same target names.
pub(crate) fn seated(clip: &Clip, seat: &Arc<Seat>, from: &Rig, to: &Rig) -> Clip {
    let morphs = morphs(clip, from, to);
    if morphs.is_empty() {
        return clip.seated(seat);
    }
    clip.seated(&Arc::new(Seat { morphs, ..(**seat).clone() }))
}

/// Reserve exact matches before matching prefixes. One source can drive several surfaces.
fn morphs(clip: &Clip, from: &Rig, to: &Rig) -> Box<[(usize, usize)]> {
    if from.morphs.is_empty() || to.morphs.is_empty() {
        return Box::default();
    }
    let mut moving: Vec<_> = clip.moving_morphs().filter(|&i| i < from.morphs.len()).collect();
    if moving.is_empty() {
        return Box::default();
    }
    moving.sort_unstable();
    moving.dedup();
    // The first with a name, and all that wait for a target. A key stands for names that differ only a little.
    let mut names = HashMap::<&str, (usize, VecDeque<usize>)>::new();
    for &i in &moving {
        names.entry(&from.morphs[i]).or_insert((i, VecDeque::new())).1.push_back(i);
    }
    let mut pairs = Vec::new();
    let mut left = Vec::new();
    for (target, name) in to.morphs.iter().enumerate() {
        match names.get_mut(&**name).and_then(|(_, waiting)| waiting.pop_front()) {
            Some(source) => pairs.push((source, target)),
            None => left.push((target, name)),
        }
    }
    if !left.is_empty() {
        let waiting: HashSet<usize> = names.values().flat_map(|(_, waiting)| waiting).copied().collect();
        let mut keys = HashMap::<String, (usize, VecDeque<usize>)>::new();
        for &i in &moving {
            let (_, own) = keys.entry(crate::face::key(&from.morphs[i])).or_insert((i, VecDeque::new()));
            own.extend(Some(i).filter(|i| waiting.contains(i)));
        }
        for (target, name) in left {
            let Some((first, waiting)) = keys.get_mut(&crate::face::key(name)) else { continue };
            let same = names.get(&**name).map_or(*first, |(same, _)| *same);
            pairs.push((waiting.pop_front().unwrap_or(same), target));
        }
    }
    pairs.into_boxed_slice()
}

/// For each bone of `from` the one of `to`, from the pairs the other way round.
fn turned(pairs: &[Option<usize>], bones: usize) -> Arc<[Option<usize>]> {
    let mut turned = vec![None; bones];
    for (target, source) in pairs.iter().enumerate().rev() {
        source.iter().for_each(|source| turned[*source] = Some(target));
    }
    turned.into()
}

/// How `to` can use the keys that `from` has: both have the same bones that rest in the same directions, and only
/// their lengths may differ. `None` if the clips have to be made again.
pub(crate) fn seat(from: &Rig, target: &Rig) -> Option<Seat> {
    let to = &*target.skeleton;
    let source = &*from.skeleton;
    let pairs = pairs(source, to);
    let bones = turned(&pairs, source.len());
    let (a, b) = (source.rest.places(source), to.rest.places(to));
    let mut same = true;
    let mut any = false;
    let (moved, carries) = (from.moved(), carrying(source, &pairs));
    for bone in (0..source.len()).filter(|bone| moved[*bone]) {
        let Some(target) = bones[bone] else {
            // An absent finger can be ignored. A helper above the head has to be folded into its keys.
            if carries[bone] {
                return None;
            }
            continue;
        };
        any = true;
        let above = source.bones[bone].parent.map(|parent| (parent, bones[parent]));
        let fits = match (above, to.bones[target].parent) {
            (None, None) => true,
            (Some((above, Some(paired))), Some(parent)) => paired == parent && alike(&a[above], &b[parent]),
            _ => false,
        };
        let (own, other) = (&source.rest.bones[bone], &to.rest.bones[target]);
        let turned = space::dot(axis(own.rotation), axis(other.rotation)) + own.rotation.w * other.rotation.w;
        if !fits || turned.abs() < 0.9999 || space::length(own.scale - other.scale) > 0.01 {
            return None;
        }
        // An arm that hangs while the other one is stretched out has to be turned.
        let mut below = to.children(target).filter(|child| pairs[*child].is_some());
        if let (Some(child), None) = (below.next(), below.next()) {
            let there = source.rest.bones[pairs[child]?].position;
            let here = to.rest.bones[child].position;
            let ways = [there, here].map(|way| direction(way, Vec3::UP));
            if space::length(there) > 1e-4 && space::dot(ways[0], ways[1]) < 0.998 {
                return None;
            }
        }
        same &= space::length(own.position - other.position) < 0.01 * space::length(own.position).max(1e-3);
    }
    if !any && from.clips.iter().all(|clip| morphs(clip, from, target).is_empty()) {
        return None;
    }
    if same {
        return Some(Seat { bones, rests: Arc::default(), morphs: Box::default(), size: 1.0 });
    }
    let rest = |bone: usize| {
        let there = source.rest.bones[bone].position;
        (there, bones[bone].map_or(there, |target| to.rest.bones[target].position))
    };
    let rests = (0..source.len()).map(rest).collect();
    Some(Seat { rests, size: hips(source, to, &pairs).map_or(1.0, |(_, size)| size), bones, morphs: Box::default() })
}

/// The same axes with the same size.
fn alike(a: &agentengine_core::Transform3D, b: &agentengine_core::Transform3D) -> bool {
    let size = space::length(a.basis.rows[0]).max(1e-6);
    a.basis.rows.iter().zip(&b.basis.rows).all(|(a, b)| space::length(*a - *b) < 0.01 * size)
}

/// The parts of a body without which clips look wrong, as far as the clips of `from` move them and `to` has nothing
/// for them.
pub(crate) fn missing<'a>(from: &'a Rig, to: &Skeleton) -> Vec<&'a str> {
    let needed = ["hips", "head", "upper_arm", "forearm", "thigh", "shin", "foot"];
    let (pairs, moved) = (pairs(&from.skeleton, to), from.moved());
    let bones = from.skeleton.bones.iter().enumerate();
    let lost = bones.filter(|(bone, own)| {
        role(&own.name).is_some_and(|(role, _)| needed.contains(&role)) && !pairs.contains(&Some(*bone)) && moved[*bone]
    });
    lost.map(|(_, own)| &*own.name).collect()
}

/// A source bone can move a mapped bone either directly or through its children.
fn carrying(source: &Skeleton, pairs: &[Option<usize>]) -> Vec<bool> {
    let mut mapped = vec![0; source.len()];
    pairs.iter().flatten().for_each(|bone| mapped[*bone] += 1);
    source.sums(mapped).into_iter().map(|count| count > 0).collect()
}

/// For each bone of `to` the one of `from` that does the same.
fn pairs(from: &Skeleton, to: &Skeleton) -> Vec<Option<usize>> {
    let mut plains = HashMap::new();
    for (i, bone) in from.bones.iter().enumerate() {
        plains.entry(plain(&bone.name)).or_insert(i);
    }
    let find = |name: &str| from.exact(name).or_else(|| plains.get(&plain(name)).copied());
    let mut found: Vec<Option<usize>> = to.bones.iter().map(|bone| find(&bone.name)).collect();
    // Other tools have other words for the same parts of a body.
    let roles: Vec<_> = from.bones.iter().map(|bone| role(&bone.name)).collect();
    for (i, bone) in to.bones.iter().enumerate() {
        let Some(role) = role(&bone.name).filter(|_| found[i].is_none()) else { continue };
        let same = (0..from.len()).find(|k| roles[*k] == Some(role) && !found.contains(&Some(*k)));
        found[i] = same;
    }
    found
}

/// The part of a body that a bone is, and its side.
pub(crate) fn role(name: &str) -> Option<(&'static str, Option<usize>)> {
    let side = side(name);
    let mut name = plain(name);
    for word in ["left", "right"] {
        name = name.replace(word, "");
    }
    // `thigh.l` has become `thighl`.
    if side.is_some() && name.len() > 2 {
        name = name.strip_suffix(['l', 'r']).filter(|short| known(short).is_some()).unwrap_or(&name).to_owned();
        name = name.strip_prefix(['l', 'r']).filter(|short| known(short).is_some()).unwrap_or(&name).to_owned();
    }
    Some((known(&name)?, side))
}

fn known(name: &str) -> Option<&'static str> {
    Some(match name {
        "hips" | "hip" | "pelvis" => "hips",
        "spine" | "spine01" | "spine0" | "abdomen" => "spine",
        "chest" | "spine1" | "spine2" | "spine02" | "spine03" | "upperchest" | "torso" => "chest",
        "neck" | "neck01" => "neck",
        "head" => "head",
        "shoulder" | "clavicle" | "collar" => "shoulder",
        "arm" | "upperarm" | "uparm" => "upper_arm",
        "forearm" | "lowerarm" | "lowarm" => "forearm",
        "hand" | "wrist" | "fist" | "palm" => "hand",
        "upleg" | "thigh" | "upperleg" => "thigh",
        "leg" | "shin" | "calf" | "lowerleg" | "lowleg" => "shin",
        "foot" | "ankle" => "foot",
        "toebase" | "toe" | "toes" | "ball" => "toe",
        _ => return None,
    })
}

/// Whether both skeletons are the same as far as the clips touch them.
fn same(from: &Skeleton, to: &Skeleton, pairs: &[Option<usize>], moved: impl Fn(usize) -> bool) -> bool {
    (0..from.len()).filter(|bone| moved(*bone)).all(|bone| {
        let Some(target) = pairs.iter().position(|source| *source == Some(bone)) else { return false };
        let (a, b) = (&from.rest.bones[bone], &to.rest.bones[target]);
        let turned = space::dot(axis(a.rotation), axis(b.rotation)) + a.rotation.w * b.rotation.w;
        let above = from.bones[bone].parent.map(|parent| pairs.iter().position(|source| *source == Some(parent)));
        let size = space::length(a.position).max(1e-3);
        above.unwrap_or(None) == to.bones[target].parent
            && turned.abs() > 0.9999
            && space::length(a.position - b.position) < 0.01 * size
            && space::length(a.scale - b.scale) < 0.01
    })
}

fn axis(q: Quat) -> Vec3 {
    Vec3::new(q.x, q.y, q.z)
}

/// How two bodies with other proportions and another pose at rest belong together.
struct Fit<'a> {
    from: &'a Skeleton,
    to: &'a Skeleton,
    pairs: Vec<Option<usize>>,
    /// The bones of the source that move one of the target.
    carries: Vec<bool>,
    /// Turns the source to look the same way as the target.
    facing: Quat,
    /// Rest rotations in the space of the model. Those of the target are bent into the pose of the source.
    from_rest: Vec<Quat>,
    to_rest: Vec<Quat>,
    /// The bone that is moved, not only turned, and how much larger the target is.
    hips: Option<(usize, f32)>,
}

impl<'a> Fit<'a> {
    fn new(from: &'a Skeleton, to: &'a Skeleton, pairs: Vec<Option<usize>>) -> Self {
        let facing = match (left(from), left(to)) {
            (Some(a), Some(b)) => {
                let angle = real::atan2f(a.z, a.x) - real::atan2f(b.z, b.x);
                Quat::from_axis_angle(Vec3::UP, angle.into())
            }
            _ => Quat::IDENTITY,
        };
        let from_rest = headings(from);
        let mut to_rest = headings(to);
        let mut bends = vec![Quat::IDENTITY; to.len()];
        for bone in 0..to.len() {
            let above = to.bones[bone].parent.map_or(Quat::IDENTITY, |parent| bends[parent]);
            let mut below = to.children(bone).filter(|child| pairs[*child].is_some());
            bends[bone] = match (pairs[bone], below.next(), below.next()) {
                (Some(source), Some(child), None) => {
                    let way = |skeleton: &Skeleton, a: usize, b: usize| {
                        skeleton.rest.position(skeleton, b) - skeleton.rest.position(skeleton, a)
                    };
                    let source = pairs[child].map_or(Vec3::ZERO, |child| turn(facing, way(from, source, child)));
                    turn_to(way(to, bone, child), source)
                }
                // A hand goes with its arm. Hips and chests are the same everywhere.
                (Some(_), None, _) => above,
                _ => Quat::IDENTITY,
            };
            to_rest[bone] = bends[bone] * to_rest[bone];
        }
        let hips = hips(from, to, &pairs);
        Self { from, to, carries: carrying(from, &pairs), pairs, facing, from_rest, to_rest, hips }
    }

    fn remake(&self, clip: &Clip) -> Result<Clip> {
        let mut made = Clip::empty(&clip.name, clip.length);
        made.events.clone_from(&clip.events);
        if !clip.moved(self.from.len()).iter().zip(&self.carries).any(|(moved, carries)| *moved && *carries) {
            return Ok(made);
        }
        // Two keys very far apart can otherwise expand to an unbounded number of samples.
        // At four floats per rotation this limits the new rotation tracks to 64 MiB.
        const BONE_SAMPLES: usize = 4 * 1024 * 1024;
        let limit = BONE_SAMPLES / self.from.len().max(self.to.len()).max(1);
        let keys = (clip.length * RATE).ceil().max(1.0) as usize;
        if !clip.length.is_finite() || keys >= limit {
            return Err(Fault::new(format!("clip `{}` needs too many samples at {RATE} frames per second", clip.name))
                .fix(format!("split the clip into parts with at most {limit} frames each or use the same skeleton")));
        }
        let times: Vec<f32> = (0..=keys).map(|i| clip.length * i as f32 / keys as f32).collect();
        let mut turns = vec![Vec::with_capacity(4 * times.len()); self.to.len()];
        let mut ways = Vec::with_capacity(3 * times.len());
        let mut pose = self.from.rest.clone();
        let mut placed = self.to.rest.clone();
        for time in &times {
            clip.sample(*time, &mut pose);
            let now: Vec<Quat> = (0..self.from.len()).map(|bone| pose.heading(self.from, Some(bone))).collect();
            let mut done: Vec<Quat> = Vec::with_capacity(self.to.len());
            for (bone, turns) in turns.iter_mut().enumerate() {
                let above = self.to.bones[bone].parent.map_or(Quat::IDENTITY, |parent| done[parent]);
                let own = match self.pairs[bone] {
                    Some(source) => {
                        let change = now[source] * conjugate(self.from_rest[source]);
                        self.facing * change * conjugate(self.facing) * self.to_rest[bone]
                    }
                    None => above * self.to.rest.bones[bone].rotation,
                };
                let own = space::unit(own);
                let local = space::unit(conjugate(above) * own);
                placed.bones[bone].rotation = local;
                turns.extend([local.x, local.y, local.z, local.w]);
                done.push(own);
            }
            if let Some((bone, size)) = self.hips {
                let source = self.pairs[bone].unwrap_or(0);
                let way = pose.position(self.from, source) - self.from.rest.position(self.from, source);
                let at = self.to.rest.position(self.to, bone) + turn(self.facing, way).by(size);
                let above = self.to.bones[bone].parent.map(|parent| placed.place(self.to, parent));
                let at = above.map_or(at, |above| above.affine_inverse() * at);
                ways.extend([at.x, at.y, at.z]);
            }
        }
        for (bone, turns) in turns.iter().enumerate().filter(|(bone, _)| self.pairs[*bone].is_some()) {
            made.push(times.clone(), bone, Path::Rotation, Interpolation::Linear, turns, 4);
        }
        if let Some((bone, _)) = self.hips {
            made.push(times, bone, Path::Translation, Interpolation::Linear, &ways, 3);
        }
        Ok(made)
    }
}

/// The highest pair of bones in the body, and how much higher the one of `to` is.
fn hips(from: &Skeleton, to: &Skeleton, pairs: &[Option<usize>]) -> Option<(usize, f32)> {
    let mut bones = 0..to.len();
    let bone = bones.find(|bone| pairs[*bone].is_some_and(|source| from.rest.position(from, source).y > 0.0))?;
    let (a, b) = (from.rest.position(from, pairs[bone]?).y, to.rest.position(to, bone).y);
    Some((bone, if a > 1e-3 && b > 1e-3 { b / a } else { 1.0 }))
}

fn headings(skeleton: &Skeleton) -> Vec<Quat> {
    (0..skeleton.len()).map(|bone| skeleton.rest.heading(skeleton, Some(bone))).collect()
}

/// The bone that is a part of a body, such as `thigh` on the left, 0, or on the right, 1.
pub(crate) fn part(skeleton: &Skeleton, wanted: &str, side: Option<usize>) -> Option<usize> {
    (0..skeleton.len()).find(|bone| {
        let found = role(&skeleton.bones[*bone].name);
        // Nobody writes a side to the hips, but `Hip_R` is a leg.
        found.is_some_and(|(name, own)| name == wanted && own == side)
    })
}

/// The bone for the usual name of a part, such as `forearm.l`.
pub(crate) fn named(skeleton: &Skeleton, name: &str) -> Option<usize> {
    role(name).and_then(|(name, side)| part(skeleton, name, side))
}

/// The upper and the lower bone of the arm or the leg to which a bone belongs: a hand can have a wrist above it.
pub(crate) fn limb_of(skeleton: &Skeleton, end: usize) -> Option<(usize, usize)> {
    let above = || std::iter::successors(skeleton.bones[end].parent, |bone| skeleton.bones[*bone].parent);
    let named = |names: [&str; 2]| {
        above().find(|bone| role(&skeleton.bones[*bone].name).is_some_and(|(name, _)| names.contains(&name)))
    };
    named(["upper_arm", "thigh"]).zip(named(["forearm", "shin"])).or_else(|| {
        let lower = skeleton.bones[end].parent?;
        Some((skeleton.bones[lower].parent?, lower))
    })
}

/// The way to the left of a body, along the ground.
pub(crate) fn left(skeleton: &Skeleton) -> Option<Vec3> {
    let side = |name: &str, side: usize| part(skeleton, name, Some(side));
    let both =
        ["thigh", "upper_arm", "foot", "shoulder", "hand"].iter().find_map(|name| side(name, 0).zip(side(name, 1)));
    let (a, b) = both?;
    let mut way = skeleton.rest.position(skeleton, a) - skeleton.rest.position(skeleton, b);
    way.y = 0.0;
    (space::length(way) > 1e-4).then(|| direction(way, Vec3::LEFT))
}

#[test]
fn bodies_of_other_tools_are_understood() {
    for (theirs, ours) in [
        ("mixamorig:LeftUpLeg", "thigh.l"),
        ("mixamorig:LeftLeg", "shin.l"),
        ("mixamorig:RightArm", "upper_arm.r"),
        ("mixamorig:RightForeArm", "forearm.r"),
        ("mixamorig:Spine2", "chest"),
        ("clavicle_l", "shoulder.l"),
        ("calf_r", "shin.r"),
        ("ball_l", "toe.l"),
        ("pelvis", "hips"),
        ("LeftToeBase", "toe.l"),
    ] {
        assert!(role(theirs).is_some());
        assert_eq!(role(theirs), role(ours), "{theirs}");
    }
    assert_eq!(role("sword"), None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steps;
    use agentengine_assets::{Model, read_gltf};
    use serde_json::json;

    /// Bones in one chain with the names `NAME0`, `NAME1` and so on. Each clip moves and turns all of them.
    fn chain(name: &str, bones: usize, clips: usize) -> Model {
        let node = |i: usize| {
            let below: Vec<usize> = (i + 1..bones).take(1).collect();
            let mut node = json!({"name": format!("{name}{i}"), "translation": [0, 1, 0]});
            if !below.is_empty() {
                node["children"] = json!(below);
            }
            node
        };
        // Two times, two places and two turns.
        let keys = [0f32, 1., 0., 1., 0., 1., 1., 0., 0., 0., 0., 1., 0.6, 0., 0., 0.8];
        let data: Vec<u8> = keys.iter().flat_map(|key| key.to_le_bytes()).collect();
        let channel = |sampler: usize, node: usize| {
            let path = ["translation", "rotation"][sampler];
            json!({"sampler": sampler, "target": {"node": node, "path": path}})
        };
        let channels: Vec<_> = (0..bones).flat_map(|node| [channel(0, node), channel(1, node)]).collect();
        let clip = |i: usize| {
            let samplers = json!([{"input": 0, "output": 1}, {"input": 0, "output": 2}]);
            json!({"name": format!("c{i}"), "channels": channels, "samplers": samplers})
        };
        let file = json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": (0..bones).map(node).collect::<Vec<_>>(), "animations": (0..clips).map(clip).collect::<Vec<_>>(),
            "buffers": [{"uri": "a.bin", "byteLength": data.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": data.len()}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "type": "SCALAR", "count": 2},
                {"bufferView": 0, "byteOffset": 8, "componentType": 5126, "type": "VEC3", "count": 2},
                {"bufferView": 0, "byteOffset": 32, "componentType": 5126, "type": "VEC4", "count": 2},
            ],
        });
        read_gltf("a.gltf", file.to_string().as_bytes(), |_| Some(data.clone())).unwrap().model
    }

    /// A number for all that is printed of some values, which gives each bit of a float.
    fn digest(value: &impl std::fmt::Debug) -> u64 {
        let bytes = format!("{value:?}").into_bytes();
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3))
    }

    #[test]
    fn the_clips_of_the_stock_figure_keep_their_bits() -> Result<()> {
        let own = Rig::of(crate::mannequin());
        let mut other = crate::mannequin().clone();
        other.animations.clear();
        for node in &mut other.nodes {
            node.transform.origin *= 1.25;
            if node.name.starts_with("upper_arm") {
                node.transform.basis = Quat::from_axis_angle(Vec3::BACK, 0.6).into();
            }
        }
        let made = clips(&own, &Rig::of(&other))?;
        assert_eq!(digest(&(&own.clips, &own.facts)), 0xd110_0d82_5611_fa2b);
        assert_eq!(digest(&made), 0xf731_0161_8c0c_b4cf);
        Ok(())
    }

    /// Twice as many bones in a chain may take four times as many steps, because the way up from each is twice as long.
    #[test]
    fn long_chains_are_read_once_and_fitted_with_one_way_up_from_each_bone() {
        let count = |bones: usize| {
            let (model, mut other) = (chain("b", bones, 2), chain("b", bones, 0));
            let mut from = None;
            let read = steps::of(|| from = Some(Rig::of(&model)));
            let from = from.unwrap();
            assert_eq!(from.facts[0].carrier, Some(0));
            other.nodes[1].transform.basis = Quat::from_axis_angle(Vec3::BACK, 0.6).into();
            let to = Rig::of(&other);
            let fit = steps::of(|| assert!(clips(&from, &to).unwrap().iter().all(|clip| clip.moves(1))));
            // Nothing in common: each bone is compared with what is below it.
            let strange = Rig::of(&chain("c", bones, 0));
            let refuse = steps::of(|| assert!(clips(&from, &strange).is_err() && seat(&from, &strange).is_none()));
            (read, fit, refuse)
        };
        let ((read, fit, refuse), more) = (count(200), count(400));
        assert!(read < 40 * 200 && more.0 < 5 * read / 2);
        // 31 pictures of a second for each clip, and the poses at rest.
        assert!(fit < 2 * 34 * 200 * 200 / 2 && more.1 < 9 * fit / 2);
        assert!(refuse < 40 * 200 && more.2 < 5 * refuse / 2);
    }
}
