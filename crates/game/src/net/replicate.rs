//! Project one host world into the roots visible to one guest. All references are local to a projection.
use super::crowd::{self, Load};
use super::doll::{self, Body, Track};
use super::figure::{self, Source};
use super::plan::{Change, Local, Names, NetId, Owner, Plan, When};
use super::{Multiplayer, PLAYERS, PeerId, Wire};
use crate::library::Library;
use crate::session::Session;
use agentengine_core::{Aabb, Fault, Result, Tick, Vec3};
use agentengine_net::predict::INTERVAL;
use agentengine_net::stream::{FRAME, get, malformed, put};
use agentengine_world::{Entity, World};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// What one guest sees at most. The nearest come in, see [`crowd::order`].
pub(super) const ROOTS: usize = 1024;
/// Before the operations of a frame: its kind, the tick and the revision.
pub(super) const HEAD: usize = 1 + 8 + 8;
/// What has waited gets this much of a tick, so that it does not hold up speech and movement. On a busy link it is the
/// largest frame, because datagrams go first and an event has to wait until the frames before it have arrived.
pub(super) const PART: usize = 8 * 1024;
/// So often, in ticks, a crowded guest gets another choice of roots.
const CHOICE: u64 = 15;
/// In ticks. See [`Projection::pick`].
const MINUTE: u64 = 3600;
/// Samples until each root had its turn, no matter how many of them move. That is 1.8 seconds.
const TURNS: usize = 36;
/// How often the last place of what has stopped goes before it only has its turn. The first three go one sample after
/// the other, because with two lost in a row a guest would show the thing too far. From then on the wait doubles.
const REPEATS: u8 = 7;
const REMOVE: u8 = 0;
const CREATE: u8 = 1;
const UPDATE: u8 = 2;
const DOLL: u8 = 3;
const FIGURE: u8 = 4;
/// How the host calls the place of the limbs of a figure that is down.
const POSE: &str = "pose of the fall";

fn exhausted() -> Fault {
    Fault::new("the room has used up its network numbers").fix("open a new room")
}

/// The value stays with the host until it can be sent. That is no reason to stop the room or to send a guest away.
fn unsent(world: &World, root: Entity, field: &str, why: &Fault) -> Fault {
    Fault::new(format!(
        "warning: guests hear nothing new of `{}` for now, because its `{field}` cannot be sent: {}",
        world.label(root),
        why.cause
    ))
    .fix("repair the value on the host. The root goes again as soon as all of it can be sent")
}

struct Root {
    id: NetId,
    kind: u8,
    owner: PeerId,
    /// Known once there are more roots than one guest sees.
    size: Option<Aabb>,
    /// The sampled fields of this tick, encoded once for all guests.
    sample: OnceCell<Arc<[u8]>>,
}

