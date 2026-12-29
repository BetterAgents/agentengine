//! Project one host world into the roots visible to one guest. All references are local to a projection.
use super::doll::{self, Anchor};
use super::plan::{Change, Local, Names, NetId, Owner, Plan, When};
use super::{Multiplayer, PeerId, Wire};
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::{FRAME, get, malformed, put};
use agentengine_reflect::Component;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const ROOTS: usize = 256;
pub(super) const SAMPLE: u8 = 3;
const REMOVE: u8 = 0;
const CREATE: u8 = 1;
const UPDATE: u8 = 2;
const REST: u8 = 3;
// In the cut byte, 0 and 1 keep their ordinary bool encoding. A
// continuous handover changes the revision but preserves presentation.
const HANDOVER: u8 = 2;

fn limit() -> Fault {
    Fault::new("the replicated view is too large").fix("reduce the number of visible roots or the fields sent per root")
}

#[derive(Clone, Copy)]
struct Root {
    id: NetId,
    kind: u8,
    owner: PeerId,
}

/// Entity includes the generation. A marker change also ends a lifetime.
#[derive(Default)]
pub(super) struct Objects {
    next: NetId,
    roots: BTreeMap<Entity, Root>,
}
impl Objects {
    pub fn sync<G: Multiplayer>(&mut self, game: &G, plan: &Plan<G>) -> Result<BTreeSet<PeerId>> {
        let mut changed = BTreeSet::new();
        let mut now = BTreeMap::new();
        if let Some(world) = game.world() {
            for (index, kind) in plan.kinds.iter().enumerate() {
                for entity in (kind.collect)(world) {
                    if let Some(cell) = game.map().and_then(|map| map.owner(entity)) {
                        return Err(Fault::new(format!(
                            "{} belongs to map cell `{cell}` and has network marker `{}`",
                            world.label(entity),
                            kind.marker
                        ))
                        .fix("keep file scenery local and spawn a separate dynamic root on the host"));
                    }
                    let previous = self.roots.get(&entity);
                    let owner = world.get::<Owner>(entity).map_or(0, |o| o.0);
                    let id = if let Some(old) = previous.filter(|old| old.kind as usize == index) {
                        if owner != old.owner {
                            changed.extend([old.owner, owner]);
                        }
                        old.id
                    } else {
                        self.next = self.next.checked_add(1).ok_or_else(limit)?;
                        self.next
                    };
                    let root = Root { id, kind: index as u8, owner };
                    if let Some(other) = now.insert(entity, root) {
                        return Err(Fault::new(format!(
                            "{} has both network markers `{}` and `{}`",
                            world.label(entity),
                            plan.kinds[other.kind as usize].marker,
                            kind.marker
                        ))
                        .fix("mark a network root with one prefab type"));
                    }
                }
            }
        }
        for (entity, old) in &self.roots {
            if now.get(entity).is_none_or(|new| new.id != old.id) {
                changed.insert(old.owner);
            }
        }
        changed.remove(&0);
        self.roots = now;
        Ok(changed)
    }
    pub fn id(&self, entity: Entity) -> Option<NetId> {
        self.roots.get(&entity).map(|root| root.id)
    }
    pub fn entity(&self, id: NetId) -> Option<Entity> {
        self.roots.iter().find_map(|(e, r)| (r.id == id).then_some(*e))
    }
    pub fn visible<G: Multiplayer>(&self, game: &G, plan: &Plan<G>, peer: PeerId) -> Names {
        let Some(world) = game.world() else { return Names::new() };
        self.roots
            .iter()
            .filter(|(entity, root)| (plan.kinds[root.kind as usize].visible)(world, **entity, peer))
            .map(|(e, r)| (*e, r.id))
            .collect()
    }
}

struct Sent {
    owner: PeerId,
    values: BTreeMap<u8, Vec<u8>>,
    sampled: Tick,
}

/// What one connection has already been sent. Sampled fields never depend on an older sample.
#[derive(Default)]
pub(super) struct Projection {
    pub revision: u64,
    last_view: Option<Tick>,
    sent: BTreeMap<NetId, Sent>,
    dolls: BTreeMap<NetId, Anchor>,
    pub names: Names,
}

