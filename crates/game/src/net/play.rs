use super::room::{Authority, Client, absent, snapshot};
use super::{Conditions, HOST, InputStats, Multiplayer, PLAYERS, PeerId, Traffic};
use crate::blame;
use crate::session::Session;
use crate::{Play, Settings, Start, State};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::{Link, WINDOW};
use std::collections::BTreeMap;
use std::path::Path;

/// Per-guest link settings. No traffic goes over the development socket.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Network {
    pub to_host: Conditions,
    pub to_guest: Conditions,
    /// Ticks ahead to send inputs. The default gives a delayed link two extra ticks for redundant copies.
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
        let delay = self.to_host.ticks();
        let lead = self.lead.map(u64::from).unwrap_or_else(|| if delay == 0 { 0 } else { (delay + 2).min(12) });
        if lead >= WINDOW {
            return Err(Fault::new(format!("an input lead of {lead} ticks is too large"))
                .fix(format!("use 0 through {} ticks", WINDOW - 1)));
        }
        Ok(lead)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub to_host: Traffic,
    pub to_guest: Traffic,
    pub input: InputStats,
    pub obsolete_snapshots: u64,
    pub confirmed: Tick,
}

struct Guest<G: Multiplayer> {
    play: Play<G>,
    client: Client<G>,
    lead: u64,
    up: Link,
    down: Link,
}

impl<G: Multiplayer> Guest<G> {
    fn receive(&mut self, packet: &[u8]) -> Result {
        let previous = self.client.confirmed;
        let session = &mut self.play.host.session;
        self.client.receive(session, packet)?;
        if self.client.confirmed != previous && snapshot(session, self.client.id)? != packet {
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
        let mut room =
            Self { host: host.still(), authority: Authority::new()?, guests: BTreeMap::new(), stopped: None };
        room.host.host.session.record_each_tick();
        for id in 2..=players as PeerId {
            room.connect(id, network)?;
        }
        Ok(room)
    }
    fn connect(&mut self, id: PeerId, network: Network) -> Result {
        let lead = network.lead()?;
        let host = &self.host.host.session;
        let seed = host.seed;
        let mut start = Start::new(seed, host.scene().as_deref(), host.base(), &Default::default());
        let game = G::replica(&mut start, id)?;
        if let Some(fault) = start.faults.into_iter().next() {
            return Err(fault);
        }
        let mut session = Session::around(game, host.base().clone(), Settings::of::<G>())?;
        session.seed = seed;
        let stream = seed ^ (u64::from(id) << 1);
        let mut guest = Guest {
            play: Play::from_session(session).still(),
            client: Client::new(id),
            lead,
            up: Link::new(stream, network.to_host)?,
            down: Link::new(stream ^ 1, network.to_guest)?,
        };
        guest.receive(&snapshot(host, id)?)?;
        self.authority.admit(id, Tick(host.tick.0 + lead + 1))?;
        self.guests.insert(id, guest);
        Ok(())
    }
    pub fn tick(&self) -> Tick {
        self.host.tick()
    }
    pub fn peer(&self, id: PeerId) -> Result<&Play<G>> {
        if id == HOST {
            return Ok(&self.host);
        }
        self.guests.get(&id).map(|g| &g.play).ok_or_else(|| absent(id))
    }
    fn player(&mut self, id: PeerId) -> Result<&mut Play<G>> {
        if id == HOST {
            return Ok(&mut self.host);
        }
        self.guests.get_mut(&id).map(|g| &mut g.play).ok_or_else(|| absent(id))
    }
    /// Connection statistics as seen by the host and the guest.
    pub fn stats(&self, id: PeerId) -> Result<Stats> {
        let input = self.authority.inputs.get(&id).ok_or_else(|| absent(id))?.stats();
        let guest = self.guests.get(&id);
        Ok(Stats {
            to_host: guest.map(|g| g.up.traffic()).unwrap_or_default(),
            to_guest: guest.map(|g| g.down.traffic()).unwrap_or_default(),
            input,
            obsolete_snapshots: guest.map_or(0, |g| g.client.obsolete),
            confirmed: self.peer(id)?.tick(),
        })
    }
    /// For an outage or a different route. Already queued packets keep their delivery tick.
    pub fn link(&mut self, id: PeerId, to_host: Conditions, to_guest: Conditions) -> Result<&mut Self> {
        to_host.validate()?;
        to_guest.validate()?;
        let guest = self.guests.get_mut(&id).ok_or_else(|| absent(id))?;
        guest.up.set(to_host)?;
        guest.down.set(to_guest)?;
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
    fn once(&mut self) -> Result {
        let now = self.tick().next();
        for (&id, guest) in &mut self.guests {
            let packet = guest.client.input(&mut guest.play.host.session, Tick(now.0 + guest.lead))?;
            guest.up.send(now, packet)?;
            while let Some(packet) = guest.up.receive(now) {
                self.authority.receive(id, &packet)?;
            }
        }
        self.authority.step(&mut self.host.host)?;
        for (&id, guest) in &mut self.guests {
            guest.down.send(now, snapshot(&self.host.host.session, id)?)?;
            while let Some(packet) = guest.down.receive(now) {
                guest.receive(&packet)?;
            }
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
