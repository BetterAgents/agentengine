//! A host that plays with code of a mod, and guests on bad links. `live/coded_room.rs` has real connections.
use super::*;
use crate::mods::{Choice, Selection};
use crate::session::Session;
use agentengine_mods::pack::encode;
use agentengine_net::predict::INTERVAL;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use tempfile::{TempDir, tempdir};
#[cfg(feature = "physics")]
mod bodies;
#[cfg(feature = "p2p")]
mod line;

/// A value with each text written out. `encode` puts a number for a text that came before, which counts from the first
/// reply of an instance. So bytes that a mod sends again and again must have none.
fn written_out(value: &Value) -> Vec<u8> {
    let start = |count: usize| {
        let mut bytes = encode(&json!(vec![Value::Null; count])).unwrap();
        bytes.truncate(bytes.len() - count);
        bytes
    };
    match value {
        Value::Array(items) => [start(items.len()), items.iter().flat_map(written_out).collect()].concat(),
        Value::Object(fields) => {
            let mut bytes = start(fields.len());
            bytes[0] = encode(&json!({})).unwrap()[0];
            for (key, value) in fields {
                bytes.extend([encode(&json!(key)).unwrap(), written_out(value)].concat());
            }
            bytes
        }
        one => encode(one).unwrap(),
    }
}

/// The code of a mod that asks for the next of these lists in each tick, and that has one answer for all questions.
/// After so many ticks it only asks for the other list.
pub(in crate::net) fn module(turns: &[Value], last: Option<(u32, Value)>, answer: Value) -> Vec<u8> {
    let (mut data, mut at) = (String::new(), 1024_usize);
    let mut put = |value: &Value| {
        let bytes = written_out(value);
        write!(data, "(data (i32.const {at}) \"").unwrap();
        bytes.iter().for_each(|byte| write!(data, "\\{byte:02x}").unwrap());
        data.push_str("\")\n");
        let reply = (at << 32) | bytes.len();
        at += bytes.len();
        reply
    };
    let mut ticks = String::new();
    if let Some((tick, acts)) = last {
        let reply = put(&json!([acts, null]));
        writeln!(ticks, "global.get $n i32.const {tick} i32.gt_u if i64.const {reply} return end").unwrap();
    }
    for (turn, acts) in turns.iter().enumerate() {
        let (reply, count) = (put(&json!([acts, null])), turns.len());
        let is_now = format!("global.get $n i32.const 1 i32.sub i32.const {count} i32.rem_u i32.const {turn} i32.eq");
        writeln!(ticks, "{is_now} if i64.const {reply} return end").unwrap();
    }
    let answer = put(&answer);
    // There is a null at the start of the memory.
    let text = format!(
        r#"(module (memory (export "memory") 24)
        (global $n (mut i32) (i32.const 0))
        {data}
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 1310720)
        (func (export "mod_call") (param $what i32) (param i32) (param i32) (result i64)
            local.get $what i32.const 1 i32.eq if
                global.get $n i32.const 1 i32.add global.set $n
                {ticks} unreachable
            end
            local.get $what i32.const 2 i32.eq if i64.const {answer} return end
            i64.const 1))"#
    );
    wat::parse_str(&text).unwrap_or_else(|fault| panic!("{fault}: {text}"))
}
/// So many mistakes in one tick count as a failed one, and 60 of these switch a mod off.
pub(in crate::net) fn mistakes() -> Value {
    json!(vec![json!(["remove", "swarm:gone"]); 8])
}

