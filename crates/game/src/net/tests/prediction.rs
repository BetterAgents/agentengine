use super::*;
use agentengine_net::predict::INTERVAL;
#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
message! {
    #[derive(Clone,Reflect,Component)]
    struct Motor{x:i32,jumps:u32,wind:f32}
}
/// A second root of the player.
#[derive(Clone, Default, Reflect, Component)]
struct Cargo;
message! {
    #[derive(Clone,Reflect,Component)]
    struct Freight{words:[u32;20000]}
}
message! {
    #[derive(Clone,Reflect,Component)]
    struct Weight{kg:f32}
}
// More than one packet of samples.
message! {
    #[derive(Clone,Reflect,Component)]
    struct Bulk{words:[u32;300]}
}
message! {
    #[derive(Clone,Default,Reflect,PartialEq)]
    struct Move{dx:i8,jump:bool,warp:bool,pass:bool}
}
fn walk(m: &mut Motor, input: &Move, _: Tick) {
    m.x += i32::from(input.dx);
    m.jumps += u32::from(input.jump);
}
fn pose(m: &Motor) -> Transform {
    Transform::at(vec3(f64::from(m.x) * 0.1, 0., 0.))
}
#[derive(Clone, Reflect)]
struct Track {
    world: World,
    steps: u32,
    cues: u32,
}
#[derive(Clone, Reflect)]
struct Order {
    peer: PeerId,
    input: Move,
}
impl Game for Track {
    const NAME: &str = "track";
    type Command = Order;
    fn types(t: &mut Types) {
        t.add::<Pawn>().add::<Motor>().add::<Owner>().add::<Cargo>().add::<Freight>().add::<Weight>().add::<Bulk>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let e = world.spawn("pawn");
        world.with(e, Pawn).with(e, Owner(2)).with(e, Transform::default()).with(e, Motor { x: 0, jumps: 0, wind: 0. });
        Ok(Self { world, steps: 0, cues: 0 })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        self.steps += 1;
        let e = self.world.find("pawn").unwrap();
        let peer = self.world.get::<Owner>(e).unwrap().0;
        for order in step.commands.iter().filter(|o| o.peer == peer) {
            let motor = self.world.get_mut::<Motor>(e).unwrap();
            walk(motor, &order.input, step.tick);
            if order.input.jump {
                step.cue(e, 1u8);
            }
            if order.input.warp {
                motor.x = 500;
                step.cut(e);
            }
            let t = pose(motor);
            self.world.insert(e, t);
            if order.input.pass {
                self.world.insert(e, Owner(3));
            }
        }
    }
}
impl Multiplayer for Track {
    type Input = Move;
    type View = ();
    fn network(p: &mut Plan<Self>) {
        p.entity::<Pawn>().sample::<Transform>();
        p.entity::<Cargo>().on_change::<Freight>().on_change::<Weight>().sample::<Bulk>();
        p.predict::<Pawn, Motor>(walk, pose);
        p.cue::<u8>(|m| m.jump.then_some(1), |g, n| g.cues += u32::from(n));
    }
    fn input(&self, _: PeerId, c: &Controls) -> Move {
        Move {
            dx: i8::from(c.held("right")) - i8::from(c.held("left")),
            jump: c.pressed("space"),
            warp: c.pressed("t"),
            pass: c.pressed("p"),
        }
    }
    fn missing(last: Option<&Move>, n: u32) -> Move {
        Move { dx: last.filter(|_| n <= 3).map_or(0, |i| i.dx), ..Move::default() }
    }
    fn command(peer: PeerId, input: Move) -> Order {
        Order { peer, input }
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world(), steps: 0, cues: 0 })
    }
}

fn pawn(room: &NetPlay<Track>, id: PeerId) -> Entity {
    room.peer(id).unwrap().game().world.all::<Pawn>().next().unwrap().0
}
fn motor(room: &NetPlay<Track>, id: PeerId) -> &Motor {
    room.peer(id).unwrap().game().world.get::<Motor>(pawn(room, id)).unwrap()
}
fn x(room: &NetPlay<Track>, peer: PeerId) -> f32 {
    room.shown(peer, pawn(room, peer), 1.).unwrap().position.x
}

#[test]
fn start_stop_reverse_and_jump_respond_on_the_next_sample() -> Result {
    for ms in [0, 50, 100, 200] {
        let mut room = NetPlay::<Track>::with(7, 3, Network::rtt(ms))?;
        let e = pawn(&room, 2);
        room.hold(2, "right")?.press(2, "space")?.step(1)?;
        assert_eq!((motor(&room, 2).x, motor(&room, 2).jumps), (1, 1));
        for hz in [60, 144] {
            assert!(room.shown(2, e, 60. / f64::from(hz))?.position.x > 0.);
        }
        assert_eq!(x(&room, 3), 0.);
        assert!(room.peer(3)?.game().world.get::<Motor>(pawn(&room, 3)).is_none());
        room.release(2, "right")?.hold(2, "left")?.step(1)?;
        assert_eq!(motor(&room, 2).x, 0);
        room.release(2, "left")?.step(1)?;
        assert_eq!(motor(&room, 2).x, 0);
        room.hold(2, "right")?.step(50)?.release(2, "right")?.step(35)?;
        for id in [1, 2, 3] {
            assert_eq!(x(&room, id), 5.);
        }
        assert_eq!(room.peer(2)?.game().steps, 0);
        assert_eq!(room.peer(2)?.game().cues, 1);
        assert_eq!(room.peer(3)?.game().cues, 1);
        assert_eq!(room.stats(2)?.prediction.corrections, 0);
        room.check()?;
        if ms != 0 {
            let mut off = NetPlay::<Track>::with(7, 2, Network::rtt(ms))?;
            off.predict(2, false)?.hold(2, "right")?.step(1)?;
            assert_eq!(x(&off, 2), 0.);
        }
    }
    Ok(())
}

type Heard = std::collections::BTreeMap<(u8, NetId), Vec<(u64, u64)>>;

