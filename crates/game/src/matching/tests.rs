//! Figures on real characters that walk from recordings made of the clips of the mannequin.
use crate::prelude::*;
use agentengine_animation::{Feet, Wish};
use std::path::Path;

/// Somebody who walks as the last command says, in metres per second.
#[derive(Clone, Reflect)]
struct Street {
    world: World,
    physics: Physics,
    walk: Vec3,
}
impl Game for Street {
    const NAME: &str = "street";
    type Command = Vec3;
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("street")?, physics: Physics::new(), walk: Vec3::ZERO })
    }
    fn step(&mut self, step: &mut Step<Vec3>) {
        self.walk = step.commands.last().copied().unwrap_or(self.walk);
        let hero = self.world.find("hero").unwrap();
        self.world.get_mut::<Character>(hero).unwrap().walk = self.walk;
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const SCENE: &str = r#"
[entities.ground]
at = [0, -0.5, 0]
mesh.box.size = [60, 1, 60]
solid = {}
[entities.wall]
at = [0, 1, -4]
mesh.box.size = [60, 2, 0.5]
solid = {}
[entities.hero]
at = [0, 0, 0]
character = {}
turns = {}
animator = { model = "mannequin", graph = "going" }
feet = { stay = true }
"#;

fn street(lead: &str) -> (tempfile::TempDir, Play<Street>) {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = folder.path().join("assets").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("scenes/street.toml", SCENE);
    write("animations/going.toml", &format!("[states.move]\nmatch = 'steps'\nlead = '{lead}'\n"));
    let table = "from = ['mannequin#idle', 'mannequin#walk', 'mannequin#run']\n[loops]\nturns = [-60, 60]\n";
    write("motions/steps.toml", table);
    super::cook_motions(folder.path(), "steps").unwrap();
    let mut play = Play::<Street>::in_folder(folder.path(), 1, None).unwrap();
    play.step(30);
    (folder, play)
}

fn hero(play: &Play<Street>) -> (Entity, Vec3, Vec3) {
    let world = &play.game().world;
    let hero = world.find("hero").unwrap();
    (hero, world.global(hero).origin, world.get::<Character>(hero).unwrap().velocity)
}

fn wish(play: &Play<Street>) -> Wish {
    let library = &play.host.session.state.base.library;
    super::wishes(&play.game().world, &library.figures())[&hero(play).0]
}

/// The toes, and whether each foot stands and stays there.
fn feet(play: &Play<Street>) -> [(Vec3, bool); 2] {
    let world = &play.game().world;
    let hero = hero(play).0;
    let library = &play.host.session.state.base.library;
    let toe = |name| library.figures().bone(world, hero, name).unwrap().origin;
    let feet = world.get::<Feet>(hero).unwrap();
    [("toe.l", feet.left), ("toe.r", feet.right)].map(|(name, sole)| (toe(name), sole.stands && sole.step == 0.))
}

/// How far the feet that stay slide in so many ticks, and how far the body goes.
fn slides(play: &mut Play<Street>, ticks: u64) -> (f64, f64) {
    let (mut slid, mut way) = (0., 0.);
    for _ in 0..ticks {
        let (before, from) = (feet(play), hero(play).1);
        play.step(1);
        let after = feet(play);
        for ((a, stood), (b, stands)) in before.into_iter().zip(after) {
            slid += if stood && stands { level(a, b) } else { 0. };
        }
        way += level(from, hero(play).1);
    }
    (slid, way)
}
fn level(a: Vec3, b: Vec3) -> f64 {
    Vec3::new(b.x - a.x, 0., b.z - a.z).length()
}

#[test]
fn ten_wishes_are_met_and_the_feet_that_stand_stay() {
    let (_folder, mut play) = street("game");
    let (mut slid, mut way) = (0., 0.);
    for [x, z] in
        [[0., 1.3], [1.3, 0.], [0., 0.], [-1.3, 0.], [1.3, 0.], [2., 2.], [0., 0.], [-2., 0.], [-1., 1.], [0., 0.]]
    {
        let walk = Vec3::new(x, 0., z);
        let (more, further) = slides(play.send(walk), 60);
        (slid, way) = (slid + more, way + further);
        let (_, _, velocity) = hero(&play);
        assert!(velocity.distance_to(walk) < 0.05, "{velocity:?} instead of {walk:?}");
        // It looks where it goes, so all of the wish is ahead.
        let own = wish(&play);
        assert!((own.speed - Vec3::FORWARD * walk.length()).length() < 0.05 && own.heading.abs() < 0.05, "{own:?}");
    }
    assert!(way > 10. && slid < 0.019 * way, "{slid} m of {way} m");
    play.check().unwrap();
}

#[test]
fn a_wall_ends_the_walk_of_the_figure_too() {
    for lead in ["game", "clip"] {
        let (_folder, mut play) = street(lead);
        play.send(Vec3::FORWARD * 1.4).step(300);
        let (_, at, velocity) = hero(&play);
        // The wall begins at -3.75, and the capsule has a radius of 0.3.
        assert!((-3.5..-3.3).contains(&at.z), "{lead}: {at:?}");
        assert!(
            velocity.length() < 0.15 && wish(&play).speed.length() < 0.05,
            "{lead}: {velocity:?} {:?}",
            wish(&play)
        );
        let ways = (0..60).map(|_| {
            let before = feet(&play);
            play.step(1);
            before.into_iter().zip(feet(&play)).map(|((a, _), (b, _))| level(a, b)).sum::<f64>()
        });
        let ways: f64 = ways.sum();
        assert!(ways < 0.1, "{lead}: its feet go {ways} m on the spot");
        if lead == "game" {
            // Along the wall it still goes, and away from it.
            play.send(Vec3::new(1.2, 0., -0.7)).step(60);
            let (_, at, velocity) = hero(&play);
            assert!(at.x > 1. && velocity.distance_to(Vec3::RIGHT * 1.2) < 0.05, "{at:?} {velocity:?}");
            assert!((wish(&play).speed.length() - 1.2).abs() < 0.05, "{:?}", wish(&play));
            play.send(Vec3::BACK * 1.4).step(60);
            assert!(hero(&play).1.z > -2.5, "{:?}", hero(&play));
        }
        play.check().unwrap();
    }
}

#[test]
fn the_character_goes_with_the_recording_that_leads() {
    let (_folder, mut play) = street("clip");
    // Far more than any recording can do.
    play.send(Vec3::FORWARD * 9.).step(50);
    let (hero, at, velocity) = hero(&play);
    let library = play.host.session.state.base.library.clone();
    let led = library.figures().led(&play.game().world, hero).unwrap();
    assert!(at.z < -0.5 && (0.5..5.).contains(&velocity.length()), "{at:?} {velocity:?}");
    assert!(velocity.distance_to(led) < 0.6, "{velocity:?} below {led:?}");
    assert_eq!(play.game().world.get::<Character>(hero).unwrap().walk, Vec3::FORWARD * 9.);
}

#[test]
fn motion_tells_why_a_figure_plays_what_it_plays() {
    let (_folder, mut play) = street("game");
    let ask = |path: &str| json!({"start": true, "why": path, "at": 40});
    let before = play.hash();
    let fault = play.host.motion_verb(&ask("ground")).unwrap_err();
    assert!(fault.fix.contains("hero"), "{fault}");
    assert!(play.host.motion_verb(&json!({"start": true, "why": "hero", "at": 3})).is_err());
    play.host.motion_verb(&ask("hero")).unwrap();
    assert_eq!(play.hash(), before);
    play.send(Vec3::BACK * 1.4).step(60);
    let told = play.host.motion_verb(&json!({})).unwrap();
    assert!((31..=40).contains(&told["tick"].as_u64().unwrap()), "{told}");
    assert!(["feet", "hips", "path", "heading"].contains(&told["decided"].as_str().unwrap()), "{told}");
    assert!(told["text"].as_str().unwrap().contains("wants"), "{told}");
    // Asking has changed nothing.
    let (_folder, mut other) = street("game");
    other.send(Vec3::BACK * 1.4).step(60);
    assert_eq!(play.hash(), other.hash());
}

#[test]
fn a_game_without_recordings_has_no_wishes() {
    let library = crate::library::Library::new(Path::new("no such folder").into());
    let mut world = World::new();
    let hero = world.spawn("hero");
    world.with(hero, Character::default()).with(hero, Animator::playing("mannequin", "walk"));
    assert!(super::wishes(&world, &library.figures_of(&world)).is_empty());
}