/// Entity includes the generation. A marker change also ends a lifetime.
#[derive(Default)]
pub(super) struct Objects {
    next: NetId,
    roots: BTreeMap<Entity, Root>,
    owned: BTreeMap<PeerId, Vec<Entity>>,
    down: BTreeMap<Entity, Body>,
    figures: BTreeMap<Entity, Source>,
    /// What guests cannot get or see, for the log of the host.
    pub faults: Vec<Fault>,
    /// Entities with a marker that are no root, because of a mistake that was told.
    refused: BTreeSet<Entity>,
    /// Calls of `sync`, one a tick.
    ticks: u64,
}
impl Objects {
    /// For a world that has been played. Nobody can take a mistake out of it, so it costs only the root that has it.
    pub fn of_save() -> Self {
        Self { ticks: 1, ..Self::default() }
    }
    pub fn sync<G: Multiplayer>(&mut self, game: &G, plan: &Plan<G>, library: &Library) -> Result<BTreeSet<PeerId>> {
        let mut changed = BTreeSet::new();
        let mut now = BTreeMap::new();
        // Before the room begins a mistake stops it. Later it costs only the root that has it.
        let begins = self.ticks == 0;
        let mut wrong = BTreeMap::new();
        self.owned.clear();
        if let Some(world) = game.world() {
            for (index, kind) in plan.kinds.iter().enumerate() {
                for entity in (kind.collect)(world) {
                    if let Some(cell) = game.map().and_then(|map| map.owner(entity)) {
                        let fault = Fault::new(format!(
                            "{} belongs to map cell `{cell}` and has network marker `{}`",
                            world.label(entity),
                            kind.marker
                        ))
                        .fix("keep file scenery local and spawn a separate dynamic root on the host");
                        if begins {
                            return Err(fault);
                        }
                        wrong.insert(entity, fault);
                        continue;
                    }
                    let previous = self.roots.get(&entity).filter(|old| old.kind as usize == index);
                    let owner = world.get::<Owner>(entity).map_or(0, |o| o.0);
                    let id = if let Some(old) = previous {
                        if owner != old.owner {
                            changed.extend([old.owner, owner]);
                        }
                        old.id
                    } else {
                        self.next = self.next.checked_add(1).ok_or_else(exhausted)?;
                        self.next
                    };
                    if owner != 0 {
                        self.owned.entry(owner).or_default().push(entity);
                    }
                    let size = previous.and_then(|old| old.size);
                    let root = Root { id, kind: index as u8, owner, size, sample: OnceCell::new() };
                    if let Some(other) = now.insert(entity, root) {
                        let fault = Fault::new(format!(
                            "{} has both network markers `{}` and `{}`",
                            world.label(entity),
                            plan.kinds[other.kind as usize].marker,
                            kind.marker
                        ))
                        .fix("mark a network root with one prefab type");
                        if begins {
                            return Err(fault);
                        }
                        wrong.insert(entity, fault);
                    }
                }
            }
            now.retain(|entity, _| !wrong.contains_key(entity));
            self.owned.values_mut().for_each(|own| own.retain(|entity| !wrong.contains_key(entity)));
            if now.len() > ROOTS {
                let fresh: Vec<_> = now.iter().filter(|(_, root)| root.size.is_none()).map(|(&e, _)| e).collect();
                for entity in fresh {
                    let size = crowd::size(world, library, entity, |e| now.contains_key(&e));
                    now.get_mut(&entity).expect("collected").size = Some(size);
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
        let known = std::mem::replace(&mut self.refused, wrong.keys().copied().collect());
        for (_, fault) in wrong.into_iter().filter(|(entity, _)| !known.contains(entity)) {
            let cause = format!("warning: guests do not get a root for now: {}", fault.cause);
            self.faults.push(Fault { cause, ..fault });
        }
        let (before, figures) = (std::mem::take(&mut self.down), std::mem::take(&mut self.figures));
        self.ticks += 1;
        if let Some(world) = game.world() {
            let is_root = |e| self.roots.contains_key(&e);
            self.down = doll::bodies(world, library, before, is_root);
            self.figures = figure::sources(world, library, figures, self.ticks, is_root, &mut self.faults);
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
    /// The player who owns this root, 0 for nobody. Nothing if it is no root.
    pub fn owner(&self, entity: Entity) -> Option<PeerId> {
        self.roots.get(&entity).map(|root| root.owner)
    }
    pub fn owned(&self, peer: PeerId) -> &[Entity] {
        self.owned.get(&peer).map_or(&[], Vec::as_slice)
    }
    pub fn kind(&self, entity: Entity) -> Option<usize> {
        self.roots.get(&entity).map(|root| usize::from(root.kind))
    }
    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.roots.keys().copied()
    }
    pub fn size(&self, entity: Entity) -> Aabb {
        self.roots.get(&entity).and_then(|root| root.size).unwrap_or_default()
    }
    fn is_visible<G: Multiplayer>(&self, world: &World, plan: &Plan<G>, peer: PeerId, entity: Entity) -> bool {
        self.kind(entity).is_some_and(|kind| (plan.kinds[kind].visible)(world, entity, peer))
    }
    pub fn visible<G: Multiplayer>(&self, game: &G, plan: &Plan<G>, peer: PeerId) -> Names {
        let Some(world) = game.world() else { return Names::new() };
        let seen = self.roots.iter().filter(|(entity, _)| self.is_visible(world, plan, peer, **entity));
        seen.map(|(e, r)| (*e, r.id)).collect()
    }
    /// These fields hold no references, so they are the same for all guests. Returns why they cannot go.
    fn sample<G: Multiplayer>(
        &self,
        world: &World,
        plan: &Plan<G>,
        entity: Entity,
        names: &Names,
    ) -> Result<Arc<[u8]>> {
        let root = &self.roots[&entity];
        if let Some(known) = root.sample.get() {
            return Ok(known.clone());
        }
        let mut bytes = Vec::new();
        for (index, field) in plan.kinds[usize::from(root.kind)].fields.iter().enumerate() {
            if field.when == When::Sample {
                let value =
                    (field.encode)(world, entity, names).map_err(|why| unsent(world, entity, field.name, &why))?;
                (index as u8).write(&mut bytes)?;
                put(&mut bytes, &value)?;
            }
        }
        if 10 + bytes.len() > BYTES {
            return Err(too_long(world, plan, entity, root));
        }
        let bytes: Arc<[u8]> = bytes.into();
        Ok(root.sample.get_or_init(|| bytes).clone())
    }
}

/// All sampled fields of a root go together in one packet.
fn too_long<G: Multiplayer>(world: &World, plan: &Plan<G>, entity: Entity, root: &Root) -> Fault {
    let sampled = plan.kinds[usize::from(root.kind)].fields.iter().filter(|field| field.when == When::Sample);
    let names: Vec<_> = sampled.map(|field| field.name).collect();
    let why = Fault::new(format!("the sampled fields of one root need more than {BYTES} bytes"));
    unsent(world, entity, &names.join("`, `"), &why)
        .fix("sample fewer or smaller fields, or send some of them `on_change`")
}

struct Sent {
    entity: Entity,
    owner: PeerId,
    values: BTreeMap<u8, Vec<u8>>,
    /// When its last place went, in a sample or with a reliable change.
    sampled: Tick,
    /// The sampled fields that this guest got last. When they differ, the root has moved for this guest.
    last: Arc<[u8]>,
    /// How often the last place has gone again, because a packet can be lost.
    repeats: u8,
    /// The guest may not see it any more, but does not know that yet. It comes back only as a new one.
    leaves: bool,
}

impl Sent {
    /// Whether what stands goes again in this sample. After it has stopped that is soon and then more and more seldom, so
    /// a guest that has heard nothing for a while is right again after about as long, and after [`TURNS`] at the latest.
    /// These turns are spread over the numbers, or all that has come together would go together each time.
    fn is_due(&self, id: NetId, tick: Tick) -> bool {
        let (turns, waited) = (TURNS as u64, tick.0 / INTERVAL - self.sampled.0 / INTERVAL);
        if self.repeats < REPEATS {
            waited >= 1 << self.repeats.saturating_sub(2)
        } else {
            waited >= turns || (tick.0 / INTERVAL + id).is_multiple_of(turns)
        }
    }
}

/// A change that did not fit. The fields are not kept, because later ones replace them, but a cut is.
struct Late {
    since: u64,
    cut: bool,
    large: bool,
    /// The host knows that a value of it cannot be sent.
    told: bool,
}

/// The nearest of too many roots.
struct Crowd {
    names: Names,
    until: u64,
    /// More than all places are for the own roots, so one that is missing is no reason to choose again.
    own: bool,
    all: usize,
    common: usize,
}

/// What a guest can take of reliable operations in this tick, in bytes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Space {
    pub all: usize,
    /// A root that needs more than `all` can take this much when it goes alone.
    pub alone: usize,
    /// At most this much of it is for what has waited.
    pub late: usize,
}
#[cfg(test)]
impl Space {
    pub const WHOLE: Self = Self { all: FRAME - HEAD, alone: FRAME - HEAD, late: PART };
}

/// The reliable operations for one root. Nothing of the projection changes before it goes.
struct Op {
    entity: Entity,
    id: NetId,
    owner: PeerId,
    kind: u8,
    new: bool,
    cut: bool,
    /// The fall of its figure begins or ends.
    turns: bool,
    /// Another body falls than the one that the guest knows.
    replaces: bool,
    /// It needs more than a whole frame, so it never goes.
    large: bool,
    /// Why it cannot go whatever its size is. Then it counts as too large.
    unsent: Option<Fault>,
    bytes: Vec<u8>,
    values: Vec<(u8, Vec<u8>)>,
    sample: Option<Vec<u8>>,
    down: Option<Option<doll::Sent>>,
    figure: Option<u64>,
}

/// What all roots have in common while one guest gets its operations.
struct Scope<'a, G: Multiplayer> {
    objects: &'a Objects,
    world: &'a World,
    plan: &'a Plan<G>,
    peer: PeerId,
    cuts: &'a [Entity],
}

/// One root in a sample.
struct Place {
    id: NetId,
    other: bool,
    posed: bool,
    /// Whether another player owns it.
    player: bool,
    sampled: Tick,
    moved: bool,
    again: bool,
    fields: Arc<[u8]>,
    /// Missing in spite of `posed` if it does not fit beside the fields.
    pose: Option<(Vec<u8>, doll::Sent)>,
}
impl Place {
    fn size(&self) -> usize {
        10 + self.fields.len() + self.pose.as_ref().map_or(0, |(pose, _)| 3 + pose.len())
    }
}

/// What one connection has already been sent. Sampled fields never depend on an older sample.
#[derive(Default)]
pub(super) struct Projection {
    pub revision: u64,
    sent: BTreeMap<NetId, Sent>,
    down: BTreeMap<NetId, doll::Sent>,
    /// The version of each figure that the guest has.
    figures: BTreeMap<NetId, u64>,
    /// What the guest knows after this tick.
    pub names: Names,
    late: BTreeMap<NetId, Late>,
    crowd: Option<Crowd>,
    /// Where the player looks from, or did last.
    eyes: Vec<Vec3>,
    /// The turn in which what had waited last went before the own roots.
    ahead: u64,
    /// Calls of `changes`, one a tick.
    turn: u64,
    pub load: Load,
    /// Roots that were left out of the last sample because of a value that cannot be sent.
    unsent: BTreeSet<NetId>,
    /// The same for the motor of the player.
    pub is_motor_unsent: bool,
    /// What the host has to hear of that, once each time.
    pub faults: Vec<Fault>,
}

fn kinds(counts: impl Iterator<Item = (usize, usize)>) -> usize {
    let mut sum = BTreeMap::new();
    counts.for_each(|(kind, count)| *sum.entry(kind).or_insert(0) += count);
    sum.into_iter().max_by_key(|&(_, count)| count).map_or(0, |(kind, _)| kind)
}

impl Projection {
    /// Whether the guest still sees this root where it was before a cut, or with another owner.
    pub fn is_behind_a_cut(&self, id: NetId) -> bool {
        self.late.get(&id).is_some_and(|late| late.cut)
    }

    /// From now on the guest waits for what it does not have. Until now it was loading.
    pub fn joins(&mut self) {
        self.late.values_mut().for_each(|late| late.since = self.turn);
        self.load.since = 0;
    }

    /// The roots that this guest should know, at most [`ROOTS`]. With more of them it keeps the nearest for a while.
    fn choose<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        cuts: &[Entity],
    ) -> Names {
        if let Some((crowd, world)) = self.crowd.as_ref().zip(game.world())
            && self.turn < crowd.until
            && objects.owned(peer).iter().all(|e| {
                !cuts.contains(e)
                    && (crowd.own || crowd.names.contains_key(e) || !objects.is_visible(world, plan, peer, *e))
            })
        {
            let still =
                |entity: Entity, id| objects.id(entity) == Some(id) && objects.is_visible(world, plan, peer, entity);
            return crowd.names.iter().filter(|(e, id)| still(**e, **id)).map(|(&e, &id)| (e, id)).collect();
        }
        let mut names = objects.visible(game, plan, peer);
        let all = names.len();
        self.crowd = None;
        if all > ROOTS {
            let common = kinds(names.keys().map(|&e| (objects.kind(e).unwrap_or_default(), 1)));
            let known = |id| self.sent.contains_key(&id);
            let order = crowd::order(objects, game, plan, peer, &names, known, &self.eyes);
            let own = objects.owner(order[ROOTS].0) == Some(peer);
            names = order.into_iter().take(ROOTS).collect();
            // Guests who have joined together choose in different ticks.
            let until = self.turn + CHOICE - (self.turn + u64::from(peer)) % CHOICE;
            self.crowd = Some(Crowd { names: names.clone(), until, own, all, common });
        }
        names
    }

    /// What this root needs now, compared to what the guest knows.
    fn operation<G: Multiplayer>(&self, scope: &Scope<'_, G>, names: &Names, entity: Entity) -> Result<Option<Op>> {
        let &Scope { objects, world, plan, peer, cuts } = scope;
        let root = &objects.roots[&entity];
        let (id, owner) = (root.id, root.owner);
        let sent = self.sent.get(&id);
        let new = sent.is_none();
        let cut = cuts.contains(&entity) || sent.map_or(0, |sent| sent.owner) != owner || self.is_behind_a_cut(id);
        let (mut fields, mut values, mut sample) = (Vec::new(), Vec::new(), Vec::new());
        let (mut large, mut fails) = (false, None);
        for (i, field) in plan.kinds[root.kind as usize].fields.iter().enumerate() {
            let i = i as u8;
            if !new && (field.when == When::Spawn || (field.when == When::Sample && !cut)) {
                continue;
            }
            let value = if field.private && owner != peer { Ok(vec![0]) } else { (field.encode)(world, entity, names) };
            let value = match value {
                Ok(value) => value,
                Err(why) => {
                    large = true;
                    fails.get_or_insert_with(|| unsent(world, entity, field.name, &why));
                    if field.when == When::Change {
                        values.push((i, Vec::new()));
                    }
                    continue;
                }
            };
            if field.when == When::Change && sent.is_some_and(|sent| sent.values.get(&i) == Some(&value)) {
                continue;
            }
            // Behind the fields is the length of the operation and before them who it is for.
            if fields.len() + value.len() + 64 > FRAME - HEAD {
                large = true;
            } else {
                i.write(&mut fields)?;
                put(&mut fields, &value)?;
            }
            match field.when {
                When::Change => values.push((i, value)),
                When::Sample if !large => {
                    i.write(&mut sample)?;
                    put(&mut sample, &value)?;
                }
                _ => {}
            }
        }
        if (new || cut) && !large && 10 + sample.len() > BYTES {
            large = true;
            fails = Some(too_long(world, plan, entity, root));
        }
        let mut bytes = Vec::new();
        if new || cut || !fields.is_empty() {
            (if new { CREATE } else { UPDATE }).write(&mut bytes)?;
            id.write(&mut bytes)?;
            root.kind.write(&mut bytes)?;
            owner.write(&mut bytes)?;
            cut.write(&mut bytes)?;
            put(&mut bytes, &fields)?;
        }
        let mut replaces = false;
        let (fall, down) = match (objects.down.get(&entity), self.down.get(&id).copied()) {
            (Some(body), known) => match body.reliable(known, new || cut, cuts) {
                Ok(Some((bytes, now, begins))) => {
                    replaces = begins && known.is_some();
                    (Some((bytes, begins)), Some(Some(now)))
                }
                Ok(None) => (None, None),
                Err(why) => {
                    large = true;
                    fails.get_or_insert_with(|| unsent(world, entity, POSE, &why));
                    (None, None)
                }
            },
            (None, Some(known)) => (Some((doll::end(world, entity, known)?, true)), Some(None)),
            (None, None) => (None, None),
        };
        let mut turns = false;
        if let Some((fall, turned)) = fall {
            turns = turned;
            DOLL.write(&mut bytes)?;
            id.write(&mut bytes)?;
            u16::try_from(fall.len()).map_err(|_| malformed())?.write(&mut bytes)?;
            bytes.extend(fall);
        }
        let figure = objects.figures.get(&entity).filter(|f| new || self.figures.get(&id) != Some(&f.version));
        if let Some(figure) = figure {
            let figure = figure.write(objects.ticks)?;
            FIGURE.write(&mut bytes)?;
            id.write(&mut bytes)?;
            // Beside large fields it can be too much for a frame. Then the root waits, and that is no reason to stop.
            u16::try_from(figure.len()).map_err(|_| malformed())?.write(&mut bytes)?;
            bytes.extend(figure);
        }
        large |= bytes.len() > FRAME - HEAD;
        let sample = (new || cut).then_some(sample);
        let kind = root.kind;
        Ok((large || !bytes.is_empty()).then_some(Op {
            entity,
            id,
            owner,
            kind,
            new,
            cut,
            turns,
            replaces,
            large,
            unsent: fails,
            bytes,
            values,
            sample,
            down,
            figure: figure.map(|figure| figure.version),
        }))
    }

    fn all_fit(&self, ops: &[Op], space: Space) -> bool {
        ops.iter().map(|op| op.bytes.len()).sum::<usize>() <= space.all
            && !ops.iter().any(|op| op.large || self.late.contains_key(&op.id))
    }

    /// Which of these go in this tick when not all fit.
    ///
    /// The own root that has waited longest goes first. Then what has waited of all others gets its part, if this tick
    /// has one for it, the longest waiting first. There a root of a player counts as a minute older, so it goes before
    /// nearly everything and yet keeps nobody waiting for ever. Then come the other own roots and then what is new, in
    /// the order of [`crowd::order`].
    ///
    /// Something that needs more than its part goes when there is still space for it. If the own root takes that space,
    /// it goes before the own root, in one of [`CHOICE`] ticks at most. And if the link has no space for it at all,
    /// nothing new goes until it has, or small ones would fill the queue again and again. For an own root without
    /// space nothing goes.
    ///
    /// Because one waits, another that names or carries it can get different fields and become too large. It does not
    /// go, and in the next tick it stands behind all others, so that the one for which it waits can go first.
    fn pick(&mut self, ops: &[Op], peer: PeerId, space: Space, order: &BTreeMap<NetId, usize>) -> BTreeSet<NetId> {
        let since = |op: &Op| self.late.get(&op.id).map(|late| late.since);
        let place = |op: &Op| order.get(&op.id).copied();
        let was_large = |op: &&Op| self.late.get(&op.id).is_some_and(|late| late.large);
        let (last, ops): (Vec<_>, Vec<_>) = ops.iter().filter(|op| !op.large).partition(was_large);
        let (mut own, others): (Vec<_>, Vec<_>) = ops.into_iter().partition(|op| op.owner == peer);
        let (mut waits, mut new): (Vec<_>, Vec<_>) = others.into_iter().partition(|op| since(op).is_some());
        own.sort_by_key(|op| (since(op).unwrap_or(u64::MAX), place(op)));
        waits.sort_by_key(|op| (since(op).unwrap_or(0) + if op.owner == 0 { MINUTE } else { 0 }, place(op)));
        new.sort_by_key(|op| place(op));

        let (mut go, mut used) = (BTreeSet::new(), 0);
        let put = |go: &mut BTreeSet<NetId>, used: &mut usize, op: &Op| {
            let size = op.bytes.len();
            let fits = *used + size <= space.all || *used == 0 && size <= space.alone;
            if fits && go.insert(op.id) {
                *used += size;
            }
            fits
        };
        let first = |ops: &[&Op]| ops.first().map(|op| op.bytes.len()).filter(|&size| size <= space.alone);
        let ahead = space.late > 0
            && self.turn >= self.ahead + CHOICE
            && first(&own).zip(first(&waits)).is_some_and(|(own, other)| own + other > space.all);
        if !ahead && own.first().is_some_and(|op| !put(&mut go, &mut used, op)) {
            return go;
        }
        let mut part = 0;
        for op in waits.iter().filter(|_| space.late > 0) {
            let size = op.bytes.len();
            if part > 0 && part + size > space.late {
                continue;
            }
            if put(&mut go, &mut used, op) {
                part += size;
            } else if part == 0 {
                break;
            }
        }
        for op in own {
            if !go.contains(&op.id) {
                put(&mut go, &mut used, op);
            }
        }
        if waits.first().is_none_or(|op| go.contains(&op.id) || used + op.bytes.len() <= space.alone) {
            for op in new {
                put(&mut go, &mut used, op);
            }
        }
        for op in last {
            put(&mut go, &mut used, op);
        }
        if ahead {
            self.ahead = self.turn;
        }
        go
    }

    /// The reliable operations of this tick, never more than there is space for. What does not fit waits, and a tick
    /// that comes later sends the state of then. So a root is always whole, but two that change together can reach the
    /// guest in different ticks.
    pub fn changes<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        cuts: &[Entity],
        (tick, space): (Tick, Space),
    ) -> Result<Option<Vec<u8>>> {
        self.turn += 1;
        crowd::look(objects, game, peer, &mut self.eyes);
        let mut names = self.choose(objects, game, plan, peer, cuts);
        self.load = match &self.crowd {
            Some(crowd) => {
                Load { roots: crowd.all, out: crowd.all - crowd.names.len(), common: crowd.common, ..Load::default() }
            }
            None if crowd::is_close(names.len(), ROOTS) => {
                let common = kinds(names.keys().map(|&e| (objects.kind(e).unwrap_or_default(), 1)));
                Load { roots: names.len(), common, ..Load::default() }
            }
            None => Load { roots: names.len(), ..Load::default() },
        };
        let mut live: Vec<_> = names.values().copied().collect();
        live.sort_unstable();
        // Both are in the order of their numbers.
        let (mut rest, mut leave) = (live.iter().copied().peekable(), false);
        for (&id, sent) in &mut self.sent {
            while rest.next_if(|&other| other < id).is_some() {}
            sent.leaves |= rest.peek() != Some(&id);
            leave |= sent.leaves;
        }
        let stays = |id: &NetId| live.binary_search(id).is_ok() && self.sent.get(id).is_none_or(|sent| !sent.leaves);
        self.down.retain(|id, _| stays(id));
        self.figures.retain(|id, _| stays(id));
        self.late.retain(|id, _| stays(id));
        // One that is visible again before the guest has heard that it left comes back as a new one, a tick later.
        if leave {
            names.retain(|_, id| self.sent.get(id).is_none_or(|sent| !sent.leaves));
        }
        let mut ops = Vec::new();
        let gone: Vec<_> = self.sent.iter().filter(|(_, sent)| sent.leaves).map(|(&id, _)| id).collect();
        for id in gone.into_iter().take(space.all / 9) {
            REMOVE.write(&mut ops)?;
            id.write(&mut ops)?;
            self.sent.remove(&id);
        }
        let mut structural = !ops.is_empty();
        let scope = game.world().map(|world| Scope { objects, world, plan, peer, cuts });
        let stage = |view: &Self, entities: Vec<Entity>, names: &Names| -> Result<Vec<Op>> {
            let Some(scope) = &scope else { return Ok(Vec::new()) };
            entities.into_iter().filter_map(|e| view.operation(scope, names, e).transpose()).collect()
        };
        // What needs more than a frame never goes. It was so in the last tick, and most likely it still is.
        let mut later = Vec::new();
        let large = names
            .iter()
            .map(|(&e, &id)| (e, id))
            .filter(|(_, id)| self.late.get(id).is_some_and(|late| late.large) && !self.sent.contains_key(id));
        for (entity, id) in large.collect::<Vec<_>>() {
            names.remove(&entity);
            match stage(self, vec![entity], &names)?.pop() {
                Some(op) if op.large => later.push(op),
                _ => drop(names.insert(entity, id)),
            }
        }
        let mut staged = stage(self, names.keys().copied().collect(), &names)?;
        if staged.iter().any(|op| op.large) {
            let (large, others): (Vec<_>, Vec<_>) = staged.into_iter().partition(|op| op.large);
            let shown = names.len();
            names.retain(|entity, _| !large.iter().any(|op| op.new && op.entity == *entity));
            let entities = others.iter().map(|op| op.entity).collect();
            staged = if names.len() < shown { stage(self, entities, &names)? } else { others };
            later.extend(large);
        }
        // One that becomes too large only because another waits comes later, and is no fault.
        self.load.large = later.iter().find(|op| op.unsent.is_none()).map(|op| usize::from(op.kind));
        // Whatever needs nothing now does not wait any more, for example a figure that has moved on.
        if !self.late.is_empty() {
            let needed: BTreeSet<_> = staged.iter().chain(&later).map(|op| op.id).collect();
            self.late.retain(|id, _| needed.contains(id));
        }
        self.load.bytes = ops.len() + staged.iter().chain(&later).map(|op| op.bytes.len()).sum::<usize>();
        if crowd::is_close(self.load.bytes, FRAME) {
            self.load.heavy = kinds(staged.iter().chain(&later).map(|op| (usize::from(op.kind), op.bytes.len())));
        }
        let space = Space { all: space.all - ops.len(), alone: space.alone - ops.len(), ..space };
        let mut order = None;
        while !self.all_fit(&staged, space) {
            let order = order.get_or_insert_with(|| {
                let known = |id| self.sent.contains_key(&id);
                let order = crowd::order(objects, game, plan, peer, &names, known, &self.eyes);
                order.into_iter().enumerate().map(|(i, (_, id))| (id, i)).collect()
            });
            let go = self.pick(&staged, peer, space, order);
            if go.len() == staged.len() {
                break;
            }
            let (now, wait): (Vec<_>, Vec<_>) = staged.into_iter().partition(|op| go.contains(&op.id));
            let shown = names.len();
            for op in &wait {
                if op.new {
                    names.remove(&op.entity);
                }
            }
            // A reference to a root that comes later is None until then.
            staged =
                if names.len() < shown { stage(self, now.iter().map(|op| op.entity).collect(), &names)? } else { now };
            later.extend(wait);
        }
        for op in staged {
            structural |= op.new || op.cut || op.turns;
            ops.extend(op.bytes);
            let sent = self.sent.entry(op.id).or_insert_with(|| Sent {
                entity: op.entity,
                owner: 0,
                values: BTreeMap::new(),
                sampled: Tick(0),
                last: Arc::default(),
                repeats: 0,
                leaves: false,
            });
            sent.owner = op.owner;
            sent.values.extend(op.values);
            if let Some(sample) = op.sample {
                // It cannot be lost, so it need not pass what moves. A second place soon tells the guest that it stands.
                sent.last = sample.into();
                (sent.sampled, sent.repeats) = (tick, 2);
            }
            if let Some(down) = op.down {
                self.down.remove(&op.id);
                self.down.extend(down.map(|now| (op.id, now)));
            }
            self.figures.extend(op.figure.map(|version| (op.id, version)));
            self.late.remove(&op.id);
        }
        for op in &mut later {
            if let Some(sent) = self.sent.get_mut(&op.id) {
                // Until it goes, the value can return to what the guest got last, or name a root that has left the guest
                // and come back. So it goes in any case.
                for (i, _) in &op.values {
                    sent.values.remove(i);
                }
            }
            let late =
                self.late.entry(op.id).or_insert(Late { since: self.turn, cut: false, large: false, told: false });
            let fault = op.unsent.take();
            let told = std::mem::replace(&mut late.told, fault.is_some());
            self.faults.extend(fault.filter(|_| !told));
            late.large = op.large;
            late.cut |= !op.new && (op.cut || op.replaces);
        }
        if !later.is_empty() {
            self.load.heavy = kinds(later.iter().map(|op| (usize::from(op.kind), op.bytes.len())));
            self.load.late = later.len();
            let first =
                later.iter().filter(|op| !op.large).filter_map(|op| self.late.get(&op.id)).map(|late| late.since);
            self.load.since = first.min().map_or(0, |first| self.turn - first + 1);
        }
        self.names = names;
        if ops.is_empty() {
            return Ok(None);
        }
        if structural {
            self.revision = self.revision.checked_add(1).ok_or_else(exhausted)?;
        }
        Ok(Some(ops))
    }

