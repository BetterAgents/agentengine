//! Guest-side roster, preference transaction and effective grant. The first
//! install closes transport reception even before the first grant exists.
use super::{
    Chat, Guest, Multiplayer, PeerId, Pipe, Result, Session, malformed, permissions::Requests, profile::Profile,
};
use agentengine_net::peer::{VoiceEnd, VoiceRoster};

pub(in crate::net::live) struct Listening {
    pub(in crate::net::live) local: Chat,
    requests: Requests,
    custom: bool,
}

impl Listening {
    pub(super) fn new(id: PeerId, settings: &crate::Voice, profile: Result<Profile>, end: VoiceEnd) -> Self {
        Self {
            local: Chat::new(id, settings, profile, end),
            requests: Requests::default(),
            custom: settings.line.is_some(),
        }
    }

    pub(super) fn install<G: Multiplayer>(
        &mut self,
        pipe: &mut Pipe,
        roster: VoiceRoster,
        session: &Session<G>,
    ) -> Result {
        if self.local.roster == roster {
            return Ok(());
        }
        self.local.suspend();
        pipe.set_voice(&roster, self.local.id, 0)?;
        self.local.install(roster);
        self.local.update(session);
        self.preferences(pipe)
    }

    pub(super) fn preferences(&mut self, pipe: &mut Pipe) -> Result {
        let local = &mut self.local;
        let roster = local.roster;
        if roster.revision == 0 {
            return Ok(());
        }
        let listen = local.listen();
        let block = local.mix.blocked;
        let mut requests = self.requests;
        if let Some(ack) = requests.change(roster.revision, listen, block)? {
            local.restrict(listen, !block);
            pipe.set_voice(&roster, local.id, listen)?;
            pipe.control(ack)?;
            self.requests = requests;
        }
        Ok(())
    }

    pub(super) fn reply(&mut self, pipe: &Pipe, packet: &[u8]) -> Result {
        let local = &mut self.local;
        let Some((grant, audience)) = self.requests.reply(packet, local.id)? else { return Ok(()) };
        if self.custom != audience.is_some() {
            return Err(agentengine_core::Fault::new("the room uses a different voice transport")
                .fix("use the same voice transport on the host and all guests"));
        }
        let audience = audience.unwrap_or_default();
        for (i, &peer) in local.roster.peers.iter().enumerate() {
            if (peer == 0 || peer == local.id) && audience & (1 << i) != 0 {
                return Err(malformed());
            }
        }
        local.restrict(grant.allowed, audience);
        if pipe.apply_voice_grant(&grant)? {
            local.grant(grant.allowed, audience);
        } else {
            local.suspend();
        }
        Ok(())
    }
}

impl<G: Multiplayer> Guest<G> {
    pub(in crate::net::live) fn preferences(&mut self) -> Result {
        self.voice.as_mut().ok_or_else(malformed)?.preferences(&mut self.pipe)
    }
}
