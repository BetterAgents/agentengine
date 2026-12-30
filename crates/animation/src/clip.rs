//! Recorded movements.
use crate::skeleton::{Pose, Skeleton};
use crate::space::{By, between, mix, unit};
use crate::steps::step;
use agentengine_assets::{Interpolation, Model, Path};
use agentengine_core::{Quat, Vec3, math::real};
use std::collections::HashMap;
use std::sync::Arc;

/// A recorded movement of the bones of one skeleton. It begins at 0 even if its file did not.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub name: String,
    /// In seconds.
    pub length: f32,
    /// Sorted by time.
    pub events: Vec<Event>,
    /// Every skeleton that plays this clip has the same ones.
    keys: Arc<Keys>,
    /// How another skeleton than that of the keys uses them.
    seat: Option<Arc<Seat>>,
    /// Brings the body to the floor of this skeleton.
    lift: Option<Lift>,
}

/// How much further a bone is moved than the keys say, in the space of its parent, in even steps from the start of the
/// clip to its end.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Lift {
    pub bone: usize,
    pub ways: Arc<[Vec3]>,
    /// Off for who swims. A graph can say otherwise.
    pub on: bool,
}

/// The numbers of a clip.
#[derive(Clone, Debug, Default, PartialEq)]
struct Keys {
    /// The times that several tracks share.
    times: Vec<Vec<f32>>,
    /// Sorted by their times.
    tracks: Vec<Track>,
    values: Vec<f32>,
}

/// How a skeleton uses the keys of another one with the same bones, perhaps of other lengths.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Seat {
    /// For each bone of the keys the one that it moves here.
    pub bones: Arc<[Option<usize>]>,
    /// For each bone of the keys where it rests there and here. Empty if that is the same.
    pub rests: Arc<[(Vec3, Vec3)]>,
    /// The weights of the keys paired with their namesakes here, even on other meshes.
    pub morphs: Box<[(usize, usize)]>,
    /// How much larger a way is here.
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// In seconds.
    pub time: f32,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
struct Track {
    times: usize,
    /// A bone, or for weights the first morph target.
    target: usize,
    path: Path,
    interpolation: Interpolation,
    /// Where its values begin.
    first: usize,
    /// How many numbers one value has.
    width: usize,
}

/// The events after one time and up to another. With `from > to` the clip has begun again in between.
pub(crate) fn between_times(events: &[Event], from: f32, to: f32) -> impl Iterator<Item = &Event> {
    let wraps = from > to;
    let later = events.iter().filter(move |e| e.time > from && (wraps || e.time <= to));
    later.chain(events.iter().filter(move |e| wraps && e.time <= to))
}

/// How far a clip carries its figure from the start to the end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Travel {
    pub distance: Vec3,
    /// To the left, in radians.
    pub turn: f32,
}

impl Clip {
    /// The clips of a model, for its own skeleton.
    pub fn of(model: &Model) -> Vec<Self> {
        let keys = model.keys();
        model.animations.iter().map(|animation| Self::read(model, animation, &keys)).collect()
    }

