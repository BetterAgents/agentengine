use super::room::{Authority, Client, Line, absent, snapshot};
use super::{Conditions, HOST, InputStats, Multiplayer, PLAYERS, PeerId, Traffic};
use super::{NetId, Plan, Receipt, Who, Wire};
use crate::blame;
use crate::session::Session;
use crate::{Play, Settings, Start, State};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::stream::Stream;
use agentengine_net::{Link, WINDOW};
use agentengine_world::Entity;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};
mod trace;
use trace::Trace;
#[cfg(feature = "voice")]
mod voice;
#[cfg(feature = "voice")]
pub use voice::HeardVoice;

/// Per-guest link settings. No traffic goes over the development socket.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Network {
    pub to_host: Conditions,
    pub to_guest: Conditions,
    /// Ticks ahead to send inputs. The default is 0 on a perfect link. Any other counts as at least one tick of delay, as
    /// in a live room, and gets two extra ticks for redundant copies.
    pub lead: Option<u8>,
}

impl Network {
    pub fn rtt(ms: u32) -> Self {
        Self {
            to_host: Conditions { delay_ms: ms.div_ceil(2), ..Conditions::default() },
            to_guest: Conditions { delay_ms: ms / 2, ..Conditions::default() },
            lead: None,
        }
    }
    fn lead(self) -> Result<u64> {
        self.to_host.validate()?;
        self.to_guest.validate()?;
        let Conditions { delay_ms, jitter_ms, loss, .. } = self.to_host;
        let perfect = delay_ms == 0 && jitter_ms == 0 && loss == 0.;
        let delay = self.to_host.ticks().max(1);
        let lead = self.lead.map(u64::from).unwrap_or_else(|| if perfect { 0 } else { (delay + 2).min(12) });
        if lead >= WINDOW {
            return Err(Fault::new(format!("an input lead of {lead} ticks is too large"))
                .fix(format!("use 0 through {} ticks", WINDOW - 1)));
        }
        Ok(lead)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub uplink: Conditions,
    pub downlink: Conditions,
    pub to_host: Traffic,
    pub to_guest: Traffic,
    pub input: InputStats,
    pub obsolete_snapshots: u64,
    pub confirmed: Tick,
    pub queued_reliable_bytes: usize,
    pub reliable_to_host: u64,
    pub reliable_to_guest: u64,
    pub prediction: super::PredictionStats,
    pub unsupported: bool,
    pub remote_tick: Tick,
    pub underruns: u64,
    pub max_correction_milli: u64,
    pub lead: u64,
    pub degraded: bool,
    /// Roots that wait to change or to appear for this guest, because too much has changed at once.
    pub waiting_roots: usize,
    /// Roots that this guest does not see, because others are nearer.
    pub left_out: usize,
}

struct Guest<G: Multiplayer> {
    play: Play<G>,
    client: Client<G>,
    lead: u64,
    delay: u64,
    adjust: bool,
    up: Link,
    down: Link,
    requests: Stream,
    changes: Stream,
    #[cfg(test)]
    line: Option<Line>,
}

impl<G: Multiplayer> Guest<G> {
    fn receive(&mut self, plan: &Plan<G>, packet: &[u8]) -> Result {
        let previous = self.client.confirmed;
        let session = &mut self.play.host.session;
        self.client.receive(session, plan, packet)?;
        if self.client.confirmed != previous
            && snapshot(session, self.client.id, self.client.replica.revision, self.client.arrival)? != packet
        {
            return Err(Fault::new(format!(
                "player {} applied a different view at tick {}",
                self.client.id, session.tick.0
            ))
            .fix("have Multiplayer::apply restore every field of view_for on the replica"));
        }
        Ok(())
    }
}

/// A host and up to seven independent guests, all driven by one call to [`step`](Self::step).
/// The host is player 1. A guest runs no gameplay step, even when it receives two samples at once.
///
/// ```no_run
/// # use agentengine_game::prelude::*;
/// # fn two<G: Multiplayer>() -> Result {
/// let mut room = NetPlay::<G>::new(7, 2)?;
/// room.hold(1, "left")?.hold(2, "right")?.step(60)?;
/// room.release(1, "left")?.release(2, "right")?.step(1)?;
/// room.check()?;
/// # Ok(()) }
/// ```
pub struct NetPlay<G: Multiplayer> {
    host: Play<G>,
    authority: Authority<G>,
    guests: BTreeMap<PeerId, Guest<G>>,
    stopped: Option<Fault>,
    host_time: Duration,
    trace: Option<Trace>,
    #[cfg(feature = "voice")]
    voice: Option<Box<voice::Room>>,
}

impl<G: Multiplayer> NetPlay<G> {
    /// No delay or loss. Both peers see the result by the end of the tick.
    pub fn new(seed: u64, players: usize) -> Result<Self> {
        Self::with(seed, players, Network::default())
    }
    pub fn with(seed: u64, players: usize, network: Network) -> Result<Self> {
        Self::from_play(Play::new(seed)?, players, network)
    }
    /// Begin with a prepared host at tick zero, for example [`Play::scene`].
    pub fn from_play(host: Play<G>, players: usize, network: Network) -> Result<Self> {
        if !(2..=PLAYERS).contains(&players) {
            return Err(Fault::new(format!("asked for {players} players"))
                .fix(format!("use 2 to {PLAYERS}, including the host")));
        }
        if host.tick() != Tick(0) {
            return Err(Fault::new("the host has already stepped").fix("start the room before the first step"));
        }
        let mut room = Self::around(host)?;
        for id in 2..=players as PeerId {
            room.connect(id, Who(id.into()), network)?;
        }
        Ok(room)
    }
    /// Go on with the saved game of a room, or with one of the game alone. The host begins without guests. It is the same
    /// person as in any `NetPlay`, and [`join_as`](Self::join_as) brings back the others.
    pub fn host_from(mut host: Play<G>, save: &[u8]) -> Result<Self> {
        host.load_bytes(save)?;
        host.host.session.keep_apart();
        Self::around(host)
    }
    fn around(host: Play<G>) -> Result<Self> {
        let authority = Authority::new(&host.host.session)?;
        let mut room = Self {
            host: host.still(),
            authority,
            guests: BTreeMap::new(),
            stopped: None,
            host_time: Duration::ZERO,
            trace: None,
            #[cfg(feature = "voice")]
            voice: None,
        };
        room.host.host.session.record_each_tick();
        Ok(room)
    }
    fn connect(&mut self, id: PeerId, who: Who, network: Network) -> Result {
        let lead = network.lead()?;
        let host = &self.host.host.session;
        let seed = host.seed;
        let mut start = Start::new(seed, host.scene().as_deref(), host.base(), &Default::default());
        let mut game = G::replica(&mut start, id)?;
        if let Some(fault) = start.faults.into_iter().next() {
            return Err(fault);
        }
        self.authority.plan.check_replica(&mut game)?;
        let mut session = Session::around(game, host.base().clone(), Settings::of::<G>())?;
        session.seed = seed;
        let stream = seed ^ (u64::from(id) << 1);
        let mut guest = Guest {
            play: Play::from_session(session).still(),
            client: Client::new(id),
            lead,
            delay: network.to_guest.ticks(),
            adjust: network.lead.is_none(),
            up: Link::new(stream, network.to_host)?,
            down: Link::new(stream ^ 1, network.to_guest)?,
            requests: Stream::new(!stream, network.to_host)?,
            changes: Stream::new(!stream ^ 1, network.to_guest)?,
            #[cfg(test)]
            line: None,
        };
        guest.client.replica.verify = Some(id);
        guest.client.timing = super::Timing::with_lead(lead as u8);
        self.authority.admit_as(id, who, Tick(host.tick.0 + lead + 1))?;
        let mut baseline = || -> Result {
            let snapshot = self.authority.outgoing(host, id, true)?;
            guest.client.check_map(&guest.play.host.session, snapshot.map)?;
            for bytes in snapshot.reliable {
                guest.client.control(&mut guest.play.host.session, &self.authority.plan, &bytes)?;
            }
            for packet in snapshot.datagrams {
                guest.receive(&self.authority.plan, &packet)?;
            }
            guest.client.finish(&mut guest.play.host.session, &self.authority.plan, host.tick, guest.delay)
        };
        if let Err(fault) = baseline() {
            self.authority.remove(id)?;
            return Err(fault);
        }
        self.guests.insert(id, guest);
        Ok(())
    }
    /// Join from the current authoritative view. The first command arrives on the next tick.
    pub fn join(&mut self, network: Network) -> Result<PeerId> {
        self.join_as(Who(self.authority.next().into()), network)
    }
    /// The same for somebody who has been here before, also in the saved game. Whoever came as player 2 is `Who(2)` in
    /// each test, whatever number they get now.
    pub fn join_as(&mut self, who: Who, network: Network) -> Result<PeerId> {
        if let Some((id, _)) = self.authority.players.iter().find(|(_, player)| player.who == who) {
            return Err(Fault::new(format!("this is player {id}, who is in the room")).fix("let them leave first"));
        }
        let id = self.authority.next();
        self.connect(id, who, network)?;
        #[cfg(feature = "voice")]
        self.meet()?;
        Ok(id)
    }
    /// Discard this connection and all its pending messages. Whoever comes back has a new number.
    pub fn leave(&mut self, id: PeerId) -> Result<&mut Self> {
        self.authority.remove(id)?;
        self.guests.remove(&id);
        #[cfg(feature = "voice")]
        if let Some(room) = &mut self.voice {
            room.leave(id);
        }
        Ok(self)
    }
    pub fn peers(&self) -> impl Iterator<Item = PeerId> + '_ {
        self.authority.players.keys().copied()
    }
    /// The current network id of a root on the host.
    pub fn id(&self, entity: Entity) -> Option<NetId> {
        self.authority.objects.id(entity)
    }
    /// The local handle of a visible root. May differ on every guest.
    pub fn entity(&self, peer: PeerId, id: NetId) -> Option<Entity> {
        if peer == HOST {
            return self.authority.objects.entity(id);
        }
        self.guests.get(&peer)?.client.replica.local.get(&id).copied()
    }
    /// The tick of the host from which this guest has the sampled fields of a root.
    #[cfg(test)]
    pub(crate) fn sampled(&self, peer: PeerId, id: NetId) -> Option<Tick> {
        self.guests.get(&peer)?.client.replica.last.get(&id).copied()
    }
    pub fn describe(&self) -> String {
        self.authority.plan.describe()
    }
    /// Enqueue an ordered request. The returned number identifies its receipt on this connection.
    pub fn request<T: Wire>(&mut self, id: PeerId, value: T) -> Result<u64> {
        let now = self.tick().next();
        let plan = &self.authority.plan;
        if id == HOST {
            let host = self.authority.players.get_mut(&HOST).expect("host stays");
            return self.authority.requests.send(plan, host.grant, &value, |bytes| host.inbox.receive(plan, &bytes));
        }
        let guest = self.guests.get_mut(&id).ok_or_else(|| absent(id))?;
        guest.client.requests.send(plan, guest.client.grant, &value, |bytes| guest.requests.send(now, bytes))
    }
    /// The status of one of the last 128 requests, or None if it is unknown.
    pub fn receipt(&self, id: PeerId, request: u64) -> Option<Receipt> {
        if id == HOST {
            return self.authority.requests.status(request);
        }
        self.guests.get(&id)?.client.requests.status(request)
    }
    pub fn tick(&self) -> Tick {
        self.host.tick()
    }
    /// What the last tick took of the host: the step of the game and all that it sends. The work of the guests is not in it.
    pub fn host_time(&self) -> Duration {
        self.host_time
    }
    pub fn peer(&self, id: PeerId) -> Result<&Play<G>> {
        if id == HOST {
            return Ok(&self.host);
        }
        self.guests.get(&id).map(|g| &g.play).ok_or_else(|| absent(id))
    }
    pub(super) fn player(&mut self, id: PeerId) -> Result<&mut Play<G>> {
        if id == HOST {
            return Ok(&mut self.host);
        }
        self.guests.get_mut(&id).map(|g| &mut g.play).ok_or_else(|| absent(id))
    }
    /// Connection statistics as seen by the host and the guest.
    pub fn stats(&self, id: PeerId) -> Result<Stats> {
        let player = self.authority.players.get(&id).ok_or_else(|| absent(id))?;
        let input = player.inputs.stats();
        let (waiting_roots, left_out) = player.missing();
        let guest = self.guests.get(&id);
        Ok(Stats {
            waiting_roots,
            left_out,
            uplink: guest.map(|g| g.up.conditions()).unwrap_or_default(),
            downlink: guest.map(|g| g.down.conditions()).unwrap_or_default(),
            to_host: guest.map(|g| g.up.traffic()).unwrap_or_default(),
            to_guest: guest.map(|g| g.down.traffic()).unwrap_or_default(),
            input,
            obsolete_snapshots: guest.map_or(0, |g| g.client.obsolete),
            confirmed: self.peer(id)?.tick(),
            queued_reliable_bytes: guest.map_or(0, |g| g.requests.queued() + g.changes.queued()),
            reliable_to_host: guest.map_or(0, |g| g.requests.bytes()),
            reliable_to_guest: guest.map_or(0, |g| g.changes.bytes()),
            lead: guest.map_or(0, |g| g.lead),
            degraded: guest.is_some_and(|g| g.client.timing.degraded()),
            prediction: guest.map(|g| g.client.motion.stats()).unwrap_or_default(),
            unsupported: guest.is_some_and(|g| g.client.motion.unsupported),
            remote_tick: guest.map_or(self.tick(), |g| Tick(g.client.vis.shown)),
            underruns: guest.map_or(0, |g| g.client.vis.underruns),
            max_correction_milli: guest.map_or(0, |g| (g.client.vis.largest * 1000.).round() as u64),
        })
    }
    /// Compare a guest with and without local movement prediction.
    pub fn predict(&mut self, id: PeerId, enabled: bool) -> Result<&mut Self> {
        let guest = self.guests.get_mut(&id).ok_or_else(|| absent(id))?;
        if let Some(e) = guest.client.motion.entity() {
            guest.client.vis.forget(e);
        }
        guest.client.motion.enabled = enabled;
        guest.client.motion.reset(guest.play.host.session.state.game.world_mut());
        Ok(self)
    }
    /// The drawn transform at a fraction of the last frame interval, including any correction.
    pub fn shown(&self, id: PeerId, e: Entity, weight: f64) -> Result<agentengine_world::Transform> {
        let session = &self.peer(id)?.host.session;
        let world = session.world().ok_or_else(|| absent(id))?;
        Ok(session.places.local(world, e, weight.clamp(0., 1.)))
    }
    pub fn shown2(&self, id: PeerId, e: Entity, weight: f64) -> Result<agentengine_world::Transform2> {
        let session = &self.peer(id)?.host.session;
        let world = session.world().ok_or_else(|| absent(id))?;
        Ok(session.places.flat(world, e, weight.clamp(0., 1.)))
    }
    /// For an outage or a different route. Already queued packets keep their delivery tick.
    pub fn link(&mut self, id: PeerId, to_host: Conditions, to_guest: Conditions) -> Result<&mut Self> {
        to_host.validate()?;
        to_guest.validate()?;
        let guest = self.guests.get_mut(&id).ok_or_else(|| absent(id))?;
        guest.up.set(to_host)?;
        guest.down.set(to_guest)?;
        guest.delay = to_guest.ticks();
        guest.requests.set(to_host)?;
        guest.changes.set(to_guest)?;
        Ok(self)
    }
    pub fn hold(&mut self, id: PeerId, name: &str) -> Result<&mut Self> {
        self.player(id)?.host.key(name, true, None)?;
        Ok(self)
    }
    pub fn release(&mut self, id: PeerId, name: &str) -> Result<&mut Self> {
        self.player(id)?.host.key(name, false, None)?;
        Ok(self)
    }
    pub fn press(&mut self, id: PeerId, name: &str) -> Result<&mut Self> {
        self.player(id)?.host.key(name, true, Some(1))?;
        Ok(self)
    }
    pub fn axis(&mut self, id: PeerId, name: &str, value: f64) -> Result<&mut Self> {
        self.player(id)?.host.session.controls.push(name, Some(value))?;
        Ok(self)
    }
    pub fn shot(&mut self, id: PeerId, file: impl AsRef<Path>) -> Result {
        self.player(id)?.shot(file)
    }
    pub fn step(&mut self, ticks: u64) -> Result<&mut Self> {
        if let Some(fault) = &self.stopped {
            return Err(fault.clone());
        }
        for _ in 0..ticks {
            if let Err(fault) = self.once() {
                self.stopped = Some(fault.clone());
                return Err(fault);
            }
        }
        Ok(self)
    }
    /// What the host believes about the link until the next call: the bytes that wait and the space for changes.
    #[cfg(test)]
    pub(crate) fn narrow(&mut self, id: PeerId, line: Option<(usize, usize)>) -> Result<&mut Self> {
        let line = line.map(|(waiting, free)| Line { waiting, free, queued: 0 });
        self.guests.get_mut(&id).ok_or_else(|| absent(id))?.line = line;
        Ok(self)
    }
    /// From now on the stream of this guest takes so long, and its datagrams take what they took.
    #[cfg(test)]
    pub(crate) fn late_stream(&mut self, id: PeerId, delay_ms: u32) -> Result<&mut Self> {
        let guest = self.guests.get_mut(&id).ok_or_else(|| absent(id))?;
        guest.changes.set(Conditions { delay_ms, ..Conditions::default() })?;
        Ok(self)
    }
    fn once(&mut self) -> Result {
        let now = self.tick().next();
        #[cfg(feature = "voice")]
        if let Some(mut voice) = self.voice.take() {
            let result = voice.tick(self);
            self.voice = Some(voice);
            result?;
        }
        for (&id, guest) in &mut self.guests {
            for _ in 0..super::messages::LIMIT {
                let Some(packet) = guest.requests.receive(now) else { break };
                self.authority.request(id, &packet)?;
            }
            guest.client.begin(&mut guest.play.host.session);
            for question in guest.client.ground.out.drain(..) {
                guest.requests.send(now, question)?;
            }
            let first = now.0 + guest.lead;
            if guest.adjust && now.0.is_multiple_of(8) {
                let wanted = u64::from(guest.client.timing.lead());
                guest.lead = wanted.clamp(guest.lead.saturating_sub(1), guest.lead + 1);
            }
            for tick in first..=now.0 + guest.lead {
                let packet = guest.client.input(&mut guest.play.host.session, &self.authority.plan, Tick(tick))?;
                Trace::send(&mut self.trace, id, &mut guest.up, now, packet, true)?;
            }
            while let Some(packet) = guest.up.receive(now) {
                Trace::arrived(&mut self.trace, id, "input", &packet);
                self.authority.receive(id, &packet)?;
            }
        }
        let start = Instant::now();
        if let Some(trace) = &mut self.trace {
            self.authority.step_with(&mut self.host.host, |id, input, missing| trace.decided(id, input, missing))?;
        } else {
            self.authority.step(&mut self.host.host)?;
        }
        self.host_time = start.elapsed();
        for (&id, guest) in &mut self.guests {
            let line = Line::new(0, (guest.changes.queued(), guest.changes.frames()));
            #[cfg(test)]
            let line = guest.line.unwrap_or(line);
            let start = Instant::now();
            let outgoing = self.authority.outgoing_on(&self.host.host.session, id, false, line)?;
            self.host_time += start.elapsed();
            for packet in outgoing.reliable {
                guest.changes.send(now, packet)?;
            }
            for packet in outgoing.datagrams {
                Trace::send(&mut self.trace, id, &mut guest.down, now, packet, false)?;
            }
            while let Some(packet) = guest.changes.receive(now) {
                Trace::arrived(&mut self.trace, id, "reliable", &packet);
                guest.client.control(&mut guest.play.host.session, &self.authority.plan, &packet)?;
            }
            while let Some(packet) = guest.down.receive(now) {
                Trace::arrived(&mut self.trace, id, "snapshot", &packet);
                guest.receive(&self.authority.plan, &packet)?;
            }
            guest.client.finish(&mut guest.play.host.session, &self.authority.plan, now, guest.delay)?;
        }
        if let Some(trace) = &mut self.trace {
            trace.finish(now, self.guests.get(&trace.peer), &self.authority.plan)?;
        }
        Ok(())
    }
    pub fn until(&mut self, id: PeerId, most: u64, is_so: impl Fn(&G) -> bool) -> Result<u64> {
        for n in 0..=most {
            if is_so(self.peer(id)?.game()) {
                return Ok(n);
            }
            if n < most {
                self.step(1)?;
            }
        }
        Err(Fault::new(format!("player {id} did not reach the requested state within {most} ticks"))
            .fix("inspect the player's view and connection with peer and stats"))
    }
    /// Replay the host's finalized commands offline, checking every tick. Each delivered view is
    /// checked on receipt, so a guest with a delay is compared at the right tick.
    pub fn check(&self) -> Result {
        if let Some(fault) = &self.stopped {
            return Err(fault.clone());
        }
        let replay = self
            .host
            .host
            .session
            .recorded()
            .ok_or_else(|| Fault::new("no host recording").fix("start a fresh room"))?;
        if replay.until != self.tick() {
            return Err(Fault::new("the host recording ended before the room stopped").fix("record a shorter session"));
        }
        if let Some(diff) = agentengine_sim::check::<State<G>>(&replay)?.difference {
            let cause = format!("host replay differs at tick {}", diff.tick.0);
            if let Ok(Some(blame)) = blame::twice::<G>(&replay, diff.tick) {
                let cause = format!("{cause}. Two more runs part {blame}");
                return Err(Fault::new(cause).fix(blame.fix(blame::HIDDEN)));
            }
            return Err(Fault::new(cause)
                .fix("check for state changed outside Game::step, unsaved fields or non-deterministic commands"));
        }
        Ok(())
    }
    /// An ordinary game recording. Playing it requires neither a connection nor a guest.
    pub fn record(&self, file: impl AsRef<Path>) -> Result {
        self.host.record(file)
    }
}
