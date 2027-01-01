#[cfg(feature = "p2p")]
use super::Room;
use super::*;
#[cfg(feature = "physics")]
mod blocks;
#[cfg(feature = "mods")]
pub(super) mod coded;
mod crew;
mod crowds;
mod figures;
#[cfg(feature = "p2p")]
pub(super) mod live;
mod maps;
#[cfg(all(feature = "p2p", feature = "mods"))]
mod mods;
mod prediction;
#[cfg(all(feature = "p2p", any(feature = "mods", feature = "voice")))]
#[allow(dead_code, reason = "with voice alone or mods alone some of it has no use")]
#[path = "../../../net/src/peer/tests/relay.rs"]
pub(super) mod relay;
mod replication;
use crate::prelude::*;

message! {
    #[derive(Clone, Default, PartialEq)]
    pub(super) struct Drive { axis:i8, edge:bool }
}
message! {
    pub(super) struct Positions { x:[i32; PLAYERS], edges:u32 }
}

#[derive(Clone, Default, Reflect)]
pub(super) struct Line {
    pub(super) x: [i32; PLAYERS],
    edges: u32,
    pub(super) joined: Vec<PeerId>,
    steps: u32,
    local: PeerId,
}

#[derive(Clone, Reflect)]
pub(super) enum Command {
    Join(PeerId),
    Move { peer: PeerId, axis: i8, edge: bool },
}

impl Game for Line {
    const NAME: &str = "line";
    type Command = Command;
    fn settings(settings: &mut crate::Settings) {
        settings.bindings.action("hop", ["space"]);
        #[cfg(feature = "mods")]
        {
            settings.mods.files = true;
        }
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self { local: HOST, ..Self::default() })
    }
    fn controls(&self, _: &Controls, _: &mut Vec<Command>) {
        panic!("sampled ordinary controls as well as network input");
    }
    fn step(&mut self, step: &mut Step<Command>) {
        assert_eq!(self.local, HOST, "a replica ran gameplay");
        self.steps += 1;
        step.keep("steps", self.steps);
        let mut previous = 0;
        for command in step.commands {
            match *command {
                Command::Join(id) => {
                    assert_eq!(previous, 0);
                    self.joined.push(id);
                }
                Command::Move { peer, axis, edge } => {
                    assert!(self.joined.contains(&peer));
                    assert!(peer > previous, "out of order or duplicate movement");
                    previous = peer;
                    self.x[peer as usize - 1] += i32::from(axis);
                    self.edges += u32::from(edge);
                }
            }
        }
    }
}

impl Multiplayer for Line {
    type Input = Drive;
    type View = Positions;
    fn input(&self, peer: PeerId, c: &Controls) -> Drive {
        assert_eq!(self.local, peer);
        Drive { axis: i8::from(c.held("right")) - i8::from(c.held("left")), edge: c.pressed("hop") }
    }
    fn validate(input: &Drive) -> Result {
        if (-1..=1).contains(&input.axis) { Ok(()) } else { Err(Fault::new("bad axis").fix("stay between -1 and 1")) }
    }
    fn missing(last: Option<&Drive>, n: u32) -> Drive {
        Drive { axis: last.filter(|_| n <= 3).map_or(0, |d| d.axis), edge: false }
    }
    fn joined(id: PeerId) -> Option<Command> {
        Some(Command::Join(id))
    }
    fn command(peer: PeerId, d: Drive) -> Command {
        Command::Move { peer, axis: d.axis, edge: d.edge }
    }
    fn replica(_: &mut Start, peer: PeerId) -> Result<Self> {
        Ok(Self { local: peer, ..Self::default() })
    }
    fn view_for(&self, _: PeerId) -> Positions {
        Positions { x: self.x, edges: self.edges }
    }
    fn apply(&mut self, peer: PeerId, view: Positions) -> Result {
        assert_eq!(self.local, peer);
        (self.x, self.edges) = (view.x, view.edges);
        Ok(())
    }
}

#[test]
fn opposing_inputs_move_once_and_replay_offline() -> Result {
    let run = |duplicate| -> Result<Vec<u8>> {
        let link = Conditions { duplicate, ..Default::default() };
        let mut room = NetPlay::<Line>::with(7, 2, Network { to_host: link, to_guest: link, lead: None })?;
        room.hold(1, "left")?.hold(2, "right")?.press(2, "space")?.step(60)?;
        room.release(1, "left")?.release(2, "right")?.step(1)?;
        assert_eq!(room.tick(), Tick(61));
        for id in [1, 2] {
            let player = room.peer(id)?;
            assert_eq!(&player.game().x[..2], [-60, 60]);
            assert_eq!(player.get("edges")?, 1.);
        }
        assert_eq!(room.peer(1)?.game().joined, [1, 2]);
        assert_eq!(room.peer(1)?.game().steps, 61);
        assert_eq!(room.peer(2)?.game().steps, 0);
        assert!(room.peer(2)?.game().joined.is_empty());
        assert_eq!(room.stats(2)?.input.applied, 61);
        assert_eq!(room.stats(2)?.input.duplicate, if duplicate > 0. { 61 } else { 0 });
        assert_eq!(room.stats(2)?.obsolete_snapshots, if duplicate > 0. { 61 } else { 0 });
        room.check()?;
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("room.replay");
        room.record(&file)?;
        Ok(std::fs::read(file)?)
    };
    let bytes = run(0.)?;
    assert_eq!(bytes, run(1.)?);
    let replay = agentengine_sim::Replay::from_bytes(&bytes)?;
    let check = agentengine_sim::check::<crate::State<Line>>(&replay)?;
    assert_eq!(check.compared, 62);
    assert_eq!(check.difference, None);
    Ok(())
}