#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
#[derive(Clone, Default, Reflect, Component)]
struct Lantern;
#[derive(Clone, Default, Reflect, Component)]
struct Fly;
/// Only a scene of a test has some.
#[derive(Clone, Default, Reflect, Component)]
struct Shelf;
message! {
    #[derive(Clone, PartialEq, Reflect, Component)]
    #[reflect(default)]
    struct Goods { words: [u32; 100] }
}
impl Default for Goods {
    fn default() -> Self {
        Self { words: [0; 100] }
    }
}
message! {
    /// What a tick begins with, so that the host and the owner walk alike.
    #[derive(Clone, Reflect, Component)]
    struct Motor { x: i32, speed: i32 }
}
message! {
    /// The game writes the tick into that of the lantern. So a guest shows of which tick its state is.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Component)]
    #[reflect(default)]
    struct Glow { amount: u32, tick: u64 }
}
message! { #[derive(Clone, Default, Reflect, PartialEq)] struct Walk { dx: i8 } }

fn walk(motor: &mut Motor, input: &Walk, _: Tick) {
    motor.x += i32::from(input.dx) * motor.speed;
}
fn pose(motor: &Motor) -> Transform {
    Transform::at(vec3(f64::from(motor.x) * 0.1, 0., 0.))
}

const OWN: i32 = 1;
const MODDED: i32 = 3;

#[derive(Clone, Reflect)]
struct Grove {
    world: World,
}
#[derive(Clone, Reflect)]
enum Order {
    Join(PeerId),
    Leave(PeerId),
    Walk(PeerId, i8),
}
impl Grove {
    fn pawn(&self, peer: PeerId) -> Option<Entity> {
        self.world.all::<Pawn>().map(|(e, _)| e).find(|&e| self.world.get::<Owner>(e) == Some(&Owner(peer)))
    }
}
impl Game for Grove {
    const NAME: &str = "grove";
    type Command = Order;
    fn settings(settings: &mut crate::Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            does: &[
                "write:world/*/glow/**",
                "write:world/*/transform/**",
                "write:world/*/goods/**",
                "spawn:fly",
                "remove:*",
            ],
            answers: &[("speed", i32::describe)],
            ..crate::Mods::off()
        };
    }
    fn types(types: &mut Types) {
        types.add::<Pawn>().add::<Lantern>().add::<Fly>().add::<Motor>().add::<Glow>().add::<Owner>();
        types.add::<Shelf>().add::<Goods>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.load("main").unwrap_or_else(|_| start.world());
        let lantern = world.spawn("lantern");
        world.with(lantern, Lantern).with(lantern, Glow::default()).with(lantern, Transform::default());
        Ok(Self { world })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for order in step.commands {
            match *order {
                Order::Join(id) => {
                    let pawn = self.world.spawn_unnamed();
                    self.world.with(pawn, Pawn).with(pawn, Owner(id)).with(pawn, Transform::default());
                    self.world.insert(pawn, Motor { x: 0, speed: OWN });
                }
                Order::Leave(id) => {
                    let pawn = self.pawn(id).unwrap();
                    self.world.despawn(pawn);
                }
                Order::Walk(id, dx) => {
                    let pawn = self.pawn(id).unwrap();
                    let motor = self.world.get_mut::<Motor>(pawn).unwrap();
                    walk(motor, &Walk { dx }, step.tick);
                    let at = pose(motor);
                    self.world.insert(pawn, at);
                }
            }
        }
        // The answer counts from the next tick on, and the owner has it by then or is corrected.
        let speed = step.ask("speed", OWN);
        let pawns: Vec<_> = self.world.all::<Motor>().map(|(e, _)| e).collect();
        for pawn in pawns {
            self.world.get_mut::<Motor>(pawn).unwrap().speed = speed;
        }
        let lantern = self.world.find("lantern").unwrap();
        self.world.get_mut::<Glow>(lantern).unwrap().tick = step.tick.0;
    }
}
impl Multiplayer for Grove {
    type Input = Walk;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Pawn>().sample::<Transform>();
        plan.entity::<Lantern>().on_change::<Glow>().sample::<Transform>();
        plan.entity::<Fly>().on_change::<Glow>().sample::<Transform>();
        plan.entity::<Shelf>().on_change::<Goods>().sample::<Transform>();
        plan.predict::<Pawn, Motor>(walk, pose);
    }
    fn input(&self, _: PeerId, controls: &Controls) -> Walk {
        Walk { dx: i8::from(controls.held("right")) }
    }
    fn joined(id: PeerId) -> Option<Order> {
        Some(Order::Join(id))
    }
    fn left(id: PeerId) -> Option<Order> {
        Some(Order::Leave(id))
    }
    fn command(peer: PeerId, input: Walk) -> Order {
        Order::Walk(peer, input.dx)
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
}

const MANIFEST: &str = "name = 'swarm'\nversion = '1.0.0'\ngame = 'grove'\n[code]\nfile = 'mod.wasm'\n\
    answers = ['speed']\ndoes = ['write:world/lantern/glow/amount', 'write:world/lantern/transform/position', \
    'write:world/*/goods/words', 'spawn:fly', 'remove:swarm:*']";

