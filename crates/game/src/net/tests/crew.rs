//! Players who leave, come back and go on with a saved room.
use crate::net::{HOST, Multiplayer, NetPlay, Network, PeerId, Who};
use crate::prelude::*;
use crate::{Play, net::crew::Crew};
use std::collections::BTreeMap;

/// Whoever holds a key digs for coins. They belong to the player, and not to the number of the player.
#[derive(Clone, Default, Reflect)]
pub(in crate::net) struct Camp {
    pub coins: BTreeMap<Who, i32>,
    pub here: BTreeMap<PeerId, Who>,
    /// What the room has told, such as `-2` for a player who has left.
    pub told: Vec<i64>,
}
#[derive(Clone, Reflect)]
pub(in crate::net) enum Order {
    Come(PeerId, Who),
    Go(PeerId),
    Dig(PeerId, i32),
    Save,
}
impl Game for Camp {
    const NAME: &str = "camp";
    type Command = Order;
    fn settings(settings: &mut Settings) {
        settings.bindings.action("dig", ["space"]).action("save", ["s"]);
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self::default())
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for order in step.commands {
            match *order {
                Order::Come(peer, who) => {
                    self.told.push(peer.into());
                    assert!(self.here.insert(peer, who).is_none(), "player {peer} was here");
                    self.coins.entry(who).or_default();
                }
                Order::Go(peer) => {
                    self.told.push(-i64::from(peer));
                    assert!(self.here.remove(&peer).is_some(), "player {peer} was not here");
                }
                Order::Dig(peer, coins) => {
                    if let Some(all) = self.here.get(&peer).and_then(|who| self.coins.get_mut(who)) {
                        *all += coins;
                    }
                }
                Order::Save => step.save("camp"),
            }
        }
    }
}
impl Multiplayer for Camp {
    type Input = [bool; 2];
    type View = i32;
    fn input(&self, _: PeerId, controls: &Controls) -> [bool; 2] {
        [controls.held("dig"), controls.held("save")]
    }
    fn joined_as(peer: PeerId, who: Who) -> Option<Order> {
        Some(Order::Come(peer, who))
    }
    fn left(peer: PeerId) -> Option<Order> {
        Some(Order::Go(peer))
    }
    fn command(peer: PeerId, [dig, save]: [bool; 2]) -> Order {
        if save && peer == HOST { Order::Save } else { Order::Dig(peer, i32::from(dig)) }
    }
    fn view_for(&self, peer: PeerId) -> i32 {
        self.mine(peer)
    }
    fn apply(&mut self, peer: PeerId, coins: i32) -> Result {
        self.here.insert(peer, Who(0));
        self.coins.insert(Who(0), coins);
        Ok(())
    }
}
impl Camp {
    pub fn mine(&self, peer: PeerId) -> i32 {
        self.here.get(&peer).and_then(|who| self.coins.get(who)).copied().unwrap_or_default()
    }
}

#[test]
fn a_guest_who_comes_back_has_another_number_and_the_same_coins() -> Result {
    let mut room = NetPlay::<Camp>::new(7, 3)?;
    room.hold(2, "dig")?.step(5)?;
    room.leave(2)?.step(1)?;
    assert_eq!(room.join_as(Who(2), Network::default())?, 4);
    assert!(room.join_as(Who(3), Network::default()).unwrap_err().cause.contains("this is player 3"));
    let other = room.join(Network::default())?;
    room.step(2)?;
    assert_eq!(room.peer(HOST)?.game().told, [1, 2, 3, -2, 4, 5]);
    assert_eq!([4, other].map(|id| room.peer(HOST).unwrap().game().mine(id)), [5, 0]);
    assert_eq!(room.peer(4)?.game().mine(4), 5);
    room.check()
}

