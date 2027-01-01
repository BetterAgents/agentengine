use super::crowd::{Load, Watch};
use super::ground::{BUDGET, GROUND, Grounds, Known, Starts, Telling};
use super::messages::{self, Emitted, Inbox, Requests};
use super::replicate::{HEAD, Objects, PART, Projection, Replica, Space};
use super::{HOST, Multiplayer, PLAYERS, PeerId, Plan, Who, Wire, crew::Crew};
use super::{
    motion::{self, OwnerMotion},
    present::Presentation,
};
use crate::any::Commands;
use crate::host::Host;
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::{BACKLOG, FRAME, MESSAGES, malformed};
use agentengine_net::{DATAGRAM, History, Inputs, SNAPSHOT, decode, encode};
use agentengine_world::{Entity, Transform, World};
use std::collections::BTreeMap;

pub(super) const SAMPLE: u8 = 3;
use agentengine_net::Arrival;

mod early;
mod scenery;

pub(super) fn absent(id: PeerId) -> Fault {
    Fault::new(format!("no player {id} in the room")).fix("use a connected player number, starting at 1 for the host")
}

/// What `replica` makes for everybody. Only a game with ground of blocks needs it.
fn starts<G: Multiplayer>(session: &Session<G>) -> Starts {
    // In a game that goes on, the ground of the scene can be gone.
    let has_ground = |world: &&World| world.first::<crate::Blocks>().is_some() || session.tick > Tick(0);
    let Some(world) = session.world().filter(has_ground) else { return Starts::none() };
    let mut start = crate::Start::new(session.seed, session.scene().as_deref(), session.base(), &Default::default());
    // A guest that cannot be made says why by itself. Whoever gets another ground than this asks for all of it.
    let replica = G::replica(&mut start, HOST + 1).ok();
    replica.as_ref().and_then(G::world).map_or_else(Starts::default, |begun| Starts::new(begun, world))
}

fn sample<G: Multiplayer>(session: &mut Session<G>, id: PeerId) -> Result<G::Input> {
    session.prepare_input()?;
    let input =
        if session.controls.focused() { session.state.game.input(id, &session.controls) } else { G::Input::default() };
    G::validate(&input)?;
    Ok(input)
}

pub(super) struct Player<G: Multiplayer> {
    pub inputs: Inputs<G::Input>,
    pub grant: u32,
    pub inbox: Inbox<G>,
    projection: Projection,
    ground: Telling,
    pace: Pace,
    changed: bool,
    pub active: bool,
    pub who: Who,
}
impl<G: Multiplayer> Player<G> {
    /// How many roots wait to change or to appear, and how many are left out.
    pub fn missing(&self) -> (usize, usize) {
        (self.projection.load.late, self.projection.load.out)
    }
}

/// So often, in ticks, what has waited gets [`PIECE`] bytes of a busy link.
const SHARE: u64 = 15;
const PIECE: usize = 2 * 1024;
/// Changes that may stand before the next event on a link that is behind. QUIC holds twice as much besides.
const BEFORE: usize = 16 * 1024;
/// The packets of a full sample take this much.
const FULL: usize = 8 * DATAGRAM;

/// What the link to one guest can take in this tick, in bytes.
#[derive(Clone, Copy)]
pub(super) struct Line {
    /// Datagrams that it has yet to send. They decide how many roots are sampled.
    pub waiting: usize,
    /// Space for reliable changes.
    pub free: usize,
    /// Changes and events that have to go first.
    pub queued: usize,
}
impl Line {
    /// Half of the queue stays for events, answers and the roster. `queued` bytes in so many `frames` are in it.
    pub fn new(waiting: usize, (queued, frames): (usize, usize)) -> Self {
        let free = if frames < MESSAGES / 2 { (BACKLOG / 2).saturating_sub(queued) } else { 0 };
        Self { waiting, free, queued }
    }
    /// To somebody who loads. Samples begin right behind these frames, so they are as small as on a busy link.
    #[cfg(feature = "p2p")]
    pub fn loading(queue: (usize, usize)) -> Self {
        Self { queued: 0, ..Self::new(DATAGRAM, queue) }
    }
    /// Less than a datagram can be speech.
    fn is_busy(self) -> bool {
        self.waiting >= DATAGRAM
    }
}

