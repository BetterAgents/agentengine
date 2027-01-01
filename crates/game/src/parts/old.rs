//! Saves that players have from the first published version have to load for good.
use super::*;
use crate::physics::Shape;
use agentengine_nav::Walker;

/// Ground of triangles that the game makes itself, somebody on the way across it and a ball that rests.
#[derive(Clone, Reflect)]
struct Meadow {
    world: World,
    physics: Physics,
    navigation: Navigation,
}
const SIDE: u32 = 5;

impl Game for Meadow {
    const NAME: &str = "meadow";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let world = &mut start.world();
        let height = |x: u32, z: u32| ((x * 3 + z * 5) % 7) as f32 * 0.03;
        let point = |i: u32| {
            let (x, z) = (i % SIDE, i / SIDE);
            Vec3::new(x as f32 * 3. - 6., height(x, z), z as f32 * 3. - 6.)
        };
        let cells = (0..SIDE * SIDE).filter(|i| i % SIDE < SIDE - 1 && i / SIDE < SIDE - 1);
        let triangles = cells.flat_map(|a| [[a, a + SIDE, a + 1], [a + 1, a + SIDE, a + SIDE + 1]]).collect();
        let mut physics = Physics::new();
        physics.add_model("meadow", (0..SIDE * SIDE).map(point).collect(), triangles);
        let ground = world.spawn("ground");
        let shape = Shape::Model { name: "meadow".into(), hull: false };
        world.with(ground, Transform::default()).with(ground, Collider { shape, ..Collider::default() });
        let ball = world.spawn("ball");
        world
            .with(ball, Transform::at(Vec3::new(0., 1., 4.)))
            .with(ball, Collider::ball(0.4))
            .with(ball, Body::dynamic());
        let one = world.spawn("one");
        let mut walker = Walker::default();
        walker.go(Vec3::new(5., 0., -5.));
        world
            .with(one, Transform::at(Vec3::new(-5., 1., 5.)))
            .with(one, Character::default())
            .with(one, Collider::capsule(0.3, 1.8))
            .with(one, walker);
        Ok(Self { world: std::mem::take(world), physics, navigation: Navigation::default() })
    }
    fn step(&mut self, step: &mut Step<()>) {
        step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

fn place(session: &Session<Meadow>, name: &str) -> Vec3 {
    let world = &session.state.game.world;
    world.global(world.find(name).unwrap()).origin
}

/// Written by version 0.1.0 after 70 ticks of this game.
const SAVE: &[u8] = include_bytes!("old/meadow.json");
/// Where the one on the way was there 100 ticks later.
const WENT: Vec3 = Vec3::new(0.814_123_87, 0.954_457_2, -0.813_866_6);

#[test]
fn a_save_of_the_first_version_loads_and_goes_on_as_it_did_there() {
    let folder = tempfile::tempdir().unwrap();
    let new = || {
        let mut session = Session::<Meadow>::new(1, None, folder.path().into()).unwrap();
        session.loud = true;
        session
    };
    let run = |session: &mut Session<Meadow>, ticks: u32| (0..ticks).for_each(|_| session.step());
    let mut session = new();
    session.load(SAVE).unwrap();
    assert_eq!(session.tick, Tick(70));
    let ground = &session.state.game.navigation.mesh;
    assert!(ground.pieces()["ground"].triangle_count() == 32 && ground.polygon_count() > 0);

    // What it writes now is another form of the same.
    let save = session.save();
    let mut other = new();
    other.load(&save).unwrap();
    assert_eq!((other.hash(), other.save()), (session.hash(), save));

    for session in [&mut session, &mut other] {
        run(session, 100);
        let way = place(session, "one") - WENT;
        assert!(way.length() < 1e-3, "{way:?} beside the way that it took there");
        run(session, 300);
        let at = place(session, "one");
        assert!((at.x() - 5.).hypot(at.z() + 5.) < 0.3, "{at:?}");
        assert!((0.3..0.8).contains(&place(session, "ball").y()), "the ball lies on the ground");
        // That version said so too: the model has no file, because the game made it.
        let log = session.log(Tick(0)).into_iter().filter(|(_, event)| event["level"] != "info");
        let told: Vec<_> = log.filter(|(_, event)| !event.to_string().contains("assets/meadow: there is no")).collect();
        assert!(told.is_empty(), "{told:?}");
    }
    assert_eq!(other.hash(), session.hash());
}
