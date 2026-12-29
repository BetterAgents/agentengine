//! The game decides the ceiling. The network task intersects it with
//! authenticated, confirmed membership before forwarding each datagram.
use super::{
    BTreeMap, Chat, HOST, Member, Multiplayer, PLAYERS, PeerId, Pipe, Result, Server, Session, malformed,
    permissions::Registration,
};
use crate::net::voice::Hearing;
use agentengine_net::peer::{Switch, VoiceRoster};

type Members = BTreeMap<PeerId, Member>;

pub(in crate::net::live) struct Hosting {
    switch: Switch,
    pub(in crate::net::live) local: Option<Chat>,
    pub(super) roster: VoiceRoster,
    custom: bool,
    ceiling: [u8; PLAYERS],
    dirty: bool,
}

impl Hosting {
    pub(in crate::net::live) fn new(switch: Switch, local: Option<Chat>, custom: bool) -> Self {
        let mut host =
            Self { switch, local, roster: VoiceRoster::default(), custom, ceiling: [0; PLAYERS], dirty: true };
        host.membership();
        host
    }

    pub(super) fn suspend(&mut self) {
        if let Some(local) = &mut self.local {
            local.suspend();
        }
        self.dirty = true;
    }

    pub(super) fn membership(&mut self) {
        let roster = self.switch.roster();
        if self.roster.revision != roster.revision {
            self.roster = roster;
            self.ceiling = [0; PLAYERS];
            if let Some(local) = &mut self.local {
                local.install(roster);
            }
        }
        self.dirty = true;
    }

    pub(super) fn bind(&mut self, pipe: &Pipe, id: PeerId) -> Result {
        self.switch.bind(pipe, id)?;
        self.suspend();
        self.membership();
        Ok(())
    }

    pub(super) fn confirm(&mut self, pipe: &Pipe, id: PeerId, registration: &mut Registration) -> Result {
        let Some(request) = registration.pending(&self.roster, id)? else { return Ok(()) };
        // A block of the playing host revokes local audio as well as the
        // reverse path. Flush it before confirm_voice purges the switch queue.
        if let Some(local) = &mut self.local
            && request.block & 1 != 0
        {
            let bit = 1 << self.roster.slot(id).ok_or_else(malformed)?;
            local.restrict(!bit, !bit);
        }
        if pipe.confirm_voice(request.revision, request.listen, request.block)? {
            registration.confirmed = request;
            self.dirty = true;
        }
        Ok(())
    }

    pub(super) fn update<G: Multiplayer>(
        &mut self,
        session: &Session<G>,
        active: &[PeerId],
        members: &mut Members,
    ) -> Result {
        if !self.roster.matches(active) {
            self.suspend();
            return Err(malformed());
        }
        // Recheck at 10 Hz, plus the first tick after any join, departure
        // or edit. Between decisions the network task needs no game ticks.
        if self.dirty || session.tick.0.is_multiple_of(u64::from(agentengine_core::Tick::RATE) / 10) {
            let mut next = [0; PLAYERS];
            for (i, &listener) in self.roster.peers.iter().enumerate() {
                if listener == 0 {
                    continue;
                }
                if listener == HOST {
                    if let Some(local) = &mut self.local {
                        local.update(session);
                        next[i] = local.listen();
                    }
                } else {
                    next[i] = Hearing::for_player(
                        &session.state.game,
                        &self.roster.peers,
                        listener,
                        session.settings.voice.range,
                        self.ceiling[i],
                    )
                    .mask();
                }
            }
            self.dirty |= self.ceiling != next;
            self.ceiling = next;
        }
        if self.dirty {
            self.route(members);
        }
        Ok(())
    }

    fn route(&mut self, members: &mut Members) {
        self.dirty = false;
        let mut rules = self.ceiling;
        let mut host = 0;
        if let Some(local) = &mut self.local {
            rules[0] = local.listen();
            for (i, &peer) in self.roster.peers.iter().enumerate().skip(1) {
                if local.mix.blocked & (1 << i) != 0 {
                    rules[i] &= !1;
                }
                if let Some(registration) = members.get(&peer).and_then(|m| m.voice.as_ref())
                    && registration.confirmed.revision == self.roster.revision
                    && registration.confirmed.block & 1 == 0
                {
                    host |= rules[0] & (1 << i);
                }
            }
            local.restrict(host, !local.mix.blocked);
        }
        for (i, mask) in rules.into_iter().enumerate() {
            self.switch.allow(i as u8, mask);
        }

        // Use the switch's actual masks, never the game's ceiling alone.
        // Custom transports also need the transpose for outbound delivery.
        let mut grants = [None; PLAYERS];
        let mut audience = [0u8; PLAYERS];
        for (i, &peer) in self.roster.peers.iter().enumerate().skip(1) {
            let Some(member) = members.get_mut(&peer) else { continue };
            let Some(registration) = &mut member.voice else { continue };
            match member.pipe.voice_grant() {
                Ok(grant) => grants[i] = Some(grant),
                Err(fault) => registration.fault = Some(fault),
            }
        }
        if self.custom {
            for (listener, grant) in grants.iter().enumerate() {
                let mask = if listener == 0 { host } else { grant.map_or(0, |g| g.allowed) };
                for (slot, send) in audience.iter_mut().enumerate() {
                    if mask & (1 << slot) != 0 {
                        *send |= 1 << listener;
                    }
                }
            }
        }
        if let Some(local) = &mut self.local {
            local.grant(host, audience[0]);
        }
        for (slot, grant) in grants.into_iter().enumerate() {
            let Some(grant) = grant else { continue };
            let Some(member) = members.get_mut(&grant.listener) else { continue };
            if let Some(registration) = &mut member.voice
                && let Err(fault) = registration.update(&mut member.pipe, grant, self.custom.then_some(audience[slot]))
            {
                // A full or broken guest stream affects only this member.
                registration.fault = Some(fault);
            }
        }
    }
}

impl<G: Multiplayer> Server<G> {
    #[cfg(all(test, not(feature = "packaged")))]
    pub(in crate::net::live) fn bind_occupied_pipe(&mut self, member: PeerId, pending: PeerId) -> Result {
        self.voice.as_mut().unwrap().bind(&self.members[&member].pipe, pending)
    }

    pub(in crate::net::live) fn preferences(&mut self) -> Result {
        let chat = self.voice.as_mut().ok_or_else(malformed)?;
        chat.route(&mut self.members);
        Ok(())
    }
}
