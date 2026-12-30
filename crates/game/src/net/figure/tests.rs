use super::*;
use agentengine_animation::{Doll, DollPhase};
use agentengine_world::Transform;
use std::time::Instant;

/// A message as a host could send it: a state with its age and whether it ends, and layers.
fn message(age: u16, body: (&str, bool), layers: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    1u16.write(&mut out).unwrap();
    // On the ground, and the graph does not ask for more.
    3u8.write(&mut out).unwrap();
    let mut slot = |name: Option<&str>, state: &str, once: bool| {
        name.into_iter().chain([state]).for_each(|text| put(&mut out, text.as_bytes()).unwrap());
        once.write(&mut out).unwrap();
        [100, age].iter().for_each(|number| number.write(&mut out).unwrap());
    };
    slot(None, body.0, body.1);
    layers.iter().for_each(|(name, state)| slot(Some(name), state, true));
    out
}

/// One figure of another player on a guest without a room.
struct Alone {
    world: World,
    library: Library,
    figure: Entity,
    track: BTreeMap<NetId, Track>,
    followers: BTreeMap<Entity, Follower>,
    tick: u64,
    velocity: Vec3,
}
impl Alone {
    fn new() -> Self {
        let mut world = World::new();
        let figure = world.spawn("other");
        world.with(figure, Animator::with_graph("mannequin", "person")).with(figure, Transform::default());
        let library = Library::new(Default::default());
        let mut alone = Self {
            world,
            library,
            figure,
            track: BTreeMap::new(),
            followers: BTreeMap::new(),
            tick: 100_000,
            velocity: Vec3::FORWARD * 1.4,
        };
        assert!(alone.step(Some(message(1, ("ground", false), &[]))).unwrap().is_empty());
        alone
    }
    fn step(&mut self, message: Option<Vec<u8>>) -> Result<Vec<Fault>> {
        self.tick += 1;
        if let Some(message) = message {
            self.track.entry(1).or_default().read(Tick(self.tick), &message)?;
        }
        let way = Move { velocity: self.velocity, ..Move::new(1, Quat::IDENTITY) };
        let moves = BTreeMap::from([(self.figure, way)]);
        let Self { world, library, track, followers, tick, .. } = self;
        Ok(show(followers, track, &moves, world, library, *tick, *tick))
    }
    fn animator(&self) -> &Animator {
        self.world.get(self.figure).unwrap()
    }
}

#[test]
fn a_state_or_a_layer_that_the_guest_does_not_have_is_told_and_the_next_one_comes() -> Result {
    for (body, layers, name) in [("fly", &[][..], "fly"), ("ground", &[("tail", "wave")], "tail")] {
        let mut alone = Alone::new();
        let faults = alone.step(Some(message(1, (body, false), layers)))?;
        assert!(faults.len() == 1 && faults[0].to_string().contains(name), "{faults:?}");
        assert!(faults[0].to_string().contains("other") && !faults[0].fix.is_empty(), "{faults:?}");
        for _ in 0..60 {
            alone.step(None)?;
        }
        alone.step(Some(message(1, ("ground", false), &[("chest", "wave")])))?;
        for _ in 0..30 {
            alone.step(None)?;
        }
        // The one that nobody knows has faded away.
        assert!(alone.step(None)?.is_empty());
        assert!(alone.animator().does("wave") && alone.animator().state == "ground");
    }
    Ok(())
}

/// The oldest age that a message can have. Such a wave is at its end, and nothing between happens here.
#[test]
fn a_state_of_eighteen_minutes_is_taken_over_in_one_step() -> Result {
    let mut alone = Alone::new();
    let begin = Instant::now();
    for _ in 0..100 {
        assert!(alone.step(Some(message(u16::MAX, ("walk", false), &[("chest", "wave")])))?.is_empty());
        assert!(alone.animator().fired.len() <= 1, "{:?}", alone.animator().fired);
        assert!(alone.animator().playing.len() <= 6);
        let wave = alone.animator().layers["chest"].playing.last().unwrap();
        // It is where it should be, and fades in from now on.
        assert!((wave.time - 65535. / 60.).abs() < 0.03 && wave.seconds < 0.02, "{wave:?}");
        alone.step(Some(message(1, ("ground", false), &[])))?;
    }
    eprintln!("a change of an age of 65,535 ticks and one of an age of one take {:?}", begin.elapsed() / 100);
    alone.step(None)?;
    assert_eq!(alone.animator().state, "ground");
    Ok(())
}

