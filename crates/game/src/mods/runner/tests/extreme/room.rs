//! The same values at the host of a room. A guest has no say in them, so it has to stay whatever they are, and somebody who
//! comes later has to get in.
use super::*;
use crate::net::{HOST, Multiplayer, NetPlay, Network, Owner, PeerId, Plan};
use crate::physics::Joint;

/// What a guest sees of `thing`, `bare` and `eye`, of `hero`, and of `flat`.
#[derive(Clone, Default, Reflect, Component)]
struct Prop;
#[derive(Clone, Default, Reflect, Component)]
struct Actor;
#[derive(Clone, Default, Reflect, Component)]
struct Sheet;

/// As `Stage`, but without a map, for nothing in a cell of one can be sent.
#[derive(Clone, Reflect)]
struct Fair {
    world: World,
    physics: Physics,
    flat: Physics2,
    walks: Navigation,
    ways: Navigation2,
}
impl Fair {
    fn with(world: World) -> Self {
        Self {
            world,
            physics: Physics::new(),
            flat: Physics2::new(),
            walks: Navigation::default(),
            ways: Navigation2::default(),
        }
    }
}
impl Game for Fair {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        let does = &["write:world/*/*/**", "spawn:*"];
        settings.mods = crate::Mods { files: true, code: true, reads: &["**"], does, ..crate::Mods::off() };
        settings.mods.bodies = 192;
    }
    fn types(types: &mut Types) {
        crate::physics::types(types);
        agentengine_scene::map::types(types);
        types.add::<Prop>().add::<Actor>().add::<Sheet>().add::<Owner>().add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.load("base")?;
        for name in ["thing", "bare", "eye"] {
            let one = world.find(name).unwrap();
            world.insert(one, Prop);
        }
        let (hero, flat) = (world.find("hero").unwrap(), world.find("flat").unwrap());
        world.insert(hero, Actor);
        world.insert(flat, Sheet);
        Ok(Self::with(world))
    }
    fn step(&mut self, step: &mut Step<()>) {
        let world = &mut self.world;
        step.navigate(world, &mut self.walks, &mut self.physics);
        step.navigate2(world, &mut self.ways);
        step.physics(world, &mut self.physics);
        step.physics2(world, &mut self.flat);
        step.animate(world);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}
impl Multiplayer for Fair {
    type Input = ();
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Prop>()
            .reference::<Joint>(|joint| joint.to, |to| Joint { to, ..Joint::default() })
            .sample::<Transform>();
        plan.prefab::<Actor>("actor").sample::<Transform>();
        plan.entity::<Sheet>().sample::<Transform2>();
    }
    fn input(&self, _: PeerId, _: &Controls) {}
    fn command(_: PeerId, _: ()) {}
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self::with(start.world()))
    }
}