    /// Pack complete objects that have moved or are due, see [`Sent::is_due`]. Reserve the first bytes for the owner's
    /// roots and rotate the rest by the last tick on which they fit. No delta depends on a lost packet.
    /// A link that still has `waiting` bytes to send gets fewer packets, or its full queue would push
    /// out the oldest, which are always the view, the motor and the owner's roots. The owner's roots always
    /// go in up to half of what is left, or in one packet, and what they own beyond that takes turns
    /// with all others, for which there is one packet at least. Without so many the first packet
    /// always goes. What waits counts twice, so that on a thin link a new sample soon gets its turn
    /// and speech finds space as well. There are at most `limit` packets. Two more are possible: one for others beside
    /// many own roots, and one that a figure that falls opens.
    pub fn samples<G: Multiplayer>(
        &mut self,
        objects: &Objects,
        game: &G,
        plan: &Plan<G>,
        peer: PeerId,
        tick: Tick,
        (waiting, limit): (usize, usize),
    ) -> Result<Vec<Vec<u8>>> {
        const PACKETS: usize = 8;
        // What the poses of figures that are down can take of one sample, for which there is a packet more.
        const POSES: usize = BYTES;
        let behind = 2 * waiting / agentengine_net::DATAGRAM;
        let Some(world) = game.world() else { return Ok(Vec::new()) };
        // Poses take turns. Those of the owner's figures go first. The others get less room on a link that is behind,
        // but one of them always goes.
        let mut down: Vec<_> = self
            .names
            .iter()
            .filter(|(_, id)| !self.is_behind_a_cut(**id))
            .filter_map(|(entity, &id)| {
                let (body, sent) = (objects.down.get(entity)?, *self.down.get(&id)?);
                Some((self.sent[&id].owner != peer, sent.turn, id, body, sent))
            })
            .collect();
        down.sort_by_key(|&(other, turn, id, ..)| (other, turn, id));
        let (mut poses, mut used, mut one) = (BTreeMap::new(), 0, false);
        let mut fails = Vec::new();
        for (other, _, id, body, sent) in down {
            let pose = match body.sample(sent, tick) {
                Ok(Some(pose)) => pose,
                Ok(None) => continue,
                Err(why) => {
                    fails.push((id, unsent(world, self.sent[&id].entity, POSE, &why)));
                    continue;
                }
            };
            let room = if other { POSES * PACKETS.saturating_sub(behind).min(limit) / PACKETS } else { POSES };
            let size = 3 + pose.0.len();
            if used + size > room && (one || !other) {
                continue;
            }
            used += size;
            one |= other;
            poses.insert(id, pose);
        }
        let packets = PACKETS + usize::from(!poses.is_empty());
        let mut most = packets.saturating_sub(behind).min(limit);
        let (mut places, mut rests) = (Vec::new(), 0);
        for (&id, sent) in self.sent.iter().filter(|(_, sent)| !sent.leaves) {
            let entity = sent.entity;
            let root = &objects.roots[&entity];
            let kind = &plan.kinds[root.kind as usize];
            let posed = poses.contains_key(&id);
            // A place would show the guest how the root slides to where it was put.
            if self.is_behind_a_cut(id) || !posed && !kind.fields.iter().any(|field| field.when == When::Sample) {
                continue;
            }
            let fields = match objects.sample(world, plan, entity, &self.names) {
                Ok(fields) => fields,
                Err(fault) => {
                    fails.push((id, fault));
                    // Its pose has had its turn as well.
                    if poses.remove(&id).is_some() {
                        self.down.get_mut(&id).expect("chosen").turn = tick;
                    }
                    continue;
                }
            };
            let other = sent.owner != peer;
            let moved = *fields != *sent.last;
            // Without prediction the guest shows the root of its motor by its samples, and it may have moved it before.
            let is_motor = !other && plan.rules.iter().any(|rule| rule.marker == kind.marker);
            if !moved && !posed && !is_motor && !sent.is_due(id, tick) {
                rests += usize::from(other);
                continue;
            }
            // A root whose fields fill a packet has to wait for the pose in which its figure comes to rest. That pose
            // is not sent, but it has had its turn, or it would stand in the way of all others.
            let pose = poses.remove(&id).filter(|(pose, _)| 13 + fields.len() + pose.len() <= BYTES);
            places.push(Place {
                id,
                other,
                posed,
                player: sent.owner != 0,
                sampled: sent.sampled,
                moved,
                again: sent.repeats < 2,
                fields,
                pose,
            });
        }
        let known = std::mem::replace(&mut self.unsent, fails.iter().map(|&(id, _)| id).collect());
        self.faults.extend(fails.into_iter().filter(|(id, _)| !known.contains(id)).map(|(_, fault)| fault));
        places.sort_by_key(|place| (place.other, !place.posed, place.sampled, place.id));
        let arrange = |places: &mut Vec<Place>| {
            let own = places.partition_point(|place| !place.other);
            let falls = places[own..].partition_point(|place| place.posed);
            take_turns(&mut places[own..], falls);
            (own, falls)
        };
        let (mut own, mut falls) = arrange(&mut places);
        // With a pose the first of the others may fit beside no own root. It can open one packet more.
        let mut opens = (packets > PACKETS).then_some(own);
        let (mut result, mut count) = pack(&places, packets, most, opens)?;
        if count < places.len() {
            // Who owns more than half of what the link takes leaves the rest to turns with all others.
            let (whole, mut bytes) = (most.max(2), 0);
            let half = places[..own].iter().take_while(|place| {
                bytes += place.size();
                bytes <= whole / 2 * BYTES
            });
            let half = half.count();
            if half < own {
                most = whole;
                for place in &mut places[half..own] {
                    (place.other, place.player) = (true, false);
                }
                places.sort_by_key(|place| (place.other, !place.posed, place.sampled, place.id));
                (own, falls) = arrange(&mut places);
                opens = opens.map(|_| own);
            }
            let others = places.split_off(own);
            places.extend(crowded(others, rests, falls > 0, most * BYTES / 2));
            (result, count) = pack(&places, packets, most, opens)?;
        }
        for place in places.into_iter().take(count) {
            let sent = self.sent.get_mut(&place.id).expect("visible");
            sent.sampled = tick;
            sent.repeats = if place.moved { 0 } else { (sent.repeats + 1).min(REPEATS) };
            sent.last = place.fields;
            if let Some((_, now)) = place.pose {
                self.down.insert(place.id, now);
            } else if place.posed {
                self.down.get_mut(&place.id).expect("chosen").turn = tick;
            }
        }
        Ok(result)
    }
}