impl Projection {
    pub fn changes<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        cuts: &[Entity],
        tick: Tick,
    ) -> Result<Option<Vec<u8>>> {
        // A revision can advance at most once per tick. Starting a new
        // timeline, including a rewind, always starts a fresh projection.
        if self.last_view.is_some_and(|last| tick <= last) {
            return Err(Fault::new(format!("the network view repeated or went back to tick {}", tick.0))
                .fix("start a fresh room when restarting the simulation"));
        }
        self.last_view = Some(tick);
        let names = objects.visible(game, plan, peer);
        if names.len() > ROOTS {
            return Err(limit());
        }
        let live: BTreeSet<_> = names.values().copied().collect();
        let mut ops = Vec::new();
        for id in self.sent.keys().filter(|id| !live.contains(id)) {
            REMOVE.write(&mut ops)?;
            id.write(&mut ops)?;
            self.dolls.remove(id);
        }
        let mut structural = !ops.is_empty();
        self.sent.retain(|id, _| live.contains(id));
        let world = game.world();
        for (&entity, &id) in &names {
            let world = world.ok_or_else(malformed)?;
            let root = objects.roots[&entity];
            let kind = &plan.kinds[root.kind as usize];
            let new = !self.sent.contains_key(&id);
            let sent =
                self.sent.entry(id).or_insert_with(|| Sent { owner: 0, values: BTreeMap::new(), sampled: Tick(0) });
            let mut cut = cuts.contains(&entity) || sent.owner != root.owner;
            let mut handover = false;
            let mut rest = None;
            if kind.doll.is_some() {
                let pose = Anchor::of(world, entity, kind, tick)?;
                if !new
                    && !cut
                    && let Some((old, now)) = self.dolls.get(&id).zip(pose.as_ref())
                {
                    cut = cuts.contains(&now.figure());
                    handover = !cut && old.continuous(now);
                    if handover && now.resting() {
                        rest = Some(*now);
                    }
                }
                cut |= !new && Anchor::changed(self.dolls.get(&id), pose.as_ref());
                if new || cut {
                    if let Some(anchor) = pose {
                        self.dolls.insert(id, anchor);
                    } else {
                        self.dolls.remove(&id);
                    }
                }
            }
            let mut fields = Vec::new();
            for (i, field) in kind.fields.iter().enumerate() {
                if rest.is_some() && (field.when == When::Doll || field.name == Transform::NAME) {
                    continue;
                }
                if !new && (field.when == When::Spawn || (matches!(field.when, When::Sample | When::Doll) && !cut)) {
                    continue;
                }
                let value =
                    if field.private && root.owner != peer { vec![0] } else { (field.encode)(world, entity, &names)? };
                if field.when == When::Change {
                    if !new && sent.values.get(&(i as u8)) == Some(&value) {
                        continue;
                    }
                    sent.values.insert(i as u8, value.clone());
                }
                (i as u8).write(&mut fields)?;
                put(&mut fields, &value)?;
            }
            structural |= new || cut;
            if new || cut || !fields.is_empty() {
                if let Some(anchor) = rest {
                    REST.write(&mut ops)?;
                    id.write(&mut ops)?;
                    anchor.write_rest(world, &mut ops)?;
                } else {
                    (if new { CREATE } else { UPDATE }).write(&mut ops)?;
                    id.write(&mut ops)?;
                    root.kind.write(&mut ops)?;
                    root.owner.write(&mut ops)?;
                    (if handover { HANDOVER } else { u8::from(cut) }).write(&mut ops)?;
                }
                put(&mut ops, &fields)?;
                sent.owner = root.owner;
            }
            if ops.len() > FRAME {
                return Err(limit());
            }
        }
        self.names = names;
        if ops.is_empty() {
            return Ok(None);
        }
        if structural {
            self.revision = self.revision.checked_add(1).ok_or_else(limit)?;
        }
        Ok(Some(ops))
    }

    /// Pack complete objects. Reserve the first bytes for the owner's roots and rotate the rest
    /// by the last tick on which they fit. No delta depends on a lost packet.
    pub fn samples<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        tick: Tick,
    ) -> Result<Vec<(u8, Vec<u8>)>> {
        const BYTES: usize = agentengine_net::DATAGRAM - 18; // version, kind, tick, revision
        const POSES: usize = BYTES - 2; // length before an optional room snapshot
        const PACKETS: usize = 8;
        let mut result: Vec<(u8, Vec<u8>)> = Vec::new();
        let Some(world) = game.world() else { return Ok(result) };
        let mut order: Vec<_> = self
            .names
            .iter()
            .map(|(&e, &id)| {
                let sent = &self.sent[&id];
                (sent.owner != peer, sent.sampled, id, e)
            })
            .collect();
        order.sort_unstable();
        let (mut samples, mut poses) = (None::<usize>, None::<usize>);
        for (_, _, id, entity) in order {
            let kind = &plan.kinds[objects.roots[&entity].kind as usize];
            let anchor = kind.doll.as_ref().and_then(|_| self.dolls.get(&id));
            let pose = if let Some(anchor) = anchor {
                let slot = self.dolls.range(..id).count();
                anchor.sample(world, tick, slot)?
            } else {
                Vec::new()
            };
            let mut bytes = Vec::new();
            for (index, field) in kind.fields.iter().enumerate() {
                if field.when != When::Sample || (anchor.is_some() && field.name == Transform::NAME) {
                    continue;
                }
                (index as u8).write(&mut bytes)?;
                put(&mut bytes, &(field.encode)(world, entity, &self.names)?)?;
            }
            if bytes.is_empty() && pose.is_empty() {
                continue;
            }
            let size = 10 + bytes.len();
            if size > BYTES {
                return Err(Fault::new(format!("sample for root {} needs {size} bytes", kind.marker))
                    .fix(format!("keep the entire sample below {BYTES} bytes")));
            }
            // Both kinds share the same eight-packet budget. A doll replaces
            // the sampled transform. Any other fields still travel as usual.
            let new_sample = !bytes.is_empty() && samples.is_none_or(|i| result[i].1.len() + size > BYTES);
            let new_pose = !pose.is_empty() && poses.is_none_or(|i| result[i].1.len() + pose.len() > POSES);
            if result.len() + usize::from(new_sample) + usize::from(new_pose) > PACKETS {
                break;
            }
            if new_sample {
                samples = Some(result.len());
                result.push((SAMPLE, Vec::new()));
            }
            if new_pose {
                poses = Some(result.len());
                result.push((doll::KIND, Vec::new()));
            }
            if let Some(i) = samples
                && !bytes.is_empty()
            {
                id.write(&mut result[i].1)?;
                put(&mut result[i].1, &bytes)?;
            }
            if let Some(i) = poses
                && !pose.is_empty()
            {
                result[i].1.extend_from_slice(&pose);
            }
            self.sent.get_mut(&id).expect("visible").sampled = tick;
        }
        Ok(result)
    }
}

