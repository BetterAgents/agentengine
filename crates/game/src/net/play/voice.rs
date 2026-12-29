//! A synthetic room has its own links and advances by 100 worker blocks per
//! second. No wall clock, socket, operating system prompt or device factory.
//! Only explicitly injected sources are stepped. No audio enters a trace.
use super::{Conditions, Fault, Link, Multiplayer, NetPlay, PLAYERS, PeerId, Result, Tick, absent};
use crate::net::voice::{Hearing, Mix, Output, Voices, pack, unpack};
use crate::sound::{Ear, Speaker};
use agentengine_audio::Mixer;
use agentengine_voice::{Ear as VoiceEar, FRAME, How, Line, Listener, Mic, Packet, Talker};
use agentengine_world::Entity;
use std::{collections::VecDeque, sync::Mutex};

const READ: usize = FRAME / 2;
const WINDOW: usize = 20;

/// Safe diagnostics over the last 200 ms of a simulated voice route.
/// Only a nonzero decoded level after local gain means somebody was audible.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeardVoice {
    /// Time observed in the current window, in milliseconds.
    pub ms: u32,
    /// Packets forwarded by the host before the simulated downlink.
    pub forwarded: u32,
    /// Packets delivered to this listener's decoder.
    pub packets: u32,
    /// Peak of decoded speech after this player's volume and spatial gain.
    pub level: f32,
    /// The most recent audible path was checked and unobstructed.
    pub direct: bool,
    /// Openings along the most recent audible path, in the listener's world.
    pub via: [Option<Entity>; 4],
}

#[derive(Default)]
struct Queue {
    packets: Mutex<VecDeque<Packet>>,
    loss: f32,
}

impl Line for Queue {
    fn send(&self, packet: &Packet) -> bool {
        let mut queue = self.packets.lock().unwrap();
        if queue.len() >= 32 {
            return false;
        }
        queue.push_back(packet.clone());
        true
    }

    fn next(&self) -> Option<Packet> {
        self.packets.lock().unwrap().pop_front()
    }

    fn loss(&self) -> f32 {
        self.loss
    }
}

/// One scalar per 10 ms read for each decoder. A single packet can
/// contribute to several reads, and a read can span two stretched packets.
/// Never infer an individual's level from the sum of the mixer channels.
struct Meter {
    output: Output,
    peaks: [[f32; WINDOW]; PLAYERS],
    last: [f32; PLAYERS],
}

impl VoiceEar for Meter {
    fn waiting(&self, speaker: u8) -> usize {
        self.output.waiting(speaker)
    }
    fn read_bound(&self, _: u8) -> usize {
        READ
    }
    fn clear(&mut self, speaker: u8) {
        self.output.clear(speaker);
        self.peaks[usize::from(speaker)].fill(0.);
        self.last[usize::from(speaker)] = 0.;
    }
    fn push(&mut self, speaker: u8, mono: &[f32]) {
        self.output.push(speaker, mono);
        let start = self.waiting(speaker).checked_sub(mono.len());
        let peaks = &mut self.peaks[usize::from(speaker)];
        // This sink has no asynchronous consumer. A restart or overrun
        // leaves only the latest push, and drops any old measurements.
        if start.unwrap_or(0) == 0 {
            peaks.fill(0.);
        }
        let Some(start) = start else { return };
        for (n, sample) in mono.iter().enumerate() {
            let block = (start + n) / READ;
            if let Some(peak) = peaks.get_mut(block) {
                *peak = peak.max(sample.abs());
            }
        }
    }
}

impl Meter {
    fn mix(&mut self, mixer: &mut Mixer) {
        let queued: [usize; PLAYERS] = std::array::from_fn(|i| self.waiting(i as u8));
        mixer.mix(&mut [[0.; 2]; READ]);
        for (slot, count) in queued.into_iter().enumerate() {
            self.last[slot] = 0.;
            if self.waiting(slot as u8) < count {
                let peaks = &mut self.peaks[slot];
                let peak = peaks[0] * self.output.gain(slot);
                if peak > 1e-6 {
                    self.last[slot] = peak.min(1.);
                }
                peaks.rotate_left(1);
                peaks[WINDOW - 1] = 0.;
            }
        }
    }
}

struct Player {
    mic: Option<Talker>,
    held: bool,
    up: Link,
    down: Link,
    speaker: Speaker,
    mixer: Mixer,
    listener: Listener,
    meter: Meter,
    mix: Mix,
    active: u8,
    since: [u64; PLAYERS],
    history: [VecDeque<HeardVoice>; PLAYERS],
}

