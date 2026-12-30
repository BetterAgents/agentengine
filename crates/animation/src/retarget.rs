//! Clips of one skeleton for another one.
use crate::Graph;
use crate::clip::{Clip, Lift, Seat};
use crate::rig::{Rig, says, side};
use crate::skeleton::{Skeleton, plain};
use crate::space::By;
use crate::space::{self, conjugate, direction, turn, turn_to};
use agentengine_assets::{Interpolation, Model, Path};
use agentengine_core::math::real;
use agentengine_core::{Basis, Fault, Quat, Result, Transform3D, Vec3};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Keys per second of a clip that had to be made again.
const RATE: f32 = 30.0;

/// Of all bones of a clip that had to be made again. At four floats per rotation this limits its new tracks to 64 MiB.
const SAMPLES: usize = 4 * 1024 * 1024;

/// Half a second of such keys.
const WINDOW: usize = 15;

/// How often in a second the height of the hips can be added or taken away, unless the clip itself is faster.
const FASTEST: f32 = 2.0;

/// All clips of `from` for the skeleton of `to`.
pub(crate) fn clips(from: &Rig, to: &Rig) -> Result<Vec<Clip>> {
    let (clips, _) = clips_with_scale(from, to, false)?;
    let ground = Ground::new(from, to);
    Ok(from.clips.iter().zip(clips).map(|(clip, made)| Ground::seek(ground.as_ref(), clip, made)).collect())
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

/// Whether a bone is one of a finger or of the toes.
fn digit(skeleton: &Skeleton, bone: usize) -> bool {
    let name = plain(&skeleton.bones[bone].name);
    let words = ["thumb", "index", "middle", "ring", "pinky", "little", "finger", "toe"];
    let limb = |bone: usize| matches!(role(&skeleton.bones[bone].name), Some(("hand" | "foot", _)));
    words.iter().any(|word| name.contains(word))
        && std::iter::successors(Some(bone), |bone| skeleton.bones[*bone].parent).any(limb)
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
        let limit = SAMPLES / self.from.len().max(self.to.len()).max(1);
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

/// Where the floor is for two bodies of other proportions. The hips of a body that stands are as high as its legs are
/// long, and those of one that lies only as high as it is thick, so one factor for their height cannot do both.
pub(crate) struct Ground<'a> {
    from: &'a Rig,
    to: &'a Rig,
    /// The bone of `to` that is moved, that of `from`, and how much larger a way is here.
    hips: usize,
    source: usize,
    size: f32,
    /// How much thicker the body of `from` is.
    thick: f32,
    /// The bone of `from` that is highest at rest, such as the head.
    top: usize,
    /// The floor of `from`: the lowest bone at rest that both have, such as the root.
    floor: f32,
    /// How high its hips and its top are above it at rest.
    tall: [f32; 2],
    /// The skin of `to`, for each bone with that of `from`. A file with clips often has no skin, so each point stands
    /// beside a guess of where it is there.
    skin: Vec<(usize, Option<usize>, Vec<[Vec3; 2]>)>,
    /// The lowest points there and here at rest.
    rest: [f32; 2],
}

impl<'a> Ground<'a> {
    /// `None` if the bodies are the same as far as the clips touch them, or if the skin of this one is not that of a whole
    /// body, such as the arms that somebody sees of themselves.
    pub(crate) fn new(from: &'a Rig, to: &'a Rig) -> Option<Self> {
        let (there, here) = (&*from.skeleton, &*to.skeleton);
        let pairs = pairs(there, here);
        let (moved, carries) = (from.moved(), carrying(there, &pairs));
        if same(there, here, &pairs, |bone| moved[bone] && carries[bone]) {
            return None;
        }
        let (hips, size) = hips(there, here, &pairs)?;
        let source = pairs[hips]?;
        let place = |skeleton: &Skeleton, bone: usize| skeleton.rest.position(skeleton, bone);
        let high = |bone: usize| place(there, bone).y;
        let top = pairs.iter().flatten().copied().max_by(|a, b| high(*a).total_cmp(&high(*b)))?;
        // A body is about as thick as its hips are wide.
        let wide = |skeleton: &Skeleton| {
            let [a, b] = [0, 1].map(|side| part(skeleton, "thigh", Some(side)));
            Some(space::length(place(skeleton, a?) - place(skeleton, b?))).filter(|wide| *wide > 1e-3)
        };
        let thick = wide(there).zip(wide(here)).map_or(1.0 / size, |(a, b)| a / b);
        let mut skin = Vec::new();
        for (bone, points) in holds_up(to)? {
            // A limb is as long as its bone.
            let mut below = here.children(bone).filter(|child| pairs[*child].is_some());
            let (mut way, mut more) = (Vec3::ZERO, 0.0);
            if let (Some(source), Some(child), None) = (pairs[bone], below.next(), below.next()) {
                let long = space::length(place(there, pairs[child]?) - place(there, source));
                let own = space::length(place(here, child) - place(here, bone));
                if own > 1e-4 {
                    (way, more) = (direction(here.rest.bones[child].position, Vec3::ZERO), long / own - thick);
                }
            }
            let guess = |point: Vec3| point.by(thick) + way.by(space::dot(point, way) * more);
            skin.push((bone, pairs[bone], points.into_iter().map(|point| [guess(point), point]).collect()));
        }
        let floor = pairs.iter().flatten().map(|bone| high(*bone)).fold(f32::INFINITY, f32::min);
        let tall = [source, top].map(|bone| high(bone) - floor);
        let mut ground = Self { from, to, hips, source, size, thick, top, floor, tall, skin, rest: [0.0; 2] };
        ground.rest = ground.lowest(&there.rest.places(there), &here.rest.places(here));
        ground.tall.iter().all(|high| *high > 0.0).then_some(ground)
    }

    /// The lowest points of the body in a pose there and here.
    fn lowest(&self, there: &[Transform3D], here: &[Transform3D]) -> [f32; 2] {
        let mut low = [f32::INFINITY; 2];
        for (bone, source, points) in &self.skin {
            let (up, own) = (here[*bone].basis.rows[1], here[*bone].origin.y);
            let source = source.map(|source| there[source].origin.y);
            for [guess, point] in points {
                low[0] = source.map_or(low[0], |source| low[0].min(source + space::dot(up, *guess)));
                low[1] = low[1].min(own + space::dot(up, *point));
            }
        }
        low
    }

    /// Give what was made of a clip the floor of its body. Who swims has water below. The height tells nothing, as a
    /// fall ends as deep, so the name does, and a graph can say otherwise.
    pub(crate) fn seek(ground: Option<&Self>, clip: &Clip, made: Clip) -> Clip {
        let lift = ground.and_then(|ground| ground.lift(clip, &made));
        made.lifted(lift).with_floor(water(&clip.name).is_none())
    }

    fn lift(&self, clip: &Clip, made: &Clip) -> Option<Lift> {
        let (there, here) = (&*self.from.skeleton, &*self.to.skeleton);
        let bone = std::iter::successors(Some(self.hips), |bone| here.bones[*bone].parent).find(|b| made.shifts(*b))?;
        let keys = (clip.length * RATE).ceil().max(1.0) as usize;
        if !clip.length.is_finite() || keys >= SAMPLES / there.len().max(here.len()) {
            return None;
        }
        let (mut a, mut b) = (there.rest.clone(), here.rest.clone());
        let mut samples = Vec::with_capacity(keys + 1);
        for i in 0..=keys {
            let time = clip.length * i as f32 / keys as f32;
            clip.sample(time, &mut a);
            made.sample(time, &mut b);
            let (theirs, places) = (a.places(there), b.places(here));
            let low = self.lowest(&theirs, &places);
            let high = |bone: usize| theirs[bone].origin.y - self.floor;
            let [hips, top] = [high(self.source) / self.tall[0], high(self.top) / self.tall[1]];
            // The floor holds a body even where its skin sinks in. Only one with a bone deeper than its legs are long comes
            // out of the ground.
            let pairs =
                self.skin.iter().filter_map(|(bone, source, _)| Some([high((*source)?), places[*bone].origin.y]));
            let bones = pairs.fold([f32::INFINITY; 2], |low, bone| [low[0].min(bone[0]), low[1].min(bone[1])]);
            // A guess is not better than this, and it is worse to hover than to stand a little low.
            let gap = low[0] - self.rest[0] - 0.05 * self.tall[0];
            let gap = if gap < 0.0 { (bones[0] + self.tall[0]).min(0.0) } else { gap };
            // Some skin lies far from its bones, such as a cloak or a pack. So the bones have to come down too.
            let most = self.rest[1] + 2.0 * bones[0].max(0.2 * self.tall[0]) / self.thick - bones[1];
            // Low down with the head, or with the hips as far as nobody walks.
            let lies = 1.0 - smooth((top.min(1.5 * hips) - 0.6) / 0.2);
            samples.push(Sample {
                up: (self.rest[1] + self.size * gap - low[1]).min(most),
                lies,
                on_floor: gap <= 0.0 && lies < 0.5,
                above: here.bones[bone].parent.map(|parent| places[parent].basis.inverse()),
                high: places[self.hips].origin.y,
            });
        }
        // To follow each foot would shake the hips. So who stands gets the mean of what the floor asks for in the half
        // second before and after, as long as no moment is further off than it was.
        let closed = (samples[0].up - samples[keys].up).abs() < 0.02 * self.size * self.tall[0];
        let (least, most) = samples
            .iter()
            .filter(|sample| sample.lies < 0.5)
            .fold((0.0f32, 0.0f32), |(least, most), sample| (least.min(sample.up), most.max(sample.up)));
        let worst = most.max(-least);
        let mean = |i: usize| {
            let near = if closed { WINDOW.min(keys / 2) } else { WINDOW } as isize;
            let (mut sum, mut stood, mut all) = (0.0, 0.0, 0.0);
            for k in -near..=near {
                let at = i as isize + k;
                // The last moment of a loop is its first.
                let at = if closed { at.rem_euclid(keys as isize) } else { at };
                let Some(sample) = usize::try_from(at).ok().and_then(|at| samples.get(at)) else { continue };
                let weight = (near + 1 - k.abs()) as f32;
                all += weight;
                if sample.on_floor {
                    sum += weight * sample.up;
                    stood += weight;
                }
            }
            sum / stood.max(0.5 * all)
        };
        let ups = samples.iter().enumerate().map(|(i, sample)| {
            // The ends stay, so that a loop closes.
            let near = if i == 0 || i == keys { [i, i] } else { [i - 1, i + 1] };
            let soft =
                |of: fn(&Sample) -> f32| 0.5 * of(sample) + 0.25 * (of(&samples[near[0]]) + of(&samples[near[1]]));
            // A figure can go down within a key or two, and an arm that comes near the floor must not throw it up again.
            let (lies, low) = (soft(|sample| sample.lies), soft(|sample| sample.up));
            let even = mean(i).max(most - worst).min(least + worst);
            lies * low + (1.0 - lies) * even
        });
        // A long arm that goes through the floor for a moment sinks in and does not throw the body up.
        let fastest = samples.windows(2).map(|two| (two[1].high - two[0].high).abs()).fold(0.0, f32::max);
        let pace = fastest.max(FASTEST * self.size * self.tall[0] * clip.length / keys as f32);
        let ways = slowed(ups.collect(), pace, closed).into_iter().zip(&samples).map(|(up, sample)| {
            let up = Vec3::new(0.0, up, 0.0);
            sample.above.map_or(up, |above| above * up)
        });
        Some(Lift { bone, ways: ways.collect(), on: true })
    }
}

/// A moment of a clip.
struct Sample {
    /// What brings the lowest point as far above the floor as it is in the source.
    up: f32,
    /// How much the body lies, sits or kneels and does not stand, from 0 to 1.
    lies: f32,
    /// It stands, and nothing else holds it up, such as a chair.
    on_floor: bool,
    /// From the space of the model to that of the parent.
    above: Option<Basis>,
    /// How high the keys alone put the hips.
    high: f32,
}

/// The highest line below these numbers that never changes by more than `most` from one to the next.
fn slowed(mut all: Vec<f32>, most: f32, closed: bool) -> Vec<f32> {
    let last = all.len() - 1;
    let apart = all[last] - all[0];
    // In a loop the second time goes on over its ends.
    for _ in 0..if closed { 2 } else { 1 } {
        if closed {
            all[0] = all[0].min(all[last] - apart);
            all[last] = all[0] + apart;
        }
        (1..=last).for_each(|i| all[i] = all[i].min(all[i - 1] + most));
        (0..last).rev().for_each(|i| all[i] = all[i].min(all[i + 1] + most));
    }
    all
}

/// The word in the name of a clip that says that there is no floor below it.
fn water(name: &str) -> Option<&'static str> {
    ["swim", "float", "dive"].into_iter().find(|word| says(name, &[word]))
}

