//! Voice has its own clock and queues. Only membership and permission changes
//! cross the game thread. Neither a peer number nor a slot is a durable identity.
use super::{Hears, Multiplayer, Owner, PLAYERS, PeerId};
use crate::{Place, sound::place_of};
use agentengine_voice::Packet;
use agentengine_world::Entity;

#[cfg(not(feature = "packaged"))]
mod check;
mod output;
#[cfg(not(feature = "packaged"))]
pub(crate) mod trial;
pub(crate) use output::Output;

/// One picture's local routing decisions. Speech itself goes directly from
/// the worker to the live inputs, independently of pictures and ticks.
pub(crate) struct Voices {
    pub output: Output,
    pub peers: [PeerId; PLAYERS],
    pub active: u8,
    pub hearing: Hearing,
    pub gain: f32,
    pub duck_db: f32,
    pub peak: f32,
    /// The change of the music for the own microphone. 0 while this player is silent.
    pub talk_db: f32,
}

/// A change of the music from the settings.
pub(crate) fn duck(db: f32) -> f32 {
    if db.is_finite() { db.clamp(-90., 0.) } else { 0. }
}

/// Local microphone permission in the current room. Joining never asks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Consent {
    /// Waiting for a physical talk press.
    #[default]
    Idle,
    /// Waiting for the player's answer.
    Asking,
    /// Waiting for the operating system while the key is held.
    Pending,
    /// The player opted in. Capture still needs the talk key to arm it.
    Allowed,
    /// The operating system said yes after the talk key was released. The next press opens the microphone.
    Ready,
    /// Declined or unavailable. Listening remains enabled.
    Denied,
}

/// The host's current decision for a trusted media transport. Zero entries
/// are vacant. A slot number is meaningful only for the indicated occupant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Routes {
    /// Full, room-local membership numbers by slot. Slot zero is the host.
    pub peers: [PeerId; PLAYERS],
    /// This player's slot, or None when the room closes.
    pub local: Option<u8>,
    /// Receive only these speakers, one bit per slot.
    pub listen: u8,
    /// Send only to these listeners, one bit per slot.
    pub audience: u8,
    /// Monotonic roster revision. Restarts in each new room.
    pub revision: u64,
}

/// A game that transports its own media must authenticate each occupant,
/// enforce these directions before forwarding, and reject packets still in
/// flight after revocation, replacement or leave. The host is trusted.
/// Implement [agentengine_voice::Line::clear] for any buffered packets.
pub trait RoomLine: agentengine_voice::Line {
    /// Apply synchronously. Empty masks close delivery. An error leaves it closed.
    fn routes(&self, routes: Routes) -> agentengine_core::Result;
}

/// One listener's settings for the current occupants, in transport slot order.
/// Muting doesn't lose the slider setting. Blocking also closes the reverse path.
#[derive(Clone, Copy)]
pub(super) struct Mix {
    pub muted: u8,
    pub blocked: u8,
    pub volume: [f32; PLAYERS],
}

impl Default for Mix {
    fn default() -> Self {
        Self { muted: 0, blocked: 0, volume: [1.; PLAYERS] }
    }
}

impl Mix {
    pub fn replace(&mut self, slot: usize, blocked: bool) {
        let bit = 1 << slot;
        self.muted &= !bit;
        self.blocked = (self.blocked & !bit) | (u8::from(blocked) << slot);
        self.volume[slot] = 1.;
    }

    pub fn listen(&self, peers: &[PeerId; PLAYERS], local: PeerId) -> u8 {
        let mut mask = 0;
        for (slot, &peer) in peers.iter().enumerate() {
            if peer != 0 && peer != local && self.volume[slot] > 0. {
                mask |= 1 << slot;
            }
        }
        mask & !self.muted & !self.blocked
    }
}

/// Resolve both ends in this copy of the world. The host uses this for the
/// forwarding ceiling. Each playing peer also asks its own game for placement.
#[derive(Clone, Copy, Default)]
pub(crate) struct Hearing {
    pub ear: Option<Place>,
    pub listener: Option<Entity>,
    pub range: f32,
    pub metre: f32,
    pub sources: [Option<Place>; PLAYERS],
    // Local entities keep a moving source's path across pictures. They
    // have no meaning in another replica and never cross the network.
    pub by: [Option<Entity>; PLAYERS],
}

impl Hearing {
    pub fn mask(&self) -> u8 {
        let mut mask = 0;
        for (slot, place) in self.sources.iter().enumerate() {
            if place.is_some() {
                mask |= 1 << slot;
            }
        }
        mask
    }

    /// The routes in `open` close at the range. Another one opens a little
    /// inside, so that a player on the line does not switch it all the time.
    pub fn for_player<G: Multiplayer>(
        game: &G,
        peers: &[PeerId; PLAYERS],
        listener: PeerId,
        range: f32,
        open: u8,
    ) -> Self {
        if listener == 0 || !peers.contains(&listener) {
            return Self::default();
        }
        let ear = std::cell::OnceCell::new();
        let mut by = [None; PLAYERS];
        let sources = std::array::from_fn(|slot| {
            let speaker = peers[slot];
            if speaker == 0 || speaker == listener {
                return None;
            }
            match game.hears(speaker, listener) {
                Hears::No => None,
                Hears::Plain => Some(Place::Everywhere),
                Hears::At(entity) => {
                    let world = game.world().filter(|world| world.contains(entity))?;
                    let at = place_of(world, entity);
                    let (_, ear, metre) = (*ear.get_or_init(|| {
                        let (id, ear) = position(game, listener)?;
                        Some((id, ear, units(game, matches!(ear, Place::Flat(_)))))
                    }))?;
                    let distance = match (at, ear) {
                        (Place::At(a), Place::At(b)) => (a - b).length(),
                        (Place::Flat(a), Place::Flat(b)) => (a - b).length(),
                        _ => return None,
                    };
                    let reach = range * metre * if open & (1 << slot) != 0 { 1. } else { 0.95 };
                    (metre > 0. && reach.is_finite() && distance < f64::from(reach)).then(|| {
                        by[slot] = Some(entity);
                        at
                    })
                }
            }
        });
        let anchor = ear.into_inner().flatten();
        let metre = anchor.map_or(1., |(_, _, unit)| unit);
        Self {
            ear: anchor.map(|(_, place, _)| place),
            listener: anchor.map(|(id, _, _)| id),
            range: range * metre,
            metre,
            sources,
            by,
        }
    }
}

