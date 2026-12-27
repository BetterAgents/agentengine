//! One cosmetic effect for one control grant, movement tick, root and registration.
//! Replays never ask the game for effects. A confirmation may arrive before or after local input.
use super::plan::Names;
use super::replicate::Replica;
use super::{Multiplayer, NetId, Owner, PeerId, Plan, Wire};
use agentengine_core::{Result, Tick};
use agentengine_net::stream::malformed;
use agentengine_world::Entity;
use std::collections::VecDeque;

pub(super) const CUE: u8 = 15;
const HISTORY: usize = 128;
type Trigger<G> = Box<dyn Fn(&mut G, &<G as Multiplayer>::Input) -> bool>;
type Confirm<G> = Box<dyn Fn(&mut G, &[u8]) -> Result>;
pub(super) struct Cue<G: Multiplayer> {
    pub schema: String,
    trigger: Trigger<G>,
    apply: Confirm<G>,
}
impl<G: Multiplayer> Plan<G> {
    /// Preview an input effect once for the owner. The host can confirm it for everyone seeing
    /// that root with Step::cue. Use one registration for each effect type.
    pub fn cue<T: Wire>(&mut self, trigger: fn(&G::Input) -> Option<T>, apply: fn(&mut G, T)) -> &mut Self {
        self.cues.push(Cue {
            schema: T::schema(),
            trigger: Box::new(move |g, input| {
                if let Some(value) = trigger(input) {
                    apply(g, value);
                    true
                } else {
                    false
                }
            }),
            apply: Box::new(move |g, bytes| {
                apply(g, super::motion::read::<T>(bytes)?);
                Ok(())
            }),
        });
        self
    }
}

#[derive(Clone)]
pub(crate) struct Effect {
    entity: Entity,
    schema: String,
    bytes: Vec<u8>,
}
impl Effect {
    pub(super) fn packet<G: Multiplayer>(
        &self,
        plan: &Plan<G>,
        names: &Names,
        tick: Tick,
        grant: u32,
    ) -> Result<Option<Vec<u8>>> {
        let Some(&id) = names.get(&self.entity) else { return Ok(None) };
        let index = plan.cues.iter().position(|cue| cue.schema == self.schema).ok_or_else(|| {
            agentengine_core::Fault::new(format!("unregistered cue {}", self.schema))
                .fix("register the effect with plan.cue")
        })?;
        let mut packet = vec![CUE, index as u8];
        grant.write(&mut packet)?;
        tick.0.write(&mut packet)?;
        id.write(&mut packet)?;
        packet.extend(&self.bytes);
        Ok(Some(packet))
    }
}

impl<C> crate::Step<'_, C> {
    /// Confirm one effect of this type for this root and movement tick.
    pub fn cue<T: Wire>(&mut self, entity: Entity, value: T) {
        let mut bytes = Vec::new();
        if let Err(fault) = value.write(&mut bytes) {
            self.told.faults.push(fault);
            return;
        }
        if bytes.len() > 4096 || self.told.effects.len() >= super::messages::LIMIT {
            self.told.faults.push(agentengine_net::stream::full());
            return;
        }
        self.told.effects.push(Effect { entity, schema: T::schema(), bytes });
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Key {
    grant: u32,
    id: NetId,
    tick: Tick,
    index: u8,
}
#[derive(Default)]
pub(super) struct Effects {
    played: VecDeque<Key>,
    pending: VecDeque<(Key, Vec<u8>)>,
}
impl Effects {
    fn remember(&mut self, key: Key) {
        if self.played.len() >= HISTORY {
            self.played.pop_front();
        }
        self.played.push_back(key);
    }
    pub fn preview<G: Multiplayer>(
        &mut self,
        plan: &Plan<G>,
        game: &mut G,
        id: NetId,
        grant: u32,
        tick: Tick,
        input: &G::Input,
    ) {
        for (index, cue) in plan.cues.iter().enumerate() {
            let key = Key { grant, id, tick, index: index as u8 };
            if !self.played.contains(&key) && (cue.trigger)(game, input) {
                self.remember(key);
            }
        }
    }
    pub fn receive<G: Multiplayer>(&mut self, plan: &Plan<G>, replica: &Replica, mut bytes: &[u8]) -> Result {
        let key = Key {
            index: u8::read(&mut bytes)?,
            grant: u32::read(&mut bytes)?,
            tick: Tick(u64::read(&mut bytes)?),
            id: u64::read(&mut bytes)?,
        };
        if key.index as usize >= plan.cues.len() || !replica.local.contains_key(&key.id) || bytes.len() > 4096 {
            return Err(malformed());
        }
        if !self.played.contains(&key) && self.pending.len() < HISTORY {
            self.pending.push_back((key, bytes.to_vec()));
        }
        Ok(())
    }
    pub fn play<G: Multiplayer>(
        &mut self,
        plan: &Plan<G>,
        game: &mut G,
        peer: PeerId,
        replica: &Replica,
        shown: u64,
    ) -> Result {
        let mut keep = VecDeque::new();
        while let Some((key, value)) = self.pending.pop_front() {
            let Some(&e) = replica.local.get(&key.id) else { continue };
            if self.played.contains(&key) {
                continue;
            }
            let local = game.world().and_then(|w| w.get::<Owner>(e)) == Some(&Owner(peer));
            if !local && key.tick.0 > shown {
                keep.push_back((key, value));
                continue;
            }
            (plan.cues[key.index as usize].apply)(game, &value)?;
            self.remember(key);
        }
        self.pending = keep;
        Ok(())
    }
}
