use super::*;
use agentengine_animation::Animator;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, Reflect, Component)]
struct Walker;
message! {
    #[derive(Clone, Default, PartialEq, Reflect, Component)]
    struct Legs { at: [f32; 3], rise: f32, yaw: f32, speed: f32, ground: bool }
}
message! { #[derive(Clone, Default, PartialEq, Reflect)] struct Keys { speed: i8, turn: i8, jump: bool, act: u8 } }

/// Up to 4.2 metres per second, with jumps of a second and hops of a third of one.
fn stride(legs: &mut Legs, keys: &Keys, _: Tick) {
    let wanted = f32::from(keys.speed) * 1.4;
    legs.speed += (wanted - legs.speed).clamp(-0.2, 0.2);
    legs.yaw += f32::from(keys.turn) * 0.03;
    legs.rise = match keys {
        Keys { jump: true, .. } if legs.ground => 4.9,
        Keys { act: HOP, .. } if legs.ground => 1.5,
        _ => legs.rise - 9.8 / 60.,
    };
    let way = Quat::from_axis_angle(Vec3::UP, legs.yaw.into()) * Vec3::FORWARD;
    legs.at[0] += way.x * legs.speed / 60.;
    legs.at[2] += way.z * legs.speed / 60.;
    legs.at[1] = (legs.at[1] + legs.rise / 60.).max(0.);
    legs.ground = legs.at[1] == 0.;
}
fn place(legs: &Legs) -> Transform {
    let rotation = Quat::from_axis_angle(Vec3::UP, legs.yaw.into());
    Transform { rotation, ..Transform::at(Vec3::from(legs.at)) }
}

const WAVE: u8 = 1;
const STUMBLE: u8 = 2;
const BLOCK: u8 = 3;
const HOP: u8 = 4;
const BUSY: u8 = 10;

/// A graph that asks for everything: what the engine tells, and `block`, which only the host knows.
const GRAPH: &str = r#"
start = "ground"
[parameters]
speed = 0.0
turning = "told"
grounded = true
block = false
[states.ground]
blend = "speed"
clips = { idle = 0, walk = 1.4, run = 4 }
pace = "speed"
[states.jump]
clip = "jump"
once = true
then = "fall"
[states.fall]
clip = "fall"
[states.guard]
clip = "fall"
[[transitions]]
to = "guard"
when = "block"
[[transitions]]
from = "guard"
to = "ground"
when = "not block"
[[transitions]]
from = "ground"
to = "jump"
when = "not grounded"
fade = 0.1
[[transitions]]
from = ["jump", "fall"]
to = "ground"
when = "grounded and time > 0.1"
fade = 0.15
"#;

/// How this game treats the clips of a guest.
#[derive(Clone, Copy, Default, PartialEq, Reflect)]
enum Clips {
    #[default]
    Leaves,
    Waves,
    Moves(f64),
}

#[derive(Clone, Reflect)]
struct Party {
    world: World,
    clips: Clips,
    /// These run in circles and jump all the time. No player has them.
    busy: bool,
}
impl Party {
    fn of(&self, peer: PeerId) -> Entity {
        self.world.all::<Owner>().find(|(_, owner)| owner.0 == peer).unwrap().0
    }
    fn animator(&self, peer: PeerId) -> &Animator {
        self.world.get(self.of(peer)).unwrap()
    }
}
impl Game for Party {
    const NAME: &str = "party";
    type Command = (PeerId, Keys);
    fn types(types: &mut Types) {
        types.add::<Walker>().add::<Legs>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for number in 1..=3 + BUSY {
            let legs = Legs { at: [f32::from(number) * 2., 0., 0.], ground: true, ..Legs::default() };
            let who = start.spawn(&mut world, "walker", &format!("walker-{number}"), ())?;
            world.with(who, Walker).with(who, place(&legs)).with(who, legs);
            if number <= 3 {
                world.insert(who, Owner(number.into()));
            }
        }
        Ok(Self { world, clips: Clips::Leaves, busy: false })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Self::Command>) {
        for (peer, keys) in step.commands {
            let who = self.of(*peer);
            stride(self.world.get_mut(who).unwrap(), keys, step.tick);
            let Some(animator) = self.world.get_mut::<Animator>(who) else { continue };
            if animator.graph == "all" {
                animator.set("block", keys.act == BLOCK);
            }
            match keys.act {
                WAVE => animator.play_once_on("chest", "wave", 0.1),
                STUMBLE => animator.play_once("wave", 0.1),
                _ => animator,
            };
        }
        let walkers: Vec<Entity> = self.world.all::<Legs>().map(|(who, _)| who).collect();
        for who in walkers {
            let runs = self.busy && !self.world.has::<Owner>(who);
            let legs = self.world.get_mut::<Legs>(who).unwrap();
            if runs {
                stride(legs, &Keys { speed: 3, turn: 1, jump: true, act: 0 }, step.tick);
            }
            let (speed, ground, now) = (legs.speed, legs.ground, place(legs));
            self.world.insert(who, now);
            if let Some(animator) = self.world.get_mut::<Animator>(who) {
                animator.set("speed", speed).set("grounded", ground);
            }
        }
    }
}
impl Multiplayer for Party {
    type Input = Keys;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Walker>("walker").sample::<Transform>();
        plan.predict::<Walker, Legs>(stride, place);
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world(), clips: Clips::Leaves, busy: false })
    }
    fn input(&self, _: PeerId, c: &Controls) -> Keys {
        let on = |key| i8::from(c.held(key));
        let act = [(c.pressed("e"), WAVE), (c.pressed("h"), STUMBLE), (c.held("g"), BLOCK), (c.pressed("k"), HOP)];
        let act = act.iter().find(|(on, _)| *on).map_or(0, |(_, act)| *act);
        Keys { speed: on("w") + 2 * on("shift"), turn: on("a") - on("d"), jump: c.pressed("space"), act }
    }
    fn command(peer: PeerId, keys: Keys) -> Self::Command {
        (peer, keys)
    }
    fn present(&mut self, _: PeerId) {
        let clips = self.clips;
        self.world.each::<&mut Animator>(|_, animator| match clips {
            Clips::Leaves => {}
            Clips::Waves => {
                animator.play_once_on("chest", "wave", 0.1);
            }
            Clips::Moves(speed) => {
                animator.play("run", 0.);
                animator.playing.iter_mut().for_each(|playing| playing.time += speed);
            }
        });
        if clips == Clips::Waves {
            self.clips = Clips::Leaves;
        }
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

fn folder(animator: &str) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("prefabs"))?;
    std::fs::create_dir_all(assets.join("animations"))?;
    std::fs::write(assets.join("prefabs/walker.toml"), format!("transform = {{}}\n{animator}"))?;
    std::fs::write(assets.join("animations/all.toml"), GRAPH)?;
    Ok(dir)
}
const PERSON: &str = "animator = { model = 'mannequin', graph = 'person' }";
const ALL: &str = "animator = { model = 'mannequin', graph = 'all' }";

