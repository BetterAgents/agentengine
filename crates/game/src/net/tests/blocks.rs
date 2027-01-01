//! Ground of blocks that several players dig, build and blow up at once.
use super::*;
use crate::physics::{Character, Filter, Physics, Shape};
use crate::{Block, Blocks, Solid};
use agentengine_land::{Noise, grid::Cells};
use agentengine_reflect::state_hash;
use agentengine_world::Random;

#[derive(Clone, Default, Reflect, Component)]
struct Miner;
#[derive(Clone, Default, Reflect, Component)]
struct Raft;
message! {
    #[derive(Clone, Copy, Debug, Default, Reflect, PartialEq)]
    struct Act { walk:[i8;2], look:[i8;3], jump:bool, dig:bool, build:bool, blast:bool }
}
#[derive(Clone, Reflect)]
struct Order {
    peer: PeerId,
    act: Option<Act>,
}
#[derive(Clone, Reflect)]
struct Quarry {
    world: World,
    physics: Physics,
    /// What the keys of a bot say.
    act: Act,
    has_raft: bool,
}
const EYES: f64 = 1.5;

/// With this seed a raft of blocks is there too.
const RAFT: u64 = 3;
/// With this seed all players after the first guest begin with other ground.
const ODD: u64 = 9;
/// From this seed on the ground is a wide one.
const LARGE: u64 = 1000;
/// 256 x 64 x 256 blocks with hills, caves and ores.
fn hills(cells: &mut Cells) {
    let [hills, caves, ores] = [1, 2, 3].map(Noise::new);
    for (x, z) in (-128_i32..128).flat_map(|x| (-128..128).map(move |z| (x, z))) {
        let way = Vec2::new(x as f32, z as f32);
        // Level where the players begin.
        let top = (hills.flat(way / 40.) as f32 * 14. * (way.length() / 60.).min(1.) as f32) as i32 - 1;
        for y in -48..=top.min(15) {
            let at = Vec3::new(x as f32, y as f32, z as f32);
            if y > -46 && y < top - 4 && caves.at(at / 12.) > 0.35 {
                continue;
            }
            let kind = match ores.at(at / 4.) {
                _ if y > top - 1 => "grass",
                _ if y > top - 4 => "earth",
                ore if ore > 0.62 => "gold",
                ore if ore < -0.55 => "coal",
                _ => "stone",
            };
            cells.set([x, y, z], kind);
        }
    }
}

impl Quarry {
    fn miner(&self, peer: PeerId) -> Option<Entity> {
        self.world.all::<Owner>().find_map(|(e, owner)| (owner.0 == peer).then_some(e))
    }
    fn ground(&self) -> &Blocks {
        self.world.get(self.world.find("ground").unwrap()).unwrap()
    }
}
fn drive(c: &mut Character, act: &Act, _: Tick) {
    c.walk = Vec3::new(f32::from(act.walk[0]), 0., f32::from(act.walk[1])) * 4.;
    c.jump = if act.jump { 5. } else { 0. };
}
/// The rule of this game for a hand, at the host.
fn work(world: &mut World, physics: &Physics, who: Entity, act: &Act) {
    let way = Vec3::from(act.look.map(f32::from));
    if !(act.dig || act.build) || way == Vec3::ZERO {
        return;
    }
    let eyes = world.global(who).origin + Vec3::UP * (EYES - 0.9);
    let Some(block) = physics.ray(eyes, way, 4., &Filter::all().without(who)).and_then(|hit| Block::hit(world, &hit))
    else {
        return;
    };
    if act.dig {
        block.dig(world);
    } else if let Some((middle, size)) = block.place(world, block.beside())
        && physics
            .overlap(&Shape::Box { size: Vec3::splat(size * 0.98) }, &Transform::at(middle), &Filter::all())
            .is_empty()
    {
        block.build(world, "planks");
    }
}

