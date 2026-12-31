//! A whole room over a line of 600 kbit/s, whose host has a mod that changes as much as one can.
use super::super::live::{ticket, wait};
use super::super::relay::{Link, Relay};
use super::*;
use crate::net::Joining;
use agentengine_net::peer::Invitation;
use std::net::Ipv6Addr;
use std::thread;
use std::time::{Duration, Instant};

/// A mod may change 4,096 parts in a tick, and each write here counts for more than its 100 words.
const SHELVES: usize = 16;
const TICK: Duration = Duration::from_nanos(1_000_000_000 / Tick::RATE as u64);

fn goods(room: &Room<Grove>) -> Vec<u32> {
    let mut all: Vec<_> = room.game().world.all::<Goods>().map(|(_, goods)| goods.words[0]).collect();
    all.sort_unstable();
    all
}
fn log(room: &Room<Grove>) -> String {
    room.host.session.log(Tick(0)).iter().map(|(_, event)| format!("{event}\n")).collect()
}

#[test]
fn a_mod_that_writes_all_it_may_throws_nobody_off_a_thin_line() -> Result {
    let write =
        |turn: usize, i: usize| json!(["write", format!("world/shelf{i}/goods/words"), vec![turn * 100 + i; 100]]);
    let turns: Vec<_> = (1..=4).map(|turn| json!((0..SHELVES).map(|i| write(turn, i)).collect::<Vec<_>>())).collect();
    // Four seconds, and one more until the mod is off.
    let root = folder(&module(&turns, Some((240, mistakes())), json!(OWN)))?;
    let shelf = |i: usize| format!("[entities.shelf{i}]\nshelf = {{}}\ntransform = {{}}\ngoods = {{}}\n");
    fs::create_dir_all(root.path().join("assets/scenes"))?;
    fs::write(root.path().join("assets/scenes/main.toml"), (0..SHELVES).map(shelf).collect::<String>())?;

    let _menu = play(&root, true, 1)?;
    let mut host = Room::<Grove>::host_in(root.path(), 7, None, Route::local(), true)?;
    assert_eq!(goods(&host).len(), SHELVES);
    let pass = ticket(&mut host)?;
    let address = pass.text().rsplit("lan:").next().unwrap().to_owned();
    let link =
        Link { rate: Some(600_000.), buffer: Duration::from_millis(100), delay: Duration::from_millis(30), loss: 0.01 };
    let relay = Relay::new(address.parse().unwrap(), link)?;
    let pass = Invitation::parse(&pass.text().replace(&address, &relay.address.to_string()))?;
    let _menu = play(&root, false, 1)?;
    let mut join = Room::<Grove>::join_in(root.path(), None, Route::Lan(Ipv6Addr::LOCALHOST.into()), &pass)?;

    let limit = Instant::now() + Duration::from_secs(40);
    let mut next = Instant::now();
    let mut guest = None;
    let mut seen = BTreeSet::new();
    loop {
        host.step()?;
        match &mut guest {
            None => guest = join.poll()?,
            Some(guest) => {
                guest.step()?;
                seen.insert(goods(guest));
                let is_off =
                    host.host.session.log(Tick(0)).iter().any(|(_, event)| event.to_string().contains("disabled"));
                if is_off && goods(guest) == goods(&host) {
                    break;
                }
            }
        }
        assert!(Instant::now() < limit, "the guest has {:?} of {:?}", seen.last(), goods(&host));
        next += TICK;
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let guest = guest.unwrap();
    assert_eq!(goods(&guest), (0..SHELVES as u32).map(|i| 400 + i).collect::<Vec<_>>());
    assert!(seen.len() > 2, "nothing came while the mod ran: {seen:?}");
    assert_eq!((host.connection.roster(), guest.connection.roster()), (vec![1, 2], vec![1, 2]));
    // Only its last mistakes count, and none because it wrote too much.
    let log = log(&host);
    assert!(log.contains("disabled after 60 failed ticks") && !log.contains("too large"), "{log}");
    assert!(guest.host.session.state.mods.is_none());
    Ok(())
}

/// What the host had after each tick, by the tick that the lantern shows.
#[derive(Default)]
struct States {
    ids: Ids,
    glows: BTreeMap<u64, BTreeMap<NetId, Glow>>,
    places: BTreeMap<u64, BTreeMap<NetId, Transform>>,
    compared: [usize; 2],
}
impl States {
    fn of(&self, room: &Room<Grove>) -> (BTreeMap<NetId, Glow>, BTreeMap<NetId, Transform>) {
        let world = &room.game().world;
        let glow = |id: NetId| world.get::<Glow>(room.connection.entity(id)?).copied();
        let glows = self.ids.iter().filter_map(|&id| Some((id, glow(id)?))).collect();
        (glows, Trail::of(world, &self.ids, |id| room.connection.entity(id)))
    }
    fn note(&mut self, host: &Room<Grove>) -> u64 {
        let world = &host.game().world;
        self.ids.extend(world.all::<Transform>().filter_map(|(e, _)| host.connection.id(e)));
        let (glows, places) = self.of(host);
        let tick = host.host.session.tick.0;
        self.glows.insert(tick, glows);
        self.places.insert(tick, places);
        tick
    }
    /// Returns the tick of which this guest is.
    fn look(&mut self, guest: &Room<Grove>) -> u64 {
        let (glows, places) = self.of(guest);
        let tick = glows.values().map(|glow| glow.tick).max().unwrap();
        assert_eq!(glows, self.glows[&tick], "player {} has that of tick {tick}", guest.connection.local());
        self.compared[0] += 1;
        let own = guest.game().pawn(guest.connection.local()).and_then(|pawn| guest.connection.id(pawn));
        for (id, here) in places.into_iter().filter(|(id, _)| own != Some(*id)) {
            let of = guest.connection.sampled(id).unwrap().0;
            let there = self.places[&of][&id];
            assert_eq!((here.position, here.scale), (there.position, there.scale), "root {id} of tick {of}");
            self.compared[1] += 1;
        }
        assert!(guest.host.session.state.mods.is_none());
        tick
    }
}

/// Two guests with loss and delay on real connections. The second one comes late, and the first one leaves and comes back.
#[test]
fn guests_on_real_connections_with_loss_have_each_state_of_the_host() -> Result {
    let [place, amount] = ["world/lantern/transform/position", "world/lantern/glow/amount"];
    let turns = [
        json!([["write", amount, 1], ["spawn", "fly", "fly", [0, 2, 0]]]),
        json!([["write", amount, 2], ["write", place, [1, 0, 0]]]),
        json!([["write", amount, 3], ["remove", "swarm:fly"]]),
        json!([["write", amount, 4], ["write", place, [2, 0, 0]]]),
    ];
    let root = folder(&module(&turns, Some((600, mistakes())), json!(MODDED)))?;
    let _menu = play(&root, true, 1)?;
    let mut host = Room::<Grove>::host_in(root.path(), 7, None, Route::local(), true)?;
    wait(|| {
        host.step()?;
        Ok(host.connection.can_invite().then_some(()))
    })?;
    let _menu = play(&root, false, 1)?;
    let connect = |host: &mut Room<Grove>| -> Result<(Relay, Joining<Grove>)> {
        let pass = host.connection.invite(Duration::from_secs(30))?;
        let address = pass.text().rsplit("lan:").next().unwrap().to_owned();
        let (delay, loss) = (Duration::from_millis(60), 0.05);
        let link = Link { rate: None, buffer: Duration::from_millis(100), delay, loss };
        let relay = Relay::new(address.parse().unwrap(), link)?;
        let pass = Invitation::parse(&pass.text().replace(&address, &relay.address.to_string()))?;
        let join = Room::<Grove>::join_in(root.path(), None, Route::Lan(Ipv6Addr::LOCALHOST.into()), &pass)?;
        Ok((relay, join))
    };

    let mut states = States::default();
    let mut guests = Vec::<(Relay, Room<Grove>)>::new();
    let mut joins = vec![connect(&mut host)?];
    let (mut came, mut off) = (0, None);
    let limit = Instant::now() + Duration::from_secs(60);
    let mut next = Instant::now();
    loop {
        host.step()?;
        let now = states.note(&host);
        for (_, guest) in &mut guests {
            guest.step()?;
            states.look(guest);
        }
        if let Some((relay, mut join)) = joins.pop() {
            match join.poll()? {
                None => joins.push((relay, join)),
                Some(guest) => {
                    states.look(&guest);
                    guests.push((relay, guest));
                    came += 1;
                    match came {
                        1 => joins.push(connect(&mut host)?),
                        2 => {
                            drop(guests.remove(0));
                            joins.push(connect(&mut host)?);
                        }
                        _ => assert!(off.is_none(), "the mod still runs when the last one comes"),
                    }
                }
            }
        }
        if off.is_none() && log(&host).contains("disabled after 60 failed ticks") {
            off = Some(now);
        }
        if off.is_some_and(|tick| now > tick + 120) {
            break;
        }
        assert!(Instant::now() < limit, "{came} came, and the mod is off since {off:?}");
        next += TICK;
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    assert_eq!((came, guests.len()), (3, 2));
    let last = states.of(&host).1;
    for (_, guest) in &guests {
        assert_eq!(states.of(guest).1, last, "nobody moves any more");
    }
    let amounts: BTreeSet<_> = states.glows.values().flat_map(|all| all.values().map(|glow| glow.amount)).collect();
    // The mod has begun before the first guest could be invited.
    assert!((1..=4).all(|turn| amounts.contains(&turn)), "{amounts:?}");
    eprintln!("{} ticks, {:?} states and samples compared", states.glows.len(), states.compared);
    Ok(())
}
