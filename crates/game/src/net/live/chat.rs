//! Local-only controls for one playing endpoint. Nothing here is replicated,
//! visited by reflection or owned by a session snapshot.
use super::super::voice::{Hearing, Mix, Output, Routes, Voices, duck};
use super::{
    Connection, Fault, Multiplayer, PLAYERS, PeerId, Result, Role, Session, absent, capture::Capture, media::Media,
    profile::Profile,
};
use agentengine_audio::Tap;
use agentengine_net::peer::{VoiceEnd, VoiceRoster};
use agentengine_platform::Input;
use agentengine_voice::{Cpal, How, State, Voice};
use std::sync::Arc;

type RouteSink = Arc<dyn Fn(Routes) -> Result + Send + Sync>;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

/// A playing listener's local voice controls and safe diagnostics.
pub struct Chat {
    pub(super) id: PeerId,
    pub(super) roster: VoiceRoster,
    pub(super) mix: Mix,
    hearing: Hearing,
    output: Output,
    gain: f32,
    duck_db: f32,
    talk_duck_db: f32,
    // None if its files could not be read. Voice is off then.
    profile: Option<Profile>,
    media: Arc<Media>,
    worker: Option<Voice>,
    capture: Capture,
    /// Somebody presses the talk key again at each step, so that speech goes on after this computer stood still.
    #[cfg(test)]
    holds: bool,
    sink: Option<RouteSink>,
    fault: Option<Fault>,
    range: f32,
    mic_axis: bool,
    audible: bool,
    current: Routes,
}

impl Chat {
    pub(super) fn new(id: PeerId, settings: &crate::Voice, profile: Result<Profile>, end: VoiceEnd) -> Self {
        let media = Arc::new(Media::new(end, settings.line.clone()));
        let output = Output::device();
        let (profile, unread) = match profile {
            Ok(profile) => (Some(profile), None),
            Err(fault) => (None, Some(fault)),
        };
        let start = if let Some(fault) = unread {
            Err(fault)
        } else if settings.line.is_some() != settings.on_routes.is_some() {
            Err(Fault::new("the custom voice transport and its routing callback must be installed together")
                .fix("use Voice::with_line with a RoomLine that enforces the host's routes"))
        } else {
            Voice::start(None, media.clone(), Box::new(output.clone()), None, How::default())
        };
        let (worker, fault) = match start {
            Ok(worker) => (Some(worker), None),
            Err(fault) => (None, Some(fault)),
        };
        Self {
            id,
            roster: VoiceRoster::default(),
            mix: Mix::default(),
            hearing: Hearing::default(),
            output,
            gain: if settings.gain.is_finite() { settings.gain.clamp(0., 2.) } else { 0. },
            duck_db: duck(settings.duck_db),
            talk_duck_db: duck(settings.talk_duck_db),
            profile,
            media,
            worker,
            capture: Capture::new(settings),
            #[cfg(test)]
            holds: false,
            sink: settings.on_routes.clone(),
            fault,
            range: settings.range,
            mic_axis: settings.mic_axis,
            audible: true,
            current: Routes::default(),
        }
    }

    /// Enumerate local input names on an explicit device-menu request.
    pub fn devices(&self) -> Result<Vec<String>> {
        Cpal::devices()
    }

    /// Permission for this room. A pending request cannot start input on its own.
    pub fn consent(&self) -> crate::voice::Consent {
        self.capture.consent
    }

