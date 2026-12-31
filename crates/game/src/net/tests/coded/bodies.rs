//! Bodies that code of the host's mod brings into play, up to the limit and beyond it, with prefabs of its own.
use super::*;
use crate::physics::{BodyKind, Joint, Shape};

/// All that mods may have in play here.
const MOST: usize = 8;
const BOXES: usize = 12;

/// It says of which tick the state is.
#[derive(Clone, Default, Reflect, Component)]
struct Bell;
#[derive(Clone, Default, Reflect, Component)]
struct Crate;
message! {
    #[derive(Clone, Copy, Default, Reflect, Component)]
    #[reflect(default)]
    struct Mark { tick: u64 }
}

#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    physics: Physics,
    /// The game takes away one of those without a name now and then.
    takes: bool,
}
impl Game for Yard {
    const NAME: &str = "grove";
    type Command = ();
    fn settings(settings: &mut crate::Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            does: &[
                "write:world/*/transform/**",
                "write:world/*/body/**",
                "write:world/*/joint/**",
                "write:world/*/crate/**",
                "spawn:*",
                "remove:*",
            ],
            bodies: MOST,
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        types.add::<Bell>().add::<Crate>().add::<Mark>().add::<Owner>();
    }
    /// A hook and a row of boxes that float, each a body.
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let bell = world.spawn("bell");
        world.with(bell, Bell).with(bell, Mark::default());
        let boxes = (0..BOXES).map(|at| (format!("box-{at}"), vec3(at as f64 * 3., 0., 0.)));
        for (name, at) in boxes.chain([("hook".to_owned(), vec3(0., 0., 20.))]) {
            let one = world.spawn(&name);
            world.with(one, Crate).with(one, Transform::at(at));
            world.insert(one, Body { gravity_scale: 0., damping: 5., ..Body::dynamic() });
        }
        Ok(Self { world, physics: Physics::new(), takes: false })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<()>) {
        if self.takes && step.tick.0.is_multiple_of(10) {
            let one = self.world.all::<Crate>().map(|(e, _)| e).find(|&e| self.world.label(e).starts_with('#'));
            if let Some(one) = one {
                self.world.despawn(one);
            }
        }
        step.physics(&mut self.world, &mut self.physics);
        let bell = self.world.find("bell").unwrap();
        self.world.get_mut::<Mark>(bell).unwrap().tick = step.tick.0;
    }
}
impl Multiplayer for Yard {
    type Input = ();
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Bell>().on_change::<Mark>();
        plan.prefab::<Crate>("crate")
            .reference::<Joint>(|joint| joint.to, |to| Joint { to, ..Joint::default() })
            .sample::<Transform>();
    }
    fn input(&self, _: PeerId, _: &Controls) {}
    fn command(_: PeerId, _: ()) {}
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world(), physics: Physics::new(), takes: false })
    }
}

/// The folder of the game with a mod that has this code and two prefabs.
fn yard(wasm: &[u8]) -> Result<TempDir> {
    let root = folder(wasm)?;
    let [game, own] = ["assets/prefabs", "mods/swarm/prefabs"].map(|path| root.path().join(path));
    fs::create_dir_all(&own)?;
    let manifest = "name = 'swarm'\nversion = '1.0.0'\ngame = 'grove'\n[code]\nfile = 'mod.wasm'\nreads = ['#bodies']\n\
        does = ['write:world/*/transform/**', 'write:world/*/body/**', 'write:world/*/joint/**', \
        'write:world/*/crate/**', 'spawn:*', 'remove:swarm:*']";
    fs::write(root.path().join("mods/swarm/mod.toml"), manifest)?;
    fs::remove_file(game.join("fly.toml"))?;
    let still = "spawned = true\ncrate = {}\ntransform = {}\nbody.kind = 'fixed'\ncollider.shape.box.size";
    fs::write(game.join("crate.toml"), format!("{still} = [2, 2, 2]"))?;
    fs::write(own.join("post.toml"), format!("{still} = [1, 1, 1]"))?;
    let pair = "spawned = true\nneeds = ['hook']\ncrate = {}\ntransform = {}\n\
        body = { gravity_scale = 0.0, damping = 5.0 }\njoint = { kind = 'ball', to = 'hook' }";
    fs::write(own.join("pair.toml"), pair)?;
    Ok(root)
}
fn choose(root: &TempDir, choice: Choice, seed: u64) -> Result<Play<Yard>> {
    Play::with_mods(root.path(), seed, None, &Selection { active: vec![choice] })
}
fn bad() -> Conditions {
    Conditions { delay_ms: 60, jitter_ms: 20, loss: 0.05, duplicate: 0.05 }
}
fn yard_of(room: &NetPlay<Yard>, peer: PeerId) -> &World {
    &room.peer(peer).unwrap().game().world
}

