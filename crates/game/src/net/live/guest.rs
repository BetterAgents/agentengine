use super::*;
use crate::{Settings, base::Base, files::Files};

/// Opening a guest. Poll from the lobby. Dropping this cancels the join, including a provisional slot.
pub struct Joining<G: Multiplayer> {
    node: Option<Node>,
    scene: Option<String>,
    base: Base,
    plan: Option<Plan<G>>,
    pipe: Option<Pipe>,
    staged: Option<(u32, Client<G>, Session<G>)>,
    since: Instant,
}
impl<G: Multiplayer> Joining<G> {
    pub(super) fn new(folder: &std::path::Path, scene: Option<&str>, route: Route, pass: &Invitation) -> Result<Self> {
        let mut settings = Settings::of::<G>();
        if crate::files::read_tables(folder, &settings.tables) {
            settings = Settings::of::<G>();
        }
        if let Some(fault) = Files::new(folder, &settings.tables).read(true).into_iter().next() {
            return Err(fault);
        }
        let base = Base::open::<G>(folder)?;
        if let Some(fault) = base.check().into_iter().find(|f| !agentengine_scene::is_warning(f)) {
            return Err(fault);
        }
        let plan = Plan::<G>::of()?;
        let identity = identity::of(folder, scene, &plan, &settings)?;
        let node = Node::join(route, identity, pass)?;
        Ok(Self {
            node: Some(node),
            scene: scene.map(str::to_owned),
            base,
            plan: Some(plan),
            pipe: None,
            staged: None,
            since: Instant::now(),
        })
    }
    /// Returns a room exactly once, after the host has confirmed the same baseline.
    pub fn poll(&mut self) -> Result<Option<Room<G>>> {
        let node =
            self.node.as_mut().ok_or_else(|| Fault::new("this guest has joined").fix("use the returned room"))?;
        let plan = self.plan.as_ref().ok_or_else(malformed)?;
        if self.since.elapsed() > TIMEOUT * 3 {
            return Err(timed_out());
        }
        if self.pipe.is_none() {
            self.pipe = node.poll()?;
        }
        let Some(pipe) = &mut self.pipe else { return Ok(None) };
        let stats = pipe.poll()?;
        if let Some(bytes) = pipe.read_baseline() {
            let (serial, client, session) = baseline::open(&bytes, plan, &self.base, self.scene.as_deref())?;
            if self
                .staged
                .as_ref()
                .is_some_and(|(old, c, s)| client.id != c.id || session.seed != s.seed || serial <= *old)
            {
                return Err(malformed());
            }
            self.staged = Some((serial, client, session));
            let mut ready = vec![READY];
            serial.write(&mut ready)?;
            pipe.control(ready)?;
        }
        let Some((serial, client, session)) = &mut self.staged else { return Ok(None) };
        for _ in 0..messages::LIMIT {
            let Some(packet) = pipe.read_control() else { break };
            if packet.first() == Some(&messages::CHANGES) {
                client.control(session, plan, &packet)?;
                continue;
            }
            let mut bytes = packet.as_slice();
            if u8::read(&mut bytes)? != START || u32::read(&mut bytes)? != *serial {
                return Err(malformed());
            }
            let now = u64::read(&mut bytes)?;
            let first = u64::read(&mut bytes)?;
            let lead = u8::read(&mut bytes)?;
            if !bytes.is_empty()
                || now < session.tick.0
                || now > LAST_TICK
                || lead > 12
                || first <= now
                || first - now > 32
            {
                return Err(malformed());
            }
            let (_, mut client, session) = self.staged.take().ok_or_else(malformed)?;
            client.timing = Timing::with_lead(lead);
            let guest = Guest {
                pipe: self.pipe.take().ok_or_else(malformed)?,
                plan: self.plan.take().ok_or_else(malformed)?,
                client,
                stats,
                roster: Vec::new(),
                next: first,
                elapsed: 0,
                heard: Instant::now(),
                resets: 0,
            };
            let live = Connection::new(self.node.take().ok_or_else(malformed)?, Role::Guest(Box::new(guest)));
            return Ok(Some(Room { host: Host::new(session), connection: live }));
        }
        Ok(None)
    }
}

