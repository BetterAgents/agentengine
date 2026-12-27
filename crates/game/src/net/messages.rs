//! Typed one-way events and ordered guest requests. No remote method names or embedded identities.
use super::plan::Names;
use super::{Multiplayer, NetId, Owner, PeerId, Plan, Wire};
use agentengine_core::{Fault, Result};
use agentengine_net::stream::malformed;
use agentengine_world::{Entity, World};
use std::any::{TypeId, type_name};
use std::collections::VecDeque;

pub(super) const REQUEST: u8 = 10;
pub(super) const RECEIPT: u8 = 11;
pub(super) const EVENT: u8 = 12;
pub(super) const CHANGES: u8 = 13;
pub(super) const GRANT: u8 = 14;
pub(super) const LIMIT: usize = 32;
const MAX_MESSAGE: usize = 4096;

/// Which guests should see this confirmed effect. The host already handled it in its step.
#[derive(Clone, Copy)]
pub enum Audience {
    All,
    One(PeerId),
    Seeing(Entity),
}

/// Host-provided identity and allowed targets for a request. Recheck game rules inside the step.
pub struct Sender<'a> {
    pub peer: PeerId,
    pub request: u64,
    pub(super) names: &'a Names,
    pub(super) world: Option<&'a World>,
}
impl Sender<'_> {
    pub fn entity(&self, id: NetId) -> Result<Entity> {
        self.names
            .iter()
            .find_map(|(&entity, &number)| (number == id).then_some(entity))
            .filter(|entity| self.world.is_some_and(|w| w.contains(*entity)))
            .ok_or_else(|| Fault::new(format!("root {id} is not visible")).fix("choose a currently visible root"))
    }
    pub fn owned(&self, id: NetId) -> Result<Entity> {
        let entity = self.entity(id)?;
        if self.world.and_then(|w| w.get::<Owner>(entity)) == Some(&Owner(self.peer)) {
            return Ok(entity);
        }
        Err(Fault::new(format!("player {} does not own root {id}", self.peer)).fix("choose a root owned by the sender"))
    }
}