#[derive(Clone, Default)]
pub(super) struct Replica {
    /// In NetPlay, compare every field to its own wire sample before prediction or presentation.
    pub verify: Option<PeerId>,
    pub local: Local,
    pub revision: u64,
    pub kinds: BTreeMap<NetId, u8>,
    pub cuts: Vec<Entity>,
    pub last: BTreeMap<NetId, Tick>,
    pub dolls: BTreeMap<NetId, doll::Track>,
    changed: Option<Tick>,
    revision_since: Option<Tick>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Create,
    Update,
    Cut,
    Rest,
    Sample { limp: bool },
}
struct Update<'a> {
    field: &'a super::plan::Field,
    original: &'a [u8],
    apply: Change,
}

fn fields<'a, G: Multiplayer>(
    plan: &'a Plan<G>,
    kind: u8,
    mut bytes: &'a [u8],
    mode: Mode,
    owner: bool,
) -> Result<Vec<Update<'a>>> {
    let kind = plan.kinds.get(kind as usize).ok_or_else(malformed)?;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    while !bytes.is_empty() {
        let index = u8::read(&mut bytes)?;
        let field = kind.fields.get(index as usize).ok_or_else(malformed)?;
        let allowed = match mode {
            Mode::Create => true,
            Mode::Update => field.when == When::Change,
            Mode::Cut => field.when != When::Spawn,
            Mode::Rest => field.when == When::Change || (field.when == When::Sample && field.name != Transform::NAME),
            Mode::Sample { limp } => field.when == When::Sample && !(limp && field.name == Transform::NAME),
        };
        if !seen.insert(index) || !allowed {
            return Err(malformed());
        }
        let data = get(&mut bytes)?;
        if field.private && !owner && data != [0] {
            return Err(malformed());
        }
        changes.push(Update { field, original: data, apply: (field.decode)(data)? });
    }
    for (index, field) in kind.fields.iter().enumerate() {
        let required = match mode {
            Mode::Create => true,
            Mode::Cut => matches!(field.when, When::Sample | When::Doll),
            Mode::Rest => field.when == When::Sample && field.name != Transform::NAME,
            Mode::Sample { limp } => field.when == When::Sample && !(limp && field.name == Transform::NAME),
            Mode::Update => false,
        };
        if required && !seen.contains(&(index as u8)) {
            return Err(malformed());
        }
    }
    Ok(changes)
}