/// What a link that is behind has taken from one sample to the next. QUIC sends datagrams first, so samples that fill
/// the link would leave nothing to the changes.
#[derive(Default)]
struct Pace {
    /// Bytes of datagrams since the last sample, with those that waited then.
    sent: usize,
    /// Nothing on a link that keeps up.
    takes: Option<usize>,
}
impl Pace {
    /// Before each sample. The link can have become better, so this grows by half in a second and a half.
    fn measure(&mut self, waiting: usize) {
        self.takes = if waiting >= DATAGRAM {
            Some(self.sent.saturating_sub(waiting).max(DATAGRAM))
        } else {
            self.takes.map(|takes| takes + takes / 64).filter(|&takes| takes < 2 * FULL)
        };
        self.sent = waiting;
    }
    /// The packets of a sample while changes wait: half of what the link takes.
    fn half(&self) -> usize {
        self.takes.map_or(usize::MAX, |takes| (takes / 2 / DATAGRAM).max(1))
    }
}

#[derive(Default)]
pub(super) struct Outgoing {
    pub map: Option<u64>,
    pub reliable: Vec<Vec<u8>>,
    pub datagrams: Vec<Vec<u8>>,
}

/// The only path to the simulation. Connections are identified before packets are inspected.
pub(super) struct Authority<G: Multiplayer> {
    pub plan: Plan<G>,
    pub players: BTreeMap<PeerId, Player<G>>,
    pub objects: Objects,
    joining: Vec<PeerId>,
    leaving: Vec<PeerId>,
    local: History<G::Input>,
    pub requests: Requests,
    events: Vec<Emitted>,
    next: PeerId,
    pub tick: Tick,
    watch: Watch,
    salt: String,
    /// The ground that each guest begins with.
    starts: Starts,
}