/// The clips that are played as they are though the body has other proportions, and what says so.
pub(crate) fn tell(_: &Model, rig: &Rig, _: Option<&Graph>) -> Vec<String> {
    let clips = rig.clips.iter().filter(|clip| clip.floor() == Some(false)).map(|clip| &clip.name);
    clips
        .map(|name| match water(name) {
            Some(word) => format!(
                "clip `{name}` has no floor, as its name has the word `{word}`. If it has one: `[clips.{name}]` with `floor = true` in the graph"
            ),
            None => format!("clip `{name}` has no floor, as the graph says `floor = false`"),
        })
        .collect()
}

/// The outermost points of the skin that can hold a body up, for each bone in its space. `None` if this is not the skin
/// of a whole body, such as the arms that somebody sees of themselves.
pub(crate) fn holds_up(rig: &Rig) -> Option<Vec<(usize, Vec<Vec3>)>> {
    let skeleton = &*rig.skeleton;
    // Its known parts with what is between them, the fingers and the toes. A tail, a cape or a thing in the hand may
    // sink in, and so may the hem of a cloak, which hangs from the trunk to below the knees.
    let part_of = |bone: usize| role(&skeleton.bones[bone].name).map(|(role, _)| role);
    let mut holds = vec![false; skeleton.len()];
    for bone in (0..skeleton.len()).filter(|bone| part_of(*bone).is_some() || digit(skeleton, *bone)) {
        std::iter::successors(Some(bone), |bone| skeleton.bones[*bone].parent).for_each(|bone| holds[bone] = true);
    }
    let places = skeleton.rest.places(skeleton);
    let knee = part(skeleton, "shin", Some(0)).map_or(f32::NEG_INFINITY, |bone| places[bone].origin.y);
    let trunk = |bone: usize| matches!(part_of(bone), Some("hips" | "spine" | "chest"));
    let mut skin = Vec::new();
    for points in rig.hull.chunk_by(|a, b| a.0 == b.0).filter(|points| holds[points[0].0]) {
        let bone = points[0].0;
        let points = points.iter().map(|(_, point)| *point);
        skin.push((bone, points.filter(|point| !trunk(bone) || (places[bone] * *point).y > knee).collect()));
    }
    let covers = |wanted: &[&str]| skin.iter().any(|(bone, _)| part_of(*bone).is_some_and(|p| wanted.contains(&p)));
    (covers(&["hips", "spine", "chest"]) && covers(&["foot", "toe"])).then_some(skin)
}

