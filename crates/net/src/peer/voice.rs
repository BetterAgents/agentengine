//! A host rewrites the sender on ingress. A roster, a listener's acknowledgement and
//! the game's permission are all required before a packet goes to that listener.
use super::{Chat, Identity, Invitation, Node, Pipe, Route, RouteStats};
use crate::{DATAGRAM, HOST, PLAYERS, PeerId, VOICE};
use agentengine_core::{Fault, Result};
use iroh::{SecretKey, endpoint::Connection};
use std::collections::VecDeque;
use std::pin::pin;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering},
};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

const HEADER: usize = 6;
const EXTENDED: u8 = 0x80;
const QUEUE: usize = 32;
const SECOND: Duration = Duration::from_secs(1);

type Key = [u8; 32];

fn key(game: &Key, seed: Option<Key>) -> Result<SecretKey> {
    // Never advertise the same profile identifier across games.
    let bytes = match seed {
        Some(seed) => *blake3::keyed_hash(&seed, game).as_bytes(),
        None => {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| super::problem("cannot create a temporary voice identity"))?;
            bytes
        }
    };
    Ok(SecretKey::from_bytes(&bytes))
}

impl Node {
    /// Host a voice room. Supply a private, random seed for one game profile to keep
    /// blocks across sessions, or None for a temporary key. A dedicated host passes false.
    pub fn listen_voice(route: Route, identity: Identity, seed: Option<Key>, playing: bool) -> Result<Self> {
        let secret = key(&identity.game, seed)?;
        let switch = Switch::default();
        if playing {
            let mut state = switch.state();
            state.roster.peers[0] = HOST;
            state.roster.keys[0] = *secret.public().as_bytes();
            state.changed();
        }
        Self::open(route, identity, None, Chat::Host(switch), |b| b.secret_key(secret))
    }

    /// Join a voice room, even if only listening. See [Node::listen_voice] for the profile seed.
    pub fn join_voice(route: Route, identity: Identity, invite: &Invitation, seed: Option<Key>) -> Result<Self> {
        let secret = key(&identity.game, seed)?;
        let chat = Chat::Guest(*secret.public().as_bytes());
        Self::open(route, identity, Some(invite), chat, |b| b.secret_key(secret))
    }

    /// The switch shared by the authenticated pipes of a voice host.
    pub fn switch(&self) -> Option<Switch> {
        self.switch.clone()
    }
}

crate::message! {
    /// Append to the reliable roster of a voice room. Each occupied slot names one live
    /// membership. Guests learn other guests' public keys through the host.
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    pub struct VoiceRoster {
        /// Acknowledge this revision before relaying. It changes on each join and leave.
        revision: u64,
        /// Stable slots for the active players. Zero means vacant. Only the host can take slot 0.
        peers: [PeerId; PLAYERS],
        /// A bit stays set once a slot has lost its first occupant.
        reused: u8,
        /// Authenticated public endpoint keys in slot order. Vacant entries are zero.
        keys: [[u8; 32]; PLAYERS],
    }
}

crate::message! {
    /// The host's reliable response for one listener on the current roster.
    /// Only authorized routes disclose a cutoff. A grant carries no speech.
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    pub struct VoiceGrant {
        /// Identifies the occupants of the speaker slots.
        revision: u64,
        /// The admitted player on the receiving pipe.
        listener: PeerId,
        /// Confirmed routes before the instantaneous loudest-four selection.
        allowed: u8,
        /// Last number excluded on each open route, including packets in flight.
        through: [Option<u16>; PLAYERS],
        /// Milliseconds until each number becomes ambiguous, zero for an absent number.
        remaining_ms: [u32; PLAYERS],
    }
}

impl VoiceGrant {
    fn record(&mut self, slot: usize, cutoff: &Cutoff, now: Instant) {
        if self.allowed & (1 << slot) != 0
            && let Some((number, end)) = cutoff.through
            && end > now
        {
            self.through[slot] = Some(number);
            // Round up so a partial millisecond cannot reopen an excluded packet.
            self.remaining_ms[slot] = (end - now).as_nanos().div_ceil(1_000_000) as u32;
        }
    }

    fn boundary(&self, slot: usize, now: Instant) -> Result<Option<(u16, Instant)>> {
        let remaining = Duration::from_millis(self.remaining_ms[slot].into());
        match self.through[slot] {
            Some(n) if !remaining.is_zero() && remaining <= Cutoff::HALF_TURN => Ok(Some((n, now + remaining))),
            None if remaining.is_zero() => Ok(None),
            _ => Err(membership()),
        }
    }
}

impl VoiceRoster {
    /// Find a player's slot without narrowing its membership number.
    pub fn slot(&self, id: PeerId) -> Option<u8> {
        self.peers.iter().position(|&peer| peer != 0 && peer == id).map(|i| i as u8)
    }

    /// Check that the slots name exactly the players in the game's active roster.
    pub fn matches(&self, players: &[PeerId]) -> bool {
        players.len() == self.peers.iter().filter(|&&id| id != 0).count()
            && players.iter().enumerate().all(|(i, id)| !players[..i].contains(id) && self.slot(*id).is_some())
    }

    fn accepts(&self, next: &Self) -> bool {
        if next.revision == 0
            || next.revision < self.revision
            || next.reused & 1 != 0
            || self.reused & !next.reused != 0
        {
            return false;
        }
        if next.revision == self.revision {
            return self == next;
        }
        for (i, &id) in next.peers.iter().enumerate() {
            let previous = self.peers[i];
            if previous != 0 && previous != id && next.reused & (1 << i) == 0 {
                return false;
            }
            if id == 0 {
                if next.keys[i] != [0; 32] {
                    return false;
                }
            } else if (i == 0) != (id == HOST)
                || next.peers[..i].contains(&id)
                || next.keys[i] == [0; 32]
                || next.keys[..i].contains(&next.keys[i])
                || self.slot(id).is_some_and(|old| usize::from(old) != i || self.keys[i] != next.keys[i])
            {
                return false;
            }
        }
        true
    }

    // Only host-to-guest packets from a reused slot carry the occupant, after the header.
    fn relay(&self, slot: usize, packet: &[u8]) -> Vec<u8> {
        let extended = self.reused & (1 << slot) != 0;
        let mut bytes = Vec::with_capacity(packet.len() + 4 * usize::from(extended));
        bytes.extend(&packet[..HEADER]);
        bytes[2] = slot as u8;
        if extended {
            bytes[2] |= EXTENDED;
            bytes.extend(self.peers[slot].to_le_bytes());
        }
        bytes.extend(&packet[HEADER..]);
        bytes
    }
}

fn valid(packet: &[u8], header: usize) -> bool {
    packet.len() > header && packet.len() <= header + 250 && packet.starts_with(&[1, VOICE]) && packet[3] & 0x70 == 0
}

fn number(packet: &[u8]) -> u16 {
    u16::from_le_bytes([packet[4], packet[5]])
}

fn newer(number: u16, than: u16) -> bool {
    (1..1 << 15).contains(&number.wrapping_sub(than))
}

// Register each validated arrival before trying the routing or playout lock.
// Pressure may lose the frame but cannot make a second copy new. A gap in the
// last 64 numbers can still fill. Keep the deadline with the number so a grant
// can retire earlier receipts without giving them another half turn.
#[derive(Default)]
struct Received {
    occupant: PeerId,
    latest: Option<(u16, Instant)>,
    seen: u64,
}
impl Received {
    fn fresh(&mut self, occupant: PeerId, number: u16, now: Instant) -> bool {
        if let Some((last, end)) = self.latest
            && self.occupant == occupant
            && now < end
        {
            if !newer(number, last) {
                let Some(bit) = 1_u64.checked_shl(u32::from(last.wrapping_sub(number))) else { return false };
                let seen = self.seen & bit != 0;
                self.seen |= bit;
                return !seen;
            }
            self.seen = self.seen.checked_shl(u32::from(number.wrapping_sub(last))).unwrap_or(0);
        } else {
            self.occupant = occupant;
            self.seen = 0;
        }
        self.seen |= 1;
        self.latest = Some((number, now + Cutoff::HALF_TURN));
        true
    }

    fn exclude(&mut self, n: u16, end: Instant, now: Instant) {
        if self.latest.is_none_or(|last| Cutoff::advances(last, n, end, now)) {
            self.latest = Some((n, end));
            self.seen = u64::MAX;
        }
    }
}

