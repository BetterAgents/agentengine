//! Project one host world into the roots visible to one guest. All references are local to a projection.
use super::doll::{self, Body, Track};
use super::plan::{Change, Local, Names, NetId, Owner, Plan, When};
use super::{Multiplayer, PeerId, Wire};
use crate::library::Library;
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::{FRAME, get, malformed, put};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const ROOTS: usize = 256;
const REMOVE: u8 = 0;
const CREATE: u8 = 1;
const UPDATE: u8 = 2;
const DOLL: u8 = 3;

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
    down: BTreeMap<Entity, Body>,
}
impl Objects {
    pub fn sync<G: Multiplayer>(&mut self, game: &G, plan: &Plan<G>, library: &Library) -> Result<BTreeSet<PeerId>> {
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
        let before = std::mem::take(&mut self.down);
        if let Some(world) = game.world() {
            self.down = doll::bodies(world, library, before, |e| self.roots.contains_key(&e));
        }
        Ok(changed)
    }
    /// Whether a figure of this root is down. Its player gives no input then that a guest could replay.
    /// What falls on another root that it carries belongs to that one. After a `limp` that follows the physics of
    /// its tick this is false for one tick more, in which the host still moves the character as well.
    pub fn is_down(&self, entity: Entity) -> bool {
        self.down.contains_key(&entity)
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
    sent: BTreeMap<NetId, Sent>,
    down: BTreeMap<NetId, doll::Sent>,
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
    ) -> Result<Option<Vec<u8>>> {
        let names = objects.visible(game, plan, peer);
        if names.len() > ROOTS {
            return Err(limit());
        }
        let live: BTreeSet<_> = names.values().copied().collect();
        let mut ops = Vec::new();
        for id in self.sent.keys().filter(|id| !live.contains(id)) {
            REMOVE.write(&mut ops)?;
            id.write(&mut ops)?;
        }
        let mut structural = !ops.is_empty();
        self.sent.retain(|id, _| live.contains(id));
        self.down.retain(|id, _| live.contains(id));
        let world = game.world();
        for (&entity, &id) in &names {
            let world = world.ok_or_else(malformed)?;
            let root = objects.roots[&entity];
            let kind = &plan.kinds[root.kind as usize];
            let new = !self.sent.contains_key(&id);
            let sent =
                self.sent.entry(id).or_insert_with(|| Sent { owner: 0, values: BTreeMap::new(), sampled: Tick(0) });
            let cut = cuts.contains(&entity) || sent.owner != root.owner;
            let mut fields = Vec::new();
            for (i, field) in kind.fields.iter().enumerate() {
                if !new && (field.when == When::Spawn || (field.when == When::Sample && !cut)) {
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
                (if new { CREATE } else { UPDATE }).write(&mut ops)?;
                id.write(&mut ops)?;
                root.kind.write(&mut ops)?;
                root.owner.write(&mut ops)?;
                cut.write(&mut ops)?;
                put(&mut ops, &fields)?;
                sent.owner = root.owner;
            }
            let fall = match (objects.down.get(&entity), self.down.get(&id).copied()) {
                (Some(body), known) => body.reliable(known, new || cut, cuts)?.map(|(bytes, now, begins)| {
                    self.down.insert(id, now);
                    (bytes, begins)
                }),
                (None, Some(known)) => {
                    self.down.remove(&id);
                    Some((doll::end(world, entity, known)?, true))
                }
                (None, None) => None,
            };
            if let Some((bytes, turned)) = fall {
                structural |= turned;
                DOLL.write(&mut ops)?;
                id.write(&mut ops)?;
                put(&mut ops, &bytes)?;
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
    /// A link that still has `waiting` bytes to send gets fewer packets, or its full queue would push
    /// out the oldest, which are always the view, the motor and the owner's roots. The packets with
    /// the owner's roots, or else the first one, always go. What waits counts twice, so that on a
    /// thin link a new sample soon gets its turn and speech finds space as well.
    pub fn samples<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        tick: Tick,
        waiting: usize,
    ) -> Result<Vec<Vec<u8>>> {
        const BYTES: usize = agentengine_net::DATAGRAM - 18; // version, kind, tick, revision
        const PACKETS: usize = 8;
        // What the poses of figures that are down can take of one sample, for which there is a packet more.
        const POSES: usize = BYTES;
        let behind = 2 * waiting / agentengine_net::DATAGRAM;
        let mut result = Vec::new();
        let Some(world) = game.world() else { return Ok(result) };
        // Poses take turns. Those of the owner's figures go first. The others get less room on a link that is behind,
        // but one of them always goes.
        let mut down: Vec<_> = self
            .names
            .iter()
            .filter_map(|(entity, &id)| {
                let (body, sent) = (objects.down.get(entity)?, *self.down.get(&id)?);
                Some((self.sent[&id].owner != peer, sent.turn, id, body, sent))
            })
            .collect();
        down.sort_by_key(|&(other, turn, id, ..)| (other, turn, id));
        let (mut poses, mut used, mut one) = (BTreeMap::new(), 0, false);
        for (other, _, id, body, sent) in down {
            let Some(pose) = body.sample(sent, tick)? else { continue };
            let room = if other { POSES * PACKETS.saturating_sub(behind) / PACKETS } else { POSES };
            let size = 3 + pose.0.len();
            if used + size > room && (one || !other) {
                continue;
            }
            used += size;
            one |= other;
            poses.insert(id, pose);
        }
        let packets = PACKETS + usize::from(!poses.is_empty());
        let most = packets.saturating_sub(behind);
        let mut order: Vec<_> = self
            .names
            .iter()
            .filter(|(e, id)| {
                let kind = &plan.kinds[objects.roots[*e].kind as usize];
                poses.contains_key(*id) || kind.fields.iter().any(|field| field.when == When::Sample)
            })
            .map(|(&e, &id)| {
                let sent = &self.sent[&id];
                (sent.owner != peer, !poses.contains_key(&id), sent.sampled, id, e)
            })
            .collect();
        order.sort_unstable();
        // Roots with a pose go before those that only have a place. But the first of them and the longest waiting of
        // these take turns at the front, or large roots that fall would keep the others out for as long as they fall.
        let falls = !poses.is_empty();
        let own = order.partition_point(|&(other, ..)| !other);
        let places = own + order[own..].partition_point(|&(_, place, ..)| !place);
        if own < places && places < order.len() {
            order[own + 1..=places].rotate_right(1);
            if order[own + 1].2 < order[own].2 {
                order.swap(own, own + 1);
            }
        }
        let mut packet = Vec::new();
        for (i, (other, _, _, id, entity)) in order.into_iter().enumerate() {
            let kind = &plan.kinds[objects.roots[&entity].kind as usize];
            let mut bytes = Vec::new();
            for (index, field) in kind.fields.iter().enumerate() {
                if field.when != When::Sample {
                    continue;
                }
                (index as u8).write(&mut bytes)?;
                put(&mut bytes, &(field.encode)(world, entity, &self.names)?)?;
            }
            let mut pose = poses.remove(&id);
            // A root whose fields fill a packet has to wait for the pose in which its figure comes to rest. That pose
            // is not sent, but it has had its turn, or it would stand in the way of all others.
            if pose.as_ref().is_some_and(|(pose, _)| 13 + bytes.len() + pose.len() > BYTES) {
                pose = None;
                self.down.get_mut(&id).expect("chosen").turn = tick;
            }
            if let Some((pose, _)) = &pose {
                doll::FIELD.write(&mut bytes)?;
                put(&mut bytes, pose)?;
            }
            let size = 10 + bytes.len();
            if size > BYTES {
                return Err(Fault::new(format!("sample for root {} needs {size} bytes", kind.marker))
                    .fix(format!("keep the entire sample below {BYTES} bytes")));
            }
            if packet.len() + size > BYTES {
                result.push(std::mem::take(&mut packet));
                // With a pose the first of the others may fit beside no own root. It can open one packet more.
                let opens = falls && i == own;
                if result.len() >= packets || other && !opens && result.len() >= most {
                    return Ok(result);
                }
            }
            id.write(&mut packet)?;
            put(&mut packet, &bytes)?;
            self.sent.get_mut(&id).expect("visible").sampled = tick;
            if let Some((_, now)) = pose {
                self.down.insert(id, now);
            }
        }
        if !packet.is_empty() {
            result.push(packet);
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
    pub down: BTreeMap<NetId, Track>,
    changed: Option<Tick>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Create,
    Update,
    Cut,
    Sample,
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
) -> Result<(Vec<Update<'a>>, Option<&'a [u8]>)> {
    let kind = plan.kinds.get(kind as usize).ok_or_else(malformed)?;
    let mut seen = BTreeSet::new();
    let mut changes = Vec::new();
    let mut pose = None;
    while !bytes.is_empty() {
        let index = u8::read(&mut bytes)?;
        if index == doll::FIELD && mode == Mode::Sample && pose.is_none() {
            pose = Some(get(&mut bytes)?);
            continue;
        }
        let field = kind.fields.get(index as usize).ok_or_else(malformed)?;
        let allowed = match mode {
            Mode::Create => true,
            Mode::Update => field.when == When::Change,
            Mode::Cut => field.when != When::Spawn,
            Mode::Sample => field.when == When::Sample,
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
        let required = mode == Mode::Create || matches!(mode, Mode::Sample | Mode::Cut) && field.when == When::Sample;
        if required && !seen.contains(&(index as u8)) {
            return Err(malformed());
        }
    }
    Ok((changes, pose))
}

impl Replica {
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
            if let Some((peer, names)) = verify
                && (field.encode)(world, entity, names)? != original
            {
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
        let mut turned = false;
        while !bytes.is_empty() {
            let op = u8::read(&mut bytes)?;
            let id = u64::read(&mut bytes)?;
            if op == DOLL {
                let entity = next.local.get(&id).ok_or_else(malformed)?;
                let track = next.down.entry(id).or_default();
                turned |= track.reliable(tick, get(&mut bytes)?, cuts.contains(entity))?;
                continue;
            }
            if id == 0 || !touched.insert(id) || touched.len() > 2 * ROOTS {
                return Err(malformed());
            }
            if op == REMOVE {
                let entity = next.local.remove(&id).ok_or_else(malformed)?;
                next.kinds.remove(&id);
                next.last.remove(&id);
                next.down.remove(&id);
                world.despawn(entity);
                cuts.push(entity);
                continue;
            }
            let key = u8::read(&mut bytes)?;
            let kind = plan.kinds.get(key as usize).ok_or_else(malformed)?;
            let owner = u32::read(&mut bytes)?;
            let cut = bool::read(&mut bytes)?;
            let mode = if op == CREATE {
                Mode::Create
            } else if cut {
                Mode::Cut
            } else {
                Mode::Update
            };
            let (values, _) = fields(plan, key, get(&mut bytes)?, mode, owner == peer)?;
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
                UPDATE if next.kinds.get(&id) == Some(&key) => next.local[&id],
                _ => return Err(malformed()),
            };
            if op == UPDATE && !cut && world.get::<Owner>(entity).map_or(0, |o| o.0) != owner {
                return Err(malformed());
            }
            if owner == 0 {
                world.remove::<Owner>(entity);
            } else {
                world.insert(entity, Owner(owner));
            }
            if cut || op == CREATE {
                next.last.insert(id, tick);
                cuts.push(entity);
            }
            changes.push((entity, values));
        }
        let expected = self.revision.checked_add(u64::from(turned || !cuts.is_empty())).ok_or_else(malformed)?;
        if revision != expected {
            return Err(malformed());
        }
        let verify = next.verification();
        for (entity, values) in changes {
            next.install(&mut world, entity, tick, values, &verify)?;
        }
        *session
            .state
            .game
            .world_mut()
            .ok_or_else(|| Fault::new("a network guest has no mutable world").fix("implement Game::world_mut"))? =
            world;
        session.places.cut(&cuts);
        session.motion_history.cut(&cuts);
        for &e in &cuts {
            session.past.forget(e);
        }
        next.cuts = cuts;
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
            let (updates, pose) = fields(plan, key, data, Mode::Sample, false)?;
            if updates.is_empty() && pose.is_none() {
                return Err(malformed());
            }
            let pose = pose.map(|pose| self.down.get(&id).ok_or_else(malformed)?.read(tick, pose)).transpose()?;
            changes.push((id, entity, updates, pose));
        }
        if changes.is_empty() {
            return Ok(false);
        }
        let verify = self.verification();
        for (id, entity, updates, pose) in changes {
            self.install(world, entity, tick, updates, &verify)?;
            if let Some((track, pose)) = self.down.get_mut(&id).zip(pose) {
                track.sample(pose);
            }
            self.last.insert(id, tick);
        }
        Ok(true)
    }
}
