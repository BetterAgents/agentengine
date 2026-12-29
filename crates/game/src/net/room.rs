use super::messages::{self, Emitted, Inbox, Requests};
use super::replicate::{Objects, Projection, Replica};
use super::{HOST, Multiplayer, PLAYERS, PeerId, Plan, Wire};
use super::{
    motion::{self, OwnerMotion},
    present::Presentation,
};
use crate::any::Commands;
use crate::host::Host;
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::{History, Inputs, SNAPSHOT, decode, encode, stream::malformed};
use std::collections::BTreeMap;

const SAMPLE: u8 = 3;
use agentengine_net::Arrival;

mod scenery;

pub(super) fn absent(id: PeerId) -> Fault {
    Fault::new(format!("no player {id} in the room")).fix("use a connected player number, starting at 1 for the host")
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
    changed: bool,
    pub active: bool,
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
}

impl<G: Multiplayer> Authority<G> {
    pub fn new(session: &Session<G>) -> Result<Self> {
        let plan = Plan::of()?;
        plan.check(session)?;
        let mut objects = Objects::default();
        objects.sync(&session.state.game, &plan)?;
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
        };
        room.admit(HOST, session.tick.next())?;
        Ok(room)
    }
    pub fn next(&self) -> PeerId {
        self.next
    }
    pub fn admit(&mut self, id: PeerId, first: Tick) -> Result {
        self.reserve(id)?;
        self.activate(id, first)
    }
    /// A connection has an identity before the replica has a working copy of the world.
    pub fn reserve(&mut self, id: PeerId) -> Result {
        if id != self.next || self.players.len() >= PLAYERS || self.next == PeerId::MAX {
            return Err(Fault::new(format!("cannot admit player {id}"))
                .fix(format!("use a new player number and at most {PLAYERS} active players")));
        }
        self.players.insert(
            id,
            Player {
                inputs: Inputs::new(id, self.tick.next()),
                active: false,
                grant: id,
                inbox: Inbox::new(),
                projection: Projection::default(),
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
        player.changed = false;
        Ok(())
    }
    #[cfg(feature = "p2p")]
    pub fn dedicated(&mut self) {
        self.joining.retain(|&id| id != HOST);
        self.players.get_mut(&HOST).expect("the host stays").active = false;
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
        self.players.get_mut(&id).filter(|p| p.active).ok_or_else(|| absent(id))?.inbox.receive(&self.plan, packet)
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
        self.joining.sort_unstable();
        self.leaving.sort_unstable();
        let mut commands: Vec<_> = self.leaving.drain(..).filter_map(G::left).collect();
        commands.extend(self.joining.drain(..).filter_map(G::joined));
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
        for peer in self.objects.sync(&host.session.state.game, &self.plan)? {
            if let Some(player) = self.players.get_mut(&peer).filter(|p| p.active) {
                player.grant = player.grant.checked_add(1).ok_or_else(malformed)?;
                player.inputs = Inputs::new(player.grant, tick.next());
                player.changed = true;
                if peer == HOST {
                    self.local = History::new(player.grant);
                }
            }
        }
        Ok(())
    }

    /// Reliable changes and independent absolute samples for just one admitted peer.
    pub fn outgoing(&mut self, session: &Session<G>, id: PeerId, baseline: bool) -> Result<Outgoing> {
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
        if let Some(ops) = view.changes(&self.objects, game, &self.plan, id, &session.cuts)? {
            let mut packet = vec![messages::CHANGES];
            session.tick.0.write(&mut packet)?;
            view.revision.write(&mut packet)?;
            packet.extend(ops);
            if packet.len() > agentengine_net::stream::FRAME {
                return Err(agentengine_net::stream::full());
            }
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
        if !baseline && !peer.active {
            return Ok(out);
        }
        out.datagrams.push(snapshot(session, id, view.revision, peer.inputs.stats().arrival)?);
        let sample_now = session.tick.0.is_multiple_of(agentengine_net::predict::INTERVAL);
        if (sample_now || baseline || before != view.revision)
            && let Some(packet) =
                self.plan.checkpoint(game, id, &view.names, session.tick, view.revision, peer.grant)?
        {
            out.datagrams.push(packet);
        }
        if !baseline && sample_now {
            for bytes in view.samples(&self.objects, game, &self.plan, id, session.tick)? {
                out.datagrams.push(encode(SAMPLE, session.tick, &Sample { revision: view.revision, bytes })?);
            }
        }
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
    pub vis: Presentation,
    scenery: scenery::Scenery,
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
            vis: Presentation::default(),
            scenery: scenery::Scenery::default(),
            effects: super::cue::Effects::default(),
            requests: Requests::default(),
            grant: id,
        }
    }
    pub fn begin(&mut self, session: &mut Session<G>) {
        if let Some(world) = session.state.game.world() {
            session.places.for_picture(Some(world), true, &session.state.base.library, session.tick);
            session.past.remember(world);
        }
        self.replica.cuts.clear();
    }
    pub fn check_map(&mut self, session: &Session<G>, expected: Option<u64>) -> Result {
        self.scenery.check(session, expected)
    }
    pub fn finish(&mut self, session: &mut Session<G>, plan: &Plan<G>, now: Tick, delay: u64) -> Result {
        self.motion.finish(session, plan, self.id, &self.replica, &mut self.vis)?;
        session.state.game.present(self.id);
        if !plan.kinds.is_empty() {
            self.vis.show(session, plan, &self.replica, self.motion.entity(), now, delay);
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
        session.places.cut(session.state.game.world(), &self.replica.cuts);
        for &e in &self.replica.cuts {
            session.past.forget(e);
            self.vis.forget(e);
        }
        let earliest = Tick(session.tick.0.saturating_sub(agentengine_net::predict::INTERVAL - 1));
        self.motion.rebase(session.state.game.world_mut(), earliest.max(last_sent));
        self.motion.finish(session, plan, self.id, &self.replica, &mut self.vis)?;
        Ok(true)
    }
    pub fn input(&mut self, session: &mut Session<G>, plan: &Plan<G>, target: Tick) -> Result<Vec<u8>> {
        let input = sample(session, self.id)?;
        if !plan.rules.is_empty() {
            let mut encoded = Vec::new();
            input.write(&mut encoded)?;
            let canonical = motion::read::<G::Input>(&encoded)?;
            G::validate(&canonical)?;
            self.motion.input(target, &canonical)?;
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
    pub fn control(&mut self, session: &mut Session<G>, plan: &Plan<G>, mut bytes: &[u8]) -> Result {
        if bytes.len() > agentengine_net::stream::FRAME {
            return Err(malformed());
        }
        match u8::read(&mut bytes)? {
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
                Ok(())
            }
            _ => Err(malformed()),
        }
    }
    pub fn receive(&mut self, session: &mut Session<G>, plan: &Plan<G>, packet: &[u8]) -> Result {
        if packet.get(1) == Some(&motion::OWNER) {
            if !self.motion.receive(&self.replica, self.grant, packet)? {
                self.obsolete += 1;
            }
            return Ok(());
        }
        if packet.get(1) == Some(&SAMPLE) {
            let (tick, value) = decode::<Sample>(SAMPLE, packet)?;
            if self.replica.revision != value.revision
                || !self.replica.sample(
                    session.state.game.world_mut().ok_or_else(malformed)?,
                    plan,
                    tick,
                    &value.bytes,
                )?
            {
                self.obsolete += 1;
            }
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
        Ok(())
    }
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::places::moving::Moving;
    use agentengine_animation::{Animator, Library, Poses, animate};

    impl Multiplayer for Moving {
        type Input = bool;
        type View = bool;
        fn input(&self, _: PeerId, _: &crate::Controls) -> bool {
            false
        }
        fn command(_: PeerId, _: bool) {}
        fn view_for(&self, _: PeerId) -> bool {
            false
        }
        fn apply(&mut self, _: PeerId, later: bool) -> Result {
            let body = self.world.find("body").unwrap();
            self.world.with(body, Animator::playing("mannequin", "run"));
            animate(&mut self.world, &Library::with_mannequin(), if later { 0.2 } else { 0.1 });
            Ok(())
        }
    }

    #[test]
    fn guest_skin_motion_resets_when_the_camera_parent_is_cut_between_snapshots() -> Result {
        use agentengine_world::Transform;
        let root = tempfile::tempdir()?;
        let mut guest = Session::<Moving>::new(1, None, root.path().into())?;
        let mut client = Client::new(2);
        let world = &mut guest.state.game.world;
        let camera = world.find("eye").unwrap();
        let body = world.find("body").unwrap();
        let subject = world.spawn("subject");
        world.with(subject, Transform::default());
        world.attach(camera, Some(subject)).unwrap();
        client.begin(&mut guest);
        assert!(guest.places.previous_pose(body).is_some());
        // Replica forwards explicit cuts to Places without adding them to the game's cuts.
        guest.state.game.world.get_mut::<Transform>(subject).unwrap().position.x = 0.01;
        guest.places.cut(Some(&guest.state.game.world), &[subject]);
        assert!(guest.cuts.is_empty());
        assert!(guest.places.shutter_sample(guest.world().unwrap(), camera, &guest.cuts).is_none());
        assert!(guest.places.previous_pose(body).is_none());
        client.begin(&mut guest);
        assert!(guest.places.shutter_sample(guest.world().unwrap(), camera, &guest.cuts).is_some());
        Ok(())
    }

    #[test]
    fn guest_skin_motion_keeps_the_pose_before_the_next_snapshot() -> Result {
        let root = tempfile::tempdir()?;
        let mut guest = Session::<Moving>::new(1, None, root.path().into())?;
        guest.smooth = true;
        let mut client = Client::new(2);
        let plan = Plan::of()?;
        let body = guest.world().unwrap().find("body").unwrap();
        let mut before = None;
        for tick in [Tick(1), Tick(2)] {
            let sample = Snapshot { revision: 0, arrival: Arrival::default(), view: tick == Tick(2) };
            client.begin(&mut guest);
            client.receive(&mut guest, &plan, &encode(SNAPSHOT, tick, &sample)?)?;
            client.finish(&mut guest, &plan, tick, 0)?;
            let world = guest.world().unwrap();
            let library = &guest.base().library;
            let shown = Poses::current_at(world, &library.figures_of(world), tick.0);
            let pose = &shown.iter().find(|(entity, _)| *entity == body).unwrap().1;
            if let Some(before) = &before {
                assert_ne!(pose, before);
                assert_eq!(guest.places.previous_pose(body), Some(before));
                let mut stage = crate::stage::Stage::default();
                stage.sync((world, &crate::Sky::default()), &guest.places, 1., &shown, library, false);
                assert_eq!(stage.previous_frame(world, Some(&guest.places), &guest.cuts)?, 1);
            }
            before = Some(pose.clone());
        }
        guest.places.cut(Some(&guest.state.game.world), &[body]);
        assert!(guest.places.previous_pose(body).is_none());
        Ok(())
    }
}
