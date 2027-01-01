//! What stands is confirmed seldom, and yet nobody keeps a wrong place.
use super::*;

/// A room in which one of `parcels` moves in every tick if `moves` says so.
fn yard(parcels: usize, network: Network) -> Result<(NetPlay<Yard>, Vec<Entity>)> {
    let mut host = Play::<Yard>::new(7)?;
    let world = &mut host.game_mut().world;
    let all = (0..parcels).map(|i| {
        let parcel = world.spawn_unnamed();
        world.with(parcel, Parcel).with(parcel, Transform::at(Vec3::BACK * i as f64));
        parcel
    });
    let all = all.collect();
    Ok((NetPlay::from_play(host, 2, network)?, all))
}
fn shift(room: &mut NetPlay<Yard>, parcel: Entity) -> Result {
    room.player(HOST)?.game_mut().world.get_mut::<Transform>(parcel).unwrap().position.x += 0.1;
    Ok(())
}
/// Bytes of datagrams to the guest in a second.
fn traffic(parcels: usize, moving: usize) -> Result<u64> {
    let (mut room, all) = yard(parcels, Network::default())?;
    room.step(600)?;
    let before = room.stats(2)?.to_guest.bytes;
    for _ in 0..1200 {
        all[..moving].iter().try_for_each(|&parcel| shift(&mut room, parcel))?;
        room.step(1)?;
    }
    room.check()?;
    Ok((room.stats(2)?.to_guest.bytes - before) / 20)
}

#[test]
fn twenty_things_of_which_one_moves_cost_a_fifth_of_twenty_that_move() -> Result {
    let [none, one, all, many] = [traffic(0, 0)?, traffic(20, 1)?, traffic(20, 20)?, traffic(148, 1)?];
    eprintln!("B/s: {none} without things, {one} with 20 of which one moves, {all} if all move, {many} with 148");
    assert!(5 * one <= all, "{one} of {all}");
    Ok(())
}

fn x(room: &NetPlay<Yard>, peer: PeerId, id: NetId) -> f64 {
    let entity = room.entity(peer, id).unwrap();
    f64::from(room.peer(peer).unwrap().game().world.get::<Transform>(entity).unwrap().position.x)
}
/// How many of these have another place at this guest than at the host.
fn wrong(room: &NetPlay<Yard>, peer: PeerId, ids: &[NetId]) -> usize {
    ids.iter().filter(|&&id| x(room, peer, id) != x(room, HOST, id)).count()
}
const LOST: Conditions = Conditions { delay_ms: 0, jitter_ms: 0, loss: 1., duplicate: 0. };

/// The guest hears nothing while a thing goes to its last place and for `rest` ticks more.
#[test]
fn whatever_was_lost_the_last_place_comes_after_about_as_long() -> Result {
    let clean = Conditions::default();
    for rest in [0, 1, 7, 20, 60, 100, 300, 1000] {
        let (mut room, all) = yard(20, Network::default())?;
        let ids: Vec<_> = all.iter().map(|&parcel| room.id(parcel).unwrap()).collect();
        room.step(200)?.link(2, clean, LOST)?;
        for _ in 0..10 {
            all.iter().try_for_each(|&parcel| shift(&mut room, parcel))?;
            room.step(1)?;
        }
        room.step(rest)?.link(2, clean, clean)?;
        assert_eq!(wrong(&room, 2, &ids), 20);
        room.step((rest + 9).min(108))?;
        assert_eq!(wrong(&room, 2, &ids), 0, "{rest} ticks at rest without a packet");
        room.check()?;
    }
    Ok(())
}

/// Things start and stop in ticks of their own, and one packet in five is lost.
#[test]
fn on_a_bad_link_nothing_that_stands_keeps_a_wrong_place() -> Result {
    let bad = Conditions { delay_ms: 60, jitter_ms: 40, loss: 0.2, duplicate: 0.1 };
    let (mut room, all) = yard(100, Network { to_guest: bad, ..Network::default() })?;
    let ids: Vec<_> = all.iter().map(|&parcel| room.id(parcel).unwrap()).collect();
    let mut stopped = vec![0; all.len()];
    let mut longest = 0;
    for tick in 1..=1500 {
        for (i, &parcel) in all.iter().enumerate() {
            if (tick + 37 * i) % (120 + i) < 20 && tick < 1200 {
                shift(&mut room, parcel)?;
                stopped[i] = tick;
            }
        }
        room.step(1)?;
        for (i, &id) in ids.iter().enumerate() {
            if x(&room, 2, id) != x(&room, HOST, id) {
                longest = longest.max(tick - stopped[i]);
            }
        }
    }
    eprintln!("one waited for its last place for {longest} ticks");
    assert!(longest <= 60, "{longest}");
    assert_eq!(wrong(&room, 2, &ids), 0);
    room.check()
}

#[test]
fn who_comes_late_has_what_stands_and_sees_it_wake() -> Result {
    let (mut room, all) = yard(20, Network::default())?;
    let ids: Vec<_> = all.iter().map(|&parcel| room.id(parcel).unwrap()).collect();
    all.iter().try_for_each(|&parcel| shift(&mut room, parcel))?;
    room.step(301)?;
    // The first samples after the baseline are lost.
    let late = room.join(Network { to_guest: LOST, ..Network::default() })?;
    assert_eq!(wrong(&room, late, &ids), 0);
    room.step(30)?.link(late, Conditions::default(), Conditions::default())?;
    for _ in 0..30 {
        shift(&mut room, all[3])?;
        room.step(1)?;
        assert!(wrong(&room, late, &ids) <= 1);
    }
    room.step(3)?;
    assert_eq!(wrong(&room, late, &ids), 0);
    room.check()
}

