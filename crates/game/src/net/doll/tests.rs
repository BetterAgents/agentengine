use super::*;
use crate::net::plan::{Field, When};
use crate::net::present::Presentation;
use crate::net::replicate::{Objects, Projection, Replica, Space};
use crate::net::room::{Authority, Client, Line, Outgoing};
use crate::net::{Conditions, Multiplayer, NetPlay, Network, Owner, PeerId, Plan, message};
use crate::{Controls, Game, Play, Start, Step};
use agentengine_animation::Limb;
use agentengine_reflect::{Component, Reflect, state_hash};
use agentengine_world::{Random, Types};

#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
message! { #[derive(Clone,Reflect,Component)] struct Motor { x:i32 } }
/// Bytes that a root adds to each sample.
#[derive(Clone, Reflect, Component)]
struct Load(u32);
/// A root of which samples hold nothing.
#[derive(Clone, Default, Reflect, Component)]
struct Quiet;

fn walk(motor: &mut Motor, input: &u8, _: Tick) {
    motor.x += i32::from(*input == WALK);
}
fn place(motor: &Motor) -> Transform {
    Transform::at(Vec3::RIGHT * (f64::from(motor.x) * 0.01))
}

const KEYS: [&str; 5] = ["f", "s", "r", "d", "right"];
const WALK: u8 = 5;

/// The host moves the limbs by hand, so that a test decides what happens in each tick and needs no solver.
#[derive(Clone, Reflect)]
struct Stage {
    world: World,
}

impl Stage {
    fn root(&self) -> Entity {
        self.world.first::<Pawn>().unwrap().0
    }
    fn figure(&self) -> Entity {
        self.world.children(self.root()).iter().copied().find(|&e| self.world.has::<Animator>(e)).unwrap()
    }
    fn furnish(world: &mut World, root: Entity) {
        world.with(root, Pawn).with(root, Owner(2)).with(root, Motor { x: 0 });
    }
    fn fall(&mut self, plan: u64, count: usize) {
        self.drop(self.figure(), plan, count);
    }
    fn drop(&mut self, figure: Entity, plan: u64, count: usize) {
        let mut doll = Doll { phase: DollPhase::Falling, plan, ..Doll::default() };
        for part in 0..count {
            let limb = self.world.spawn_unnamed();
            self.world.with(limb, Limb { of: figure, part: part as u16 }).with(limb, Transform::default());
            #[cfg(feature = "physics")]
            if part > 0 {
                let to_anchor = Some(Vec3::new(0.01 * part as f32, 0.3, 0.));
                let joint = crate::physics::Joint { to_anchor, ..Default::default() };
                self.world.insert(limb, joint);
            }
            doll.limbs.push(limb);
        }
        self.world.insert(figure, doll);
        self.push(figure, 0.);
    }
    fn set(&mut self, x: f32) {
        self.push(self.figure(), x);
    }
    fn push(&mut self, figure: Entity, x: f32) {
        for (i, limb) in self.world.get::<Doll>(figure).unwrap().limbs.clone().into_iter().enumerate() {
            let turn = Quat::from_axis_angle(Vec3::BACK, f64::from(x) * 0.1 + i as f64);
            self.world.insert(limb, Transform { rotation: turn, ..Transform::at(Vec3::new(x, 0.25, 0.)) });
        }
        self.world.insert(figure, Transform::at(Vec3::new(x, 0., 0.)));
    }
    fn lie(&mut self) {
        let figure = self.figure();
        self.world.get_mut::<Doll>(figure).unwrap().phase = DollPhase::Lying;
    }
    fn stand(&mut self) {
        let figure = self.figure();
        for limb in self.world.remove::<Doll>(figure).unwrap().limbs {
            self.world.despawn(limb);
        }
    }
}

impl Game for Stage {
    const NAME: &str = "stage";
    type Command = (PeerId, u8);
    fn types(types: &mut Types) {
        types.add::<Pawn>().add::<Owner>().add::<Motor>().add::<Load>().add::<Quiet>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let root = start.spawn(&mut world, "pawn", "first", ())?;
        Self::furnish(&mut world, root);
        Ok(Self { world })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Self::Command>) {
        let limp = |stage: &Self| stage.world.get::<Doll>(stage.figure()).is_some();
        for &(peer, key) in step.commands {
            match (peer, key) {
                (1, 1) => {
                    let figure = self.figure();
                    let animator = self.world.get::<Animator>(figure).unwrap();
                    let figures = step.base.library.figures_of(&self.world);
                    let plan = figures.doll_plan(&animator.model, &animator.graph).unwrap();
                    let (id, count) = (plan.id, plan.limbs.len());
                    drop(figures);
                    self.fall(id, count);
                }
                (1, 2) => self.lie(),
                (1, 3) => self.stand(),
                (1, 4) => {
                    if limp(self) {
                        self.stand();
                    }
                    self.world.despawn(self.root());
                    let root = step.spawn(&mut self.world, "pawn", "first", ()).unwrap();
                    Self::furnish(&mut self.world, root);
                }
                (2, _) if !limp(self) => {
                    let root = self.root();
                    let motor = self.world.get_mut::<Motor>(root).unwrap();
                    walk(motor, &key, step.tick);
                    let transform = place(motor);
                    self.world.insert(root, transform);
                }
                _ => {}
            }
        }
        if self.world.get::<Doll>(self.figure()).is_some_and(|doll| doll.phase == DollPhase::Falling) {
            self.set(step.tick.0 as f32 * 0.02);
        }
    }
}

impl Multiplayer for Stage {
    type Input = u8;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Pawn>("pawn").sample::<Transform>();
        plan.predict::<Pawn, Motor>(walk, place);
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn input(&self, _: PeerId, c: &Controls) -> u8 {
        KEYS.iter().position(|key| c.held(key)).map_or(0, |i| 1 + i as u8)
    }
    fn command(peer: PeerId, key: u8) -> Self::Command {
        (peer, key)
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

const GRAPH: &str = "[doll]\n[states.rest]\nclip = 'idle'\n[states.rise]\nclip = 'walk'";

fn folder(graph: &str) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("animations"))?;
    std::fs::create_dir_all(assets.join("prefabs"))?;
    std::fs::write(assets.join("animations/move.toml"), graph)?;
    std::fs::write(
        assets.join("prefabs/pawn.toml"),
        "transform = {}\n[parts.other]\ntransform = {}\n[parts.figure]\ntransform = {}\nanimator = {model='mannequin', graph='move'}",
    )?;
    Ok(dir)
}

/// The largest angle and distance between a limb of the host and the bone of a guest.
fn apart<G: Game>(host: &World, guest: &Play<G>) -> (f64, f64) {
    let world = guest.game().world().unwrap();
    let (figure, shown) = world.first::<Doll>().expect("the guest shows the fall");
    assert!(shown.sampled() && world.first::<Limb>().is_none());
    let limbs = &host.first::<Doll>().unwrap().1.limbs;
    assert_eq!(shown.anchors.len(), limbs.len() - 1);
    for (&limb, here) in limbs[1..].iter().zip(&shown.anchors) {
        assert!(here.distance_to(anchor(host, limb)) < 0.001, "the guest hangs a limb at {here:?}");
    }
    let figures = guest.host.session.base().library.figures_of(world);
    let plan = figures.doll_plan("mannequin", "move").unwrap();
    assert_eq!(plan.limbs.len(), limbs.len());
    let bones = figures.pose(world, figure).unwrap().places(&figures.rig("mannequin").unwrap().skeleton);
    let mut worst = (0.0_f64, 0.0_f64);
    for (part, &limb) in plan.limbs.iter().zip(limbs) {
        let here = world.global(figure) * bones[part.bone];
        let there = host.get::<Transform>(limb).unwrap();
        worst.0 = worst.0.max(here.basis.get_rotation_quaternion().angle_to(there.rotation).to_degrees());
        worst.1 = worst.1.max(here.origin.distance_to(there.position));
    }
    worst
}

#[test]
fn a_resting_turn_is_a_fifth_of_a_degree_off_and_a_moving_one_less_than_two() {
    let mut random = Random::new(31);
    let mut worst = [0.0_f64; 2];
    let ties = [Quat::IDENTITY, Quat::new(0.5, -0.5, 0.5, -0.5), Quat::new(1., -1., 0., 0.).normalized()];
    let more =
        (0..20_000).map(|_| Quat::from(std::array::from_fn::<_, 4, _>(|_| random.range(-1., 1.) as f32)).normalized());
    for q in ties.into_iter().chain(more) {
        for (worst, bits) in worst.iter_mut().zip([RESTING, MOVING]) {
            assert_eq!(pack(q.to_array(), bits), pack((-q).to_array(), bits));
            let turn = Quat::from(unpack(pack(q.to_array(), bits), bits));
            *worst = worst.max(q.angle_to(turn).to_degrees());
        }
    }
    eprintln!("worst turn at rest and moving: {worst:?} degrees");
    assert!(worst[0] < 0.2 && worst[1] < 1.6);
    for at in [Vec3::ZERO, Vec3::new(0.31, -0.02, 0.5), Vec3::new(-7., 1., 3.), Vec3::UP * 31.] {
        let off = unpack_anchor(pack_anchor(at)).distance_to(at);
        assert!(off <= at.length() * 0.002 + 0.001, "{at:?} is {off} m off");
    }
}

/// Loss, delay, an outage at the end of the fall, somebody who joins late, and the player who walks again.
#[test]
fn guests_see_the_fall_and_its_last_pose_through_an_outage_and_the_owner_walks_again() -> Result {
    let dir = folder(GRAPH)?;
    let noisy = Conditions { delay_ms: 50, jitter_ms: 15, loss: 0.05, duplicate: 0.1 };
    let link = Network { to_host: noisy, to_guest: noisy, lead: None };
    let mut room = NetPlay::from_play(Play::<Stage>::in_folder(dir.path(), 7, None)?, 3, link)?;
    room.hold(2, "right")?.step(30)?;
    assert!(room.peer(2)?.game().world.first::<Motor>().is_some());
    room.press(1, "f")?.step(30)?;
    let x = |room: &NetPlay<Stage>| -> Result<_> {
        Ok(room.peer(2)?.game().world.first::<Doll>().expect("it falls").1.hips.x)
    };
    let before = x(&room)?;
    assert!(room.peer(2)?.game().world.first::<Motor>().is_none());
    assert_eq!(room.stats(2)?.prediction.predicted, None);
    room.step(30)?;
    assert!(x(&room)? > before);
    assert!(room.stats(2)?.to_guest.dropped > 0);
    room.link(2, noisy, Conditions { loss: 1., ..noisy })?.press(1, "s")?.step(30)?;
    assert_eq!(room.peer(2)?.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Falling);
    room.link(2, noisy, noisy)?.step(40)?;
    let late = room.join(link)?;
    for peer in [2, 3, late] {
        assert_eq!(room.peer(peer)?.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Lying);
        let (angle, _) = apart(&room.peer(1)?.game().world, room.peer(peer)?);
        assert!(angle < 1., "player {peer} is {angle} degrees off");
    }
    room.release(2, "right")?.press(1, "r")?;
    for _ in 0..40 {
        // From the first tick that its player predicts, the figure is where they move it.
        let world = &room.step(1)?.peer(2)?.game().world;
        assert!(world.first::<Motor>().is_none() || world.first::<Doll>().is_none());
    }
    for peer in [2, 3, late] {
        assert!(room.peer(peer)?.game().world.first::<Doll>().is_none());
    }
    room.hold(2, "right")?.step(20)?.release(2, "right")?.step(30)?;
    assert!(room.stats(2)?.prediction.predicted.is_some());
    let motor = |peer| -> Result<_> { Ok(room.peer(peer)?.game().world.first::<Motor>().unwrap().1.x) };
    assert_eq!(motor(1)?, motor(2)?);
    room.check()
}

/// The walk goes on below the fall, and shows as soon as the body is up.
#[test]
fn a_fall_goes_over_into_the_walk() -> Result {
    let dir = folder(
        "start = 'ground'\n[doll]\n[parameters]\nspeed = 0.0\n[states.ground]\nblend = 'speed'\n\
        clips = { idle = 0, walk = 1.4 }\npace = 'speed'",
    )?;
    let mut room = NetPlay::from_play(Play::<Stage>::in_folder(dir.path(), 7, None)?, 3, Network::default())?;
    room.step(30)?.press(1, "f")?.step(30)?.press(1, "s")?.step(30)?.hold(2, "right")?.step(5)?;
    // Where the head is in the figure of another player.
    let head = |room: &NetPlay<Stage>| -> Result<_> {
        let guest = room.peer(3)?;
        let (world, figure) = (&guest.game().world, guest.game().figure());
        let figures = guest.host.session.base().library.figures_of(world);
        let skeleton = &figures.rig("mannequin").unwrap().skeleton;
        Ok(figures.pose(world, figure).unwrap().place(skeleton, skeleton.find("head").unwrap()).origin)
    };
    let mut path = vec![head(&room)?];
    assert_eq!(room.peer(3)?.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Lying);
    room.press(1, "r")?;
    let mut up = None;
    let mut phases = Vec::new();
    for tick in 0..60 {
        room.step(1)?;
        path.push(head(&room)?);
        let game = room.peer(3)?.game();
        if game.world.first::<Doll>().is_none() {
            up = up.or(Some(tick));
            phases.push(game.world.get::<Animator>(game.figure()).unwrap().current().unwrap().phase);
        }
    }
    let way = path[0].distance_to(path[60]);
    let steps: Vec<_> = path.windows(2).map(|pair| pair[0].distance_to(pair[1])).collect();
    let largest = steps.iter().copied().fold(0., f64::max);
    eprintln!("up after {up:?} ticks, the head goes {way:.2} m, at most {largest:.2} m in a tick");
    assert!(way > 0.3 && largest < 0.35 * way, "{steps:?}");
    // From the first tick on it walks, as fast as its place goes.
    assert!(phases.len() > 40 && phases[20..].windows(2).all(|pair| pair[0] != pair[1]), "{phases:?}");
    let game = room.peer(3)?.game();
    let speed = game.world.get::<Animator>(game.figure()).unwrap().parameters["speed"].number();
    assert!((speed - 0.6).abs() < 0.03, "{speed}");
    room.check()
}

#[test]
fn a_body_that_sleeps_costs_as_much_as_one_that_stands() -> Result {
    let dir = folder(GRAPH)?;
    let mut room = NetPlay::from_play(Play::<Stage>::in_folder(dir.path(), 7, None)?, 3, Network::default())?;
    let turn = |room: &mut NetPlay<Stage>| -> Result<_> {
        let before = room.stats(3)?;
        room.step(108)?;
        let after = room.stats(3)?;
        Ok((
            after.to_guest.sent - before.to_guest.sent,
            after.to_guest.bytes - before.to_guest.bytes,
            after.reliable_to_guest - before.reliable_to_guest,
        ))
    };
    // The guests hear once what the figure does at the start. The place goes a few times more after it has stopped.
    room.step(240)?;
    let standing = turn(&mut room)?;
    room.press(1, "f")?.step(30)?;
    let falling = turn(&mut room)?;
    assert!(falling.1 > standing.1);
    room.press(1, "s")?.step(240)?;
    assert_eq!(turn(&mut room)?, standing);
    Ok(())
}

/// Every byte that a fall adds to the room, with both ends and the length that a live stream puts before them.
#[test]
fn the_largest_figure_stays_below_two_kilobytes_in_every_second_of_a_fall() -> Result {
    let dir = folder(GRAPH)?;
    for count in [18, MAX_LIMBS] {
        let mut bytes = Vec::new();
        for falls in [false, true] {
            let mut host = Play::<Stage>::in_folder(dir.path(), 7, None)?.still();
            let mut room = Authority::new(&host.host.session)?;
            room.admit(2, Tick(1))?;
            room.outgoing(&host.host.session, 2, true)?;
            let mut ticks = Vec::new();
            for tick in 1..=240 {
                let stage = host.game_mut();
                match tick {
                    2 if falls => stage.fall(9, count),
                    // The shortest fall: a body sleeps after a second without motion at the earliest.
                    62 if falls => stage.lie(),
                    3..62 if falls => stage.set(tick as f32 * 0.02),
                    _ => {}
                }
                host.host.session.tick = Tick(tick);
                room.objects.sync(host.game(), &room.plan, &host.host.session.base().library)?;
                let out = room.outgoing(&host.host.session, 2, false)?;
                let reliable: usize = out.reliable.iter().map(|frame| 4 + frame.len()).sum();
                // The player's own checkpoint gets smaller during a fall. Leave that gain out.
                let owner = |packet: &&Vec<u8>| packet[1] != crate::net::motion::OWNER;
                ticks.push(reliable + out.datagrams.iter().filter(owner).map(Vec::len).sum::<usize>());
            }
            bytes.push(ticks);
        }
        let added: Vec<_> = bytes[1].iter().zip(&bytes[0]).map(|(fall, idle)| fall - idle).collect();
        let worst = added.windows(60).map(|second| second.iter().sum::<usize>()).max().unwrap();
        let sample = added[5];
        eprintln!(
            "{count} limbs: start {} B, moving {sample} B or {} B/s, rest {} B, worst second {worst} B",
            added[1],
            sample * 20,
            added[62],
        );
        assert!(sample > 0 && worst < 2_000);
        assert!(added[63..].iter().all(|&bytes| bytes == 0));
    }
    Ok(())
}

/// Many roots with a figure each. The first of them is that of the guest.
struct Crowd {
    _dir: tempfile::TempDir,
    host: Play<Stage>,
    room: Authority<Stage>,
    ids: Vec<NetId>,
    figures: Vec<Entity>,
}

/// The most ticks between two poses and between two places of each root, or nothing for what never came.
struct Gaps {
    poses: Vec<Option<u64>>,
    places: Vec<Option<u64>>,
    reliable: usize,
    moving: usize,
    /// Bytes of all samples and the most packets of one.
    all: usize,
    packets: usize,
}

impl Crowd {
    /// `sizes` are the bytes that the place of each root takes in a packet, 54 or from 57.
    fn new(sizes: &[u32]) -> Result<Self> {
        let dir = folder(GRAPH)?;
        let mut host = Play::<Stage>::in_folder(dir.path(), 7, None)?.still();
        let mut room = Authority::new(&host.host.session)?;
        // This one waits longest in every sample and must not take the turn of another.
        room.plan.entity::<Quiet>();
        if sizes.iter().any(|&size| size > 54) {
            room.plan.kinds[0].fields.push(Field {
                name: "load",
                format: "load".into(),
                when: When::Sample,
                private: false,
                encode: Box::new(|world, entity, _| Ok(vec![0; world.get::<Load>(entity).map_or(0, |l| l.0 as usize)])),
                decode: Box::new(|_| Ok(Box::new(|_, _, _| Ok(())))),
                target: None,
            });
        }
        let stage = host.game_mut();
        let quiet = stage.world.spawn_unnamed();
        stage.world.insert(quiet, Quiet);
        let (mut roots, mut figures) = (vec![stage.root()], vec![stage.figure()]);
        for _ in 1..sizes.len() {
            let (root, figure) = (stage.world.spawn_unnamed(), stage.world.spawn_unnamed());
            stage.world.with(root, Pawn).with(root, Transform::default()).with(figure, Transform::default());
            stage.world.attach(figure, Some(root))?;
            roots.push(root);
            figures.push(figure);
        }
        for (&root, &size) in roots.iter().zip(sizes) {
            stage.world.insert(root, Load(size.saturating_sub(57)));
        }
        room.admit(2, Tick(1))?;
        room.objects.sync(host.game(), &room.plan, &host.host.session.base().library)?;
        room.outgoing(&host.host.session, 2, true)?;
        let ids = roots.iter().map(|&root| room.objects.id(root).unwrap()).collect();
        Ok(Self { _dir: dir, host, room, ids, figures })
    }

    fn send(&mut self, tick: u64, waiting: usize) -> Result<Outgoing> {
        let session = &mut self.host.host.session;
        session.tick = Tick(tick);
        self.room.objects.sync(&session.state.game, &self.room.plan, &session.state.base.library)?;
        self.room.outgoing_on(session, 2, false, Line::new(waiting, (0, 0)))
    }

    /// What stands goes seldom, so all of them move a little.
    fn walk(&mut self, tick: u64) {
        let world = &mut self.host.game_mut().world;
        for &figure in &self.figures {
            let root = world.parent(figure).unwrap();
            world.get_mut::<Transform>(root).unwrap().position.z = tick as f32 * 0.01;
        }
    }

    fn drop(&mut self, which: usize) {
        self.host.game_mut().drop(self.figures[which], 9, MAX_LIMBS);
    }

    /// These fall for four seconds, and `moves` tells in which ticks.
    fn gaps(
        &mut self,
        falls: std::ops::Range<usize>,
        waiting: usize,
        moves: impl Fn(usize, u64) -> bool,
    ) -> Result<Gaps> {
        let (mut reliable, mut moving, mut all, mut packets) = (0, 0, 0, 0);
        let mut last = [BTreeMap::new(), BTreeMap::new()];
        for tick in 1..=240 {
            for which in falls.clone() {
                if tick == 1 {
                    self.drop(which);
                } else if moves(which, tick) {
                    self.host.game_mut().push(self.figures[which], tick as f32 * 0.02);
                }
            }
            self.walk(tick);
            let out = self.send(tick, waiting)?;
            reliable += out.reliable.iter().map(|frame| 4 + frame.len()).sum::<usize>();
            let samples = || out.datagrams.iter().filter(|packet| packet[1] == crate::net::room::SAMPLE);
            packets = packets.max(samples().count());
            for packet in samples() {
                assert!(packet.len() <= agentengine_net::DATAGRAM);
                all += packet.len();
                let mut bytes = &packet[18..];
                while !bytes.is_empty() {
                    let id = u64::read(&mut bytes)?;
                    let mut fields = get(&mut bytes)?;
                    let mut seen = vec![1];
                    while !fields.is_empty() {
                        let field = u8::read(&mut fields)?;
                        let data = get(&mut fields)?;
                        if field == FIELD {
                            moving += 3 + data.len();
                            seen.push(0);
                        }
                    }
                    for what in seen {
                        let (last, longest) = last[what].entry(id).or_insert((1, 0));
                        (*longest, *last) = ((tick - *last).max(*longest), tick);
                    }
                }
            }
        }
        let [poses, places] = last.map(|seen| {
            let gap = |id: &NetId| seen.get(id).map(|&(last, longest): &(u64, u64)| longest.max(240 - last));
            self.ids.iter().map(gap).collect()
        });
        Ok(Gaps { poses, places, reliable, moving, all, packets })
    }
}

/// Roots that nearly fill eight packets, and the falls of some, the first of them that of the guest. More falls than
/// fit come later. On a link that is behind there is one packet a sample: the own root and its fall are always in it,
/// and the others take turns.
#[test]
fn many_falls_get_coarser_and_neither_a_root_nor_the_own_fall_waits_for_them() -> Result {
    const ROOTS: usize = 140;
    // Falls, bytes that wait, and the most ticks between two poses of another figure and between two places of a root.
    for (falls, waiting, coarse, late) in [
        (0, 0, 0, 3),
        (0, 4000, 0, 27),
        (1, 0, 0, 3),
        (5, 0, 3, 3),
        (10, 0, 3, 3),
        (30, 0, 9, 3),
        (10, 2000, 9, 6),
        (10, 4000, 27, 33),
    ] {
        let Gaps { poses, places, reliable, moving, .. } =
            Crowd::new(&[54; ROOTS])?.gaps(0..falls, waiting, |_, _| true)?;
        assert!(poses.iter().enumerate().all(|(i, gap)| gap.is_some() == (i < falls)), "{poses:?}");
        assert!(places.iter().all(Option::is_some), "{places:?}");
        assert!(poses[0].is_none_or(|gap| gap == 3) && places[0] == Some(3));
        let most = |gaps: &[Option<u64>]| gaps[1..].iter().flatten().max().copied().unwrap_or(0);
        let (pose, place) = (most(&poses), most(&places));
        eprintln!(
            "{falls} falls, {waiting} B wait: {reliable} B to begin, {} B/s, others: a pose every {pose} ticks, a place every {place}",
            moving / 4
        );
        assert!(moving / 4 <= 20 * agentengine_net::DATAGRAM && pose <= coarse && place <= late);
    }
    Ok(())
}

/// A few large roots fill a packet, so those with a pose could take everything that the link has room for.
#[test]
fn large_roots_that_stand_take_turns_with_those_that_fall() -> Result {
    // Bytes of each root, bytes that wait, others that fall and that stand, and the most packets and ticks between two
    // poses and two places.
    for (size, waiting, falls, stand, packets, pose, place) in [
        (54, 4000, 1, 5, 1, 3, 3),
        (320, 4000, 1, 5, 1, 18, 18),
        (320, 4000, 1, 20, 1, 63, 63),
        (460, 4000, 1, 5, 2, 18, 18),
        (430, 0, 12, 5, 9, 9, 18),
    ] {
        let sizes = vec![size; 1 + falls + stand];
        let calm = Crowd::new(&sizes)?.gaps(0..0, waiting, |_, _| true)?;
        let gaps = Crowd::new(&sizes)?.gaps(1..1 + falls, waiting, |_, _| true)?;
        eprintln!(
            "{size} B a root, {waiting} B wait, {falls} fall and {stand} stand: poses {:?}, places {:?}, {} packets, {} B/s; without a fall places {:?}, {} packets, {} B/s",
            gaps.poses,
            gaps.places,
            gaps.packets,
            gaps.all / 4,
            calm.places,
            calm.packets,
            calm.all / 4
        );
        assert_eq!(gaps.places[0], Some(3));
        assert!(gaps.poses[1..=falls].iter().all(|gap| gap.is_some_and(|gap| gap <= pose)), "{size}: {:?}", gaps.poses);
        assert!(gaps.places.iter().all(|gap| gap.is_some_and(|gap| gap <= place)), "{size}: {:?}", gaps.places);
        assert!(gaps.packets <= packets, "{size}: {} packets", gaps.packets);
    }
    Ok(())
}

/// The own root, then those that have waited longest, in whole packets. A root of which samples hold nothing is among
/// them and changes no byte.
#[test]
fn without_a_fall_samples_are_what_they_were_before_there_were_poses() -> Result {
    const BYTES: usize = agentengine_net::DATAGRAM - 18;
    for (own, waiting) in [(54, 0), (54, 2000), (54, 4000), (700, 0), (700, 2000), (700, 4000)] {
        let sizes: Vec<_> = std::iter::once(own).chain((0..60).map(|i| [54, 320, 460, 130][i % 4])).collect();
        let mut crowd = Crowd::new(&sizes)?;
        let mut sampled = vec![0; sizes.len()];
        for tick in (3..=90).step_by(3) {
            crowd.walk(tick);
            let mut order: Vec<_> = (0..sizes.len()).collect();
            order.sort_by_key(|&i| (i > 0, sampled[i], crowd.ids[i]));
            let most = 8_usize.saturating_sub(2 * waiting / agentengine_net::DATAGRAM);
            let (mut wanted, mut packet) = (Vec::new(), Vec::new());
            let world = &crowd.host.game().world;
            for i in order {
                let root = world.parent(crowd.figures[i]).unwrap();
                let mut fields = Vec::new();
                for (index, field) in crowd.room.plan.kinds[0].fields.iter().enumerate() {
                    (index as u8).write(&mut fields)?;
                    put(&mut fields, &(field.encode)(world, root, &BTreeMap::new())?)?;
                }
                if packet.len() + 10 + fields.len() > BYTES {
                    wanted.push(std::mem::take(&mut packet));
                    if wanted.len() >= 8 || i > 0 && wanted.len() >= most {
                        break;
                    }
                }
                crowd.ids[i].write(&mut packet)?;
                put(&mut packet, &fields)?;
                sampled[i] = tick;
            }
            if !packet.is_empty() {
                wanted.push(packet);
            }
            let sent = crowd.send(tick, waiting)?.datagrams;
            let sent: Vec<_> = sent.iter().filter(|p| p[1] == crate::net::room::SAMPLE).map(|p| &p[18..]).collect();
            assert!(sent == wanted, "own root of {own} B, {waiting} B wait, tick {tick}");
        }
    }
    Ok(())
}

/// Such a body sends a pose reliably and has another one that is new in each sample.
#[test]
fn a_body_that_stops_for_a_tick_takes_no_turn_from_another() -> Result {
    let gaps = Crowd::new(&[54; 3])?.gaps(1..3, 4000, |which, tick| which == 1 || tick % 3 != 2)?;
    assert!(gaps.poses[1..].iter().all(|gap| gap.is_some_and(|gap| gap <= 6)), "{:?}", gaps.poses);
    Ok(())
}

#[test]
fn a_pose_without_room_beside_its_root_passes_the_turn_on() -> Result {
    let gaps = Crowd::new(&[54, 900, 54])?.gaps(1..3, 4000, |_, _| true)?;
    assert!(gaps.poses[1].is_none() && gaps.poses[2].is_some_and(|gap| gap <= 6), "{:?}", gaps.poses);
    assert!(gaps.places.iter().all(|gap| gap.is_some_and(|gap| gap <= 6)), "{:?}", gaps.places);
    Ok(())
}

#[test]
fn more_own_falls_than_fit_leave_one_pose_for_another_player() -> Result {
    let mut crowd = Crowd::new(&[54; 14])?;
    // A player predicts one root only.
    crowd.room.plan.rules.clear();
    let world = &mut crowd.host.game_mut().world;
    for &figure in &crowd.figures[..13] {
        world.insert(world.parent(figure).unwrap(), Owner(2));
    }
    let Gaps { poses, .. } = crowd.gaps(0..14, 0, |_, _| true)?;
    assert!(poses[13] == Some(3) && poses.iter().all(|gap| gap.is_some_and(|gap| gap <= 6)), "{poses:?}");
    Ok(())
}

#[test]
fn a_passenger_who_goes_limp_does_not_stop_the_driver() -> Result {
    let mut crowd = Crowd::new(&[54; 2])?;
    let world = &mut crowd.host.game_mut().world;
    let [driver, passenger] = [0, 1].map(|i| world.parent(crowd.figures[i]).unwrap());
    world.attach(passenger, Some(driver))?;
    let mut motor = |tick| -> Result<_> {
        let out = crowd.send(tick, 0)?;
        let checkpoint = out.datagrams.iter().find(|packet| packet[1] == crate::net::motion::OWNER).unwrap().len();
        match tick {
            3 => crowd.drop(1),
            6 => crowd.drop(0),
            _ => {}
        }
        Ok(checkpoint)
    };
    let (stands, carries, falls) = (motor(3)?, motor(6)?, motor(9)?);
    assert_eq!(carries, stands);
    assert!(falls < stands);
    Ok(())
}

#[test]
fn delayed_samples_cannot_move_a_replacement_with_the_same_index() -> Result {
    let dir = folder(GRAPH)?;
    let mut room = NetPlay::from_play(Play::<Stage>::in_folder(dir.path(), 7, None)?, 2, Network::default())?;
    room.press(1, "f")?.step(12)?;
    let old = room.peer(2)?.game().root();
    let late = Conditions { delay_ms: 200, duplicate: 1., ..Default::default() };
    room.link(2, Conditions::default(), late)?.step(6)?;
    room.link(2, Conditions::default(), Conditions::default())?.press(1, "d")?.step(15)?;
    let guest = room.peer(2)?.game();
    assert_eq!(guest.root().index(), old.index());
    assert_ne!(guest.root(), old);
    assert!(guest.world.first::<Doll>().is_none());
    assert!(room.stats(2)?.obsolete_snapshots > 0);
    room.check()
}

/// Together they fill more than one frame, and somebody comes in after all of them have fallen.
#[test]
fn a_guest_who_joins_sees_every_one_of_250_lying_bodies() -> Result {
    const BODIES: usize = 250;
    let mut crowd = Crowd::new(&[54; 1 + BODIES])?;
    let dir = crowd._dir.path();
    let mut guest = Play::<Stage>::in_folder(dir, 7, None)?.still();
    let local = guest.game().root();
    guest.game_mut().world.despawn(local);
    let mut client = Client::new(3);
    for which in 1..=BODIES {
        crowd.drop(which);
        let world = &mut crowd.host.game_mut().world;
        world.get_mut::<Doll>(crowd.figures[which]).unwrap().phase = DollPhase::Lying;
    }
    crowd.send(1, 0)?;
    crowd.room.admit(3, Tick(2))?;
    for tick in 1..=30 {
        let session = &mut crowd.host.host.session;
        session.tick = Tick(tick);
        crowd.room.objects.sync(&session.state.game, &crowd.room.plan, &session.state.base.library)?;
        for bytes in crowd.room.outgoing(session, 3, tick == 1)?.reliable {
            client.control(&mut guest.host.session, &crowd.room.plan, &bytes)?;
        }
    }
    assert_eq!(client.replica.down.len(), BODIES);
    // And the roots of the player who was here before and of the thing without a place.
    assert_eq!(client.replica.local.len(), BODIES + 2);
    Ok(())
}

/// One guest whose stream, samples and clock a test moves apart.
struct Pair {
    _dir: tempfile::TempDir,
    host: Stage,
    plan: Plan<Stage>,
    objects: Objects,
    view: Projection,
    guest: Play<Stage>,
    replica: Replica,
    display: Presentation,
}

impl Pair {
    fn new() -> Result<Self> {
        let dir = folder(GRAPH)?;
        let source = Play::<Stage>::in_folder(dir.path(), 5, None)?;
        let mut guest = Play::<Stage>::in_folder(dir.path(), 5, None)?.still();
        let local = guest.game().root();
        guest.game_mut().world.despawn(local);
        guest.host.session.smooth = true;
        let host = source.game().clone();
        let mut replica = Replica::default();
        replica.verify = Some(2);
        let mut pair = Self {
            _dir: dir,
            host,
            plan: Plan::of()?,
            objects: Objects::default(),
            view: Projection::default(),
            guest,
            replica,
            display: Presentation::default(),
        };
        pair.fall();
        Ok(pair)
    }

    fn fall(&mut self) {
        let figures = self.guest.host.session.base().library.figures_of(&self.host.world);
        let plan = figures.doll_plan("mannequin", "move").unwrap();
        self.host.fall(plan.id, plan.limbs.len());
    }

    fn control(&mut self, tick: u64, cuts: &[Entity]) -> Result {
        self.objects.sync(&self.host, &self.plan, &self.guest.host.session.base().library)?;
        self.guest.host.session.places.keep(Some(&self.guest.host.session.state.game.world));
        self.replica.cuts.clear();
        if let Some(bytes) =
            self.view.changes(&self.objects, &self.host, &self.plan, 2, cuts, (Tick(tick), Space::WHOLE))?
        {
            let session = &mut self.guest.host.session;
            self.replica.changes(session, &self.plan, 2, self.view.revision, Tick(tick), &bytes)?;
            for &e in &self.replica.cuts {
                self.display.forget(e);
            }
        }
        Ok(())
    }

    /// A tick in which nothing has space.
    fn starve(&mut self) -> Result<crate::net::crowd::Load> {
        self.objects.sync(&self.host, &self.plan, &self.guest.host.session.base().library)?;
        let space = Space { all: 0, alone: 0, late: 0 };
        assert!(self.view.changes(&self.objects, &self.host, &self.plan, 2, &[], (Tick(0), space))?.is_none());
        Ok(self.view.load)
    }

    fn send(&mut self, tick: u64, cuts: &[Entity]) -> Result {
        self.control(tick, cuts)?;
        if tick.is_multiple_of(3) {
            for bytes in self.view.samples(&self.objects, &self.host, &self.plan, 2, Tick(tick), (0, usize::MAX))? {
                let world = &mut self.guest.host.session.state.game.world;
                assert!(self.replica.sample(world, &self.plan, (Tick(tick), false), &bytes)?);
            }
        }
        Ok(())
    }

    fn show(&mut self, at: u64) {
        let session = &mut self.guest.host.session;
        self.display.show(session, &self.plan, &mut self.replica, (None, None), Tick(at + 6), 0);
        session.presented(Tick(at + 6));
    }

    fn world(&mut self) -> &mut World {
        &mut self.guest.host.session.state.game.world
    }
    fn hips(&self) -> Option<f32> {
        Some(self.guest.game().world.first::<Doll>()?.1.hips.x)
    }
}

#[test]
fn a_fall_that_finds_no_space_waits_and_is_forgotten_when_it_is_over() -> Result {
    let mut pair = Pair::new()?;
    pair.host.stand();
    pair.send(1, &[])?;
    pair.fall();
    pair.starve()?;
    assert_eq!((pair.starve()?.late, pair.view.load.since), (1, 2));
    pair.host.stand();
    assert_eq!(pair.starve()?.late, 0);
    // The next one has not waited yet.
    pair.fall();
    assert_eq!((pair.starve()?.late, pair.view.load.since), (1, 1));
    // The guest knows this one. The poses of another body say nothing about it.
    pair.control(3, &[])?;
    let id = pair.objects.id(pair.host.root()).unwrap();
    assert!(!pair.view.is_behind_a_cut(id));
    pair.host.stand();
    pair.starve()?;
    pair.fall();
    assert_eq!(pair.starve()?.late, 1);
    assert!(pair.view.is_behind_a_cut(id));
    assert!(pair.view.samples(&pair.objects, &pair.host, &pair.plan, 2, Tick(6), (0, usize::MAX))?.is_empty());
    pair.control(7, &[])?;
    assert!(!pair.view.is_behind_a_cut(id) && pair.replica.down.len() == 1);
    Ok(())
}

/// Without its fall this root would just fit into a frame.
#[test]
fn a_root_that_is_too_large_only_with_its_fall_is_named() -> Result {
    use agentengine_net::stream::FRAME;
    let mut pair = Pair::new()?;
    pair.plan.kinds[0].fields.push(Field {
        name: "load",
        format: "load".into(),
        when: When::Change,
        private: false,
        encode: Box::new(|_, _, _| Ok(vec![0; FRAME - 200])),
        decode: Box::new(|_| Ok(Box::new(|_, _, _| Ok(())))),
        target: None,
    });
    assert_eq!(pair.starve()?.large, Some(0));
    pair.host.stand();
    assert_eq!(pair.starve()?.large, None);
    Ok(())
}

#[test]
fn losing_the_figure_on_the_host_ends_the_fall_for_everybody() -> Result {
    for despawn in [false, true] {
        let mut pair = Pair::new()?;
        pair.send(1, &[])?;
        pair.show(1);
        assert!(pair.hips().is_some());
        let actor = pair.host.figure();
        if despawn {
            pair.host.world.despawn(actor);
        } else {
            pair.host.world.remove::<Animator>(actor);
            pair.host.world.remove::<Doll>(actor);
        }
        pair.send(2, &[])?;
        pair.show(2 + FADE);
        assert!(pair.hips().is_none() && pair.replica.down.is_empty());
        // Somebody who joins then gets an ordinary baseline.
        (pair.view, pair.replica) = Default::default();
        pair.send(4, &[])?;
        pair.show(4);
        assert_eq!(pair.replica.local.len(), 1);
        assert!(pair.hips().is_none());
    }
    Ok(())
}

#[test]
fn a_guest_without_the_part_or_its_animator_says_so_once_and_stays_in_the_room() -> Result {
    for (lost, told) in [("part", "no such part"), ("animator", "no animator"), ("graph", "other limbs")] {
        let mut pair = Pair::new()?;
        pair.host.stand();
        pair.send(1, &[])?;
        let copy = pair.guest.game().figure();
        match lost {
            "part" => drop(pair.world().despawn(copy)),
            "animator" => drop(pair.world().remove::<Animator>(copy)),
            _ => pair.world().get_mut::<Animator>(copy).unwrap().graph = String::new(),
        }
        pair.fall();
        for tick in 2..=12 {
            pair.host.set(tick as f32);
            pair.send(tick, &[])?;
            pair.show(tick);
        }
        pair.host.lie();
        pair.send(13, &[])?;
        pair.send(14, &[])?;
        pair.show(14);
        assert!(pair.hips().is_none());
        let log = pair.guest.host.session.log(Tick(0));
        let count = log.iter().filter(|(_, event)| event.to_string().contains(told)).count();
        assert_eq!(count, 1, "{lost}: {log:?}");
        pair.host.stand();
        pair.send(15, &[])?;
        pair.show(15);
        assert!(pair.replica.down.is_empty());
    }
    Ok(())
}

/// A name can have any length. A guest does not find such a part, and says so as for any other one.
#[test]
fn a_part_with_a_very_long_name_fits_into_a_message() -> Result {
    let one = World::new().spawn_unnamed();
    let fall = Fall { part: "\u{e9}".repeat(40_000), plan: 1, anchors: Vec::new() };
    let pose = Pose { lying: false, hips: Vec3::ZERO, turns: vec![[0., 0., 0., 1.]], place: None };
    let body = Body { limbs: (one, one), fall, pose, moves: 0, still: false };
    let (bytes, ..) = body.reliable(None, true, &[])?.expect("a fall begins");
    let mut track = Track::default();
    assert!(track.reliable(Tick(1), &bytes, true)?);
    assert_eq!(track.last().unwrap().0.part, "\u{e9}".repeat(NAME / 2));
    Ok(())
}

#[test]
fn a_fallen_part_moves_neither_its_root_nor_what_stands_beside_it() -> Result {
    let mut pair = Pair::new()?;
    pair.send(1, &[])?;
    pair.show(1);
    let (root, copy) = (pair.guest.game().root(), pair.guest.game().figure());
    let other = pair.world().children(root).iter().copied().find(|&e| e != copy).unwrap();
    let before = pair.world().global(other);
    pair.host.set(3.);
    pair.send(3, &[])?;
    pair.show(3);
    assert_eq!(pair.world().global(other), before);
    assert_eq!(pair.world().global(root).origin, Vec3::ZERO);
    assert!((pair.world().global(copy).origin.x - 3.).abs() < 1e-5);
    pair.host.lie();
    pair.host.set(4.);
    pair.send(4, &[])?;
    pair.send(5, &[])?;
    pair.show(5);
    assert_eq!(pair.world().global(copy).origin.x, 4.);
    // Its root still goes where the game puts it, also while the body sleeps.
    let turned = Transform::at(Vec3::BACK).turned(Vec3::UP, 40.).scaled(Vec3::new(1., 1.2, 1.));
    let moved = pair.host.root();
    pair.host.world.insert(moved, turned);
    pair.send(6, &[])?;
    pair.show(6);
    assert_eq!(pair.world().get::<Transform>(root), Some(&turned));
    Ok(())
}

/// The line goes with the fields of the root and the fall beside them, also when both change in one tick.
#[test]
fn a_figure_that_speaks_while_it_falls_sends_both() -> Result {
    use crate::speak::{Spoken, SpokenLine};
    let mut pair = Pair::new()?;
    pair.plan.kinds[0].speech();
    pair.host.stand();
    pair.send(1, &[])?;
    pair.fall();
    // It cries as it falls, once more in the air, and when it lies.
    for tick in 2..=8 {
        let figure = pair.host.figure();
        if [2, 4, 7].contains(&tick) {
            let last = Spoken { line: format!("cry {tick}"), began: tick, until: tick + 60 };
            pair.host.world.insert(figure, SpokenLine { last, before: None });
        }
        match tick {
            3..=6 => pair.host.set(tick as f32),
            7 => pair.host.lie(),
            _ => {}
        }
        pair.send(tick, &[])?;
        pair.show(tick);
        let guest = &pair.guest.game().world;
        assert_eq!(guest.get::<SpokenLine>(pair.guest.game().root()), pair.host.world.get::<SpokenLine>(figure));
        assert!(pair.hips().is_some(), "tick {tick}");
    }
    let doll = pair.guest.game().world.first::<Doll>().unwrap().1;
    assert!(doll.phase == DollPhase::Lying && doll.hips.x == 6.);
    Ok(())
}

/// The limbs have places in the world, so the pose must begin at the root that the picture shows and not at the last
/// one that has arrived.
#[test]
fn the_pose_begins_at_the_root_of_the_same_tick() -> Result {
    let mut pair = Pair::new()?;
    let root = pair.host.root();
    for tick in 1..=9 {
        pair.host.world.insert(root, Transform::at(Vec3::BACK * tick as f64));
        pair.send(tick, &[])?;
        pair.show(tick.saturating_sub(3));
    }
    let copy = pair.guest.game().root();
    assert!((pair.world().global(copy).origin.z - 6.).abs() < 1e-5);
    Ok(())
}

#[test]
fn what_a_figure_carries_returns_to_the_clip_when_it_stands_again() -> Result {
    let mut pair = Pair::new()?;
    pair.host.set(3.);
    pair.send(1, &[])?;
    let copy = pair.guest.game().figure();
    let item = pair.world().spawn("item");
    agentengine_animation::attach_to_bone(pair.world(), item, copy, "hips")?;
    pair.show(1);
    assert!(pair.world().global(item).origin.distance_to(Vec3::new(3., 0.25, 0.)) < 1e-3);
    pair.host.stand();
    pair.send(2, &[])?;
    pair.show(2 + FADE);
    let library = pair.guest.host.session.base().library.clone();
    let hand = library.figures().bone(pair.world(), copy, "hips").unwrap().origin;
    assert!(hand.y > 0.5);
    assert!(pair.world().global(item).origin.distance_to(hand) < 1e-3);
    Ok(())
}

#[test]
fn the_picture_reaches_the_rest_in_its_own_time_and_a_cut_at_once() -> Result {
    let mut pair = Pair::new()?;
    pair.host.stand();
    pair.send(1, &[])?;
    pair.show(1);
    pair.fall();
    let mut seen = Vec::new();
    // The packets run three ticks ahead of the picture.
    for tick in 2..=12 {
        match tick {
            2..=8 => pair.host.set(tick as f32),
            9 => pair.host.lie(),
            _ => {}
        }
        pair.send(tick, &[])?;
        pair.show(tick.saturating_sub(3));
        seen.push(pair.hips());
    }
    let expected = [None, None, None, Some(2.), Some(3.), Some(4.), Some(5.), Some(6.), Some(20. / 3.), Some(22. / 3.)];
    for (tick, (is, wanted)) in seen.iter().zip(expected).enumerate() {
        let near = is.zip(wanted).is_none_or(|(a, b)| (a - b).abs() < 1e-4);
        assert!(near && is.is_some() == wanted.is_some(), "tick {tick}: {seen:?}");
    }
    assert_eq!(seen.last(), Some(&Some(8.)));
    pair.host.set(50.);
    let root = pair.host.root();
    pair.send(13, &[root])?;
    pair.show(10);
    assert_eq!(pair.hips(), Some(50.));
    Ok(())
}

/// The host sends the pose until the figure has got up. Below it the clips go on, here one that the game has begun.
#[test]
fn guests_see_how_the_figure_gets_up_and_then_their_own_clip_without_a_jump() -> Result {
    let mut pair = Pair::new()?;
    pair.host.lie();
    pair.send(1, &[])?;
    pair.send(2, &[])?;
    pair.show(2);
    let library = pair.guest.host.session.base().library.clone();
    let (figure, copy) = (pair.host.figure(), pair.guest.game().figure());
    let stands = Transform::at(Vec3::BACK).turned(Vec3::UP, 150.);
    let doll = pair.host.world.get_mut::<Doll>(figure).unwrap();
    doll.phase = DollPhase::Rising;
    for limb in std::mem::take(&mut doll.limbs) {
        pair.host.world.despawn(limb);
    }
    pair.host.world.insert(figure, stands);
    pair.host.world.get_mut::<Animator>(figure).unwrap().stand_up("rise", 0.);
    let limbs = |world: &World, figure| library.figures_of(world).limbs_shown(world, figure).unwrap();
    for tick in 3..=33 {
        library.figures_of(&pair.host.world).animate_collect(&mut pair.host.world, Tick::DT, tick, &Default::default());
        pair.send(tick, &[])?;
        pair.show(tick);
        if tick % 3 == 0 {
            let (there, here) = (limbs(&pair.host.world, figure), limbs(pair.world(), copy));
            assert!(there[0].position.distance_to(here[0].position) < 1e-4);
            for (there, here) in there.iter().zip(here) {
                let angle = there.rotation.angle_to(here.rotation).to_degrees();
                assert!(angle < 1.6, "tick {tick}: {angle} degrees off");
            }
        }
    }
    pair.host.stand();
    pair.world().get_mut::<Animator>(copy).unwrap().play("rest", 0.);
    let mut before = limbs(pair.world(), copy);
    pair.world().remove::<Doll>(copy);
    pair.world().insert(copy, stands);
    let last = limbs(pair.world(), copy);
    let whole = before.iter().zip(&last).map(|(a, b)| a.rotation.angle_to(b.rotation)).fold(0., f64::max);
    pair.show(33);
    for tick in 34..=34 + FADE {
        pair.send(tick, &[])?;
        pair.show(tick);
        let now = limbs(pair.world(), copy);
        let step = before.iter().zip(&now).map(|(a, b)| a.rotation.angle_to(b.rotation)).fold(0., f64::max);
        assert!(step < whole / 5., "tick {tick}: {step} of {whole}");
        before = now;
    }
    assert!(pair.hips().is_none() && pair.replica.down.is_empty());
    assert_eq!(pair.world().get::<Transform>(copy).unwrap().position, stands.position);
    let rest = before.iter().zip(&last).map(|(a, b)| a.rotation.angle_to(b.rotation)).fold(0., f64::max);
    assert!(rest < whole / 20., "{rest} of {whole}");
    Ok(())
}

#[test]
fn a_guest_keeps_no_more_of_a_fall_than_of_a_path() -> Result {
    let mut pair = Pair::new()?;
    for tick in 1..=300 {
        pair.host.set(tick as f32);
        pair.send(tick, &[])?;
    }
    assert!(pair.replica.down.values().all(|track| track.frames.len() <= 32));
    pair.show(300);
    assert_eq!(pair.hips(), Some(300.));
    Ok(())
}

/// The sample was sent before the fall ended and comes after the guest has heard of the end.
#[test]
fn an_old_sample_still_gives_a_place_but_no_pose() -> Result {
    let mut pair = Pair::new()?;
    pair.send(1, &[])?;
    let root = pair.host.root();
    pair.host.world.insert(root, Transform::at(Vec3::UP));
    pair.host.set(2.);
    pair.control(3, &[])?;
    let sample = pair.view.samples(&pair.objects, &pair.host, &pair.plan, 2, Tick(3), (0, usize::MAX))?.remove(0);
    pair.host.stand();
    pair.control(4, &[])?;
    let read = |pair: &mut Pair, old, bytes: &[u8]| {
        pair.replica.sample(&mut pair.guest.host.session.state.game.world, &pair.plan, (Tick(3), old), bytes)
    };
    let poses = |pair: &Pair| pair.replica.down.values().map(|track| track.frames.len()).sum::<usize>();
    let before = poses(&pair);
    assert!(read(&mut pair, true, &sample)?);
    assert_eq!(poses(&pair), before);
    let (id, copy) = pair.replica.local.iter().map(|(&id, &copy)| (id, copy)).next().unwrap();
    assert_eq!(pair.world().get::<Transform>(copy).unwrap().position, Vec3::UP);
    // One that has gone by now means nothing either. In a sample of this revision it is a mistake.
    pair.replica.local.remove(&id);
    pair.replica.last.remove(&id);
    assert!(!read(&mut pair, true, &sample)? && read(&mut pair, false, &sample).is_err());
    Ok(())
}

#[test]
fn a_broken_packet_changes_nothing() -> Result {
    let mut pair = Pair::new()?;
    pair.send(1, &[])?;
    let state = |pair: &Pair| {
        let Replica { revision, last, down, cuts, .. } = &pair.replica;
        let frames: Vec<_> = down.values().map(|track| track.frames.len()).collect();
        (state_hash(&pair.guest.game().world), *revision, last.clone(), frames, cuts.clone())
    };
    let root = pair.host.root();
    pair.host.world.insert(root, Transform::at(Vec3::UP));
    pair.host.set(2.);
    pair.objects.sync(&pair.host, &pair.plan, &pair.guest.host.session.base().library)?;
    assert!(pair.view.changes(&pair.objects, &pair.host, &pair.plan, 2, &[], (Tick(3), Space::WHOLE))?.is_none());
    let sample = pair.view.samples(&pair.objects, &pair.host, &pair.plan, 2, Tick(3), (0, usize::MAX))?.remove(0);
    let before = state(&pair);
    let read = |pair: &mut Pair, bytes: &[u8]| {
        pair.replica.sample(&mut pair.guest.host.session.state.game.world, &pair.plan, (Tick(3), false), bytes)
    };
    for at in 0..sample.len() {
        assert!(read(&mut pair, &sample[..at]).is_err() && state(&pair) == before, "{at}");
    }
    // The place is whole and only the pose is short.
    let (place, pose) = sample[10..].split_at(44);
    let mut fields = [place, &[FIELD][..]].concat();
    put(&mut fields, &pose[3..pose.len() - 1])?;
    let mut short = sample[..8].to_vec();
    put(&mut short, &fields)?;
    assert!(read(&mut pair, &short).is_err() && state(&pair) == before);
    assert!(read(&mut pair, &sample)? && state(&pair) != before);

    // The same for a reliable message that first puts the root somewhere and then begins a fall.
    pair.host.world.insert(root, Transform::at(Vec3::BACK));
    pair.objects.sync(&pair.host, &pair.plan, &pair.guest.host.session.base().library)?;
    let whole = pair.view.changes(&pair.objects, &pair.host, &pair.plan, 2, &[root], (Tick(4), Space::WHOLE))?.unwrap();
    let before = state(&pair);
    let read = |pair: &mut Pair, bytes: &[u8]| {
        pair.replica.changes(&mut pair.guest.host.session, &pair.plan, 2, pair.view.revision, Tick(4), bytes)
    };
    // The operation, the root, its kind, its owner, the cut and the place come before the fall.
    let begins = 1 + 8 + 1 + 4 + 1 + 2 + 44;
    for at in (0..begins).chain(begins + 1..whole.len()) {
        assert!(read(&mut pair, &whole[..at]).is_err() && state(&pair) == before, "{at}");
    }
    let what = begins + 1 + 8 + 2;
    assert_eq!(whole[what], START);
    for wrong in [END, REST, 9] {
        let mut bad = whole.clone();
        bad[what] = wrong;
        assert!(read(&mut pair, &bad).is_err() && state(&pair) == before, "{wrong}");
    }
    read(&mut pair, &whole)?;
    assert!(state(&pair) != before);

    let body = |pair: &Pair, sent| -> Result<_> {
        let library = &pair.guest.host.session.base().library;
        let bodies = bodies(&pair.host.world, library, BTreeMap::new(), |e| e == pair.host.root());
        Ok(bodies[&pair.host.root()].reliable(sent, false, &[])?.unwrap().0)
    };
    let start = body(&pair, None)?;
    for at in 0..start.len() {
        assert!(Track::default().reliable(Tick(1), &start[..at], false).is_err(), "{at}");
    }
    assert!(Track::default().reliable(Tick(1), &[start.as_slice(), &[0]].concat(), false).is_err());
    assert!(Track::default().reliable(Tick(1), &[REST], false).is_err());
    assert!(Track::default().reliable(Tick(1), &[END, 0], false).is_err());
    let hips = start.len() - pair.host.world.first::<Doll>().unwrap().1.limbs.len() * 4 - 25;
    let mut bad = start.clone();
    bad[hips..hips + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(Track::default().reliable(Tick(1), &bad, false).is_err());
    let mut track = Track::default();
    assert!(track.reliable(Tick(1), &start, false)?);
    assert!(track.reliable(Tick(4), &[END, 0], false)?);
    Ok(())
}

/// A picture between two ticks blends the bones, the figure and its root by themselves on both computers.
#[test]
fn a_picture_between_two_ticks_shows_the_same_limbs_on_a_root_that_moves_turns_and_is_scaled() -> Result {
    use crate::places::Places;
    use agentengine_animation::Poses;
    let mut pair = Pair::new()?;
    let library = pair.guest.host.session.base().library.clone();
    let plan = library.figures_of(&pair.host.world).doll_plan("mannequin", "move").unwrap().clone();
    let limbs = |world: &World, places: &Places, poses: &Poses, figure, weight| -> Vec<(Vec3, Quat)> {
        let whole = places.global(world, figure, weight);
        let skeleton = library.figures_of(world).rig("mannequin").unwrap().skeleton.clone();
        let bones = poses.pose(figure, weight).unwrap().places(&skeleton);
        let place = |limb: &agentengine_animation::LimbPlan| whole * bones[limb.bone];
        plan.limbs.iter().map(place).map(|t| (t.origin, t.basis.get_rotation_quaternion())).collect()
    };
    let (root, figure) = (pair.host.root(), pair.host.figure());
    let falling = pair.host.world.get::<Doll>(figure).unwrap().limbs.clone();
    let (mut places, mut poses, mut there) = (Places::default(), Poses::new(), BTreeMap::new());
    let mut worst = [(0.0_f64, 0.0_f64); 2];
    for tick in 1..=30_u64 {
        let world = &mut pair.host.world;
        places.keep(Some(world));
        let at = tick as f64;
        let moved =
            Transform::at(Vec3::BACK * (0.05 * at)).turned(Vec3::UP, (3. * at) as f32).scaled(Vec3::new(1., 1.2, 1.));
        world.insert(root, moved);
        let mut hung: Vec<Transform> = Vec::new();
        for (i, (&limb, part)) in falling.iter().zip(&plan.limbs).enumerate() {
            let turn = Quat::from_axis_angle(Vec3::BACK, 0.05 * at + 0.2 * i as f64);
            let place = part.parent.map_or(Vec3::new((0.04 * at) as f32, 0.9, 0.), |up| {
                let up = hung[usize::from(up)];
                up.position + up.rotation * anchor(world, limb)
            });
            hung.push(Transform { rotation: turn, ..Transform::at(place) });
            world.insert(limb, hung[i]);
        }
        let hips = hung[0].position;
        let below = world.global(root).affine_inverse() * Vec3::new(hips.x, 0., hips.z);
        world.insert(figure, Transform::at(below));
        poses.update_at(world, &library.figures_of(world), tick);
        there.insert(tick, [0.5, 1.].map(|weight| limbs(world, &places, &poses, figure, weight)));
        pair.send(tick, &[])?;
        let Some(shown) = tick.checked_sub(3).filter(|&shown| shown > 0) else { continue };
        pair.show(shown);
        // The first one has nothing before it.
        for ((worst, weight), there) in worst.iter_mut().zip([0.5, 1.]).zip(&there[&shown]).filter(|_| shown > 1) {
            let session = &pair.guest.host.session;
            let here =
                limbs(&pair.guest.game().world, &session.places, &session.poses, pair.guest.game().figure(), weight);
            for (here, there) in here.iter().zip(there) {
                worst.0 = worst.0.max(here.1.angle_to(there.1).to_degrees());
                worst.1 = worst.1.max(here.0.distance_to(there.0));
            }
        }
    }
    eprintln!("between two ticks and at one: {worst:?} degrees and metres");
    let [between, at] = worst;
    assert!(at.0 < 1.6 && between.0 < at.0 + 0.2 && between.1 < at.1 + 0.005, "{worst:?}");
    Ok(())
}

#[cfg(feature = "remote")]
#[test]
fn net_test_with_five_percent_loss_replays_the_guest_and_the_host() -> Result {
    use crate::net::trial::trial;
    use serde_json::json;
    let dir = folder(GRAPH)?;
    let trace = dir.path().join("fall.net");
    let request = json!({"test":{
        "setup":{"seed":31,"players":2,"link":{"up":50,"down":50,"jitter":15,"loss":0.05,"duplicate":0.}},
        "trace":{"peer":2,"file":trace},
        "steps":[
            {"do":"press","peer":1,"key":"f"}, {"do":"step","count":120},
            {"do":"back","count":15}, {"do":"step","count":15},
            {"do":"press","peer":1,"key":"s"}, {"do":"step","count":30},
            {"do":"join"}, {"do":"stats","peer":2}, {"do":"check"}
        ]
    }});
    let answer = trial::<Stage>(dir.path(), &request.to_string())?;
    assert!(answer["results"][1]["stats"]["to_guest"]["lost"].as_u64().unwrap() > 0, "{answer}");
    let replay = trial::<Stage>(dir.path(), &json!({"replay":trace}).to_string())?;
    assert_eq!(replay["verified"], 150);
    Ok(())
}

/// The solver of the host, a predicted character that carries its figure as a part, and no line for the network.
#[cfg(feature = "physics")]
#[test]
fn a_real_fall_lies_in_the_same_place_for_everybody_who_joins_and_rejoins() -> Result {
    use crate::physics::{Body as Solid, Character, Collider, Physics};
    use agentengine_animation::Blow;

    #[derive(Clone, Reflect)]
    struct Fall {
        world: World,
        physics: Physics,
    }

    fn floor(world: &mut World) {
        let floor = world.spawn("floor");
        world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(20., 1., 20.)));
    }
    fn drive(character: &mut Character, input: &u8, _: Tick) {
        character.walk = if *input == 1 { Vec3::RIGHT } else { Vec3::ZERO };
    }

    impl Game for Fall {
        const NAME: &str = "fall";
        type Command = (PeerId, u8);
        fn types(types: &mut Types) {
            types.add::<Pawn>().add::<Owner>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            floor(&mut world);
            let root = start.spawn(&mut world, "pawn", "first", Vec3::UP * 0.05)?;
            world
                .with(root, Pawn)
                .with(root, Owner(2))
                .with(root, Character::default())
                .with(root, Collider { offset: Vec3::UP * 0.9, ..Collider::capsule(0.3, 1.8) });
            let mut physics = Physics::new();
            physics.sync(&mut world);
            Ok(Self { world, physics })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<Self::Command>) {
            let root = self.world.first::<Pawn>().unwrap().0;
            let figure = self.world.find("first.figure").unwrap();
            for &(peer, key) in step.commands {
                let owner = self.world.get::<Owner>(root).copied();
                match key {
                    2 if owner.is_none() && peer > 1 => drop(self.world.insert(root, Owner(peer))),
                    3 if owner == Some(Owner(peer)) => drop(self.world.remove::<Owner>(root)),
                    4 if peer == 1 => drop(self.world.remove::<Animator>(figure)),
                    5 if peer == 1 => step.rise(&mut self.world, figure),
                    0 | 1 if owner == Some(Owner(peer)) => {
                        drive(self.world.get_mut::<Character>(root).unwrap(), &key, step.tick);
                    }
                    _ => {}
                }
            }
            if step.tick.0 == 40 {
                step.limp(&mut self.world, figure, Blow { way: Vec3::LEFT * 24., at: Vec3::UP * 1.3 });
            }
            step.physics(&mut self.world, &mut self.physics);
        }
    }

    impl Multiplayer for Fall {
        type Input = u8;
        type View = ();
        fn network(plan: &mut Plan<Self>) {
            plan.prefab::<Pawn>("pawn").sample::<Transform>();
            plan.character::<Pawn>(|game| &game.physics, drive);
        }
        fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
            let mut world = start.world();
            world.spawn("something of its own");
            floor(&mut world);
            Ok(Self { world, physics: Physics::new() })
        }
        fn input(&self, _: PeerId, controls: &Controls) -> u8 {
            match () {
                () if controls.pressed("r") => 4,
                () if controls.pressed("t") => 5,
                () => u8::from(controls.held("right")),
            }
        }
        fn command(peer: PeerId, input: u8) -> Self::Command {
            (peer, input)
        }
        fn joined(peer: PeerId) -> Option<Self::Command> {
            Some((peer, 2))
        }
        fn left(peer: PeerId) -> Option<Self::Command> {
            Some((peer, 3))
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
    }

    let dir = folder(GRAPH)?;
    let noisy = Conditions { delay_ms: 50, jitter_ms: 15, loss: 0.05, ..Default::default() };
    let link = Network { to_host: noisy, to_guest: noisy, lead: None };
    let mut room = NetPlay::from_play(Play::<Fall>::in_folder(dir.path(), 5, None)?, 2, link)?;
    let same = |room: &NetPlay<Fall>, peers: &[PeerId]| -> Result {
        for &peer in peers {
            let guest = room.peer(peer)?;
            assert!(guest.game().world.first::<Solid>().is_none());
            assert_eq!(guest.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Lying);
            let (angle, far) = apart(&room.peer(1)?.game().world, guest);
            eprintln!("player {peer}: {angle} degrees and {far} m apart");
            assert!(angle < 1. && far < 0.02, "player {peer}: {angle} degrees and {far} m apart");
        }
        Ok(())
    };
    room.hold(2, "right")?.step(38)?;
    assert!(room.peer(2)?.game().world.first::<Character>().is_some());
    room.until(1, 420, |g| g.world.first::<Doll>().is_some_and(|(_, d)| d.phase == DollPhase::Lying))?;
    room.step(30)?;
    assert!(room.peer(2)?.game().world.first::<Character>().is_none());
    assert_eq!(room.stats(2)?.prediction.predicted, None);
    assert!(room.stats(2)?.to_guest.dropped > 0);
    let late = room.join(link)?;
    same(&room, &[2, late])?;
    room.leave(late)?;
    let back = room.join(link)?;
    same(&room, &[back])?;
    room.step(20)?;
    // Its player leaves and returns as another one while the body lies there.
    room.leave(2)?;
    let owner = room.join(link)?;
    room.step(20)?;
    same(&room, &[back, owner])?;
    let world = &room.peer(owner)?.game().world;
    assert_eq!(world.first::<Owner>().unwrap().1.0, owner);
    assert!(world.first::<Character>().is_none() && room.stats(owner)?.prediction.predicted.is_none());
    // Without its animator the physics of the host ends the fall, and the player walks again.
    room.press(1, "r")?.hold(owner, "right")?.step(40)?;
    let world = &room.peer(owner)?.game().world;
    assert!(world.first::<Doll>().is_none());
    assert!(world.first::<Character>().is_some_and(|(_, character)| character.walk.x > 0.));
    room.check()?;

    // Every guest sees it get up as it does on the host, and then walk on.
    let even = Conditions { delay_ms: 50, ..Default::default() };
    let link = Network { to_host: even, to_guest: even, lead: None };
    let able = folder(
        "clips_from = 'animations/extras.glb'\nstart = 'ground'\n[doll]\n[parameters]\nspeed = 0.0\n[states.ground]\n\
        blend = 'speed'\nclips = { idle = 0, walk = 1.4 }\npace = 'speed'",
    )?;
    // A clip of the mannequin under a name of the same length.
    let mut clips = agentengine_animation::MANNEQUIN.to_vec();
    let at = clips.windows(6).position(|w| w == br#""wave""#).unwrap();
    clips[at + 1..at + 5].copy_from_slice(b"rise");
    std::fs::write(able.path().join("assets/animations/extras.glb"), clips)?;
    let mut room = NetPlay::from_play(Play::<Fall>::in_folder(able.path(), 5, None)?, 3, link)?;
    room.until(1, 420, |g| g.world.first::<Doll>().is_some_and(|(_, d)| d.phase == DollPhase::Lying))?;
    room.step(30)?.hold(2, "right")?.press(1, "t")?;
    let limbs = |play: &Play<Fall>| {
        let world = &play.game().world;
        let figure = world.first::<Animator>().unwrap().0;
        play.host.session.base().library.figures_of(world).limbs_shown(world, figure).unwrap()
    };
    let (mut poses, mut worst, mut same) = (BTreeMap::new(), 0.0_f64, 0);
    let (mut seen, mut walk) = (Vec::new(), Vec::new());
    for _ in 0..300 {
        room.step(1)?;
        let guest = room.peer(3)?;
        let world = &guest.game().world;
        seen.push(limbs(guest));
        if world.first::<Doll>().is_none() {
            let animator = world.first::<Animator>().unwrap().1;
            let clip = animator.current().unwrap();
            walk.push((clip.state.clone(), clip.phase, animator.parameters["speed"].number()));
        }
        let host = room.peer(1)?;
        if host.game().world.first::<Doll>().is_some_and(|(_, doll)| doll.phase == DollPhase::Rising) {
            poses.insert(host.host.session.tick.0, limbs(host));
        }
        let shown = room.stats(3)?.remote_tick.0;
        let Some(there) = poses.get(&shown).filter(|_| shown.is_multiple_of(3)) else { continue };
        for (there, here) in there.iter().zip(limbs(room.peer(3)?)) {
            worst = worst.max(there.rotation.angle_to(here.rotation).to_degrees());
        }
        same += 1;
    }
    eprintln!("rising: {} ticks on the host, {same} poses compared, {worst} degrees apart", poses.len());
    assert!(same > 5 && worst < 1.6);
    let turns = |from: usize, to: usize| {
        let pairs = seen[from].iter().zip(&seen[to]);
        pairs.map(|(a, b)| a.rotation.angle_to(b.rotation).to_degrees()).fold(0., f64::max)
    };
    // The limbs go on as fast as they got up, and from the first tick on it walks as its place does.
    let up = seen.len() - walk.len();
    let (whole, steps) = (turns(up - 10, up), (up - 10..up + 6).map(|at| turns(at - 1, at)));
    let largest = steps.fold(0., f64::max);
    eprintln!("into the walk: {whole} degrees in ten ticks, at most {largest} in one, then {} ticks", walk.len());
    // By how it fell it is 6, 7.4 or 9 in one tick. A jump would be all of them at once.
    assert!(whole > 15. && largest < 10., "{whole} {largest}");
    assert!(walk.len() > 30 && walk.iter().all(|(state, _, speed)| state == "ground" && (speed - 1.).abs() < 0.03));
    assert!(walk.windows(2).all(|pair| pair[0].1 != pair[1].1), "{walk:?}");
    assert!([1, 2, 3].iter().all(|&peer| room.peer(peer).unwrap().game().world.first::<Doll>().is_none()));
    room.check()?;

    // The solver keeps the body in motion until it lies, so the pose at rest is sent once.
    let mut host = Play::<Fall>::in_folder(dir.path(), 5, None)?.still();
    let mut room = Authority::new(&host.host.session)?;
    room.admit(2, Tick(1))?;
    room.outgoing(&host.host.session, 2, true)?;
    let mut rests = Vec::new();
    for tick in 1..=500 {
        room.step(&mut host.host)?;
        for frame in room.outgoing(&host.host.session, 2, false)?.reliable {
            // After the kind, the tick and the revision comes the only operation, and after its root the message.
            if frame[0] == crate::net::messages::CHANGES && frame.len() > 28 && frame[17] == 3 && frame[28] == REST {
                rests.push(tick);
            }
        }
    }
    assert_eq!(host.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Lying);
    eprintln!("the pose at rest was sent in ticks {rests:?}");
    assert_eq!(rests.len(), 1, "{rests:?}");
    Ok(())
}