impl<G: Multiplayer> Authority<G> {
    pub fn new(session: &Session<G>) -> Result<Self> {
        Self::open(session, Some(Who(HOST.into())))
    }
    /// For a `host` who plays, or for a room without one. It goes on with the room of a saved game, if the session has one.
    pub fn open(session: &Session<G>, host: Option<Who>) -> Result<Self> {
        let crew = session.room.clone().unwrap_or_default();
        let plan = Plan::of()?;
        plan.check(session)?;
        let mut objects = if session.tick == Tick(0) { Objects::default() } else { Objects::of_save() };
        objects.sync(&session.state.game, &plan, &session.state.base.library)?;
        let mut room = Self {
            plan,
            objects,
            players: BTreeMap::new(),
            joining: Vec::new(),
            leaving: Vec::new(),
            local: History::new(HOST),
            requests: Requests::default(),
            events: Vec::new(),
            next: HOST,
            tick: session.tick,
            watch: Watch::default(),
            salt: crew.salt,
            starts: starts(session),
        };
        room.reserve(HOST, host.unwrap_or_default())?;
        if host.is_some() {
            room.activate(HOST, session.tick.next())?;
        }
        // Their characters are in the state, and nobody moves them any more.
        room.leaving.extend(crew.here.keys());
        if host.is_some() && crew.here.get(&HOST) == host.as_ref() {
            room.joining.clear();
            room.leaving.retain(|&id| id != HOST);
        }
        room.next = room.next.max(crew.next);
        Ok(room)
    }
    #[cfg(feature = "p2p")]
    pub fn salt(&self) -> &str {
        &self.salt
    }
    /// For the saved games.
    fn crew(&self) -> Crew {
        let here = self.players.iter().filter(|(_, player)| player.active).map(|(&id, player)| (id, player.who));
        Crew { salt: self.salt.clone(), next: self.next, here: here.collect() }
    }
    pub fn next(&self) -> PeerId {
        self.next
    }
    #[cfg(test)]
    pub fn admit(&mut self, id: PeerId, first: Tick) -> Result {
        self.admit_as(id, Who(id.into()), first)
    }
    #[cfg(not(feature = "packaged"))]
    pub fn admit_as(&mut self, id: PeerId, who: Who, first: Tick) -> Result {
        self.reserve(id, who)?;
        self.activate(id, first)
    }
    /// A connection has an identity before the replica has a working copy of the world.
    pub fn reserve(&mut self, id: PeerId, who: Who) -> Result {
        if id != self.next || self.players.len() >= PLAYERS || self.next == PeerId::MAX {
            return Err(Fault::new(format!("cannot admit player {id}"))
                .fix(format!("use a new player number and at most {PLAYERS} active players")));
        }
        self.players.insert(
            id,
            Player {
                who,
                inputs: Inputs::new(id, self.tick.next()),
                active: false,
                grant: id,
                inbox: Inbox::new(),
                projection: Projection::default(),
                ground: Telling::default(),
                pace: Pace::default(),
                changed: false,
            },
        );
        self.next += 1;
        Ok(())
    }
    pub fn activate(&mut self, id: PeerId, first: Tick) -> Result {
        let player = self.players.get_mut(&id).ok_or_else(|| absent(id))?;
        if player.active || first <= self.tick {
            return Err(malformed());
        }
        player.active = true;
        player.projection.joins();
        // What the guest took while it was loading says nothing about its link.
        player.pace = Pace::default();
        player.inputs = Inputs::new(player.grant, first);
        self.joining.push(id);
        Ok(())
    }
    #[cfg(feature = "p2p")]
    pub fn restart_baseline(&mut self, id: PeerId) -> Result {
        let player = self.players.get_mut(&id).ok_or_else(|| absent(id))?;
        if player.active {
            return Err(malformed());
        }
        player.projection = Projection::default();
        player.ground = Telling::default();
        player.changed = false;
        Ok(())
    }
    pub fn remove(&mut self, id: PeerId) -> Result {
        if id == HOST {
            return Err(Fault::new("the host cannot leave its own room").fix("end the room or remove a guest instead"));
        }
        if !self.players.remove(&id).ok_or_else(|| absent(id))?.active {
            return Ok(());
        }
        if self.joining.contains(&id) {
            self.joining.retain(|p| *p != id);
        } else {
            self.leaving.push(id);
        }
        Ok(())
    }
    pub fn request(&mut self, id: PeerId, packet: &[u8]) -> Result {
        let player = self.players.get_mut(&id).filter(|p| p.active).ok_or_else(|| absent(id))?;
        if let Some((&GROUND, question)) = packet.split_first() {
            return player.ground.asks(question);
        }
        player.inbox.receive(&self.plan, packet)
    }
    pub fn receive(&mut self, id: PeerId, packet: &[u8]) -> Result {
        self.receive_at(id, packet, self.tick.next())
    }
    pub fn receive_at(&mut self, id: PeerId, packet: &[u8], arrival: Tick) -> Result {
        self.players
            .get_mut(&id)
            .filter(|p| p.active)
            .ok_or_else(|| absent(id))?
            .inputs
            .accept_at(arrival, packet, G::validate)
            .map_err(|f| Fault { cause: format!("input of player {id}: {}", f.cause), ..f })
    }
    pub fn step(&mut self, host: &mut Host<G>) -> Result {
        self.step_with(host, |_, _, _| Ok(()))
    }
    pub fn step_with(
        &mut self,
        host: &mut Host<G>,
        mut decided: impl FnMut(PeerId, &G::Input, bool) -> Result,
    ) -> Result {
        let tick = host.session.tick.next();
        if self.players[&HOST].active {
            let packet = self.local.packet(tick, sample(&mut host.session, HOST)?)?;
            self.receive(HOST, &packet)?;
        }
        if host.session.room.is_none() || !self.joining.is_empty() || !self.leaving.is_empty() {
            host.session.room = Some(self.crew());
        }
        self.joining.sort_unstable();
        self.leaving.sort_unstable();
        let mut commands: Vec<_> = self.leaving.drain(..).filter_map(G::left).collect();
        commands.extend(self.joining.drain(..).filter_map(|id| G::joined_as(id, self.players[&id].who)));
        for (&peer, player) in &mut self.players {
            if !player.active {
                continue;
            }
            let missing = player.inputs.stats().missing;
            if let Some(input) = player.inputs.resolve(tick, G::missing)? {
                decided(peer, &input, player.inputs.stats().missing != missing)?;
                commands.push(G::command(peer, input));
            }
        }
        for (&peer, player) in &mut self.players {
            if !player.active {
                continue;
            }
            let game = &host.session.state.game;
            if peer == HOST {
                player.projection.names = self.objects.visible(game, &self.plan, peer);
            }
            player.inbox.decide(game, peer, player.grant, &player.projection.names, &mut commands)?;
        }
        host.step_from(Some(Commands::from_list(commands)));
        self.tick = host.session.tick;
        if let Some(fault) = &host.session.broken {
            return Err(fault.clone());
        }
        if host.session.state.game.map().is_some() {
            for (&peer, player) in &self.players {
                if player.active {
                    scenery::anchor(&host.session.state.game, peer)?;
                }
            }
        }
        self.events = std::mem::take(&mut host.session.emitted);
        for reply in self.players.get_mut(&HOST).expect("host stays").inbox.replies.drain(..) {
            self.requests.receive(&reply[1..])?;
        }
        for peer in self.objects.sync(&host.session.state.game, &self.plan, &host.session.state.base.library)? {
            if let Some(player) = self.players.get_mut(&peer).filter(|p| p.active) {
                player.grant = player.grant.checked_add(1).ok_or_else(malformed)?;
                player.inputs = Inputs::new(player.grant, tick.next());
                player.changed = true;
                if peer == HOST {
                    self.local = History::new(player.grant);
                }
            }
        }
        self.objects.faults.drain(..).for_each(|fault| host.session.once(&fault));
        // What the guests got after the last tick.
        let load = |(&peer, player): (&PeerId, &Player<G>)| {
            let load = player.projection.load;
            // Whoever still loads has to wait, and that is no fault.
            (peer, if player.active { load } else { Load { since: 0, ..load } })
        };
        let loads: Vec<_> = self.players.iter().map(load).collect();
        for fault in self.watch.look(&self.plan, &loads) {
            host.session.fault(&fault);
        }
        Ok(())
    }

