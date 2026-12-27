#![cfg(test)]
use super::state::State;
use crate::kit::glide::Glide;
use agentengine_game::net::{HOST, NetPlay, Network};
use agentengine_game::prelude::*;

#[test]
fn the_guest_moves_now_and_the_host_counts_one_light() -> Result {
    let mut room = NetPlay::<State>::with(7, 2, Network::rtt(100))?;
    room.step(24)?;
    let guest = room.peer(2)?.game().pilot(2).expect("pilot");
    let here = room.shown2(2, guest, 1.)?.position.x;
    room.hold(2, "d")?.step(1)?;
    assert!(room.shown2(2, guest, 1.)?.position.x > here);
    let host = room.peer(HOST)?.game();
    let other = host.pilot(2).expect("guest");
    assert_eq!(host.world.get::<Glide>(other).expect("motor").at.x, here);
    room.step(59)?.release(2, "d")?.step(30)?;
    assert_eq!(room.peer(HOST)?.game().score, 1);
    assert_eq!(room.peer(2)?.game().score, 1);
    assert_eq!(room.stats(2)?.prediction.corrections, 0);
    room.leave(2)?.step(1)?;
    assert!(room.peer(HOST)?.game().pilot(2).is_none());
    room.check()
}

#[test]
fn a_new_pilot_can_fill_a_vacant_pad_in_a_full_room() -> Result {
    let mut room = NetPlay::<State>::new(7, net::PLAYERS)?;
    room.step(6)?.leave(3)?.step(3)?;
    let arrival = room.join(Network::default())?;
    assert!(arrival > net::PLAYERS as u32);
    room.step(12)?;
    for peer in room.peers() {
        let game = room.peer(peer)?.game();
        assert!(game.pilot(3).is_none());
        assert!(game.pilot(arrival).is_some());
        assert_eq!(game.world.all::<net::Owner>().count(), net::PLAYERS);
    }
    let state = room.peer(HOST)?.game();
    let pads: Vec<_> = state.world.all::<Glide>().map(|(_, g)| g.at).collect();
    for (index, pad) in pads.iter().enumerate() {
        assert!(!pads[..index].contains(pad));
    }
    room.check()
}
