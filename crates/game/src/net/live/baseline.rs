//! A private, atomic baseline. Only a fully built replica can acknowledge a revision.
use super::{
    Client, HOST, Multiplayer, Outgoing, PeerId, Plan, Session, Wire, identity, malformed,
    same_mods::{self, Shared},
};
use crate::{Start, files::Files};
use agentengine_core::{Result, Tick};
use agentengine_net::{DATAGRAM, SNAPSHOT, stream::FRAME, take};

fn frame(out: &mut Vec<u8>, bytes: &[u8]) -> Result {
    if bytes.is_empty() || bytes.len() > FRAME {
        return Err(malformed());
    }
    (bytes.len() as u32).write(out)?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn part<'a>(bytes: &mut &'a [u8], max: usize) -> Result<&'a [u8]> {
    let n = u32::read(bytes)? as usize;
    if n == 0 || n > max {
        return Err(malformed());
    }
    take(bytes, n)
}

pub(super) fn encode(
    id: PeerId,
    serial: u32,
    seed: u64,
    tick: Tick,
    mods: &[Shared],
    view: Outgoing,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    id.write(&mut out)?;
    serial.write(&mut out)?;
    seed.write(&mut out)?;
    tick.0.write(&mut out)?;
    if view.reliable.len() > 1 || !(1..=2).contains(&view.datagrams.len()) {
        return Err(malformed());
    }
    // Bit zero is the original changes flag. Rooms without a map or mods keep the same bytes.
    let flags = u8::from(!view.reliable.is_empty()) | (u8::from(view.map.is_some()) << 1);
    (flags | (u8::from(!mods.is_empty()) << 2)).write(&mut out)?;
    if !mods.is_empty() {
        same_mods::write(mods, &mut out)?;
    }
    if let Some(hash) = view.map {
        hash.write(&mut out)?;
    }
    for packet in view.reliable.into_iter().chain(view.datagrams) {
        frame(&mut out, &packet)?;
    }
    Ok(out)
}

/// Keep this session private until all fields, references and owner data have been applied. The text tells the player of
/// the code that runs at the host.
pub(super) fn open<G: Multiplayer>(
    mut bytes: &[u8],
    plan: &Plan<G>,
    own: &identity::Own,
    scene: Option<&str>,
) -> Result<(u32, Client<G>, Session<G>, Option<String>)> {
    let id = PeerId::read(&mut bytes)?;
    let serial = u32::read(&mut bytes)?;
    let seed = u64::read(&mut bytes)?;
    let tick = Tick(u64::read(&mut bytes)?);
    if id <= HOST || serial == 0 || tick.0 > super::LAST_TICK {
        return Err(malformed());
    }
    let flags = u8::read(&mut bytes)?;
    if flags > 7 {
        return Err(malformed());
    }
    let mods = if flags & 4 != 0 { same_mods::read(&mut bytes)? } else { Vec::new() };
    let (base, outside) = own.pick(&mods)?;
    #[cfg(feature = "mods")]
    let _tables = base.tables();
    let map = (flags & 2 != 0).then(|| u64::read(&mut bytes)).transpose()?;
    let changes = if flags & 1 != 0 {
        let ops = part(&mut bytes, FRAME)?;
        if ops.first() != Some(&super::messages::CHANGES) || ops.get(1..9) != Some(tick.0.to_le_bytes().as_slice()) {
            return Err(malformed());
        }
        Some(ops)
    } else {
        None
    };
    let view = part(&mut bytes, DATAGRAM)?;
    if view.get(1) != Some(&SNAPSHOT) {
        return Err(malformed());
    }
    let motor = if bytes.is_empty() {
        None
    } else {
        let packet = part(&mut bytes, DATAGRAM)?;
        if packet.get(1) != Some(&super::super::motion::OWNER)
            || packet.get(2..10) != Some(tick.0.to_le_bytes().as_slice())
        {
            return Err(malformed());
        }
        Some(packet)
    };
    if !bytes.is_empty() {
        return Err(malformed());
    }
    let mut start = Start::new(seed, scene, base, &Default::default());
    let mut game = G::replica(&mut start, id)?;
    if let Some(fault) = start.faults.into_iter().next() {
        return Err(fault);
    }
    plan.check_replica(&mut game)?;
    let mut session = Session::around(game, base.clone(), identity::settings::<G>(base))?;
    session.root = base.folder.clone();
    session.files = Files::none();
    session.seed = seed;
    session.begins(scene);
    session.keep_apart();
    session.controls.resize(session.settings.size, session.settings.canvas.into());
    session.read_bindings();
    plan.check(&session)?;
    let mut client = Client::new(id);
    client.check_map(&session, map)?;
    if let Some(ops) = changes {
        client.control(&mut session, plan, ops)?;
    }
    client.receive(&mut session, plan, view)?;
    if let Some(packet) = motor {
        client.receive(&mut session, plan, packet)?;
    }
    if client.confirmed != Some(tick) || client.obsolete != 0 || !client.early.is_empty() {
        return Err(malformed());
    }
    client.finish(&mut session, plan, tick, 0)?;
    identity::tell(&mut session, outside);
    let note = same_mods::for_guest(&mods);
    if let Some(note) = &note {
        session.note(note);
    }
    Ok((serial, client, session, note))
}
