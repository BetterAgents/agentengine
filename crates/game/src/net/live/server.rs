//! Seal each guest's inbox before stepping the game. A broken connection affects only its member.
use super::*;
use agentengine_net::stream::{BACKLOG, MESSAGES};

struct Waiting {
    serial: u32,
    bytes: usize,
    catch_up: Vec<Vec<u8>>,
}
struct Member {
    pipe: Pipe,
    waiting: Option<Waiting>,
    heard: Instant,
    stats: RouteStats,
    roster: Vec<PeerId>,
}

impl Member {
    fn baseline<G: Multiplayer>(&mut self, id: PeerId, room: &mut Authority<G>, session: &Session<G>) -> Result {
        let serial = self.waiting.as_ref().map_or(1, |w| w.serial + 1);
        if serial > agentengine_net::peer::BASELINES {
            return Err(agentengine_net::stream::full());
        }
        room.restart_baseline(id)?;
        let view = room.outgoing(session, id, true)?;
        let bytes = baseline::encode(id, serial, session.seed, session.tick, view)?;
        self.pipe.baseline(bytes)?;
        self.waiting = Some(Waiting { serial, bytes: 0, catch_up: Vec::new() });
        Ok(())
    }
    fn incoming<G: Multiplayer>(&mut self, id: PeerId, room: &mut Authority<G>, session: &Session<G>) -> Result {
        self.stats = self.pipe.poll()?;
        if self.heard.elapsed() > TIMEOUT {
            return Err(timed_out());
        }
        for _ in 0..messages::LIMIT {
            let Some(packet) = self.pipe.read_control() else { break };
            if let Some(wait) = &mut self.waiting {
                let mut data = packet.as_slice();
                if u8::read(&mut data)? != READY {
                    return Err(malformed());
                }
                let serial = u32::read(&mut data)?;
                if !data.is_empty() || serial > wait.serial || serial == 0 {
                    return Err(malformed());
                }
                if serial < wait.serial {
                    continue;
                }
                for frame in wait.catch_up.drain(..) {
                    self.pipe.control(frame)?;
                }
                let delay = one_way(self.stats.rtt);
                let lead = timing(self.stats.rtt).lead();
                let first = Tick(session.tick.0 + 1 + delay + u64::from(lead));
                let mut start = vec![START];
                serial.write(&mut start)?;
                session.tick.0.write(&mut start)?;
                first.0.write(&mut start)?;
                lead.write(&mut start)?;
                self.pipe.control(start)?;
                self.waiting = None;
                room.activate(id, first)?;
                self.heard = Instant::now();
            } else {
                room.request(id, &packet)?;
            }
        }
        for _ in 0..messages::LIMIT {
            let Some(packet) = self.pipe.read_datagram() else { break };
            room.receive(id, &packet)?;
            self.heard = Instant::now();
        }
        Ok(())
    }
    fn outgoing<G: Multiplayer>(
        &mut self,
        id: PeerId,
        room: &mut Authority<G>,
        session: &Session<G>,
        roster: &[PeerId],
    ) -> Result {
        let view = room.outgoing(session, id, false)?;
        if let Some(wait) = &mut self.waiting {
            for frame in view.reliable {
                wait.bytes += frame.len();
                // Leave space for the first live update and the room's control messages.
                if wait.bytes > BACKLOG / 2 || wait.catch_up.len() >= MESSAGES / 2 {
                    return self.baseline(id, room, session);
                }
                wait.catch_up.push(frame);
            }
            return Ok(());
        }
        if self.roster != roster {
            let mut packet = vec![ROSTER, roster.len() as u8];
            for id in roster {
                id.write(&mut packet)?;
            }
            self.pipe.control(packet)?;
            self.roster = roster.to_vec();
        }
        for frame in view.reliable {
            self.pipe.control(frame)?;
        }
        for packet in view.datagrams {
            self.pipe.datagram(packet)?;
        }
        Ok(())
    }
}

pub(super) struct Server<G: Multiplayer> {
    pub room: Authority<G>,
    members: BTreeMap<PeerId, Member>,
}
impl<G: Multiplayer> Server<G> {
    pub fn new(room: Authority<G>) -> Self {
        Self { room, members: BTreeMap::new() }
    }
    pub fn route(&self, id: PeerId) -> Option<RouteStats> {
        Some(self.members.get(&id)?.stats)
    }
    pub fn disconnect(&mut self, id: PeerId, log: &mut Events, reason: Option<Fault>) -> Result {
        let active = self.room.players.get(&id).is_some_and(|player| player.active);
        self.room.remove(id)?;
        self.members.remove(&id);
        log.push(if active { Change::Left { id, reason } } else { Change::Cancelled { id, reason } });
        Ok(())
    }
    pub fn step(&mut self, host: &mut Host<G>, node: &mut Node, log: &mut Events) -> Result {
        for _ in 1..PLAYERS {
            let Some(pipe) = node.poll()? else { break };
            let id = self.room.next();
            self.room.reserve(id)?;
            let mut member =
                Member { pipe, waiting: None, heard: Instant::now(), stats: RouteStats::default(), roster: Vec::new() };
            match member.baseline(id, &mut self.room, &host.session) {
                Ok(()) => {
                    self.members.insert(id, member);
                }
                Err(fault) => self.disconnect(id, log, Some(fault))?,
            }
        }
        let mut gone = Vec::new();
        for (&id, member) in &mut self.members {
            let pending = member.waiting.is_some();
            match member.incoming(id, &mut self.room, &host.session) {
                Ok(()) if pending && member.waiting.is_none() => log.push(Change::Joined(id)),
                Ok(()) => {}
                Err(fault) => gone.push((id, fault)),
            }
        }
        for (id, fault) in gone.drain(..) {
            self.disconnect(id, log, Some(fault))?;
        }
        self.room.step(host)?;
        let roster = self.roster();
        for (&id, member) in &mut self.members {
            if let Err(fault) = member.outgoing(id, &mut self.room, &host.session, &roster) {
                gone.push((id, fault));
            }
        }
        for (id, fault) in gone {
            self.disconnect(id, log, Some(fault))?;
        }
        Ok(())
    }
    pub fn roster(&self) -> Vec<PeerId> {
        self.room.players.iter().filter_map(|(&id, p)| p.active.then_some(id)).collect()
    }
    pub fn request<T: Wire>(&mut self, value: T) -> Result<u64> {
        let plan = &self.room.plan;
        let host = self.room.players.get_mut(&HOST).filter(|p| p.active).ok_or_else(|| absent(HOST))?;
        self.room.requests.send(plan, host.grant, &value, |bytes| host.inbox.receive(plan, &bytes))
    }
}