impl Player {
    fn new(seed: u64, up: Conditions, down: Conditions) -> Result<Self> {
        let (speaker, mixer) = Speaker::offline();
        Ok(Self {
            mic: None,
            held: false,
            up: Link::new(seed, up)?,
            down: Link::new(seed ^ 1, down)?,
            speaker,
            mixer,
            listener: Listener::new(),
            meter: Meter { output: Output::new(READ), peaks: [[0.; WINDOW]; PLAYERS], last: [0.; PLAYERS] },
            mix: Mix::default(),
            active: 0,
            since: [0; PLAYERS],
            history: Default::default(),
        })
    }

    fn close(&mut self, slot: usize) {
        self.active &= !(1 << slot);
        self.listener.reset(slot as u8);
        self.meter.clear(slot as u8);
        self.history[slot].clear();
    }

    fn route(&mut self, active: u8, step: u64) {
        for i in 0..PLAYERS {
            let bit = 1 << i;
            if active & bit == 0 {
                if self.active & bit != 0 {
                    self.close(i);
                }
            } else {
                if self.active & bit == 0 {
                    self.since[i] = step;
                }
                self.listener.set(i as u8, self.mix.volume[i]);
            }
        }
        self.active = active;
    }

    fn recent(&self, slot: usize) -> HeardVoice {
        let mut report = HeardVoice::default();
        for step in &self.history[slot] {
            report.ms += step.ms;
            report.packets += step.packets;
            report.forwarded += step.forwarded;
            report.level = report.level.max(step.level);
            if step.level > 0. {
                report.direct = step.direct;
                report.via = step.via;
            }
        }
        report
    }

    fn receive(&mut self, now: Tick, sent: [u32; PLAYERS]) -> Result {
        let queue = Queue::default();
        let mut packets = [0u32; PLAYERS];
        while let Some(bytes) = self.down.receive(now) {
            let Some((step, packet)) = decode(&bytes) else { continue };
            let i = usize::from(packet.speaker);
            if self.active & (1 << i) != 0 && step >= self.since[i] && queue.send(&packet) {
                packets[i] += 1;
            }
        }
        self.listener.step(&queue, &mut self.meter);
        if let Some(fault) = self.listener.fault() {
            return Err(fault.clone());
        }
        self.meter.mix(&mut self.mixer);
        for (slot, history) in self.history.iter_mut().enumerate() {
            let level = if self.active & (1 << slot) != 0 { self.meter.last[slot] } else { 0. };
            let (direct, via) = self.meter.output.route(slot);
            if history.len() == WINDOW {
                history.pop_front();
            }
            history.push_back(HeardVoice { ms: 10, forwarded: sent[slot], packets: packets[slot], level, direct, via });
        }
        Ok(())
    }
}

// The send step is simulator metadata only. It rejects stale in-flight
// packets across a close and immediate re-open, including a reused slot.
fn decode(bytes: &[u8]) -> Option<(u64, Packet)> {
    let (time, payload) = bytes.split_at_checked(8)?;
    Some((u64::from_le_bytes(time.try_into().ok()?), unpack(payload)?))
}

#[derive(Default)]
pub(super) struct Room {
    peers: [PeerId; PLAYERS],
    players: [Option<Box<Player>>; PLAYERS],
    remainder: u32,
    step: u64,
    levels: [[Option<u64>; 16]; PLAYERS],
}

impl Room {
    fn slot(&self, peer: PeerId) -> Result<usize> {
        self.peers.iter().position(|&id| id != 0 && id == peer).ok_or_else(|| absent(peer))
    }

    fn player(&mut self, peer: PeerId) -> Result<&mut Player> {
        let slot = self.slot(peer)?;
        self.players[slot].as_deref_mut().ok_or_else(|| absent(peer))
    }

    pub(super) fn leave(&mut self, peer: PeerId) {
        if let Ok(slot) = self.slot(peer) {
            self.players[slot] = None;
            self.peers[slot] = 0;
            self.levels[slot] = [None; 16];
            for player in self.players.iter_mut().flatten() {
                player.close(slot);
                player.mix.replace(slot, false);
            }
        }
    }