struct Room {
    _dir: tempfile::TempDir,
    net: NetPlay<Party>,
}
impl Room {
    fn new(animator: &str, players: usize, link: Conditions) -> Result<Self> {
        let dir = folder(animator)?;
        let network = Network { to_host: link, to_guest: link, lead: None };
        let net = NetPlay::from_play(Play::<Party>::in_folder(dir.path(), 7, None)?, players, network)?;
        Ok(Self { _dir: dir, net })
    }
    fn animator(&self, peer: PeerId, of: PeerId) -> Result<&Animator> {
        Ok(self.net.peer(peer)?.game().animator(of))
    }
    /// The clock of the host that this guest shows.
    fn shown(&self, peer: PeerId) -> Result<u64> {
        Ok(self.net.stats(peer)?.remote_tick.0)
    }
    /// Both feet in the world, as this peer shows them.
    fn feet(&self, peer: PeerId, of: PeerId) -> Result<[Vec3; 2]> {
        let play = self.net.peer(peer)?;
        let (world, who) = (&play.game().world, play.game().of(of));
        let library = play.host.session.base().library.figures_of(world);
        let rig = library.rig("mannequin").unwrap();
        let pose = library.pose(world, who).unwrap();
        let root = if peer == HOST { *world.get::<Transform>(who).unwrap() } else { self.net.shown(peer, who, 1.)? };
        let foot = |side: &str| {
            let bone = rig.skeleton.find(side).unwrap();
            root.matrix() * pose.place(&rig.skeleton, bone).origin
        };
        Ok(["foot.l", "foot.r"].map(foot))
    }
}

const NOISY: Conditions = Conditions { delay_ms: 50, jitter_ms: 15, loss: 0.05, duplicate: 0. };

