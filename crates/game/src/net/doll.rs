//! Physical limbs belong to the host. The reliable root carries the pose at each
//! handover. Between handovers every datagram refers to that same reliable pose.
use super::plan::{Field, When};
use super::{Prefab, Wire};
use agentengine_animation::doll::DollJoints;
use agentengine_animation::{Animator, Doll, DollPhase, Limb};
use agentengine_core::{Fault, Quat, Result, Tick, Vec3, closest};
use agentengine_net::stream::malformed;
use agentengine_reflect::Component;
use agentengine_scene::Origin;
use agentengine_sim::StateHash;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

pub(super) const KIND: u8 = 41;
const LIMBS: usize = 24;

impl Prefab {
    /// Replicate a fall on this root, alongside `.sample::<Transform>()`.
    /// Give the guest the same animator and graph in its prefab. Only the host
    /// needs limbs, colliders or a solver. Prediction resumes when it gets up.
    ///
    /// The host supplies the physical limbs in the doll plan. Other bones keep
    /// the guest's local animation. Their poses and attachments can differ if
    /// the peers have different clip times, layer weights or grip targets.
    /// A mapped descendant still follows its physical parent across such a bone.
    pub fn doll(&mut self) -> &mut Self {
        self.doll_on("")
    }

    /// As for [`doll`](Self::doll), with the animator on a direct prefab part.
    /// Use `.doll_on("figure")` for `[parts.figure]`, even on unnamed copies.
    pub fn doll_on(&mut self, part: &str) -> &mut Self {
        self.doll = Some(part.to_owned());
        let source = part.to_owned();
        let target = part.to_owned();
        let prefab = self.prefab.is_some();
        self.fields.push(Field {
            name: Doll::NAME,
            format: format!(
                "DollPose v3 on {part:?}: phase:2 count:6, child identity u64 and transform, flags, plan u64, \
                 hips 3xf32, joint anchors u32, turns u32. Rest: hips and carrier 6xf32, turns u32. \
                 20 Hz kind 41: length and revision u64 with snapshot, else revision u15, \
                 slot u8, hips and ground 4xi16 mm, turns u24 (u18 above 19 limbs)"
            ),
            when: When::Doll,
            private: false,
            encode: Box::new(move |world, root, _| encode_pose(world, root, &source, prefab)),
            decode: Box::new(move |bytes| decode_pose(bytes, &target, prefab)),
        });
        self
    }

    pub(super) fn limp(&self, world: &World, root: Entity) -> Result<bool> {
        Ok(self.active(world, root)?.is_some())
    }

    fn active<'a>(&self, world: &'a World, root: Entity) -> Result<Option<(Entity, &'a Doll)>> {
        let Some(part) = self.doll.as_deref() else { return Ok(None) };
        let Some(entity) = binding(world, root, part, self.prefab.is_some())? else { return Ok(None) };
        Ok(selected(world, entity).map(|d| (entity, d)))
    }
}

// A guest prefab is anonymous and can occupy entirely different entity
// indices. Origin retains its part names even on an unnamed instance.
fn part_name(world: &World, root: Entity, entity: Entity) -> Option<&str> {
    let base = world.get::<Origin>(root)?;
    let child = world.get::<Origin>(entity)?;
    if base.group != child.group {
        return None;
    }
    if base.name.is_empty() {
        Some(child.name.as_str())
    } else {
        child.name.strip_prefix(&base.name)?.strip_prefix('.')
    }
}

fn missing(world: &World, root: Entity, part: &str) -> Fault {
    let near = closest(part, world.children(root).iter().copied().filter_map(|e| part_name(world, root, e)));
    Fault::new(format!("{} needs one direct prefab part `{part}` for its doll", world.label(root)))
        .fix(format!("use the same part in both prefabs and .doll_on. {near}"))
}