    fn sync<G: Multiplayer>(&mut self, game: &NetPlay<G>) -> Result {
        let seed = game.host.host.session.seed;
        for peer in game.peers() {
            let (up, down) = game
                .guests
                .get(&peer)
                .map(|guest| (guest.up.conditions(), guest.down.conditions()))
                .unwrap_or_default();
            if let Ok(player) = self.player(peer) {
                player.up.set(up)?;
                player.down.set(down)?;
            } else {
                let slot = self.peers.iter().position(|&id| id == 0).ok_or_else(|| absent(peer))?;
                self.peers[slot] = peer;
                let stream = seed ^ 0x564f_4943_4500_0000 ^ (u64::from(peer) << 1);
                self.players[slot] = Some(Box::new(Player::new(stream, up, down)?));
            }
        }
        Ok(())
    }

    fn prepare<G: Multiplayer>(&mut self, game: &NetPlay<G>) -> Result {
        let host = &game.host.host.session;
        let blocks = self.players.each_ref().map(|p| p.as_ref().map_or(0, |p| p.mix.blocked));
        for (i, seat) in self.players.iter_mut().enumerate() {
            let Some(player) = seat else { continue };
            let id = self.peers[i];
            let local = &game.peer(id)?.host.session;
            let settings = &local.settings.voice;
            player.held = !settings.talk.is_empty() && local.controls.held(settings.talk);
            let hearing = Hearing::for_player(&local.state.game, &self.peers, id, settings.range);
            let host_mask = Hearing::for_player(&host.state.game, &self.peers, id, host.settings.voice.range).mask();
            let wanted = local.preferences();
            let mut active = player.mix.listen(&self.peers, id) & hearing.mask() & host_mask;
            for (j, blocked) in blocks.iter().enumerate() {
                if blocked & (1 << i) != 0 {
                    active &= !(1 << j);
                }
            }
            let gain = if settings.gain.is_finite() { settings.gain.clamp(0., 2.) } else { 0. };
            if gain == 0. || wanted.volume <= 0. {
                active = 0;
            }
            player.route(active, self.step);
            player.speaker.voices(Some(Voices {
                output: player.meter.output.clone(),
                peers: self.peers,
                active,
                hearing,
                gain,
                duck_db: if settings.duck_db.is_finite() { settings.duck_db.clamp(-90., 0.) } else { 0. },
                peak: player.meter.last.into_iter().fold(0., f32::max),
            }));
            local.heard_from(Ear::Nowhere, |around| player.speaker.hear_players(around, &wanted));
        }
        Ok(())
    }

    pub(super) fn tick<G: Multiplayer>(&mut self, game: &mut NetPlay<G>, now: Tick) -> Result {
        self.sync(game)?;
        self.prepare(game)?;
        self.remainder += 100;
        while self.remainder >= Tick::RATE {
            self.remainder -= Tick::RATE;
            self.block(now)?;
            self.step += 1;
        }
        for (i, seat) in self.players.iter().enumerate() {
            if let Some(mic) = seat.as_ref().and_then(|p| p.mic.as_ref()) {
                let session = &mut game.player(self.peers[i])?.host.session;
                if session.settings.voice.mic_axis {
                    session.controls.microphone(mic.state().level);
                }
            }
        }
        Ok(())
    }

    fn block(&mut self, now: Tick) -> Result {
        let mut arrivals = Vec::new();
        for (i, seat) in self.players.iter_mut().enumerate() {
            let Some(player) = seat else { continue };
            if let Some(mic) = &mut player.mic {
                let tx = Queue { loss: player.up.conditions().loss, ..Default::default() };
                mic.step(player.held, &tx)?;
                while let Some(packet) = tx.next() {
                    if let Some(payload) = pack(&packet, i as u8) {
                        let mut bytes = self.step.to_le_bytes().to_vec();
                        bytes.extend_from_slice(&payload);
                        player.up.send(now, bytes)?;
                    }
                }
            }
            while let Some(bytes) = player.up.receive(now) {
                if let Some((step, packet)) = decode(&bytes)
                    && usize::from(packet.speaker) == i
                {
                    // Match the live switch's trailing 200 ms ranking.
                    // An ineligible speaker never consumes a listener's seat.
                    self.levels[i][usize::from(packet.level)] = Some(self.step);
                    let recent = |slot: usize| {
                        self.levels[slot].iter().rposition(|stamp| stamp.is_some_and(|t| self.step - t < WINDOW as u64))
                    };
                    let current = recent(i);
                    let mut louder = 0u8;
                    for other in 0..PLAYERS {
                        let level = recent(other);
                        if level > current || (level == current && other < i) {
                            louder |= 1 << other;
                        }
                    }
                    arrivals.push((step, i, louder, bytes));
                }
            }
        }
        for player in self.players.iter_mut().flatten() {
            let mut forwarded = [0u32; PLAYERS];
            for (step, slot, louder, bytes) in &arrivals {
                if player.active & (1 << slot) != 0
                    && *step >= player.since[*slot]
                    && (player.active & louder).count_ones() < 4
                {
                    player.down.send(now, bytes.clone())?;
                    forwarded[*slot] += 1;
                }
            }
            player.receive(now, forwarded)?;
        }
        Ok(())
    }
}