    /// Input diagnostics and per-slot playout. Levels follow samples drained
    /// by the device after local gain. The decoder's delay excludes any
    /// extra hardware buffering. A cold stream can wait for the next
    /// callback and start partway into it. The first read that is wider than
    /// all before, or that does not meet the packets, can leave one short
    /// gap. After it reads of up to 128 ms are covered, whatever their size.
    /// Beyond the 200 ms PCM capacity a stalled output loses old speech and
    /// reports a playback fault until the slot clears. Packet loss counts
    /// are unaffected.
    pub fn state(&self) -> State {
        let mut state = self.worker.as_ref().map(Voice::state).unwrap_or_default();
        for (i, report) in state.speakers.iter_mut().enumerate() {
            if self.current.listen & (1 << i) == 0 {
                *report = Default::default();
            } else {
                let (level, overrun) = self.output.reading(i);
                report.level = level;
                if overrun && state.fault.is_none() {
                    let peer = self.roster.peers[i];
                    state.fault = Some(
                        Fault::new(format!("the voice output for player {peer} overflowed"))
                            .fix("choose a smaller output buffer or a faster audio device"),
                    );
                }
            }
        }
        if let Some(problem) = self.fault.as_ref().or(self.capture.fault.as_ref()) {
            state.fault = Some(problem.clone());
        }
        state
    }

    /// Resolve a full member number to the matching diagnostic slot.
    pub fn slot(&self, peer: PeerId) -> Option<u8> {
        self.roster.slot(peer)
    }

    /// This listener's explicit mute, independent of the slider and the game.
    pub fn muted(&self, peer: PeerId) -> bool {
        self.slot(peer).is_some_and(|slot| self.mix.muted & (1 << slot) != 0)
    }

    /// Whether this player was blocked in the local profile.
    pub fn blocked(&self, peer: PeerId) -> bool {
        self.slot(peer).is_some_and(|slot| self.mix.blocked & (1 << slot) != 0)
    }

    /// The slider setting for this occupant, with 1 for ordinary volume.
    pub fn volume(&self, peer: PeerId) -> Option<f32> {
        self.slot(peer).map(|slot| self.mix.volume[usize::from(slot)])
    }

    pub(crate) fn answer(&mut self, event: &Input) -> bool {
        self.worker.is_some() && self.capture.answer(event)
    }

    pub(crate) fn event(&mut self, event: &Input, used: bool) -> bool {
        self.worker.as_ref().is_some_and(|w| self.capture.event(w, event, used))
    }

    pub(crate) fn poll(&mut self, tap: impl FnOnce() -> Option<Tap>) {
        if let Some(worker) = &self.worker {
            worker.alive();
            self.capture.poll(worker, tap);
        }
    }