/// From 0 to 1 without a corner.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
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
mod floor {
    use super::*;
    use crate::{Graph, Library};
    use agentengine_assets::{Model, read_gltf};
    use agentengine_core::table::Problems;
    use serde_json::json;

    /// Seconds, the height of the hips in legs, and in radians how far the body lies on its back, how far both thighs
    /// swing one way and how far both knees bend the other way.
    type Key = [f32; 5];

    /// A body that stands straight. Around each joint it is a box, `thick` to each side, but the shins reach down to
    /// the feet and the feet are flat.
    #[derive(Clone, Copy)]
    struct Body {
        legs: [f32; 2],
        thick: f32,
        skin: bool,
        /// It also has a cloak at the hips, a waist that is so many times as deep as they are, toes and a spur at a foot.
        more: Option<f32>,
        /// How far its floor is below the origin.
        sunk: f32,
    }

    /// The clips belong to this one: short, fat and without a skin.
    const SHORT: Body = Body { legs: [0.1, 0.3], thick: 0.15, skin: false, more: None, sunk: 0.0 };
    const TALL: Body = Body { legs: [0.5, 0.45], thick: 0.05, skin: true, more: None, sunk: 0.0 };

    fn body(Body { legs, thick, skin, more, sunk }: Body, clips: &[(&str, &[Key])]) -> Model {
        let tall = legs[0] + legs[1] + 0.3 * thick;
        let (waist, up) = if more.is_some() { (10, 0.3) } else { (1, 0.6) };
        // Its armature lies on its back and has another size, as many tools write it, and the hips undo both.
        let undone = |[x, y, z]: [f32; 3]| [x / SIZE, -z / SIZE, y / SIZE];
        let mut bones = vec![
            ("armature", None, [0.0, -sunk, 0.0]),
            ("hips", Some(0), undone([0.0, tall, 0.0])),
            ("head", Some(waist), [0.0, up, 0.0]),
            ("thigh.l", Some(1), [-thick, 0.0, 0.0]),
            ("shin.l", Some(3), [0.0, -legs[0], 0.0]),
            ("foot.l", Some(4), [0.0, -legs[1], 0.0]),
            ("thigh.r", Some(1), [thick, 0.0, 0.0]),
            ("shin.r", Some(6), [0.0, -legs[0], 0.0]),
            ("foot.r", Some(7), [0.0, -legs[1], 0.0]),
            ("tail", Some(1), [0.0, 0.0, -5.0 * thick]),
        ];
        if more.is_some() {
            bones.push(("waist", Some(1), [0.0, 0.3, 0.0]));
            bones.push(("toe2.l", Some(5), [0.0, 0.0, 0.8 * thick]));
            bones.push(("toe2.r", Some(8), [0.0, 0.0, 0.8 * thick]));
            bones.push(("spur", Some(8), [0.0, 0.0, 6.0 * thick]));
        }
        let node = |i: usize| {
            let mut node = json!({"name": bones[i].0, "translation": bones[i].2});
            let below: Vec<_> = (0..bones.len()).filter(|child| bones[*child].1 == Some(i)).collect();
            if !below.is_empty() {
                node["children"] = json!(below);
            }
            if i < 2 {
                let (turn, size) = if i == 0 { (BACK, SIZE) } else { (-BACK, 1.0 / SIZE) };
                node["rotation"] = json!([real::sinf(0.5 * turn), 0.0, 0.0, real::cosf(0.5 * turn)]);
                node["scale"] = json!([size, size, size]);
            }
            if skin && i > 0 {
                node["mesh"] = json!(i);
            }
            node
        };
        let (mut data, mut views, mut accessors) = (Vec::<f32>::new(), Vec::new(), Vec::new());
        let mut add = |values: &[f32], kind: &str, width: usize| {
            let long = 4 * values.len();
            views.push(json!({"buffer": 0, "byteOffset": 4 * data.len(), "byteLength": long}));
            data.extend(values);
            let mut accessor = json!({"bufferView": views.len() - 1, "componentType": 5126, "type": kind, "count": values.len() / width});
            if width == 3 {
                let ends = |ends: fn(f32, f32) -> f32| {
                    [0, 1, 2].map(|axis| values.iter().skip(axis).step_by(3).copied().reduce(ends).unwrap())
                };
                (accessor["min"], accessor["max"]) = (json!(ends(f32::min)), json!(ends(f32::max)));
            }
            accessors.push(accessor);
            views.len() - 1
        };
        // Corners of a box in rows of three: enough triangles to be a mesh.
        let meshes: Vec<_> = bones
            .iter()
            .map(|(bone, ..)| {
                let deep = more.filter(|_| *bone == "waist").unwrap_or(1.0);
                let (low, high) = match bone.split('.').next() {
                    Some("shin") => (-legs[1], thick),
                    Some("hips") if more.is_some() => (0.2 - tall, thick),
                    Some("foot" | "toe2") => (-0.3 * thick, 0.3 * thick),
                    _ => (-thick, thick),
                };
                let side = |set: bool| if set { thick } else { -thick };
                let corner = |i: usize| [side(i & 1 > 0), if i & 2 > 0 { high } else { low }, deep * side(i & 4 > 0)];
                let corners: Vec<f32> = [0, 1, 2, 3, 4, 5, 6, 7, 0].into_iter().flat_map(corner).collect();
                json!({"primitives": [{"attributes": {"POSITION": add(&corners, "VEC3", 3)}}]})
            })
            .collect();
        let mut animations = Vec::new();
        for (name, keys) in clips {
            let times = add(&keys.iter().map(|key| key[0]).collect::<Vec<_>>(), "SCALAR", 1);
            let speed = if *name == "walk" { 0.0 } else { 0.5 };
            let hips: Vec<f32> = keys.iter().flat_map(|key| undone([speed * key[0], key[1] * tall, 0.0])).collect();
            let turned = |k: usize, sign: f32, more: f32| {
                let half = |key: &Key| 0.5 * (sign * key[k] + more);
                keys.iter().flat_map(|key| [real::sinf(half(key)), 0.0, 0.0, real::cosf(half(key))]).collect::<Vec<_>>()
            };
            let (thigh, knee) = (add(&turned(3, 1.0, 0.0), "VEC4", 4), add(&turned(4, -1.0, 0.0), "VEC4", 4));
            let tracks = [
                (1, "translation", add(&hips, "VEC3", 3)),
                (1, "rotation", add(&turned(2, 1.0, -BACK), "VEC4", 4)),
                (3, "rotation", thigh),
                (6, "rotation", thigh),
                (4, "rotation", knee),
                (7, "rotation", knee),
                (9, "rotation", knee),
            ];
            let samplers: Vec<_> =
                tracks.iter().map(|(.., output)| json!({"input": times, "output": output})).collect();
            let channel = |(i, (node, path, _)): (usize, &(usize, &str, usize))| json!({"sampler": i, "target": {"node": node, "path": path}});
            let channels: Vec<_> = tracks.iter().enumerate().map(channel).collect();
            animations.push(json!({"name": name, "samplers": samplers, "channels": channels}));
        }
        let bytes: Vec<u8> = data.iter().flat_map(|number| number.to_le_bytes()).collect();
        let file = json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": (0..bones.len()).map(node).collect::<Vec<_>>(),
            "meshes": meshes,
            "buffers": [{"uri": "body.bin", "byteLength": bytes.len()}],
            "bufferViews": views, "accessors": accessors, "animations": animations,
        });
        read_gltf("body.gltf", file.to_string().as_bytes(), |_| Some(bytes.clone())).unwrap().model
    }

    /// What two ways to borrow a clip give to a body: the same keys, and new ones.
    fn borrowed(to: &Model, from: Body, name: &str, keys: &[Key]) -> [Arc<Rig>; 2] {
        ruled(to, from, name, keys, "")
    }

    /// The same for a graph that says something about the clip.
    fn ruled(to: &Model, from: Body, name: &str, keys: &[Key], rules: &str) -> [Arc<Rig>; 2] {
        let from = body(from, &[(name, keys)]);
        let mut library = Library::new();
        library.add("own", to).add("shared", to).share_clips("clips", &from);
        library.add_clips("own", "clips", &from).unwrap();
        [("shared", "clips_from = 'clips'"), ("own", "")].map(|(model, files)| {
            let graph = Graph::parse("graph.toml", &format!("{files}\n{rules}")).unwrap();
            library.rig_for(model, &graph, &mut Problems::default()).unwrap()
        })
    }

    fn is_plain(rig: &Rig) -> bool {
        rig.clips.iter().all(|clip| heights(rig, &clip.name) == heights(&plain(rig, &clip.name), &clip.name))
    }

    /// For each moment the height of the hips and that of the lowest point.
    fn heights(rig: &Rig, name: &str) -> Vec<[f32; 2]> {
        let clip = rig.clip(name).unwrap();
        let at = |i: usize| {
            let places = rig.sample(clip, clip.length * i as f32 / 60.0).places(&rig.skeleton);
            let points = rig.hull.iter().filter(|(bone, _)| *bone != 9).map(|(bone, point)| (places[*bone] * *point).y);
            [places[1].origin.y, points.fold(f32::INFINITY, f32::min)]
        };
        (0..=60).map(at).collect()
    }

    /// Without what brings a body to its floor.
    fn plain(rig: &Rig, name: &str) -> Rig {
        let mut rig = rig.clone();
        rig.clips = vec![Arc::new(rig.clip(name).unwrap().clone().lifted(None))];
        rig
    }

    /// To stand, to bow deeply, to kneel on all fours, to sit and to lie, in 3 s.
    fn down() -> Vec<Key> {
        let hold = |from, to, key: Key| [[from, key[1], key[2], key[3], key[4]], [to, key[1], key[2], key[3], key[4]]];
        let bows = [0.0, THIGHS, BACK, 0.7 - BACK, 0.7];
        let fours = [0.0, 0.26 / HIPS, BACK, -BACK, -BACK];
        let sits = [0.0, FLAT, 0.0, -BACK, 0.0];
        let lies = [0.0, FLAT, BACK, 0.0, 0.0];
        [
            hold(0.0, 0.7, STAND),
            hold(0.8, 1.05, bows),
            hold(1.2, 1.6, fours),
            hold(1.8, 2.4, sits),
            hold(2.6, 3.0, lies),
        ]
        .concat()
    }

    const SIZE: f32 = 0.5;
    const BACK: f32 = -std::f32::consts::FRAC_PI_2;
    /// The hips of the short one that stands, and how high they are in the clip when it lies. It is a little thicker than
    /// anything here tells.
    const HIPS: f32 = 0.445;
    const FLAT: f32 = 0.16 / HIPS;
    /// The same with the knees bent by 0.4 radians, and with 0.7 radians in both joints of a leg.
    const KNEES: f32 = (0.145 + 0.3 * 0.921_061) / HIPS;
    const THIGHS: f32 = (0.345 + 0.1 * 0.764_842_2) / HIPS;
    const STAND: Key = [0.0, 1.0, 0.0, 0.0, 0.0];

    #[test]
    fn a_tall_body_kneels_sits_and_lies_on_the_floor_with_the_clip_of_a_short_one() {
        let keys = down();
        for rig in borrowed(&body(TALL, &[]), SHORT, "drop", &keys) {
            let now = heights(&rig, "drop");
            for (from, to, high) in [(0, 3, 0.965), (17, 20, 0.847_421), (25, 31, 0.55), (37, 47, 0.05), (53, 60, 0.05)]
            {
                for (i, [hips, low]) in now.iter().enumerate().take(to + 1).skip(from) {
                    assert!((hips - high).abs() < 1e-4 && low.abs() < 1e-4, "{i}: {hips} {low}");
                }
            }
            // A sudden change is spread over two keys.
            let old = heights(&plain(&rig, "drop"), "drop");
            let up = |i: usize| now[i][0] - old[i][0];
            assert!((1..60).all(|i| (up(i - 1) - 2.0 * up(i) + up(i + 1)).abs() < 0.6));
            // Only the height differs.
            let (clip, old) = (rig.clip("drop").unwrap(), plain(&rig, "drop"));
            for i in 0..=30 {
                let time = clip.length * i as f32 / 30.0;
                let (mut a, b) = (rig.sample(clip, time), old.sample(&old.clips[0], time));
                // Up is ahead for its parent.
                let away = b.bones[1].position - a.bones[1].position;
                assert!(away.x.abs() < 1e-6 && away.y.abs() < 1e-6, "{away:?}");
                a.bones[1].position = b.bones[1].position;
                assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn a_tail_and_a_cloak_do_not_hold_a_body_up_but_toes_and_the_waist_do() {
        for rig in borrowed(&body(Body { more: Some(1.6), ..TALL }, &[]), SHORT, "drop", &down()) {
            let now = heights(&rig, "drop").iter().map(|[hips, _]| *hips).collect::<Vec<_>>();
            // Straight, on the knees, with the toes pointing down, and on the waist with the tail in the floor.
            for (i, high) in [(3, 0.965), (26, 0.55), (42, 0.09), (57, 0.08)] {
                assert!((now[i] - high).abs() < 1e-4, "{i}: {} and not {high}", now[i]);
            }
        }
    }

    #[test]
    fn a_pack_on_the_back_sinks_in_before_the_body_hovers() {
        for rig in borrowed(&body(Body { more: Some(10.0), ..TALL }, &[]), SHORT, "drop", &down()) {
            let hips = heights(&rig, "drop")[57][0];
            assert!((0.05..0.12).contains(&hips), "the pack is 0.5 deep: {hips}");
        }
    }

    #[test]
    fn a_part_of_a_body_is_not_brought_to_the_floor() {
        for lost in [["foot.l", "foot.r"], ["hips", ""]] {
            let mut part = body(TALL, &[]);
            part.nodes.iter_mut().filter(|node| lost.contains(&&*node.name)).for_each(|node| node.mesh = None);
            assert!(borrowed(&part, SHORT, "drop", &down()).iter().all(|rig| is_plain(rig)), "{lost:?}");
        }
    }

    #[test]
    fn clips_whose_floor_is_not_at_the_origin_lie_as_high() {
        for rig in borrowed(&body(TALL, &[]), Body { sunk: 0.1, ..SHORT }, "drop", &down()) {
            for i in [3, 26, 42, 57] {
                assert!(heights(&rig, "drop")[i][1].abs() < 1e-4, "{i}: {:?}", heights(&rig, "drop")[i]);
            }
        }
    }

    #[test]
    fn each_body_with_the_same_bones_lies_on_its_own_back() {
        let from = body(SHORT, &[("lie", &[[0.0, FLAT, BACK, 0.0, 0.0], [1.0, FLAT, BACK, 0.0, 0.0]])]);
        let [bare, own] = [false, true].map(|skin| body(Body { skin, ..TALL }, &[]));
        let mut library = Library::new();
        library.add("bare", &bare).add("own", &own).share_clips("clips", &from);
        let graph = Graph::parse("graph.toml", "clips_from = 'clips'").unwrap();
        let [bare, own] = ["bare", "own"].map(|name| library.rig_for(name, &graph, &mut Problems::default()).unwrap());
        assert!(bare.clips[0].shares_keys_with(&own.clips[0]));
        assert!(heights(&own, "lie").iter().all(|[_, low]| low.abs() < 1e-4));
        let hips = bare.sample(&bare.clips[0], 0.0).position(&bare.skeleton, 1).y;
        assert!((hips - FLAT * 0.965).abs() < 1e-5, "nothing is known about its thickness: {hips}");
    }

    #[test]
    fn a_jump_keeps_its_height_and_who_comes_out_of_the_ground_starts_below() {
        let bent = |time| [time, THIGHS, 0.0, 0.7, 0.7];
        let high = |time| [time, 1.8, 0.0, 0.7, 0.7];
        let keys = [bent(0.0), bent(0.5), high(0.8), high(1.5), bent(1.8), bent(2.0)];
        for rig in borrowed(&body(TALL, &[]), SHORT, "jump", &keys) {
            let (now, old) = (heights(&rig, "jump"), heights(&plain(&rig, "jump"), "jump"));
            assert!((now[35][0] - 1.8 * 0.965).abs() < 1e-4 && now[35] == old[35], "{:?} {:?}", now[35], old[35]);
            // What the floor asked for goes away in the air, and not at once.
            let shift = |i: usize| now[i][0] - old[i][0];
            assert!(shift(0) < -0.04 && (1..=60).all(|i| (shift(i) - shift(i - 1)).abs() < 0.15 * shift(0).abs()));
        }
        for rig in
            borrowed(&body(TALL, &[]), SHORT, "grave", &[[0.0, -3.0, BACK, 0.0, 0.0], [1.0, -3.0, BACK, 0.0, 0.0]])
        {
            assert!(heights(&rig, "grave")[30][1] < -1.5);
        }
    }

    #[test]
    fn who_sits_down_at_once_is_brought_to_the_floor_in_steps() {
        let sits = |time| [time, FLAT, 0.0, -BACK, 0.0];
        let keys = [STAND, [1.0, 1.0, 0.0, 0.0, 0.0], sits(31.0 / 30.0), sits(2.0)];
        for rig in borrowed(&body(TALL, &[]), SHORT, "drop", &keys) {
            let (now, old) = (heights(&rig, "drop"), heights(&plain(&rig, "drop"), "drop"));
            let shift = |i: usize| now[i][0] - old[i][0];
            let whole = shift(60) - shift(0);
            let most = (1..=60).map(|i| ((shift(i) - shift(i - 1)) / whole).abs()).fold(0.0, f32::max);
            assert!(whole.abs() > 0.2 && most < 0.55, "{whole} {most}");
            // The clip is fast itself, so there is no other limit.
            assert!(now[..29].iter().chain(&now[33..]).all(|[_, low]| low.abs() < 1e-4), "{:?}", &now[24..36]);
        }
    }

    #[test]
    fn who_swims_has_no_floor() {
        for name in ["swim_idle", "Armature|Floating", "DiveDeep"] {
            assert!(borrowed(&body(TALL, &[]), SHORT, name, &down()).iter().all(|rig| is_plain(rig)), "{name}");
        }
    }

    #[test]
    fn a_word_that_only_ends_like_to_dive_keeps_its_floor() {
        for name in ["nosedive", "aswim"] {
            assert!(!borrowed(&body(TALL, &[]), SHORT, name, &down()).iter().any(|rig| is_plain(rig)), "{name}");
        }
    }

    #[test]
    fn a_graph_says_that_a_clip_has_a_floor_or_has_none() {
        let said = |name: &str, rules: &str| {
            let rigs = ruled(&body(TALL, &[]), SHORT, name, &down(), rules);
            rigs.map(|rig| (is_plain(&rig), tell(&body(TALL, &[]), &rig, None)))
        };
        for (plain, lines) in said("Drown", "[clips.drown]\nfloor = false") {
            assert!(plain && lines == ["clip `Drown` has no floor, as the graph says `floor = false`"], "{lines:?}");
        }
        for (plain, lines) in said("dive_roll", "") {
            assert!(plain && lines.len() == 1, "{lines:?}");
            assert!(lines[0].contains("`dive_roll`") && lines[0].contains("the word `dive`"), "{lines:?}");
            assert!(lines[0].contains("`[clips.dive_roll]` with `floor = true`"), "{lines:?}");
        }
        for (name, rules) in [("dive_roll", "[clips.dive_roll]\nfloor = true"), ("drown", "[clips.drown]\nonce = true")]
        {
            assert!(said(name, rules).iter().all(|(plain, lines)| !plain && lines.is_empty()), "{name}");
        }
        // As the floor of the clip that has always had one.
        let [there, here] = [("roll", ""), ("dive_roll", "[clips.dive_roll]\nfloor = true")]
            .map(|(name, rules)| heights(&ruled(&body(TALL, &[]), SHORT, name, &down(), rules)[0], name));
        assert_eq!(there, here);
    }

    #[test]
    fn the_report_of_a_model_names_the_clips_without_a_floor() {
        let hero = body(TALL, &[]);
        let mut library = Library::new();
        library.add("hero", &hero).share_clips("clips", &body(SHORT, &[("swim", &down()), ("drop", &down())]));
        library.add_graph("hero", "graph.toml", "clips_from = 'clips'\n[states.a]\nclip = 'swim'").unwrap();
        let text = library.review_model("hero", "hero", &hero, &Default::default()).unwrap();
        assert!(text.contains("clip `swim` has no floor") && !text.contains("clip `drop` has no floor"), "{text}");
    }

    #[test]
    fn one_graph_does_not_take_the_floor_from_another() {
        let mut library = Library::new();
        library.add("hero", &body(TALL, &[])).share_clips("clips", &body(SHORT, &[("drown", &down())]));
        let plain = ["[clips.drown]\nfloor = false", "", "[clips.drown]\nfloor = false"].map(|rules| {
            let graph = Graph::parse("graph.toml", &format!("clips_from = 'clips'\n{rules}")).unwrap();
            is_plain(&library.rig_for("hero", &graph, &mut Problems::default()).unwrap())
        });
        assert_eq!(plain, [true, false, true]);
    }

    #[test]
    fn a_graph_that_names_no_clip_with_its_floor_hears_of_the_closest() {
        let mut library = Library::new();
        library.add("hero", &body(TALL, &[])).share_clips("clips", &body(SHORT, &[("drown", &down())]));
        let text = "clips_from = 'clips'\n[states.a]\nclip = 'drown'\n[clips.drwon]\nfloor = false";
        library.add_graph("hero", "graph.toml", text).unwrap();
        let faults = library.check("hero", "hero").unwrap_err();
        assert!(faults.len() == 1 && faults[0].cause.contains("no clip `drwon`"), "{faults:?}");
        assert!(faults[0].fix.contains("`drown`") && faults[0].line == 4, "{faults:?}");
    }

    #[test]
    fn a_limb_that_goes_through_the_floor_for_a_moment_does_not_throw_the_body_up() {
        // Who lies on the back kicks downwards, and the long shins here would lift the hips by their length.
        let lies = |time, knees| [time, FLAT, BACK, 0.0, knees];
        let keys = [lies(0.0, 0.0), lies(0.9, 0.0), lies(1.0, BACK), lies(1.1, 0.0), lies(2.0, 0.0)];
        for rig in borrowed(&body(TALL, &[]), SHORT, "kick", &keys) {
            let hips = heights(&rig, "kick").iter().map(|[hips, _]| *hips).collect::<Vec<_>>();
            let fastest = (1..=60).map(|i| (hips[i] - hips[i - 1]).abs()).fold(0.0, f32::max);
            assert!(fastest <= FASTEST * 0.965 / 30.0 + 1e-4 && fastest > 0.04, "{fastest}");
            assert!((0..=60).filter(|i| !(26..=34).contains(i)).all(|i| (hips[i] - 0.05).abs() < 1e-4), "{hips:?}");
            assert!((0.1..0.35).contains(&hips[30]), "it is lifted as far as there is time: {}", hips[30]);
        }
        // A loop that begins and ends in the kick has as little time at its start as at its end.
        let keys = [lies(0.0, BACK), lies(0.1, 0.0), lies(1.2, 0.0), lies(1.4, BACK), lies(2.0, BACK)];
        for rig in borrowed(&body(TALL, &[]), SHORT, "kick", &keys) {
            let hips = heights(&rig, "kick");
            assert!((hips[0][0] - hips[60][0]).abs() < 1e-5 && hips[50][0] > hips[0][0] + 0.05, "{hips:?}");
        }
    }

    #[test]
    fn nothing_changes_faster_than_allowed_and_a_loop_closes() {
        let line = |all: [f32; 9], closed| slowed(all.to_vec(), 0.25, closed);
        let peak = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0];
        assert_eq!(line(peak, false), [0.0, 0.0, 0.0, 0.25, 0.5, 0.25, 0.0, 0.0, 0.0]);
        let calm = [0.0, 0.25, 0.5, 0.75, 1.0, 0.75, 0.75, 0.5, 0.5];
        assert_eq!(line(calm, false), calm);
        let open = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.75, 0.75, 0.75];
        assert_eq!(line(open, true), open, "ends that are apart stay so");
        let hole = [1.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        assert_eq!(line(hole, false), [0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0, 1.0, 1.0]);
        assert_eq!(line(hole, true), [0.25, 0.0, 0.25, 0.5, 0.75, 1.0, 0.75, 0.5, 0.25]);
    }

    #[test]
    fn who_stands_on_bent_legs_neither_shakes_nor_gets_further_from_the_floor() {
        // The thigh is a third of the shin there and longer than it here, so both ways to bend need another height.
        let knees = |time| [time, KNEES, 0.0, 0.0, 0.4];
        let thighs = |time| [time, THIGHS, 0.0, 0.7, 0.7];
        let straight = |time| [time, 1.0, 0.0, 0.0, 0.0];
        let at = |frame: f32| frame / 30.0;
        // At once, as a way between them would need a third height.
        let mostly_thighs =
            [thighs(0.0), thighs(at(7.0)), knees(at(8.0)), knees(at(12.0)), thighs(at(13.0)), thighs(2.0)];
        let mostly_knees =
            [knees(0.0), knees(at(6.0)), straight(at(7.0)), straight(at(13.0)), knees(at(14.0)), knees(2.0)];
        let rigs = [mostly_thighs, mostly_knees].map(|keys| borrowed(&body(TALL, &[]), SHORT, "step", &keys));
        for rig in rigs.concat() {
            let (now, old) = (heights(&rig, "step"), heights(&plain(&rig, "step"), "step"));
            let furthest = |all: &[[f32; 2]]| all.iter().map(|[_, low]| low.abs()).fold(0.0, f32::max);
            assert!(furthest(&now) <= furthest(&old) + 1e-4, "{} {}", furthest(&now), furthest(&old));
            assert!((now[0][1]).abs() < 0.7 * old[0][1].abs(), "{:?} {:?}", now[0], old[0]);
            let shift = |i: usize| now[i][0] - old[i][0];
            for i in 1..=60 {
                assert!((shift(i) - shift(i - 1)).abs() < 0.005, "{i}: {} {}", shift(i - 1), shift(i));
            }
            assert!((shift(0) - shift(60)).abs() < 1e-5, "the loop closes");
        }
    }

    #[test]
    fn a_walk_goes_as_fast_and_steps_when_its_keys_do() {
        let keys = [0.6, -0.6, 0.6].map(|thigh| [0.5 - thigh / 1.2, 0.95, 0.0, thigh, 0.4 + 0.3 * thigh]);
        let keys = [keys[0], keys[1], [2.0, keys[2][1], 0.0, 0.6, keys[2][4]]];
        for rig in borrowed(&body(TALL, &[]), SHORT, "walk", &keys) {
            let old = plain(&rig, "walk");
            let (own, keys) = (rig.clip("walk").unwrap(), &old.clips[0]);
            assert!(rig.pace("walk").is_some() && rig.pace("walk") == old.measure(keys));
            let way = rig.way(own).unwrap();
            assert_eq!(
                (way, rig.stance(own, way), rig.steps(own)),
                (old.way(keys).unwrap(), old.stance(keys, way), old.steps(keys))
            );
        }
    }

    #[test]
    fn the_same_body_plays_the_clip_as_it_is_even_without_a_tail() {
        let keys = [STAND, [1.0, FLAT, BACK, 0.0, 0.0]];
        let mut tailless = body(Body { skin: true, ..SHORT }, &[]);
        tailless.nodes[9].name = "stump".into();
        for to in [body(Body { skin: true, ..SHORT }, &[]), tailless] {
            assert!(borrowed(&to, SHORT, "drop", &keys).iter().all(|rig| is_plain(rig)));
        }
    }

    #[test]
    fn the_outermost_points_know_how_low_a_skin_is() {
        let rig = Rig::of(crate::mannequin());
        let places = rig.skeleton.rest.places(&rig.skeleton);
        let low = rig.hull.iter().map(|(bone, point)| (places[*bone] * *point).y).fold(f32::INFINITY, f32::min);
        assert!((0.0..0.005).contains(&low), "{low}");
        assert!(rig.hull.len() < 23 * 26 && Rig::of(&body(SHORT, &[])).hull.is_empty());
    }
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

    /// A number for all that is printed of some values without a lift, which gives each bit of a float.
    fn digest(value: &impl std::fmt::Debug) -> u64 {
        let bytes = format!("{value:?}").replace(", lift: None", "").into_bytes();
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
        let (made, _) = clips_with_scale(&own, &Rig::of(&other), false)?;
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
