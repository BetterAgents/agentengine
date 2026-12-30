//! Guests see the fall that the host simulates. No game registers it: a replicated root that is limp,
//! itself or in one of its parts, gets these bytes beside its fields, and every other root gets none.
//!
//! The start, the pose in which the body comes to rest and the end are reliable. While it moves, each sample
//! of the root carries a complete pose, so that no packet depends on another one that can be lost. This goes on
//! until the figure has got up.
use super::plan::{Local, NetId};
use crate::library::Library;
use agentengine_animation::doll::MAX_LIMBS;
use agentengine_animation::{Animator, Doll, DollPhase};
use agentengine_core::{Fault, Quat, Result, Tick, Vec3, closest};
use agentengine_net::predict::INTERVAL;
use agentengine_net::stream::{get, malformed, put};
use agentengine_net::{Wire, take};
use agentengine_scene::Origin;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Follows the registered fields in a sample. A root has fewer than 255 of them.
pub(super) const FIELD: u8 = u8::MAX;

// What a reliable message says.
const END: u8 = 0;
const START: u8 = 1;
const REST: u8 = 2;

// Bits for each of the three numbers of a rotation. With 7 a moving limb is less than 1.6 degrees off, with 10 a
// resting one less than 0.2.
const MOVING: u32 = 7;
const RESTING: u32 = 10;

/// So many bytes of the name of a part are sent. With a longer one a guest finds no such part, and says so.
const NAME: usize = 1024;

/// Ticks in which a guest goes over to its own clip when the figure stands again.
const FADE: u64 = 9;

/// What stays the same until the figure gets up.
struct Fall {
    /// The name of the figure among the parts of the root. Empty for the root itself.
    part: String,
    plan: u64,
    /// Where each limb after the first sits on its parent.
    anchors: Vec<Vec3>,
}

#[derive(PartialEq)]
struct Pose {
    lying: bool,
    hips: Vec3,
    turns: Vec<[f32; 4]>,
    /// Where a part stands on its root. Its physics moves it with the hips.
    place: Option<Vec3>,
}

impl Pose {
    fn of(world: &World, library: &Library, root: Entity, figure: Entity, doll: &Doll) -> Option<Self> {
        let limbs = if doll.phase == DollPhase::Rising {
            library.figures_of(world).limbs_shown(world, figure)?
        } else {
            doll.limbs.iter().map(|&limb| world.get::<Transform>(limb).copied()).collect::<Option<Vec<_>>>()?
        };
        let hips = limbs.first().filter(|_| limbs.len() <= MAX_LIMBS)?.position;
        let place = world.get::<Transform>(figure).filter(|_| figure != root).map(|t| t.position);
        let known = hips.is_finite() && place.is_none_or(Vec3::is_finite);
        let turns = limbs.iter().map(|t| t.rotation.to_array()).collect();
        known.then_some(Self { lying: doll.phase == DollPhase::Lying, hips, turns, place })
    }
}

/// One figure that is down on the host. All guests share it.
pub(super) struct Body {
    limbs: (Entity, Entity),
    fall: Fall,
    pose: Pose,
    /// Grows with each change of the pose.
    moves: u64,
    /// The last tick has changed nothing.
    still: bool,
}

/// What one guest has been sent about a body.
#[derive(Clone, Copy)]
pub(super) struct Sent {
    limbs: (Entity, Entity),
    safe: u64,
    latest: u64,
    /// The last sample in which its pose had a turn.
    pub turn: Tick,
}

/// Read once after each step. One root shows one body.
pub(super) fn bodies(
    world: &World,
    library: &Library,
    mut before: BTreeMap<Entity, Body>,
    is_root: impl Fn(Entity) -> bool,
) -> BTreeMap<Entity, Body> {
    let mut now = BTreeMap::new();
    let rises = |doll: &Doll| doll.phase == DollPhase::Rising;
    for (figure, doll) in world.all::<Doll>().filter(|(_, doll)| doll.physical() || rises(doll)) {
        let mut above = std::iter::successors(Some(figure), |&e| world.parent(e));
        let Some(root) = above.find(|&e| is_root(e)).filter(|root| !now.contains_key(root)) else { continue };
        let Some(pose) = Pose::of(world, library, root, figure, doll) else { continue };
        let known = before.remove(&root).filter(|body| body.limbs.0 == figure);
        let body = match known.filter(|body| rises(doll) || body.limbs.1 == doll.limbs[0]) {
            Some(mut body) => {
                body.still = body.pose == pose;
                body.moves += u64::from(!body.still);
                Body { pose, ..body }
            }
            // Its limbs are gone, and nobody has seen it fall.
            None if rises(doll) => continue,
            None => {
                let limbs = (figure, doll.limbs[0]);
                let anchors = doll.limbs[1..].iter().map(|&limb| anchor(world, limb)).collect();
                let fall = Fall { part: part(world, root, figure).to_owned(), plan: doll.plan, anchors };
                Body { limbs, fall, pose, moves: 0, still: false }
            }
        };
        now.insert(root, body);
    }
    now
}

