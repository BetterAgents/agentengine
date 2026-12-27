use super::{HOST, Multiplayer, PLAYERS, PeerId};
use crate::host::Host;
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::{History, Inputs, SNAPSHOT, decode, encode};
use std::collections::BTreeMap;

pub(super) fn absent(id: PeerId) -> Fault {
    Fault::new(format!("no player {id} in the room")).fix("use a connected player number, starting at 1 for the host")
}

pub(super) fn sample<G: Multiplayer>(session: &mut Session<G>, id: PeerId) -> Result<G::Input> {
    session.prepare_input()?;
    let input = session.state.game.input(id, &session.controls);
    G::validate(&input)?;
    Ok(input)
}

/// The only path to the simulation. Connections are identified before packets are inspected.
pub(super) struct Authority<G: Multiplayer> {
    pub inputs: BTreeMap<PeerId, Inputs<G::Input>>,
    joining: Vec<PeerId>,
    local: History<G::Input>,
}

impl<G: Multiplayer> Authority<G> {
    pub fn new() -> Result<Self> {
        let mut room = Self { inputs: BTreeMap::new(), joining: Vec::new(), local: History::new(HOST) };
        room.admit(HOST, Tick(1))?;
        Ok(room)
    }
    pub fn admit(&mut self, id: PeerId, first: Tick) -> Result {
        if id == 0 || self.inputs.contains_key(&id) || self.inputs.len() >= PLAYERS {
            return Err(Fault::new(format!("cannot admit player {id}"))
                .fix(format!("use a new player number and at most {PLAYERS} active players")));
        }
        self.inputs.insert(id, Inputs::new(id, first));
        self.joining.push(id);
        Ok(())
    }
    pub fn receive(&mut self, id: PeerId, packet: &[u8]) -> Result {
        self.inputs
            .get_mut(&id)
            .ok_or_else(|| absent(id))?
            .accept(packet, G::validate)
            .map_err(|f| Fault { cause: format!("input of player {id}: {}", f.cause), ..f })
    }
    pub fn step(&mut self, host: &mut Host<G>) -> Result {
        let tick = host.session.tick.next();
        let packet = self.local.packet(tick, sample(&mut host.session, HOST)?)?;
        self.receive(HOST, &packet)?;
        self.joining.sort_unstable();
        let mut commands: Vec<_> = self.joining.drain(..).filter_map(G::joined).collect();
        for (&peer, queue) in &mut self.inputs {
            if let Some(input) = queue.resolve(tick, G::missing)? {
                commands.push(G::command(peer, input));
            }
        }
        host.step_from(Some(commands));
        if let Some(fault) = &host.session.broken {
            return Err(fault.clone());
        }
        Ok(())
    }
}

pub(super) fn snapshot<G: Multiplayer>(session: &Session<G>, peer: PeerId) -> Result<Vec<u8>> {
    encode(SNAPSHOT, session.tick, &session.state.game.view_for(peer))
}

pub(super) struct Client<G: Multiplayer> {
    pub id: PeerId,
    pub history: History<G::Input>,
    pub confirmed: Option<Tick>,
    pub obsolete: u64,
}

impl<G: Multiplayer> Client<G> {
    pub fn new(id: PeerId) -> Self {
        Self { id, history: History::new(id), confirmed: None, obsolete: 0 }
    }
    pub fn input(&mut self, session: &mut Session<G>, target: Tick) -> Result<Vec<u8>> {
        let input = sample(session, self.id)?;
        let packet = self.history.packet(target, input)?;
        session.controls.end_tick();
        Ok(packet)
    }
    pub fn receive(&mut self, session: &mut Session<G>, packet: &[u8]) -> Result {
        let (tick, view) = decode::<G::View>(SNAPSHOT, packet)?;
        if self.confirmed.is_some_and(|old| old >= tick) {
            self.obsolete += 1;
            return Ok(());
        }
        session.state.game.apply(self.id, view)?;
        session.presented(tick);
        self.confirmed = Some(tick);
        Ok(())
    }
}