/// 300 ticks with 200 other roots over a link that takes `rate` bytes a tick. Its queue is like that of QUIC:
/// 16,000 bytes with 32 for each packet, and what is new pushes out the oldest. So many bytes of changes wait all the
/// time. Returns all that was sent, and for each kind and root the ticks that arrived, with when.
fn over_a_link(rate: usize, tells: bool, changes: usize) -> Result<(Vec<Vec<u8>>, Heard)> {
    use crate::net::room::Authority;
    let mut host = Play::<Track>::new(7)?;
    for _ in 0..200 {
        let world = &mut host.game_mut().world;
        let e = world.spawn_unnamed();
        world.with(e, Pawn).with(e, Transform::default());
    }
    let mut authority = Authority::new(&host.host.session)?;
    authority.admit(2, Tick(1))?;
    assert_eq!(authority.objects.id(host.game().world.find("pawn").unwrap()), Some(1));
    authority.outgoing(&host.host.session, 2, true)?;
    let mut queue = std::collections::VecDeque::<Vec<u8>>::new();
    let (mut sent, mut heard, mut room) = (Vec::new(), Heard::new(), 0);
    for now in 1..=300 {
        // What stands goes seldom, so all of them move.
        let world = &mut host.game_mut().world;
        for pawn in world.all::<Pawn>().map(|(pawn, _)| pawn).collect::<Vec<_>>() {
            world.get_mut::<Transform>(pawn).unwrap().position.z = now as f32;
        }
        authority.step(&mut host.host)?;
        let waiting: usize = if tells { queue.iter().map(Vec::len).sum() } else { 0 };
        let line = crate::net::room::Line::new(waiting, (changes, 1));
        for packet in authority.outgoing_on(&host.host.session, 2, false, line)?.datagrams {
            sent.push(packet.clone());
            while queue.iter().map(|p| p.len() + 32).sum::<usize>() + packet.len() > 16_000 {
                queue.pop_front();
            }
            queue.push_back(packet);
        }
        room += rate;
        while let Some(packet) = queue.pop_front_if(|p| p.len() <= room) {
            room -= packet.len();
            let mut bytes = &packet[2..];
            let tick = u64::read(&mut bytes)?;
            if packet[1] != 3 {
                heard.entry((packet[1], 0)).or_default().push((tick, now));
                continue;
            }
            u64::read(&mut bytes)?;
            while !bytes.is_empty() {
                let id = NetId::read(&mut bytes)?;
                agentengine_net::stream::get(&mut bytes)?;
                heard.entry((3, id)).or_default().push((tick, now));
            }
        }
        if queue.is_empty() {
            room = 0;
        }
    }
    Ok((sent, heard))
}

#[test]
fn a_thin_link_brings_the_view_the_motor_and_the_own_root_and_every_other_in_turn() -> Result {
    let first: [((u8, NetId), u64); 3] =
        [((agentengine_net::SNAPSHOT, 0), 1), ((crate::net::motion::OWNER, 0), 3), ((3, 1), 3)];
    // A sample of everything takes 8,000 bytes. These links take 3,000 and 1,500 in that time.
    for (rate, late, apart) in [(1000, 9, 21), (500, 18, 45)] {
        let (_, heard) = over_a_link(rate, true, 0)?;
        for (what, every) in first {
            let ticks = &heard[&what];
            // None is missing but those still on their way.
            assert!(ticks.iter().zip(1..).all(|(&(tick, _), n)| tick == n * every), "{what:?} at {rate}");
            assert!(ticks.last().unwrap().0 + late >= 300, "{what:?} at {rate}");
            assert!(ticks.iter().all(|(tick, now)| now - tick <= late), "{what:?} at {rate}");
        }
        for id in 2..=201 {
            let mut before = 0;
            for tick in heard[&(3, id)].iter().map(|&(tick, _)| tick).chain([300]) {
                assert!(tick - before <= apart, "root {id} at {rate}: nothing from {before} to {tick}");
                before = tick;
            }
        }
    }
    // Without a word about the queue it is always the front that gets lost.
    let (_, heard) = over_a_link(1000, false, 0)?;
    assert!(first.iter().all(|(what, _)| heard.get(what).map_or(0, Vec::len) < 10));
    // A link that takes everything gets the same bytes either way.
    let (wide, all) = (over_a_link(100_000, true, 0)?, over_a_link(100_000, false, 0)?);
    assert!(wide.0 == all.0 && wide.1 == all.1);
    assert!(over_a_link(100_000, true, 5000)?.0 == all.0);
    Ok(())
}

#[test]
fn samples_leave_space_on_a_thin_link_for_the_changes_that_wait() -> Result {
    let first = [(agentengine_net::SNAPSHOT, 0), (crate::net::motion::OWNER, 0), (3, 1)];
    for rate in [1500, 2000] {
        let share = |changes| -> Result<(usize, Heard)> {
            let (sent, heard) = over_a_link(rate, true, changes)?;
            Ok((sent.iter().map(Vec::len).sum::<usize>() * 100 / (rate * 300), heard))
        };
        let (alone, _) = share(0)?;
        let (beside, heard) = share(5000)?;
        // The view and the motor come on top of the samples.
        assert!(alone > 80 && (30..70).contains(&beside), "{alone} and {beside} % at {rate}");
        // What goes first is as fresh as before, and every other root still has its turn.
        assert!(first.iter().all(|what| heard[what].iter().all(|(tick, now)| now - tick <= 9)));
        assert!((2..=201).all(|id| heard[&(3, id)].len() > 3), "{rate}");
    }
    Ok(())
}

/// The guest has gone on alone, and nothing on the host has moved. Only a sample can bring it back.
#[test]
fn without_prediction_the_own_figure_is_at_once_where_the_host_has_it() -> Result {
    let mut room = NetPlay::<Track>::new(7, 2)?;
    let (clean, lost) = (Conditions::default(), Conditions { loss: 1., ..Default::default() });
    room.step(300)?.link(2, lost, clean)?.hold(2, "right")?.step(2)?;
    assert_ne!(x(&room, 2), x(&room, 1));
    room.predict(2, false)?.step(3)?;
    assert_eq!(x(&room, 2), x(&room, 1));
    room.check()
}