    pub(crate) fn notice(&self) -> Option<&'static str> {
        self.capture.notice()
    }

    pub(crate) fn presented(&mut self) {
        self.capture.presented();
    }

    pub(super) fn sample(&self, controls: &mut crate::Controls) {
        if let Some(worker) = &self.worker {
            worker.alive();
            #[cfg(test)]
            if self.holds {
                worker.talk(true);
            }
        }
        if self.mic_axis {
            let level = self.worker.as_ref().map_or(0., |worker| worker.state().level);
            controls.microphone(level);
        }
    }

    pub(super) fn update<G: Multiplayer>(&mut self, session: &Session<G>) {
        self.audible = session.preferences().volume > 0.;
        self.hearing =
            Hearing::for_player(&session.state.game, &self.roster.peers, self.id, self.range, self.hearing.mask());
    }

    pub(super) fn listen(&self) -> u8 {
        if self.worker.is_none() || self.gain == 0. || !self.audible {
            return 0;
        }
        self.mix.listen(&self.roster.peers, self.id) & self.hearing.mask()
    }

    pub(crate) fn voices(&self) -> Voices {
        let own = !self.capture.headset && self.talk_duck_db < 0.;
        let state = if own || self.duck_db < 0. { self.state() } else { State::default() };
        let peak = if self.duck_db < 0. { state.speakers.iter().map(|s| s.level).fold(0., f32::max) } else { 0. };
        Voices {
            output: self.output.clone(),
            peers: self.roster.peers,
            active: self.current.listen,
            hearing: self.hearing,
            gain: self.gain,
            duck_db: self.duck_db,
            peak,
            talk_db: if own && state.capture.talking { self.talk_duck_db } else { 0. },
        }
    }

    fn publish(&mut self, next: Routes) {
        if self.current == next || self.worker.is_none() {
            return;
        }
        // A send which started under the previous decision finishes before
        // the custom transport receives the new roster and audience.
        self.media.publish(Routes::default());
        if let Some(sink) = &self.sink
            && let Err(fault) = sink(next)
        {
            self.fault = Some(fault);
            self.current = Routes::default();
            let _ = sink(Routes::default());
            if let Some(worker) = self.worker.take() {
                self.capture.stop(&worker);
            }
            for i in 0..PLAYERS {
                self.output.remove(i);
            }
            return;
        }
        self.current = next;
        self.media.publish(next);
    }

    /// Narrow first. No caller may widen a route with this operation.
    pub(super) fn restrict(&mut self, listen: u8, audience: u8) {
        let old = self.current;
        for slot in 0..PLAYERS {
            if old.listen & !listen & (1 << slot) != 0 {
                self.media.close(slot as u8, self.roster.peers[slot]);
                if let Some(worker) = &self.worker {
                    worker.set(slot as u8, 0.);
                }
            }
        }
        self.publish(Routes { listen: old.listen & listen, audience: old.audience & audience, ..old });
    }

    pub(super) fn suspend(&mut self) {
        self.restrict(0, 0);
        self.publish(Routes::default());
    }

    /// First close the previous roster, then install the new one muted.
    /// For a guest the transport has already validated it with listen = 0.
    pub(super) fn install(&mut self, next: VoiceRoster) {
        for slot in 0..PLAYERS {
            let peer = next.peers[slot];
            if self.roster.peers[slot] != peer {
                if let Some(worker) = &self.worker {
                    worker.reset(slot as u8);
                }
                self.output.remove(slot);
                self.mix
                    .replace(slot, peer != 0 && self.profile.as_ref().is_some_and(|p| p.contains(&next.keys[slot])));
                if peer != 0 && peer != self.id {
                    self.media.close(slot as u8, peer);
                }
            }
        }
        self.roster = next;
    }

    /// Only after confirmation, and on the guest only after applying the
    /// current grant. A positive slider never widens a closed route.
    pub(super) fn grant(&mut self, allowed: u8, audience: u8) {
        let listen = allowed & self.listen();
        let audience = audience & !self.mix.blocked;
        self.restrict(listen, audience);
        let next = Routes {
            peers: self.roster.peers,
            local: self.roster.slot(self.id),
            revision: self.roster.revision,
            listen,
            audience,
        };
        let opening = listen & !self.current.listen;
        self.publish(next);
        if let Some(worker) = &self.worker {
            for (slot, &peer) in self.roster.peers.iter().enumerate() {
                if opening & (1 << slot) != 0 {
                    self.media.open(slot as u8, peer);
                    worker.set(slot as u8, self.mix.volume[slot]);
                }
            }
        }
    }

    fn edit(&mut self, peer: PeerId, change: Change) -> Result {
        let slot = self.slot(peer).filter(|_| peer != self.id).ok_or_else(|| absent(peer))?;
        let index = usize::from(slot);
        let bit = 1 << slot;
        match change {
            Change::Mute(on) => self.mix.muted = (self.mix.muted & !bit) | (u8::from(on) << slot),
            Change::Block(on) => self.mix.blocked = (self.mix.blocked & !bit) | (u8::from(on) << slot),
            Change::Volume(gain) => {
                if !(0. ..=2.).contains(&gain) {
                    return Err(Fault::new("invalid player voice volume").fix("choose a linear gain from 0 to 2"));
                }
                self.mix.volume[index] = gain;
                if self.current.listen & bit != 0
                    && gain > 0.
                    && let Some(worker) = &self.worker
                {
                    worker.set(slot, gain);
                }
            }
        }
        self.restrict(self.listen(), !self.mix.blocked);
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        self.suspend();
        if let Some(worker) = self.worker.take() {
            self.capture.stop(&worker);
            for slot in 0..PLAYERS {
                worker.reset(slot as u8);
                self.output.remove(slot);
            }
        }
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Copy)]
enum Change {
    Mute(bool),
    Block(bool),
    Volume(f32),
}

fn disabled() -> Fault {
    Fault::new("no playing voice endpoint in this room")
        .fix("enable settings.voice.on and join a voice room as a player")
}