/// What a peer has of one tick: each crate, whether it has a joint, and to which other one that goes.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    tick: u64,
    crates: Vec<(NetId, bool, Option<NetId>)>,
}
/// What the host has had after each tick, and which tick each guest has shown last.
#[derive(Default)]
struct Watch {
    ids: Ids,
    states: Vec<Seen>,
    shown: BTreeMap<PeerId, u64>,
    trail: Trail,
}
impl Watch {
    fn seen(&self, room: &NetPlay<Yard>, peer: PeerId) -> Seen {
        let world = yard_of(room, peer);
        let id_of = |one: Entity| self.ids.iter().copied().find(|&id| room.entity(peer, id) == Some(one));
        let one = |&id: &NetId| {
            let joint = world.get::<Joint>(room.entity(peer, id)?);
            Some((id, joint.is_some(), joint.and_then(|joint| joint.to).and_then(id_of)))
        };
        let tick = world.all::<Mark>().map(|(_, mark)| mark.tick).max().unwrap();
        Seen { tick, crates: self.ids.iter().filter_map(one).collect() }
    }
    /// Whatever a guest has is all of one tick of the host, never of an older one than before, nor much too old.
    fn look(&mut self, room: &NetPlay<Yard>, late: Option<u64>) {
        let tick = room.tick().0;
        self.ids.extend(yard_of(room, HOST).all::<Crate>().filter_map(|(one, _)| room.id(one)));
        self.states.push(self.seen(room, HOST));
        self.trail.look(room, &self.ids, |_| None);
        for guest in room.peers().filter(|&peer| peer != HOST) {
            let seen = self.seen(room, guest);
            assert_eq!(seen, self.states[seen.tick as usize], "player {guest} at tick {tick}");
            let before = self.shown.insert(guest, seen.tick).unwrap_or(0);
            let in_time = late.is_none_or(|late| tick - seen.tick < late);
            assert!(before <= seen.tick && in_time, "player {guest} at tick {tick}: {before}, {seen:?}");
            assert!(room.peer(guest).unwrap().host.session.state.mods.is_none(), "player {guest} runs code");
        }
    }
    fn places(&self, room: &NetPlay<Yard>, peer: PeerId) -> BTreeMap<NetId, Vec3> {
        let place = |id: NetId| Some(yard_of(room, peer).get::<Transform>(room.entity(peer, id)?)?.position);
        self.ids.iter().filter_map(|&id| Some((id, place(id)?))).collect()
    }
}