impl Game for Quarry {
    const NAME: &str = "quarry";
    type Command = Order;
    fn types(t: &mut Types) {
        t.add::<Miner>().add::<Raft>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let e = world.spawn("ground");
        let mut blocks = Blocks::default();
        if start.seed < LARGE {
            blocks.cells.fill([-24, -24, -24], [48, 4, 48], "rock");
            blocks.cells.fill([-24, -20, -24], [48, 18, 48], "stone");
            blocks.cells.fill([-24, -2, -24], [48, 2, 48], "earth");
        } else {
            hills(&mut blocks.cells);
            blocks.cells.set([100, -48, 100], if start.seed == LARGE { "gold" } else { "coal" });
        }
        world.with(e, blocks).with(e, Solid::default()).with(e, Transform::default());
        Ok(Self { world, physics: Physics::new(), act: Act::default(), has_raft: start.seed == RAFT })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for &Order { peer, act } in step.commands {
            let Some(act) = act else {
                let at = Transform::at(Vec3::new(peer as f32 * 2. - 3.5, 0.95, 0.5));
                let e = step.spawn(&mut self.world, "miner", "", at).unwrap();
                if std::mem::take(&mut self.has_raft) {
                    // A later one comes into the way of the first guest.
                    let at = Transform::at(if peer == HOST { Vec3::new(0., 6., 9.) } else { Vec3::new(0., 0., 2.) });
                    let raft = step.spawn(&mut self.world, "raft", "", at).unwrap();
                    self.world.with(raft, Raft);
                    self.world.get_mut::<Blocks>(raft).unwrap().cells.fill([0; 3], [3, 2, 3], "planks");
                }
                self.world.with(e, Miner).with(e, Owner(peer)).with(e, Character::default());
                continue;
            };
            let Some(e) = self.miner(peer) else { continue };
            work(&mut self.world, &self.physics, e, &act);
            drive(self.world.get_mut::<Character>(e).unwrap(), &act, step.tick);
            if act.blast {
                let at = self.world.global(e).origin + Vec3::new(3., -2., 0.);
                Blocks::blast(&mut self.world, at, 3.);
            }
        }
        // Nobody digs through the floor of the world.
        let ground = self.world.find("ground").unwrap();
        if self.ground().get([-24; 3]) == Some("rock") {
            self.world.get_mut::<Blocks>(ground).unwrap().cells.fill([-24, -24, -24], [48, 1, 48], "rock");
        }
        step.physics(&mut self.world, &mut self.physics);
    }
}
impl Multiplayer for Quarry {
    type Input = Act;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Miner>("miner").sample::<Transform>();
        plan.prefab::<Raft>("raft").sample::<Transform>();
        plan.character::<Miner>(|game| &game.physics, drive);
        plan.acts(|game, physics, who, act, _| work(&mut game.world, physics, who, act));
    }
    fn replica(start: &mut Start, peer: PeerId) -> Result<Self> {
        let mut game = Self::new(start)?;
        if start.seed == ODD && peer > HOST + 1 {
            let ground = game.world.find("ground").unwrap();
            game.world.get_mut::<Blocks>(ground).unwrap().cells.fill([-24, -2, -24], [48, 9, 48], "gold");
        }
        Ok(game)
    }
    fn input(&self, _: PeerId, controls: &Controls) -> Act {
        if controls.held("e") { Act { dig: true, ..STAND } } else { self.act }
    }
    fn joined(peer: PeerId) -> Option<Order> {
        Some(Order { peer, act: None })
    }
    fn command(peer: PeerId, act: Act) -> Order {
        Order { peer, act: Some(act) }
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

/// Characters that run into each other are not predicted, so these do not.
const MINER: &str = r#"
collider = { shape = { capsule = { radius = 0.3, height = 1.8 } }, layers = "miner", hits = "!miner" }
"#;
fn files(folder: &std::path::Path) -> Result {
    std::fs::create_dir_all(folder.join("assets/prefabs"))?;
    std::fs::write(folder.join("assets/prefabs/raft.toml"), "solid = {}\nblocks.size = 1")?;
    Ok(std::fs::write(folder.join("assets/prefabs/miner.toml"), MINER)?)
}
fn room(seed: u64, players: usize, network: Network) -> Result<NetPlay<Quarry>> {
    let folder = tempfile::tempdir()?;
    files(folder.path())?;
    NetPlay::from_play(Play::in_folder(folder.path(), seed, None)?, players, network)
}
fn act(room: &mut NetPlay<Quarry>, peer: PeerId, act: Act) -> Result {
    room.player(peer)?.game_mut().act = act;
    Ok(())
}
const STAND: Act = Act { walk: [0; 2], look: [0, -1, 0], jump: false, dig: false, build: false, blast: false };
fn hash(room: &NetPlay<Quarry>, peer: PeerId) -> Result<u64> {
    Ok(state_hash(&room.peer(peer)?.game().ground().cells))
}
fn same(room: &NetPlay<Quarry>, peers: &[PeerId]) -> Result {
    for peer in peers {
        assert_eq!(hash(room, *peer)?, hash(room, HOST)?, "player {peer}");
    }
    Ok(())
}
/// The block in which the middle or the feet of somebody are, as this player sees it.
fn stuck(room: &NetPlay<Quarry>, seen_by: PeerId, who: PeerId) -> Result<Option<(Vec3, String)>> {
    let game = room.peer(seen_by)?.game();
    let Some(e) = game.miner(who) else { return Ok(None) };
    let at = game.world.global(e).origin;
    let inside = [-0.8, -0.3, 0.3, 0.8].map(|up| at + Vec3::UP * up);
    let blocks = game.ground();
    Ok(inside.iter().find_map(|at| Some((*at, blocks.get(blocks.cell_at(*at))?.to_owned()))))
}
fn bad(delay_ms: u32) -> Network {
    let line = Conditions { delay_ms, jitter_ms: 30, loss: 0.05, duplicate: 0.1 };
    Network { to_host: line, to_guest: line, lead: None }
}
/// What a bot does next.
fn whim(random: &mut Random) -> Act {
    let side = |random: &mut Random| random.whole(-1, 1) as i8;
    Act {
        walk: [side(random), side(random)],
        look: [
            side(random),
            random.whole(-1, 1).min(0) as i8 * random.whole(0, 1) as i8 - i8::from(random.chance(0.4)),
            side(random),
        ],
        jump: random.chance(0.15),
        dig: random.chance(0.5),
        build: random.chance(0.4),
        blast: random.chance(0.01),
    }
}

#[test]
fn what_anybody_digs_is_the_same_for_everybody_and_for_whoever_comes_late() -> Result {
    let mut room = room(7, 3, Network::rtt(100))?;
    room.step(60)?;
    assert!(!room.stats(2)?.unsupported, "{:?}", room.peer(2)?.log());
    for who in [HOST, 2] {
        act(&mut room, who, Act { dig: true, ..STAND })?;
        room.step(3)?;
        act(&mut room, who, STAND)?;
        room.step(60)?;
        same(&room, &[2, 3])?;
    }
    assert_eq!(room.peer(3)?.game().ground().count(), 48 * 48 * 24 - 6);
    let late = room.join(Network::rtt(100))?;
    room.step(30)?;
    same(&room, &[2, 3, late])?;
    room.leave(2)?;
    act(&mut room, late, Act { dig: true, ..STAND })?;
    room.step(3)?;
    act(&mut room, late, STAND)?;
    let back = room.join_as(Who(2), Network::rtt(100))?;
    room.step(60)?;
    same(&room, &[3, late, back])?;
    room.check()
}

#[test]
fn who_digs_sees_the_hole_in_the_same_tick_and_falls_into_it() -> Result {
    let mut room = room(7, 2, Network::rtt(200))?;
    room.step(60)?;
    let before = room.peer(2)?.game().ground().count();
    act(&mut room, 2, Act { dig: true, ..STAND })?;
    room.step(1)?;
    act(&mut room, 2, STAND)?;
    assert_eq!(room.peer(2)?.game().ground().count(), before - 1);
    assert_eq!(room.peer(HOST)?.game().ground().count(), before);
    for _ in 0..60 {
        room.step(1)?;
        assert_eq!(room.peer(2)?.game().ground().count(), before - 1, "it came back in between");
    }
    let y = |peer| -> Result<f32> {
        let game = room.peer(peer)?.game();
        Ok(game.world.global(game.miner(2).unwrap()).origin.y as f32)
    };
    assert!(y(2)? < 0. && y(2)? == y(HOST)?);
    assert_eq!(room.stats(2)?.prediction.corrections, 0);
    same(&room, &[2])
}

#[test]
fn the_same_place_goes_to_who_was_first_and_the_other_one_is_put_right() -> Result {
    let mut room = room(7, 3, Network::rtt(200))?;
    room.step(60)?;
    // The host takes the block away under the feet of player 2, who digs the same one before the news has come.
    let at = room.peer(HOST)?.game();
    let feet = at.world.global(at.miner(2).unwrap()).origin - Vec3::UP * 1.2;
    let cell = at.ground().cell_at(feet);
    let ground = at.world.find("ground").unwrap();
    room.player(HOST)?.game_mut().world.get_mut::<Blocks>(ground).unwrap().set(cell, "gold");
    act(&mut room, 2, Act { build: true, look: [0, -1, 1], ..STAND })?;
    room.step(1)?;
    act(&mut room, 2, STAND)?;
    let beside = {
        let host = room.peer(HOST)?.game().ground().clone();
        room.peer(2)?.game().ground().changes_since(&host.cells)
    };
    let built = beside.iter().find(|(_, kind)| kind.as_deref() == Some("planks")).unwrap().0;
    let world = &mut room.player(HOST)?.game_mut().world;
    world.get_mut::<Blocks>(ground).unwrap().set(built, "gold");
    let mut last = room.shown(2, room.peer(2)?.game().miner(2).unwrap(), 1.)?.position;
    for _ in 0..90 {
        room.step(1)?;
        let now = room.shown(2, room.peer(2)?.game().miner(2).unwrap(), 1.)?.position;
        assert!((now - last).length() < 0.25, "a jump from {last:?} to {now:?}");
        last = now;
    }
    assert_eq!(room.peer(2)?.game().ground().get(built), Some("gold"));
    same(&room, &[2, 3])
}

/// Half a minute in the same place on a bad line.
fn three_dig_build_and_blast(seed: u64) -> Result {
    let mut room = room(seed, 3, bad(50))?;
    let mut random = Random::new(seed);
    room.step(60)?;
    for tick in 0..1800 {
        for peer in 1..=3 {
            if random.chance(0.12) {
                let mut next = whim(&mut random);
                // They stay in one place, and nobody walks over the edge of the world.
                let game = room.peer(HOST)?.game();
                let at = game.world.global(game.miner(peer).unwrap()).origin;
                for (walk, at) in next.walk.iter_mut().zip([at.x, at.z]).filter(|(_, at)| at.abs() > 8.) {
                    *walk = -at.signum() as i8;
                }
                act(&mut room, peer, next)?;
            }
        }
        room.step(1)?;
        for peer in 1..=3 {
            let who = room.peer(peer)?.game();
            let y = who.world.global(who.miner(peer).unwrap()).origin.y;
            assert!(y > -24., "player {peer} fell out of the world at {tick}: {y}");
            for eyes in [HOST, peer] {
                assert_eq!(stuck(&room, eyes, peer)?, None, "player {peer} as {eyes} sees them in tick {tick}");
            }
        }
    }
    (1..=3).try_for_each(|peer| act(&mut room, peer, STAND))?;
    room.step(150)?;
    same(&room, &[2, 3])?;
    assert!(!room.stats(2)?.unsupported && room.stats(2)?.prediction.replayed > 0);
    room.check()
}
#[test]
fn three_dig_build_and_blast_in_one_place_on_a_bad_line() -> Result {
    three_dig_build_and_blast(0)
}
#[test]
fn three_others_do_so_too() -> Result {
    three_dig_build_and_blast(1)
}

#[test]
fn a_room_goes_on_from_its_save_with_the_ground_that_was_dug() -> Result {
    let mut first = room(7, 2, Network::rtt(60))?;
    first.step(30)?;
    act(&mut first, 2, Act { dig: true, ..STAND })?;
    first.step(20)?;
    let save = first.peer(HOST)?.save_bytes();
    let dug = hash(&first, HOST)?;
    let folder = tempfile::tempdir()?;
    files(folder.path())?;
    let mut next = NetPlay::host_from(Play::<Quarry>::in_folder(folder.path(), 1, None)?, &save)?;
    let back = next.join_as(Who(2), Network::rtt(60))?;
    next.step(30)?;
    assert_eq!(hash(&next, back)?, dug);
    same(&next, &[back])?;
    assert!(!next.stats(back)?.unsupported);
    next.check()
}

/// A link with 100 milliseconds for both ways that takes so many bytes in a tick, datagrams first. QUIC holds 32 kB of the
/// stream. The guest walks to and fro, and there is a blast near it meanwhile. Answers with the tick in which it walks ahead
/// of the host, that in which it has the whole ground, and the bytes of that.
fn joins_over(
    host: &mut Play<Quarry>,
    peer: PeerId,
    folder: &std::path::Path,
    seed: u64,
    rate: usize,
) -> Result<(u64, u64, usize)> {
    use crate::net::room::{Authority, Client, Line};
    use std::collections::{BTreeMap, VecDeque};
    const HELD: usize = 32 * 1024;
    const WAY: u64 = 3;
    const LEAD: u64 = 9;
    let mut authority = Authority::new(&host.host.session)?;
    let mut guest = Play::<Quarry>::in_folder(folder, seed, None)?;
    let mut client = Client::new(peer);
    client.timing = crate::net::Timing::with_lead(LEAD as u8);
    let plan = Plan::of()?;
    let now = authority.tick.0;
    authority.admit(peer, Tick(now + 1))?;
    let baseline = authority.outgoing(&host.host.session, peer, true)?;
    for bytes in baseline.reliable {
        client.control(&mut guest.host.session, &plan, &bytes)?;
    }
    for bytes in baseline.datagrams {
        client.receive(&mut guest.host.session, &plan, &bytes)?;
    }
    let (mut stream, mut fast) = (VecDeque::<Vec<u8>>::new(), VecDeque::<Vec<u8>>::new());
    // What is under way, with the tick in which it comes.
    let (mut down, mut up) = (VecDeque::new(), VecDeque::<(u64, bool, Vec<u8>)>::new());
    let (mut gone, mut room, mut walks, mut sent) = (0, 0, None, 0);
    let mut ahead = BTreeMap::<u64, Vec3>::new();
    let mut whole = None;
    for tick in 1..6000 {
        while let Some((_, is_input, bytes)) = up.pop_front_if(|(at, ..)| *at <= tick) {
            if is_input { authority.receive(peer, &bytes)? } else { authority.request(peer, &bytes)? }
        }
        if tick == 40 {
            Blocks::blast(&mut host.game_mut().world, Vec3::new(5., -6., 9.), 3.);
        }
        authority.step(&mut host.host)?;
        let there = host.game().miner(peer).map(|who| host.game().world.global(who).origin);
        if let Some((here, there)) = ahead.remove(&(now + tick)).zip(there) {
            assert!((here - there).length() < 0.05, "{tick}: {here:?} {there:?}");
        }
        let waiting = fast.iter().map(Vec::len).sum();
        let all = stream.iter().map(Vec::len).sum::<usize>() - gone;
        let queue = (all.saturating_sub(HELD), usize::from(all > HELD));
        let out = authority.outgoing_on(&host.host.session, peer, false, Line::new(waiting, queue))?;
        sent += out.reliable.iter().map(Vec::len).sum::<usize>();
        stream.extend(out.reliable);
        fast.extend(out.datagrams);
        room += rate;
        while let Some(packet) = fast.pop_front_if(|packet| packet.len() <= room) {
            room -= packet.len();
            down.push_back((tick + WAY, true, packet));
        }
        while fast.is_empty()
            && room > 0
            && let Some(frame) = stream.front()
        {
            let some = room.min(frame.len() - gone);
            (room, gone) = (room - some, gone + some);
            if gone == frame.len() {
                down.push_back((tick + WAY, false, stream.pop_front().unwrap()));
                gone = 0;
            }
        }
        if stream.is_empty() && fast.is_empty() {
            room = 0;
        }
        while let Some((_, is_datagram, bytes)) = down.pop_front_if(|(at, ..)| *at <= tick) {
            if is_datagram {
                client.receive(&mut guest.host.session, &plan, &bytes)?;
            } else {
                client.control(&mut guest.host.session, &plan, &bytes)?;
            }
        }
        client.finish(&mut guest.host.session, &plan, Tick(now + tick - WAY.min(tick)), 0)?;
        guest.host.session.state.game.act = Act { walk: [if tick / 30 % 2 == 0 { 1 } else { -1 }, 0], ..STAND };
        if let Some(who) = guest.game().miner(peer).filter(|_| walks.is_some())
            && let Some(tick) = client.motion.stats().predicted
        {
            ahead.insert(tick.0, guest.game().world.global(who).origin);
        }
        let target = now + tick + LEAD - WAY;
        up.push_back((tick + WAY, true, client.input(&mut guest.host.session, &plan, Tick(target))?));
        up.extend(client.ground.out.drain(..).map(|question| (tick + WAY, false, question)));
        let stats = client.motion.stats();
        let is_ahead = client.motion.entity().is_some() && !stats.waiting && stats.predicted == Some(Tick(target));
        assert!(is_ahead || walks.is_none(), "it stands still in tick {tick}: {stats:?}");
        walks = walks.or(is_ahead.then_some(tick));
        let hash = |play: &Play<Quarry>| state_hash(&play.game().ground().cells);
        let is_same = walks.is_some() && hash(&guest) == hash(host);
        whole = whole.or(is_same.then_some((tick, sent)));
        if let (Some(walks), Some((whole, sent))) = (walks, whole.filter(|_| is_same && tick > 100)) {
            return Ok((walks, whole, sent));
        }
    }
    panic!("the ground has not come at {rate} bytes a tick")
}

#[test]
fn a_late_guest_walks_soon_and_has_a_wide_ground_in_seconds() -> Result {
    let folder = tempfile::tempdir()?;
    files(folder.path())?;
    let mut host = Play::<Quarry>::in_folder(folder.path(), LARGE, None)?;
    let mut random = Random::new(5);
    for _ in 0..300 {
        let at = [60., 20., 60.].map(|far| random.range(-far, far) as f32);
        Blocks::blast(&mut host.game_mut().world, Vec3::new(at[0], at[1] - 12., at[2]), 4.);
        let ground = host.game().world.find("ground").unwrap();
        let cells = &mut host.game_mut().world.get_mut::<Blocks>(ground).unwrap().cells;
        cells.fill(at.map(|n| n as i32), [3, 3, 7], "planks");
        cells.clear_box([-3, 0, -3], [14, 30, 14]);
        cells.fill([-3, -3, -3], [14, 3, 14], "planks");
    }
    // Who begins with the same ground gets what was dug. Another one asks for all of it.
    for (peer, seed, most) in [(2, LARGE, (30, 30, 40_000)), (3, LARGE + 1, (60, 180, 300_000))] {
        let (walks, all, bytes) = joins_over(&mut host, peer, folder.path(), seed, 1_000_000 / 8 / 60)?;
        assert!(walks <= most.0 && all <= most.1 && bytes <= most.2, "{walks} {all} {bytes}");
    }
    Ok(())
}

#[test]
fn only_what_changes_costs_bytes() -> Result {
    let mut room = room(7, 2, Network::rtt(100))?;
    room.step(120)?;
    let mut before = room.stats(2)?.reliable_to_guest;
    let mut more = |room: &NetPlay<Quarry>| -> Result<u64> {
        let now = room.stats(2)?.reliable_to_guest;
        Ok(now - std::mem::replace(&mut before, now))
    };
    room.step(120)?;
    assert_eq!(more(&room)?, 0);
    for _ in 0..4 {
        for next in [Act { dig: true, look: [0, -1, 1], ..STAND }, Act { build: true, look: [0, -1, 1], ..STAND }] {
            act(&mut room, 2, next)?;
            room.step(1)?;
            act(&mut room, 2, STAND)?;
            room.step(14)?;
        }
    }
    let dug = more(&room)?;
    assert!((1..8 * 20).contains(&dug), "{dug}");
    let gone = Blocks::blast(&mut room.player(HOST)?.game_mut().world, Vec3::new(10., -9., 10.), 8.).len();
    room.step(30)?;
    let blast = more(&room)?;
    assert!(gone > 2000 && (1..600).contains(&blast), "{gone} {blast}");
    same(&room, &[2])
}

#[test]
fn a_raft_of_blocks_comes_and_goes_and_has_its_own_cells() -> Result {
    let mut room = room(RAFT, 2, Network::rtt(60))?;
    room.step(40)?;
    let raft = |room: &NetPlay<Quarry>, peer| -> Result<Option<(Entity, u64, usize)>> {
        let world = &room.peer(peer)?.game().world;
        let raft = world.first::<Raft>();
        Ok(raft.map(|(e, _)| {
            (e, state_hash(&world.get::<Blocks>(e).unwrap().cells), world.get::<Blocks>(e).unwrap().count())
        }))
    };
    let (at_host, hash, count) = raft(&room, HOST)?.unwrap();
    assert_eq!(count, 18);
    assert_eq!(raft(&room, 2)?.unwrap().1, hash);
    room.player(HOST)?.game_mut().world.get_mut::<Blocks>(at_host).unwrap().cells.clear([1, 0, 1]);
    let late = room.join(Network::rtt(60))?;
    room.step(40)?;
    for peer in [2, late] {
        assert_eq!(raft(&room, peer)?.unwrap().2, 17);
        assert_eq!(raft(&room, peer)?.unwrap().1, raft(&room, HOST)?.unwrap().1);
    }
    room.player(HOST)?.game_mut().world.despawn(at_host);
    room.step(40)?;
    assert!(raft(&room, 2)?.is_none());
    same(&room, &[2, late])?;
    room.check()
}

#[test]
fn ground_that_comes_later_stops_a_guest_and_lets_it_pass_when_it_goes() -> Result {
    let mut room = room(7, 2, Network::rtt(100))?;
    room.step(40)?;
    room.player(HOST)?.game_mut().has_raft = true;
    room.join(Network::rtt(100))?;
    room.step(40)?;
    let z = |room: &NetPlay<Quarry>, peer| -> Result<f32> {
        let game = room.peer(peer)?.game();
        Ok(game.world.global(game.miner(2).unwrap()).origin.z)
    };
    act(&mut room, 2, Act { walk: [0, 1], ..STAND })?;
    room.step(60)?;
    assert!(!room.stats(2)?.unsupported && z(&room, 2)? < 1.8 && z(&room, HOST)? < 1.8);
    assert_eq!(room.stats(2)?.prediction.corrections, 0, "it knows the raft in its way");
    let world = &mut room.player(HOST)?.game_mut().world;
    let raft = world.first::<Raft>().unwrap().0;
    world.despawn(raft);
    room.step(20)?;
    let before = room.stats(2)?.prediction.corrections;
    room.step(40)?;
    assert!(z(&room, 2)? > z(&room, HOST)? + 0.2 && z(&room, HOST)? > 3., "it walks ahead of the host");
    assert_eq!(room.stats(2)?.prediction.corrections, before, "nothing is in its way any more");
    room.check()
}

#[test]
fn a_raft_that_goes_before_it_was_told_is_no_fault() -> Result {
    use crate::net::ground::{Grounds, Known, Starts, Telling};
    let mut room = room(RAFT, 2, Network::rtt(60))?;
    room.step(1)?;
    let late = room.join(Network::rtt(60))?;
    let world = &mut room.player(HOST)?.game_mut().world;
    let raft = world.first::<Raft>().unwrap().0;
    world.despawn(raft);
    room.step(40)?;
    same(&room, &[2, late])?;
    room.check()?;

    let mut world = World::new();
    let raft = world.spawn("");
    world.with(raft, Blocks::default());
    let (mut telling, mut names) = (Telling::default(), crate::net::plan::Names::default());
    names.insert(raft, 1);
    let mut grounds = Grounds::default();
    for takes in [false, true] {
        let known = Known { is_root: &|_| true, names: &names, is_of_map: &|_| false, starts: &Starts::none() };
        telling.look(&world, &known, None, &mut Vec::new());
        telling.frames(&world, Tick(0), 1000, takes)?.iter().for_each(|frame| grounds.receive(&frame[1..]));
        world.despawn(raft);
        names.clear();
    }
    assert_eq!(grounds.received(), 1);
    grounds.apply(Some(1), &world, &Default::default())?;
    Ok(())
}

#[test]
fn kinds_that_come_and_go_for_hours_do_not_add_up() -> Result {
    use crate::net::ground::{Grounds, Known, Starts, Telling};
    for (count, rounds) in [(1, 100), (40, 20)] {
        let mut world = World::new();
        let all: Vec<_> = (0..count).map(|n| world.spawn(&format!("ground{n}"))).collect();
        for ground in &all {
            world.with(*ground, Blocks::default());
        }
        let mut copy = world.clone();
        let (mut telling, names) = (Telling::default(), crate::net::plan::Names::default());
        let known = Known { is_root: &|_| false, names: &names, is_of_map: &|_| false, starts: &Starts::default() };
        let mut grounds = Grounds::default();
        for round in 0..rounds {
            for (n, ground) in all.iter().enumerate() {
                let blocks = world.get_mut::<Blocks>(*ground).unwrap();
                (0..100).for_each(|at| {
                    blocks.set([at % 10, 0, at / 10], &format!("{:0100}", (round * 40 + n) * 100 + at as usize))
                });
            }
            telling.look(&world, &known, None, &mut Vec::new());
            loop {
                let frames = telling.frames(&world, Tick(0), 1 << 20, true)?;
                if frames.is_empty() {
                    break;
                }
                frames.iter().for_each(|frame| grounds.receive(&frame[1..]));
                grounds.apply(Some(grounds.received()), &copy, &Default::default())?;
            }
        }
        grounds.show(&mut copy, &Default::default());
        for ground in all {
            assert!(copy.get::<Blocks>(ground).unwrap().cells == world.get::<Blocks>(ground).unwrap().cells);
        }
    }
    Ok(())
}

#[test]
fn ground_that_is_gone_carries_nobody_and_what_no_guest_has_is_told() -> Result {
    let mut room = room(7, 2, Network::rtt(60))?;
    room.step(40)?;
    let feet = |room: &NetPlay<Quarry>, peer| -> Result<f32> {
        let game = room.peer(peer)?.game();
        Ok(game.world.global(game.miner(2).unwrap()).origin.y)
    };
    let world = &mut room.player(HOST)?.game_mut().world;
    let late = world.spawn("late");
    world.with(late, Blocks::default());
    world.get_mut::<Blocks>(late).unwrap().set([0, 40, 0], "stone");
    room.step(40)?;
    let log = format!("{:?}", room.peer(HOST)?.log());
    assert!(log.contains("guests do not see what happens to the `blocks` of late: they came later"), "{log}");
    // The entity has to stay for the rule of this game.
    let world = &mut room.player(HOST)?.game_mut().world;
    world.despawn(late);
    let ground = world.find("ground").unwrap();
    world.rename(ground, "other");
    let ground = world.spawn("ground");
    world.with(ground, Blocks::default());
    let other = world.find("other").unwrap();
    world.despawn(other);
    let late = room.join(Network::rtt(60))?;
    room.step(60)?;
    same(&room, &[2, late])?;
    assert!(feet(&room, HOST)? < -2. && (feet(&room, 2)? - feet(&room, HOST)?).abs() < 3.);
    assert_eq!(room.peer(2)?.game().ground().count(), 0);
    Ok(())
}

#[test]
fn the_last_ground_of_a_save_is_gone_for_whoever_comes() -> Result {
    use crate::net::ground::{Grounds, Known, Starts, Telling};
    let mut begun = World::new();
    let ground = begun.spawn("ground");
    begun.with(ground, Blocks::default());
    begun.get_mut::<Blocks>(ground).unwrap().set([0; 3], "stone");
    let (now, names, mut telling) = (World::new(), crate::net::plan::Names::default(), Telling::default());
    let starts = Starts::new(&begun, &now);
    let known = Known { is_root: &|_| false, names: &names, is_of_map: &|_| false, starts: &starts };
    let mut grounds = Grounds::default();
    for _ in 0..2 {
        telling.look(&now, &known, None, &mut Vec::new());
        telling.frames(&now, Tick(0), 1000, true)?.iter().for_each(|frame| grounds.receive(&frame[1..]));
    }
    assert_eq!(grounds.received(), 1);
    assert!(grounds.apply(Some(1), &begun, &Default::default())?);
    grounds.show(&mut begun, &Default::default());
    assert!(begun.get::<Blocks>(ground).unwrap().cells.is_empty() && grounds.out.is_empty());
    Ok(())
}

#[test]
fn what_nobody_puts_right_is_no_guess() {
    use crate::net::ground::Grounds;
    let mut world = World::new();
    let ground = world.spawn("");
    world.with(ground, Blocks::default());
    world.get_mut::<Blocks>(ground).unwrap().set([0; 3], "stone");
    let dig = |world: &mut World| drop(world.get_mut::<Blocks>(ground).unwrap().clear([0; 3]));
    Grounds::default().guess(&mut world, Tick(1), |world| Some(world), dig);
    assert_eq!(world.get::<Blocks>(ground).unwrap().count(), 1);
}

#[test]
fn a_host_cannot_fill_the_memory_of_a_guest() -> Result {
    use crate::net::ground::Grounds;
    let (world, mut grounds) = (World::new(), Grounds::default());
    // It begins without a hash, as `a`. Each patch has one run of one cell in another chunk, and the first one the name.
    let mut frame = vec![2, 1, 1, 0, 0, 0, 0, 1, b'a'];
    for at in 0..5000_u32 {
        frame.extend([2, 1, 0, 0, 0, 128 | (at % 128) as u8, (at / 128) as u8, 0, 0]);
        frame.extend(if at == 0 { &[1, 1, b'x'][..] } else { &[0] });
        frame.extend([0, 1, 0, 1, 1]);
    }
    grounds.receive(&frame);
    let fault = grounds.apply(Some(1), &world, &Default::default()).unwrap_err();
    assert!(fault.cause.contains("more ground of blocks than a guest can take"), "{fault}");
    Ok(())
}

#[test]
fn a_motor_waits_for_ground_that_was_far_away_when_it_was_sent() -> Result {
    use crate::net::ground::{Known, Starts, Telling};
    let mut world = World::new();
    let ground = world.spawn("ground");
    world.with(ground, Blocks::default());
    let cells = &mut world.get_mut::<Blocks>(ground).unwrap().cells;
    cells.set([0; 3], "stone");
    cells.set([100, 0, 0], "stone");
    let (mut telling, names) = (Telling::default(), crate::net::plan::Names::default());
    let known = Known { is_root: &|_| false, names: &names, is_of_map: &|_| false, starts: &Starts::default() };
    let at = |x: f32| Some(Vec3::new(x, 0., 0.));
    telling.look(&world, &known, at(0.), &mut Vec::new());
    assert_eq!(telling.needed(&world, at(0.), Tick(0)), None, "nothing was sent");
    assert_eq!(telling.frames(&world, Tick(1), 100_000, true)?.len(), 2);
    assert_eq!(telling.needed(&world, at(0.), Tick(2)), Some(1));
    assert_eq!(telling.needed(&world, at(90.), Tick(3)), Some(2));
    Ok(())
}

#[test]
fn too_many_kinds_leave_a_guest_what_it_has() -> Result {
    let mut room = room(7, 2, Network::rtt(60))?;
    room.step(40)?;
    let world = &mut room.player(HOST)?.game_mut().world;
    let ground = world.find("ground").unwrap();
    let blocks = world.get_mut::<Blocks>(ground).unwrap();
    (0..200).for_each(|at| blocks.set([at - 100, 20, 0], &format!("{at:0100}")));
    room.step(40)?;
    assert_eq!(room.peer(2)?.game().ground().count(), 48 * 48 * 24);
    let world = &mut room.player(HOST)?.game_mut().world;
    world.get_mut::<Blocks>(ground).unwrap().clear_box([-100, 20, 0], [200, 1, 1]);
    room.step(40)?;
    assert!(format!("{:?}", room.peer(HOST)?.log()).contains("the names of their kinds are too long"));
    same(&room, &[2])
}

#[test]
fn a_guest_asks_once_for_the_whole_ground() -> Result {
    use crate::net::ground::{Known, Starts, Telling};
    let mut world = World::new();
    let ground = world.spawn("ground");
    world.with(ground, Blocks::default());
    world.get_mut::<Blocks>(ground).unwrap().set([0; 3], "stone");
    let mut telling = Telling::default();
    let names = crate::net::plan::Names::default();
    let look = |telling: &mut Telling| -> Result<usize> {
        let mut faults = Vec::new();
        let starts = Starts::new(&world, &world);
        let known = Known { is_root: &|_| false, names: &names, is_of_map: &|_| false, starts: &starts };
        telling.look(&world, &known, None, &mut faults);
        assert!(faults.is_empty());
        Ok(telling.frames(&world, Tick(0), 1000, true)?.iter().map(Vec::len).sum())
    };
    let first = look(&mut telling)?;
    assert!(first > 0 && look(&mut telling)? == 0);
    assert!(telling.asks(&7_u32.to_le_bytes()).is_err(), "there is no such ground");
    assert!(telling.asks(&[1, 0, 0]).is_err() && telling.asks(&[1, 0, 0, 0, 0]).is_err());
    telling.asks(&1_u32.to_le_bytes())?;
    assert!(look(&mut telling)? > 0);
    assert!(telling.asks(&1_u32.to_le_bytes()).is_err(), "nobody lets the host send it again and again");
    Ok(())
}

#[test]
fn a_broken_frame_of_ground_is_a_fault_and_no_crash() -> Result {
    use crate::net::ground::{Grounds, Known, Starts, Telling};
    let mut world = World::new();
    let ground = world.spawn("ground");
    world.with(ground, Blocks::default());
    world.get_mut::<Blocks>(ground).unwrap().cells.fill([-5; 3], [20, 9, 30], "stone");
    let (mut telling, names) = (Telling::default(), crate::net::plan::Names::default());
    let known = Known { is_root: &|_| false, names: &names, is_of_map: &|_| false, starts: &Starts::default() };
    telling.look(&world, &known, None, &mut Vec::new());
    let frame = telling.frames(&world, Tick(0), 100_000, true)?.remove(0);
    let read = |bytes: &[u8]| {
        let mut grounds = Grounds::default();
        grounds.receive(bytes);
        grounds.apply(Some(1), &world, &Default::default())
    };
    assert!(read(&frame[1..])?);
    let mut random = Random::new(1);
    for end in 3..frame.len() {
        assert!(read(&frame[1..end]).is_err(), "{end} bytes");
    }
    for _ in 0..3000 {
        let mut other = frame[1..].to_vec();
        for _ in 0..random.whole(1, 4) {
            let at = random.whole(0, other.len() as i64 - 1) as usize;
            other[at] = random.whole(0, 255) as u8;
        }
        drop(read(&other));
    }
    Ok(())
}

#[cfg(feature = "p2p")]
#[test]
fn a_live_room_tells_its_ground_also_to_a_guest_that_began_with_another() -> Result {
    use crate::net::{Room, Route};
    use live::{pair, wait};
    let folder = tempfile::tempdir()?;
    files(folder.path())?;
    let mut host = Room::<Quarry>::host_in(folder.path(), ODD, None, Route::local(), true)?;
    let mut guests = [pair(&mut host, folder.path())?, pair(&mut host, folder.path())?];
    let cells = |room: &Room<Quarry>| state_hash(&room.game().ground().cells);
    let (mut digs, before) = (0, host.game().ground().count());
    guests[1].key("e", true)?;
    wait(|| {
        host.step()?;
        guests.iter_mut().try_for_each(|guest| guest.step().map(drop))?;
        digs += 1;
        let is_dug = host.game().ground().count() < before;
        Ok((is_dug && guests.iter().all(|guest| cells(guest) == cells(&host))).then_some(()))
    })?;
    assert!(digs > 1);
    Ok(())
}