#[test]
fn two_lost_packets_recover_three_correct_exactly_eight_moves() -> Result {
    for lost in 1..=3 {
        let net = Network::rtt(100);
        let mut room = NetPlay::<Track>::with(7, 2, net)?;
        let blocked = Conditions { loss: 1., ..net.to_host };
        room.link(2, blocked, net.to_guest)?.hold(2, "right")?.press(2, "space")?.step(lost)?;
        room.link(2, net.to_host, net.to_guest)?.step(9 - lost)?;
        assert_eq!(motor(&room, 2).x, if lost == 3 { 8 } else { 9 });
        assert_eq!(motor(&room, 2).jumps, u32::from(lost != 3));
        assert_eq!(room.peer(2)?.game().cues, 1);
        let stats = room.stats(2)?;
        assert_eq!(stats.prediction.corrections, u64::from(lost == 3));
        if lost == 3 {
            assert_eq!(stats.prediction.last_replay, 8);
            assert!((x(&room, 2) - 0.9).abs() < 0.001);
        }
        room.release(2, "right")?.step(12)?;
        assert_eq!(x(&room, 2), x(&room, 1));
        room.check()?;
    }
    Ok(())
}

#[test]
fn motion_is_bounded_through_an_outage_and_a_teleport_cuts_both_histories() -> Result {
    let net = Network::rtt(100);
    let mut room = NetPlay::<Track>::with(7, 3, net)?;
    room.hold(2, "right")?.step(30)?;
    let lost = Conditions { loss: 1., ..Default::default() };
    room.link(2, lost, lost)?.step(60)?;
    assert!(room.stats(2)?.prediction.waiting);
    let frozen = x(&room, 2);
    room.step(10)?;
    assert_eq!(x(&room, 2), frozen);
    room.link(2, net.to_host, net.to_guest)?.release(2, "right")?.step(30)?;
    let p = room.stats(2)?.prediction;
    assert!(!p.waiting && p.resyncs > 0 && p.deepest <= 32);
    assert_eq!(x(&room, 1), x(&room, 2));
    room.press(2, "t")?.step(9)?;
    for id in [2, 3] {
        assert_eq!(room.shown(id, pawn(&room, id), 0.5)?.position.x, 50.);
    }
    room.check()
}

#[test]
fn convergence_with_asymmetric_delay_jitter_loss_and_duplication() -> Result {
    for loss in [0.01, 0.05] {
        let network = Network {
            to_host: Conditions { delay_ms: 95, jitter_ms: 15, loss, duplicate: 0.1 },
            to_guest: Conditions { delay_ms: 5, jitter_ms: 15, loss, duplicate: 0.1 },
            lead: None,
        };
        for seed in 0..4 {
            let mut room = NetPlay::<Track>::with(seed, 3, network)?;
            for _ in 0..12 {
                room.hold(2, "right")?.step(14)?.release(2, "right")?.hold(2, "left")?.step(11)?.release(2, "left")?;
            }
            room.step(50)?;
            assert_eq!(x(&room, 2), x(&room, 1));
            assert_eq!(x(&room, 3), x(&room, 1));
            assert!(room.stats(2)?.prediction.deepest <= 32);
            room.check()?;
        }
    }
    Ok(())
}