/// The folder of a game with a mod that has just this code.
fn folder(wasm: &[u8]) -> Result<TempDir> {
    let root = tempdir()?;
    let [folder, prefabs] = ["mods/swarm", "assets/prefabs"].map(|path| root.path().join(path));
    fs::create_dir_all(&folder)?;
    fs::create_dir_all(&prefabs)?;
    fs::write(folder.join("mod.toml"), MANIFEST)?;
    fs::write(folder.join("mod.wasm"), wasm)?;
    fs::write(prefabs.join("fly.toml"), "spawned = true\nfly = {}\ntransform = {}\nglow.amount = 2")?;
    Ok(root)
}
/// The game of a host who has allowed that code, or of somebody who has no mod on.
fn play(root: &TempDir, has_code: bool, seed: u64) -> Result<Play<Grove>> {
    let active = if has_code { vec![Choice::with_code("swarm")] } else { Vec::new() };
    Play::with_mods(root.path(), seed, None, &Selection { active })
}
/// Links on which the guests have to have the same as the host, with the most ticks that a change may take on them.
/// The simulated stream sends a lost change again only when it is the next one, so at the last of these links it carries
/// less than one in a tick, with or without a mod. There guests fall behind, and have to catch up when it [heals](heal).
fn links() -> [(Conditions, Option<u64>); 3] {
    let bad = Conditions { delay_ms: 60, jitter_ms: 20, loss: 0.05, duplicate: 0.05 };
    let far = Conditions { delay_ms: 120, jitter_ms: 40, ..bad };
    [(bad, Some(60)), (far, Some(120)), (Conditions { loss: 0.15, duplicate: 0.1, ..far }, None)]
}
/// From this tick on nothing is lost or late on a link that was too bad.
const HEALS: u64 = 200;
fn heal<G: Multiplayer>(room: &mut NetPlay<G>) -> Result {
    let guests: Vec<_> = room.peers().filter(|&peer| peer != HOST).collect();
    for guest in guests {
        room.link(guest, Conditions::default(), Conditions::default())?;
    }
    Ok(())
}
/// The mod makes mistakes after so many of its ticks, always after the second of four turns. On a link that heals it
/// still does its work when the guests have caught up.
fn ends(late: Option<u64>) -> u32 {
    if late.is_some() { 62 } else { HEALS as u32 + 62 }
}
/// The most ticks from the healing of a link until a guest has all. The last change that was lost before is due again a
/// tick and the longest delay later. Nothing is lost then, so the stream brings its whole backlog in that tick. One tick
/// more brings what the host has held back because of the backlog, and places and motors go every few ticks.
fn catches_up(bad: Conditions) -> u64 {
    1 + Conditions { delay_ms: bad.delay_ms + bad.jitter_ms, ..bad }.ticks() + 1 + INTERVAL
}
/// The guests that had all that the host had in one tick after the link had healed.
#[derive(Default)]
struct Caught(BTreeSet<PeerId>);
impl Caught {
    fn look(&mut self, guest: PeerId, (since, most): (u64, u64), lacks: &[String]) {
        if lacks.is_empty() {
            self.0.insert(guest);
        }
        assert!(
            since < most || self.0.contains(&guest),
            "player {guest} has not caught up {most} ticks after the link has healed: {lacks:?}"
        );
    }
}
/// For how many ticks nothing has changed.
struct Still<T>(Option<T>, u64);
impl<T: PartialEq> Still<T> {
    fn look(&mut self, now: T) -> u64 {
        self.1 = if self.0.as_ref() == Some(&now) { self.1 + 1 } else { 0 };
        self.0 = Some(now);
        self.1
    }
}
/// Each seed loses other packets. `SEEDS` asks for more of them.
fn seeds() -> std::ops::RangeInclusive<u64> {
    1..=std::env::var("SEEDS").map_or(3, |text| text.parse().expect("a number"))
}