/// Each has stood for another time before it goes on. The picture never runs ahead of the host or behind it.
#[test]
fn what_wakes_is_shown_where_it_was() -> Result {
    let (mut room, all) = yard(130, Network::default())?;
    let ids: Vec<_> = all.iter().map(|&parcel| room.id(parcel).unwrap()).collect();
    let mut trail = vec![vec![0.; all.len()]];
    for tick in 1..=300 {
        for (i, &parcel) in all.iter().enumerate() {
            if (60..80).contains(&tick) || (80 + i..110 + i).contains(&tick) {
                shift(&mut room, parcel)?;
            }
        }
        room.step(1)?;
        trail.push(ids.iter().map(|&id| x(&room, HOST, id)).collect());
        let at = &trail[room.stats(2)?.remote_tick.0 as usize];
        for (i, &id) in ids.iter().enumerate() {
            let shown = f64::from(room.shown(2, room.entity(2, id).unwrap(), 1.)?.position.x);
            assert!((shown - at[i]).abs() < 0.11, "{i} rests: at tick {tick} it is at {shown} and not at {}", at[i]);
        }
    }
    assert_eq!(room.stats(2)?.underruns, 0);
    room.check()
}

/// Each thing that comes or goes gives the world another revision, and samples from before it still count.
#[test]
fn what_stops_is_right_soon_where_something_comes_or_goes_in_every_tick() -> Result {
    let uneven = Conditions { delay_ms: 30, jitter_ms: 20, ..Default::default() };
    let (mut room, all) = yard(150, Network { to_guest: uneven, ..Network::default() })?;
    let ids: Vec<_> = all.iter().map(|&parcel| room.id(parcel).unwrap()).collect();
    let (mut stopped, mut shot, mut longest) = (vec![0; all.len()], None, 0);
    for tick in 1..=1500 {
        let world = &mut room.player(HOST)?.game_mut().world;
        shot = match shot.take() {
            Some(old) => {
                world.despawn(old);
                None
            }
            None => {
                let new = world.spawn_unnamed();
                world.with(new, Parcel).with(new, Transform::default());
                Some(new)
            }
        };
        for (i, &parcel) in all.iter().enumerate() {
            if (tick + 37 * i) % (90 + i) < 15 {
                shift(&mut room, parcel)?;
                stopped[i] = tick;
            }
        }
        room.step(1)?;
        let late = ids.iter().zip(&stopped).filter(|&(&id, _)| x(&room, 2, id) != x(&room, HOST, id));
        longest = late.map(|(_, stopped)| tick - stopped).chain([longest]).max().unwrap();
    }
    eprintln!("beside what comes and goes one waited for {longest} ticks");
    assert!(longest <= 12, "{longest}");
    room.check()
}

/// A place that is late lets the picture run on and then back, and delays everything from then on.
#[test]
fn usual_loss_does_not_make_the_picture_wait_for_what_stops() -> Result {
    let usual = Conditions { delay_ms: 30, jitter_ms: 5, loss: 0.05, ..Default::default() };
    let (mut room, all) = yard(20, Network { to_guest: usual, ..Network::default() })?;
    for tick in 1..=3000 {
        for (i, &parcel) in all.iter().enumerate() {
            if (tick + 37 * i) % (90 + i) < 30 {
                shift(&mut room, parcel)?;
            }
        }
        room.step(1)?;
    }
    let underruns = room.stats(2)?.underruns;
    eprintln!("{underruns} underruns");
    assert!(underruns <= 2, "{underruns}");
    room.check()
}

/// A thing comes or is cut in any tick, rests for a while and goes on.
#[test]
fn what_is_new_or_cut_stands_until_it_moves() -> Result {
    for (first, cut) in [(61, false), (62, false), (63, false), (61, true), (62, true), (63, true)] {
        for rest in [1, 2, 3, 5, 8, 15, 30, 100] {
            let (mut room, all) = yard(1, Network::default())?;
            room.step(first - 1)?;
            let world = &mut room.player(HOST)?.game_mut().world;
            let root = if cut {
                world.insert(all[0], Owner(HOST));
                all[0]
            } else {
                let new = world.spawn_unnamed();
                world.with(new, Parcel).with(new, Transform::default());
                new
            };
            room.step(1)?;
            let id = room.id(root).unwrap();
            let mut trail = BTreeMap::from([(first, 0.)]);
            for tick in first + 1..first + rest + 20 {
                if tick > first + rest {
                    shift(&mut room, root)?;
                }
                room.step(1)?;
                trail.insert(tick, x(&room, HOST, id));
                let at = trail.get(&room.stats(2)?.remote_tick.0).copied().unwrap_or(0.);
                let shown = f64::from(room.shown(2, room.entity(2, id).unwrap(), 1.)?.position.x);
                let what = format!("tick {first}, cut: {cut}, {rest} at rest");
                assert!((shown - at).abs() < 0.11, "{what}: at tick {tick} it is at {shown} and not at {at}");
            }
        }
    }
    Ok(())
}