#[cfg(any(feature = "physics", feature = "physics-flat"))]
macro_rules! static_ground {
    ($p:ident,$c:ident,$col:ident,$t:ident,$method:ident,$step:ident,$shape:ident,$floor:expr,$size:expr,$start:expr,$right:expr) => {
        #[derive(Clone, Reflect)]
        struct Platform {
            world: World,
            physics: $p,
        }
        fn drive(c: &mut $c, m: &Move, _: Tick) {
            c.walk = $right * (f64::from(m.dx) * 3.);
            c.jump = if m.jump { 5. } else { 0. };
        }
        impl Game for Platform {
            const NAME: &str = "platform";
            type Command = Order;
            fn types(t: &mut Types) {
                t.add::<Pawn>().add::<Owner>().add::<Cargo>();
            }
            fn new(start: &mut Start) -> Result<Self> {
                let mut game = Self::replica(start, 1)?;
                let e = game.world.spawn("walker");
                game.world.with(e, Pawn).with(e, Owner(2)).with(e, $t::at($start)).with(e, $c::default());
                for _ in 0..30 {
                    game.physics.step(&mut game.world);
                }
                Ok(game)
            }
            fn world(&self) -> Option<&World> {
                Some(&self.world)
            }
            fn world_mut(&mut self) -> Option<&mut World> {
                Some(&mut self.world)
            }
            fn step(&mut self, step: &mut Step<Order>) {
                let e = self.world.find("walker").unwrap();
                for command in step.commands.iter().filter(|c| c.peer == 2) {
                    drive(self.world.get_mut::<$c>(e).unwrap(), &command.input, step.tick);
                }
                step.$step(&mut self.world, &mut self.physics);
            }
        }
        impl Multiplayer for Platform {
            type Input = Move;
            type View = ();
            fn network(plan: &mut Plan<Self>) {
                plan.entity::<Pawn>().sample::<$t>();
                plan.entity::<Cargo>().sample::<$t>();
                plan.$method::<Pawn>(|game| &game.physics, drive);
            }
            fn input(&self, _: PeerId, c: &Controls) -> Move {
                Move { dx: i8::from(c.held("right")), jump: c.pressed("space"), ..Move::default() }
            }
            fn command(peer: PeerId, input: Move) -> Order {
                Order { peer, input }
            }
            fn view_for(&self, _: PeerId) {}
            fn apply(&mut self, _: PeerId, _: ()) -> Result {
                Ok(())
            }
            fn replica(start: &mut Start, id: PeerId) -> Result<Self> {
                let mut world = start.world();
                if id != HOST {
                    world.spawn("local");
                }
                let e = world.spawn("floor");
                world.with(e, $t::at($floor)).with(e, $col::$shape($size));
                Ok(Self { world, physics: $p::new() })
            }
        }
        #[test]
        fn a_refused_jump_then_a_real_jump_matches_the_host() -> Result {
            let net = Network::rtt(100);
            let mut room = NetPlay::<Platform>::with(7, 2, net)?;
            let p = room.peer(2)?.game().world.all::<Pawn>().next().unwrap().0;
            room.link(2, Conditions { loss: 1., ..net.to_host }, net.to_guest)?.press(2, "space")?.step(3)?;
            assert!(room.peer(2)?.game().world.get::<$c>(p).unwrap().velocity.y > 0.);
            room.link(2, net.to_host, net.to_guest)?.step(6)?;
            assert!(room.peer(2)?.game().world.get::<$c>(p).unwrap().on_ground);
            assert_eq!(room.stats(2)?.prediction.corrections, 1);
            room.press(2, "space")?.hold(2, "right")?.step(1)?;
            assert!((room.peer(2)?.game().world.get::<$c>(p).unwrap().velocity.y - 4.8365).abs() < 0.00001);
            room.step(40)?.release(2, "right")?.step(80)?;
            let host = &room.peer(1)?.game().world;
            assert_eq!(room.peer(2)?.game().world.get::<$t>(p), host.get::<$t>(host.find("walker").unwrap()));
            assert_eq!(room.stats(2)?.prediction.corrections, 1);
            room.check()
        }
        #[test]
        fn on_a_floor_whose_name_is_too_long_to_send_nobody_predicts_and_all_stay() -> Result {
            let mut room = NetPlay::<Platform>::with(7, 2, Network::rtt(60))?;
            room.step(12)?;
            assert!(!room.stats(2)?.unsupported);
            let world = &mut room.player(HOST)?.game_mut().world;
            let floor = world.find("floor").unwrap();
            world.rename(floor, &"n".repeat(97));
            room.step(30)?;
            assert!(room.stats(2)?.unsupported);
            // It still goes where its player wants, a little later.
            room.hold(2, "right")?.step(40)?.release(2, "right")?.step(60)?;
            let p = room.peer(2)?.game().world.all::<Pawn>().next().unwrap().0;
            let host = &room.peer(HOST)?.game().world;
            let there = *host.get::<$t>(host.find("walker").unwrap()).unwrap();
            assert!(there.position.x > 1.);
            assert_eq!(room.peer(2)?.game().world.get::<$t>(p), Some(&there));
            room.player(HOST)?.game_mut().world.rename(floor, "floor");
            room.step(30)?;
            assert!(!room.stats(2)?.unsupported);
            room.check()
        }
        /// The guest cannot predict, and says so once. It stays, and its figure goes where the host has it.
        fn goes_without(room: &mut NetPlay<Platform>, why: &str) -> Result {
            // Time to land, and for the news of it.
            room.step(30)?;
            let x = |room: &NetPlay<Platform>, peer| -> Result<f32> {
                let world = &room.peer(peer)?.game().world;
                let (walker, _) = world.all::<Pawn>().next().unwrap();
                Ok(world.get::<$t>(walker).unwrap().position.x)
            };
            let from = x(room, HOST)?;
            room.hold(2, "right")?;
            // Longer than the pause between two tries.
            for _ in 0..70 {
                room.step(1)?;
                assert!(room.stats(2)?.unsupported);
            }
            room.release(2, "right")?.step(60)?;
            assert!(x(room, HOST)? > from + 1.);
            assert_eq!(x(room, 2)?, x(room, HOST)?);
            let log = room.peer(2)?.log();
            let told: Vec<_> = log.iter().filter(|line| line.contains("not predicted for now")).collect();
            assert!(told.len() == 1 && told[0].contains(why), "{log:?}");
            Ok(())
        }
        /// It moves in the tick of the key.
        fn predicts_again(room: &mut NetPlay<Platform>) -> Result {
            room.step(60)?;
            assert!(!room.stats(2)?.unsupported);
            room.hold(2, "right")?.step(1)?;
            let world = &room.peer(2)?.game().world;
            let (walker, _) = world.all::<Pawn>().next().unwrap();
            assert!(world.get::<$c>(walker).unwrap().velocity.x > 0.);
            room.release(2, "right")?.step(60)?;
            room.check()
        }
        #[test]
        fn on_a_floor_that_only_the_host_has_a_guest_stays_and_predicts_later() -> Result {
            let mut room = NetPlay::<Platform>::with(7, 2, Network::rtt(60))?;
            room.step(12)?;
            assert!(!room.stats(2)?.unsupported);
            // Its marker brings it to the guest, but without its name and its shape.
            let world = &mut room.player(HOST)?.game_mut().world;
            let slab = world.spawn("slab");
            let mut at = $t::at($floor);
            at.position.y += 1.;
            world.with(slab, Cargo).with(slab, at).with(slab, $col::$shape($size));
            let walker = world.find("walker").unwrap();
            world.get_mut::<$t>(walker).unwrap().position.y += 1.1;
            goes_without(&mut room, "static collider named `slab`")?;
            let id = room.id(slab).unwrap();
            assert!(room.entity(2, id).is_some());
            // Somebody else comes while it is so.
            let late = room.join(Network::rtt(60))?;
            room.step(30)?;
            assert!(room.entity(late, id).is_some());
            room.player(HOST)?.game_mut().world.despawn(slab);
            predicts_again(&mut room)
        }
        #[test]
        fn with_other_layers_at_the_host_a_guest_stays_and_predicts_later() -> Result {
            let mut room = NetPlay::<Platform>::with(7, 2, Network::rtt(60))?;
            room.step(12)?;
            assert!(!room.stats(2)?.unsupported);
            let set = |room: &mut NetPlay<Platform>, layers: crate::physics::Layers| -> Result<_> {
                let world = &mut room.player(HOST)?.game_mut().world;
                let walker = world.find("walker").unwrap();
                let collider = world.get_mut::<$col>(walker).unwrap();
                Ok(std::mem::replace(&mut collider.layers, layers))
            };
            let before = set(&mut room, crate::physics::Layers::Bits(1))?;
            goes_without(&mut room, "different collision layers")?;
            set(&mut room, before)?;
            predicts_again(&mut room)
        }
    };
}
#[cfg(feature = "physics")]
mod space {
    use super::*;
    static_ground!(
        Physics,
        Character,
        Collider,
        Transform,
        character,
        physics,
        cuboid,
        vec3(0., -0.5, 0.),
        vec3(30., 1., 10.),
        vec3(0., 1., 0.),
        Vec3::RIGHT
    );
}
#[cfg(feature = "physics-flat")]
mod flat {
    use super::*;
    static_ground!(
        Physics2,
        Character2,
        Collider2,
        Transform2,
        character2,
        physics2,
        rect,
        vec2(0., -0.5),
        vec2(30., 1.),
        vec2(0., 1.),
        Vec2::RIGHT
    );
}