#[cfg(feature = "physics")]
fn anchor(world: &World, limb: Entity) -> Vec3 {
    world.get::<crate::physics::Joint>(limb).and_then(|joint| joint.to_anchor).unwrap_or_default()
}
#[cfg(not(feature = "physics"))]
fn anchor(_: &World, _: Entity) -> Vec3 {
    Vec3::ZERO
}

impl Body {
    /// The reliable message that a guest needs after this tick, if any, and whether it begins a fall. `cut` for
    /// a root that is new to the guest, or that did not move to its place but was put there.
    pub fn reliable(&self, sent: Option<Sent>, cut: bool, cuts: &[Entity]) -> Result<Option<(Vec<u8>, Sent, bool)>> {
        // A body that is still for a tick does not get in front of the others.
        let turn = sent.map_or(Tick(0), |sent| sent.turn);
        let sent = sent.filter(|sent| !cut && sent.limbs == self.limbs && !cuts.contains(&self.limbs.0));
        if sent.is_some_and(|sent| !self.still || sent.safe == self.moves) {
            return Ok(None);
        }
        let mut out = vec![if sent.is_some() { REST } else { START }];
        if sent.is_none() {
            put(&mut out, &self.fall.part.as_bytes()[..self.fall.part.floor_char_boundary(NAME)])?;
            self.fall.plan.write(&mut out)?;
            (self.pose.turns.len() as u8).write(&mut out)?;
            for &anchor in &self.fall.anchors {
                pack_anchor(anchor).write(&mut out)?;
            }
        }
        self.pose.lying.write(&mut out)?;
        self.pose.hips.write(&mut out)?;
        self.pose.place.write(&mut out)?;
        for &turn in &self.pose.turns {
            pack(turn, RESTING).write(&mut out)?;
        }
        let now = Sent { limbs: self.limbs, safe: self.moves, latest: self.moves, turn };
        Ok(Some((out, now, sent.is_none())))
    }

    /// The pose of this tick for a guest that has an older one.
    pub fn sample(&self, sent: Sent, tick: Tick) -> Result<Option<(Vec<u8>, Sent)>> {
        if sent.latest == self.moves {
            return Ok(None);
        }
        let mut out = Vec::new();
        self.pose.hips.write(&mut out)?;
        let (mut word, mut used) = (0, 0);
        for &turn in &self.pose.turns {
            word |= u64::from(pack(turn, MOVING)) << used;
            used += 2 + 3 * MOVING;
            while used >= 8 {
                out.push(word as u8);
                word >>= 8;
                used -= 8;
            }
        }
        if used > 0 {
            out.push(word as u8);
        }
        Ok(Some((out, Sent { latest: self.moves, turn: tick, ..sent })))
    }
}

/// The message that this root has nothing down any more. A part then stays where it stands on its root.
pub(super) fn end(world: &World, root: Entity, sent: Sent) -> Result<Vec<u8>> {
    let figure = sent.limbs.0;
    let mut out = vec![END];
    let stands =
        world.get::<Transform>(figure).filter(|t| figure != root && t.position.is_finite() && t.scale.is_finite());
    stands.map(|t| Transform { rotation: t.rotation.normalized(), ..*t }).write(&mut out)?;
    Ok(out)
}

// Three numbers from -1 to 1, after two bits for something else.
fn squeeze(first: u32, values: [f32; 3], bits: u32) -> u32 {
    let half = ((1 << (bits - 1)) - 1) as f32;
    values.iter().fold(first, |word, v| (word << bits) | ((v * half).round().clamp(-half, half) + half) as u32)
}