// Only sequence numbers and local expiry times survive a mute. The sender's
// 16-bit counter advances every 20 ms, including silence.
#[derive(Clone, Copy, Default)]
struct Cutoff {
    through: Option<(u16, Instant)>,
    latest: Option<(u16, Instant)>,
}
impl Cutoff {
    const HALF_TURN: Duration = Duration::from_millis(20 * (1 << 15));

    fn revoke(&mut self) {
        // A later reorder can evict the highest number from the audio queue.
        self.through = self.latest;
    }

    // A reliable grant can arrive behind newer speech. Advance only to the
    // supplied boundary, preserving valid gaps after it on unaffected routes.
    fn include(&mut self, n: u16, at: Instant) {
        self.include_until(n, at + Self::HALF_TURN, at);
    }

    // A previous turn of the counter cannot supersede a new boundary. For
    // the same number use the earlier deadline, even if a copy arrived late.
    fn advances((last, time): (u16, Instant), n: u16, end: Instant, now: Instant) -> bool {
        if time <= now {
            return true;
        }
        if time.saturating_duration_since(end) >= Self::HALF_TURN {
            return false;
        }
        if n == last {
            return end <= time;
        }
        // The two deadlines are a half turn after their respective frames.
        // A grant arriving after a long gap can be just over a half turn
        // ahead of a delayed receipt that is still live. Centre the wrap
        // comparison on the elapsed frames, preserving newer local speech
        // when the grant itself is late.
        let distance = Duration::from_millis(u64::from(n.wrapping_sub(last)) * 20);
        distance < Self::HALF_TURN + end.saturating_duration_since(time)
    }

    fn include_until(&mut self, n: u16, end: Instant, now: Instant) {
        if end <= now {
            return;
        }
        let advances = |last| Self::advances(last, n, end, now);
        if self.through.is_none_or(advances) {
            self.through = Some((n, end));
        }
        if self.latest.is_none_or(advances) {
            self.latest = Some((n, end));
        }
    }

    fn admit(&mut self, number: u16, now: Instant, muted: bool) -> bool {
        if let Some((through, end)) = self.through {
            if now >= end {
                // After a long silence, the old number is ambiguous.
                self.through = None;
            } else if !newer(number, through) {
                // A faster sender can cross half a turn first. As in playout,
                // require forward progress within the five-second jump limit.
                if !self.latest.is_some_and(|(last, _)| (1..=250).contains(&number.wrapping_sub(last))) {
                    return false;
                }
                self.through = None;
            }
        }
        if self.latest.is_none_or(|(last, end)| now >= end || newer(number, last)) {
            self.latest = Some((number, now + Self::HALF_TURN));
        }
        if muted {
            self.revoke();
        }
        !muted
    }
}

#[derive(Default)]
struct Inbox {
    speakers: [VecDeque<Vec<u8>>; PLAYERS],
    cursor: usize,
    // Local playout is independent of the game's ceiling and the wire masks.
    muted: u8,
    cutoffs: [Cutoff; PLAYERS],
}
impl Inbox {
    // The caller has validated the wire header and authenticated the occupant.
    // While muted, observe even packets in flight during a routing change.
    fn admit(&mut self, slot: usize, packet: &[u8], now: Instant, allowed: bool) -> bool {
        let muted = self.muted & (1 << slot) != 0;
        self.cutoffs[slot].admit(number(packet), now, muted || !allowed)
    }
    fn forget(&mut self, slot: usize) {
        self.muted &= !(1 << slot);
        self.cutoffs[slot] = Cutoff::default();
        self.speakers[slot].clear();
    }
    fn push(&mut self, packet: Vec<u8>) -> bool {
        let queue = &mut self.speakers[usize::from(packet[2])];
        let full = queue.len() == QUEUE;
        if full {
            queue.pop_front();
        }
        queue.push_back(packet);
        full
    }
    fn next(&mut self) -> Option<Vec<u8>> {
        for _ in 0..PLAYERS {
            let slot = self.cursor;
            self.cursor = (slot + 1) % PLAYERS;
            if let Some(packet) = self.speakers[slot].pop_front() {
                return Some(packet);
            }
        }
        None
    }
    fn clear(&mut self, slot: u8) {
        if let Some(queue) = self.speakers.get_mut(usize::from(slot)) {
            queue.clear();
        }
    }
    fn detach(&mut self, slot: usize, occupant: PeerId, change: Option<(PeerId, bool)>) -> VecDeque<Vec<u8>> {
        if let Some((expected, muted)) = change {
            if occupant == 0 || expected != occupant {
                return VecDeque::new();
            }
            if !muted {
                self.muted &= !(1 << slot);
                return VecDeque::new();
            }
            self.muted |= 1 << slot;
            self.cutoffs[slot].revoke();
        }
        std::mem::take(&mut self.speakers[slot])
    }
}

// One rolling second per authenticated guest. Keep time injectable for burst and mute tests.
#[derive(Default)]
pub(super) struct Rate {
    received: Received,
    sent: VecDeque<Instant>,
    excess: Option<(Instant, Instant)>,
    muted: Option<Instant>,
}
impl Rate {
    fn admit(&mut self, now: Instant) -> bool {
        if self.muted.is_some_and(|end| now < end) {
            return false;
        }
        if let Some((start, last)) = self.excess {
            if now.duration_since(last) > SECOND {
                self.excess = None;
            } else if now.duration_since(start) >= 10 * SECOND {
                self.muted = Some(now + 60 * SECOND);
                self.excess = None;
                return false;
            }
        }
        while self.sent.front().is_some_and(|&then| now.duration_since(then) >= SECOND) {
            self.sent.pop_front();
        }
        if self.sent.len() < 60 {
            self.sent.push_back(now);
            return true;
        }
        self.excess.get_or_insert((now, now)).1 = now;
        false
    }
}

fn space_for_voice(
    limit: Option<usize>,
    capacity: usize,
    free: usize,
    size: usize,
    queued: u64,
    descriptor: usize,
) -> bool {
    let max = limit.unwrap_or(0).min(DATAGRAM);
    // A host can send one snapshot, one checkpoint and eight samples together.
    // In a voice room keep the entire original game budget as well.
    let batch = 10 * (max + descriptor);
    let reserve = if capacity > super::GAME_SEND { batch.max(super::GAME_SEND) } else { batch };
    // noq 1.7 reports capacity minus queued payloads and ONE descriptor. Admission
    // charges every entry. Keep the reported descriptor for the new voice frame and
    // budget separately for queued entries and the next game batch.
    let occupied = usize::try_from(queued).unwrap_or(usize::MAX).saturating_mul(descriptor);
    size <= max && free.saturating_sub(occupied) >= size + reserve
}

fn try_once<E>(send: impl Future<Output = std::result::Result<(), E>>) -> bool {
    // This is QUIC's non-evicting send path. Drop a pending send immediately.
    matches!(pin!(send).poll(&mut Context::from_waker(Waker::noop())), Poll::Ready(Ok(())))
}

