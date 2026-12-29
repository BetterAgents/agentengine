//! Clips of one skeleton for another one.
use crate::clip::{Clip, Lift, Seat};
use crate::rig::{Rig, side};
use crate::skeleton::{Skeleton, plain};
use crate::space::By;
use crate::space::{self, conjugate, direction, turn, turn_to};
use agentengine_assets::{Interpolation, Path};
use agentengine_core::math::real;
use agentengine_core::{Basis, Fault, Quat, Result, Transform3D, Vec3};
use std::sync::Arc;

/// Keys per second of a clip that had to be made again.
const RATE: f32 = 30.0;

/// Of all bones of a clip that had to be made again. At four floats per rotation this limits its new tracks to 64 MiB.
const SAMPLES: usize = 4 * 1024 * 1024;

/// Half a second of such keys.
const WINDOW: usize = 15;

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
    let moved = |bone: usize| from.clips.iter().any(|clip| clip.moves(bone));
    let any_bone = (0..from.skeleton.len()).any(|bone| moved(bone) && carries(&from.skeleton, &pairs, bone));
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
    if !any_bone || same(&from.skeleton, &to.skeleton, &pairs, |bone| whole || moved(bone)) {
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
    let mut used = vec![false; from.morphs.len()];
    let mut pairs = Vec::new();
    let mut left = Vec::new();
    for (target, name) in to.morphs.iter().enumerate() {
        if let Some(&source) = moving.iter().find(|&&i| !used[i] && from.morphs[i] == *name) {
            pairs.push((source, target));
            used[source] = true;
        } else {
            left.push((target, name));
        }
    }
    if !left.is_empty() {
        let names: Vec<_> = moving.iter().map(|&i| (i, crate::face::key(&from.morphs[i]))).collect();
        for (target, name) in left {
            let key = crate::face::key(name);
            let best =
                names.iter().filter(|(_, k)| *k == key).min_by_key(|(i, _)| (used[*i], from.morphs[*i] != *name));
            if let Some(&(source, _)) = best {
                pairs.push((source, target));
                used[source] = true;
            }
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
    for bone in (0..source.len()).filter(|bone| from.clips.iter().any(|clip| clip.moves(*bone))) {
        let Some(target) = bones[bone] else {
            // An absent finger can be ignored. A helper above the head has to be folded into its keys.
            if carries(source, &pairs, bone) {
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
    let pairs = pairs(&from.skeleton, to);
    let bones = from.skeleton.bones.iter().enumerate();
    let lost = bones.filter(|(bone, own)| {
        role(&own.name).is_some_and(|(role, _)| needed.contains(&role))
            && !pairs.contains(&Some(*bone))
            && from.clips.iter().any(|clip| clip.moves(*bone))
    });
    lost.map(|(_, own)| &*own.name).collect()
}

/// A source bone can move a mapped bone either directly or through its children.
fn carries(source: &Skeleton, pairs: &[Option<usize>], bone: usize) -> bool {
    pairs.iter().flatten().any(|&mapped| source.is_below(mapped, bone))
}

/// For each bone of `to` the one of `from` that does the same.
fn pairs(from: &Skeleton, to: &Skeleton) -> Vec<Option<usize>> {
    let mut found: Vec<Option<usize>> = to.bones.iter().map(|bone| from.find(&bone.name)).collect();
    // Other tools have other words for the same parts of a body.
    for (i, bone) in to.bones.iter().enumerate() {
        let Some(role) = role(&bone.name).filter(|_| found[i].is_none()) else { continue };
        let same =
            (0..from.len()).find(|k| self::role(&from.bones[*k].name) == Some(role) && !found.contains(&Some(*k)));
        found[i] = same;
    }
    found
}

/// The part of a body that a bone is, and its side.
fn role(name: &str) -> Option<(&'static str, Option<usize>)> {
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
    let words = ["thumb", "index", "middle", "ring", "pinky", "little", "finger", "toe", "ball"];
    let limb = |bone: usize| matches!(role(&skeleton.bones[bone].name), Some(("hand" | "foot", _)));
    words.iter().any(|word| name.contains(word)) && (0..skeleton.len()).any(|k| limb(k) && skeleton.is_below(bone, k))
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
        Self { from, to, pairs, facing, from_rest, to_rest, hips }
    }

    fn remake(&self, clip: &Clip) -> Result<Clip> {
        let mut made = Clip::empty(&clip.name, clip.length);
        made.events.clone_from(&clip.events);
        if !(0..self.from.len()).any(|bone| clip.moves(bone) && carries(self.from, &self.pairs, bone)) {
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
    /// The bone of `from` that is highest at rest, such as the head.
    top: usize,
    /// How high its hips and its top are at rest.
    tall: [f32; 2],
    /// The skin of `to`, for each bone with that of `from`. A file with clips often has no skin, so each point stands
    /// beside a guess of where it is there.
    skin: Vec<(usize, Option<usize>, Vec<[Vec3; 2]>)>,
    /// The lowest points there and here at rest.
    rest: [f32; 2],
}

impl<'a> Ground<'a> {
    /// `None` if the bodies are the same as far as the clips touch them, or if this one has no skin.
    pub(crate) fn new(from: &'a Rig, to: &'a Rig) -> Option<Self> {
        let (there, here) = (&*from.skeleton, &*to.skeleton);
        let pairs = pairs(there, here);
        let moved = |bone: usize| from.clips.iter().any(|clip| clip.moves(bone));
        if to.hull.is_empty() || same(there, here, &pairs, moved) {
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
        // A tail or a cape that the other body lacks may sink in, or it would hold this one up. A second bone of the
        // back leads to a bone that both have, and fingers and toes belong to a hand or a foot.
        let holds = |bone: usize| {
            let mut both = (0..here.len()).filter(|both| pairs[*both].is_some());
            both.any(|both| here.is_below(both, bone)) || digit(here, bone)
        };
        let mut skin: Vec<(usize, Option<usize>, Vec<[Vec3; 2]>)> = Vec::new();
        for &(bone, point) in to.hull.iter().filter(|(bone, _)| holds(*bone)) {
            if skin.last().is_none_or(|(last, ..)| *last != bone) {
                skin.push((bone, pairs[bone], Vec::new()));
            }
            // A limb is as long as its bone.
            let mut below = here.children(bone).filter(|child| pairs[*child].is_some());
            let mut guess = point.by(thick);
            if let (Some(source), Some(child), None) = (pairs[bone], below.next(), below.next()) {
                let long = space::length(place(there, pairs[child]?) - place(there, source));
                let own = space::length(place(here, child) - place(here, bone));
                let way = direction(here.rest.bones[child].position, Vec3::ZERO);
                if own > 1e-4 {
                    guess += way.by(space::dot(point, way) * (long / own - thick));
                }
            }
            skin.last_mut()?.2.push([guess, point]);
        }
        let tall = [high(source), high(top)];
        let mut ground = Self { from, to, hips, source, size, top, tall, skin, rest: [0.0; 2] };
        ground.rest = ground.lowest(&there.rest.places(there), &here.rest.places(here));
        ground.rest.iter().all(|low| low.is_finite()).then_some(ground)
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

    /// Give what was made of a clip the floor of its body.
    pub(crate) fn seek(ground: Option<&Self>, clip: &Clip, made: Clip) -> Clip {
        let lift = ground.and_then(|ground| ground.lift(clip, &made));
        made.lifted(lift)
    }

    fn lift(&self, clip: &Clip, made: &Clip) -> Option<Lift> {
        let (there, here) = (&*self.from.skeleton, &*self.to.skeleton);
        let bone = std::iter::successors(Some(self.hips), |bone| here.bones[*bone].parent).find(|b| made.shifts(*b))?;
        let keys = (clip.length * RATE).ceil().max(1.0) as usize;
        if !clip.length.is_finite() || keys >= SAMPLES / there.len().max(here.len()) || self.tall[1] <= 0.0 {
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
            let high = |bone: usize| theirs[bone].origin.y;
            let [hips, top] = [high(self.source) / self.tall[0], high(self.top) / self.tall[1]];
            // The floor holds a body even where its skin sinks in. Only one whose bones are below comes out of the ground.
            let bones = || self.skin.iter().filter_map(|(_, bone, _)| bone.map(high)).fold(f32::INFINITY, f32::min);
            // A guess is not better than this, and it is worse to hover than to stand a little low.
            let gap = low[0] - self.rest[0] - 0.05 * self.tall[0];
            let gap = if gap < 0.0 { (bones() + 0.25 * self.tall[0]).min(0.0) } else { gap };
            // Low down with the head or with the hips. Who crouches still stands.
            let lies = 1.0 - smooth((top.min(1.5 * hips) - 0.6) / 0.2);
            samples.push(Sample {
                up: self.rest[1] + self.size * gap - low[1],
                lies,
                on_floor: hips <= 1.0 && gap <= 0.0 && lies < 0.5,
                above: here.bones[bone].parent.map(|parent| places[parent].basis.inverse()),
            });
        }
        // To follow each foot would shake the hips. So who stands gets the mean of what the floor asks for in the half
        // second before and after, as long as no moment is further off than it was.
        let closed = (samples[0].up - samples[keys].up).abs() < 0.01 * self.size * self.tall[0];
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
        let ways = samples.iter().enumerate().map(|(i, sample)| {
            // The ends stay, so that a loop closes.
            let near = if i == 0 || i == keys { [i, i] } else { [i - 1, i + 1] };
            let soft = 0.5 * sample.up + 0.25 * (samples[near[0]].up + samples[near[1]].up);
            let even = mean(i).max(most - worst).min(least + worst);
            let up = Vec3::new(0.0, sample.lies * soft + (1.0 - sample.lies) * even, 0.0);
            sample.above.map_or(up, |above| above * up)
        });
        Some(Lift { bone, ways: ways.collect() })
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
    fn body(legs: [f32; 2], thick: f32, skin: bool, clips: &[(&str, &[Key])]) -> Model {
        built(legs, thick, skin, clips, false)
    }

    /// `more` adds bones that the other body lacks: a waist that is thicker than the hips, a tail, a spur at a foot and
    /// toes.
    fn built(legs: [f32; 2], thick: f32, skin: bool, clips: &[(&str, &[Key])], more: bool) -> Model {
        let tall = legs[0] + legs[1] + 0.3 * thick;
        let (waist, up) = if more { (8, 0.3) } else { (0, 0.6) };
        let mut bones = vec![
            ("hips", None, [0.0, tall, 0.0]),
            ("head", Some(waist), [0.0, up, 0.0]),
            ("thigh.l", Some(0), [-thick, 0.0, 0.0]),
            ("shin.l", Some(2), [0.0, -legs[0], 0.0]),
            ("foot.l", Some(3), [0.0, -legs[1], 0.0]),
            ("thigh.r", Some(0), [thick, 0.0, 0.0]),
            ("shin.r", Some(5), [0.0, -legs[0], 0.0]),
            ("foot.r", Some(6), [0.0, -legs[1], 0.0]),
        ];
        if more {
            bones.push(("waist", Some(0), [0.0, 0.3, 0.0]));
            bones.push(("tail", Some(0), [0.0, 0.0, -5.0 * thick]));
            bones.push(("toe.l", Some(4), [0.0, 0.0, 2.0 * thick]));
            bones.push(("toe.r", Some(7), [0.0, 0.0, 2.0 * thick]));
            bones.push(("spur", Some(7), [0.0, 0.0, 6.0 * thick]));
        }
        let node = |i: usize| {
            let mut node = json!({"name": bones[i].0, "translation": bones[i].2});
            let below: Vec<_> = (0..bones.len()).filter(|child| bones[*child].1 == Some(i)).collect();
            if !below.is_empty() {
                node["children"] = json!(below);
            }
            if skin {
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
                let deep = if *bone == "waist" { 1.6 } else { 1.0 };
                let (low, high) = match bone.split('.').next() {
                    Some("shin") => (-legs[1], thick),
                    Some("foot" | "toe") => (-0.3 * thick, 0.3 * thick),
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
            let hips: Vec<f32> = keys.iter().flat_map(|key| [speed * key[0], key[1] * tall, 0.0]).collect();
            let turned = |k: usize, sign: f32| {
                let half = |key: &Key| sign * 0.5 * key[k];
                keys.iter().flat_map(|key| [real::sinf(half(key)), 0.0, 0.0, real::cosf(half(key))]).collect::<Vec<_>>()
            };
            let mut tracks =
                vec![(0, "translation", add(&hips, "VEC3", 3)), (0, "rotation", add(&turned(2, 1.0), "VEC4", 4))];
            let (thigh, knee) = (add(&turned(3, 1.0), "VEC4", 4), add(&turned(4, -1.0), "VEC4", 4));
            tracks.extend([
                (2, "rotation", thigh),
                (5, "rotation", thigh),
                (3, "rotation", knee),
                (6, "rotation", knee),
            ]);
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
    fn borrowed(to: &Model, name: &str, keys: &[Key]) -> [Arc<Rig>; 2] {
        // Short, fat and without a skin.
        let from = body([0.2, 0.2], 0.15, false, &[(name, keys)]);
        let mut library = Library::new();
        library.add("own", to).add("shared", to).share_clips("clips", &from);
        library.add_clips("own", "clips", &from).unwrap();
        let graph = Graph::parse("graph.toml", "clips_from = 'clips'").unwrap();
        let shared = library.rig_for("shared", &graph, &mut Problems::default()).unwrap();
        [shared, Arc::new(library.rig("own").unwrap().clone())]
    }

    fn tall() -> Model {
        body([0.5, 0.45], 0.05, true, &[])
    }

    /// For each moment the height of the hips and that of the lowest point.
    fn heights(rig: &Rig, name: &str) -> Vec<[f32; 2]> {
        let clip = rig.clip(name).unwrap();
        let at = |i: usize| {
            let places = rig.sample(clip, clip.length * i as f32 / 60.0).places(&rig.skeleton);
            let points = rig.hull.iter().map(|(bone, point)| (places[*bone] * *point).y);
            [places[0].origin.y, points.fold(f32::INFINITY, f32::min)]
        };
        (0..=60).map(at).collect()
    }

    /// Without what brings a body to its floor.
    fn plain(rig: &Rig, name: &str) -> Rig {
        let mut rig = rig.clone();
        rig.clips = vec![Arc::new(rig.clip(name).unwrap().clone().lifted(None))];
        rig
    }

    /// To stand, to kneel on all fours, to sit and to lie, in 3 s.
    fn down() -> Vec<Key> {
        let hold = |from, to, key: Key| [[from, key[1], key[2], key[3], key[4]], [to, key[1], key[2], key[3], key[4]]];
        let fours = [0.0, 0.36 / HIPS, BACK, -BACK, -BACK];
        let sits = [0.0, FLAT, 0.0, -BACK, 0.0];
        let lies = [0.0, FLAT, BACK, 0.0, 0.0];
        [hold(0.0, 0.8, STAND), hold(1.0, 1.6, fours), hold(1.8, 2.4, sits), hold(2.6, 3.0, lies)].concat()
    }

    const BACK: f32 = -std::f32::consts::FRAC_PI_2;
    /// The hips of the short one that stands, and how high they are in the clip when it lies. It is a little thicker than
    /// anything here tells.
    const HIPS: f32 = 0.445;
    const FLAT: f32 = 0.16 / HIPS;
    /// The same with the knees bent by one radian, and with 1.2 radians in both joints of a leg.
    const KNEES: f32 = (0.245 + 0.2 * 0.540_302_3) / HIPS;
    const THIGHS: f32 = (0.245 + 0.2 * 0.362_357_75) / HIPS;
    const STAND: Key = [0.0, 1.0, 0.0, 0.0, 0.0];

    #[test]
    fn a_tall_body_kneels_sits_and_lies_on_the_floor_with_the_clip_of_a_short_one() {
        let keys = down();
        for rig in borrowed(&tall(), "drop", &keys) {
            let now = heights(&rig, "drop");
            for (from, to, high) in [(0, 6, 0.965), (21, 31, 0.55), (37, 47, 0.05), (53, 60, 0.05)] {
                for (i, [hips, low]) in now.iter().enumerate().take(to + 1).skip(from) {
                    assert!((hips - high).abs() < 1e-4 && low.abs() < 1e-4, "{i}: {hips} {low}");
                }
            }
            // A sudden change is spread over two keys.
            let old = heights(&plain(&rig, "drop"), "drop");
            let up = |i: usize| now[i][0] - old[i][0];
            assert!((1..60).all(|i| (up(i - 1) - 2.0 * up(i) + up(i + 1)).abs() < 0.4));
            // Only the height differs.
            let (clip, old) = (rig.clip("drop").unwrap(), plain(&rig, "drop"));
            for i in 0..=30 {
                let time = clip.length * i as f32 / 30.0;
                let (mut a, b) = (rig.sample(clip, time), old.sample(&old.clips[0], time));
                a.bones[0].position.y = b.bones[0].position.y;
                assert_eq!(a, b);
            }
        }
    }

    #[test]
    fn a_tail_does_not_hold_a_body_up_but_toes_and_the_waist_do() {
        for rig in borrowed(&built([0.5, 0.45], 0.05, true, &[], true), "drop", &down()) {
            let now = heights(&rig, "drop").iter().map(|[hips, _]| *hips).collect::<Vec<_>>();
            // Straight, on the knees, with the toes pointing down, and on the waist with the tail in the floor.
            for (i, high) in [(3, 0.965), (26, 0.55), (42, 0.15), (57, 0.08)] {
                assert!((now[i] - high).abs() < 1e-4, "{i}: {} and not {high}", now[i]);
            }
        }
    }

    #[test]
    fn each_body_with_the_same_bones_lies_on_its_own_back() {
        let from =
            body([0.2, 0.2], 0.15, false, &[("lie", &[[0.0, FLAT, BACK, 0.0, 0.0], [1.0, FLAT, BACK, 0.0, 0.0]])]);
        let mut thin = body([0.5, 0.45], 0.05, true, &[]);
        thin.nodes.iter_mut().for_each(|node| node.mesh = None);
        let thick = tall();
        let mut library = Library::new();
        library.add("thin", &thin).add("thick", &thick).share_clips("clips", &from);
        let graph = Graph::parse("graph.toml", "clips_from = 'clips'").unwrap();
        let [bare, own] =
            ["thin", "thick"].map(|name| library.rig_for(name, &graph, &mut Problems::default()).unwrap());
        assert!(bare.clips[0].shares_keys_with(&own.clips[0]));
        assert!(heights(&own, "lie").iter().all(|[_, low]| low.abs() < 1e-4));
        let hips = bare.sample(&bare.clips[0], 0.0).position(&bare.skeleton, 0).y;
        assert!((hips - FLAT * 0.965).abs() < 1e-5, "nothing is known about its thickness: {hips}");
    }

    #[test]
    fn a_jump_keeps_its_height_and_who_comes_out_of_the_ground_starts_below() {
        let bent = |time| [time, THIGHS, 0.0, 1.2, 1.2];
        let high = |time| [time, 1.8, 0.0, 1.2, 1.2];
        let keys = [bent(0.0), bent(0.5), high(0.8), high(1.5), bent(1.8), bent(2.0)];
        for rig in borrowed(&tall(), "jump", &keys) {
            let (now, old) = (heights(&rig, "jump"), heights(&plain(&rig, "jump"), "jump"));
            assert!((now[35][0] - 1.8 * 0.965).abs() < 1e-4 && now[35] == old[35], "{:?} {:?}", now[35], old[35]);
            // What the floor asked for goes away in the air, and not at once.
            let shift = |i: usize| now[i][0] - old[i][0];
            assert!(shift(0) < -0.04 && (1..=60).all(|i| (shift(i) - shift(i - 1)).abs() < 0.006));
        }
        for rig in borrowed(&tall(), "grave", &[[0.0, -2.0, BACK, 0.0, 0.0], [1.0, -2.0, BACK, 0.0, 0.0]]) {
            assert!(heights(&rig, "grave")[30][1] < -1.5);
        }
    }

    #[test]
    fn who_stands_on_bent_legs_neither_shakes_nor_gets_further_from_the_floor() {
        // The thigh is as long as the shin there and longer here, so both ways to bend need another height.
        let knees = |time| [time, KNEES, 0.0, 0.0, 1.0];
        let thighs = |time| [time, THIGHS, 0.0, 1.2, 1.2];
        let at = |frame: f32| frame / 30.0;
        // At once, as a way between them would need a third height.
        let mostly_thighs =
            [thighs(0.0), thighs(at(6.0)), knees(at(7.0)), knees(at(13.0)), thighs(at(14.0)), thighs(2.0)];
        let mostly_knees = [knees(0.0), knees(0.2), thighs(0.25), thighs(0.45), knees(0.5), knees(2.0)];
        let rigs = [mostly_thighs, mostly_knees].map(|keys| borrowed(&tall(), "step", &keys));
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
    fn the_pace_of_a_walk_is_that_of_its_keys() {
        let keys = [0.6, -0.6, 0.6].map(|thigh| [0.5 - thigh / 1.2, 0.95, 0.0, thigh, 0.4 + 0.3 * thigh]);
        let keys = [keys[0], keys[1], [2.0, keys[2][1], 0.0, 0.6, keys[2][4]]];
        for rig in borrowed(&tall(), "walk", &keys) {
            let old = plain(&rig, "walk");
            assert!(rig.pace("walk").is_some() && rig.pace("walk") == old.measure(&old.clips[0]));
        }
    }

    #[test]
    fn the_same_body_plays_the_clip_as_it_is() {
        let keys = [STAND, [1.0, FLAT, BACK, 0.0, 0.0]];
        let from = body([0.2, 0.2], 0.15, true, &[("drop", &keys)]);
        for rig in borrowed(&from, "drop", &keys) {
            let clip = rig.clip("drop").unwrap();
            assert_eq!(*clip, clip.clone().lifted(None));
        }
    }

    #[test]
    fn the_outermost_points_know_how_low_a_skin_is() {
        let rig = Rig::of(crate::mannequin());
        let places = rig.skeleton.rest.places(&rig.skeleton);
        let low = rig.hull.iter().map(|(bone, point)| (places[*bone] * *point).y).fold(f32::INFINITY, f32::min);
        assert!((0.0..0.005).contains(&low), "{low}");
        assert!(rig.hull.len() < 23 * 26 && Rig::of(&body([0.2, 0.2], 0.1, false, &[])).hull.is_empty());
    }
}