impl<G: Multiplayer> Connection<G> {
    pub(super) fn stop_voice(&mut self) {
        if let Some(chat) = self.chat() {
            chat.stop();
        }
        if let Some(switch) = self.node.switch() {
            for i in 0..PLAYERS {
                switch.allow(i as u8, 0);
            }
        }
    }

    /// Voice diagnostics, or None in an ordinary room or on a dedicated host.
    pub fn voice(&self) -> Option<&Chat> {
        match &self.role {
            Role::Host(server) => server.voice.as_ref()?.local.as_ref(),
            Role::Guest(guest) => Some(&guest.voice.as_ref()?.local),
        }
    }

    pub(crate) fn chat(&mut self) -> Option<&mut Chat> {
        match &mut self.role {
            Role::Host(server) => server.voice.as_mut()?.local.as_mut(),
            Role::Guest(guest) => Some(&mut guest.voice.as_mut()?.local),
        }
    }

    /// Level of this player's audible speech, from 0 to 1. A packet's
    /// untrusted scheduling hint never lights the indicator.
    pub fn speaking(&self, peer: PeerId) -> f32 {
        let Some(chat) = self.voice() else { return 0. };
        let Some(slot) = chat.slot(peer) else { return 0. };
        chat.state().speakers[usize::from(slot)].level
    }

    /// Select a local device by name. `None` returns to the source in
    /// `settings.voice.from`, or to the system default without one. This
    /// stops capture and waits for a new physical press and consent.
    pub fn microphone(&mut self, name: Option<String>) -> Result {
        let chat = self.chat().ok_or_else(disabled)?;
        let worker = chat.worker.as_ref().ok_or_else(disabled)?;
        chat.capture.device(worker, name);
        Ok(())
    }

    /// Whether the player wears a headset. True removes no echo and leaves the music alone while this player talks.
    /// Each room begins with `settings.voice.headset`, so tell it in every tick of `Multiplayer::local`. It can change
    /// while the microphone is open, and speech that is being sent can click once then. Without voice it does nothing.
    pub fn headset(&mut self, on: bool) {
        let Some(chat) = self.chat() else { return };
        if std::mem::replace(&mut chat.capture.headset, on) != on
            && let Some(worker) = &chat.worker
        {
            worker.headset(on);
        }
    }

    /// Immediately silence one player. The host also stops forwarding them to us.
    pub fn mute(&mut self, peer: PeerId, on: bool) -> Result {
        self.edit(peer, Change::Mute(on))
    }

    /// Per-player gain in 0..=2. Zero closes reception just like mute.
    pub fn volume(&mut self, peer: PeerId, gain: f32) -> Result {
        self.edit(peer, Change::Volume(gain))
    }

    /// Close both directions and remember the authenticated identity in this
    /// game's local profile. Guests trust the host to identify other guests.
    pub fn block(&mut self, peer: PeerId, on: bool) -> Result {
        self.edit(peer, Change::Block(on))
    }

    fn edit(&mut self, peer: PeerId, change: Change) -> Result {
        let chat = self.chat().ok_or_else(disabled)?;
        // Never restore a persistent block's routes if saving the unblock
        // failed. A new block takes effect immediately even on a full disk.
        let key = if let Change::Block(on) = change {
            let slot = chat.slot(peer).filter(|_| peer != chat.id).ok_or_else(|| absent(peer))?;
            let key = chat.roster.keys[usize::from(slot)];
            if !on {
                chat.profile.as_mut().ok_or_else(disabled)?.block(&key, false)?;
            }
            Some(key)
        } else {
            None
        };
        chat.edit(peer, change)?;
        let applied = match &mut self.role {
            Role::Host(server) => server.preferences(),
            Role::Guest(guest) => guest.preferences(),
        };
        if let (Change::Block(true), Some(key)) = (change, key) {
            let chat = self.chat().ok_or_else(disabled)?;
            chat.profile.as_mut().ok_or_else(disabled)?.block(&key, true)?;
        }
        applied
    }
}