#[test]
fn a_saved_room_goes_on_without_those_who_were_in_it() -> Result {
    let mut room = NetPlay::<Camp>::new(7, 3)?;
    room.hold(1, "dig")?.hold(3, "dig")?.step(4)?;
    room.leave(2)?.step(1)?;
    let save = room.peer(HOST)?.save_bytes();

    let mut next = NetPlay::<Camp>::host_from(Play::new(1)?, &save)?;
    assert_eq!(next.tick(), Tick(5));
    next.step(1)?;
    // Player 2 had left before, and the host is still the same.
    assert_eq!(next.peer(HOST)?.game().told, [1, 2, 3, -2, -3]);
    assert_eq!(next.join_as(Who(3), Network::default())?, 4, "the old numbers can still be in the state");
    next.step(1)?;
    let camp = next.peer(HOST)?.game();
    assert_eq!((camp.mine(HOST), camp.mine(4)), (5, 5));
    next.check()?;
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("camp.replay");
    next.record(&file)?;
    let replay = agentengine_sim::Replay::from_bytes(&std::fs::read(file)?)?;
    assert_eq!(agentengine_sim::check::<crate::State<Camp>>(&replay)?.difference, None);

    // Saved before anybody has said that the others left.
    let again = NetPlay::<Camp>::host_from(Play::new(1)?, &save)?.peer(HOST)?.save_bytes();
    let mut next = NetPlay::<Camp>::host_from(Play::new(1)?, &again)?;
    next.step(1)?;
    assert_eq!(next.peer(HOST)?.game().told, [1, 2, 3, -2, -3]);
    Ok(())
}

#[test]
fn a_room_can_go_on_with_a_game_that_somebody_has_played_alone() -> Result {
    let mut alone = Play::<Camp>::new(3)?;
    alone.step(30);
    let mut room = NetPlay::<Camp>::host_from(Play::new(1)?, &alone.save_bytes())?;
    let guest = room.join(Network::default())?;
    room.step(2)?;
    assert_eq!((guest, room.tick()), (2, Tick(32)));
    assert_eq!(room.peer(HOST)?.game().told, [1, 2]);
    room.check()
}