// No background queue in front of QUIC. Serialize its space check with *all* writers
// on the same connection. A voice writer always drops on contention.
struct Port {
    conn: Connection,
    // On the host a fresh pipe has no speaker until the game binds it.
    member: AtomicU32,
    receipt: HighWater,
    empty_space: usize,
    // Submitted game and voice datagrams, including those still waiting for QUIC.
    sending: Mutex<u64>,
    sent: AtomicU64,
    received: AtomicU64,
    #[cfg(test)]
    enqueued: AtomicU64,
    dropped: AtomicU64,
    evicted: AtomicU64,
    filtered: AtomicU64,
}
impl Port {
    fn queue(&self, inbox: &mut Inbox, packet: Vec<u8>) {
        if inbox.push(packet) {
            self.evicted.fetch_add(1, Ordering::Relaxed);
            self.drop_one();
        }
        #[cfg(test)]
        self.enqueued.fetch_add(1, Ordering::Release);
    }
    fn drop_one(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
    // Hold the writer guard. QUIC may drain the queue, but only the writers can
    // add packets. Game evictions leave no transmission count, so either writer
    // must discard their descriptors when it first sees an empty queue.
    fn send_state(&self, submitted: &mut u64) -> (usize, u64) {
        let free = self.conn.datagram_send_buffer_space();
        let sent = self.conn.stats().frame_tx.datagram;
        if free == self.empty_space {
            *submitted = sent;
        }
        (free, sent)
    }
    fn send(&self, bytes: &[u8]) -> bool {
        let accepted = self.sending.try_lock().is_ok_and(|mut submitted| {
            let (free, sent) = self.send_state(&mut submitted);
            let Some(queued) = submitted.checked_sub(sent) else { return false };
            let data = bytes.to_vec().into();
            // A queued noq Datagram holds one Bytes handle.
            let descriptor = std::mem::size_of_val(&data);
            let capacity = self.empty_space + descriptor;
            if !space_for_voice(self.conn.max_datagram_size(), capacity, free, bytes.len(), queued, descriptor)
                || !try_once(self.conn.send_datagram_wait(data))
            {
                return false;
            }
            *submitted = submitted.saturating_add(1);
            true
        });
        if accepted {
            self.sent.fetch_add(1, Ordering::Relaxed);
        } else {
            self.drop_one();
        }
        accepted
    }
    fn loss(&self) -> f32 {
        let stats = self.conn.stats();
        (stats.lost_packets as f32 / stats.sent_packets.max(1) as f32).min(1.)
    }
}

// The game writes eight masks. Membership, acknowledgement and playout must change
// together, so these share one short critical section with routing. No stream I/O here.
#[derive(Default)]
struct Board {
    game: [AtomicU8; PLAYERS],
    table: Mutex<Table>,
    local: HighWater,
}

// Publish the wrapping maximum before trying a game lock. The game samples it
// only when opening an affected route. The sole receive task can change the
// generation on a reused slot. Local sends always use the same host generation.
struct HighWater {
    start: Instant,
    generation: AtomicU32,
    value: AtomicU64,
}
impl Default for HighWater {
    fn default() -> Self {
        Self { start: Instant::now(), generation: AtomicU32::new(HOST), value: AtomicU64::default() }
    }
}
impl HighWater {
    fn decode(&self, value: u64) -> Option<(u16, Instant)> {
        let millis = (value >> 16).checked_sub(1)?;
        Some((value as u16, self.start + Duration::from_millis(millis)))
    }

    fn record(&self, generation: PeerId, n: u16, now: Instant) {
        let millis = now.duration_since(self.start).as_millis() as u64;
        let value = ((millis + 1) << 16) | u64::from(n);
        if self.generation.load(Ordering::Relaxed) != generation {
            self.value.store(value, Ordering::Relaxed);
            self.generation.store(generation, Ordering::Release);
            return;
        }
        let _ = self.value.try_update(Ordering::Release, Ordering::Relaxed, |old| {
            self.decode(old)
                .is_none_or(|(last, at)| now.duration_since(at) >= Cutoff::HALF_TURN || newer(n, last))
                .then_some(value)
        });
    }

    fn latest(&self, generation: PeerId) -> Option<(u16, Instant)> {
        if generation != self.generation.load(Ordering::Acquire) {
            return None;
        }
        self.decode(self.value.load(Ordering::Acquire))
    }
}

#[derive(Default)]
struct Table {
    roster: VoiceRoster,
    ports: [Option<Arc<Port>>; PLAYERS],
    ready: u8,
    listen: [u8; PLAYERS],
    block: [u8; PLAYERS],
    open: [u8; PLAYERS],
    // The host can withhold speech the guest never sees. Keep a cutoff per
    // listener and speaker, independent of the other listeners' preferences.
    relay: [[Cutoff; PLAYERS]; PLAYERS],
    levels: [[Option<Instant>; 16]; PLAYERS],
    inbox: Inbox,
}

fn membership() -> Fault {
    Fault::new("voice membership does not match the authenticated room")
        .fix("bind each admitted player once and acknowledge the current roster before speaking")
}

impl Table {
    fn changed(&mut self) {
        self.roster.revision += 1;
        self.ready = u8::from(self.roster.peers[0] == HOST);
        self.listen = [0; PLAYERS];
        self.listen[0] = u8::MAX;
        self.block = [0; PLAYERS];
        self.open = [0; PLAYERS];
        self.levels.fill([None; 16]);
        for listener in 0..PLAYERS {
            self.revoke(listener, u8::MAX);
        }
        self.inbox.cursor = 0;
    }

    fn join(&mut self, id: PeerId, key: Key) -> Result<usize> {
        if id <= HOST || self.roster.peers.contains(&id) || self.roster.keys.contains(&key) {
            return Err(membership());
        }
        let slot = (1..PLAYERS).find(|&i| self.roster.peers[i] == 0).ok_or_else(membership)?;
        self.roster.peers[slot] = id;
        self.roster.keys[slot] = key;
        self.changed();
        Ok(slot)
    }

    fn leave(&mut self, slot: usize) {
        self.ports[slot] = None;
        self.inbox.forget(slot);
        self.relay[slot] = Default::default();
        for row in &mut self.relay {
            row[slot] = Cutoff::default();
        }
        self.roster.peers[slot] = 0;
        self.roster.keys[slot] = [0; 32];
        self.roster.reused |= 1 << slot;
        self.changed();
    }

    fn slot(&self, port: &Arc<Port>) -> Option<usize> {
        self.ports.iter().position(|entry| entry.as_ref().is_some_and(|p| Arc::ptr_eq(p, port)))
    }

    fn withhold(&mut self, speaker: usize, n: u16, now: Instant) {
        if speaker != 0 {
            self.inbox.cutoffs[speaker].admit(n, now, true);
        }
        for (i, listener) in self.ports.iter().enumerate() {
            if listener.is_some() && i != speaker {
                self.relay[i][speaker].admit(n, now, true);
            }
        }
    }

    fn revoke(&mut self, listener: usize, speakers: u8) {
        for i in 0..PLAYERS {
            if speakers & (1 << i) != 0 {
                if listener == 0 {
                    self.inbox.clear(i as u8);
                    self.inbox.cutoffs[i].revoke();
                } else {
                    self.relay[listener][i].revoke();
                }
            }
        }
    }

    fn confirm(&mut self, slot: usize, revision: u64, listen: u8, block: u8) -> Result<bool> {
        if revision < self.roster.revision {
            return Ok(false);
        }
        if revision != self.roster.revision {
            return Err(membership());
        }
        self.revoke(slot, (self.listen[slot] & !listen) | block);
        for other in 0..PLAYERS {
            if block & (1 << other) != 0 {
                self.revoke(other, 1 << slot);
            }
        }
        self.ready |= 1 << slot;
        self.listen[slot] = listen;
        self.block[slot] = block;
        Ok(true)
    }

