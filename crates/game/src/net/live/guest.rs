use super::*;
#[cfg(feature = "voice")]
mod voice;
#[cfg(feature = "voice")]
use voice::Listening;

/// Opening a guest. Poll from the lobby. Dropping this cancels the join, including a provisional slot.
pub struct Joining<G: Multiplayer> {
    node: Option<Node>,
    scene: Option<String>,
    own: identity::Own,
    plan: Option<Plan<G>>,
    pipe: Option<Pipe>,
    staged: Option<(u32, Client<G>, Session<G>, Option<String>)>,
    /// Since the host has let this guest in.
    since: Patience,
    profile: Option<Result<profile::Profile>>,
    #[cfg(feature = "voice")]
    talks: bool,
}
impl<G: Multiplayer> Joining<G> {
    pub(super) fn new(
        folder: &std::path::Path,
        scene: Option<&str>,
        route: Route,
        pass: &Invitation,
        player: Option<&std::path::Path>,
    ) -> Result<Self> {
        let identity::Setup { plain, modded, content } = identity::open::<G>(folder)?;
        let own = identity::Own {
            plain,
            modded,
            folder: player.and_then(|file| file.parent()).unwrap_or(folder).join("mods"),
        };
        // Both sides describe the messages with the tables of the plain game.
        #[cfg(feature = "mods")]
        let _plain = agentengine_core::table::Scope::enter(None);
        let plan = Plan::<G>::of()?;
        let identity = identity::of(scene, &plan, content);
        let (profile, seed) = profile::Profile::enter(G::NAME, folder, player)?;
        #[cfg(not(feature = "voice"))]
        let node = Node::join_as(route, identity, pass, seed)?;
        #[cfg(feature = "voice")]
        let talks = identity::settings::<G>(&own.plain).voice.on;
        #[cfg(feature = "voice")]
        let node = if talks {
            Node::join_voice(route, identity, pass, Some(seed))?
        } else {
            Node::join_as(route, identity, pass, seed)?
        };
        Ok(Self {
            node: Some(node),
            scene: scene.map(str::to_owned),
            own,
            plan: Some(plan),
            pipe: None,
            staged: None,
            since: Patience::default(),
            profile: Some(profile),
            #[cfg(feature = "voice")]
            talks,
        })
    }
    /// Whether the host has let this guest in. It sends the baseline at its next step.
    #[cfg(test)]
    pub(in crate::net) fn is_in(&self) -> bool {
        self.pipe.is_some()
    }
    /// Returns a room exactly once, after the host has confirmed the same baseline.
    pub fn poll(&mut self) -> Result<Option<Room<G>>> {
        let node =
            self.node.as_mut().ok_or_else(|| Fault::new("this guest has joined").fix("use the returned room"))?;
        let plan = self.plan.as_ref().ok_or_else(malformed)?;
        if self.pipe.is_none() {
            // Until then the node says itself what does not answer.
            self.pipe = node.poll()?;
            self.since = Patience::default();
        }
        if self.since.spent() > TIMEOUT * 3 {
            return Err(timed_out());
        }
        let Some(pipe) = &mut self.pipe else { return Ok(None) };
        let stats = pipe.poll()?;
        if let Some(bytes) = pipe.read_baseline() {
            let (serial, client, session, note) = baseline::open(&bytes, plan, &self.own, self.scene.as_deref())?;
            if self
                .staged
                .as_ref()
                .is_some_and(|(old, c, s, _)| client.id != c.id || session.seed != s.seed || serial <= *old)
            {
                return Err(malformed());
            }
            self.staged = Some((serial, client, session, note));
            let mut ready = vec![READY];
            serial.write(&mut ready)?;
            pipe.control(ready)?;
        }
        let Some((serial, client, session, _)) = &mut self.staged else { return Ok(None) };
        #[cfg(feature = "mods")]
        let _tables = session.base().tables();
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
                || lead > Timing::MAX_LEAD
                || first <= now
                || first - now > MAX_INPUT_OFFSET
            {
                return Err(malformed());
            }
            let (_, mut client, mut session, note) = self.staged.take().ok_or_else(malformed)?;
            client.timing = Timing::with_lead(lead);
            let mut profile = self.profile.take();
            if let Some(Err(fault)) = &profile {
                session.fault(fault);
            }
            #[cfg(feature = "voice")]
            let voice = profile
                .take_if(|_| self.talks)
                .map(|profile| Box::new(Listening::new(client.id, &session.settings.voice, profile, pipe.voice())));
            let guest = Guest {
                pipe: self.pipe.take().ok_or_else(malformed)?,
                plan: self.plan.take().ok_or_else(malformed)?,
                client,
                stats,
                roster: Vec::new(),
                next: first,
                elapsed: 0,
                silence: Patience::default(),
                resets: 0,
                _profile: profile.take().and_then(Result::ok),
                #[cfg(feature = "voice")]
                voice,
            };
            let live = Connection::new(self.node.take().ok_or_else(malformed)?, Role::Guest(Box::new(guest)), note);
            return Ok(Some(Room { host: Host::new(session), connection: live }));
        }
        Ok(None)
    }
}

pub(super) struct Guest<G: Multiplayer> {
    #[cfg(feature = "voice")]
    pub(super) voice: Option<Box<Listening>>,
    pub pipe: Pipe,
    pub plan: Plan<G>,
    pub client: Client<G>,
    pub roster: Vec<PeerId>,
    pub stats: RouteStats,
    pub resets: u64,
    /// Held as long as the room, so that no other copy of the game is the same player.
    _profile: Option<profile::Profile>,
    next: u64,
    elapsed: u64,
    /// Since the host was last heard.
    silence: Patience,
}