#[test]
fn transfer_discards_private_state_and_old_queued_movement() -> Result {
    let mut room = NetPlay::<Track>::with(7, 3, Network::rtt(100))?;
    room.hold(2, "right")?.step(5)?.press(2, "p")?.step(18)?;
    let old = room.peer(2)?.game();
    assert!(!old.world.has::<Motor>(pawn(&room, 2)));
    assert_eq!(motor(&room, 1).x, 6);
    assert_eq!(motor(&room, 3).x, 6);
    room.hold(3, "left")?.step(1)?;
    assert_eq!(motor(&room, 3).x, 5);
    room.release(3, "left")?.step(24)?;
    assert_eq!(x(&room, 1), x(&room, 2));
    assert_eq!(x(&room, 1), x(&room, 3));
    room.check()
}

#[test]
fn late_inputs_on_a_new_route_increase_the_lead_without_repeated_edges() -> Result {
    let net = Network::rtt(50);
    let mut room = NetPlay::<Track>::with(9, 2, net)?;
    let lead = room.stats(2)?.lead;
    room.step(30)?.link(2, Conditions { delay_ms: 125, ..Default::default() }, net.to_guest)?.step(80)?;
    assert!(room.stats(2)?.lead > lead);
    room.press(2, "space")?.step(30)?;
    assert_eq!(motor(&room, 1).jumps, 1);
    assert_eq!(motor(&room, 2).jumps, 1);
    assert_eq!(room.peer(2)?.game().cues, 1);
    room.check()
}

#[cfg(feature = "p2p")]
#[test]
fn the_first_input_after_a_pause_uses_the_latest_owner_checkpoint() -> Result {
    use crate::net::room::{Authority, Client};

    let mut host = Play::<Track>::new(7)?;
    let mut guest = Play::<Track>::new(7)?;
    guest.game_mut().world = World::new();
    let mut authority = Authority::new(&host.host.session)?;
    authority.admit(2, Tick(1))?;
    let mut client = Client::new(2);
    let baseline = authority.outgoing(&host.host.session, 2, true)?;
    let session = &mut guest.host.session;
    for packet in baseline.reliable {
        client.control(session, &authority.plan, &packet)?;
    }
    for packet in baseline.datagrams {
        client.receive(session, &authority.plan, &packet)?;
    }
    client.finish(session, &authority.plan, Tick(0), 0)?;
    guest.hold("right");
    let first = client.input(&mut guest.host.session, &authority.plan, Tick(1))?;
    authority.receive(2, &first)?;

    // Only the host keeps stepping. Its hold policy moves right four times in all.
    guest.release("right").hold("left").press("space");
    let session = &mut guest.host.session;
    client.begin(session);
    let mut delayed = Vec::new();
    for tick in 1..=62 {
        authority.step(&mut host.host)?;
        let batch = authority.outgoing(&host.host.session, 2, false)?;
        for packet in batch.reliable {
            client.control(session, &authority.plan, &packet)?;
        }
        for packet in batch.datagrams {
            if tick == 57 {
                delayed.push(packet);
            } else {
                client.receive(session, &authority.plan, &packet)?;
            }
        }
    }
    assert_eq!(session.tick, Tick(62));
    assert!(client.try_rebase(session, &authority.plan, Tick(1))?);
    // Drop this packet. Only the copy in the next batch can deliver the jump.
    let _lost = client.input(session, &authority.plan, Tick(66))?;
    client.finish(session, &authority.plan, Tick(62), 0)?;
    let state = client.motion.stats();
    assert_eq!(state.confirmed, Some(Tick(60)));
    assert_eq!(state.predicted, Some(Tick(66)));
    assert_eq!(state.deepest, 0);
    let e = session.state.game.world.all::<Pawn>().next().unwrap().0;
    let motor = session.state.game.world.get::<Motor>(e).unwrap();
    assert_eq!((motor.x, motor.jumps), (3, 1));
    assert_eq!(session.state.game.cues, 1);
    assert_eq!(session.state.game.steps, 0);

    // The old input batch is gone. A delayed pose cannot rewind the new owner.
    client.begin(session);
    for packet in delayed {
        client.receive(session, &authority.plan, &packet)?;
    }
    for tick in 63..=69 {
        authority.step(&mut host.host)?;
        let batch = authority.outgoing(&host.host.session, 2, false)?;
        for packet in batch.reliable {
            client.control(session, &authority.plan, &packet)?;
        }
        for packet in batch.datagrams {
            client.receive(session, &authority.plan, &packet)?;
        }
        if tick == 64 {
            // A second wave of snapshots and a spike in the RTT estimate. The host
            // has yet to decide tick 66, so the owner still needs that input.
            assert!(!client.try_rebase(session, &authority.plan, Tick(66))?);
            let next = client.input(session, &authority.plan, Tick(67))?;
            authority.receive(2, &next)?;
            client.finish(session, &authority.plan, Tick(64), 0)?;
            let motor = session.state.game.world.get::<Motor>(e).unwrap();
            assert_eq!((motor.x, motor.jumps), (2, 1));
            assert_eq!(client.motion.stats().predicted, Some(Tick(67)));
            client.begin(session);
        }
        if tick == 67 {
            assert!(!client.try_rebase(session, &authority.plan, Tick(67))?);
        }
    }
    client.finish(session, &authority.plan, Tick(69), 0)?;
    let game = host.game();
    assert_eq!(game.world.get::<Motor>(game.world.find("pawn").unwrap()).unwrap().jumps, 1);
    assert_eq!(client.motion.stats().confirmed, Some(Tick(69)));
    assert_eq!(client.motion.stats().corrections, 0);
    assert_eq!(session.state.game.cues, 1);
    Ok(())
}