pub(super) struct Guest<G: Multiplayer> {
    pub pipe: Pipe,
    pub plan: Plan<G>,
    pub client: Client<G>,
    pub roster: Vec<PeerId>,
    pub stats: RouteStats,
    pub resets: u64,
    next: u64,
    elapsed: u64,
    heard: Instant,
}

impl<G: Multiplayer> Guest<G> {
    fn roster(&mut self, mut bytes: &[u8], log: &mut Events) -> Result {
        let count = usize::from(u8::read(&mut bytes)?);
        if count > PLAYERS {
            return Err(malformed());
        }
        let next = (0..count).map(|_| PeerId::read(&mut bytes)).collect::<Result<Vec<_>>>()?;
        if !bytes.is_empty()
            || !next.contains(&self.client.id)
            || next.contains(&0)
            || next.windows(2).any(|w| w[0] >= w[1])
        {
            return Err(malformed());
        }
        for &id in &self.roster {
            if !next.contains(&id) {
                log.push(Change::Left { id, reason: None });
            }
        }
        for &id in &next {
            if !self.roster.contains(&id) {
                log.push(Change::Joined(id));
            }
        }
        self.roster = next;
        Ok(())
    }
    pub fn step(&mut self, session: &mut Session<G>, log: &mut Events) -> Result {
        self.stats = self.pipe.poll()?;
        if self.heard.elapsed() > TIMEOUT {
            return Err(timed_out());
        }
        self.client.begin(session);
        for _ in 0..messages::LIMIT {
            let Some(packet) = self.pipe.read_control() else { break };
            if packet.first() == Some(&ROSTER) {
                self.roster(&packet[1..], log)?;
            } else {
                self.client.control(session, &self.plan, &packet)?;
            }
        }
        let previous = self.client.confirmed;
        for _ in 0..64 {
            let Some(packet) = self.pipe.read_datagram() else { break };
            let mut bytes = packet.as_slice();
            agentengine_net::take(&mut bytes, 2)?;
            if u64::read(&mut bytes)? > LAST_TICK {
                return Err(malformed());
            }
            self.client.receive(session, &self.plan, &packet)?;
        }
        if previous != self.client.confirmed {
            self.heard = Instant::now();
        }
        // Keep targets consecutive. At most one extra sample or one hold lets the clocks converge.
        // After a long stall discard the old prediction and rebase on an absolute checkpoint.
        let delay = one_way(self.stats.rtt);
        let confirmed = session.tick.0;
        let wanted = confirmed + 1 + delay + u64::from(self.client.timing.lead());
        let mut samples = 1;
        if self.next + 8 < wanted {
            self.client.history = agentengine_net::History::new(self.client.grant);
            self.client.motion.reset(session.state.game.world_mut());
            self.next = wanted;
            self.resets += 1;
        } else if self.elapsed.is_multiple_of(8) && self.elapsed > 0 {
            if self.next + 1 < wanted {
                samples = 2;
            }
            if self.next > wanted + 1 {
                samples = 0;
            }
        }
        // A stalled host cannot drain a long run of speculative targets.
        let bound = confirmed + delay + agentengine_net::WINDOW - 1;
        for _ in 0..samples {
            if self.next > bound {
                break;
            }
            let bytes = self.client.input(session, &self.plan, Tick(self.next))?;
            self.pipe.datagram(bytes)?;
            self.next += 1;
        }
        self.elapsed += 1;
        let estimate = confirmed + delay;
        self.client.finish(session, &self.plan, Tick(estimate), delay)
    }
    pub fn request<T: Wire>(&mut self, value: T) -> Result<u64> {
        self.client.requests.send(&self.plan, self.client.grant, &value, |bytes| self.pipe.control(bytes))
    }
}
