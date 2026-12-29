//! cargo run --release -p agentengine-game --example peers
//! CPU time and application traffic in a local eight-player room. No sockets or drawing.
//! With `-- --roots 1024 400` it measures instead what a tick costs the host with so many roots, of which 400 move.
#[cfg(feature = "packaged")]
fn main() {}
#[cfg(not(feature = "packaged"))]
fn main() -> agentengine_game::prelude::Result {
    measure::run()
}

#[cfg(not(feature = "packaged"))]
mod measure {
    use agentengine_game::prelude::*;
    use net::{Conditions, Network, Owner, PLAYERS, PeerId};
    use std::time::Instant;

    #[derive(Clone, Default, Reflect, Component)]
    struct Pawn;
    #[derive(Clone, Default, Reflect, Component)]
    struct Crate;
    net::message! {
        #[derive(Clone,Reflect,Component)]
        struct Motor{position:Vec3}
    }
    fn walk(m: &mut Motor, dx: &i8, _: Tick) {
        m.position.x += f32::from(*dx) * 0.1;
    }
    fn pose(m: &Motor) -> Transform {
        Transform::at(m.position)
    }

    fn pawn(world: &mut World, peer: PeerId) -> Entity {
        let entity = world.spawn_unnamed();
        let m = Motor { position: vec3(0., 0., f64::from(peer)) };
        world.with(entity, Pawn).with(entity, Owner(peer)).with(entity, pose(&m)).with(entity, m);
        entity
    }