#[cfg(feature = "p2p")]
#[test]
fn a_real_guest_moves_before_the_next_host_tick_and_confirms_one_jump() -> Result {
    let dir = tempfile::tempdir()?;
    let mut host = Room::<Track>::host_in(dir.path(), 8, None, Route::local(), true)?;
    let mut guest = super::live::pair(&mut host, dir.path())?;
    let pose = |room: &Room<Track>| {
        let game = room.game();
        let e = game.world.all::<Pawn>().next().unwrap().0;
        let motor = game.world.get::<Motor>(e).unwrap();
        (motor.x, motor.jumps)
    };
    super::live::press(&mut host, &mut guest, &["right", "space"])?;
    let moved = pose(&guest);
    assert!(moved.0 > 0 && moved.1 == 1, "{moved:?}");
    assert_eq!(guest.game().cues, 1);
    assert_eq!(pose(&host), (0, 0));
    guest.key("right", false)?;
    guest.key("space", false)?;
    let pressed = host.tick().0;
    super::live::wait(|| {
        super::live::hear(&mut host, &mut guest)?;
        host.step()?;
        guest.step()?;
        Ok((pose(&host) == moved
            && guest.connection.stats(HOST)?.prediction.confirmed.is_some_and(|t| t.0 > pressed + 25))
        .then_some(()))
    })?;
    assert_eq!(pose(&guest), pose(&host));
    assert_eq!(guest.game().steps, 0);
    assert_eq!(guest.game().cues, 1);
    Ok(())
}

#[cfg(feature = "remote")]
#[test]
fn a_trace_finds_the_first_visible_field_that_changed() -> Result {
    use crate::net::trial::trial;
    use serde_json::{Value, json};
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("move.net");
    let setup = json!({"seed":19,"players":3,"link":{"up":62,"down":38,"jitter":15,"loss":0.05,"duplicate":0.2}});
    let steps = json!([
        {"do":"hold","peer":2,"key":"right"},
        {"do":"step","count":60},
        {"do":"release","peer":2,"key":"right"},
        {"do":"step","count":30},
        {"do":"check"}
    ]);
    let task = json!({"test":{"setup":setup,"steps":steps,"trace":{"peer":2,"file":file}}});
    trial::<Track>(folder.path(), &task.to_string())?;
    let replay = || trial::<Track>(folder.path(), &json!({"replay":file}).to_string());
    assert_eq!(replay()?["verified"], 90);
    let text = std::fs::read_to_string(&file)?;
    let mut rows = text.lines().map(str::to_owned).collect::<Vec<_>>();
    for i in [7, 42] {
        let mut row: Value = serde_json::from_str(&rows[i]).unwrap();
        assert!(row["objects"]["1"]["fields"]["transform"].is_string(), "{row}");
        row["objects"]["1"]["fields"]["transform"] = "different".into();
        rows[i] = row.to_string();
    }
    std::fs::write(&file, rows.join("\n"))?;
    let e = replay().unwrap_err();
    assert!(e.cause.contains("peer 2 first differs at tick 7, object 1 field transform"), "{e}");
    assert!(e.fix.contains("net replay"));
    Ok(())
}

/// The guest would slide its figure to where the host has put it.
#[test]
fn the_motor_waits_for_a_cut_that_has_no_space() -> Result {
    let mut room = NetPlay::<Track>::new(7, 2)?;
    room.step(5)?.narrow(2, Some((0, 0)))?.press(2, "t")?.step(9)?;
    assert_eq!((motor(&room, HOST).x, motor(&room, 2).x), (500, 0));
    room.narrow(2, None)?.step(3)?;
    assert_eq!((motor(&room, 2).x, x(&room, 2)), (500, 50.));
    Ok(())
}

/// It gets its owner in the same tick in which it becomes too large for a frame, so the guest never hears of either.
#[test]
fn another_root_that_waits_for_ever_does_not_stop_the_motor() -> Result {
    let mut room = NetPlay::<Track>::new(7, 2)?;
    let world = &mut room.player(HOST)?.game_mut().world;
    let cargo = world.spawn_unnamed();
    world.insert(cargo, Cargo);
    room.step(5)?;
    let world = &mut room.player(HOST)?.game_mut().world;
    world.with(cargo, Owner(2)).with(cargo, Freight { words: [1; 20000] });
    room.step(5)?.press(2, "t")?.step(9)?;
    assert_eq!((motor(&room, HOST).x, motor(&room, 2).x), (500, 500));
    Ok(())
}

/// How often the log of the host has a line with all of these.
fn told(room: &NetPlay<Track>, words: &[&str]) -> Result<usize> {
    Ok(room.peer(HOST)?.log().iter().filter(|line| words.iter().all(|word| line.contains(word))).count())
}
/// A stone with a place and a chest with a weight. Returns their numbers as well.
fn two_more(room: &mut NetPlay<Track>) -> Result<[(Entity, NetId); 2]> {
    let world = &mut room.player(HOST)?.game_mut().world;
    let (stone, chest) = (world.spawn("stone"), world.spawn("chest"));
    world.with(stone, Pawn).with(stone, Transform::at(vec3(1., 0., 0.)));
    world.with(chest, Cargo).with(chest, Weight { kg: 1. });
    room.step(12)?;
    Ok([stone, chest].map(|e| (e, room.id(e).unwrap())))
}
/// Where the stone is and what the chest weighs, as far as this guest knows them.
fn known(room: &NetPlay<Track>, peer: PeerId, [stone, chest]: [(Entity, NetId); 2]) -> Result<[Option<f32>; 2]> {
    let world = &room.peer(peer)?.game().world;
    Ok([
        room.entity(peer, stone.1).and_then(|e| world.get::<Transform>(e)).map(|t| t.position.x),
        room.entity(peer, chest.1).and_then(|e| world.get::<Weight>(e)).map(|weight| weight.kg),
    ])
}