const BYTES: usize = agentengine_net::DATAGRAM - 18; // version, kind, tick, revision

/// Roots with a pose go before those that only have a place. But the first of them and the longest waiting of
/// these take turns at the front, or large roots that fall would keep the others out for as long as they fall.
fn take_turns(others: &mut [Place], falls: usize) {
    if 0 < falls && falls < others.len() {
        others[1..=falls].rotate_right(1);
        if others[1].sampled < others[0].sampled {
            others.swap(0, 1);
        }
    }
}

/// The order when not all of these fit into one sample. The first two stay while something `falls`. The roots of other
/// players that have moved for this guest go next, then the poses, and then all others that have moved. The last place
/// of what has stopped goes twice more. The players get at most `reserve` bytes. A part of the space, but at most half
/// of that, stays for those that have waited longest, moved or not. So a guest that has lost a packet is right again soon.
/// That part is as large as if the `rests` that are not due had come as well, because their turn comes too.
fn crowded(mut first: Vec<Place>, rests: usize, falls: bool, reserve: usize) -> Vec<Place> {
    let others = first.split_off(if falls { first.len().min(2) } else { 0 });
    let moves = |place: &Place| place.moved || place.again;
    let (mut left, mut bytes) = (PLAYERS, 0);
    let (players, others): (Vec<_>, Vec<_>) = others.into_iter().partition(|place| {
        let ahead = place.player && !place.posed && moves(place) && left > 0;
        let ahead = ahead && (bytes == 0 || bytes + place.size() <= reserve);
        if ahead {
            left -= 1;
            bytes += place.size();
        }
        ahead
    });
    let (posed, mut places): (Vec<_>, Vec<_>) = others.into_iter().partition(|place| place.posed);
    let (turns, mut bytes) = ((places.len() + rests).div_ceil(TURNS), 0);
    let kept = places.iter().take(turns).take_while(|place| {
        bytes += place.size();
        bytes <= reserve / 2
    });
    let kept = kept.count().max(1).min(places.len());
    places[kept..].sort_by_key(|place| !moves(place));
    first.extend(players.into_iter().chain(posed).chain(places));
    first
}