#[test]
fn a_damaged_list_of_players_is_told() {
    let crew = |text: &str| Crew::read(&agentengine_reflect::serde_json::from_str(text).unwrap());
    assert!(crew("null").unwrap().is_none());
    assert_eq!(crew(r#"{"salt": "a", "next": 3, "here": {"2": 7}}"#).unwrap().unwrap().here[&2], Who(7));
    for bad in [
        r#"{"next": 2, "here": {"2": 7}}"#,
        r#"{"next": 2, "here": {"0": 7}}"#,
        r#"{"next": -1}"#,
        r#"{"next": 4294967295}"#,
        "[]",
        "3",
    ] {
        assert!(crew(bad).is_err(), "{bad}");
    }
    let nine: Vec<_> = (1..10).map(|id| format!("\"{id}\": {id}")).collect();
    assert!(crew(&format!(r#"{{"next": 10, "here": {{{}}}}}"#, nine.join(","))).is_err());
}

#[cfg(feature = "p2p")]
mod live {
    use super::*;
    use crate::net::tests::live::{enter, pair, ticket, wait};
    use crate::net::{Room, Route};

    fn coins(room: &mut Room<Camp>, guest: &mut Room<Camp>) -> Result {
        guest.key("space", true)?;
        wait(|| {
            guest.step()?;
            room.step()?;
            Ok((guest.game().mine(guest.connection.local()) > 3).then_some(()))
        })?;
        guest.key("space", false)
    }

    #[test]
    fn the_host_knows_who_comes_back_and_nobody_else_is_taken_for_them() -> Result {
        let [home, ann, bob] = [(); 3].map(|()| tempfile::tempdir().unwrap());
        let mut room = Room::<Camp>::host_in(home.path(), 7, None, Route::local(), true)?;
        let mut guest = pair(&mut room, ann.path())?;
        coins(&mut room, &mut guest)?;
        let first = room.game().here[&2];
        assert_ne!(first, room.game().here[&HOST]);

        // Another copy of the game in the same folder is somebody else as long as the first one runs.
        let copy = pair(&mut room, ann.path())?;
        assert_eq!(copy.connection.local(), 3);
        assert_ne!(room.game().here[&3], first);
        copy.close();

        // The host has not noticed yet that the line is dead. It is closed as soon as the same player is here again.
        let pass = ticket(&mut room)?;
        std::mem::forget(guest);
        // A forgotten guest keeps its lock, so the identity moves to another folder, as on another computer.
        let moved = tempfile::tempdir()?;
        copy_folder(ann.path(), moved.path())?;
        let mut join = Room::<Camp>::join_in(moved.path(), None, Route::local(), &pass)?;
        enter(&mut join)?;
        let guest = wait(|| {
            room.step()?;
            join.poll()
        })?;
        wait(|| {
            room.step()?;
            Ok((room.connection.roster().last() == Some(&guest.connection.local())).then_some(()))
        })?;
        assert!(!room.game().here.contains_key(&2), "{:?}", room.game().here);
        let id = guest.connection.local();
        assert_eq!(room.game().here[&id], first);
        assert!(room.game().mine(id) > 3);
        assert!(guest.save_bytes().is_err());

        let save = room.save_bytes()?;
        guest.close();
        room.close();
        let mut room = Room::<Camp>::host_from(home.path(), &save, None, Route::local(), true)?;
        let guest = pair(&mut room, moved.path())?;
        assert!(guest.connection.local() > id);
        assert_eq!(room.game().here[&guest.connection.local()], first);
        let other = pair(&mut room, bob.path())?;
        assert!(room.game().mine(other.connection.local()) == 0);
        let hosts = room.game().told.iter().filter(|id| id.abs() == 1).count();
        assert_eq!(hosts, 1, "the host is still the same: {:?}", room.game().told);
        guest.close();
        room.close();

        // Somebody else goes on with the same world. They are not the host from before.
        let mut room = Room::<Camp>::host_from(bob.path(), &save, None, Route::local(), true)?;
        drop(other);
        room.step()?;
        assert!(room.game().told.ends_with(&[1]), "{:?}", room.game().told);
        assert_eq!(room.game().mine(HOST), 0);
        // A room without a player at the host.
        let mut room = Room::<Camp>::host_from(home.path(), &save, None, Route::local(), false)?;
        room.step()?;
        assert!(room.game().here.is_empty());
        Ok(())
    }

    #[test]
    fn a_room_without_a_menu_saves_beside_the_game_alone() -> Result {
        let home = tempfile::tempdir()?;
        let lie = home.path().join(".x/saves");
        let mut alone = Play::<Camp>::new(3)?;
        alone.step(3);
        std::fs::create_dir_all(&lie)?;
        std::fs::write(lie.join("camp.json"), alone.save_bytes())?;
        let mut room = Room::<Camp>::host_from(home.path(), &alone.save_bytes(), None, Route::local(), true)?;
        room.step()?;
        room.key("s", true)?;
        room.step()?;
        room.host.session.look_at_saves(true);
        assert_eq!(std::fs::read(lie.join("camp.json"))?, alone.save_bytes());
        assert!(lie.join("room/camp.json").is_file());
        Ok(())
    }

    #[test]
    fn a_copy_of_the_folder_of_the_host_is_somebody_new() -> Result {
        let [home, copy] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        drop(Room::<Camp>::host_in(home.path(), 7, None, Route::local(), true)?);
        copy_folder(home.path(), copy.path())?;
        let mut room = Room::<Camp>::host_in(home.path(), 7, None, Route::local(), true)?;
        pair(&mut room, copy.path())?;
        assert_ne!(room.game().here[&1], room.game().here[&2]);
        Ok(())
    }

    fn copy_folder(from: &std::path::Path, to: &std::path::Path) -> Result {
        std::fs::create_dir_all(to)?;
        for item in std::fs::read_dir(from)? {
            let item = item?;
            let to = to.join(item.file_name());
            if item.path().is_dir() {
                copy_folder(&item.path(), &to)?;
            } else {
                std::fs::copy(item.path(), to)?;
            }
        }
        Ok(())
    }
}