fn lookup(world: &World, root: Entity, part: &str) -> Result<Option<Entity>> {
    if part.is_empty() {
        return Ok(Some(root));
    }
    let mut matching = world.children(root).iter().copied().filter(|&e| part_name(world, root, e) == Some(part));
    let found = matching.next();
    if matching.next().is_some() {
        return Err(missing(world, root, part));
    }
    Ok(found)
}

fn figure(world: &World, root: Entity, part: &str) -> Result<Entity> {
    lookup(world, root, part)?.ok_or_else(|| missing(world, root, part))
}

// Losing the selected child or its animator cancels the authority's fall.
// A clear must be encodable even after the entity itself has gone away.
fn binding(world: &World, root: Entity, part: &str, prefab: bool) -> Result<Option<Entity>> {
    Ok(lookup(world, root, part)?.filter(|&e| !prefab || world.has::<Animator>(e)))
}

const CHILD: u8 = 1;
const JOINTS: u8 = 2;
const ANIMATOR: u8 = 4;

fn encode_pose(world: &World, root: Entity, part: &str, prefab: bool) -> Result<Vec<u8>> {
    let Some(entity) = binding(world, root, part, prefab)? else { return Ok(vec![0]) };
    let mut bytes = vec![0];
    if entity != root {
        identity(world, entity, part)?.write(&mut bytes)?;
        // Keep the child's final local placement on release as well.
        world.get::<Transform>(entity).copied().write(&mut bytes)?;
    }
    let Some(doll) = selected(world, entity) else { return Ok(bytes) };
    let phase = match doll.phase {
        DollPhase::Falling => 1,
        DollPhase::Lying => 2,
        DollPhase::Gathering => 3,
        _ => return Err(malformed()),
    };
    let pose = DollPose::of(world, entity, doll)?;
    let child = carrier(world, root, entity, doll) != root;
    let offsets = offsets(world, doll)?;
    let flags = (u8::from(child) * CHILD)
        | (u8::from(!offsets.is_empty()) * JOINTS)
        | (u8::from(world.has::<Animator>(entity)) * ANIMATOR);
    bytes[0] = (pose.turns.len() as u8) << 2 | phase;
    flags.write(&mut bytes)?;
    doll.plan.write(&mut bytes)?;
    pose.hips.write(&mut bytes)?;
    for offset in offsets {
        pack_offset(offset)?.write(&mut bytes)?;
    }
    for turn in pose.turns {
        pack(turn.into())?.write(&mut bytes)?;
    }
    Ok(bytes)
}

fn decode_pose(mut bytes: &[u8], part: &str, prefab: bool) -> Result<super::plan::Change> {
    let tag = u8::read(&mut bytes)?;
    let part = part.to_owned();
    let absent = tag == 0 && bytes.is_empty();
    let expected = (!part.is_empty() && !absent).then(|| u64::read(&mut bytes)).transpose()?;
    let place = expected.map(|_| Option::<Transform>::read(&mut bytes)).transpose()?;
    let pose = if tag == 0 {
        if !bytes.is_empty() {
            return Err(malformed());
        }
        None
    } else {
        let count = usize::from(tag >> 2);
        let phase = match tag & 3 {
            1 => DollPhase::Falling,
            2 => DollPhase::Lying,
            3 => DollPhase::Gathering,
            _ => return Err(malformed()),
        };
        let flags = u8::read(&mut bytes)?;
        let child = flags & CHILD != 0;
        let animated = flags & ANIMATOR != 0;
        let plan = u64::read(&mut bytes)?;
        let hips = Vec3::read(&mut bytes)?;
        if !(1..=LIMBS).contains(&count)
            || plan == 0
            || flags & !(CHILD | JOINTS | ANIMATOR) != 0
            || (child && part.is_empty())
            || (prefab && !animated)
            || (count == 1 && flags & JOINTS != 0)
        {
            return Err(malformed());
        }
        let joints = if flags & JOINTS == 0 { 0 } else { count - 1 };
        if bytes.len() != (count + joints) * 4 {
            return Err(malformed());
        }
        let offsets = (0..joints).map(|_| unpack_offset(u32::read(&mut bytes)?)).collect::<Result<Vec<_>>>()?;
        let mut kept = Vec::with_capacity(count);
        while !bytes.is_empty() {
            kept.push(unpack(u32::read(&mut bytes)?)?.to_array());
        }
        let guest = Some(Box::new(DollJoints { child, offsets }));
        Some((Doll { phase, plan, hips, kept, guest, ..Doll::default() }, animated))
    };
    Ok(Box::new(move |world, root, _| {
        if absent {
            if let Some(entity) = lookup(world, root, &part)? {
                world.remove::<Doll>(entity);
            }
            return Ok(());
        }
        let entity = figure(world, root, &part)?;
        if let Some(key) = expected
            && identity(world, entity, &part)? != key
        {
            return Err(Fault::new(format!("different doll animator on prefab part `{part}`"))
                .fix("use the same model and graph on the host and guest and rejoin"));
        }
        if matches!(pose, Some((_, true))) && !world.has::<Animator>(entity) {
            return Err(Fault::new(format!("{} has no animator for the host's doll", world.label(entity)))
                .fix("give the guest prefab the same model and animation graph as the host"));
        }
        if let Some(place) = place {
            if let Some(t) = place {
                world.insert(entity, t);
            } else {
                world.remove::<Transform>(entity);
            }
        }
        if let Some((doll, _)) = pose {
            world.insert(entity, doll);
        } else {
            world.remove::<Doll>(entity);
        }
        Ok(())
    }))
}