/// The mod asks for more than there is room for, so some acts are refused and some are done and undone. It spawns a body
/// with a joint and a fixed one from its own prefabs, removes them and makes them again under the same name.
#[test]
fn guests_have_no_trace_of_what_was_too_much() -> Result {
    for (bad, late) in links() {
        for seed in seeds() {
            for loads in [false, true] {
                no_trace(seed, bad, late, loads)?;
            }
        }
    }
    Ok(())
}
fn no_trace(seed: u64, bad: Conditions, late: Option<u64>, loads: bool) -> Result {
    let put = |at: usize, y: i32| json!(["write", format!("world/box-{at}/transform/position"), [at * 3, y, 0]]);
    let (pair, post) =
        (|name: &str| json!(["spawn", "pair", name, [0, 1, 20]]), json!(["spawn", "post", "p", [9, 0, 9]]));
    let gone = |name: &str| json!(["remove", format!("swarm:{name}")]);
    // Whoever has moved once counts until it is gone. These are the hook, a pair, a post and five boxes.
    let first = [vec![pair("a"), post.clone()], (0..BOXES).map(|at| put(at, 5)).collect()].concat();
    let hang = json!(["write", "world/box-11/joint", {"kind": "ball", "to": "hook"}]);
    let turns = [
        json!(first),
        json!([gone("a"), gone("p"), pair("b"), post, hang, ["spawn", "post", "x", [9, 0, 0]]]),
        json!([gone("b"), gone("p"), put(0, 0), put(1, 0), ["remove", "box-3"]]),
        json!([["write", "world/box-0/body/velocity", [1, 0, 0]]]),
    ];
    // It ends with the second turn, and is off 60 ticks after its first mistakes.
    let root = yard(&module(&turns, Some((ends(late), mistakes())), json!(0)))?;
    // The outage takes some of the time of a guest.
    let (heals, within) = (late.is_none(), late.map_or(catches_up(bad), |late| late + 40));
    let network = Network { to_host: bad, to_guest: bad, lead: None };
    let mut room = NetPlay::from_play(choose(&root, Choice::with_code("swarm"), seed)?, 3, network)?;
    let mut watch = Watch::default();
    watch.look(&room, Some(1));
    let lost = Conditions { loss: 1., ..bad };
    let (mut caught, mut still, mut settled) = (Caught::default(), Still(None, 0), 0);
    for tick in 1..=600_u64 {
        match tick {
            24 => assert_eq!(room.join(network)?, 4, "late, and all room is taken"),
            40 => _ = room.leave(3)?,
            50 => assert_eq!(room.join(network)?, 5, "who has left comes back"),
            // Nothing gets through for half a second, and the same connection goes on after that.
            70 => _ = room.link(2, lost, lost)?,
            100 => _ = room.link(2, bad, bad)?,
            // After the second turn, like the end.
            111 if loads => load(&mut room)?,
            HEALS if heals => heal(&mut room)?,
            _ => {}
        }
        room.step(1)?;
        watch.look(&room, (!heals || tick >= HEALS + within).then_some(within));
        let world = yard_of(&room, HOST);
        assert!(world.find("swarm:x").is_none() && world.find("box-3").is_some(), "tick {tick}");
        // These were moved and put back in the same tick, so nobody has ever seen them elsewhere.
        for at in 5..BOXES {
            let one = world.find(&format!("box-{at}")).unwrap();
            assert!(!world.has::<Joint>(one), "box-{at} at tick {tick}");
            for peer in room.peers() {
                let own = room.entity(peer, room.id(one).unwrap()).unwrap();
                let place = yard_of(&room, peer).get::<Transform>(own).unwrap().position;
                assert_eq!(place, vec3(at as f64 * 3., 0., 0.), "box-{at} of player {peer} at tick {tick}");
            }
        }
        let all = watch.places(&room, HOST);
        let rests = still.look(all.clone());
        for guest in room.peers().filter(|&peer| peer != HOST) {
            let here = watch.places(&room, guest);
            if heals && (HEALS..=HEALS + within).contains(&tick) {
                let (confirmed, of) = (room.stats(guest)?.confirmed, watch.shown[&guest]);
                let lacks = [
                    (confirmed != Tick(tick), format!("confirmed {confirmed:?}")),
                    (of != tick, format!("the changes of tick {of}")),
                    (here != all, format!("{here:?} and not {all:?}")),
                ];
                let lacks: Vec<_> = lacks.into_iter().filter(|(lacks, _)| *lacks).map(|(_, text)| text).collect();
                caught.look(guest, (tick - HEALS, within), &lacks);
            }
            // Nothing has moved for as long as a change may take.
            if rests >= within && (!heals || tick > HEALS + within) {
                assert_eq!(here, all, "player {guest} at tick {tick}");
                settled = tick;
            }
        }
    }
    assert_eq!(settled, room.tick().0, "the host never came to rest");
    let log = room.peer(HOST)?.log().join("\n");
    for told in ["may bring 8 bodies into play together", "it may not remove `box-3`", "disabled after 60 failed ticks"]
    {
        assert!(log.contains(told), "{told}: {log}");
    }
    // Joints of the mod came and went, and the last one stays.
    let joints = watch.states.iter().flat_map(|seen| &seen.crates).filter(|(_, has, to)| *has && to.is_some());
    assert!(joints.count() > 40);

    // A guest builds the prefab that the game names for the marker. What only that of the mod has stays at the host.
    let world = yard_of(&room, HOST);
    let post = world.find("swarm:p").unwrap();
    assert_eq!(world.get::<Body>(post).unwrap().kind, BodyKind::Fixed);
    for (peer, size) in [(HOST, 1.), (2, 2.), (4, 2.), (5, 2.)] {
        let own = room.entity(peer, room.id(post).unwrap()).unwrap();
        let shape = &yard_of(&room, peer).get::<Collider>(own).unwrap().shape;
        assert_eq!(*shape, Shape::Box { size: vec3(size, size, size) }, "player {peer}");
    }
    room.check()?;
    assert!(watch.trail.compared > 10_000, "{}", watch.trail.compared);
    eprintln!("seed {seed}, {bad:?}, loads: {loads}: {} samples compared", watch.trail.compared);

    // The recording needs the files of the mod and no code. It has what was undone, and counts the same.
    let file = root.path().join("room.replay");
    room.record(&file)?;
    let mut plain = choose(&root, Choice::files("swarm"), seed)?;
    plain.host.session.play(agentengine_sim::Replay::from_bytes(&fs::read(&file)?).unwrap())?;
    while plain.host.session.is_played() {
        plain.step(1);
    }
    let host = room.peer(HOST)?;
    let used = |play: &Play<Yard>| play.host.session.state.mods_memory().map(|memory| memory.bodies.used());
    assert_eq!((plain.hash(), used(&plain)), (host.hash(), used(host)));
    assert_eq!(used(host).unwrap()["swarm"], MOST);
    Ok(())
}