    fn read(model: &Model, animation: &agentengine_assets::Animation, keys: &[f32]) -> Self {
        let slice = |first: u32, count: usize| &keys[first as usize..first as usize + count];
        let start = animation.channels.iter().map(|c| keys[c.times as usize]).fold(f32::INFINITY, f32::min);
        let start = if start.is_finite() { start } else { 0.0 };
        let mut clip = Self {
            length: (animation.length - start).max(0.0),
            events: animation
                .events
                .iter()
                .map(|e| Event { time: (e.time - start).max(0.0), name: e.name.clone() })
                .collect(),
            ..Self::empty(&animation.name, 0.0)
        };
        let targets = model.targets();
        // By their bits, because comparing each track with all before it is square. Adding zero turns -0 into 0.
        let mut known = HashMap::<Vec<u32>, usize>::new();
        for channel in &animation.channels {
            let (target, width) = match channel.path {
                Path::Rotation => (channel.node as usize, 4),
                Path::Translation | Path::Scale => (channel.node as usize, 3),
                Path::Weights => {
                    let mesh = model.nodes[channel.node as usize].mesh;
                    mesh.and_then(|mesh| targets.get(&mesh)).copied().unwrap_or_default()
                }
            };
            let parts = if channel.interpolation == Interpolation::Cubic { 3 } else { 1 };
            let times: Vec<f32> = slice(channel.times, channel.count as usize).iter().map(|t| t - start).collect();
            let values = slice(channel.values, channel.count as usize * width * parts);
            let track =
                Track { times: 0, target, path: channel.path, interpolation: channel.interpolation, first: 0, width };
            clip.add(times, track, values, |all, times| {
                let next = all.len();
                let place = *known.entry(times.iter().map(|t| (t + 0.0).to_bits()).collect()).or_insert(next);
                (place < next).then_some(place)
            });
        }
        Arc::make_mut(&mut clip.keys).tracks.sort_by_key(|track| track.times);
        clip
    }

    /// Add a track. One that never changes keeps a single key.
    pub(crate) fn push(
        &mut self,
        times: Vec<f32>,
        target: usize,
        path: Path,
        interpolation: Interpolation,
        values: &[f32],
        width: usize,
    ) {
        let track = Track { times: 0, target, path, interpolation, first: 0, width };
        self.add(times, track, values, |all, times| {
            all.iter().position(|known| {
                step();
                known == times
            })
        });
    }

    /// `find` gives the place of times that are already there.
    fn add(
        &mut self,
        mut times: Vec<f32>,
        mut track: Track,
        mut values: &[f32],
        find: impl FnOnce(&[Vec<f32>], &[f32]) -> Option<usize>,
    ) {
        let width = track.width;
        let cubic = track.interpolation == Interpolation::Cubic;
        let same = |row: &[f32]| row.iter().zip(values).all(|(a, b)| (a - b).abs() < 1e-5);
        if !cubic && values.chunks_exact(width).all(same) {
            values = &values[..width];
            times.truncate(1);
            track.interpolation = Interpolation::Step;
        }
        let keys = Arc::make_mut(&mut self.keys);
        let known = find(&keys.times, &times);
        track.times = known.unwrap_or_else(|| {
            keys.times.push(times);
            keys.times.len() - 1
        });
        track.first = keys.values.len();
        keys.values.extend(values);
        keys.tracks.push(track);
    }

    /// The same keys for another skeleton and its meshes.
    pub(crate) fn seated(&self, seat: &Arc<Seat>) -> Self {
        Self { seat: Some(seat.clone()), lift: None, ..self.clone() }
    }

    /// The bone of the lift needs a track for its position.
    pub(crate) fn lifted(self, lift: Option<Lift>) -> Self {
        Self { lift: lift.filter(|lift| self.shifts(lift.bone)), ..self }
    }

    /// Whether it is brought to the floor of this skeleton. `None` if nothing is known of that.
    pub(crate) fn floor(&self) -> Option<bool> {
        self.lift.as_ref().map(|lift| lift.on)
    }

    pub(crate) fn with_floor(self, on: bool) -> Self {
        Self { lift: self.lift.map(|lift| Lift { on, ..lift }), ..self }
    }

    /// Whether the clip moves this bone and does not only turn it.
    pub(crate) fn shifts(&self, bone: usize) -> bool {
        let mut tracks = self.keys.tracks.iter().filter(|track| track.path == Path::Translation);
        tracks.any(|track| self.bone(track) == Some(bone))
    }

    /// A seated clip's key indices still belong to its original model.
    pub(crate) fn is_seated(&self) -> bool {
        self.seat.is_some()
    }

    pub(crate) fn empty(name: &str, length: f32) -> Self {
        Self { name: name.into(), length, events: Vec::new(), keys: Arc::default(), seat: None, lift: None }
    }