/// As many as fit, and how many these are.
fn pack(places: &[Place], packets: usize, most: usize, opens: Option<usize>) -> Result<(Vec<Vec<u8>>, usize)> {
    let mut result = Vec::new();
    let mut packet = Vec::new();
    for (i, place) in places.iter().enumerate() {
        if packet.len() + place.size() > BYTES {
            result.push(std::mem::take(&mut packet));
            if result.len() >= packets || place.other && opens != Some(i) && result.len() >= most {
                return Ok((result, i));
            }
        }
        place.id.write(&mut packet)?;
        ((place.size() - 10) as u16).write(&mut packet)?;
        packet.extend_from_slice(&place.fields);
        if let Some((pose, _)) = &place.pose {
            doll::FIELD.write(&mut packet)?;
            put(&mut packet, pose)?;
        }
    }
    if !packet.is_empty() {
        result.push(packet);
    }
    Ok((result, places.len()))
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
    pub figures: BTreeMap<NetId, figure::Track>,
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
    /// reference escapes on failure. Clone only for reliable changes of the world, never for movement packets or for what
    /// a figure does.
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
        let mut copy = None;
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
            if op == FIGURE {
                next.local.get(&id).ok_or_else(malformed)?;
                next.figures.entry(id).or_default().read(tick, get(&mut bytes)?)?;
                continue;
            }
            if id == 0 || !touched.insert(id) || touched.len() > 2 * ROOTS {
                return Err(malformed());
            }
            if copy.is_none() {
                copy = session.world().cloned();
            }
            let world = copy.as_mut().ok_or_else(malformed)?;
            if op == REMOVE {
                let entity = next.local.remove(&id).ok_or_else(malformed)?;
                next.kinds.remove(&id);
                next.last.remove(&id);
                next.down.remove(&id);
                next.figures.remove(&id);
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
                        Some(prefab) => session.base().scenes.spawn(world, prefab, "", ())?,
                        None => world.spawn_unnamed(),
                    };
                    (kind.mark)(world, entity);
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
        if let Some(mut world) = copy {
            for (entity, values) in changes {
                next.install(&mut world, entity, tick, values, &verify)?;
            }
            *session
                .state
                .game
                .world_mut()
                .ok_or_else(|| Fault::new("a network guest has no mutable world").fix("implement Game::world_mut"))? =
                world;
        }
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
    /// `old` ones are of a revision before this one. A root that has gone since then and the poses of falls mean nothing
    /// any more. The places count, because those from before a cut are older than `last`, and the next can be long in coming.
    pub fn sample<G: Multiplayer>(
        &mut self,
        world: &mut World,
        plan: &Plan<G>,
        (tick, old): (Tick, bool),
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
            let entity = match self.local.get(&id) {
                Some(&entity) => entity,
                None if old => continue,
                None => return Err(malformed()),
            };
            let key = self.kinds[&id];
            let (updates, pose) = fields(plan, key, data, Mode::Sample, false)?;
            let pose = pose.filter(|_| !old);
            if old && updates.is_empty() {
                continue;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn places(ids: std::ops::Range<NetId>, player: bool, moved: bool) -> Vec<Place> {
        let fields: Arc<[u8]> = vec![0; 490].into();
        let place = |id| Place {
            id,
            other: true,
            posed: false,
            player,
            sampled: Tick(0),
            moved,
            again: false,
            fields: fields.clone(),
            pose: None,
        };
        ids.map(place).collect()
    }

    /// Each place has 500 bytes.
    #[test]
    fn neither_players_with_many_roots_nor_what_stands_can_take_the_whole_sample() {
        let order = |reserve| -> Vec<_> {
            let all = [places(0..1000, false, false), places(1000..1020, false, true), places(1020..1040, true, true)];
            crowded(all.into_iter().flatten().collect(), 0, false, reserve).iter().map(|p| p.id).collect()
        };
        // Eight for the players, four by age, and then what moves.
        let all = order(4200);
        assert_eq!(all[..8], (1020..1028).collect::<Vec<_>>());
        assert_eq!(all[8..12], [0, 1, 2, 3]);
        assert_eq!(all[12..44], (1000..1020).chain(1028..1040).collect::<Vec<_>>());
        assert_eq!(all.len(), 1040);
        // With less space three of them, and one by age.
        assert_eq!(order(1600)[..5], [1020, 1021, 1022, 0, 1000]);
        // Eight at most, however small they are, and one at least, however large.
        assert_eq!(order(8000)[..9], [1020, 1021, 1022, 1023, 1024, 1025, 1026, 1027, 0]);
        assert_eq!(order(100)[..3], [1020, 0, 1000]);
    }
}