// Correct small clock differences gradually. During recovery, catch up one extra
// tick at a time so a held axis continues and a button edge is sampled only once.
fn samples(next: u64, confirmed: u64, wanted: u64, adjust: bool) -> u64 {
    let count = if adjust && next + 1 < wanted {
        2
    } else if adjust && next > wanted + 1 {
        0
    } else {
        1
    };
    // Reserve room for a long round trip, but never stack a full queue on top of
    // a stale transit estimate when several guest updates run against one view.
    let last = (confirmed + agentengine_net::WINDOW).max(wanted);
    count.min((last + 1).saturating_sub(next))
}

impl<G: Multiplayer> Guest<G> {
    fn roster(&mut self, mut bytes: &[u8], log: &mut Events, #[cfg(feature = "voice")] session: &Session<G>) -> Result {
        let count = usize::from(u8::read(&mut bytes)?);
        if count > PLAYERS {
            return Err(malformed());
        }
        let next = (0..count).map(|_| PeerId::read(&mut bytes)).collect::<Result<Vec<_>>>()?;
        if !next.contains(&self.client.id) || next.contains(&0) || next.windows(2).any(|w| w[0] >= w[1]) {
            return Err(malformed());
        }
        #[cfg(feature = "voice")]
        if let Some(voice) = &mut self.voice {
            let roster = agentengine_net::peer::VoiceRoster::read(&mut bytes)?;
            if !bytes.is_empty() || !roster.matches(&next) {
                return Err(malformed());
            }
            voice.install(&mut self.pipe, roster, session)?;
        }
        if !bytes.is_empty() {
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
        if self.silence.spent() > TIMEOUT {
            return Err(timed_out());
        }
        self.client.begin(session);
        for _ in 0..messages::LIMIT {
            let Some(packet) = self.pipe.read_control() else { break };
            #[cfg(feature = "voice")]
            if packet.first() == Some(&agentengine_net::VOICE) {
                self.voice.as_mut().ok_or_else(malformed)?.reply(&self.pipe, &packet)?;
                continue;
            }
            if packet.first() == Some(&ROSTER) {
                self.roster(
                    &packet[1..],
                    log,
                    #[cfg(feature = "voice")]
                    session,
                )?;
            } else {
                self.client.control(session, &self.plan, &packet)?;
            }
        }
        for question in self.client.ground.out.drain(..) {
            self.pipe.control(question)?;
        }
        let previous = self.client.confirmed;
        for _ in 0..64 {
            let Some(packet) = self.pipe.read_datagram() else { break };
            packet_tick(&packet)?;
            self.client.receive(session, &self.plan, &packet)?;
        }
        if previous != self.client.confirmed {
            self.silence = Patience::default();
        }
        let delay = one_way(self.stats.rtt);
        let confirmed = session.tick.0;
        let wanted = confirmed + 1 + delay + u64::from(self.client.timing.lead());
        let behind = self.next + 8 < wanted;
        if behind && self.client.try_rebase(session, &self.plan, Tick(self.next - 1))? {
            self.next = wanted;
            self.resets += 1;
        }
        let adjust = behind || self.elapsed > 0 && self.elapsed.is_multiple_of(8);
        for _ in 0..samples(self.next, confirmed, wanted, adjust) {
            let bytes = self.client.input(session, &self.plan, Tick(self.next))?;
            self.pipe.datagram(bytes)?;
            self.next += 1;
        }
        self.elapsed += 1;
        let estimate = confirmed + delay;
        self.client.finish(session, &self.plan, Tick(estimate), delay)?;
        #[cfg(feature = "voice")]
        if let Some(voice) = &mut self.voice {
            voice.local.update(session);
            voice.preferences(&mut self.pipe)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn next(&self) -> u64 {
        self.next
    }
    pub fn request<T: Wire>(&mut self, value: T) -> Result<u64> {
        self.client.requests.send(&self.plan, self.client.grant, &value, |bytes| self.pipe.control(bytes))
    }
}

#[test]
fn repeated_updates_against_one_host_view_stop_at_the_last_permitted_target() {
    assert_eq!(samples(185, 177, 195, true), 2);
    assert_eq!(samples(191, 177, 195, false), 1);
    assert_eq!(samples(192, 177, 190, true), 0);
    // A one-second pause ends as the relay recovers. A stale RTT estimate
    // puts the next input at 250. Eight updates share the same host view.
    let mut next = 250;
    for _ in 0..8 {
        next += samples(next, 231, 250, false);
    }
    assert_eq!(next, 251);
    assert_eq!(samples(next, 232, 251, false), 1);
    assert_eq!(samples(247, 231, 235, false), 1);
    assert_eq!(samples(248, 231, 235, false), 0);
}

/// The host measures the way once, when somebody joins. The line can have been slow just then.
#[test]
fn a_guest_that_begins_too_far_ahead_waits_only_for_a_few_ticks_of_the_host() {
    let first = 100 + super::MAX_INPUT_OFFSET;
    let count = |confirmed| samples(first, confirmed, confirmed + 3, false);
    assert_eq!((100..).position(|confirmed| count(confirmed) > 0), Some(9));
}