    /// The bone that a track moves here.
    fn bone(&self, track: &Track) -> Option<usize> {
        match &self.seat {
            _ if track.path == Path::Weights => None,
            None => Some(track.target),
            Some(seat) => seat.bones.get(track.target).copied().flatten(),
        }
    }

    pub(crate) fn moving_morphs(&self) -> impl Iterator<Item = usize> + '_ {
        self.keys
            .tracks
            .iter()
            .filter(|track| track.path == Path::Weights)
            .flat_map(|track| track.target..track.target + track.width)
    }

    /// When turns have to be made again, the mouth can keep its own times and even its cubic tangents.
    pub(crate) fn copy_morphs(&mut self, source: &Self, pairs: &[(usize, usize)]) {
        let keys = &source.keys;
        for track in keys.tracks.iter().filter(|track| track.path == Path::Weights) {
            let times = &keys.times[track.times];
            let rows = times.len() * if track.interpolation == Interpolation::Cubic { 3 } else { 1 };
            for &(i, target) in pairs {
                if (track.target..track.target + track.width).contains(&i) {
                    let at = track.first + (i - track.target);
                    let values: Vec<_> = keys.values[at..].iter().step_by(track.width).take(rows).copied().collect();
                    self.push(times.clone(), target, Path::Weights, track.interpolation, &values, 1);
                }
            }
        }
    }

    /// Put the bones that this clip moves where they are at a time. Others stay as they are, so begin with
    /// [`Skeleton::rest`]. A time outside of the clip gives its first or last pose.
    pub fn sample(&self, time: f32, pose: &mut Pose) {
        let mut found = (usize::MAX, 0, 0.0, 0.0);
        for track in &self.keys.tracks {
            if found.0 != track.times {
                let times = &self.keys.times[track.times];
                let next = times.partition_point(|t| *t <= time);
                let (i, part, step) = if next == 0 {
                    (0, 0.0, 0.0)
                } else if next == times.len() {
                    (next - 1, 0.0, 0.0)
                } else {
                    let step = times[next] - times[next - 1];
                    (next - 1, (time - times[next - 1]) / step, step)
                };
                found = (track.times, i, part, step);
            }
            let (_, i, part, step) = found;
            self.apply(track, i, part, step, pose);
        }
        if let Some(Lift { bone, ways, on: true }) = &self.lift
            && let Some(bone) = pose.bones.get_mut(*bone)
            && let Some(last) = ways.len().checked_sub(1)
        {
            let at = (time / self.length.max(1e-6)).clamp(0.0, 1.0) * last as f32;
            let i = at as usize;
            bone.position += mix(ways[i], ways[(i + 1).min(last)], at - i as f32);
        }
    }

    fn apply(&self, track: &Track, i: usize, part: f32, step: f32, pose: &mut Pose) {
        let width = track.width;
        if track.path == Path::Weights {
            let mut put = |target: usize, k: usize| {
                if let Some(weight) = pose.morphs.get_mut(target) {
                    *weight = self.number(track, i, part, step, k);
                }
            };
            if let Some(seat) = &self.seat {
                for &(source, target) in &seat.morphs {
                    if (track.target..track.target + width).contains(&source) {
                        put(target, source - track.target);
                    }
                }
            } else {
                for k in 0..width {
                    put(track.target + k, k);
                }
            }
            return;
        }
        let Some(bone) = self.bone(track).and_then(|bone| pose.bones.get_mut(bone)) else { return };
        let values = &self.keys.values;
        let at = |i: usize| track.first + i * width;
        let vector = |i: usize| {
            let v = &values[at(i)..at(i) + 3];
            Vec3::new(v[0], v[1], v[2])
        };
        match (track.path, track.interpolation) {
            (Path::Rotation, Interpolation::Cubic) => {
                let [x, y, z, w] = std::array::from_fn(|k| self.number(track, i, part, step, k));
                bone.rotation = unit(Quat::new(x, y, z, w));
            }
            (Path::Rotation, kind) => {
                let turn = |i: usize| {
                    let q = &values[at(i)..at(i) + 4];
                    Quat::new(q[0], q[1], q[2], q[3])
                };
                bone.rotation = if part == 0.0 || kind == Interpolation::Step {
                    unit(turn(i))
                } else {
                    between(turn(i), turn(i + 1), part)
                };
            }
            (path, kind) => {
                let value = if kind == Interpolation::Cubic {
                    let [x, y, z] = std::array::from_fn(|k| self.number(track, i, part, step, k));
                    Vec3::new(x, y, z)
                } else if part == 0.0 || kind == Interpolation::Step {
                    vector(i)
                } else {
                    mix(vector(i), vector(i + 1), part)
                };
                if path == Path::Scale {
                    bone.scale = value;
                    return;
                }
                bone.position =
                    match self.seat.as_ref().and_then(|seat| Some((seat.rests.get(track.target)?, seat.size))) {
                        Some(((there, here), size)) => *here + (value - *there).by(size),
                        None => value,
                    };
            }
        }
    }

    /// One number of a value, for tracks where that is quick enough.
    fn number(&self, track: &Track, i: usize, t: f32, step: f32, k: usize) -> f32 {
        let width = track.width;
        match track.interpolation {
            Interpolation::Cubic => {
                let at = |i: usize, part: usize| self.keys.values[track.first + (i * 3 + part) * width + k];
                if t == 0.0 {
                    return at(i, 1);
                }
                let (t2, t3) = (t * t, t * t * t);
                (2.0 * t3 - 3.0 * t2 + 1.0) * at(i, 1)
                    + step * (t3 - 2.0 * t2 + t) * at(i, 2)
                    + (3.0 * t2 - 2.0 * t3) * at(i + 1, 1)
                    + step * (t3 - t2) * at(i + 1, 0)
            }
            kind => {
                let at = |i: usize| self.keys.values[track.first + i * width + k];
                if t == 0.0 || kind == Interpolation::Step { at(i) } else { at(i) + (at(i + 1) - at(i)) * t }
            }
        }
    }

    /// Whether the clip moves this bone.
    pub fn moves(&self, bone: usize) -> bool {
        self.keys.tracks.iter().any(|track| self.bone(track) == Some(bone))
    }

    /// The same for all bones of the skeleton that plays it.
    pub(crate) fn moved(&self, bones: usize) -> Vec<bool> {
        let mut moved = vec![false; bones];
        for bone in self.keys.tracks.iter().filter_map(|track| self.bone(track)) {
            step();
            moved.get_mut(bone).into_iter().for_each(|moved| *moved = true);
        }
        moved
    }

    /// The bone that carries the figure: of those whose position changes the one with the most below it.
    pub(crate) fn carrier(&self, skeleton: &Skeleton) -> Option<usize> {
        let moving = self.keys.tracks.iter().filter(|track| track.path == Path::Translation);
        let moving = moving.filter(|track| self.keys.times[track.times].len() > 1).filter_map(|track| self.bone(track));
        let sizes = skeleton.sums(vec![1; skeleton.len()]);
        moving.max_by_key(|bone| (sizes.get(*bone), std::cmp::Reverse(*bone)))
    }

    /// How far the clip carries its figure along the ground.
    pub(crate) fn travel(&self, skeleton: &Skeleton) -> Travel {
        let Some(bone) = self.carrier(skeleton) else { return Travel::default() };
        let (mut first, mut last) = (skeleton.rest.clone(), skeleton.rest.clone());
        self.sample(0.0, &mut first);
        self.sample(self.length, &mut last);
        let mut distance = last.position(skeleton, bone) - first.position(skeleton, bone);
        distance.y = 0.0;
        // The turn about the upright axis that is part of the whole turn.
        let from = first.heading(skeleton, Some(bone));
        let whole = unit(last.heading(skeleton, Some(bone)) * crate::space::conjugate(from));
        let mut turn = 2.0 * real::atan2f(whole.y, whole.w);
        if turn > std::f32::consts::PI {
            turn -= std::f32::consts::TAU;
        } else if turn < -std::f32::consts::PI {
            turn += std::f32::consts::TAU;
        }
        // What is less than a hand's breadth or five degrees is a clip that does not close, not a journey.
        if crate::space::length(distance) < 0.1 {
            distance = Vec3::ZERO;
        }
        Travel { distance, turn: if turn.abs() < 0.09 { 0.0 } else { turn } }
    }

    /// How many tracks and keys it has, for a description.
    pub fn size(&self) -> (usize, usize) {
        let Keys { times, tracks, .. } = &*self.keys;
        (tracks.len(), tracks.iter().map(|track| times[track.times].len()).sum())
    }

    /// The times of all its keys, sorted, each once.
    pub fn times(&self) -> Vec<f32> {
        let mut all: Vec<f32> = self.keys.times.iter().flatten().copied().collect();
        all.sort_by(f32::total_cmp);
        all.dedup();
        all
    }

    /// Whether another clip has the very same keys in memory.
    pub fn shares_keys_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.keys, &other.keys)
    }

    /// The bytes of its keys, and a number that is the same for all clips that share them.
    pub(crate) fn memory(&self) -> (usize, usize) {
        let Keys { times, tracks, values } = &*self.keys;
        let numbers = values.capacity() + times.iter().map(Vec::capacity).sum::<usize>();
        (Arc::as_ptr(&self.keys) as usize, 4 * numbers + tracks.capacity() * size_of::<Track>())
    }
}