fn disabled() -> Fault {
    Fault::new("this test room has no voice source")
        .fix("enable settings.voice.on, inject a generated source with speak and advance the room")
}

impl<G: Multiplayer> NetPlay<G> {
    fn chat(&mut self) -> Result<&mut Room> {
        if !self.host.host.session.settings.voice.on {
            return Err(disabled());
        }
        let mut room = self.voice.take().unwrap_or_default();
        room.sync(self)?;
        self.voice = Some(room);
        self.voice.as_deref_mut().ok_or_else(disabled)
    }

    /// Inject a test source. This never invokes the game's microphone
    /// factory or presses the talk key. Use hold and release separately.
    pub fn speak(&mut self, peer: PeerId, source: Box<dyn Mic>) -> Result<&mut Self> {
        let settings = &self.peer(peer)?.host.session.settings.voice;
        if settings.talk.is_empty() {
            return Err(
                Fault::new(format!("player {peer} is listen-only")).fix("set voice.talk to the key the test will hold")
            );
        }
        let talker = Talker::new(source, None, How { open: settings.open })?;
        let room = self.chat()?;
        let slot = room.slot(peer)?;
        room.levels[slot] = [None; 16];
        for player in room.players.iter_mut().flatten() {
            player.close(slot);
        }
        room.player(peer)?.mic = Some(talker);
        Ok(self)
    }

    /// Recent decoded level and packet counts, including host refusal.
    pub fn heard(&self, listener: PeerId, speaker: PeerId) -> Result<HeardVoice> {
        self.peer(listener)?;
        self.peer(speaker)?;
        let room = self.voice.as_deref().ok_or_else(disabled)?;
        let slot = room.slot(speaker)?;
        let player = room.players[room.slot(listener)?].as_ref().ok_or_else(|| absent(listener))?;
        let heard = player.recent(slot);
        if heard.ms == 0 {
            return Err(Fault::new(format!("no voice time observed for player {listener} at tick {}", self.tick().0))
                .fix("advance the room after installing a source or changing the route"));
        }
        Ok(heard)
    }

    /// True only for fresh, audible, decoded speech from this player.
    pub fn hears(&self, listener: PeerId, speaker: PeerId) -> Result<bool> {
        Ok(self.heard(listener, speaker)?.level > 0.)
    }

    /// Silence one direction in a test room.
    pub fn mute(&mut self, listener: PeerId, speaker: PeerId, on: bool) -> Result<&mut Self> {
        let room = self.chat()?;
        let i = room.slot(speaker)?;
        let player = room.player(listener)?;
        player.mix.muted = (player.mix.muted & !(1 << i)) | (u8::from(on) << i);
        if on {
            player.close(i);
        }
        Ok(self)
    }

    /// Test a reciprocal block. In-memory players have no persistent identity.
    pub fn block(&mut self, listener: PeerId, speaker: PeerId, on: bool) -> Result<&mut Self> {
        let room = self.chat()?;
        let i = room.slot(speaker)?;
        let j = room.slot(listener)?;
        let player = room.player(listener)?;
        player.mix.blocked = (player.mix.blocked & !(1 << i)) | (u8::from(on) << i);
        if on {
            player.close(i);
            room.player(speaker)?.close(j);
        }
        Ok(self)
    }

    /// Per-player gain in an in-memory room. Zero closes that route.
    pub fn volume(&mut self, listener: PeerId, speaker: PeerId, gain: f32) -> Result<&mut Self> {
        if !(0. ..=2.).contains(&gain) {
            return Err(Fault::new("invalid player voice volume").fix("choose a linear gain from 0 to 2"));
        }
        let room = self.chat()?;
        let i = room.slot(speaker)?;
        let player = room.player(listener)?;
        player.mix.volume[i] = gain;
        if gain == 0. {
            player.close(i);
        }
        Ok(self)
    }
}