impl Replica {
    /// Short revisions occur only on separate pose packets. Discard any
    /// tick before the current revision began. At the later of that tick
    /// and the last confirmed full view we know the exact revision. A
    /// future collision needs at least 2^15 further host ticks, since a
    /// projection advances at most once per tick. Never widen this window
    /// from another short sample.
    pub fn accepts_pose(&self, tick: Tick, low: u16, confirmed: Option<Tick>) -> bool {
        let Some(since) = self.revision_since else { return false };
        let known = confirmed.map_or(since, |at| at.max(since));
        tick >= since && tick.0.saturating_sub(known.0) < (1 << 15) && (self.revision & 0x7fff) == u64::from(low)
    }

    fn verification(&self) -> Option<(PeerId, Names)> {
        self.verify.map(|peer| (peer, self.local.iter().map(|(&id, &e)| (e, id)).collect()))
    }
    fn install(
        &self,
        world: &mut World,
        entity: Entity,
        tick: Tick,
        updates: Vec<Update<'_>>,
        verify: &Option<(PeerId, Names)>,
    ) -> Result {
        for Update { field, original, apply } in updates {
            apply(world, entity, &self.local)?;
            if let Some((peer, names)) = verify {
                let encoded = (field.encode)(world, entity, names)?;
                // A host which lost its child sends a bare clear. The guest
                // can still have the named part in its own prefab.
                if encoded == original || (field.when == When::Doll && original == [0] && encoded.first() == Some(&0)) {
                    continue;
                }
                return Err(Fault::new(format!(
                    "peer {peer} differs at tick {}, object {} field {}",
                    tick.0, names[&entity], field.name
                ))
                .fix("restore the wire value when decoding the component or resolving the reference"));
            }
        }
        Ok(())
    }

