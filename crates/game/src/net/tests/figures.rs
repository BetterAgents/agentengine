use super::*;
use agentengine_animation::Animator;
use std::collections::BTreeMap;

#[derive(Clone, Default, Reflect, Component)]
struct Member;
message! {
    #[derive(Clone, Default, PartialEq, Reflect, Component)]
    struct Legs { at: [f32; 3], rise: f32, yaw: f32, speed: f32, ground: bool }
}
message! { #[derive(Clone, Default, PartialEq, Reflect)] struct Keys { speed: i8, turn: i8, jump: bool, act: u8 } }

/// Up to 4.2 metres per second, and jumps of a second.
fn stride(legs: &mut Legs, keys: &Keys, _: Tick) {
    let wanted = f32::from(keys.speed) * 1.4;
    legs.speed += (wanted - legs.speed).clamp(-0.2, 0.2);
    legs.yaw += f32::from(keys.turn) * 0.03;
    legs.rise = match keys {
        Keys { jump: true, .. } if legs.ground => 4.9,
        Keys { act: BUMP, .. } if legs.ground => 0.5,
        Keys { act: HOP, .. } if legs.ground => 1.,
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
/// Off the ground for 7 ticks and for 13.
const BUMP: u8 = 4;
const HOP: u8 = 5;
/// A wave that its own player shows at once.
const CHEER: u8 = 6;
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
        types.add::<Member>().add::<Legs>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        for number in 1..=3 + BUSY {
            let legs = Legs { at: [f32::from(number) * 2., 0., 0.], ground: true, ..Legs::default() };
            let who = start.spawn(&mut world, "walker", &format!("walker-{number}"), ())?;
            world.with(who, Member).with(who, place(&legs)).with(who, legs);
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
            let Some((who, _)) = self.world.all::<Owner>().find(|(_, owner)| owner.0 == *peer) else { continue };
            stride(self.world.get_mut(who).unwrap(), keys, step.tick);
            let Some(animator) = self.world.get_mut::<Animator>(who) else { continue };
            if ["all", "other"].contains(&animator.graph.as_str()) {
                animator.set("block", keys.act == BLOCK);
            }
            match keys.act {
                WAVE | CHEER => animator.play_once_on("chest", "wave", 0.1),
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
        plan.prefab::<Member>("walker").sample::<Transform>();
        plan.predict::<Member, Legs>(stride, place);
        // Only the second player does it.
        plan.cue::<u8>(
            |keys| (keys.act == CHEER).then_some(2),
            |game, peer| {
                let figure = game.of(peer.into());
                game.world.get_mut::<Animator>(figure).unwrap().play_once_on("chest", "wave", 0.1);
            },
        );
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world(), clips: Clips::Leaves, busy: false })
    }
    fn input(&self, _: PeerId, c: &Controls) -> Keys {
        let on = |key| i8::from(c.held(key));
        let act = [("e", WAVE), ("h", STUMBLE), ("b", BUMP), ("n", HOP), ("c", CHEER)]
            .map(|(key, act)| (c.pressed(key), act));
        let act = [(c.held("g"), BLOCK)].iter().chain(&act).find(|(on, _)| *on).map_or(0, |(_, act)| *act);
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
    std::fs::write(assets.join("animations/other.toml"), GRAPH)?;
    let layers: String = (10..43).map(|number| format!("[layers.{number}]\nmask = 'chest'\n")).collect();
    std::fs::write(assets.join("animations/many.toml"), format!("[states.go]\nclip = 'idle'\n{layers}"))?;
    let model = concat!(env!("CARGO_MANIFEST_DIR"), "/../animation/assets/mannequin.glb");
    std::fs::copy(model, assets.join("person.glb"))?;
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
    let mut speeds = BTreeMap::new();
    // What it does, and since which tick, on the host and on the guest.
    let mut done: [Vec<(String, bool, u64)>; 2] = Default::default();
    let mut worst = 0_f64;
    for tick in 0..420 {
        match tick {
            0 => room.net.hold(2, "w")?,
            120 => room.net.hold(2, "shift")?,
            200 => room.net.press(2, "space")?,
            300 => room.net.press(2, "e")?,
            _ => &mut room.net,
        };
        room.net.step(1)?;
        let times = [room.net.tick().0, room.shown(3)?];
        for (peer, (done, now)) in [1, 3].into_iter().zip(done.iter_mut().zip(times)) {
            let animator = room.animator(peer, 2)?;
            let (state, waves) = (&animator.state, animator.does("wave"));
            if done.last().is_none_or(|last| (&last.0, last.1) != (state, waves)) {
                done.push((state.clone(), waves, now));
            }
        }
        let speed = |peer| -> Result<_> { Ok(room.animator(peer, 2)?.parameters["speed"].number()) };
        speeds.insert(times[0], speed(1)?);
        if (60..115).contains(&tick) || (160..420).contains(&tick) {
            worst = worst.max((speed(3)? / speeds[&times[1]] - 1.).abs());
        }
    }
    let seen = |done: &[(String, bool, u64)]| done.iter().map(|(state, waves, _)| (state.clone(), *waves)).collect();
    let [host, guest]: [Vec<_>; 2] = [seen(&done[0]), seen(&done[1])];
    let all = [("ground", false), ("jump", false), ("fall", false), ("ground", false), ("ground", true)];
    assert_eq!(host[..5], all.map(|(state, waves)| (state.to_owned(), waves)));
    assert_eq!(host, guest);
    let late = done[0].iter().zip(&done[1]).skip(1).map(|(host, guest)| guest.2.abs_diff(host.2));
    let late: Vec<_> = late.collect();
    eprintln!("the speed is {:.2} % off at worst, and the changes come {late:?} ticks late", worst * 100.);
    assert!(worst < 0.05, "{worst}");
    assert!(late.iter().all(|&late| late <= 6), "{late:?}");
    room.net.check()
}

/// Who is back within 8 ticks has not left the ground for others. Who stays away longer left it when they did.
#[test]
fn a_bump_costs_nothing_and_a_hop_comes_with_the_tick_in_which_it_began() -> Result {
    for (key, ticks, told) in [("b", 7, false), ("n", 13, true)] {
        let mut room = Room::new(PERSON, 3, Conditions::default())?;
        room.net.hold(2, "w")?.step(60)?;
        let before = room.net.stats(3)?.reliable_to_guest;
        let time = |room: &Room, peer| -> Result<_> {
            let animator = room.animator(peer, 2)?;
            Ok(animator.current().filter(|_| animator.state == "jump").map(|now| now.time))
        };
        let (mut off, mut host, mut guest) = (0, BTreeMap::new(), Vec::new());
        for tick in 0..90 {
            if tick % 30 == 0 {
                room.net.press(2, key)?;
            }
            room.net.step(1)?;
            let game = room.net.peer(1)?.game();
            off += i32::from(!game.world.get::<Legs>(game.of(2)).unwrap().ground);
            host.insert(room.net.tick().0, time(&room, 1)?);
            guest.extend(time(&room, 3)?.map(|time| (room.shown(3).unwrap(), time)));
        }
        let bytes = room.net.stats(3)?.reliable_to_guest - before;
        eprintln!("off the ground for {ticks} ticks, three times: {bytes} bytes, {} ticks shown", guest.len());
        assert_eq!(off, 3 * ticks);
        assert_eq!((bytes > 0, !guest.is_empty()), (told, told));
        for (tick, time) in guest {
            assert!((host[&tick].expect("the host was on the ground") - time).abs() < 0.001, "{time} at {tick}");
        }
    }
    Ok(())
}

/// Metres that a foot slides over the ground each time it stands there.
fn slides(path: &[[Vec3; 2]]) -> f64 {
    let (mut way, mut steps) = (0., 0);
    for foot in [0, 1] {
        let least = path.iter().map(|feet| feet[foot].y).fold(f32::MAX, f32::min);
        let stands = |feet: &[Vec3; 2]| feet[foot].y < least + 0.01;
        for pair in path.windows(2).filter(|pair| stands(&pair[1])) {
            steps += usize::from(!stands(&pair[0]));
            let step = pair[1][foot] - pair[0][foot];
            way += if stands(&pair[0]) { f64::from(step.x.hypot(step.z)) } else { 0. };
        }
    }
    assert!(steps > 10);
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
fn the_own_figure_runs_at_once_and_waves_after_the_host() -> Result {
    let mut room = Room::new(PERSON, 2, Conditions { delay_ms: 100, ..Default::default() })?;
    room.net.step(60)?.hold(2, "w")?.step(8)?;
    assert!(room.animator(2, 2)?.parameters["speed"].number() > 1.);
    assert_eq!(room.animator(1, 2)?.parameters["speed"].number(), 0.);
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

/// Two waves, the second before the first is over. The host does not begin again what the own player sees already.
#[test]
fn the_own_figure_begins_each_wave_once() -> Result {
    for (key, wanted) in [("c", [0..3, 30..33]), ("e", [10..20, 40..50])] {
        let mut room = Room::new(PERSON, 2, Conditions { delay_ms: 100, ..Default::default() })?;
        room.net.step(60)?;
        let (mut starts, mut before) = (Vec::new(), f64::INFINITY);
        for tick in 0..120 {
            if tick == 0 || tick == 30 {
                room.net.press(2, key)?;
            }
            room.net.step(1)?;
            let layer = room.animator(2, 2)?.layers.get("chest").and_then(|track| track.playing.last());
            if let Some(now) = layer.filter(|now| now.state == "wave").map(|now| now.seconds) {
                starts.extend((now < before).then_some(tick));
                before = now;
            }
        }
        let right = starts.len() == 2 && starts.iter().zip(&wanted).all(|(tick, wanted)| wanted.contains(tick));
        assert!(right, "{key} at 0 and 30 begins at {starts:?}");
    }
    Ok(())
}

/// The game gives everybody a new figure while the host keeps its state. No message comes with it.
#[test]
fn a_new_animator_shows_what_the_host_shows() -> Result {
    let mut room = Room::new(ALL, 3, Conditions::default())?;
    room.net.step(30)?.hold(2, "g")?.step(30)?;
    for (model, graph) in [("mannequin", "all"), ("mannequin", "other"), ("person.glb", "other")] {
        for peer in [1, 2, 3] {
            let game = room.net.player(peer)?.game_mut();
            let who = game.of(2);
            game.world.insert(who, Animator::with_graph(model, graph));
        }
        room.net.step(30)?;
        for peer in [1, 2, 3] {
            let shows = room.animator(peer, 2)?;
            let all = [&shows.model, &shows.graph, &shows.state].map(|name| name.as_str());
            assert_eq!(all, [model, graph, "guard"], "player {peer}");
        }
    }
    room.net.check()
}

/// What the guests cannot get is told to the host, once, and nobody loses the room.
#[test]
fn a_figure_with_more_than_thirty_two_layers_shows_the_first_of_them() -> Result {
    for count in [32, 33] {
        let mut room = Room::new("animator = { model = 'mannequin', graph = 'many' }", 3, Conditions::default())?;
        room.net.step(30)?;
        let game = room.net.player(1)?.game_mut();
        let who = game.of(2);
        for number in 10..10 + count {
            game.world.get_mut::<Animator>(who).unwrap().play_on(&number.to_string(), "go", 0.1);
        }
        room.net.step(60)?;
        for peer in [2, 3] {
            let all = &room.animator(peer, 2)?.layers;
            let layers: Vec<_> = all.iter().filter(|(_, track)| track.state == "go").map(|(name, _)| name).collect();
            assert!(
                layers.into_iter().eq(&(10..42).map(|number| number.to_string()).collect::<Vec<_>>()),
                "player {peer}"
            );
        }
        let log = room.net.peer(1)?.host.session.log(Tick(0));
        let told = log.iter().filter(|(_, event)| event.to_string().contains("more than 32 layers")).count();
        assert_eq!(told, usize::from(count == 33), "{log:?}");
        room.net.check()?;
    }
    Ok(())
}

/// Anybody can write any name into an animator. One that no message can hold is left out and told once, and all stay.
#[test]
fn a_name_that_no_message_can_hold_is_left_out() -> Result {
    let mut room = Room::new("animator = { model = 'mannequin', graph = 'many' }", 3, Conditions::default())?;
    room.net.step(30)?;
    let (longest, longer, long) = ("n".repeat(256), "n".repeat(257), "\u{e9}".repeat(40_000));
    let game = room.net.player(HOST)?.game_mut();
    let who = game.of(2);
    let animator = game.world.get_mut::<Animator>(who).unwrap();
    for layer in ["10", "", longest.as_str(), longer.as_str(), long.as_str()] {
        animator.play_on(layer, "go", 0.1);
    }
    animator.play_on("11", &long, 0.1);
    room.net.step(60)?;
    let late = room.net.join(Network::default())?;
    room.net.step(60)?;
    for peer in [2, 3, late] {
        let all = &room.animator(peer, 2)?.layers;
        let layers: Vec<_> = all.iter().filter(|(_, track)| !track.state.is_empty()).map(|(name, _)| name).collect();
        assert_eq!(layers, ["10", longest.as_str()], "player {peer}");
    }
    let told = |room: &Room| -> Result<usize> {
        let log = room.net.peer(HOST)?.host.session.log(Tick(0));
        Ok(log.iter().filter(|(_, event)| event.to_string().contains("more than 256 bytes")).count())
    };
    assert_eq!(told(&room)?, 1);

    // The same for the whole body. The next state comes as always.
    let play = |room: &mut Room, state: &str| -> Result {
        let game = room.net.player(HOST)?.game_mut();
        game.world.get_mut::<Animator>(who).unwrap().play(state, 0.1);
        room.net.step(60)?;
        Ok(())
    };
    play(&mut room, &long)?;
    for peer in [3, late] {
        assert!(room.animator(peer, 2)?.state.is_empty(), "player {peer}");
    }
    play(&mut room, "go")?;
    for peer in [3, late] {
        assert_eq!(room.animator(peer, 2)?.state, "go", "player {peer}");
    }
    assert_eq!(told(&room)?, 1);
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
        let guest = room.net.player(3)?;
        let (seen, label) = (guest.inspect()?, guest.game().world.label(guest.game().of(2)));
        let one = seen["figures"].as_array().unwrap().iter().find(|one| one["entity"] == label.as_str());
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

/// How many figures show that they run.
fn running(world: &World) -> usize {
    world.all::<Animator>().filter(|(_, shows)| shows.parameters["speed"].number() > 3.).count()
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
        if busy && !animator.is_empty() {
            assert_eq!(running(&room.net.peer(2)?.game().world), usize::from(BUSY));
        }
        Ok((after.to_guest.bytes - before.to_guest.bytes, after.reliable_to_guest - before.reliable_to_guest))
    };
    let still = [bytes("", false)?, bytes(PERSON, false)?];
    assert_eq!(still[0], still[1]);
    let busy = [bytes("", true)?, bytes(PERSON, true)?];
    eprintln!("in 10 seconds {busy:?} bytes of datagrams and reliable ones, still {still:?}");
    assert_eq!(busy[0].0, busy[1].0);
    Ok(())
}

/// A change that has no space waits, counts, and comes as what is true then.
#[test]
fn what_a_figure_does_waits_for_space_like_every_other_change() -> Result {
    let mut room = Room::new(PERSON, 3, Conditions::default())?;
    room.net.step(30)?.narrow(3, Some((0, 10)))?.press(2, "space")?.step(20)?;
    assert_eq!(room.animator(1, 2)?.state, "jump");
    assert_eq!((room.net.stats(3)?.waiting_roots, room.net.stats(2)?.waiting_roots), (1, 0));
    assert_eq!(room.animator(3, 2)?.state, "ground");
    room.net.narrow(3, None)?.step(1)?;
    assert_eq!(room.net.stats(3)?.waiting_roots, 0);
    room.net.step(8)?;
    let time = |peer| room.animator(peer, 2).unwrap().current().map(|now| (now.state.clone(), now.time)).unwrap();
    let [host, guest] = [time(1), time(3)];
    // As far as on the host at the tick that the guest shows, not from the start.
    assert!(host.0 == "jump" && guest.0 == "jump" && (0.05..0.15).contains(&(host.1 - guest.1)), "{host:?} {guest:?}");
    // Who has landed in the meantime sends that in one message, and nothing of the jump.
    room.net.step(60)?.narrow(3, Some((0, 10)))?.press(2, "space")?.step(90)?;
    let before = room.net.stats(3)?;
    room.net.narrow(3, None)?.step(1)?;
    let after = room.net.stats(3)?;
    let bytes = after.reliable_to_guest - before.reliable_to_guest;
    assert_eq!((before.waiting_roots, after.waiting_roots), (1, 0));
    assert!((1..60).contains(&bytes), "{bytes}");
    for _ in 0..30 {
        assert_eq!(room.net.step(1)?.peer(3)?.game().animator(2).state, "ground");
    }
    room.net.check()
}

/// Characters of the engine with physics, which also tells their graphs.
#[cfg(feature = "physics")]
mod hill {
    use super::*;
    use crate::physics::{Character, Collider, Physics};

    /// How many run up and down the stairs. No player has them.
    const RUN: usize = 10;

    #[derive(Clone, Reflect)]
    struct Hill {
        world: World,
        physics: Physics,
    }

    /// They walk through each other. Who can be pushed by another is not predicted.
    const BODY: &str = "collider = { shape.capsule = { radius = 0.3, height = 1.8 }, offset = [0, 0.9, 0], \
        layers = 'member', hits = '!member' }";

    /// Steps of 18 centimetres up to a height of 3.6 metres, and down again.
    fn stairs(world: &mut World) {
        let floor = world.spawn("floor");
        world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(80., 1., 80.)));
        for step in 0..40 {
            let high = (20 - (step - 20_i32).abs()) as f32 * 0.18;
            if high > 0. {
                let part = world.spawn("step");
                let place = Vec3::new(20., 0.5 * high, -4. - 0.3 * step as f32);
                world.with(part, Transform::at(place)).with(part, Collider::cuboid(Vec3::new(40., high, 0.3)));
            }
        }
    }
    fn drive(character: &mut Character, keys: &Keys, _: Tick) {
        character.walk = Vec3::FORWARD * (f64::from(keys.speed) * 1.4);
        character.jump = match keys {
            Keys { jump: true, .. } => 5.,
            Keys { act: STUMBLE, .. } => 1.6,
            _ => 0.,
        };
        character.crouch = (keys.act == BLOCK).then_some(1.);
    }

    impl Game for Hill {
        const NAME: &str = "hill";
        type Command = (PeerId, Keys);
        fn types(types: &mut Types) {
            types.add::<Member>().add::<Owner>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            stairs(&mut world);
            for number in 0..=RUN {
                let place = if number == 0 { Vec3::LEFT * 5. } else { Vec3::RIGHT * (2. * number as f64) };
                let who = start.spawn(&mut world, "walker", "", place + Vec3::UP * 0.02)?;
                world.with(who, Member).with(who, Character::default());
                if number == 0 {
                    world.insert(who, Owner(2));
                }
            }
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
            let keys = step.commands.iter().find(|(peer, _)| *peer == 2).map(|(_, keys)| keys.clone());
            let all: Vec<_> = self
                .world
                .all::<Transform>()
                .filter(|(who, _)| self.world.has::<Member>(*who))
                .map(|(e, t)| (e, *t))
                .collect();
            for (who, place) in all {
                let owned = self.world.has::<Owner>(who);
                let character = self.world.get_mut::<Character>(who).unwrap();
                if owned {
                    drive(character, &keys.clone().unwrap_or_default(), step.tick);
                } else if place.position.z < -18. || character.walk.z == 0. && place.position.z < -10. {
                    character.walk = Vec3::BACK * 4.;
                } else if place.position.z > -1. {
                    character.walk = Vec3::FORWARD * 4.;
                }
                // A body looks where it walks.
                let turn = if character.walk.z > 0. { std::f64::consts::PI } else { 0. };
                self.world.get_mut::<Transform>(who).unwrap().rotation = Quat::from_axis_angle(Vec3::UP, turn);
            }
            step.physics(&mut self.world, &mut self.physics);
        }
    }
    impl Multiplayer for Hill {
        type Input = Keys;
        type View = ();
        fn network(plan: &mut Plan<Self>) {
            plan.prefab::<Member>("walker").sample::<Transform>();
            plan.character::<Member>(|game| &game.physics, drive);
        }
        fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
            let mut world = start.world();
            stairs(&mut world);
            Ok(Self { world, physics: Physics::new() })
        }
        fn input(&self, _: PeerId, c: &Controls) -> Keys {
            let act =
                [(c.pressed("h"), STUMBLE), (c.held("g"), BLOCK)].iter().find(|(on, _)| *on).map_or(0, |(_, a)| *a);
            Keys { speed: i8::from(c.held("w")), turn: 0, jump: c.pressed("space"), act }
        }
        fn command(peer: PeerId, keys: Keys) -> Self::Command {
            (peer, keys)
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
    }

    fn room(animator: &str, players: usize, link: Conditions) -> Result<(tempfile::TempDir, NetPlay<Hill>)> {
        let dir = folder(&format!("{animator}\n{BODY}"))?;
        let network = Network { to_host: link, to_guest: link, lead: None };
        let room = NetPlay::from_play(Play::<Hill>::in_folder(dir.path(), 7, None)?, players, network)?;
        Ok((dir, room))
    }
    fn of(room: &NetPlay<Hill>, peer: PeerId) -> Result<&Animator> {
        let world = &room.peer(peer)?.game().world;
        Ok(world.get(world.first::<Owner>().unwrap().0).unwrap())
    }

    /// Its ground comes from the character that this guest predicts. The host shows the same later, and that is no news.
    #[test]
    fn the_own_character_jumps_at_once_and_only_once() -> Result {
        let (_dir, mut room) = room(PERSON, 3, Conditions { delay_ms: 100, ..Default::default() })?;
        room.step(60)?.hold(2, "w")?.step(8)?;
        let (speed, stats) = (of(&room, 2)?.parameters["speed"].number(), room.stats(2)?);
        assert!(speed > 0.5, "{speed} {} {:?}", stats.unsupported, stats.prediction);
        for (key, all) in [("space", &["ground", "jump", "fall", "ground"][..]), ("h", &["ground", "jump", "ground"])] {
            let mut states = vec![of(&room, 2)?.state.clone()];
            room.press(2, key)?;
            for tick in 0..150 {
                room.step(1)?;
                let now = &of(&room, 2)?.state;
                if states.last() != Some(now) {
                    assert!(states.len() > 1 || tick < 4, "{key} after {tick} ticks");
                    states.push(now.clone());
                }
            }
            assert_eq!(states, all, "{key}");
        }
        room.check()
    }

    #[test]
    fn a_guest_sees_another_player_crouch() -> Result {
        let graph = "animator = { model = 'mannequin', graph = 'low' }";
        let (dir, _) = room(graph, 2, Conditions::default())?;
        let low = "[parameters]\ncrouched = 'told'\n[states.stand]\nclip = 'idle'\n[states.sneak]\nclip = 'walk'\n\
            [[transitions]]\nfrom = 'stand'\nto = 'sneak'\nwhen = 'crouched'\n\
            [[transitions]]\nfrom = 'sneak'\nto = 'stand'\nwhen = 'not crouched'";
        std::fs::write(dir.path().join("assets/animations/low.toml"), low)?;
        let mut room = NetPlay::from_play(Play::<Hill>::in_folder(dir.path(), 7, None)?, 3, Network::default())?;
        for state in ["stand", "sneak", "stand"] {
            room.step(30)?;
            assert_eq!([1, 2, 3].map(|peer| of(&room, peer).unwrap().state.clone()), [state; 3]);
            if state == "stand" {
                room.hold(2, "g")?
            } else {
                room.release(2, "g")?
            };
        }
        Ok(())
    }

    /// A character keeps the ground on stairs, or gets it back before its guests hear of it.
    #[test]
    fn figures_that_run_up_and_down_the_stairs_cost_nothing_more() -> Result {
        let reliable = |animator: &str| -> Result<_> {
            let (_dir, mut room) = room(animator, 2, Conditions::default())?;
            room.step(60)?;
            let before = room.stats(2)?;
            let mut losses = Vec::new();
            let mut off = BTreeMap::new();
            let mut high = 0_f64;
            for _ in 0..600 {
                room.step(1)?;
                for (who, character) in room.peer(1)?.game().world.all::<Character>() {
                    high = high.max(room.peer(1)?.game().world.get::<Transform>(who).unwrap().position.y());
                    let ticks = off.entry(who).or_insert(0);
                    if character.on_ground && *ticks > 0 {
                        losses.push(*ticks);
                    }
                    *ticks = if character.on_ground { 0 } else { *ticks + 1 };
                }
            }
            assert!(high > 3., "nobody went up: {high}");
            let runs = running(&room.peer(2)?.game().world);
            assert_eq!(runs, if animator.is_empty() { 0 } else { RUN });
            let after = room.stats(2)?;
            let bytes =
                (after.to_guest.bytes - before.to_guest.bytes, after.reliable_to_guest - before.reliable_to_guest);
            Ok((bytes, losses))
        };
        let (plain, _) = reliable("")?;
        let (shown, losses) = reliable(PERSON)?;
        eprintln!(
            "in 10 seconds {plain:?} bytes without figures and {shown:?} with ten, off the ground for {losses:?} ticks"
        );
        assert_eq!(plain.0, shown.0);
        Ok(())
    }
}