#[test]
fn a_root_with_a_number_that_cannot_be_sent_waits_and_everybody_stays() -> Result {
    let mut room = NetPlay::<Track>::new(7, 2)?;
    let both = two_more(&mut room)?;
    let [(stone, _), (chest, _)] = both;
    let set = |room: &mut NetPlay<Track>, x: f32, kg: f32| -> Result {
        let world = &mut room.player(HOST)?.game_mut().world;
        world.get_mut::<Transform>(stone).unwrap().position.x = x;
        world.get_mut::<Weight>(chest).unwrap().kg = kg;
        Ok(())
    };
    assert_eq!(known(&room, 2, both)?, [Some(1.); 2]);
    set(&mut room, f32::NAN, f32::INFINITY)?;
    room.step(12)?;
    // The guest keeps what it had, and everything else goes on.
    assert_eq!(known(&room, 2, both)?, [Some(1.); 2]);
    room.hold(2, "right")?.step(1)?.release(2, "right")?.step(12)?;
    assert_eq!((motor(&room, 2).x, motor(&room, HOST).x), (1, 1));
    // Somebody comes meanwhile and gets all the others.
    let late = room.join(Network::default())?;
    room.step(12)?;
    assert_eq!(known(&room, late, both)?, [None; 2]);
    assert_eq!(x(&room, late), x(&room, HOST));
    assert_eq!(told(&room, &["cannot be sent"])?, 2);
    assert_eq!(told(&room, &["`stone`", Transform::NAME, "not finite"])?, 1);
    assert_eq!(told(&room, &["`chest`", Weight::NAME, "not finite"])?, 1);
    set(&mut room, 3., 3.)?;
    room.step(12)?;
    for peer in [2, late] {
        assert_eq!(known(&room, peer, both)?, [Some(3.); 2]);
    }
    room.check()
}

#[test]
fn a_root_whose_sample_is_too_long_waits_and_everybody_stays() -> Result {
    let mut room = NetPlay::<Track>::new(7, 2)?;
    let both = two_more(&mut room)?;
    let chest = both[1].0;
    room.player(HOST)?.game_mut().world.with(chest, Bulk { words: [1; 300] }).with(chest, Weight { kg: 2. });
    room.step(12)?;
    let late = room.join(Network::default())?;
    room.step(12)?;
    // What does not go with the samples still comes to whoever knows the root.
    assert_eq!(known(&room, 2, both)?, [Some(1.), Some(2.)]);
    assert_eq!(known(&room, late, both)?, [Some(1.), None]);
    assert_eq!(told(&room, &["cannot be sent"])?, 1);
    assert_eq!(told(&room, &["`chest`", Bulk::NAME, "bytes"])?, 1);
    room.player(HOST)?.game_mut().world.remove::<Bulk>(chest);
    room.step(12)?;
    assert_eq!(known(&room, late, both)?, [Some(1.), Some(2.)]);
    room.check()
}

#[test]
fn a_motor_with_a_number_that_cannot_be_sent_is_not_predicted_for_so_long() -> Result {
    let mut room = NetPlay::<Track>::with(7, 2, Network::rtt(60))?;
    let wind = |room: &mut NetPlay<Track>, wind: f32| -> Result {
        let e = pawn(room, HOST);
        room.player(HOST)?.game_mut().world.get_mut::<Motor>(e).unwrap().wind = wind;
        Ok(())
    };
    room.step(12)?;
    assert!(!room.stats(2)?.unsupported);
    wind(&mut room, f32::NAN)?;
    room.step(12)?;
    assert!(room.stats(2)?.unsupported);
    room.hold(2, "right")?.step(20)?.release(2, "right")?.step(30)?;
    assert!(room.stats(2)?.unsupported);
    assert!(x(&room, HOST) > 1. && x(&room, 2) == x(&room, HOST));
    assert_eq!(told(&room, &["`pawn`", Motor::NAME, "not predicted for now"])?, 1);
    wind(&mut room, 0.)?;
    room.step(12)?;
    assert!(!room.stats(2)?.unsupported);
    let before = motor(&room, 2).x;
    room.hold(2, "right")?.step(1)?;
    assert_eq!(motor(&room, 2).x, before + 1);
    room.release(2, "right")?.step(12)?;
    room.check()
}

#[test]
fn a_root_that_gets_two_markers_in_a_running_room_is_left_out_until_it_has_one() -> Result {
    // Before the room begins it is an error.
    let mut play = Play::<Track>::new(7)?;
    let world = &mut play.game_mut().world;
    let e = world.find("pawn").unwrap();
    world.insert(e, Cargo);
    let fault = NetPlay::from_play(play, 2, Network::default()).err().unwrap();
    assert!(fault.cause.contains("both network markers"), "{fault}");

    let mut room = NetPlay::<Track>::new(7, 2)?;
    let mut both = two_more(&mut room)?;
    let stone = both[0].0;
    room.player(HOST)?.game_mut().world.insert(stone, Cargo);
    room.step(12)?;
    assert_eq!(room.id(stone), None);
    assert_eq!(known(&room, 2, both)?, [None, Some(1.)]);
    room.hold(2, "right")?.step(1)?.release(2, "right")?.step(12)?;
    assert_eq!((motor(&room, 2).x, motor(&room, HOST).x), (1, 1));
    assert_eq!(told(&room, &["stone has both network markers"])?, 1);
    // A saved game can have it too, and nobody can take it out of there.
    let save = room.peer(HOST)?.save_bytes();
    let mut next = NetPlay::<Track>::host_from(Play::new(7)?, &save)?;
    next.step(1)?;
    assert_eq!(told(&next, &["stone has both network markers"])?, 1);
    room.player(HOST)?.game_mut().world.remove::<Cargo>(stone);
    room.step(12)?;
    both[0].1 = room.id(stone).unwrap();
    assert_eq!(known(&room, 2, both)?, [Some(1.); 2]);
    room.check()
}