type Ids = BTreeSet<NetId>;
fn world(room: &NetPlay<Grove>, peer: PeerId) -> &World {
    &room.peer(peer).unwrap().game().world
}
/// What comes with each change, of all roots that a peer has.
fn glows(room: &NetPlay<Grove>, peer: PeerId, ids: &Ids) -> BTreeMap<NetId, Glow> {
    let glow = |id: NetId| world(room, peer).get::<Glow>(room.entity(peer, id)?).copied();
    ids.iter().filter_map(|&id| Some((id, glow(id)?))).collect()
}
/// What comes as samples.
fn places(room: &NetPlay<Grove>, peer: PeerId, ids: &Ids) -> BTreeMap<NetId, Vec3> {
    let place = |id: NetId| Some(world(room, peer).get::<Transform>(room.entity(peer, id)?)?.position);
    ids.iter().filter_map(|&id| Some((id, place(id)?))).collect()
}
/// The places of all roots after each tick of the host. Each sample that a guest has is of one of these ticks.
#[derive(Default)]
struct Trail {
    ticks: Vec<BTreeMap<NetId, Transform>>,
    compared: usize,
}
impl Trail {
    fn of(world: &World, ids: &Ids, entity: impl Fn(NetId) -> Option<Entity>) -> BTreeMap<NetId, Transform> {
        ids.iter().filter_map(|&id| Some((id, *world.get::<Transform>(entity(id)?)?))).collect()
    }
    /// `own` is the root that this guest predicts, which is ahead of the host.
    fn look<G: Multiplayer>(&mut self, room: &NetPlay<G>, ids: &Ids, own: impl Fn(PeerId) -> Option<NetId>) {
        let places = |peer| Self::of(room.peer(peer).unwrap().game().world().unwrap(), ids, |id| room.entity(peer, id));
        self.ticks.push(places(HOST));
        assert_eq!(self.ticks.len() as u64, room.tick().0 + 1);
        for guest in room.peers().filter(|&peer| peer != HOST) {
            for (id, here) in places(guest).into_iter().filter(|(id, _)| own(guest) != Some(*id)) {
                let tick = room.sampled(guest, id).unwrap();
                let there = self.ticks[tick.0 as usize][&id];
                let turned = (here.rotation.to_array().iter().zip(there.rotation.to_array()))
                    .all(|(here, there)| (here - there).abs() < 0.0001);
                assert!(
                    (here.position, here.scale) == (there.position, there.scale) && turned,
                    "player {guest} at tick {} has {here:?} of root {id} from tick {}, and the host had {there:?}",
                    room.tick().0,
                    tick.0
                );
                self.compared += 1;
            }
        }
    }
}
/// The host saves and goes on from there, so its mods begin anew with what they have kept.
fn load<G: Multiplayer>(room: &mut NetPlay<G>) -> Result {
    let host = room.player(HOST)?;
    let (save, hash) = (host.save_bytes(), host.hash());
    host.load_bytes(&save)?;
    assert_eq!(host.hash(), hash);
    Ok(())
}
/// The motor of this player as a peer has it: `x` and `speed`. `None` before the pawn has come.
fn motor(room: &NetPlay<Grove>, peer: PeerId, of: PeerId) -> Option<(i32, i32)> {
    let game = room.peer(peer).unwrap().game();
    game.world.get::<Motor>(game.pawn(of)?).map(|motor| (motor.x, motor.speed))
}