/// The most that a joint moves in one tick after a change that comes `late`, over the moments of a stride. Then where the
/// new clip is in the end, and how far it goes in a tick.
fn change(from: &str, to: &str, late: u64, tell: impl Fn(&mut Alone, u64) -> Result) -> Result<(f64, [f64; 2])> {
    let joints = |alone: &Alone| {
        let library = alone.library.figures();
        let pose = library.pose(&alone.world, alone.figure).unwrap();
        pose.places(&library.rig("mannequin").unwrap().skeleton)
    };
    let (mut most, mut end) = (0_f64, [0.; 2]);
    for moment in 0..8 {
        let mut alone = Alone::new();
        alone.step(Some(message(1, (from, false), &[])))?;
        for _ in 0..40 + 7 * moment {
            alone.step(None)?;
        }
        tell(&mut alone, late)?;
        for _ in 0..30 {
            let before = joints(&alone);
            assert!(alone.step(None)?.is_empty());
            let ways = before.iter().zip(joints(&alone)).map(|(a, b)| a.origin.distance_to(b.origin));
            most = ways.fold(most, f64::max);
            let phase = alone.animator().current().unwrap().phase;
            end = [phase, (phase - end[0]).rem_euclid(1.)];
        }
        assert_eq!(alone.animator().state, to);
    }
    Ok((most, end))
}

fn no_jump(from: &str, to: &str, tell: impl Fn(&mut Alone, u64) -> Result) -> Result {
    let (usual, [phase, pace]) = change(from, to, 0, &tell)?;
    for late in [8, 16, 30] {
        let (most, [now, _]) = change(from, to, late, &tell)?;
        let what = format!("{from} to {to}, {late} ticks late: {most:.3} m in a tick, and {usual:.3} m without delay");
        eprintln!("{what}");
        assert!(most < 1.5 * usual, "{what}");
        // Who sets off or stands still is as far in the clip as on the host. From a run to a walk the feet just go on.
        let ahead = if [from, to].contains(&"idle") { late as f64 * pace } else { 0. };
        let off = (now - phase - ahead + 0.5).rem_euclid(1.) - 0.5;
        assert!(off.abs() < 0.01, "{what}, {off} of a cycle beside it");
    }
    Ok(())
}

#[test]
fn a_message_that_comes_late_makes_no_figure_jump() -> Result {
    for (from, to) in [("run", "walk"), ("walk", "run"), ("run", "idle"), ("idle", "walk")] {
        no_jump(from, to, |alone, late| {
            let sent = Tick(alone.tick + 1 - late);
            alone.track.entry(1).or_default().read(sent, &message(1, (to, false), &[]))
        })?;
    }
    Ok(())
}

#[test]
fn a_message_that_is_lost_makes_no_figure_jump_when_the_next_one_comes() -> Result {
    for (from, to) in [("run", "walk"), ("walk", "run"), ("run", "idle"), ("idle", "walk")] {
        // The next one is new itself and tells of a state that has begun some time before.
        no_jump(from, to, |alone, late| {
            let told = message(late as u16 + 1, (to, false), &[]);
            alone.track.entry(1).or_default().read(Tick(alone.tick + 1), &told)
        })?;
    }
    Ok(())
}

#[test]
fn a_figure_that_lies_there_goes_on_below_its_fall() -> Result {
    let mut alone = Alone::new();
    let doll = Doll { phase: DollPhase::Lying, plan: 7, ..Doll::default() };
    alone.world.insert(alone.figure, doll.clone());
    alone.step(Some(message(1, ("jump", true), &[("chest", "wave")])))?;
    for _ in 0..5 {
        alone.step(None)?;
    }
    assert_eq!(alone.world.get::<Doll>(alone.figure), Some(&doll));
    assert!(alone.animator().does("wave") && alone.animator().state == "jump");
    assert!(alone.world.get::<Transform>(alone.figure) == Some(&Transform::default()));
    Ok(())
}