// A guest might have no physics code at all. The reliable handover tells
// it which entity the host's physics moves, even after losing its motor.
fn carrier(world: &World, root: Entity, figure: Entity, doll: &Doll) -> Entity {
    if let Some(guest) = &doll.guest {
        return if guest.child { figure } else { root };
    }
    #[cfg(feature = "physics")]
    if !world.has::<crate::physics::Character>(figure) && world.has::<crate::physics::Character>(root) {
        return root;
    }
    #[cfg(not(feature = "physics"))]
    let _ = world;
    figure
}

fn offsets(world: &World, doll: &Doll) -> Result<Vec<Vec3>> {
    if let Some(guest) = &doll.guest {
        return Ok(guest.offsets.clone());
    }
    #[cfg(feature = "physics")]
    if doll.limbs.get(1).is_some_and(|&limb| world.has::<crate::physics::Joint>(limb)) {
        return doll
            .limbs
            .iter()
            .skip(1)
            .map(|&limb| {
                world.get::<crate::physics::Joint>(limb).and_then(|joint| joint.to_anchor).ok_or_else(|| {
                    Fault::new(format!("{} has lost its joint anchor", world.label(limb)))
                        .fix("keep every joint of the doll intact until the fall ends")
                })
            })
            .collect();
    }
    #[cfg(not(feature = "physics"))]
    let _ = world;
    Ok(Vec::new())
}

// Three signed ten-bit coordinates with a common power of four. A joint
// shorter than half a metre gets sub-millimetre steps. The largest scale
// accommodates a separation of just under 32 metres on each axis.
fn pack_offset(offset: Vec3) -> Result<u32> {
    for scale in 0..4 {
        let factor = (1024 >> (2 * scale)) as f32;
        let values = offset.to_array().map(|v| (v * factor).round());
        if values.iter().all(|v| (-511. ..=511.).contains(v)) {
            let mut word = scale;
            for v in values {
                word = (word << 10) | (v as i32 + 511) as u32;
            }
            return Ok(word);
        }
    }
    Err(Fault::new("a doll joint exceeds the 32 metre network range")
        .fix("use finite joint offsets shorter than 32 metres"))
}

fn unpack_offset(mut word: u32) -> Result<Vec3> {
    let mut values = [0.; 3];
    for v in values.iter_mut().rev() {
        let code = word & 1023;
        if code == 1023 {
            return Err(malformed());
        }
        *v = code as f32 - 511.;
        word >>= 10;
    }
    let [x, y, z] = values;
    Ok(Vec3::new(x, y, z) / f64::from(1024 >> (2 * word)))
}