/// Everything that another guest shows of a player, against what the host showed at that tick.
#[test]
fn a_guest_sees_another_player_stand_walk_jump_and_wave() -> Result {
    let mut room = Room::new(PERSON, 3, NOISY)?;
    room.net.step(40)?;
    let current = |room: &Room, peer| -> Result<_> {
        let animator = room.animator(peer, 2)?;
        Ok(animator.current().map(|playing| (playing.state.clone(), playing.at[0])))
    };
    assert_eq!(current(&room, 1)?.unwrap().0, "ground");
    assert_eq!(current(&room, 3)?.expect("it stands in the rest pose").0, "ground");
    let mut host = BTreeMap::new();
    let (mut seen, mut worst) = (BTreeSet::new(), 0_f64);
    for tick in 0..420 {
        match tick {
            0 => room.net.hold(2, "w")?,
            120 => room.net.hold(2, "shift")?,
            200 => room.net.press(2, "space")?,
            300 => room.net.press(2, "e")?,
            _ => &mut room.net,
        };
        room.net.step(1)?;
        let wave = |animator: &Animator| animator.layers.get("chest").is_some_and(|track| track.state == "wave");
        let animator = room.animator(1, 2)?;
        host.insert(room.net.tick().0, (animator.state.clone(), animator.parameters["speed"].number(), wave(animator)));
        let animator = room.animator(3, 2)?;
        let Some((state, speed, waves)) = host.get(&room.shown(3)?) else { continue };
        assert_eq!((&animator.state, wave(animator)), (state, *waves), "at {tick}");
        seen.insert((state.clone(), *waves));
        if *speed > 1.39 && (150..190).contains(&tick) || (60..100).contains(&tick) {
            worst = worst.max((animator.parameters["speed"].number() / speed - 1.).abs());
        }
    }
    let all = [("fall", false), ("ground", false), ("ground", true), ("jump", false)];
    assert_eq!(seen.iter().map(|(state, waves)| (state.as_str(), *waves)).collect::<Vec<_>>(), all);
    eprintln!("the speed is {:.2} % off at worst", worst * 100.);
    assert!(worst < 0.05, "{worst}");
    room.net.check()
}

/// Metres that the lower foot slides over the ground in each step.
fn slides(path: &[[Vec3; 2]]) -> f64 {
    let (mut way, mut steps, mut last) = (0., 0, 2);
    for pair in path.windows(2) {
        let low = usize::from(pair[1][1].y < pair[1][0].y);
        steps += usize::from(low != last);
        last = low;
        let step = pair[1][low] - pair[0][low];
        way += f64::from(step.x.hypot(step.z));
    }
    way / steps as f64
}

#[test]
fn feet_slide_no_more_than_on_the_host() -> Result {
    for keys in [&["w"][..], &["shift"], &["w", "shift", "a"]] {
        let mut room = Room::new(PERSON, 3, NOISY)?;
        for key in keys {
            room.net.hold(2, key)?;
        }
        room.net.step(90)?;
        let mut paths = [Vec::new(), Vec::new()];
        for _ in 0..600 {
            room.net.step(1)?;
            paths[0].push(room.feet(1, 2)?);
            paths[1].push(room.feet(3, 2)?);
        }
        let [host, guest] = paths.map(|path| slides(&path));
        eprintln!(
            "{keys:?}: a foot slides {:.1} cm a step on the host and {:.1} on a guest",
            host * 100.,
            guest * 100.
        );
        assert!(guest < host + 0.02);
    }
    Ok(())
}

#[test]
fn the_own_figure_runs_and_jumps_at_once_and_waves_after_the_host() -> Result {
    let mut room = Room::new(PERSON, 2, Conditions { delay_ms: 100, ..Default::default() })?;
    room.net.step(60)?.hold(2, "w")?.step(8)?;
    assert!(room.animator(2, 2)?.parameters["speed"].number() > 1.);
    assert_eq!(room.animator(1, 2)?.parameters["speed"].number(), 0.);
    // Each state once and in its order, though the host shows them all again later.
    for (key, all) in [("space", &["ground", "jump", "fall", "ground"][..]), ("k", &["ground", "jump", "ground"])] {
        let mut states = vec![room.animator(2, 2)?.state.clone()];
        room.net.press(2, key)?;
        for tick in 0..150 {
            room.net.step(1)?;
            let animator = room.animator(2, 2)?;
            if states.last() != Some(&animator.state) {
                assert!(states.len() > 1 || tick < 4);
                states.push(animator.state.clone());
            }
        }
        assert_eq!(states, all);
    }
    for key in ["e", "h"] {
        let waves = |room: &Room| -> Result<_> {
            let animator = room.animator(2, 2)?;
            Ok(animator.does("wave"))
        };
        room.net.press(2, key)?.step(6)?;
        assert!(!waves(&room)?);
        room.net.step(24)?;
        assert!(waves(&room)?, "{key}");
        room.net.step(200)?;
        assert!(!waves(&room)?, "{key}");
        assert_eq!(room.animator(2, 2)?.state, "ground");
    }
    room.net.check()
}