    #[derive(Clone, Reflect)]
    struct Room {
        world: World,
        /// So many crates move.
        moving: u32,
    }
    #[derive(Clone, Reflect)]
    struct Move {
        peer: PeerId,
        dx: i8,
    }
    impl Game for Room {
        const NAME: &str = "peers";
        type Command = Move;
        fn types(t: &mut Types) {
            t.add::<Owner>().add::<Pawn>().add::<Motor>().add::<Crate>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            for peer in 1..=PLAYERS as PeerId {
                pawn(&mut world, peer);
            }
            Ok(Self { world, moving: 0 })
        }
        fn step(&mut self, step: &mut Step<Move>) {
            for order in step.commands {
                let own = self.world.all::<Owner>().find(|(_, o)| o.0 == order.peer).map(|(e, _)| e);
                let entity = own.unwrap_or_else(|| pawn(&mut self.world, order.peer));
                let motor = self.world.get_mut::<Motor>(entity).unwrap();
                walk(motor, &order.dx, step.tick);
                let t = pose(motor);
                self.world.insert(entity, t);
            }
            if self.moving > 0 {
                let crates: Vec<_> = self.world.all::<Crate>().map(|(e, _)| e).take(self.moving as usize).collect();
                for entity in crates {
                    self.world.get_mut::<Transform>(entity).unwrap().position.y = (step.tick.0 % 60) as f32 * 0.1;
                }
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }
    impl Multiplayer for Room {
        type Input = i8;
        type View = ();
        fn network(plan: &mut net::Plan<Self>) {
            plan.entity::<Pawn>().sample::<Transform>();
            plan.entity::<Crate>().sample::<Transform>();
            plan.predict::<Pawn, Motor>(walk, pose);
        }
        fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
            Ok(Self { world: start.world(), moving: 0 })
        }
        fn input(&self, _: PeerId, c: &Controls) -> i8 {
            i8::from(c.held("right")) - i8::from(c.held("left"))
        }
        fn command(peer: PeerId, dx: i8) -> Move {
            Move { peer, dx }
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
    }

    fn report(name: &str, mut costs: Vec<u128>) {
        costs.sort_unstable();
        let us = |percent: usize| costs[(costs.len() * percent).div_ceil(100) - 1] as f64 / 1000.;
        println!(
            "{name} ({} samples) median {:.2} us, p95 {:.2}, p99 {:.2}, max {:.2}",
            costs.len(),
            us(50),
            us(95),
            us(99),
            us(100)
        );
    }

    fn room(loss: f32) -> Result {
        let link = Conditions { delay_ms: 50, jitter_ms: if loss == 0. { 0 } else { 15 }, loss, duplicate: loss };
        let mut room = NetPlay::<Room>::with(7, PLAYERS, Network { to_guest: link, to_host: link, lead: None })?;
        let mut costs = Vec::new();
        let mut queue = 0;
        for tick in 0..3600 {
            if tick % 60 == 0 {
                let (a, b) = if tick % 120 == 0 { ("right", "left") } else { ("left", "right") };
                for peer in 1..=PLAYERS as u32 {
                    room.release(peer, b)?.hold(peer, a)?;
                }
            }
            let start = Instant::now();
            room.step(1)?;
            costs.push(start.elapsed().as_nanos());
            let mut pending = 0;
            for peer in 2..=PLAYERS as u32 {
                let stats = room.stats(peer)?;
                pending += stats.to_guest.queued + stats.to_host.queued;
            }
            queue = queue.max(pending);
        }
        let (mut up, mut down, mut corrections, mut underruns, mut depth, mut missing, mut late) =
            (0, 0, 0, 0, 0, 0, 0);
        for peer in 2..=PLAYERS as u32 {
            let s = room.stats(peer)?;
            up += s.to_host.bytes + s.reliable_to_host;
            down += s.to_guest.bytes + s.reliable_to_guest;
            corrections += s.prediction.corrections;
            underruns += s.underruns;
            depth = depth.max(s.prediction.deepest);
            missing += s.input.missing;
            late += s.input.late;
        }
        report(&format!("eight players, loss {loss}"), costs);
        println!(
            "B/s to host {}, from host {}, peak {} datagrams queued, {corrections} corrections, {underruns} holds, deepest {depth}, {missing} missing, {late} late",
            up / 60,
            down / 60,
            queue
        );
        room.check()
    }
    /// A square of crates around the players, one in every metre.
    fn crates(roots: usize, moving: u32) -> Result {
        let mut host = Play::<Room>::new(7)?;
        let game = host.game_mut();
        game.moving = moving;
        let side = (roots as f64).sqrt().ceil();
        for i in 0..roots.saturating_sub(PLAYERS) {
            let at = vec3((i as f64 % side) - side / 2., 0., (i as f64 / side).floor() - side / 2.);
            let entity = game.world.spawn_unnamed();
            game.world.with(entity, Crate).with(entity, Transform::at(at));
        }
        let mut room = NetPlay::<Room>::from_play(host, PLAYERS, Network::default())?;
        room.step(120)?;
        let traffic = |room: &NetPlay<Room>| room.stats(2).map(|s| s.to_guest.bytes + s.reliable_to_guest);
        let before = traffic(&room)?;
        let mut costs = Vec::new();
        for _ in 0..1200 {
            room.step(1)?;
            costs.push(room.host_time().as_nanos());
        }
        let bytes = (traffic(&room)? - before) / 20;
        report(&format!("the host with {roots} roots, {moving} of them moving, and {} guests", PLAYERS - 1), costs);
        let stats = room.stats(2)?;
        println!("{bytes} B/s to each guest, {} roots left out, {} waiting", stats.left_out, stats.waiting_roots);
        room.leave(PLAYERS as PeerId)?;
        let start = Instant::now();
        let late = room.join(Network::default())?;
        println!("a join takes {:.2} ms", start.elapsed().as_secs_f64() * 1000.);
        let mut ticks = 0;
        while ticks == 0 || room.stats(late)?.waiting_roots > 0 {
            room.step(1)?;
            ticks += 1;
        }
        println!("and {ticks} ticks until it has every root that it may see");
        Ok(())
    }
    macro_rules! query {
        ($p:ident,$t:ident,$c:ident,$col:ident,$shape:ident,$floor:expr,$size:expr,$start:expr,$right:expr) => {{
            let mut world = World::new();
            let floor = world.spawn("floor");
            let e = world.spawn("player");
            world.with(floor, $t::at($floor)).with(floor, $col::$shape($size));
            world.with(e, $t::at($start)).with(e, $c::default());
            let mut physics = $p::new();
            for _ in 0..60 {
                physics.step(&mut world);
            }
            let mut query = physics.walking(&world, e)?;
            let mut ground = physics.stride(&world, e)?;
            ground.character.walk = $right * 3.;
            for length in [1, 8, 32] {
                let mut costs = Vec::new();
                for _ in 0..500 {
                    let mut m = ground.clone();
                    let start = Instant::now();
                    for _ in 0..length {
                        query.advance(&mut m)?;
                    }
                    costs.push(start.elapsed().as_nanos());
                    std::hint::black_box(m);
                }
                report(&format!("{} {length} steps", stringify!($c)), costs);
            }
        }};
    }

    pub fn run() -> Result {
        let words: Vec<_> = std::env::args().skip(1).collect();
        if words.first().is_some_and(|word| word == "--roots") {
            let number = |i: usize, usual: u32| words.get(i).map_or(Some(usual), |word| word.parse().ok());
            let Some((roots, moving)) = number(1, 1024).zip(number(2, 400)) else {
                return Err(
                    Fault::new("cannot read the numbers behind `--roots`").fix("say for example `--roots 1024 400`")
                );
            };
            return crates(roots as usize, moving);
        }
        room(0.)?;
        room(0.05)?;
        query!(
            Physics,
            Transform,
            Character,
            Collider,
            cuboid,
            vec3(0., -0.5, 0.),
            vec3(20., 1., 10.),
            vec3(0., 1., 0.),
            Vec3::RIGHT
        );
        query!(
            Physics2,
            Transform2,
            Character2,
            Collider2,
            rect,
            vec2(0., -0.5),
            vec2(20., 1.),
            vec2(0., 1.),
            Vec2::RIGHT
        );
        Ok(())
    }
}