    /// Reliable changes and independent absolute samples for just one admitted peer.
    pub fn outgoing(&mut self, session: &Session<G>, id: PeerId, baseline: bool) -> Result<Outgoing> {
        self.outgoing_on(session, id, baseline, Line::new(0, (0, 0)))
    }
    /// The same for a link that has other things to send as well.
    pub fn outgoing_on(&mut self, session: &Session<G>, id: PeerId, baseline: bool, line: Line) -> Result<Outgoing> {
        let peer = self.players.get_mut(&id).ok_or_else(|| absent(id))?;
        let view = &mut peer.projection;
        let game = &session.state.game;
        let mut out = Outgoing::default();
        if baseline {
            out.map = game.map().map(|map| map.files_hash());
        }
        if peer.changed {
            let mut packet = vec![messages::GRANT];
            peer.grant.write(&mut packet)?;
            out.reliable.push(packet);
            peer.changed = false;
        }
        let before = view.revision;
        let sample_now = session.tick.0.is_multiple_of(agentengine_net::predict::INTERVAL);
        if sample_now && peer.active {
            peer.pace.measure(line.waiting);
        }
        let behind = line.is_busy() || peer.pace.takes.is_some();
        let before_events = if behind { BEFORE.saturating_sub(line.queued) } else { FRAME };
        // A root that needs more goes when nothing is before it.
        let free = if line.queued > 0 { line.free.min(before_events) } else { line.free };
        let alone = free.min(FRAME).saturating_sub(HEAD);
        let all = alone.min(before_events.saturating_sub(HEAD));
        // Roots that have waited give way to speech and movement, but not for ever.
        let turn = (session.tick.0 + u64::from(id)).is_multiple_of(SHARE);
        let mut space = match line.is_busy() {
            false => Space { all, alone, late: PART },
            true => Space { all: all.min(PART - HEAD), alone, late: if turn { PIECE } else { 0 } },
        };
        if !peer.active {
            // Who loads gets what changes. The rest of a large world would only make it load again.
            space.late = 0;
        }
        if let Some(ops) = view.changes(&self.objects, game, &self.plan, id, &session.cuts, (session.tick, space))? {
            let mut packet = vec![messages::CHANGES];
            session.tick.0.write(&mut packet)?;
            view.revision.write(&mut packet)?;
            packet.extend(ops);
            out.reliable.push(packet);
        }
        if !baseline && peer.active {
            out.reliable.append(&mut peer.inbox.replies);
            for cue in &session.effects {
                if let Some(bytes) = cue.packet(&self.plan, &view.names, session.tick, peer.grant)? {
                    out.reliable.push(bytes);
                }
            }
            for event in &self.events {
                if let Some(bytes) = event.packet(&self.plan, id, &view.names)? {
                    out.reliable.push(bytes);
                }
            }
        }
        self.objects.faults.append(&mut view.faults);
        if !baseline && !peer.active {
            return Ok(out);
        }
        let mut needed = Some(0);
        if let Some(world) = game.world() {
            // The one that walks ahead of the host, or else any.
            let owned = self.objects.owned(id);
            let is_ahead = |root: &Entity| {
                let marker = self.objects.kind(*root).map(|kind| self.plan.kinds[kind].marker);
                self.plan.rules.iter().any(|rule| Some(rule.marker) == marker)
            };
            let who = owned.iter().find(|root| is_ahead(root)).or(owned.first());
            let at = who.filter(|who| world.has::<Transform>(**who)).map(|who| world.global(*who).origin);
            let known = Known {
                is_root: &|entity| self.objects.id(entity).is_some(),
                names: &view.names,
                is_of_map: &|entity| game.map().is_some_and(|map| map.owner(entity).is_some()),
                starts: &self.starts,
            };
            peer.ground.look(world, &known, at, &mut view.faults);
            self.objects.faults.append(&mut view.faults);
            if !baseline {
                // Nothing far away stands before what somebody digs beside the player.
                let budget = match line.is_busy() {
                    false if line.queued == 0 => BUDGET,
                    _ if turn && line.queued < PART => PIECE,
                    _ => 0,
                };
                // What a slow link has not taken yet comes first, and then the newest state of the ground.
                out.reliable.extend(peer.ground.frames(
                    world,
                    session.tick,
                    budget,
                    line.queued < BUDGET && line.free > 0,
                )?);
            }
            needed = peer.ground.needed(world, at, session.tick);
        }
        out.datagrams.push(snapshot(session, id, view.revision, peer.inputs.stats().arrival)?);
        if sample_now || baseline || before != view.revision {
            let mut fails = None;
            out.datagrams.extend(self.plan.checkpoint(
                game,
                &self.objects,
                id,
                &view.names,
                session.tick,
                (view.revision, needed),
                peer.grant,
                |root| view.is_behind_a_cut(root),
                &mut fails,
            )?);
            let told = std::mem::replace(&mut view.is_motor_unsent, fails.is_some());
            view.faults.extend(fails.filter(|_| !told));
        }
        if !baseline && sample_now {
            let most = if line.queued > 0 { peer.pace.half() } else { usize::MAX };
            for bytes in view.samples(&self.objects, game, &self.plan, id, session.tick, (line.waiting, most))? {
                out.datagrams.push(encode(SAMPLE, session.tick, &Sample { revision: view.revision, bytes })?);
            }
        }
        self.objects.faults.append(&mut view.faults);
        peer.pace.sent += out.datagrams.iter().map(Vec::len).sum::<usize>();
        Ok(out)
    }
}