    // Remember the last arrival at each of the 16 levels. This gives the exact
    // maximum in the trailing 200 ms even if a quieter packet came afterwards.
    fn louder(&mut self, speaker: usize, level: u8, now: Instant) -> u8 {
        self.levels[speaker][usize::from(level)] = Some(now);
        let recent = |i: usize| {
            self.levels[i].iter().rposition(|at| at.is_some_and(|t| now.duration_since(t) < Duration::from_millis(200)))
        };
        let current = recent(speaker);
        let mut mask = 0;
        for i in 0..PLAYERS {
            let other = recent(i);
            if other > current || (other == current && i < speaker) {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn allowed(&self, listener: usize, game: u8) -> u8 {
        let bit = 1 << listener;
        if self.ready & bit == 0 {
            return 0;
        }
        let mut allowed = self.ready & game & self.listen[listener] & !self.block[listener] & !bit;
        if listener == 0 {
            allowed &= !self.inbox.muted;
        }
        for (i, block) in self.block.iter().enumerate() {
            if block & bit != 0 {
                allowed &= !(1 << i);
            }
        }
        allowed
    }

    fn hears(&self, listener: usize, game: u8, speaker: usize, louder: u8) -> bool {
        let allowed = self.allowed(listener, game);
        allowed & (1 << speaker) != 0 && (allowed & louder).count_ones() < 4
    }
}

/// The host's shared routing policy. Get the room's handle from [Node::switch].
#[derive(Clone, Default)]
pub struct Switch(Arc<Board>);

impl Switch {
    fn state(&self) -> MutexGuard<'_, Table> {
        self.0.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Called under the routing lock after each policy or confirmation change.
    // A receipt lost to contention closes the gap only for listeners rejoining
    // this speaker. Anyone who kept listening can still fill the same gap.
    fn refresh(&self, table: &mut Table) {
        for listener in 0..PLAYERS {
            let allowed = table.allowed(listener, self.0.game[listener].load(Ordering::Acquire));
            let opened = allowed & !table.open[listener];
            table.open[listener] = allowed;
            for speaker in 0..PLAYERS {
                if opened & (1 << speaker) == 0 {
                    continue;
                }
                let latest = if speaker == 0 {
                    self.0.local.latest(HOST)
                } else {
                    table.ports[speaker].as_ref().and_then(|p| p.receipt.latest(table.roster.peers[speaker]))
                };
                if let Some((n, at)) = latest {
                    if listener == 0 {
                        table.inbox.cutoffs[speaker].include(n, at);
                    } else {
                        table.relay[listener][speaker].include(n, at);
                    }
                }
            }
        }
    }

    /// Bind after READY, using the full membership number assigned by the game.
    /// Dropping the pipe releases the slot and both directions of its permissions.
    pub fn bind(&self, pipe: &Pipe, id: PeerId) -> Result<u8> {
        let channel = pipe.voice.as_ref().ok_or_else(membership)?;
        let Side::Host(other) = &channel.side else { return Err(membership()) };
        let mut table = self.state();
        if !Arc::ptr_eq(&self.0, &other.0)
            || table.slot(&channel.port).is_some()
            || channel.port.conn.close_reason().is_some()
        {
            return Err(membership());
        }
        let slot = table.join(id, pipe.remote_key())?;
        self.forget(slot);
        table.ports[slot] = Some(channel.port.clone());
        channel.port.member.store(id, Ordering::Release);
        Ok(slot as u8)
    }

    fn forget(&self, slot: usize) {
        self.0.game[slot].store(0, Ordering::Release);
        for mask in &self.0.game {
            mask.fetch_and(!(1 << slot), Ordering::AcqRel);
        }
    }

    /// Snapshot to send over ordered control after a membership change.
    pub fn roster(&self) -> VoiceRoster {
        self.state().roster
    }

    /// Set the game's ceiling for one listener, one bit per speaker. A listener
    /// can narrow it with a mute or a reciprocal block. Slot zero is the host.
    pub fn allow(&self, listener: u8, speakers: u8) {
        let Some(row) = self.0.game.get(usize::from(listener)) else { return };
        if row.load(Ordering::Acquire) == speakers {
            return;
        }
        // Serialize grants as well as revocations with the receipt snapshot.
        let mut table = self.state();
        let revoked = row.swap(speakers, Ordering::AcqRel) & !speakers;
        if revoked != 0 {
            table.revoke(usize::from(listener), revoked);
        }
        self.refresh(&mut table);
    }

    /// The playing host's own endpoint. A dedicated host never speaks or receives.
    pub fn voice(&self) -> VoiceEnd {
        VoiceEnd(Some(Side::Host(self.clone())))
    }

    // A guest arrives here directly on the receiving network task. None as a
    // source is reserved for the local host. No voice passes through a game tick.
    fn forward(&self, source: Option<&Arc<Port>>, packet: &[u8], now: Instant) -> Option<bool> {
        let n = number(packet);
        if source.is_none() {
            self.0.local.record(HOST, n, now);
        }
        let mut table = self.0.table.try_lock().ok()?;
        let speaker = match source {
            // QUIC can deliver buffered datagrams after closure, before Pipe drops.
            Some(port) if port.conn.close_reason().is_some() => return None,
            Some(port) => table.slot(port)?,
            None => 0,
        };
        if table.ready & (1 << speaker) == 0 {
            table.withhold(speaker, n, now);
            return None;
        }
        let louder = table.louder(speaker, packet[3] & 15, now);
        let mut sent = false;
        let local_route = table.open[0];
        if let Some(port) = source
            && table.inbox.admit(speaker, packet, now, local_route & (1 << speaker) != 0)
            && (local_route & louder).count_ones() < 4
        {
            let mut local = packet.to_vec();
            local[2] = speaker as u8;
            port.queue(&mut table.inbox, local);
            sent = true;
        }
        let mut relay = None;
        for i in 1..PLAYERS {
            if i == speaker || table.ports[i].is_none() {
                continue;
            }
            let allowed = table.open[i];
            let current = table.relay[i][speaker].admit(n, now, allowed & (1 << speaker) == 0);
            let Some(listener) = &table.ports[i] else { continue };
            if current && (allowed & louder).count_ones() < 4 {
                let bytes = relay.get_or_insert_with(|| table.roster.relay(speaker, packet));
                sent |= listener.send(bytes);
            } else {
                listener.filtered.fetch_add(1, Ordering::Relaxed);
            }
        }
        Some(sent)
    }
}

struct Client {
    key: Key,
    port: Arc<Port>,
    state: Mutex<Listening>,
    // Only an occupant, a counter and its window share this lock with grants.
    // Never hold it across a game lock, queue operation or packet copy.
    receipts: [Mutex<Received>; PLAYERS],
}

// Zero denotes an ineligible slot. One denotes its first, unextended occupant.
// Every reuse carries the full membership number, which is always greater than one.
fn relay_source(bytes: &[u8]) -> Option<(usize, PeerId)> {
    let speaker = *bytes.get(2)?;
    let slot = usize::from(speaker & !EXTENDED);
    let extended = speaker & EXTENDED != 0;
    if slot >= PLAYERS || !valid(bytes, HEADER + 4 * usize::from(extended)) {
        return None;
    }
    if !extended {
        return Some((slot, 1));
    }
    let id = PeerId::from_le_bytes(*bytes[HEADER..].first_chunk()?);
    (id > HOST).then_some((slot, id))
}

#[derive(Default)]
struct Listening {
    roster: VoiceRoster,
    local: u8,
    listen: u8,
    // Once the control layer supplies grants, a local preference alone can
    // never reopen a revoked route, even while a new response is outstanding.
    granted: Option<u8>,
    inbox: Inbox,
}
impl Listening {
    fn install(&mut self, next: &VoiceRoster, id: PeerId, key: Key, host: Key, listen: u8) -> Result<u8> {
        let slot = next.slot(id).ok_or_else(membership)?;
        if slot == 0
            || next.keys[usize::from(slot)] != key
            || (next.peers[0] != 0 && next.keys[0] != host)
            || next.keys[1..].contains(&host)
            || (self.local != 0 && (self.local != slot || self.roster.peers[usize::from(slot)] != id))
            || !self.roster.accepts(next)
        {
            return Err(membership());
        }
        for i in 0..PLAYERS {
            if self.roster.peers[i] != next.peers[i] {
                self.inbox.forget(i);
            } else if listen & (1 << i) == 0 {
                self.inbox.clear(i as u8);
                self.inbox.cutoffs[i].revoke();
            }
        }
        if let Some(granted) = &mut self.granted {
            *granted &= if self.roster.revision == next.revision { listen } else { 0 };
        }
        self.local = slot;
        self.roster = *next;
        self.listen = listen;
        Ok(slot)
    }

    fn allowed(&self) -> u8 {
        self.listen & self.granted.unwrap_or(u8::MAX) & !self.inbox.muted
    }

    fn speaker(&self, speaker: u8) -> Option<PeerId> {
        let peer = *self.roster.peers.get(usize::from(speaker))?;
        (peer != 0 && speaker != self.local && self.allowed() & (1 << speaker) != 0).then_some(peer)
    }

    fn generation(&self, slot: usize) -> PeerId {
        let peer = self.roster.peers[slot];
        if peer == 0 || slot == usize::from(self.local) {
            0
        } else if self.roster.reused & (1 << slot) == 0 {
            1
        } else {
            peer
        }
    }

    fn accept(&mut self, bytes: &[u8], slot: usize, generation: PeerId, now: Instant) -> Option<Vec<u8>> {
        if self.generation(slot) != generation {
            return None;
        }
        if !self.inbox.admit(slot, bytes, now, self.allowed() & (1 << slot) != 0) {
            return None;
        }
        let header = HEADER + 4 * usize::from(generation > 1);
        let mut packet = Vec::with_capacity(bytes.len() - header + HEADER);
        packet.extend(&bytes[..HEADER]);
        packet[2] = slot as u8;
        packet.extend(&bytes[header..]);
        Some(packet)
    }
}

impl Client {
    fn receipt(&self, slot: usize) -> MutexGuard<'_, Received> {
        self.receipts[slot].lock().unwrap_or_else(|e| e.into_inner())
    }

    fn refresh(&self, state: &mut Listening, before: u8) {
        let allowed = state.allowed();
        for slot in 0..PLAYERS {
            let bit = 1 << slot;
            if before & !allowed & bit != 0 {
                state.inbox.clear(slot as u8);
                state.inbox.cutoffs[slot].revoke();
            } else if allowed & !before & bit != 0
                && let Some((n, end)) = self.receipt(slot).latest
            {
                state.inbox.cutoffs[slot].include_until(n, end, Instant::now());
            }
        }
    }

    fn receive(&self, bytes: &[u8], now: Instant) -> Option<()> {
        let (slot, generation) = relay_source(bytes)?;
        {
            let mut window = self.receipt(slot);
            if generation != window.occupant || !window.fresh(generation, number(bytes), now) {
                return None;
            }
        }
        let mut state = self.state.try_lock().ok()?;
        if self.port.conn.close_reason().is_some() {
            return None;
        }
        let packet = state.accept(bytes, slot, generation, now)?;
        self.port.queue(&mut state.inbox, packet);
        Some(())
    }
}

#[derive(Clone)]
enum Side {
    Host(Switch),
    Guest(Arc<Client>),
}

pub(super) struct Channel {
    side: Side,
    port: Arc<Port>,
}

impl Channel {
    pub(super) fn open(chat: Chat, conn: &Connection) -> Option<Arc<Self>> {
        if matches!(chat, Chat::Off) {
            return None;
        }
        let port = Arc::new(Port {
            conn: conn.clone(),
            member: AtomicU32::default(),
            receipt: HighWater::default(),
            empty_space: conn.datagram_send_buffer_space(),
            sending: Mutex::default(),
            sent: AtomicU64::default(),
            received: AtomicU64::default(),
            #[cfg(test)]
            enqueued: AtomicU64::default(),
            dropped: AtomicU64::default(),
            evicted: AtomicU64::default(),
            filtered: AtomicU64::default(),
        });
        let side = match chat {
            Chat::Off => return None,
            Chat::Host(switch) => Side::Host(switch),
            Chat::Guest(key) => Side::Guest(Arc::new(Client {
                key,
                port: port.clone(),
                state: Mutex::default(),
                receipts: Default::default(),
            })),
        };
        Some(Arc::new(Self { side, port }))
    }

    pub(super) fn leave(&self) {
        match &self.side {
            Side::Host(switch) => {
                let mut table = switch.state();
                if let Some(slot) = table.slot(&self.port) {
                    self.port.member.store(0, Ordering::Release);
                    switch.forget(slot);
                    table.leave(slot);
                }
            }
            Side::Guest(client) => {
                let mut state = client.state.lock().unwrap_or_else(|e| e.into_inner());
                *state = Listening::default();
                for slot in 0..PLAYERS {
                    *client.receipt(slot) = Received::default();
                }
            }
        }
    }

    pub(super) fn game_send(&self) -> MutexGuard<'_, u64> {
        let mut submitted = self.port.sending.lock().unwrap_or_else(|e| e.into_inner());
        self.port.send_state(&mut submitted);
        submitted
    }

    // Poll without contending with the receive worker's try_lock.
    #[cfg(test)]
    pub(super) fn enqueued(&self) -> u64 {
        self.port.enqueued.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn during_edit(&self, run: impl FnOnce()) {
        match &self.side {
            Side::Host(switch) => {
                let _edit = switch.state();
                run();
            }
            Side::Guest(client) => {
                let _edit = client.state.lock().unwrap();
                run();
            }
        }
    }

    pub(super) fn receive(&self, bytes: &[u8], rate: &mut Rate) {
        self.port.received.fetch_add(1, Ordering::Relaxed);
        let now = Instant::now();
        let accepted = match &self.side {
            Side::Host(switch) => {
                // The speaker byte is untrusted. Only this pipe's live binding identifies the sender.
                let allowed = rate.admit(now);
                let member = self.port.member.load(Ordering::Acquire);
                if member != 0 && valid(bytes, HEADER) && rate.received.fresh(member, number(bytes), now) {
                    self.port.receipt.record(member, number(bytes), now);
                    allowed && switch.forward(Some(&self.port), bytes, now).is_some()
                } else {
                    false
                }
            }
            Side::Guest(client) => client.receive(bytes, now).is_some(),
        };
        if !accepted {
            self.port.drop_one();
        }
    }

    pub(super) fn stats(&self, stats: &mut RouteStats) {
        stats.voice_sent = self.port.sent.load(Ordering::Relaxed);
        stats.voice_received = self.port.received.load(Ordering::Relaxed);
        stats.voice_dropped = self.port.dropped.load(Ordering::Relaxed);
        stats.voice_evicted = self.port.evicted.load(Ordering::Relaxed);
        stats.voice_filtered = self.port.filtered.load(Ordering::Relaxed);
    }
}

impl Pipe {
    /// Install a validated roster on a guest and return its slot. Repeat at the same
    /// revision for mute changes. Then send the revision, listen and block masks to
    /// the host over reliable control. Exclude blocked speakers from `listen` locally.
    pub fn set_voice(&self, roster: &VoiceRoster, local: PeerId, listen: u8) -> Result<u8> {
        let channel = self.voice.as_ref().ok_or_else(membership)?;
        let Side::Guest(client) = &channel.side else { return Err(membership()) };
        let mut state = client.state.lock().map_err(|_| membership())?;
        let before = state.allowed();
        let local = state.install(roster, local, client.key, self.remote_key(), listen)?;
        for slot in 0..PLAYERS {
            let occupant = state.generation(slot);
            let mut window = client.receipt(slot);
            if window.occupant != occupant {
                *window = Received { occupant, ..Received::default() };
            }
        }
        client.refresh(&mut state, before);
        Ok(local)
    }

    /// On the host, confirm the roster for this pipe's listener. Old acknowledgements
    /// return false. Mute excludes incoming speech, a block closes both directions.
    pub fn confirm_voice(&self, revision: u64, listen: u8, block: u8) -> Result<bool> {
        let channel = self.voice.as_ref().ok_or_else(membership)?;
        let Side::Host(switch) = &channel.side else { return Err(membership()) };
        let mut table = switch.state();
        let slot = table.slot(&channel.port).ok_or_else(membership)?;
        let confirmed = table.confirm(slot, revision, listen, block)?;
        if confirmed {
            switch.refresh(&mut table);
        }
        Ok(confirmed)
    }

    /// Snapshot this listener's effective routes after confirmation and game
    /// policy changes. Return it on the reliable control stream to this pipe only.
    pub fn voice_grant(&self) -> Result<VoiceGrant> {
        let channel = self.voice.as_ref().ok_or_else(membership)?;
        let Side::Host(switch) = &channel.side else { return Err(membership()) };
        let table = switch.state();
        let slot = table.slot(&channel.port).ok_or_else(membership)?;
        let allowed = table.open[slot];
        let now = Instant::now();
        let mut grant = VoiceGrant {
            revision: table.roster.revision,
            listener: table.roster.peers[slot],
            allowed,
            ..VoiceGrant::default()
        };
        for (i, cutoff) in table.relay[slot].iter().enumerate() {
            grant.record(i, cutoff, now);
        }
        Ok(grant)
    }

    /// Install the host's reliable grant before reopening local reception.
    /// Match the control transaction first, even at the same roster revision.
    /// An older roster returns false. This never undoes a local mute.
    pub fn apply_voice_grant(&self, grant: &VoiceGrant) -> Result<bool> {
        let channel = self.voice.as_ref().ok_or_else(membership)?;
        let Side::Guest(client) = &channel.side else { return Err(membership()) };
        let mut state = client.state.lock().map_err(|_| membership())?;
        if grant.revision < state.roster.revision {
            return Ok(false);
        }
        if state.local == 0
            || grant.revision != state.roster.revision
            || grant.listener != state.roster.peers[usize::from(state.local)]
        {
            return Err(membership());
        }
        let now = Instant::now();
        let mut boundaries = [None; PLAYERS];
        for (i, cutoff) in boundaries.iter_mut().enumerate() {
            *cutoff = grant.boundary(i, now)?;
            let allowed = grant.allowed & (1 << i) != 0;
            if (allowed && state.generation(i) == 0) || (!allowed && cutoff.is_some()) {
                return Err(membership());
            }
        }
        let before = state.allowed();
        state.granted = Some(grant.allowed & state.listen);
        for (i, cutoff) in boundaries.into_iter().enumerate() {
            if let Some((n, end)) = cutoff {
                client.receipt(i).exclude(n, end, now);
                state.inbox.cutoffs[i].include_until(n, end, now);
                state.inbox.speakers[i].retain(|packet| newer(number(packet), n));
            }
        }
        client.refresh(&mut state, before);
        Ok(true)
    }

    /// The guest's voice endpoint. Inactive for a plain pipe or the host side.
    /// A playing host uses [Switch::voice] once for the whole room.
    pub fn voice(&self) -> VoiceEnd {
        let side = self.voice.as_ref().map(|channel| &channel.side);
        VoiceEnd(side.filter(|s| matches!(s, Side::Guest(_))).cloned())
    }
}

/// Nonblocking speech datagrams. Each speaker has a separate queue of 32 frames.
#[derive(Clone)]
pub struct VoiceEnd(Option<Side>);

impl VoiceEnd {
    /// Send one six-byte header and 1 to 250 bytes of speech. False on refusal or pressure.
    pub fn send(&self, packet: &[u8]) -> bool {
        let valid = valid(packet, HEADER) && usize::from(packet[2]) < PLAYERS;
        match &self.0 {
            Some(Side::Host(switch)) => valid && switch.forward(None, packet, Instant::now()).unwrap_or(false),
            Some(Side::Guest(client)) => {
                if valid
                    && let Ok(state) = client.state.try_lock()
                    && state.local != 0
                {
                    return client.port.send(packet);
                }
                client.port.drop_one();
                false
            }
            None => false,
        }
    }

    /// Take the next packet in round-robin order. Only the six-byte header reaches the codec.
    pub fn next(&self) -> Option<Vec<u8>> {
        match self.0.as_ref()? {
            Side::Host(switch) => {
                let mut table = switch.0.table.try_lock().ok()?;
                let packet = table.inbox.next()?;
                let port = table.ports[usize::from(packet[2])].as_ref()?;
                port.conn.close_reason().is_none().then_some(packet)
            }
            Side::Guest(client) => {
                if client.port.conn.close_reason().is_some() {
                    return None;
                }
                client.state.try_lock().ok()?.inbox.next()
            }
        }
    }

    /// Detach up to 32 packets in arrival order for the current speaker. Inactive,
    /// closed or disallowed speakers return an empty queue. This leaves reception
    /// unchanged. For a temporary mute use [Self::set_muted].
    pub fn take_queued(&self, slot: u8) -> VecDeque<Vec<u8>> {
        self.detach(slot, None)
    }

    /// Mute a current occupant locally and take the last queued packets in one
    /// operation. Feed them to the playout cutoff before changing routing masks.
    /// Unmuting returns no packets and leaves permissions and blocks in force.
    /// A stale membership number cannot mute or unmute a replacement.
    pub fn set_muted(&self, slot: u8, peer: PeerId, muted: bool) -> VecDeque<Vec<u8>> {
        self.detach(slot, Some((peer, muted)))
    }

    fn detach(&self, slot: u8, change: Option<(PeerId, bool)>) -> VecDeque<Vec<u8>> {
        let i = usize::from(slot);
        if i >= PLAYERS {
            return VecDeque::new();
        }
        // Membership changes purge old occupants under this same lock. Move the
        // queue as a whole and drop even a closed speaker's packets outside it.
        let (packets, live) = match &self.0 {
            Some(Side::Host(switch)) => {
                let mut table = switch.state();
                let connected = table.roster.peers[0] == HOST
                    && table.ports[i].as_ref().is_some_and(|port| port.conn.close_reason().is_none());
                let live = connected && table.hears(0, switch.0.game[0].load(Ordering::Acquire), i, 0);
                let occupant = if connected { table.roster.peers[i] } else { 0 };
                let packets = table.inbox.detach(i, occupant, change);
                if change.is_some() {
                    switch.refresh(&mut table);
                }
                (packets, live)
            }
            Some(Side::Guest(client)) => {
                let mut state = client.state.lock().unwrap_or_else(|e| e.into_inner());
                let connected = slot != state.local && client.port.conn.close_reason().is_none();
                let live = connected && state.speaker(slot).is_some();
                let occupant = if connected { state.roster.peers[i] } else { 0 };
                let before = state.allowed();
                let packets = state.inbox.detach(i, occupant, change);
                if change.is_some() {
                    client.refresh(&mut state, before);
                }
                (packets, live)
            }
            None => return VecDeque::new(),
        };
        if live { packets } else { VecDeque::new() }
    }

    /// Discard buffered speech when muting or resetting a slot.
    pub fn clear(&self, slot: u8) {
        match &self.0 {
            Some(Side::Host(switch)) => switch.state().inbox.clear(slot),
            Some(Side::Guest(client)) => client.state.lock().unwrap_or_else(|e| e.into_inner()).inbox.clear(slot),
            None => {}
        }
    }

    #[cfg(test)]
    pub(super) fn queued(&self, slot: usize) -> usize {
        match &self.0 {
            Some(Side::Host(switch)) => switch.state().inbox.speakers[slot].len(),
            Some(Side::Guest(client)) => client.state.lock().unwrap().inbox.speakers[slot].len(),
            None => 0,
        }
    }

    /// Estimated fraction of outgoing QUIC packets lost. The host uses the worst
    /// eligible listener's path. Local queue drops are reported separately in [RouteStats].
    pub fn loss(&self) -> f32 {
        match &self.0 {
            Some(Side::Guest(client)) => client.port.loss(),
            Some(Side::Host(switch)) => {
                let Ok(table) = switch.0.table.try_lock() else { return 0. };
                table
                    .ports
                    .iter()
                    .enumerate()
                    .filter_map(|(i, port)| {
                        let port = port.as_ref()?;
                        table.hears(i, switch.0.game[i].load(Ordering::Acquire), 0, 0).then(|| port.loss())
                    })
                    .fold(0., f32::max)
            }
            None => 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Listening {
        fn unpack(&mut self, bytes: &[u8], now: Instant) -> Option<Vec<u8>> {
            let (slot, generation) = relay_source(bytes)?;
            self.accept(bytes, slot, generation, now)
        }
    }

    fn room() -> Table {
        let mut table = Table::default();
        table.roster.peers[0] = HOST;
        table.roster.keys[0] = [1; 32];
        table.changed();
        table
    }

    #[test]
    fn a_profile_is_stable_only_in_its_game() -> Result {
        let seed = super::super::invite::random()?;
        let public = |game, seed| key(&[game; 32], seed).map(|secret| secret.public());
        let first = public(1, Some(seed))?;
        assert!(first == public(1, Some(seed))?);
        assert!(first != public(2, Some(seed))?);
        assert!(public(1, None)? != public(1, None)?);
        Ok(())
    }

    #[test]
    fn only_the_actual_active_roster_can_open_a_guest_endpoint() -> Result {
        let mut table = room();
        let mut guest = Listening::default();
        assert!(table.join(HOST, [2; 32]).is_err());
        assert!(table.join(0, [2; 32]).is_err());
        table.join(257, [2; 32])?;
        table.join(9, [3; 32])?;
        assert!(table.join(257, [4; 32]).is_err());
        assert!(table.join(4, [3; 32]).is_err());
        let roster = table.roster;
        assert!(roster.matches(&[HOST, 9, 257]));
        assert!(!roster.matches(&[HOST, 9]));
        assert!(!roster.matches(&[HOST, 9, 9]));
        assert!(!roster.matches(&[HOST, 9, 3]));
        assert!(guest.install(&roster, 257, [2; 32], [4; 32], 255).is_err());
        assert!(guest.install(&roster, 9, [2; 32], [1; 32], 255).is_err());
        assert_eq!(guest.install(&roster, 257, [2; 32], [1; 32], 255)?, 1);
        let mut bad = roster;
        bad.peers[2] = 10;
        assert!(guest.install(&bad, 257, [2; 32], [1; 32], 255).is_err());
        bad.revision += 1;
        assert!(!roster.accepts(&bad)); // changing a slot requires the extension
        bad.reused |= 4;
        assert!(roster.accepts(&bad));
        bad.peers[2] = 257;
        assert!(!roster.accepts(&bad));
        bad.peers[2] = 9;
        bad.keys[2] = [4; 32];
        assert!(!roster.accepts(&bad));
        assert!(guest.roster == roster);
        Ok(())
    }

    #[test]
    fn receipt_history_fills_gaps_across_wrap_and_resets_for_a_new_occupant_or_long_silence() {
        let mut window = Received::default();
        let now = Instant::now();
        assert!(window.fresh(2, 65534, now));
        assert!(window.fresh(2, 0, now));
        assert!(window.fresh(2, 65535, now));
        for duplicate in [65534, 65535, 0] {
            assert!(!window.fresh(2, duplicate, now));
        }
        assert!(window.fresh(2, 1000, now));
        assert!(window.fresh(2, 937, now));
        assert!(!window.fresh(2, 936, now));
        assert!(window.fresh(258, 0, now));
        assert!(!window.fresh(258, 0, now + Cutoff::HALF_TURN - SECOND));
        assert!(window.fresh(258, 0, now + Cutoff::HALF_TURN));
    }

    #[test]
    fn a_reliable_boundary_preserves_later_gaps_and_outlives_old_local_receipts() {
        let now = Instant::now();
        let mut cutoff = Cutoff::default();
        cutoff.include(10, now);
        assert!(cutoff.admit(14, now, false));
        cutoff.include(12, now);
        assert!(!cutoff.admit(11, now, false));
        assert!(cutoff.admit(13, now, false));
        let later = now + Cutoff::HALF_TURN;
        cutoff.include(40_000, later);
        cutoff.include(14, now);
        assert!(!cutoff.admit(39_999, later, false));
        assert!(cutoff.admit(40_001, later, false));
    }

    #[test]
    fn a_regrant_carries_only_the_remaining_life_of_a_mute() -> Result<()> {
        use crate::Wire;

        let now = Instant::now();
        let mut host = Cutoff::default();
        assert!(!host.admit(100, now, true));
        let mut grant = VoiceGrant { allowed: 2, ..VoiceGrant::default() };
        grant.record(1, &host, now + 600 * SECOND);
        grant.record(2, &host, now + 600 * SECOND);
        assert_eq!(grant.remaining_ms[1], 55_360);
        assert_eq!((grant.through[2], grant.remaining_ms[2]), (None, 0));
        let mut bytes = Vec::new();
        grant.write(&mut bytes)?;
        let grant = VoiceGrant::read(&mut bytes.as_slice())?;

        // The guest's clock has its own origin. A delayed duplicate is still
        // dropped, but new speech after 660 seconds must reach both endpoints.
        let received = now + 5 * SECOND;
        let mut guest = Cutoff::default();
        let (number, end) = grant.boundary(1, received)?.unwrap();
        for first in [None, Some(99), Some(100)] {
            let mut window = Received { occupant: 2, ..Received::default() };
            if let Some(early) = first {
                assert!(window.fresh(2, early, received - SECOND));
            }
            window.exclude(number, end, received);
            // Even a previously unseen relay just before expiry must not
            // restart the duplicate window ahead of the playout cutoff.
            assert!(!window.fresh(2, 99, received + 55 * SECOND));
            assert!(!window.fresh(2, 100, received + 55 * SECOND));
            assert!(window.fresh(2, 33_100, received + 60 * SECOND));
        }
        guest.include_until(number, end, received);
        assert!(!guest.admit(100, received + 55 * SECOND, false));
        let mut last = VoiceGrant { allowed: 2, ..VoiceGrant::default() };
        last.record(1, &host, now + Cutoff::HALF_TURN);
        assert_eq!(last.boundary(1, received)?, None);
        assert!(host.admit(33_100, now + 660 * SECOND, false));
        assert!(guest.admit(33_100, received + 60 * SECOND, false));
        Ok(())
    }

    #[test]
    fn a_shortened_grant_supersedes_expired_receipts_even_half_a_turn_away() -> Result<()> {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut host = Cutoff::default();
        assert!(!host.admit(100, at(655_360), true));
        let mut grant = VoiceGrant { allowed: 2, ..VoiceGrant::default() };
        grant.record(1, &host, at(655_500));
        assert_eq!(grant.remaining_ms[1], 655_220);
        // Try old receipts that expire before, at and just after the grant.
        // The boundary must bar frame 99 and admit the next talk spurt.
        let arrived = at(655_520);
        for (old, prior) in [
            (at(100), 32_868),
            (at(160), 32_868),
            (at(170), 32_868),
            (at(170), 32_867),
            (at(200), 32_866),
            (at(200), 32_869),
            (at(200), 32_870),
        ] {
            let mut window = Received::default();
            let mut guest = Cutoff::default();
            assert!(window.fresh(2, prior, old));
            assert!(guest.admit(prior, old, false));
            guest.revoke();
            let (n, end) = grant.boundary(1, arrived)?.unwrap();
            window.exclude(n, end, arrived);
            guest.include_until(n, end, arrived);
            assert!(!window.fresh(2, 99, at(655_590)));
            assert!(!guest.admit(99, at(655_590), false));
            assert!(window.fresh(2, 101, at(655_610)));
            assert!(guest.admit(101, at(655_610), false));
        }
        Ok(())
    }

    #[test]
    fn a_late_grant_keeps_newer_receipts_and_their_gaps() {
        let now = Instant::now();
        let mut window = Received::default();
        assert!(window.fresh(2, 0, now));
        assert!(window.fresh(2, 2, now));
        window.exclude(u16::MAX, now + SECOND, now);
        assert!(window.fresh(2, 1, now + SECOND));
        assert!(!window.fresh(2, 0, now + SECOND));
        assert!(!window.fresh(2, 2, now + SECOND));
        assert!(window.fresh(2, 3, now + SECOND));
    }

    #[test]
    fn a_mute_cutoff_expires_at_half_a_turn_or_proven_forward_progress() {
        let now = Instant::now();
        let mut cutoff = Cutoff::default();
        assert!(!cutoff.admit(100, now, true));
        // A silence long enough to restart playout still cannot admit a duplicate.
        assert!(!cutoff.admit(100, now + 6 * SECOND, false));
        assert!(cutoff.admit(600, now + 10 * SECOND, false));
        assert!(cutoff.admit(599, now + 10 * SECOND, false));
        assert!(!cutoff.admit(99, now + 10 * SECOND, false));
        let mut fast = cutoff;
        let half = now + Cutoff::HALF_TURN;
        assert!(!cutoff.admit(100 + 32768, half - SECOND, false));
        assert!(cutoff.admit(100 + 32768, half, false));
        assert!(fast.admit(100 + 32767, half - SECOND, false));
        assert!(fast.admit(100 + 32769, half - SECOND, false));
        assert!(fast.admit(100 + 32770, half - SECOND, false));
    }

    #[test]
    fn local_mute_survives_an_unrelated_join_and_expires_with_the_occupant() -> Result {
        let mut host = room();
        host.join(2, [2; 32])?;
        host.join(3, [3; 32])?;
        let mut guest = Listening::default();
        guest.install(&host.roster, 3, [3; 32], [1; 32], 255)?;
        let now = Instant::now();
        let old = [1, VOICE, 1, 0, 200, 0, 42];
        for inbox in [&mut host.inbox, &mut guest.inbox] {
            assert!(inbox.detach(1, 2, Some((2, true))).is_empty());
            assert!(!inbox.admit(1, &old, now, false));
        }
        host.join(4, [4; 32])?;
        host.confirm(1, host.roster.revision, 255, 0)?;
        guest.install(&host.roster, 3, [3; 32], [1; 32], 255)?;
        assert!(!host.hears(0, 255, 1, 0));
        assert_eq!(guest.speaker(1), None);
        for inbox in [&mut host.inbox, &mut guest.inbox] {
            assert!(inbox.detach(1, 2, Some((2, false))).is_empty());
            assert!(!inbox.admit(1, &old, now, true));
            assert!(inbox.detach(1, 2, Some((2, true))).is_empty());
        }
        host.leave(1);
        assert_eq!(host.join(258, [2; 32])?, 1);
        host.confirm(1, host.roster.revision, 255, 0)?;
        guest.install(&host.roster, 3, [3; 32], [1; 32], 255)?;
        assert!(host.hears(0, 255, 1, 0));
        assert_eq!(guest.speaker(1), Some(258));
        let first = [1, VOICE, 1, 0, 1, 0, 42];
        assert!(host.inbox.admit(1, &first, now, true));
        assert_eq!(guest.unpack(&host.roster.relay(1, &first), now).as_deref(), Some(first.as_slice()));
        Ok(())
    }

    #[test]
    fn old_datagrams_never_become_a_different_players_voice() -> Result {
        let now = Instant::now();
        let mut host = room();
        let mut guest = Listening::default();
        let packet = [1, VOICE, 2, 0x8f, 255, 255, 42];
        host.join(2, [2; 32])?;
        let mut delayed = Vec::<Vec<u8>>::new();
        for id in 3..=303 {
            assert_eq!(host.join(id, [3; 32])?, 2);
            let next = host.roster;
            let fresh = next.relay(2, &packet);
            assert_eq!(fresh.len(), if id == 3 { 7 } else { 11 });
            assert!(guest.unpack(&fresh, now).is_none());
            assert_eq!(guest.install(&next, 2, [2; 32], [1; 32], 4)?, 1);
            assert!(guest.inbox.next().is_none());
            assert_eq!(guest.unpack(&fresh, now).as_deref(), Some(packet.as_slice()));
            for old in delayed.iter().rev() {
                assert!(guest.unpack(old, now).is_none());
            }
            guest.inbox.push(packet.to_vec());
            delayed.push(fresh);
            host.leave(2);
            assert!(host.roster.reused & 4 != 0);
            // Some listeners see a leave separately, others see a replacement immediately.
            if id % 2 == 0 {
                guest.install(&host.roster, 2, [2; 32], [1; 32], 4)?;
                assert!(guest.unpack(delayed.last().unwrap(), now).is_none());
                assert!(guest.inbox.next().is_none());
            }
            assert!(!host.confirm(1, next.revision, 255, 0)?);
            assert!(!host.hears(1, 255, 0, 0));
        }
        Ok(())
    }

    #[test]
    fn both_header_forms_reject_short_oversize_and_invalid_packets() -> Result {
        let now = Instant::now();
        let mut host = room();
        host.join(2, [2; 32])?;
        host.join(3, [3; 32])?;
        let mut guest = Listening::default();
        let mut packet = vec![1, VOICE, 2, 0x8f, 17, 0];
        packet.extend([1; 250]);
        for reused in [false, true] {
            if reused {
                host.leave(2);
                host.join(259, [3; 32])?;
            }
            guest.install(&host.roster, 2, [2; 32], [1; 32], 4)?;
            let wire = host.roster.relay(2, &packet);
            assert_eq!(guest.unpack(&wire, now), Some(packet.clone()));
            for n in 0..=wire.len() - 250 {
                assert!(guest.unpack(&wire[..n], now).is_none());
            }
            for (at, value) in [(0, 0), (1, 4), (2, 0), (2, 1), (2, 3), (2, 8), (2, 136), (3, 16), (3, 32), (3, 64)] {
                let mut bad = wire.clone();
                bad[at] = value;
                assert!(guest.unpack(&bad, now).is_none());
            }
            let mut bad = wire.clone();
            bad[2] ^= EXTENDED;
            assert!(guest.unpack(&bad, now).is_none());
            let mut bad = wire.clone();
            bad.push(1);
            assert!(guest.unpack(&bad, now).is_none());
            if reused {
                let mut bad = wire;
                bad[7] = 0; // same low byte, different occupant
                assert!(guest.unpack(&bad, now).is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn the_loudest_four_are_selected_after_each_listeners_blocks_and_permissions() -> Result {
        let mut table = room();
        for byte in 2_u8..=8 {
            table.join(PeerId::from(byte), [byte; 32])?;
        }
        assert!(table.join(9, [9; 32]).is_err());
        let rev = table.roster.revision;
        for slot in 1..8 {
            table.confirm(slot, rev, 255, 0)?;
        }
        let now = Instant::now();
        for i in 0..6 {
            table.louder(i, i as u8 + 1, now);
        }
        let heard = |table: &mut Table, listener, game| {
            (0..6)
                .filter(|&i| {
                    let louder = table.louder(i, 0, now + Duration::from_millis(199));
                    table.hears(listener, game, i, louder)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(heard(&mut table, 0, 255), [2, 3, 4, 5]);
        assert_eq!(heard(&mut table, 6, 255), [2, 3, 4, 5]);
        assert_eq!(heard(&mut table, 7, 0b011111), [1, 2, 3, 4]);
        table.confirm(6, rev, 255, 1 << 5)?;
        table.confirm(4, rev, 255, 1 << 6)?;
        assert_eq!(heard(&mut table, 6, 255), [0, 1, 2, 3]);
        assert_eq!(heard(&mut table, 7, 255), [2, 3, 4, 5]);
        assert!(heard(&mut table, 7, 0).is_empty());
        table.confirm(7, rev, 0, 0)?;
        assert!(heard(&mut table, 7, 255).is_empty());
        assert!(!table.hears(4, 255, 4, 0));
        assert_eq!(table.louder(0, 0, now + Duration::from_millis(200)), 0);
        assert_eq!(table.louder(5, 0, now + Duration::from_millis(200)), 0b11111);
        Ok(())
    }

    #[test]
    fn each_speaker_keeps_its_latest_32_and_gets_a_turn() {
        let mut inbox = Inbox::default();
        inbox.push(vec![1, VOICE, 3, 0, 0, 0, 1]);
        for n in 0..96 {
            assert_eq!(inbox.push(vec![1, VOICE, 2, 0, n, 0, 1]), n >= 32);
        }
        assert_eq!(inbox.next().unwrap()[4], 64);
        assert_eq!(inbox.next().unwrap()[2], 3);
        for n in 65..96 {
            assert_eq!(inbox.next().unwrap()[4], n);
        }
        assert!(inbox.next().is_none());
        inbox.clear(255);
    }

    #[test]
    fn a_voice_send_leaves_a_full_game_batch_free_including_descriptors() {
        let descriptor = 32;
        let space =
            |limit, free, size, queued| space_for_voice(limit, super::super::GAME_SEND, free, size, queued, descriptor);
        for limit in [400, DATAGRAM, 1400] {
            let minimum = 10 * (limit.min(DATAGRAM) + descriptor) + 260;
            assert!(space(Some(limit), minimum, 260, 0));
            assert!(!space(Some(limit), minimum - 1, 260, 0));
            assert!(!space(Some(limit), minimum, 260, 1));
            assert!(space(Some(limit), minimum + 8 * descriptor, 260, 8));
        }
        assert!(!space(None, 16 * DATAGRAM, 1, 0));
        assert!(!space(Some(255), 16 * DATAGRAM, 256, 0));
        assert!(!space(Some(DATAGRAM), 16 * DATAGRAM, 7, u64::MAX));
    }

    #[test]
    fn a_blocked_send_is_never_polled_again() {
        let mut polls = 0;
        assert!(!try_once(std::future::poll_fn(|_| {
            polls += 1;
            Poll::Pending::<std::result::Result<(), ()>>
        })));
        assert_eq!(polls, 1);
        assert!(!try_once(std::future::ready(Err(()))));
    }

    #[test]
    fn ten_seconds_of_excess_mute_just_that_sender_for_a_minute() {
        let now = Instant::now();
        let mut rate = Rate::default();
        for second in 0..10 {
            let start = now + second * SECOND;
            for _ in 0..60 {
                assert!(rate.admit(start));
            }
            assert!(!rate.admit(start));
            assert!(!rate.admit(start + Duration::from_millis(999)));
        }
        assert!(!rate.admit(now + 10 * SECOND));
        assert!(!rate.admit(now + 69 * SECOND));
        assert!(rate.admit(now + 70 * SECOND));
        let mut occasional = Rate::default();
        for second in (0..20).step_by(2) {
            for _ in 0..60 {
                assert!(occasional.admit(now + second * SECOND));
            }
            assert!(!occasional.admit(now + second * SECOND));
        }
    }
}