struct Rooms {
    values: Values,
    now: Now,
    game: Fair,
    base: Base,
    /// How often the host has had a rotation of another length than one.
    odd: usize,
    _root: TempDir,
}
impl Rooms {
    fn new(seed: u64, now: Now) -> Self {
        let root = folder();
        let actor = "spawned = true\nactor = {}\ntransform = {}\nanimator = { model = 'mannequin' }";
        for (path, text) in [("scenes/base.toml", BASE), ("prefabs/actor.toml", actor)] {
            let file = root.path().join("assets").join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        install(root.path(), "lamps", "", &fixed(json!([]), json!(1)));
        let active = vec![Choice::with_code("lamps")];
        let play = Play::<Fair>::with_mods(root.path(), 1, None, &Selection { active }).unwrap();
        let (game, base) = (play.game().clone(), play.host.session.base().clone());
        let values = Values::new(seed, &base, &game.world, With::ALL[0]);
        Self { values, now, game, base, odd: 0, _root: root }
    }

    /// If somebody waits too long or is thrown out, this is what came last.
    fn says(&self, what: String) {
        *self.now.lock().unwrap() = (Instant::now(), LIMIT, what);
    }

    /// A room of its own, with a guest nearby and one on a slow link. Two more come while the values are extreme.
    fn round(&mut self, round: usize) {
        let acts = self.values.acts(round);
        self.says(format!("the beginning of round {round}"));
        let session = Session::around(self.game.clone(), self.base.clone(), Settings::of::<Fair>()).unwrap();
        let mut host = Play::from_session(session);
        host.host.session.loud = false;
        host.host.session.run_mods(&["lamps".to_owned()], Box::new(acts.script("world")));
        let mut room = NetPlay::from_play(host, 2, Network::default()).unwrap();
        room.join(Network::rtt(60)).unwrap();
        room.step(1).unwrap();
        for (at, (path, value)) in acts.all.iter().enumerate() {
            let what = self.values.said(round, path, value);
            self.says(what.clone());
            room.step(1).unwrap();
            let world = &room.peer(HOST).unwrap().game().world;
            if at == 0 {
                let has = |one: &&str| {
                    let one = world.find(one).unwrap();
                    if path == "parent" { world.parent(one).is_some() } else { world.component(one, path).is_some() }
                };
                assert!(TARGETS.iter().any(has), "nobody has got `{path}`: {:?}", room.peer(HOST).unwrap().log());
            }
            let bare = world.get::<Transform>(world.find("bare").unwrap());
            self.odd += usize::from(bare.is_some_and(|at| !at.rotation.is_normalized()));
            sees(&room, 2);
            if [acts.by_part, acts.whole].contains(&(at + 1)) {
                self.says(format!("somebody who comes after {what}"));
                let late = room.join(Network::default()).unwrap();
                sees(&room, late);
            }
        }
        // Nobody writes now, and the last samples arrive on the slow link too.
        self.says(format!("the end of round {round}"));
        room.step(20).unwrap();
        assert_eq!(room.peers().count(), 5, "all are still there");
        room.peers().filter(|&peer| peer != HOST).for_each(|peer| sees(&room, peer));
    }
}

/// This guest has all five, and can use how they are turned. Only one whose place is no number at the host can be missing.
fn sees(room: &NetPlay<Fair>, guest: PeerId) {
    let host = &room.peer(HOST).unwrap().game().world;
    let own = &room.peer(guest).unwrap().game().world;
    for name in TARGETS {
        let there = host.find(name).unwrap();
        let Some(one) = room.entity(guest, room.id(there).unwrap()) else {
            let solid = host.get::<Transform>(there).is_none_or(|at| at.position.is_finite() && at.scale.is_finite());
            let flat = host
                .get::<Transform2>(there)
                .is_none_or(|at| at.position.is_finite() && at.scale.is_finite() && at.degrees.is_finite());
            assert!(!solid || !flat, "player {guest} has no `{name}`");
            continue;
        };
        let turned = own.get::<Transform>(one).map(|at| at.rotation);
        assert!(turned.is_none_or(|turn| turn.is_normalized()), "`{name}` of player {guest}: {turned:?}");
    }
}

fn all(seed: u64, rounds: impl FnOnce(&Values) -> Vec<usize> + Send + 'static) {
    let now: Now = Arc::new(Mutex::new((Instant::now(), LIMIT, "the first game".into())));
    let own = now.clone();
    watched(&now, move || {
        let mut all = Rooms::new(seed, own);
        let rounds = rounds(&all.values);
        rounds.iter().for_each(|round| all.round(*round));
        // One round alone can have none.
        assert!(rounds.len() == 1 || all.odd > 0, "no rotation had another length than one");
    });
}

/// Each component once and some by chance, and what is sent of each guest with all kinds of values.
#[test]
fn whatever_fits_a_component_the_guests_stay_and_others_get_in() {
    all(1, |values| {
        let count = values.names.len();
        let sent = ["transform", "transform2", "animator", "joint"];
        let sent = sent.map(|name| values.names.iter().position(|(own, _)| *own == name).unwrap());
        let more = (1..PASSES).flat_map(|pass| sent.map(|at| pass * count + at));
        (0..count).chain(more).chain(PASSES * count..PASSES * count + count / 2).collect()
    });
}

/// As [`whatever_fits_a_component_the_game_goes_on_for_long`], with the same variables.
#[test]
#[ignore = "it takes minutes"]
fn whatever_fits_a_component_the_guests_stay_for_long() {
    let (seed, rounds) = asked();
    all(seed, |values| rounds(values.names.len()));
}