/// Motors and places go every few ticks. If a root comes or goes in each of these ticks, they arrive before the stream has
/// told the guest of it. If it is only a tick late, the views between them are in time, and nothing shows what is missing.
#[test]
fn motor_and_places_follow_a_stream_that_is_late_while_roots_come_and_go() -> Result {
    // A tick later, and later than the next root.
    for delay_ms in [10, 80] {
        let mut room = NetPlay::<Track>::new(7, 2)?;
        let world = &mut room.player(HOST)?.game_mut().world;
        let stone = world.spawn("stone");
        world.with(stone, Pawn).with(stone, Transform::default());
        room.step(6)?.late_stream(2, delay_ms)?.hold(2, "right")?;
        let id = room.id(stone).unwrap();
        let most = INTERVAL + Conditions { delay_ms, ..Conditions::default() }.ticks();
        let mut other = None;
        for _ in 0..300 {
            let tick = room.tick().next();
            let world = &mut room.player(HOST)?.game_mut().world;
            world.get_mut::<Transform>(stone).unwrap().position.x = tick.0 as f32;
            if tick.0.is_multiple_of(INTERVAL) {
                other = match other.take() {
                    Some(old) => {
                        world.despawn(old);
                        None
                    }
                    None => {
                        let new = world.spawn_unnamed();
                        world.with(new, Pawn).with(new, Transform::default());
                        Some(new)
                    }
                };
            }
            room.step(1)?;
            if tick.0 < 6 + 2 * most {
                continue;
            }
            let checked = room.stats(2)?.prediction.confirmed.unwrap();
            assert!(tick.0 - checked.0 < most, "{delay_ms} ms: at tick {} the motor is of tick {}", tick.0, checked.0);
            assert_eq!(motor(&room, 2).x, motor(&room, HOST).x, "{delay_ms} ms: at tick {}", tick.0);
            let sampled = room.sampled(2, id).unwrap();
            assert!(tick.0 - sampled.0 < most, "{delay_ms} ms: at tick {} a place is of {}", tick.0, sampled.0);
            let place = room.peer(2)?.game().world.get::<Transform>(room.entity(2, id).unwrap()).unwrap().position;
            assert_eq!(place.x, sampled.0 as f32, "{delay_ms} ms: at tick {}", tick.0);
        }
        assert_eq!(motor(&room, HOST).x, 300);
    }
    Ok(())
}

/// Motors and places of revisions that never come, and some that make no sense for the one that comes next.
#[test]
fn a_guest_keeps_little_of_what_has_no_revision_and_stays() -> Result {
    use crate::net::motion::OWNER;
    use crate::net::room::{Authority, Client, SAMPLE};

    let (mut host, mut guest) = (Play::<Track>::new(7)?, Play::<Track>::new(7)?);
    guest.game_mut().world = World::new();
    let mut authority = Authority::new(&host.host.session)?;
    authority.admit(2, Tick(1))?;
    let mut client = Client::new(2);
    let session = &mut guest.host.session;
    let baseline = authority.outgoing(&host.host.session, 2, true)?;
    for packet in baseline.reliable {
        client.control(session, &authority.plan, &packet)?;
    }
    for packet in baseline.datagrams {
        client.receive(session, &authority.plan, &packet)?;
    }
    for _ in 0..INTERVAL {
        authority.step(&mut host.host)?;
    }
    let real = authority.outgoing(&host.host.session, 2, false)?.datagrams;
    let of = |kind: u8| real.iter().find(|packet| packet[1] == kind).unwrap();
    let forged = |kind: u8, tick: u64, revision: u64| {
        let mut packet = of(kind).clone();
        packet[2..10].copy_from_slice(&tick.to_le_bytes());
        packet[10..18].copy_from_slice(&revision.to_le_bytes());
        packet
    };
    let now = client.replica.revision;
    for n in 0..1000 {
        for kind in [OWNER, SAMPLE] {
            client.receive(session, &authority.plan, &forged(kind, 1000 + n, now + 2 + n))?;
            client.receive(session, &authority.plan, &forged(kind, 1000 + n, u64::MAX - n))?;
        }
        let bytes: usize = client.early.iter().map(|(.., packet)| packet.len()).sum();
        assert!(client.early.len() <= 64 && bytes <= agentengine_net::stream::FRAME);
    }
    // The motor of a root that nobody has, places that end too soon, and an older motor with nothing in it.
    let mut lost = forged(OWNER, 1003, now + 1);
    // Behind the header come the revision, the grant and the number of the root.
    lost[22..30].copy_from_slice(&999_u64.to_le_bytes());
    let mut half = forged(SAMPLE, 1002, now + 1);
    half.pop();
    for packet in [&lost, &half, &forged(OWNER, 1001, now + 1)[..18].to_vec()] {
        client.receive(session, &authority.plan, packet)?;
    }
    assert_eq!(client.early.iter().filter(|one| one.0 == now + 1).count(), 3);

    // The next revision comes, and what was sent with it has come before.
    let world = &mut host.game_mut().world;
    let stone = world.spawn("stone");
    world.with(stone, Pawn).with(stone, Transform::at(vec3(4., 0., 0.)));
    for _ in 0..INTERVAL {
        authority.step(&mut host.host)?;
    }
    let sent = authority.outgoing(&host.host.session, 2, false)?;
    for packet in sent.datagrams.iter().filter(|packet| [OWNER, SAMPLE].contains(&packet[1])) {
        client.receive(session, &authority.plan, packet)?;
    }
    for packet in &sent.reliable {
        client.control(session, &authority.plan, packet)?;
    }
    assert_eq!(client.replica.revision, now + 1);
    client.finish(session, &authority.plan, Tick(2 * INTERVAL), 0)?;
    assert_eq!(client.motion.stats().confirmed, Some(Tick(2 * INTERVAL)));
    // A view that is newer than all of the others shows that these never come.
    assert!(!client.early.is_empty());
    let view = sent.datagrams.iter().find(|packet| packet[1] == agentengine_net::SNAPSHOT).unwrap();
    let mut late = view.clone();
    late[2..10].copy_from_slice(&5000_u64.to_le_bytes());
    client.receive(session, &authority.plan, &late)?;
    assert!(client.early.is_empty());
    Ok(())
}