#[test]
fn guest_sees_only_delivered_samples() -> Result {
    let mut room = NetPlay::<Line>::with(3, 3, Network::rtt(100))?;
    room.hold(2, "right")?.step(5)?;
    assert_eq!(room.peer(1)?.game().x[1], 0);
    room.step(1)?;
    assert_eq!(room.peer(1)?.game().x[1], 1);
    assert_eq!(room.peer(2)?.game().x[1], 0);
    assert_eq!(room.until(3, 10, |line| line.x[1] > 0)?, 3);
    assert_eq!(room.peer(3)?.tick(), Tick(6));
    assert_eq!(room.stats(3)?.confirmed, Tick(6));
    room.release(2, "right")?.step(8)?;
    assert_eq!(room.peer(2)?.game().x[1], 9);
    room.check()
}

#[test]
fn gaps_hold_directions_briefly_and_clear_edges() -> Result {
    let mut room = NetPlay::<Line>::new(9, 2)?;
    room.press(2, "space")?.hold(2, "left")?.step(1)?;
    let lost = Conditions { loss: 1., ..Default::default() };
    room.link(2, lost, lost)?.step(10)?;
    assert_eq!(room.peer(1)?.game().edges, 1);
    assert_eq!(room.peer(1)?.game().x[1], -4);
    assert_eq!(room.peer(2)?.game().x[1], -1);
    assert_eq!(room.stats(2)?.input.missing, 10);
    room.link(2, Conditions::default(), Conditions::default())?.release(2, "left")?.step(1)?;
    assert_eq!(room.peer(2)?.game().x[1], -4);
    room.check()
}

#[test]
fn a_short_line_with_jitter_or_loss_has_time_for_its_inputs() -> Result {
    for (jitter_ms, loss) in [(5, 0.), (20, 0.), (40, 0.), (0, 0.05), (40, 0.05)] {
        let line = Conditions { jitter_ms, loss, ..Default::default() };
        let mut room = NetPlay::<Line>::with(7, 2, Network { to_host: line, to_guest: line, lead: None })?;
        room.hold(2, "right")?.step(300)?;
        let input = room.stats(2)?.input;
        assert!(input.missing <= 6, "{jitter_ms} ms of jitter and {loss} loss: {input:?}");
        room.check()?;
    }
    Ok(())
}

#[test]
fn inputs_come_in_time_again_after_the_line_got_worse() -> Result {
    let slow = Conditions { delay_ms: 60, jitter_ms: 10, ..Default::default() };
    let mut room = NetPlay::<Line>::new(7, 2)?;
    room.hold(2, "right")?.step(30)?.link(2, slow, slow)?.step(150)?;
    let before = room.stats(2)?.input.missing;
    room.step(200)?;
    let input = room.stats(2)?.input;
    assert!(input.missing <= before + 4, "{before} and then {input:?}");
    room.check()
}

#[test]
fn a_room_is_repeatable_under_jitter_and_loss() -> Result {
    let run = || -> Result<_> {
        let link = Conditions { delay_ms: 35, jitter_ms: 30, loss: 0.12, duplicate: 0.5 };
        let mut room = NetPlay::<Line>::with(42, PLAYERS, Network { to_guest: link, to_host: link, lead: Some(3) })?;
        room.hold(2, "right")?.hold(8, "left")?.step(100)?;
        room.release(2, "right")?.release(8, "left")?.step(20)?;
        assert!(room.stats(8)?.obsolete_snapshots > 0);
        assert!(room.stats(2)?.to_host.dropped > 0);
        assert!(room.stats(8)?.input.late > 0);
        assert_eq!(room.peer(1)?.game().x, room.peer(8)?.game().x);
        room.check()?;
        Ok((room.stats(2)?, room.stats(8)?, room.peer(1)?.hash()))
    };
    assert_eq!(run()?, run()?);
    Ok(())
}

#[test]
fn bad_configuration_and_unknown_player_are_faults() -> Result {
    for players in [0, 1, PLAYERS + 1] {
        assert!(NetPlay::<Line>::new(3, players).is_err());
    }
    let mut room = NetPlay::<Line>::new(2, 2)?;
    assert!(room.hold(0, "right").is_err());
    assert!(room.peer(3).is_err());
    assert!(room.hold(2, "not a key").is_err());
    assert!(room.link(2, Conditions { loss: 2., ..Default::default() }, Conditions::default()).is_err());
    assert_eq!(room.tick(), Tick(0));
    Ok(())
}