fn identity(world: &World, figure: Entity, part: &str) -> Result<u64> {
    let animator = world.get::<Animator>(figure).ok_or_else(|| {
        Fault::new(format!("doll part `{part}` has no animator"))
            .fix("give the part a model and animation graph in its prefab")
    })?;
    let mut hash = StateHash::new();
    for name in [part, &animator.model, &animator.graph] {
        hash.bytes(name.as_bytes());
    }
    Ok(hash.finish())
}

// A pending request has neither limbs nor rotations. Rising uses kept for local
// differences and has already returned control to the character.
fn selected(world: &World, entity: Entity) -> Option<&Doll> {
    let doll = world.get::<Doll>(entity)?;
    (doll.physical() || doll.sampled()).then_some(doll)
}

fn limb(world: &World, figure: Entity, part: usize, entity: Entity) -> Result<&Transform> {
    world
        .get::<Transform>(entity)
        .filter(|_| world.get::<Limb>(entity) == Some(&Limb { of: figure, part: part as u16 }))
        .ok_or_else(|| {
            Fault::new(format!("{} is missing limb {part}", world.label(figure)))
                .fix("keep the figure's limbs in plan order until it gets up, or remove the doll")
        })
}

#[derive(Clone)]
struct DollPose {
    hips: Vec3,
    turns: Vec<[f32; 4]>,
}

impl DollPose {
    fn count(world: &World, entity: Entity, doll: &Doll) -> Result<usize> {
        let count = if doll.limbs.is_empty() { doll.kept.len() } else { doll.limbs.len() };
        if doll.plan == 0 || !(1..=LIMBS).contains(&count) {
            return Err(Fault::new(format!("{} has an invalid doll plan with {count} limbs", world.label(entity)))
                .fix("create the doll from a loaded plan with 1 to 24 limbs"));
        }
        Ok(count)
    }

    fn of(world: &World, entity: Entity, doll: &Doll) -> Result<Self> {
        Self::count(world, entity, doll)?;
        if doll.limbs.is_empty() {
            return Ok(Self { hips: doll.hips, turns: doll.kept.clone() });
        }
        let hips = limb(world, entity, 0, doll.limbs[0])?.position;
        let turns = doll
            .limbs
            .iter()
            .enumerate()
            .map(|(i, &e)| Ok(limb(world, entity, i, e)?.rotation.to_array()))
            .collect::<Result<_>>()?;
        Ok(Self { hips, turns })
    }
}

// Smallest three, divided by the largest. Its sign disappears with the
// division. Leave that component strictly largest on the reliable wire so
// decoding and encoding again gives identical bytes even at a tie.
fn ratios(q: Quat) -> Result<(u32, [f32; 3])> {
    if !q.is_normalized() {
        return Err(Fault::new("a doll limb has no unit rotation").fix("normalize limb transforms before sending them"));
    }
    let mut values = q.to_array();
    let mut largest = 0;
    for i in 1..4 {
        if values[i].abs() > values[largest].abs() {
            largest = i;
        }
    }
    values.swap(largest, 3);
    let [x, y, z, w] = values;
    Ok((largest as u32, [x / w, y / w, z / w]))
}

fn turn(largest: u32, [x, y, z]: [f32; 3]) -> Quat {
    let mut values = [x, y, z, 1.];
    values.swap(largest as usize, 3);
    Quat::from(values).normalized()
}

fn pack(q: Quat) -> Result<u32> {
    let (mut word, values) = ratios(q)?;
    for v in values {
        let code = (v * 511.5).round().clamp(-511., 511.) as i32 + 511;
        word = (word << 10) | code as u32;
    }
    Ok(word)
}

fn unpack(mut word: u32) -> Result<Quat> {
    let mut values = [0.; 3];
    for v in values.iter_mut().rev() {
        let code = word & 1023;
        if code == 1023 {
            return Err(malformed());
        }
        *v = (code as f32 - 511.) / 511.5;
        word >>= 10;
    }
    Ok(turn(word, values))
}