#[test]
fn channels_with_times_of_their_own_are_compared_with_none_before() {
    use serde_json::json;
    // Channel K begins at K and has weights for the second of three meshes with one, two and three targets.
    let count = 400;
    let data: Vec<u8> = (0..=count).flat_map(|k| (k as f32).to_le_bytes()).collect();
    let mesh = |targets: usize| {
        let targets = vec![json!({"POSITION": 0}); targets];
        json!({"primitives": [{"attributes": {"POSITION": 0}, "targets": targets}]})
    };
    let mut accessors = vec![json!({"componentType": 5126, "type": "VEC3", "count": 3})];
    for k in 0..count {
        accessors
            .push(json!({"bufferView": 0, "byteOffset": 4 * k, "componentType": 5126, "type": "SCALAR", "count": 2}));
    }
    accessors.push(json!({"componentType": 5126, "type": "SCALAR", "count": 4}));
    let channel = |k: usize| json!({"sampler": k, "target": {"node": 1, "path": "weights"}});
    let sampler = |k: usize| json!({"input": k + 1, "output": count + 1});
    let file = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1, 2]}],
        "nodes": [{"mesh": 0}, {"mesh": 1}, {"mesh": 2}], "meshes": [mesh(1), mesh(2), mesh(3)],
        "animations": [{
            "channels": (0..count).map(channel).collect::<Vec<_>>(),
            "samplers": (0..count).map(sampler).collect::<Vec<_>>(),
        }],
        "accessors": accessors, "bufferViews": [{"buffer": 0, "byteLength": data.len()}],
        "buffers": [{"uri": "a.bin", "byteLength": data.len()}],
    });
    let model =
        agentengine_assets::read_gltf("a.gltf", file.to_string().as_bytes(), |_| Some(data.clone())).unwrap().model;
    let mut clips = Vec::new();
    let steps = crate::steps::of(|| clips = Clip::of(&model));
    assert_eq!((clips[0].keys.times.len(), clips[0].keys.tracks.len()), (count, count));
    assert_eq!(clips[0].moving_morphs().take(2).collect::<Vec<_>>(), [1, 2]);
    assert!(steps < 2 * count, "{steps}");
}