#[test]
fn guests_on_bad_links_have_each_state_that_code_of_the_host_makes() -> Result {
    for (bad, late) in links() {
        for seed in seeds() {
            for loads in [false, true] {
                each_state(seed, bad, late, loads)?;
            }
        }
    }
    Ok(())
}
fn each_state(seed: u64, bad: Conditions, late: Option<u64>, loads: bool) -> Result {
    let named = format!("seed {seed}, {bad:?}, loads: {loads}");
    let [place, amount] = ["world/lantern/transform/position", "world/lantern/glow/amount"];
    let turns = [
        json!([["write", amount, 1], ["spawn", "fly", "fly", [0, 2, 0]]]),
        json!([["write", amount, 2], ["write", place, [1, 0, 0]]]),
        json!([["write", amount, 3], ["remove", "swarm:fly"]]),
        json!([["write", amount, 4], ["write", place, [2, 0, 0]]]),
    ];
    // The last fly stays. The mod is off 60 ticks after its first mistakes.
    let root = folder(&module(&turns, Some((ends(late), mistakes())), json!(MODDED)))?;
    let (heals, within) = (late.is_none(), late.unwrap_or(catches_up(bad)));
    let network = Network { to_host: bad, to_guest: bad, lead: None };
    let mut room = NetPlay::from_play(play(&root, true, seed)?, 3, network)?;
    let mut ids = Ids::new();
    let mut trail = Trail::default();
    // By tick, what the host had after it.
    let mut states = Vec::new();
    let mut shown = BTreeMap::<PeerId, u64>::new();
    let (mut was_fast, mut caught, mut still, mut settled) = (false, Caught::default(), Still(None, 0), 0);
    for tick in 0..=if heals { 480_u64 } else { 360 } {
        match tick {
            20 => assert_eq!(room.join(network)?, 4, "late"),
            30 => _ = room.hold(2, "right")?,
            40 => _ = room.leave(3)?,
            50 => assert_eq!(room.join(network)?, 5, "who has left comes back"),
            90 if loads => load(&mut room)?,
            110 => _ = room.release(2, "right")?,
            HEALS if heals => heal(&mut room)?,
            _ => {}
        }
        if tick > 0 {
            room.step(1)?;
        }
        ids.extend(world(&room, HOST).all::<Transform>().filter_map(|(e, _)| room.id(e)));
        states.push(glows(&room, HOST, &ids));
        trail.look(&room, &ids, |peer| room.id(room.peer(HOST).unwrap().game().pawn(peer)?));
        let guests: Vec<_> = room.peers().filter(|&peer| peer != HOST).collect();
        let (all, motors) =
            (places(&room, HOST, &ids), guests.iter().map(|&guest| motor(&room, HOST, guest)).collect::<Vec<_>>());
        let rests = still.look((all.clone(), motors));
        for guest in guests {
            // Whatever a guest has is all of one tick of the host, and never of an older one than before.
            let seen = glows(&room, guest, &ids);
            let of = seen.values().map(|glow| glow.tick).max().unwrap();
            assert_eq!(seen, states[of as usize], "player {guest} at tick {tick} has that of tick {of}. {named}");
            let before = shown.insert(guest, of).unwrap_or(0);
            let in_time = tick - of < within || heals && tick < HEALS + within;
            assert!(before <= of && in_time, "player {guest} at tick {tick}: {before}, then {of}. {named}");
            assert!(room.peer(guest)?.host.session.state.mods.is_none(), "player {guest} runs code");
            let stats = room.stats(guest)?;
            let (here, own, real) = (places(&room, guest, &ids), motor(&room, guest, guest), motor(&room, HOST, guest));
            if heals && (HEALS..=HEALS + within).contains(&tick) {
                assert!(real.is_some_and(|(_, speed)| speed == MODDED), "the mod has to answer still: {real:?}");
                let checked = stats.prediction.confirmed;
                let lacks = [
                    (stats.confirmed != Tick(tick), format!("confirmed {:?}", stats.confirmed)),
                    (of != tick, format!("the changes of tick {of}")),
                    (here != all, format!("{here:?} and not {all:?}")),
                    (own != real, format!("the motor {own:?} and not {real:?}")),
                    (checked.is_none_or(|at| at.0 + INTERVAL <= tick), format!("a motor checked at {checked:?}")),
                ];
                let lacks: Vec<_> = lacks.into_iter().filter(|(lacks, _)| *lacks).map(|(_, text)| text).collect();
                caught.look(guest, (tick - HEALS, within), &lacks);
            }
            // The mod is off, or does nothing that can be seen, for as long as a change may take.
            if rests >= within && (!heals || tick > HEALS + within) {
                assert_eq!(here, all, "player {guest} at tick {tick}. {named}");
                assert!(own.is_some() && own == real, "player {guest} at tick {tick}: {own:?}, {real:?}. {named}");
                settled = tick;
            }
        }
        was_fast |= motor(&room, 2, 2).is_some_and(|(_, speed)| speed == MODDED);
    }
    assert!(was_fast, "the answer never came to the guest. {named}");
    assert!(settled == room.tick().0, "the host never came to rest. {named}");
    assert!(trail.compared > 3000, "{}", trail.compared);
    eprintln!("{named}: {} samples compared", trail.compared);
    // The mod has done each of its turns, and then the game has gone on without it.
    let amounts: BTreeSet<_> = states.iter().flat_map(|state| state.values().map(|glow| glow.amount)).collect();
    assert_eq!(amounts, BTreeSet::from([0, 1, 2, 3, 4]));
    let log = room.peer(HOST)?.log().join("\n");
    assert!(log.contains("disabled after 60 failed ticks"), "{log}");
    let (x, speed) = motor(&room, HOST, 2).unwrap();
    assert!(x > OWN * 80 && speed == OWN, "{x} with {speed}");
    // A mod that begins anew spawns one more beside the fly that it has left.
    assert_eq!(world(&room, HOST).all::<Fly>().count(), 1 + usize::from(loads), "{named}");
    room.check()?;

    // Whoever plays the recording needs no code.
    let file = root.path().join("room.replay");
    room.record(&file)?;
    let mut plain = Session::<Grove>::new(seed, None, root.path().to_owned())?;
    assert!(plain.base().layers.is_none());
    plain.play(agentengine_sim::Replay::from_bytes(&fs::read(&file)?).unwrap())?;
    while plain.is_played() {
        plain.step();
    }
    assert!(plain.broken.is_none());
    assert_eq!(plain.hash(), room.peer(HOST)?.hash());
    Ok(())
}