// Use two interleaved grids on a cube face. The curve
// r = s sqrt(3 + s²) / 2 puts more points near the middle, where a step
// in the ratios covers a larger angle. A large rig gets five bits per
// axis during motion. Both handovers always keep ten bits per axis.
fn axis_bits(count: usize) -> u32 {
    if count <= 19 { 7 } else { 5 }
}

fn moving(q: Quat, bits: u32) -> Result<u32> {
    let (largest, values) = ratios(q)?;
    let last = ((1 << bits) - 1) as f32;
    let point = values.map(|r| {
        let s = r * (8. / ((9. + 16. * r * r).sqrt() + 3.)).sqrt();
        (s + 1.) * (last / 2.)
    });
    // The half-step grid wins when the sum of the three squared errors
    // falls, i.e. sum((0.5 - d)^2 - d^2) = 0.75 - sum(d) < 0.
    let half = point.iter().map(|v| (v - v.round()).abs()).sum::<f32>() > 0.75;
    let mut word = (largest << 1) | u32::from(half);
    for x in point {
        let code = if half { x.floor().min(last - 1.) } else { x.round() };
        word = (word << bits) | code as u32;
    }
    Ok(word)
}

fn read_moving(mut word: u32, bits: u32) -> Result<Quat> {
    let last = (1 << bits) - 1;
    let half = word & (1 << (3 * bits)) != 0;
    let mut values = [0.; 3];
    for v in values.iter_mut().rev() {
        let code = word & last;
        if half && code == last {
            return Err(malformed());
        }
        let s = (code as f32 + if half { 0.5 } else { 0. }) / (last as f32 / 2.) - 1.;
        *v = s * (3. + s * s).sqrt() * 0.5;
        word >>= bits;
    }
    Ok(turn(word >> 1, values))
}

fn write_turns(bytes: &mut Vec<u8>, turns: &[[f32; 4]]) -> Result {
    let bits = axis_bits(turns.len());
    let width = 3 * bits + 3;
    let (mut word, mut used) = (0u32, 0);
    for &rotation in turns {
        word |= moving(rotation.into(), bits)? << used;
        used += width;
        while used >= 8 {
            bytes.push(word as u8);
            word >>= 8;
            used -= 8;
        }
    }
    if used != 0 {
        bytes.push(word as u8);
    }
    Ok(())
}

fn read_turns(bytes: &mut &[u8], count: usize) -> Result<Vec<[f32; 4]>> {
    let bits = axis_bits(count);
    let width = 3 * bits + 3;
    let (mut word, mut used) = (0u32, 0);
    let mut turns = Vec::with_capacity(count);
    for _ in 0..count {
        while used < width {
            word |= u32::from(u8::read(bytes)?) << used;
            used += 8;
        }
        turns.push(read_moving(word & ((1 << width) - 1), bits)?.to_array());
        word >>= width;
        used -= width;
    }
    if word != 0 {
        return Err(malformed());
    }
    Ok(turns)
}

/// A reliable pose is the origin for every sample until the next cut.
/// No datagram refers to another datagram. Moving more than 32 metres
/// just sends a new reliable origin, even in the middle of a fall.
#[derive(Clone, Copy)]
pub(super) struct Anchor {
    tick: Tick,
    root: Entity,
    figure: Entity,
    carrier: Entity,
    first_limb: Option<Entity>,
    root_place: Option<Transform>,
    figure_place: Option<Transform>,
    phase: DollPhase,
    plan: u64,
    count: usize,
    hips: Vec3,
    ground: f32,
    rest: Option<u64>,
}

impl Anchor {
    pub fn figure(&self) -> Entity {
        self.figure
    }