/// A state that depends on what only the host knows stays as long as there, for everybody.
#[test]
fn the_host_decides_over_states_that_a_guest_cannot_know() -> Result {
    let mut room = Room::new(ALL, 3, Conditions::default())?;
    room.net.step(30)?.hold(2, "g")?.step(30)?;
    for _ in 0..60 {
        room.net.step(1)?;
        assert_eq!([1, 2, 3].map(|peer| room.animator(peer, 2).unwrap().state.clone()), ["guard"; 3]);
    }
    room.net.release(2, "g")?.hold(2, "a")?.step(30)?;
    assert_eq!([1, 2, 3].map(|peer| room.animator(peer, 2).unwrap().state.clone()), ["ground"; 3]);
    let turning = room.animator(3, 2)?.parameters["turning"].number();
    assert!((turning + 0.03_f64.to_degrees() * 60.).abs() < 1., "{turning}");
    room.net.check()
}

/// Whoever joins sees a wave in the middle, and nobody sees one twice.
#[test]
fn somebody_who_joins_sees_a_wave_from_its_middle() -> Result {
    let mut room = Room::new(PERSON, 3, Conditions::default())?;
    room.net.step(20)?.press(2, "e")?.step(30)?;
    let late = room.net.join(Network::default())?;
    let time = |room: &Room, peer| -> Result<_> {
        Ok(room.animator(peer, 2)?.layers.get("chest").and_then(|track| track.playing.last()).map(|now| now.time))
    };
    room.net.step(3)?;
    let [host, old, new] = [1, 3, late].map(|peer| time(&room, peer).unwrap().unwrap());
    assert!((old - new).abs() < 0.02 && host - old < 0.2 && new > 0.3, "{host} {old} {new}");
    // It begins once more while it goes on.
    room.net.press(2, "e")?.step(12)?;
    assert!(time(&room, 3)?.unwrap() < 0.2 && time(&room, late)?.unwrap() < 0.2);
    Ok(())
}

#[test]
fn a_game_that_moves_the_clips_does_so_alone_until_it_stops() -> Result {
    let mut room = Room::new(PERSON, 3, Conditions::default())?;
    let clips = |room: &mut Room, clips| -> Result {
        room.net.player(3)?.game_mut().clips = clips;
        Ok(())
    };
    let told = |room: &mut Room| -> Result<_> {
        let seen = room.net.player(3)?.inspect()?;
        let one = seen["figures"].as_array().unwrap().iter().find(|one| one["entity"] == "walker-2").cloned();
        Ok(one.unwrap()["clips_moved_by"].as_str().unwrap().to_owned())
    };
    room.net.hold(2, "w")?.step(40)?;
    // A wave that the game begins in its own world, and the walk goes on.
    clips(&mut room, Clips::Waves)?;
    let phase = room.animator(3, 2)?.current().unwrap().phase;
    room.net.step(10)?;
    let animator = room.animator(3, 2)?;
    assert!(animator.does("wave") && animator.state == "ground" && animator.current().unwrap().phase != phase);
    assert_eq!(told(&mut room)?, "engine");
    room.net.step(200)?;
    assert!(!room.animator(3, 2)?.does("wave"));
    // Now it moves the times itself.
    clips(&mut room, Clips::Moves(0.001))?;
    room.net.step(2)?;
    let before = room.animator(3, 2)?.current().unwrap().time;
    room.net.press(2, "space")?.step(20)?;
    let now = room.animator(3, 2)?.current().unwrap();
    assert!(now.state == "run" && (now.time - before - 0.02).abs() < 1e-9, "{now:?}");
    assert_eq!(told(&mut room)?, "game");
    clips(&mut room, Clips::Leaves)?;
    room.net.step(12)?;
    assert_eq!(told(&mut room)?, "engine");
    assert_eq!(room.animator(3, 2)?.state, "jump");
    Ok(())
}

/// Every byte to a guest with ten figures that do something all the time, without an animator and with one.
#[test]
fn figures_that_jump_and_turn_all_the_time_cost_little() -> Result {
    let bytes = |animator: &str, busy: bool| -> Result<_> {
        let mut room = Room::new(animator, 2, Conditions::default())?;
        room.net.step(30)?;
        let before = room.net.stats(2)?;
        room.net.player(1)?.game_mut().busy = busy;
        room.net.step(600)?;
        let after = room.net.stats(2)?;
        assert_eq!(after.waiting_roots, 0);
        Ok((after.to_guest.bytes - before.to_guest.bytes, after.reliable_to_guest - before.reliable_to_guest))
    };
    let still = [bytes("", false)?, bytes(PERSON, false)?];
    assert_eq!(still[0], still[1]);
    let busy = [bytes("", true)?, bytes(PERSON, true)?];
    eprintln!("in 10 seconds {busy:?} bytes of datagrams and reliable ones, still {still:?}");
    assert_eq!(busy[0].0, busy[1].0);
    Ok(())
}