type Decision<G> = Box<dyn FnOnce(&G, Sender<'_>) -> Result<<G as crate::Game>::Command>>;
type Decode<G> = Box<dyn Fn(&[u8]) -> Result<Decision<G>>>;
type Apply<G> = Box<dyn Fn(&mut G, &[u8]) -> Result>;

pub(super) struct Request<G: Multiplayer> {
    pub name: &'static str,
    pub schema: String,
    ty: TypeId,
    decode: Decode<G>,
}

fn read<T: Wire>(mut bytes: &[u8]) -> Result<T> {
    if bytes.len() > MAX_MESSAGE {
        return Err(malformed());
    }
    let value = T::read(&mut bytes)?;
    if !bytes.is_empty() {
        return Err(malformed());
    }
    Ok(value)
}

impl<G: Multiplayer> Request<G> {
    pub fn new<T: Wire>(check: fn(&G, Sender<'_>, T) -> Result<G::Command>) -> Self {
        Self {
            name: type_name::<T>(),
            schema: T::schema(),
            ty: TypeId::of::<T>(),
            decode: Box::new(move |bytes| {
                let value = read::<T>(bytes)?;
                Ok(Box::new(move |game, sender| check(game, sender, value)))
            }),
        }
    }
}

pub(super) struct Event<G: Multiplayer> {
    pub name: &'static str,
    pub schema: String,
    ty: TypeId,
    apply: Apply<G>,
}
impl<G: Multiplayer> Event<G> {
    pub fn new<T: Wire>(apply: fn(&mut G, T)) -> Self {
        Self {
            name: type_name::<T>(),
            schema: T::schema(),
            ty: TypeId::of::<T>(),
            apply: Box::new(move |game, bytes| {
                apply(game, read::<T>(bytes)?);
                Ok(())
            }),
        }
    }
}

/// Emitted once during an authoritative step. Its registered type selects the handler.
#[derive(Clone)]
pub(crate) struct Emitted {
    audience: Audience,
    ty: TypeId,
    name: &'static str,
    bytes: Vec<u8>,
}
impl Emitted {
    pub(crate) fn new<T: Wire>(audience: Audience, value: T) -> Result<Self> {
        let mut bytes = Vec::new();
        value.write(&mut bytes)?;
        if bytes.len() > MAX_MESSAGE {
            return Err(too_large());
        }
        Ok(Self { audience, ty: TypeId::of::<T>(), name: type_name::<T>(), bytes })
    }
    pub(super) fn packet<G: Multiplayer>(
        &self,
        plan: &Plan<G>,
        peer: PeerId,
        names: &Names,
    ) -> Result<Option<Vec<u8>>> {
        let index = plan.events.iter().position(|e| e.ty == self.ty).ok_or_else(|| unregistered("event", self.name))?;
        let allowed = match self.audience {
            Audience::All => true,
            Audience::One(to) => to == peer,
            Audience::Seeing(entity) => names.contains_key(&entity),
        };
        if !allowed {
            return Ok(None);
        }
        let mut out = vec![EVENT, index as u8];
        out.extend(&self.bytes);
        Ok(Some(out))
    }
}
fn too_large() -> Fault {
    Fault::new("a network request or event exceeds 4096 bytes").fix("send a short id and keep assets in the local game")
}
fn unregistered(what: &str, name: &str) -> Fault {
    Fault::new(format!("unregistered {what} `{name}`")).fix(format!("use plan.{what}::<...> in Multiplayer::network"))
}

/// The host admitted the request as a command. The game can still refuse it at execution time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    Pending,
    Admitted,
    Refused,
}

#[derive(Default)]
pub(super) struct Requests {
    next: u64,
    receipts: VecDeque<(u64, Receipt)>,
}
impl Requests {
    pub fn send<G: Multiplayer, T: Wire>(
        &mut self,
        plan: &Plan<G>,
        grant: u32,
        value: &T,
        send: impl FnOnce(Vec<u8>) -> Result,
    ) -> Result<u64> {
        let index = plan
            .requests
            .iter()
            .position(|r| r.ty == TypeId::of::<T>())
            .ok_or_else(|| unregistered("request", type_name::<T>()))?;
        let number = self.next.checked_add(1).ok_or_else(malformed)?;
        let mut out = vec![REQUEST, index as u8];
        grant.write(&mut out)?;
        number.write(&mut out)?;
        value.write(&mut out)?;
        if out.len() > MAX_MESSAGE + 14 {
            return Err(too_large());
        }
        if self.receipts.len() >= 128 && self.receipts.front().is_some_and(|r| r.1 == Receipt::Pending) {
            return Err(agentengine_net::stream::full());
        }
        send(out)?;
        if self.receipts.len() >= 128 {
            self.receipts.pop_front();
        }
        self.receipts.push_back((number, Receipt::Pending));
        self.next = number;
        Ok(number)
    }
    pub fn status(&self, id: u64) -> Option<Receipt> {
        self.receipts.iter().find(|r| r.0 == id).map(|r| r.1)
    }
    pub fn receive(&mut self, mut bytes: &[u8]) -> Result {
        let id = u64::read(&mut bytes)?;
        let admitted = read::<bool>(bytes)?;
        let entry = self.receipts.iter_mut().find(|r| r.0 == id).ok_or_else(malformed)?;
        entry.1 = if admitted { Receipt::Admitted } else { Receipt::Refused };
        Ok(())
    }
}

pub(super) fn event<G: Multiplayer>(game: &mut G, plan: &Plan<G>, mut bytes: &[u8]) -> Result {
    let index = u8::read(&mut bytes)?;
    let event = plan.events.get(index as usize).ok_or_else(malformed)?;
    (event.apply)(game, bytes)
}

pub(super) struct Inbox<G: Multiplayer> {
    received: u64,
    pending: VecDeque<(u64, u32, Decision<G>)>,
    pub replies: Vec<Vec<u8>>,
}
impl<G: Multiplayer> Inbox<G> {
    pub fn new() -> Self {
        Self { received: 0, pending: VecDeque::new(), replies: Vec::new() }
    }
    pub fn receive(&mut self, plan: &Plan<G>, mut bytes: &[u8]) -> Result {
        if u8::read(&mut bytes)? != REQUEST {
            return Err(malformed());
        }
        let index = u8::read(&mut bytes)?;
        let grant = u32::read(&mut bytes)?;
        let number = u64::read(&mut bytes)?;
        if number == 0 {
            return Err(malformed());
        }
        if number <= self.received {
            return Ok(());
        }
        if self.received.checked_add(1) != Some(number) || self.pending.len() >= LIMIT {
            return Err(malformed());
        }
        let request = plan.requests.get(index as usize).ok_or_else(malformed)?;
        let value = (request.decode)(bytes)?;
        self.pending.push_back((number, grant, value));
        self.received = number;
        Ok(())
    }
    pub fn decide(
        &mut self,
        game: &G,
        peer: PeerId,
        grant: u32,
        names: &Names,
        commands: &mut Vec<G::Command>,
    ) -> Result {
        for (number, sent, check) in self.pending.drain(..) {
            let sender = Sender { peer, request: number, names, world: game.world() };
            let accepted = if grant == sent
                && let Ok(command) = check(game, sender)
            {
                commands.push(command);
                true
            } else {
                false
            };
            let mut answer = vec![RECEIPT];
            number.write(&mut answer)?;
            accepted.write(&mut answer)?;
            self.replies.push(answer);
        }
        Ok(())
    }
}