/// A figure in a state with recordings. The host tells the state and not the frame.
fn recorded(folder: &std::path::Path, lead: &str, parameters: &str) -> Alone {
    let write = |name: &str, text: &str| {
        let path = folder.join("assets").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("motions/steps.toml", "from = ['mannequin#idle', 'mannequin#walk']\n");
    crate::matching::cook_motions(folder, "steps").unwrap();
    let graph = format!(
        "start = 'move'\n{parameters}[states.move]\nmatch = 'steps'\nlead = '{lead}'\n\
         [states.run]\nclip = 'run'\n"
    );
    write("animations/person.toml", &graph);
    let mut alone = Alone { library: Library::new(folder.into()), ..Alone::new() };
    alone.world.insert(alone.figure, Animator::with_graph("mannequin", "person"));
    alone.followers.clear();
    alone.track.clear();
    alone
}

#[test]
fn a_figure_from_recordings_chooses_its_steps_on_a_guest_by_how_it_goes() -> Result {
    let folder = tempfile::tempdir().unwrap();
    let speed = "[parameters]\nspeed = 0.0\n";
    for (lead, parameters) in [("game", ""), ("clip", ""), ("game", speed), ("clip", speed)] {
        let [mut alone, mut calm] = [0; 2].map(|_| recorded(folder.path(), lead, parameters));
        let shown = |alone: &Alone| alone.library.figures().pose(&alone.world, alone.figure).unwrap();
        let rest = alone.library.figures().rig("mannequin").unwrap().skeleton.rest.clone();
        let mut age = 0;
        for (speed, clip) in [(1.4, "mannequin#walk"), (0., "mannequin#idle")] {
            // A figure remembers the last wish that it looked for.
            let (mut last, mut looked) = (None, 0);
            for tick in 0..240 {
                age += 1;
                for alone in [&mut alone, &mut calm] {
                    // Places that came over a network give no even speed.
                    alone.velocity = Vec3::FORWARD * speed * (1. + 0.01 * f64::from(tick % 3));
                }
                // Told again and again, with the same start.
                assert!(alone.step((tick % 10 == 0).then(|| message(age, ("move", false), &[])))?.is_empty());
                assert!(calm.step((age == 1).then(|| message(age, ("move", false), &[])))?.is_empty());
                assert_eq!(shown(&alone), shown(&calm), "{lead}: {tick}");
                let now = alone.animator().current().unwrap().at;
                looked += usize::from(last.replace(now) != Some(now));
            }
            let playing = alone.animator().current().unwrap();
            assert!((playing.seconds - f64::from(age) / 60.).abs() < 0.02, "{lead}: {playing:?}");
            let library = alone.library.figures();
            let cut = playing.cuts.last().unwrap();
            assert_eq!(library.motions("steps").unwrap().clips[usize::from(cut.clip)].name, clip, "{lead}");
            assert!(looked <= 40, "{lead}: {looked} times in 240 ticks");
            assert!(shown(&alone) != rest);
        }
        assert!(alone.world.get::<Transform>(alone.figure) == Some(&Transform::default()), "the host has the place");
        // One that grows out of nothing has no speed of its own size.
        alone.velocity = Vec3::FORWARD * 1.4;
        for size in [0., 1.] {
            alone.world.get_mut::<Transform>(alone.figure).unwrap().scale = Vec3::ONE * size;
            for _ in 0..30 {
                assert!(alone.step(None)?.is_empty());
                assert!(shown(&alone).bones.iter().all(|bone| bone.position.is_finite()), "{lead}: {size}");
                assert!(alone.animator().current().unwrap().at.iter().all(|part| part.is_finite()), "{lead}: {size}");
            }
        }
        alone.step(Some(message(1, ("run", false), &[])))?;
        for _ in 0..30 {
            assert!(alone.step(None)?.is_empty());
        }
        assert_eq!(alone.animator().state, "run");
    }
    Ok(())
}

#[test]
fn a_broken_message_changes_nothing() -> Result {
    let whole = message(1, ("ground", false), &[("chest", "wave")]);
    let mut track = Track::default();
    for length in 0..whole.len() {
        // What ends behind the state of the body is a whole message without layers.
        assert_eq!(track.read(Tick(9), &whole[..length]).is_ok(), length == message(1, ("ground", false), &[]).len());
    }
    let twice = message(1, ("ground", false), &[("chest", "wave"), ("chest", "wave")]);
    let strange = [&whole[..2], &[1], &whole[3..]].concat();
    for bytes in [twice, strange, message(1, ("ground", false), &[("", "wave")])] {
        assert!(track.read(Tick(9), &bytes).is_err());
    }
    for tick in 0..100 {
        track.read(Tick(tick), &whole)?;
    }
    assert_eq!(track.0.len(), 32);
    Ok(())
}

/// The time that a figure takes grows with the square of its layers.
#[test]
fn a_message_with_too_many_layers_is_refused() {
    let names: Vec<_> = (0..33).map(|number| number.to_string()).collect();
    let layers: Vec<_> = names.iter().map(|name| (name.as_str(), "wave")).collect();
    for (count, right) in [(32, true), (33, false)] {
        let bytes = message(1, ("ground", false), &layers[..count]);
        assert_eq!(Track::default().read(Tick(9), &bytes).is_ok(), right, "{count}");
    }
}

#[test]
fn a_way_without_a_finite_length_has_no_speed() {
    let at = |far: f32| (Vec3::new(far, 0., far), Quat::IDENTITY);
    for (far, speed) in [(1., true), (1e20, false), (3e38, false)] {
        let velocity = Move::new(1, Quat::IDENTITY).between(at(-far), at(far), 3).velocity;
        assert!(velocity.is_finite() && (velocity != Vec3::ZERO) == speed, "{far}: {velocity:?}");
    }
}