fn loosen(word: u32, bits: u32) -> (u32, [f32; 3]) {
    let half = ((1 << (bits - 1)) - 1) as f32;
    let value = |i: u32| ((word >> (i * bits) & ((1 << bits) - 1)) as f32 / half - 1.).min(1.);
    (word >> (3 * bits), [value(2), value(1), value(0)])
}

// The largest of the four is left out and the others are divided by it, which also removes its sign.
fn pack(turn: [f32; 4], bits: u32) -> u32 {
    let most = (1..4).fold(0, |most, i| if turn[i].abs() > turn[most].abs() { i } else { most });
    let mut rest = turn.map(|v| v / turn[most]);
    rest.swap(most, 3);
    squeeze(most as u32, [rest[0], rest[1], rest[2]], bits)
}

fn unpack(word: u32, bits: u32) -> [f32; 4] {
    let (most, [x, y, z]) = loosen(word, bits);
    let mut turn = [x, y, z, 1.];
    turn.swap(most as usize & 3, 3);
    Quat::from(turn).normalized().to_array()
}

// Up to 0.5, 2, 8 or 32 metres in each direction.
fn pack_anchor(at: Vec3) -> u32 {
    let far = at.x.abs().max(at.y.abs()).max(at.z.abs());
    let size = (0..3).find(|&i| far <= reach(i)).unwrap_or(3);
    squeeze(size, at.to_array().map(|v| v / reach(size)), RESTING)
}

fn unpack_anchor(word: u32) -> Vec3 {
    let (size, [x, y, z]) = loosen(word, RESTING);
    Vec3::new(x, y, z) * f64::from(reach(size))
}

fn reach(size: u32) -> f32 {
    0.5 * (1 << (2 * size)) as f32
}

/// From this tick on the figure lies like this, or stands again.
#[derive(Clone)]
struct Frame {
    tick: Tick,
    down: Option<Arc<(Arc<Fall>, Pose)>>,
    /// Where a part stands from now on.
    stands: Option<Transform>,
}

/// What a guest knows about the figure of one root.
#[derive(Clone, Default)]
pub(super) struct Track {
    frames: VecDeque<Frame>,
    /// The fall that is shown and who shows it, or nobody if this guest has no such figure.
    shown: Option<(Arc<Fall>, Option<Entity>)>,
}

impl Track {
    /// Returns whether a fall has begun or ended. Samples from before belong to another one then.
    pub fn reliable(&mut self, tick: Tick, mut bytes: &[u8], cut: bool) -> Result<bool> {
        let bytes = &mut bytes;
        let last = self.last().map(|down| down.0.clone());
        let what = u8::read(bytes)?;
        let fall = match (what, last) {
            (END, Some(_)) => None,
            (REST, Some(fall)) => Some(fall),
            (START, _) => {
                let part = String::from_utf8(get(bytes)?.to_vec()).map_err(|_| malformed())?;
                let plan = u64::read(bytes)?;
                let count = usize::from(u8::read(bytes)?);
                if !(1..=MAX_LIMBS).contains(&count) || plan == 0 {
                    return Err(malformed());
                }
                let anchors = (1..count).map(|_| Ok(unpack_anchor(u32::read(bytes)?))).collect::<Result<_>>()?;
                Some(Arc::new(Fall { part, plan, anchors }))
            }
            _ => return Err(malformed()),
        };
        let mut stands = None;
        let down = match fall {
            Some(fall) => {
                let (lying, hips, place) = (bool::read(bytes)?, Wire::read(bytes)?, Wire::read(bytes)?);
                let turns =
                    (0..=fall.anchors.len()).map(|_| Ok(unpack(u32::read(bytes)?, RESTING))).collect::<Result<_>>()?;
                Some(Arc::new((fall, Pose { lying, hips, turns, place })))
            }
            None => {
                stands = Wire::read(bytes)?;
                None
            }
        };
        if !bytes.is_empty() {
            return Err(malformed());
        }
        if cut {
            self.frames.clear();
        } else if self.frames.is_empty() {
            // It stands until the picture of this guest, which is behind, comes to the fall.
            self.frames.push_back(Frame { tick: Tick(0), down: None, stands: None });
        }
        // After a cut nothing fades.
        let tick = if cut && down.is_none() { Tick(0) } else { tick };
        self.push(Frame { tick, down, stands });
        Ok(what != REST)
    }

    fn last(&self) -> Option<&(Arc<Fall>, Pose)> {
        self.frames.back()?.down.as_deref()
    }