struct Snapshot<T> {
    revision: u64,
    arrival: Arrival,
    view: T,
}
impl<T: Wire> Wire for Snapshot<T> {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        self.revision.write(out)?;
        self.arrival.write(out)?;
        self.view.write(out)
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        Ok(Self { revision: u64::read(bytes)?, arrival: Arrival::read(bytes)?, view: T::read(bytes)? })
    }
}

pub(super) fn snapshot<G: Multiplayer>(
    session: &Session<G>,
    peer: PeerId,
    revision: u64,
    arrival: Arrival,
) -> Result<Vec<u8>> {
    encode(SNAPSHOT, session.tick, &Snapshot { revision, arrival, view: session.state.game.view_for(peer) })
}

struct Sample {
    revision: u64,
    bytes: Vec<u8>,
}
impl Wire for Sample {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        self.revision.write(out)?;
        out.extend(&self.bytes);
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        Ok(Self { revision: u64::read(bytes)?, bytes: std::mem::take(bytes).to_vec() })
    }
}

pub(super) struct Client<G: Multiplayer> {
    pub id: PeerId,
    pub history: History<G::Input>,
    pub confirmed: Option<Tick>,
    pub timing: super::Timing,
    pub arrival: Arrival,
    pub obsolete: u64,
    pub replica: Replica,
    pub motion: OwnerMotion<G::Input>,
    pub early: early::Early,
    pub vis: Presentation,
    scenery: scenery::Scenery,
    pub ground: Grounds,
    effects: super::cue::Effects,
    pub requests: Requests,
    pub grant: u32,
}

