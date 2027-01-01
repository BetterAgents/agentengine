//! Seal each guest's inbox before stepping the game. A broken connection affects only its member.
use super::*;
use agentengine_net::stream::{BACKLOG, MESSAGES};
#[cfg(feature = "voice")]
mod voice;
#[cfg(feature = "voice")]
pub(super) use voice::Hosting;

struct Waiting {
    serial: u32,
    bytes: usize,
    catch_up: Vec<Vec<u8>>,
}

// A relay may give way to a much faster path. A legitimate input can then
// arrive up to nine ticks before its slot opens. Keep the bytes outside the
// simulation until then. Later arrivals for nearer ticks can pass them.
struct EarlyInput {
    grant: u32,
    target: u64,
    arrived: Tick,
    packet: Vec<u8>,
}

fn read_inputs<G: Multiplayer>(
    room: &mut Authority<G>,
    id: PeerId,
    early: &mut Vec<EarlyInput>,
    mut read: impl FnMut() -> Option<Vec<u8>>,
) -> Result<bool> {
    let last = room.tick.0 + agentengine_net::WINDOW;
    let grant = room.players.get(&id).filter(|p| p.active).map(|p| p.grant);
    early.retain(|item| Some(item.grant) == grant);
    let pending = early.len();
    for item in early.extract_if(.., |item| item.target <= last) {
        room.receive_at(id, &item.packet, item.arrived)?;
    }
    // Count both retained and fresh datagrams against the same per-peer budget.
    let mut heard = false;
    for _ in pending..messages::LIMIT {
        let Some(packet) = read() else { break };
        let target = packet_tick(&packet)?;
        if target <= last {
            room.receive(id, &packet)?;
        } else if target <= room.tick.0 + MAX_INPUT_OFFSET {
            let grant = grant.ok_or_else(|| absent(id))?;
            early.push(EarlyInput { grant, target, arrived: room.tick.next(), packet });
        } else {
            let tick = room.tick.0;
            return Err(Fault::new(format!("input of player {id} for tick {target} is too far ahead of tick {tick}"))
                .fix(format!("target at most {MAX_INPUT_OFFSET} ticks beyond the last confirmed host tick")));
        }
        heard = true;
    }
    Ok(heard)
}

struct Member {
    pipe: Pipe,
    waiting: Option<Waiting>,
    /// Since this guest was last heard.
    silence: Patience,
    stats: RouteStats,
    roster: Vec<PeerId>,
    early: Vec<EarlyInput>,
    #[cfg(feature = "voice")]
    voice: Option<Box<permissions::Registration>>,
}