/// The code of a mod that spawns just as many crates as it reads that are left for it. Its request ends with that number
/// and an empty list, and is as short as it can be if the number is the same as before.
fn filler() -> Vec<u8> {
    let (mut data, mut ticks, mut at) = (String::new(), String::new(), 1024_usize);
    for left in 0..=MOST {
        let acts = vec![json!(["spawn", "crate", "", [0, 9, 0]]); left];
        let bytes = encode(&json!([acts, null])).unwrap();
        let text: String = bytes.iter().map(|byte| format!("\\{byte:02x}")).collect();
        writeln!(data, "(data (i32.const {at}) \"{text}\")").unwrap();
        let reply = (at << 32) | bytes.len();
        writeln!(ticks, "global.get $left i32.const {left} i32.eq if i64.const {reply} return end").unwrap();
        at += bytes.len();
    }
    // A mod that begins has the number at the very end, if it has read one before.
    let text = format!(
        r#"(module (memory (export "memory") 24)
        (global $left (mut i32) (i32.const 0))
        {data}
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 1310720)
        (func (export "mod_call") (param $what i32) (param $at i32) (param $size i32) (result i64) (local $end i32)
            local.get $at local.get $size i32.add local.set $end
            local.get $what i32.eqz if
                local.get $end i32.const 2 i32.sub i32.load8_u i32.const 3 i32.eq if
                    local.get $end i32.const 1 i32.sub i32.load8_u global.set $left
                end
            end
            local.get $what i32.const 1 i32.eq if
                local.get $size i32.const 6 i32.gt_u if
                    local.get $end i32.const 3 i32.sub i32.load8_u global.set $left
                end
                {ticks} unreachable
            end
            i64.const 1))"#
    );
    wat::parse_str(&text).unwrap_or_else(|fault| panic!("{fault}: {text}"))
}

/// What a mod reads there is known to the host alone, and yet decides what all of them see.
#[test]
fn guests_see_what_code_makes_that_reads_how_many_are_left() -> Result {
    let root = yard(&filler())?;
    let mut host = choose(&root, Choice::with_code("swarm"), 1)?;
    host.host.session.state.game.takes = true;
    let network = Network { to_host: bad(), to_guest: bad(), lead: None };
    let mut room = NetPlay::from_play(host, 3, network)?;
    let mut watch = Watch::default();
    watch.look(&room, Some(1));
    for tick in 1..=200_u64 {
        if tick == 75 {
            assert_eq!(room.join(network)?, 4);
        }
        room.step(1)?;
        watch.look(&room, Some(60));
        // The game takes one after the mod has filled up, and the mod makes another one in the next tick.
        let made = watch.states.last().unwrap().crates.len() - BOXES - 1;
        assert_eq!(made, MOST - usize::from(tick.is_multiple_of(10)), "tick {tick}: {:?}", room.peer(HOST)?.log());
    }
    // Eight at first, and one for each that went but the last.
    assert_eq!(watch.ids.len(), BOXES + 1 + MOST + 19);
    let log = room.peer(HOST)?.log().join("\n");
    assert!(!log.contains("bodies into play") && !log.contains("failed"), "{log}");
    room.check()
}

/// Two mods read at once how many are left, and both ask for them. What the second one gets no more shows nowhere.
#[test]
fn guests_see_the_same_of_two_mods_that_share_the_limit() -> Result {
    let root = yard(&filler())?;
    let [one, other] = ["mods/swarm", "mods/moths"].map(|path| root.path().join(path));
    fs::create_dir_all(&other)?;
    fs::copy(one.join("mod.wasm"), other.join("mod.wasm"))?;
    fs::write(other.join("mod.toml"), fs::read_to_string(one.join("mod.toml"))?.replace("swarm", "moths"))?;
    let active = ["swarm", "moths"].map(Choice::with_code).into();
    let mut host = Play::<Yard>::with_mods(root.path(), 1, None, &Selection { active })?;
    host.host.session.state.game.takes = true;
    let network = Network { to_host: bad(), to_guest: bad(), lead: None };
    let mut room = NetPlay::from_play(host, 3, network)?;
    let mut watch = Watch::default();
    watch.look(&room, Some(1));
    for tick in 1..=200_u64 {
        if tick == 75 {
            assert_eq!(room.join(network)?, 4);
        }
        room.step(1)?;
        watch.look(&room, Some(60));
        let made = watch.states.last().unwrap().crates.len() - BOXES - 1;
        assert!(made > 0 && made <= MOST, "{made} at tick {tick}");
    }
    let host = room.peer(HOST)?;
    let used = host.host.session.state.mods_memory().unwrap().bodies.used();
    assert!(used["swarm"] > 0 && used["moths"] > 0, "{used:?}");
    let log = host.log().join("\n");
    assert!(!log.contains("failed") && !log.contains("disabled"), "{log}");
    room.check()
}