// A game may have several owned entities or a camera far above the player.
// Never guess between roots or use a different player's anchor.
fn position<G: Multiplayer>(game: &G, listener: PeerId) -> Option<(Entity, Place)> {
    let world = game.world()?;
    let entity = if let Hears::At(explicit) = game.hears(listener, listener) {
        explicit
    } else if let Some(anchor) = game.map_anchor(listener) {
        anchor
    } else {
        let mut owned = world.all::<Owner>().filter(|(_, owner)| owner.0 == listener);
        let (first, _) = owned.next()?;
        if owned.next().is_some() {
            return None;
        }
        first
    };
    if !world.contains(entity) || world.get::<Owner>(entity).is_some_and(|owner| owner.0 != listener) {
        return None;
    }
    let at = place_of(world, entity);
    (at != Place::Everywhere).then_some((entity, at))
}

// The authority may have no camera. Distances come from the matching
// physics world, never a guest's zoom. Unscaled worlds use metres directly.
fn units(game: &dyn agentengine_reflect::Reflect, flat: bool) -> f32 {
    let scale = |part: &dyn agentengine_reflect::Reflect| -> Option<f32> {
        #[cfg(feature = "physics")]
        if !flat {
            return Some(part.as_any()?.downcast_ref::<agentengine_physics::Physics>()?.unit);
        }
        #[cfg(feature = "physics-flat")]
        if flat {
            return Some(part.as_any()?.downcast_ref::<agentengine_physics::Physics2>()?.unit);
        }
        let _ = (part, flat);
        None
    };
    let mut found = scale(game);
    game.each_part(&mut |part| {
        found = found.or_else(|| scale(part.item));
        if found.is_none() {
            part.item.each_part(&mut |inner| found = found.or_else(|| scale(inner.item)));
        }
    });
    found.unwrap_or(1.)
}

/// Only the six-byte form reaches the codec. The transport checks the
/// authenticated sender and strips any generation on the way in.
pub(super) fn unpack(bytes: &[u8]) -> Option<Packet> {
    let &[1, agentengine_net::VOICE, speaker, flags, lo, hi, ref data @ ..] = bytes else { return None };
    if usize::from(speaker) >= PLAYERS || flags & 0x70 != 0 || !(1..=250).contains(&data.len()) {
        return None;
    }
    Some(Packet {
        speaker,
        level: flags & 15,
        last: flags & 128 != 0,
        number: u16::from_le_bytes([lo, hi]),
        data: data.to_vec(),
    })
}

pub(super) fn pack(packet: &Packet, slot: u8) -> Option<Vec<u8>> {
    if usize::from(slot) >= PLAYERS || packet.level > 15 || !(1..=250).contains(&packet.data.len()) {
        return None;
    }
    let mut out = Vec::with_capacity(6 + packet.data.len());
    out.extend([1, agentengine_net::VOICE, slot, packet.level | (u8::from(packet.last) << 7)]);
    out.extend(packet.number.to_le_bytes());
    out.extend(&packet.data);
    Some(out)
}

#[cfg(all(test, not(feature = "packaged")))]
pub(super) mod tests;

#[cfg(test)]
mod wire {
    use super::*;

    #[test]
    fn speaker_numbers_are_slots_and_only_the_bounded_codec_form_reaches_the_listener() {
        let mut packet = Packet { speaker: 2, level: 15, last: true, number: 0x1234, data: vec![7; 250] };
        let mut bytes = pack(&packet, 2).unwrap();
        assert_eq!(&bytes[..6], &[1, 40, 2, 143, 52, 18]);
        assert_eq!(unpack(&bytes), Some(packet.clone()));
        for n in 0..=6 {
            assert!(unpack(&bytes[..n]).is_none());
        }
        for (index, value) in [(0, 0), (1, 41), (2, 8), (2, 130), (3, 16), (3, 32), (3, 64)] {
            let mut bad = bytes.clone();
            bad[index] = value;
            assert!(unpack(&bad).is_none());
        }
        bytes.push(0);
        assert!(unpack(&bytes).is_none());
        packet.data.push(0);
        assert!(pack(&packet, 2).is_none());
    }

    #[test]
    fn listen_excludes_absent_self_muted_blocked_and_zero_gain_until_replacement() {
        let mut peers = [1, 300, 4, 5, 6, 0, 0, 700];
        let mut mix = Mix { muted: 4, blocked: 8, ..Default::default() };
        mix.volume[4] = 0.;
        assert_eq!(mix.listen(&peers, 300), 129);
        peers[2] = 900;
        mix.replace(2, false);
        assert_eq!(mix.listen(&peers, 300), 133);
        mix.replace(2, true);
        assert_eq!(mix.listen(&peers, 300), 129);
    }
}