    pub fn of(world: &World, root: Entity, kind: &Prefab, tick: Tick) -> Result<Option<Self>> {
        let Some((figure, d)) = kind.active(world, root)? else {
            return Ok(None);
        };
        let carrier = carrier(world, root, figure, d);
        let count = DollPose::count(world, figure, d)?;
        let hips = if let Some(&first) = d.limbs.first() { limb(world, figure, 0, first)?.position } else { d.hips };
        // A small nudge can settle again in the same step. Keep the final
        // reliable pose current even when the phase did not change.
        let rest = if d.phase == DollPhase::Lying && d.physical() {
            let mut hash = StateHash::new();
            for (i, &e) in d.limbs.iter().enumerate() {
                hash.word(u64::from(pack(limb(world, figure, i, e)?.rotation)?));
            }
            Some(hash.finish())
        } else {
            None
        };
        Ok(Some(Self {
            tick,
            root,
            figure,
            carrier,
            first_limb: d.limbs.first().copied(),
            root_place: world.get::<Transform>(root).copied(),
            figure_place: world.get::<Transform>(figure).copied(),
            phase: d.phase,
            plan: d.plan,
            count,
            hips,
            ground: world.global(carrier).origin.y,
            rest,
        }))
    }

    pub fn validate(&self, world: &World, library: &crate::library::Library) -> Result {
        if let Some(a) = world.get::<Animator>(self.figure) {
            let figures = library.figures_of(world);
            let key = figures.doll_plan(&a.model, &a.graph).map(|p| (p.id, p.limbs.len()));
            if key != Some((self.plan, self.count)) {
                return Err(Fault::new(format!(
                    "{} needs the host's doll plan with {} limbs for `{}` and `{}`",
                    world.label(self.figure),
                    self.count,
                    a.model,
                    a.graph
                ))
                .fix("give both peers the same model and [doll] graph and rejoin"));
            }
        }
        Ok(())
    }

    fn offsets(&self, now: &Self) -> [f32; 4] {
        let d = now.hips - self.hips;
        [d.x, d.y, d.z, now.ground - self.ground]
    }

    // A pose sample can move one carrier. The other transform, both
    // rotations and scales, and component presence belong on the stream.
    fn same_binding(&self, next: &Self) -> bool {
        let same = |a: Option<Transform>, b: Option<Transform>, moving: bool| match (a, b) {
            (Some(a), Some(b)) => {
                a.rotation == b.rotation && a.scale == b.scale && (moving || a.position == b.position)
            }
            _ => a == b,
        };
        self.root == next.root
            && self.figure == next.figure
            && self.carrier == next.carrier
            && self.first_limb == next.first_limb
            && self.plan == next.plan
            && self.count == next.count
            && same(self.root_place, next.root_place, self.carrier == self.root)
            && same(self.figure_place, next.figure_place, self.carrier == self.figure)
    }

    pub fn continuous(&self, next: &Self) -> bool {
        self.phase != next.phase && self.same_binding(next) && self.offsets(next).iter().all(|d| d.abs() <= 32.)
    }

    pub fn resting(&self) -> bool {
        self.phase == DollPhase::Lying
    }

    /// Only after a continuous transition. The ordered stream already
    /// established the plan, carrier, fixed transforms and joint anchors.
    pub fn write_rest(&self, world: &World, out: &mut Vec<u8>) -> Result {
        let d = world.get::<Doll>(self.figure).ok_or_else(malformed)?;
        let pose = DollPose::of(world, self.figure, d)?;
        let place = world.global(self.carrier).origin;
        Frame { tick: self.tick, phase: self.phase, hips: pose.hips, place, turns: pose.turns }.write_rest(out)
    }

