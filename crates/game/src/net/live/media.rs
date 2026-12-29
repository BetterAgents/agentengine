//! The worker never sees a Pipe, admission state or a game object. Close
//! reception and detach the old packets before changing any reliable mask.
use super::super::voice::{Routes, pack, unpack};
use super::{PLAYERS, PeerId};
use agentengine_net::peer::VoiceEnd;
use agentengine_voice::{Line, Packet};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

pub(super) struct Media {
    end: VoiceEnd,
    custom: Option<Arc<dyn Line>>,
    // The short gate also serializes a nonblocking custom send with closing
    // its audience. No transport lock is held while calling the game's code.
    routes: Mutex<Routes>,
    discarded: Mutex<[VecDeque<Packet>; PLAYERS]>,
}

impl Media {
    pub fn new(end: VoiceEnd, custom: Option<Arc<dyn Line>>) -> Self {
        Self { end, custom, routes: Default::default(), discarded: Default::default() }
    }

    pub fn publish(&self, next: Routes) {
        *self.routes.lock().unwrap() = next;
    }

    pub fn close(&self, slot: u8, peer: PeerId) {
        let detached = self.end.set_muted(slot, peer, true);
        self.routes.lock().unwrap().listen &= !(1 << slot);
        // Voice::set clears the ear synchronously. Its next receive pass
        // takes these numbers even on a mute and unmute between two steps.
        let mut pending = VecDeque::new();
        let mut retain = |packet: Packet| {
            if packet.speaker == slot && packet.level <= 15 && (1..=250).contains(&packet.data.len()) {
                if pending.len() == 32 {
                    pending.pop_front();
                }
                pending.push_back(packet);
            }
        };
        if let Some(line) = &self.custom {
            line.clear(slot, &mut retain);
        } else {
            for bytes in detached {
                if let Some(packet) = unpack(&bytes) {
                    retain(packet);
                }
            }
        }
        let mut queues = self.discarded.lock().unwrap();
        let queue = &mut queues[usize::from(slot)];
        queue.append(&mut pending);
        queue.drain(..queue.len().saturating_sub(32));
    }

    pub fn open(&self, slot: u8, peer: PeerId) {
        if self.custom.is_none() {
            self.end.set_muted(slot, peer, false);
        }
    }
}

impl Line for Media {
    fn send(&self, packet: &Packet) -> bool {
        let Ok(routes) = self.routes.try_lock() else { return false };
        let Some(slot) = routes.local else { return false };
        if let Some(line) = &self.custom {
            return routes.audience != 0 && line.send(&Packet { speaker: slot, ..packet.clone() });
        }
        pack(packet, slot).is_some_and(|bytes| self.end.send(&bytes))
    }

    fn next(&self) -> Option<Packet> {
        let routes = self.routes.try_lock().ok()?;
        if routes.listen == 0 {
            return None;
        }
        let packet = match &self.custom {
            Some(line) => line.next()?,
            None => unpack(&self.end.next()?)?,
        };
        let index = usize::from(packet.speaker);
        (index < PLAYERS
            && routes.listen & (1 << index) != 0
            && routes.peers[index] != 0
            && routes.local != Some(packet.speaker))
        .then_some(packet)
    }

    fn clear(&self, speaker: u8, discarded: &mut dyn FnMut(Packet)) {
        if usize::from(speaker) >= PLAYERS {
            return;
        }
        let packets = std::mem::take(&mut self.discarded.lock().unwrap()[usize::from(speaker)]);
        for packet in packets {
            discarded(packet);
        }
    }

    fn loss(&self) -> f32 {
        self.custom.as_ref().map_or_else(|| self.end.loss(), |line| line.loss())
    }
}