    /// Check a sample without taking it over.
    pub fn read(&self, tick: Tick, mut bytes: &[u8]) -> Result<Sample> {
        let (fall, before) = self.last().ok_or_else(malformed)?;
        let hips = Vec3::read(&mut bytes)?;
        let wide = 2 + 3 * MOVING;
        let packed = take(&mut bytes, (before.turns.len() * wide as usize).div_ceil(8))?;
        if !bytes.is_empty() {
            return Err(malformed());
        }
        let mut packed = packed.iter();
        let (mut word, mut used) = (0, 0);
        let mut turns = Vec::with_capacity(before.turns.len());
        while turns.len() < before.turns.len() {
            while used < wide {
                word |= u64::from(*packed.next().ok_or_else(malformed)?) << used;
                used += 8;
            }
            turns.push(unpack(word as u32 & ((1 << wide) - 1), MOVING));
            word >>= wide;
            used -= wide;
        }
        let pose = Pose { lying: false, hips, turns, place: before.place };
        Ok(Sample(Frame { tick, down: Some(Arc::new((fall.clone(), pose))), stands: None }))
    }

    pub fn sample(&mut self, sample: Sample) {
        self.push(sample.0);
    }

    // The last pose is reliable and can arrive after a sample that is newer.
    fn push(&mut self, frame: Frame) {
        match self.frames.back() {
            Some(last) if last.tick > frame.tick => return,
            Some(last) if last.tick == frame.tick => drop(self.frames.pop_back()),
            _ => {}
        }
        // As for places. A host that sends the future cannot fill the memory of a guest.
        if self.frames.len() == 32 {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    /// Whether the figure stands again and the guest has seen it.
    fn is_over(&self) -> bool {
        self.shown.is_none() && self.frames.len() == 1 && self.frames[0].down.is_none()
    }

    // Returns why this guest cannot show a fall. `posed` gets each figure whose pose has changed.
    fn show(
        &mut self,
        world: &mut World,
        library: &Library,
        root: Entity,
        now: Tick,
        posed: &mut Vec<Entity>,
    ) -> Option<Fault> {
        let past = self.frames.partition_point(|frame| frame.tick <= now).saturating_sub(1);
        self.frames.drain(..past);
        let Frame { tick, down, stands } = self.frames.front()?.clone();
        let same = |fall: &Arc<Fall>| down.as_ref().is_some_and(|down| Arc::ptr_eq(&down.0, fall));
        if self.shown.as_ref().is_some_and(|(fall, _)| !same(fall)) {
            if let Some((_, Some(figure))) = self.shown {
                posed.push(figure);
                if let Some((t, stands)) = world.get_mut::<Transform>(figure).zip(stands) {
                    *t = stands;
                }
                let left = tick.0.saturating_add(FADE).saturating_sub(now.0);
                if down.is_none() && left > 0 && fade(world, library, figure, 1. / (left + 1) as f64) {
                    return None;
                }
                world.remove::<Doll>(figure);
            }
            self.shown = None;
        }
        let (fall, pose) = &*down?;
        let mut fault = None;
        if self.shown.is_none() {
            let figure = find(world, library, root, fall).map_err(|f| fault = Some(f)).ok();
            self.shown = Some((fall.clone(), figure));
        }
        let Some((_, Some(figure))) = self.shown else { return fault };
        let mut doll = Doll {
            phase: if pose.lying { DollPhase::Lying } else { DollPhase::Falling },
            plan: fall.plan,
            hips: pose.hips,
            kept: pose.turns.clone(),
            anchors: fall.anchors.clone(),
            ..Doll::default()
        };
        let mut place = stand(world, figure, pose);
        let next = self.frames.get(1).and_then(|next| Some((next.tick, next.down.as_deref()?)));
        if let Some((end, (_, to))) = next.filter(|(_, down)| Arc::ptr_eq(&down.0, fall)) {
            // A body that lay still for long has not moved since then, but just before this sample.
            let begin = if pose.lying { Tick(end.0.saturating_sub(INTERVAL)).max(tick) } else { tick };
            let weight = now.0.saturating_sub(begin.0) as f64 / (end.0 - begin.0) as f64;
            doll.hips = doll.hips.lerp(to.hips, weight);
            for (turn, &to) in doll.kept.iter_mut().zip(&to.turns) {
                *turn = Quat::from(*turn).slerp(to.into(), weight).normalized().to_array();
            }
            place = place.zip(stand(world, figure, to)).map(|(from, to)| from.lerp(to, weight));
        }
        if let Some((t, place)) = world.get_mut::<Transform>(figure).zip(place) {
            t.position = place;
        }
        if world.get::<Doll>(figure) != Some(&doll) {
            world.insert(figure, doll);
        }
        posed.push(figure);
        None
    }
}

pub(super) struct Sample(Frame);

/// Go this much of the way from the shown pose to the clip of this guest.
fn fade(world: &mut World, library: &Library, figure: Entity, weight: f64) -> bool {
    let Some(mut doll) = world.remove::<Doll>(figure) else { return false };
    let Some(own) = library.figures_of(world).limbs_shown(world, figure) else { return false };
    let Some(hips) = own.first().filter(|_| own.len() == doll.kept.len()) else { return false };
    doll.hips = doll.hips.lerp(hips.position, weight);
    for (turn, to) in doll.kept.iter_mut().zip(&own) {
        *turn = Quat::from(*turn).slerp(to.rotation, weight).normalized().to_array();
    }
    world.insert(figure, doll);
    true
}

// While it moves, a part stays below the hips on the level where it was last known to stand.
fn stand(world: &World, figure: Entity, pose: &Pose) -> Option<Vec3> {
    let place = pose.place?;
    if pose.lying {
        return Some(place);
    }
    let above = world.global(world.parent(figure)?);
    let level = (above * place).y;
    Some(above.affine_inverse() * Vec3::new(pose.hips.x, level, pose.hips.z))
}

// The name in the prefab, which a copy without a name of its own has too.
fn part(world: &World, root: Entity, entity: Entity) -> &str {
    let within = || {
        let (above, own) = (world.get::<Origin>(root)?, world.get::<Origin>(entity)?);
        let name = if above.name.is_empty() {
            Some(own.name.as_str())
        } else {
            own.name.strip_prefix(&above.name)?.strip_prefix('.')
        };
        name.filter(|_| above.group == own.group)
    };
    if entity == root { "" } else { within().or_else(|| world.name(entity)).unwrap_or_default() }
}

fn find(world: &World, library: &Library, root: Entity, fall: &Fall) -> Result<Entity> {
    let mut parts = vec![root];
    let mut next = 0;
    while let Some(&one) = parts.get(next) {
        parts.extend(world.children(one));
        next += 1;
    }
    let of = world.label(root);
    let figure = parts.iter().copied().find(|&e| part(world, root, e) == fall.part);
    let figure = figure.ok_or_else(|| {
        let near = closest(&fall.part, parts[1..].iter().map(|&e| part(world, root, e)));
        Fault::new(format!("the host lets `{}` of {of} fall, and this guest has no such part", fall.part))
            .fix(format!("use the same prefab on the host and the guest. {near}"))
    })?;
    let label = world.label(figure);
    let animator = world.get::<Animator>(figure).ok_or_else(|| {
        Fault::new(format!("{label} falls on the host and has no animator on this guest"))
            .fix("give it the same model and graph in the prefab of the guest")
    })?;
    let (model, graph) = (&animator.model, &animator.graph);
    let known = library.figures_of(world).doll_plan(model, graph).map(|plan| (plan.id, plan.limbs.len()));
    if known != Some((fall.plan, fall.anchors.len() + 1)) {
        return Err(Fault::new(format!("{label} has other limbs than on the host, with `{model}` and `{graph}`"))
            .fix("use the same model, clips and [doll] graph on the host and the guest"));
    }
    Ok(figure)
}

/// Pose the figures as they were at this tick of the host, and put what they carry at their bones.
/// A guest without the figure tells why and goes on. The root that its own player moves is ahead of the others, so
/// its figure shows the last that is known.
pub(super) fn show(
    tracks: &mut BTreeMap<NetId, Track>,
    local: &Local,
    world: &mut World,
    library: &Library,
    owner: Option<Entity>,
    now: Tick,
) -> Vec<Fault> {
    let mut faults = Vec::new();
    let mut posed = Vec::new();
    for (id, track) in tracks.iter_mut() {
        let Some(&root) = local.get(id) else { continue };
        let now = if owner == Some(root) { Tick(u64::MAX) } else { now };
        faults.extend(track.show(world, library, root, now, &mut posed));
    }
    tracks.retain(|_, track| !track.is_over());
    if !posed.is_empty() {
        library.figures_of(world).follow_sampled(world, &posed);
    }
    faults
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