    pub fn changed(before: Option<&Self>, after: Option<&Self>) -> bool {
        match (before, after) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                !a.same_binding(b)
                    || a.phase != b.phase
                    || (a.phase == DollPhase::Lying
                        && (a.hips != b.hips
                            || a.ground != b.ground
                            || a.rest != b.rest
                            || a.root_place != b.root_place
                            || a.figure_place != b.figure_place))
                    || a.offsets(b).iter().any(|d| d.abs() > 32.)
            }
            _ => true,
        }
    }

    pub fn sample(&self, world: &World, tick: Tick, slot: usize) -> Result<Vec<u8>> {
        if self.phase == DollPhase::Lying || self.tick == tick {
            return Ok(Vec::new());
        }
        let doll = world.get::<Doll>(self.figure).ok_or_else(malformed)?;
        let pose = DollPose::of(world, self.figure, doll)?;
        let mut bytes = Vec::with_capacity(9 + 3 * self.count);
        bytes.push(u8::try_from(slot).map_err(|_| malformed())?);
        let now = Self { hips: pose.hips, ground: world.global(self.carrier).origin.y, ..*self };
        for value in self.offsets(&now) {
            if !(-32. ..=32.).contains(&value) {
                return Err(malformed());
            }
            ((value * 1000.).round() as i16).write(&mut bytes)?;
        }
        write_turns(&mut bytes, &pose.turns)?;
        Ok(bytes)
    }
}

#[derive(Clone)]
struct Frame {
    tick: Tick,
    phase: DollPhase,
    hips: Vec3,
    place: Vec3,
    turns: Vec<[f32; 4]>,
}

impl Frame {
    fn reliable(anchor: Anchor, world: &World) -> Result<Self> {
        let turns = world.get::<Doll>(anchor.figure).ok_or_else(malformed)?.kept.clone();
        let place = world.global(anchor.carrier).origin;
        Ok(Self { tick: anchor.tick, phase: anchor.phase, hips: anchor.hips, place, turns })
    }