impl Member {
    fn baseline<G: Multiplayer>(&mut self, id: PeerId, room: &mut Authority<G>, session: &Session<G>) -> Result {
        let serial = self.waiting.as_ref().map_or(1, |w| w.serial + 1);
        if serial > agentengine_net::peer::BASELINES {
            return Err(agentengine_net::stream::full());
        }
        room.restart_baseline(id)?;
        let view = room.outgoing(session, id, true)?;
        let bytes = baseline::encode(id, serial, session.seed, session.tick, &identity::mods(session.base()), view)?;
        self.pipe.baseline(bytes)?;
        self.waiting = Some(Waiting { serial, bytes: 0, catch_up: Vec::new() });
        Ok(())
    }
    fn incoming<G: Multiplayer>(
        &mut self,
        id: PeerId,
        room: &mut Authority<G>,
        session: &Session<G>,
        #[cfg(feature = "voice")] mut chat: Option<&mut Hosting>,
    ) -> Result {
        self.stats = self.pipe.poll()?;
        if self.silence.spent() > TIMEOUT {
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
                #[cfg(feature = "voice")]
                if let Some(chat) = chat.as_deref_mut() {
                    chat.bind(&self.pipe, id)?;
                }
                self.silence = Patience::default();
            } else {
                #[cfg(feature = "voice")]
                if packet.first() == Some(&agentengine_net::VOICE) {
                    let chat = chat.as_deref_mut().ok_or_else(malformed)?;
                    let registration = self.voice.as_mut().ok_or_else(malformed)?;
                    registration.receive(&packet)?;
                    chat.confirm(&self.pipe, id, registration)?;
                    break;
                }
                room.request(id, &packet)?;
            }
        }
        if read_inputs(room, id, &mut self.early, || self.pipe.read_datagram())? {
            self.silence = Patience::default();
        }
        Ok(())
    }
    fn outgoing<G: Multiplayer>(
        &mut self,
        id: PeerId,
        room: &mut Authority<G>,
        session: &Session<G>,
        roster: &[PeerId],
        #[cfg(feature = "voice")] chat: Option<&Hosting>,
    ) -> Result {
        #[cfg(feature = "voice")]
        if let Some(fault) = self.voice.as_mut().and_then(|r| r.fault.take()) {
            return Err(fault);
        }
        // The last baseline stays, however long the guest loads. What finds no space beside it comes when it has joined.
        let line = match &self.waiting {
            Some(wait) => {
                let last = wait.serial == agentengine_net::peer::BASELINES;
                Line::loading(if last { (wait.bytes, wait.catch_up.len()) } else { (0, 0) })
            }
            None => Line::new(self.pipe.waiting(), self.pipe.queue()),
        };
        let view = room.outgoing_on(session, id, false, line)?;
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
        let changed = self.roster != roster;
        #[cfg(feature = "voice")]
        let changed = changed || chat.zip(self.voice.as_ref()).is_some_and(|(c, r)| c.roster.revision != r.announced);
        if changed {
            let mut packet = vec![ROSTER, roster.len() as u8];
            for id in roster {
                id.write(&mut packet)?;
            }
            #[cfg(feature = "voice")]
            if let Some(chat) = chat {
                chat.roster.write(&mut packet)?;
                self.voice.as_mut().ok_or_else(malformed)?.announced = chat.roster.revision;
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
    /// Held as long as the room, so that no other copy of the game is the same player. The voice takes it over.
    #[cfg_attr(not(feature = "voice"), allow(dead_code, reason = "it is only held"))]
    pub(super) profile: Option<(Result<profile::Profile>, [u8; 32])>,
    #[cfg(feature = "voice")]
    pub(super) voice: Option<Box<Hosting>>,
}
impl<G: Multiplayer> Server<G> {
    pub fn new(room: Authority<G>, profile: Option<(Result<profile::Profile>, [u8; 32])>) -> Self {
        Self {
            room,
            profile,
            members: BTreeMap::new(),
            #[cfg(feature = "voice")]
            voice: None,
        }
    }
    fn who(&self, id: PeerId, key: &[u8; 32]) -> Who {
        let who = Who::of(self.room.salt(), key);
        // A copy of the folder of the host. Nobody has the same character twice, so this one is somebody new. With
        // voice they cannot stay, for each key is in a roster once.
        if self.room.players[&HOST].who == who {
            Who::of(self.room.salt(), blake3::hash(&id.to_le_bytes()).as_bytes())
        } else {
            who
        }
    }
    pub fn route(&self, id: PeerId) -> Option<RouteStats> {
        Some(self.members.get(&id)?.stats)
    }
    pub fn disconnect(&mut self, id: PeerId, log: &mut Events, reason: Option<Fault>) -> Result {
        let active = self.room.players.get(&id).is_some_and(|player| player.active);
        self.room.remove(id)?;
        // READY activates a game player before its voice bind can fail.
        // Only dropping a bound pipe will invalidate the current grants.
        #[cfg(feature = "voice")]
        let mut changed = self.voice.as_deref_mut().filter(|chat| chat.roster.slot(id).is_some());
        #[cfg(feature = "voice")]
        if let Some(chat) = &mut changed {
            chat.suspend();
        }
        self.members.remove(&id);
        #[cfg(feature = "voice")]
        if let Some(chat) = changed {
            chat.membership();
        }
        log.push(if active { Change::Left { id, reason } } else { Change::Cancelled { id, reason } });
        Ok(())
    }
    pub fn step(&mut self, host: &mut Host<G>, node: &mut Node, log: &mut Events) -> Result {
        for _ in 1..PLAYERS {
            let Some(pipe) = node.poll()? else { break };
            let id = self.room.next();
            let who = self.who(id, &pipe.remote_key());
            // The line of somebody who comes back is often still open here, because nobody has closed it.
            let again = self.room.players.iter().find(|(_, player)| player.who == who).map(|(&id, _)| id);
            if let Some(old) = again {
                let fault = Fault::new(format!("player {old} has joined again as player {id}"));
                self.disconnect(old, log, Some(fault.fix("play on in the newer connection")))?;
            }
            self.room.reserve(id, who)?;
            let mut member = Member {
                pipe,
                waiting: None,
                silence: Patience::default(),
                stats: RouteStats::default(),
                roster: Vec::new(),
                early: Vec::new(),
                #[cfg(feature = "voice")]
                voice: self.voice.as_ref().map(|_| Box::default()),
            };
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
            match member.incoming(
                id,
                &mut self.room,
                &host.session,
                #[cfg(feature = "voice")]
                self.voice.as_deref_mut(),
            ) {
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
        #[cfg(feature = "voice")]
        if let Some(chat) = &mut self.voice {
            chat.update(&host.session, &roster, &mut self.members)?;
        }
        for (&id, member) in &mut self.members {
            if let Err(fault) = member.outgoing(
                id,
                &mut self.room,
                &host.session,
                &roster,
                #[cfg(feature = "voice")]
                self.voice.as_deref(),
            ) {
                gone.push((id, fault));
            }
        }
        for (id, fault) in gone {
            self.disconnect(id, log, Some(fault))?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn forgive(&mut self) {
        self.members.values_mut().for_each(|member| member.silence = Patience::default());
    }
    /// The newest tick for which this guest has sent an input, with all that has come until now.
    #[cfg(test)]
    pub fn hear(&mut self, id: PeerId, session: &Session<G>) -> Result<u64> {
        let member = self.members.get_mut(&id).ok_or_else(|| absent(id))?;
        member.incoming(
            id,
            &mut self.room,
            session,
            #[cfg(feature = "voice")]
            self.voice.as_deref_mut(),
        )?;
        let early = member.early.iter().map(|item| item.target).max().unwrap_or(0);
        Ok(self.room.players[&id].inputs.stats().arrival.target.max(early))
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

#[cfg(all(test, not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::net::tests::{Drive, Line};
    use agentengine_net::{History, Inputs, WINDOW};

    fn packet(grant: u32, tick: u64, axis: i8) -> Result<Vec<u8>> {
        History::new(grant).packet(Tick(tick), Drive { axis, edge: true })
    }

    #[test]
    fn a_faster_route_can_deliver_a_later_move_first() -> Result {
        let mut play = crate::Play::<Line>::new(7)?;
        let mut room = Authority::new(&play.host.session)?;
        room.admit(2, Tick(1))?;
        let mut early = Vec::new();
        let far = packet(2, MAX_INPUT_OFFSET, -1)?;
        assert!(room.receive(2, &far).is_err());
        let mut packets = [far.clone(), far, packet(2, 1, 1)?].into_iter();
        assert!(read_inputs(&mut room, 2, &mut early, || packets.next())?);
        assert_eq!(early.len(), 2);
        assert_eq!(room.players[&2].inputs.stats().arrival.target, 1);
        for tick in 1..=MAX_INPUT_OFFSET {
            room.step(&mut play.host)?;
            if tick == 1 {
                assert_eq!(play.game().x[1], 1);
            }
            assert!(!read_inputs(&mut room, 2, &mut early, || None)?);
            assert_eq!(early.is_empty(), tick + WINDOW >= MAX_INPUT_OFFSET);
        }
        let stats = room.players[&2].inputs.stats();
        assert_eq!((stats.applied, stats.duplicate), (2, 1));
        assert_eq!(stats.arrival.target, MAX_INPUT_OFFSET);
        assert_eq!(stats.arrival.margin, (MAX_INPUT_OFFSET - 1) as i16);
        assert_eq!(play.game().x[1], 3); // first move, three held steps and the reversal
        assert_eq!(play.game().view_for(HOST).edges, 2);
        Ok(())
    }

    #[test]
    fn early_input_cannot_bypass_admission_validation_or_a_change_of_control() -> Result {
        let mut play = crate::Play::<Line>::new(7)?;
        let mut room = Authority::new(&play.host.session)?;
        room.reserve(2, Who(2))?;
        let mut early = Vec::new();
        let mut send =
            |room: &mut Authority<Line>, packet: Vec<u8>| read_inputs(room, 2, &mut early, || Some(packet.clone()));
        assert!(send(&mut room, packet(2, WINDOW + 1, 1)?).is_err());
        room.activate(2, Tick(1))?;
        assert!(send(&mut room, packet(2, MAX_INPUT_OFFSET + 1, 1)?).is_err());
        // Fill the budget with packets naming a grant that does not exist yet.
        assert!(send(&mut room, packet(3, WINDOW + 1, 1)?)?);
        assert_eq!(early.len(), messages::LIMIT);
        assert!(!read_inputs(&mut room, 2, &mut early, || panic!("read past budget"))?);
        room.step(&mut play.host)?;
        let peer = room.players.get_mut(&2).unwrap();
        peer.grant = 3;
        peer.inputs = Inputs::new(3, Tick(2));
        read_inputs(&mut room, 2, &mut early, || None)?;
        assert!(early.is_empty());
        assert_eq!(room.players[&2].inputs.stats(), InputStats::default());
        let mut invalid = Some(packet(3, WINDOW + 2, 2)?);
        read_inputs(&mut room, 2, &mut early, || invalid.take())?;
        room.step(&mut play.host)?;
        let fault = read_inputs(&mut room, 2, &mut early, || None).unwrap_err();
        assert!(fault.cause.contains("bad axis"), "{fault}");
        assert_eq!(room.players[&2].inputs.stats().arrival.target, 0);
        Ok(())
    }
}