#[test]
fn a_guest_predicts_with_an_answer_that_lies_in_the_component_that_moves() -> Result {
    let root = folder(&module(&[json!([])], None, json!(MODDED)))?;
    let mut room = NetPlay::from_play(play(&root, true, 1)?, 2, Network::rtt(100))?;
    room.step(40)?;
    assert_eq!(motor(&room, 2, 2), Some((0, MODDED)));
    let before = room.stats(2)?.prediction.corrections;
    room.hold(2, "right")?.step(1)?;
    assert_eq!([2, HOST].map(|peer| motor(&room, peer, 2)), [Some((MODDED, MODDED)), Some((0, MODDED))]);
    room.step(59)?.release(2, "right")?.step(40)?;
    for peer in [HOST, 2] {
        assert_eq!(motor(&room, peer, 2), Some((60 * MODDED, MODDED)), "player {peer}");
    }
    assert_eq!(room.stats(2)?.prediction.corrections, before);
    room.check()
}

/// The mod spawns or removes a root in just the ticks in which motors and places go, and the stream comes a tick after
/// them. `prediction.rs` has the same without a mod.
#[test]
fn motor_and_places_follow_while_code_spawns_and_removes_in_each_third_tick() -> Result {
    let mut turns = vec![Vec::new(); 2 * INTERVAL as usize];
    for (at, acts) in turns.iter_mut().enumerate() {
        acts.push(json!(["write", "world/lantern/transform/position", [at, 0, 0]]));
    }
    // The first turn is that of tick 1.
    turns[INTERVAL as usize - 1].push(json!(["spawn", "fly", "fly", [0, 2, 0]]));
    turns[2 * INTERVAL as usize - 1].push(json!(["remove", "swarm:fly"]));
    let turns: Vec<_> = turns.into_iter().map(Value::Array).collect();
    let root = folder(&module(&turns, None, json!(MODDED)))?;
    let mut room = NetPlay::from_play(play(&root, true, 1)?, 2, Network::default())?;
    room.late_stream(2, 10)?;
    let (mut ids, mut trail, mut flies) = (Ids::new(), Trail::default(), BTreeSet::new());
    for tick in 0..=300_u64 {
        match tick {
            20 => _ = room.hold(2, "right")?,
            200 => _ = room.release(2, "right")?,
            _ => {}
        }
        if tick > 0 {
            room.step(1)?;
        }
        ids.extend(world(&room, HOST).all::<Transform>().filter_map(|(e, _)| room.id(e)));
        flies.extend(world(&room, HOST).all::<Fly>().filter_map(|(e, _)| room.id(e)));
        // Each place is that of the host at the tick of its sample.
        trail.look(&room, &ids, |peer| room.id(room.peer(HOST).unwrap().game().pawn(peer)?));
        if tick < 12 {
            continue;
        }
        // Tick 0 if none has ever come.
        let checked = room.stats(2)?.prediction.confirmed.unwrap_or_default();
        assert!(tick - checked.0 <= INTERVAL, "at tick {tick} the motor is of tick {}", checked.0);
        assert_eq!(motor(&room, 2, 2), motor(&room, HOST, 2), "at tick {tick}");
        let lantern = room.id(world(&room, HOST).find("lantern").unwrap()).unwrap();
        let sampled = room.sampled(2, lantern).unwrap();
        assert!(tick - sampled.0 <= INTERVAL, "at tick {tick} the lantern is of tick {}", sampled.0);
    }
    assert_eq!(motor(&room, HOST, 2), Some((180 * MODDED, MODDED)));
    assert_eq!(flies.len(), 50);
    room.check()
}