impl<G: Multiplayer> Client<G> {
    pub fn new(id: PeerId) -> Self {
        Self {
            id,
            history: History::new(id),
            confirmed: None,
            timing: super::Timing::new(0),
            arrival: Arrival::default(),
            obsolete: 0,
            replica: Replica::default(),
            motion: OwnerMotion::default(),
            early: early::Early::default(),
            vis: Presentation::default(),
            scenery: scenery::Scenery::default(),
            ground: Grounds::default(),
            effects: super::cue::Effects::default(),
            requests: Requests::default(),
            grant: id,
        }
    }
    pub fn begin(&mut self, session: &mut Session<G>) {
        if let Some(world) = session.state.game.world() {
            session.places.keep(Some(world));
            session.past.remember(world);
        }
        self.replica.cuts.clear();
    }
    pub fn check_map(&mut self, session: &Session<G>, expected: Option<u64>) -> Result {
        self.scenery.check(session, expected)
    }
    pub fn finish(&mut self, session: &mut Session<G>, plan: &Plan<G>, now: Tick, delay: u64) -> Result {
        self.motion.finish(session, plan, self.id, &self.replica, &mut self.vis, &mut self.ground)?;
        session.state.game.present(self.id);
        if !plan.kinds.is_empty() {
            let ground = self.motion.ground(session.state.game.world());
            self.vis.show(session, plan, &mut self.replica, (self.motion.entity(), ground), now, delay);
        }
        self.scenery.present(session, self.id)?;
        self.effects.play(plan, &mut session.state.game, self.id, &self.replica, self.vis.shown)?;
        let tick = session.tick;
        session.presented(tick);
        Ok(())
    }
    /// Restart a live guest only if the host has decided a tick with no local sample.
    /// A spike in the round trip can move the target forward while earlier inputs
    /// are still in flight. Keep their copies and the predicted motor in that case.
    #[cfg(feature = "p2p")]
    pub fn try_rebase(&mut self, session: &mut Session<G>, plan: &Plan<G>, last_sent: Tick) -> Result<bool> {
        if session.tick <= last_sent {
            return Ok(false);
        }
        self.history = History::new(self.grant);
        self.replica.cuts = self.replica.local.values().copied().collect();
        session.places.cut(&self.replica.cuts);
        session.motion_history.cut(&self.replica.cuts);
        for &e in &self.replica.cuts {
            session.past.forget(e);
            self.vis.forget(e);
        }
        let earliest = Tick(session.tick.0.saturating_sub(agentengine_net::predict::INTERVAL - 1));
        self.motion.rebase(session.state.game.world_mut(), earliest.max(last_sent));
        self.motion.finish(session, plan, self.id, &self.replica, &mut self.vis, &mut self.ground)?;
        Ok(true)
    }
    pub fn input(&mut self, session: &mut Session<G>, plan: &Plan<G>, target: Tick) -> Result<Vec<u8>> {
        let input = sample(session, self.id)?;
        if !plan.rules.is_empty() {
            let mut encoded = Vec::new();
            input.write(&mut encoded)?;
            let canonical = motion::read::<G::Input>(&encoded)?;
            G::validate(&canonical)?;
            #[cfg(feature = "physics")]
            self.act(session, plan, target, &canonical);
            let around = motion::Around { base: &session.state.base, ground: &self.ground };
            self.motion.input(target, &canonical, &around)?;
            if !plan.cues.is_empty()
                && let Some(entity) = self.motion.entity()
                && let Some((&id, _)) = self.replica.local.iter().find(|(_, e)| **e == entity)
            {
                self.effects.preview(plan, &mut session.state.game, id, self.grant, target, &canonical);
            }
        }
        let packet = self.history.packet(target, input)?;
        session.controls.end_tick();
        Ok(packet)
    }
    /// The rule of the game for what the own player does to the ground, ahead of the host.
    #[cfg(feature = "physics")]
    fn act(&mut self, session: &mut Session<G>, plan: &Plan<G>, target: Tick, input: &G::Input) {
        let Some((entity, walking)) = self.motion.walking() else { return };
        let root = self.replica.local.iter().find_map(|(id, own)| (*own == entity).then_some(id));
        let Some(kind) = root.map(|id| self.replica.kinds[id] as usize) else { return };
        let Some(act) = plan.rules.iter().find(|rule| rule.marker == plan.kinds[kind].marker).and_then(|rule| rule.act)
        else {
            return;
        };
        self.ground.guess(&mut session.state.game, target, G::world_mut, |game| {
            act(game, walking.borrow_mut().scene().1, entity, input, target);
        });
    }
    pub fn control(&mut self, session: &mut Session<G>, plan: &Plan<G>, mut bytes: &[u8]) -> Result {
        if bytes.len() > FRAME {
            return Err(malformed());
        }
        match u8::read(&mut bytes)? {
            GROUND => {
                self.ground.receive(bytes);
                Ok(())
            }
            super::cue::CUE => self.effects.receive(plan, &self.replica, bytes),
            messages::RECEIPT => self.requests.receive(bytes),
            messages::EVENT => messages::event(&mut session.state.game, plan, bytes),
            messages::GRANT => {
                let grant = u32::read(&mut bytes)?;
                if !bytes.is_empty() || self.grant.checked_add(1) != Some(grant) {
                    return Err(malformed());
                }
                self.motion.reset(session.state.game.world_mut());
                self.history = History::new(grant);
                self.grant = grant;
                self.early.clear();
                Ok(())
            }
            messages::CHANGES => {
                let tick = Tick(u64::read(&mut bytes)?);
                let revision = u64::read(&mut bytes)?;
                self.replica.changes(session, plan, self.id, revision, tick, bytes)?;
                if !self.replica.cuts.is_empty() {
                    self.motion.cuts(tick, &self.replica.cuts, session.state.game.world_mut());
                    for &entity in &self.replica.cuts {
                        self.vis.forget(entity);
                    }
                }
                self.catch_up(session, plan)
            }
            _ => Err(malformed()),
        }
    }
    /// Read what has come before the revision that the guest has now. What was sent before a cut has an older one and goes.
    /// What makes no sense is left out. It puts nobody out of the room.
    fn catch_up(&mut self, session: &mut Session<G>, plan: &Plan<G>) -> Result {
        let later = self.early.split_off(&(self.replica.revision.saturating_add(1), Tick(0), Vec::new()));
        for (revision, _, packet) in std::mem::replace(&mut self.early, later) {
            let is_motor = packet[1] == motion::OWNER;
            let fits = !is_motor || motion::fits(plan, &self.replica, session.state.game.world(), self.id, &packet);
            match (fits && revision == self.replica.revision).then(|| self.moved(session, plan, &packet)) {
                Some(Ok(())) => {}
                // A room in one process compares what it reads.
                Some(Err(fault)) if self.replica.verify.is_some() => return Err(fault),
                _ => self.obsolete += 1,
            }
        }
        Ok(())
    }
    /// A motor of the revision that the guest has, or places up to it.
    fn moved(&mut self, session: &mut Session<G>, plan: &Plan<G>, packet: &[u8]) -> Result {
        let is_new = if packet[1] == motion::OWNER {
            self.motion.receive(&self.replica, self.grant, packet)?
        } else {
            let (tick, value) = decode::<Sample>(SAMPLE, packet)?;
            let world = session.state.game.world_mut().ok_or_else(malformed)?;
            let old = value.revision < self.replica.revision;
            value.revision <= self.replica.revision && self.replica.sample(world, plan, (tick, old), &value.bytes)?
        };
        self.obsolete += u64::from(!is_new);
        Ok(())
    }
    pub fn receive(&mut self, session: &mut Session<G>, plan: &Plan<G>, packet: &[u8]) -> Result {
        if let Some(&(motion::OWNER | SAMPLE)) = packet.get(1) {
            let mut head = &packet[2..];
            let (tick, revision) = (Tick(u64::read(&mut head)?), u64::read(&mut head)?);
            let revision = if packet[1] == SAMPLE { revision } else { motion::revision_of(revision) };
            if revision <= self.replica.revision || packet.len() > DATAGRAM {
                return self.moved(session, plan, packet);
            }
            self.obsolete += early::keep(&mut self.early, revision, tick, packet);
            return Ok(());
        }
        let (tick, snapshot) = decode::<Snapshot<G::View>>(SNAPSHOT, packet)?;
        if snapshot.revision != self.replica.revision || self.confirmed.is_some_and(|old| old >= tick) {
            self.obsolete += 1;
            return Ok(());
        }
        session.state.game.apply(self.id, snapshot.view)?;
        self.arrival = snapshot.arrival;
        if self.arrival.target != 0 {
            self.timing.report(Tick(self.arrival.target), self.arrival.margin);
        }
        session.tick = tick;
        self.confirmed = Some(tick);
        // The host had no later revision in this tick, so one that was said to be of this tick or before never comes.
        self.early.retain(|(_, at, _)| *at > tick);
        Ok(())
    }
}