    fn write_rest(&self, out: &mut Vec<u8>) -> Result {
        self.hips.write(out)?;
        self.place.write(out)?;
        for &q in &self.turns {
            pack(q.into())?.write(out)?;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct Track {
    anchor: Anchor,
    // Staging an unrelated reliable change need not copy every joint of
    // every buffered frame. The live history has one writer between cuts.
    history: Arc<VecDeque<Frame>>,
}

impl Track {
    pub fn new(anchor: Anchor, world: &World) -> Result<Self> {
        let first = Frame::reliable(anchor, world)?;
        Ok(Self { anchor, history: Arc::new(VecDeque::from([first])) })
    }

    pub fn figure(&self) -> Entity {
        self.anchor.figure
    }

    fn push(&mut self, frame: Frame) {
        let history = Arc::make_mut(&mut self.history);
        if history.len() == 32 {
            history.pop_front();
        }
        history.push_back(frame);
    }

    /// Stage the terminal pose on the existing track. The world still
    /// shows the earlier frame until presentation reaches this tick.
    pub fn rest(&mut self, binding: &Anchor, bytes: &mut &[u8], verify: bool) -> Result {
        let tick = binding.tick;
        if !self.anchor.same_binding(binding)
            || self.anchor.resting()
            || self.history.back().is_none_or(|last| last.tick >= tick)
        {
            return Err(malformed());
        }
        let original = agentengine_net::take(bytes, 24 + 4 * self.anchor.count)?;
        let mut input = original;
        let hips = Vec3::read(&mut input)?;
        let place = Vec3::read(&mut input)?;
        let mut turns = Vec::with_capacity(self.anchor.count);
        while !input.is_empty() {
            turns.push(unpack(u32::read(&mut input)?)?.to_array());
        }
        let phase = DollPhase::Lying;
        let next = Anchor { tick, phase, hips, ground: place.y, ..self.anchor };
        if !self.anchor.continuous(&next) {
            return Err(malformed());
        }
        let frame = Frame { tick, phase, hips, place, turns };
        if verify {
            let mut encoded = Vec::new();
            frame.write_rest(&mut encoded)?;
            if encoded != original {
                return Err(malformed());
            }
        }
        self.push(frame);
        self.anchor = next;
        Ok(())
    }

    /// Change the origin for future samples now, but leave the last
    /// displayed pose alone until presentation reaches this handover.
    pub fn handover(&mut self, anchor: Anchor, world: &mut World, before: &World) -> Result {
        if !self.anchor.continuous(&anchor) || self.history.back().is_none_or(|last| last.tick >= anchor.tick) {
            return Err(malformed());
        }
        let frame = Frame::reliable(anchor, world)?;
        let previous = before.get::<Doll>(anchor.figure).ok_or_else(malformed)?;
        if world.get::<Doll>(anchor.figure).is_none_or(|next| previous.guest != next.guest) {
            return Err(malformed());
        }
        world.insert(anchor.figure, previous.clone());
        if let Some(&place) = before.get::<Transform>(anchor.carrier) {
            world.insert(anchor.carrier, place);
        }
        self.push(frame);
        self.anchor = anchor;
        Ok(())
    }

    fn read(&self, tick: Tick, bytes: &mut &[u8]) -> Result<Frame> {
        if self.anchor.phase == DollPhase::Lying {
            return Err(malformed());
        }
        let offsets = <[i16; 4]>::read(bytes)?;
        if offsets.iter().any(|v| v.unsigned_abs() > 32_000) {
            return Err(malformed());
        }
        let [x, y, z, height] = offsets.map(|v| f32::from(v) * 0.001);
        let hips = self.anchor.hips + Vec3::new(x, y, z);
        let ground = self.anchor.ground + height;
        let turns = read_turns(bytes, self.anchor.count)?;
        Ok(Frame { tick, phase: self.anchor.phase, hips, place: Vec3::new(hips.x, ground, hips.z), turns })
    }

    /// The same presentation tick as the other roots. Hold at the newest
    /// complete pose through a long gap instead of extrapolating a joint.
    pub fn show(&self, world: &mut World, shown: Tick) {
        if self.history.len() == 1 {
            return;
        }
        let end = self.history.partition_point(|f| f.tick < shown).clamp(1, self.history.len() - 1);
        let (a, b) = (&self.history[end - 1], &self.history[end]);
        let weight = (shown.0.clamp(a.tick.0, b.tick.0) - a.tick.0) as f64 / (b.tick.0 - a.tick.0) as f64;
        let Some(doll) = world.get_mut::<Doll>(self.anchor.figure) else { return };
        let place = if shown >= b.tick {
            doll.phase = b.phase;
            doll.hips = b.hips;
            doll.kept.clone_from(&b.turns);
            b.place
        } else {
            doll.phase = a.phase;
            doll.hips = a.hips.lerp(b.hips, weight);
            for ((out, &from), &to) in doll.kept.iter_mut().zip(&a.turns).zip(&b.turns) {
                *out = Quat::from(from).slerp(to.into(), weight).normalized().to_array();
            }
            a.place.lerp(b.place, weight)
        };
        let carrier = self.anchor.carrier;
        let local = world.parent(carrier).map_or(place, |up| world.global(up).affine_inverse() * place);
        if let Some(t) = world.get_mut::<Transform>(carrier) {
            t.position = local;
        }
    }
}

/// The slot is the rank in the sorted visible doll IDs at this exact
/// revision. Creation, removal and every change of anchor advance it.
/// Validate the whole packet before committing even its first pose.
pub(super) fn receive(tracks: &mut BTreeMap<super::NetId, Track>, tick: Tick, mut bytes: &[u8]) -> Result<bool> {
    if bytes.is_empty() || !tick.0.is_multiple_of(agentengine_net::predict::INTERVAL) {
        return Err(malformed());
    }
    let mut seen = [false; super::replicate::ROOTS];
    let mut updates = Vec::new();
    while !bytes.is_empty() {
        let slot = usize::from(u8::read(&mut bytes)?);
        if std::mem::replace(&mut seen[slot], true) {
            return Err(malformed());
        }
        let (&id, track) = tracks.iter().nth(slot).ok_or_else(malformed)?;
        let frame = track.read(tick, &mut bytes)?;
        if track.history.back().is_none_or(|old| tick > old.tick) {
            updates.push((id, frame));
        }
    }
    if updates.is_empty() {
        return Ok(false);
    }
    for (id, frame) in updates {
        tracks.get_mut(&id).ok_or_else(malformed)?.push(frame);
    }
    Ok(true)
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