    /// Validate and stage one bounded control transaction. No partial spawn, despawn, field change or
    /// reference escapes on failure. Clone only for reliable changes, never for movement packets.
    pub fn changes<G: Multiplayer>(
        &mut self,
        session: &mut Session<G>,
        plan: &Plan<G>,
        peer: PeerId,
        revision: u64,
        tick: Tick,
        mut bytes: &[u8],
    ) -> Result {
        if bytes.is_empty() || self.changed.is_some_and(|t| tick <= t) {
            return Err(malformed());
        }
        let mut next = self.clone();
        let mut world = session.world().ok_or_else(malformed)?.clone();
        let mut touched = BTreeSet::new();
        let mut changes = Vec::new();
        let mut cuts = Vec::new();
        let mut continuous = false;
        while !bytes.is_empty() {
            let op = u8::read(&mut bytes)?;
            let id = u64::read(&mut bytes)?;
            if id == 0 || !touched.insert(id) || touched.len() > 2 * ROOTS {
                return Err(malformed());
            }
            if op == REMOVE {
                let entity = next.local.remove(&id).ok_or_else(malformed)?;
                next.kinds.remove(&id);
                next.last.remove(&id);
                if let Some(track) = next.dolls.remove(&id)
                    && track.figure() != entity
                {
                    cuts.push(track.figure());
                }
                world.despawn(entity);
                cuts.push(entity);
                continue;
            }
            let (key, owner, flag) = if op == REST {
                let entity = *next.local.get(&id).ok_or_else(malformed)?;
                let key = *next.kinds.get(&id).ok_or_else(malformed)?;
                let kind = plan.kinds.get(key as usize).ok_or_else(malformed)?;
                let binding = Anchor::of(&world, entity, kind, tick)?.ok_or_else(malformed)?;
                binding.validate(&world, &session.base().library)?;
                let owner = world.get::<Owner>(entity).map_or(0, |o| o.0);
                next.dolls.get_mut(&id).ok_or_else(malformed)?.rest(&binding, &mut bytes, next.verify.is_some())?;
                (key, owner, HANDOVER)
            } else {
                (u8::read(&mut bytes)?, u32::read(&mut bytes)?, u8::read(&mut bytes)?)
            };
            let kind = plan.kinds.get(key as usize).ok_or_else(malformed)?;
            let handover = flag == HANDOVER;
            if flag > HANDOVER || (handover && (!matches!(op, UPDATE | REST) || kind.doll.is_none())) {
                return Err(malformed());
            }
            let cut = flag != 0;
            let mode = if op == REST {
                Mode::Rest
            } else if op == CREATE {
                Mode::Create
            } else if cut {
                Mode::Cut
            } else {
                Mode::Update
            };
            let values = fields(plan, key, get(&mut bytes)?, mode, owner == peer)?;
            let entity = match op {
                CREATE if !next.local.contains_key(&id) && next.local.len() < ROOTS => {
                    let entity = match &kind.prefab {
                        Some(prefab) => session.base().scenes.spawn(&mut world, prefab, "", ())?,
                        None => world.spawn_unnamed(),
                    };
                    (kind.mark)(&mut world, entity);
                    next.local.insert(id, entity);
                    next.kinds.insert(id, key);
                    entity
                }
                UPDATE | REST if next.kinds.get(&id) == Some(&key) => next.local[&id],
                _ => return Err(malformed()),
            };
            if op == UPDATE && (!cut || handover) && world.get::<Owner>(entity).map_or(0, |o| o.0) != owner {
                return Err(malformed());
            }
            if owner == 0 {
                world.remove::<Owner>(entity);
            } else {
                world.insert(entity, Owner(owner));
            }
            if cut || op == CREATE {
                next.last.insert(id, tick);
                if handover {
                    continuous = true;
                } else {
                    cuts.push(entity);
                }
            }
            let binding = (op != REST && kind.doll.is_some() && (cut || op == CREATE)).then_some((kind, handover));
            changes.push((id, entity, values, binding));
        }
        let expected = self.revision.checked_add(u64::from(continuous || !cuts.is_empty())).ok_or_else(malformed)?;
        if revision != expected {
            return Err(malformed());
        }
        let verify = next.verification();
        for (id, entity, values, binding) in changes {
            if let Some((_, false)) = binding
                && let Some(old) = next.dolls.remove(&id)
            {
                if old.figure() != entity {
                    cuts.push(old.figure());
                }
                world.remove::<agentengine_animation::Doll>(old.figure());
            }
            next.install(&mut world, entity, tick, values, &verify)?;
            if let Some((kind, handover)) = binding {
                if let Some(pose) = Anchor::of(&world, entity, kind, tick)? {
                    pose.validate(&world, &session.base().library)?;
                    if handover {
                        next.dolls.get_mut(&id).ok_or_else(malformed)?.handover(
                            pose,
                            &mut world,
                            session.world().ok_or_else(malformed)?,
                        )?;
                    } else {
                        if pose.figure() != entity && !cuts.contains(&pose.figure()) {
                            cuts.push(pose.figure());
                        }
                        next.dolls.insert(id, doll::Track::new(pose, &world)?);
                    }
                } else if handover {
                    return Err(malformed());
                }
            }
        }
        *session
            .state
            .game
            .world_mut()
            .ok_or_else(|| Fault::new("a network guest has no mutable world").fix("implement Game::world_mut"))? =
            world;
        session.places.cut(&cuts);
        for &e in &cuts {
            session.past.forget(e);
            session.poses.forget(e);
        }
        next.cuts = cuts;
        if revision != self.revision {
            next.revision_since = Some(tick);
        }
        next.revision = revision;
        next.changed = Some(tick);
        *self = next;
        Ok(())
    }
    pub fn sample<G: Multiplayer>(
        &mut self,
        world: &mut World,
        plan: &Plan<G>,
        tick: Tick,
        mut bytes: &[u8],
    ) -> Result<bool> {
        if bytes.is_empty() {
            return Err(malformed());
        }
        let mut seen = BTreeSet::new();
        let mut changes = Vec::new();
        while !bytes.is_empty() {
            let id = u64::read(&mut bytes)?;
            let data = get(&mut bytes)?;
            if !seen.insert(id) {
                return Err(malformed());
            }
            if self.last.get(&id).is_some_and(|at| *at >= tick) {
                continue;
            }
            let entity = self.local.get(&id).copied().ok_or_else(malformed)?;
            let key = self.kinds[&id];
            let updates = fields(plan, key, data, Mode::Sample { limp: self.dolls.contains_key(&id) }, false)?;
            if updates.is_empty() {
                return Err(malformed());
            }
            changes.push((id, entity, updates));
        }
        if changes.is_empty() {
            return Ok(false);
        }
        let verify = self.verification();
        for (id, entity, updates) in changes {
            self.install(world, entity, tick, updates, &verify)?;
            self.last.insert(id, tick);
        }
        Ok(true)
    }
}
