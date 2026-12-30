//! Figures on real characters that walk from recordings made of the clips of the mannequin.
use crate::prelude::*;
use agentengine_animation::{Feet, Wish};
use agentengine_core::math::real;
use std::path::Path;

/// Somebody who walks as the last command says, in metres per second.
#[derive(Clone, Reflect)]
struct Street {
    world: World,
    physics: Physics,
    navigation: Navigation,
    walk: Vec3,
}
impl Game for Street {
    const NAME: &str = "street";
    type Command = Vec3;
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self {
            world: start.load("street")?,
            physics: Physics::new(),
            navigation: Navigation::default(),
            walk: Vec3::ZERO,
        })
    }
    fn step(&mut self, step: &mut Step<Vec3>) {
        self.walk = step.commands.last().copied().unwrap_or(self.walk);
        let hero = self.world.find("hero").unwrap();
        if self.world.has::<Walker>(hero) {
            step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
        } else {
            self.world.get_mut::<Character>(hero).unwrap().walk = self.walk;
        }
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

const GROUND: &str = r#"
[entities.ground]
at = [0, -0.5, 0]
mesh.box.size = [60, 1, 60]
solid = {}
"#;
const WALL: &str = r#"
[entities.wall]
at = [0, 1, -4]
mesh.box.size = [60, 2, 0.5]
solid = {}
"#;
const HERO: &str = r#"
[entities.hero]
at = [0, 0, 0]
character = {}
turns = {}
animator = { model = "mannequin", graph = "going" }
feet = { stay = true }
"#;

fn street(lead: &str) -> (tempfile::TempDir, Play<Street>) {
    scene(lead, &[GROUND, WALL, HERO])
}

fn scene(lead: &str, parts: &[&str]) -> (tempfile::TempDir, Play<Street>) {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = folder.path().join("assets").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("scenes/street.toml", &parts.concat());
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

/// The hero, or its child.
fn figure(play: &Play<Street>) -> Entity {
    play.game().world.first::<Feet>().unwrap().0
}

fn wish(play: &Play<Street>) -> Wish {
    let library = &play.host.session.state.base.library;
    super::wishes(&play.game().world, &library.figures())[&figure(play)].0
}

/// The toes, and whether each foot stands and stays there.
fn feet(play: &Play<Street>) -> [(Vec3, bool); 2] {
    let world = &play.game().world;
    let figure = figure(play);
    let library = &play.host.session.state.base.library;
    let toe = |name| library.figures().bone(world, figure, name).unwrap().origin;
    let feet = world.get::<Feet>(figure).unwrap();
    [("toe.l", feet.left), ("toe.r", feet.right)].map(|(name, sole)| (toe(name), sole.stands && sole.step == 0.))
}

/// How far the feet that stay slide in so many ticks, how far the body goes, and in how many ticks a foot stays.
fn slides(play: &mut Play<Street>, ticks: u64) -> (f64, f64, u64) {
    slides_on(play, ticks, Vec3::ZERO)
}

/// The same on ground that goes so far in each tick.
fn slides_on(play: &mut Play<Street>, ticks: u64, moved: Vec3) -> (f64, f64, u64) {
    let (mut slid, mut way, mut stood) = (0., 0., 0);
    for _ in 0..ticks {
        let (before, from) = (feet(play), hero(play).1);
        play.step(1);
        let after = feet(play);
        stood += u64::from((0..2).any(|foot| before[foot].1 && after[foot].1));
        for ((a, stays), (b, stands)) in before.into_iter().zip(after) {
            slid += if stays && stands { level(a + moved, b) } else { 0. };
        }
        way += level(from + moved, hero(play).1);
    }
    (slid, way, stood)
}
fn level(a: Vec3, b: Vec3) -> f64 {
    Vec3::new(b.x - a.x, 0., b.z - a.z).length()
}

#[test]
fn ten_wishes_are_met_and_the_feet_that_stand_stay() {
    let (_folder, mut play) = street("game");
    let (mut slid, mut way, mut stood) = (0., 0., 0);
    for [x, z] in
        [[0., 1.3], [1.3, 0.], [0., 0.], [-1.3, 0.], [1.3, 0.], [2., 2.], [0., 0.], [-2., 0.], [-1., 1.], [0., 0.]]
    {
        let walk = Vec3::new(x, 0., z);
        let (more, further, long) = slides(play.send(walk), 60);
        (slid, way, stood) = (slid + more, way + further, stood + long);
        let (_, _, velocity) = hero(&play);
        assert!(velocity.distance_to(walk) < 0.05, "{velocity:?} instead of {walk:?}");
        // It looks where it goes, so all of the wish is ahead.
        let own = wish(&play);
        assert!((own.speed - Vec3::FORWARD * walk.length()).length() < 0.05 && own.heading.abs() < 0.05, "{own:?}");
    }
    assert!(way > 10. && slid < 0.019 * way, "{slid} m of {way} m");
    assert!(stood > 400, "a foot stands in {stood} of 600 ticks");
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
fn a_figure_that_a_recording_leads_keeps_its_speed_as_it_takes_over() {
    let (folder, mut play) = street("clip");
    let hero = figure(&play);
    let state = "[states.going]\nclip = 'run'\n[states.move]\nmatch = 'steps'\nlead = 'clip'\n";
    std::fs::write(folder.path().join("assets/animations/going.toml"), state).unwrap();
    assert_eq!(play.host.reload(), vec![]);
    let act = |play: &mut Play<Street>, act: &dyn Fn(&mut Animator)| {
        act(play.game_mut().world.get_mut::<Animator>(hero).unwrap());
    };
    act(&mut play, &|animator| _ = animator.play("going", 0.));
    play.send(Vec3::RIGHT * 3.).step(60);
    act(&mut play, &|animator| _ = animator.play("move", 0.2));
    let slowest = |play: &mut Play<Street>| {
        let speeds = (0..20).map(|_| {
            play.step(1);
            play.game().world.get::<Character>(hero).unwrap().velocity.length()
        });
        speeds.fold(f64::MAX, f64::min)
    };
    let fade = slowest(&mut play);
    play.step(30);
    act(&mut play, &|animator| _ = animator.pause(5));
    let pause = slowest(&mut play);
    assert!(fade > 1.2 && pause > 1.2, "{fade} m/s in a fade and {pause} m/s after a pause");
}

#[test]
fn the_legs_of_a_walker_go_as_fast_as_its_body_around_corners_and_up_to_its_goal() {
    // Around the end of the wall it turns back.
    let wall = r#"
[entities.wall]
at = [-10, 1, -2]
mesh.box.size = [24, 2, 0.2]
solid = {}
"#;
    let walker = HERO.replace("[entities.hero]", "[entities.hero]\nwalker = { goal.point = [0, 0, -4], speed = 1.4 }");
    let (_folder, mut play) = scene("game", &[GROUND, wall, &walker]);
    let (mut last, mut told) = (None, String::new());
    let (mut ticks, mut wrong) = (0, 0);
    for tick in 0..600 {
        play.step(1);
        let (_, at, velocity) = hero(&play);
        let now = play.game().world.get::<Animator>(figure(&play)).unwrap().current().unwrap().clone();
        let cut = *now.cuts.last().unwrap();
        let before = last.replace((cut, now.time));
        let Some((_, time)) = before.filter(|(old, _)| (old.clip, old.time) == (cut.clip, cut.time)) else { continue };
        // Before it stands, the recording brakes for half a metre and the body for a few centimetres.
        if velocity.length() < 1.3 || level(at, Vec3::BACK * -4.) < 0.5 {
            continue;
        }
        let library = play.host.session.state.base.library.figures();
        let set = library.motions("steps").unwrap();
        let row = set.frames.partition_point(|row| {
            (usize::from(row.clip), row.index) < (usize::from(cut.clip), (now.time * 30.) as u32)
        });
        let legs = set.velocity(row as u32).length() * (now.time - time) * 60.;
        ticks += 1;
        if !(0.8..1.25).contains(&(legs / velocity.length())) {
            wrong += 1;
            told += &format!("\n{tick} at {at:?}: {legs:.2} for {:.2} m/s", velocity.length());
        }
    }
    let world = &play.game().world;
    assert!(world.get::<Walker>(world.find("hero").unwrap()).unwrap().has_arrived(), "{:?}", hero(&play));
    assert!(ticks > 200 && wrong == 0, "in {wrong} of {ticks} ticks:{told}");
}

#[test]
fn motion_tells_why_a_figure_plays_what_it_plays() {
    let (_folder, mut play) = street("game");
    let ask = |path: &str| json!({"start": true, "why": path, "at": 31});
    let before = play.hash();
    let fault = play.host.motion_verb(&ask("ground")).unwrap_err();
    assert!(fault.fix.contains("hero"), "{fault}");
    assert!(play.host.motion_verb(&json!({"start": true, "why": "hero", "at": 3})).is_err());
    play.host.motion_verb(&ask("hero")).unwrap();
    assert_eq!(play.hash(), before);
    play.send(Vec3::BACK * 1.4).step(60);
    let told = play.host.motion_verb(&json!({})).unwrap();
    // At once, as the wish is new.
    assert_eq!(told["tick"], json!(31), "{told}");
    assert!(["feet", "hips", "path", "heading"].contains(&told["decided"].as_str().unwrap()), "{told}");
    assert!(told["text"].as_str().unwrap().contains("wants"), "{told}");
    // Asking has changed nothing.
    let (_folder, mut other) = street("game");
    other.send(Vec3::BACK * 1.4).step(60);
    assert_eq!(play.hash(), other.hash());
    // Who asks and then begins again, as with a recording, still gets the answer.
    play.host.motion_verb(&json!({"start": true, "why": "hero", "at": 95})).unwrap();
    play.restart().unwrap().step(100);
    assert!(play.host.motion_verb(&json!({})).unwrap()["text"].is_string());
}

fn warned(play: &Play<Street>) -> Vec<String> {
    play.log().into_iter().filter(|line| line.contains("the recordings of")).collect()
}

#[test]
fn a_figure_walks_from_recordings_and_runs_with_a_clip() {
    let (folder, mut play) = street("game");
    let graph = "[parameters]\nspeed = 0.0\n[states.move]\nmatch = 'steps'\n\
                 [states.run]\nblend = 'speed'\npace = 'speed'\nclips = { run = 3.4 }\n\
                 [[transitions]]\nfrom = 'move'\nto = 'run'\nwhen = 'speed > 2.2'\nfade = 0.2\n\
                 [[transitions]]\nfrom = 'run'\nto = 'move'\nwhen = 'speed < 2'\nfade = 0.2\n";
    std::fs::write(folder.path().join("assets/animations/going.toml"), graph).unwrap();
    assert_eq!(play.host.reload(), vec![]);
    for (walk, state) in [(1.4, "move"), (9., "run"), (1.4, "move"), (9., "run"), (0., "move")] {
        play.send(Vec3::BACK * walk).step(120);
        let animator = play.game().world.get::<Animator>(figure(&play)).unwrap();
        assert_eq!((animator.current().unwrap().state.as_str(), animator.playing.len()), (state, 1), "at {walk} m/s");
    }
    // The clip goes so fast, and nobody asks the recordings.
    assert_eq!(warned(&play), [""; 0]);
    play.check().unwrap();
}

#[test]
fn a_figure_hears_once_what_its_recordings_do_not_have() {
    let (_folder, mut play) = street("game");
    // The last but one is a little more than they have.
    for walk in [1.3, 0., 3., 0., 4.6, 0.] {
        play.send(Vec3::BACK * walk).step(150);
    }
    assert_eq!(warned(&play), [""; 0]);
    // It passes 6 m/s for a moment, then goes on.
    play.send(Vec3::BACK * 9.).step(20).send(Vec3::ZERO).step(100);
    assert_eq!(warned(&play), [""; 0]);
    play.send(Vec3::FORWARD * 9.).step(5);
    // A tick that runs again tells nothing sooner.
    let (library, mut again) = (play.host.session.state.base.library.clone(), Vec::new());
    for _ in 0..5 {
        crate::hints::lacks(&play.game().world, &library, 1050, &mut again);
    }
    assert_eq!(again, []);
    play.step(240);
    let told = warned(&play);
    assert!(
        told.len() == 1
            && told[0].contains("`hero`")
            && told[0].contains("9.0 m/s forward, and the recordings of `steps` go up to 3.9 m/s"),
        "{told:?}"
    );
    // Another speed that they do not have is no news.
    play.send(Vec3::BACK * 8.).step(150);
    assert_eq!(warned(&play), told);
    let (_folder, mut play) = street("game");
    play.send(Vec3::BACK * 0.06).step(240);
    let told = warned(&play);
    assert!(
        told.len() == 1 && told[0].contains("0.06 m/s") && told[0].contains("set off from 0.10 m/s on"),
        "{told:?}"
    );
}

#[test]
fn a_figure_hears_nothing_of_slow_steps_along_a_wall_and_the_speeds_of_its_own_size() {
    for lead in ["game", "clip"] {
        let (_folder, mut play) = street(lead);
        play.send(Vec3::new(0.06, 0., -1.4)).step(500);
        assert!(play.game().world.get::<Character>(hero(&play).0).unwrap().wall.is_some());
        assert_eq!(warned(&play), [""; 0], "{lead}");
    }
    for (scale, fastest) in [(1., 3.9), (2., 7.9)] {
        let (_folder, mut play) = street("game");
        let hero = hero(&play).0;
        play.game_mut().world.get_mut::<Transform>(hero).unwrap().scale = Vec3::splat(scale);
        play.send(Vec3::BACK * 20.).step(150);
        let told = warned(&play);
        let has = format!("20.0 m/s forward, and the recordings of `steps` go up to {fastest} m/s");
        assert!(told.len() == 1 && told[0].contains(&has), "{told:?}, not {has}");
    }
}

#[test]
fn a_figure_that_a_recording_leads_falls_from_where_its_next_step_would_be() {
    use agentengine_animation::doll::{Blow, DollStart};
    let (_folder, mut play) = with_graph("[states.move]\nmatch = 'steps'\nlead = 'clip'\n[doll]\n", &[GROUND, HERO]);
    play.send(Vec3::RIGHT * 1.3).step(60);
    let hero = figure(&play);
    let mut world = play.game().world.clone();
    let library = play.host.session.state.base.library.clone();
    let figures = library.figures_of(&world);
    let wish = super::wishes(&world, &figures)[&hero];
    assert!(figures.led(&world, hero).unwrap().length() > 0.8);
    let mut start = DollStart::capture(&figures, &world, hero, Blow::default()).unwrap();
    let (falls, _) = start.handover(&figures, &world, hero, 100, Some(&wish), |_| {}).unwrap();
    figures.animate_collect(&mut world, Tick::DT, 100, &[(hero, wish)].into());
    start.advanced = true;
    let (goes, _) = start.handover(&figures, &world, hero, 100, None, |_| {}).unwrap();
    for (falls, goes) in falls.iter().zip(&goes) {
        assert!(falls.position.distance_to(goes.position) < 1e-5, "{falls:?} instead of {goes:?}");
    }
}

#[test]
fn a_state_that_slows_its_body_asks_the_recordings_for_slower_steps() {
    let (_folder, mut play) = with_graph("[states.move]\nmatch = 'steps'\nwalk = 0.5\n", &[GROUND, HERO]);
    play.send(Vec3::BACK * 2.4).step(60);
    let (_, _, velocity) = hero(&play);
    let own = wish(&play).speed.length();
    assert!((velocity.length() - 1.2).abs() < 0.05 && (own - 1.2).abs() < 0.05, "{velocity:?} {own}");
}

#[test]
fn a_walker_that_meets_a_wall_wants_only_what_its_body_does() {
    let walker = HERO.replace("[entities.hero]", "[entities.hero]\nwalker = { goal.point = [0, 0, -4], speed = 1.4 }");
    let (_folder, mut play) = scene("game", &[GROUND, &walker, CORNER]);
    let mut ticks = 0;
    while wish(&play).path.is_none() {
        play.step(1);
        ticks += 1;
        assert!(ticks < 300, "no corner in sight");
    }
    let (hero, _, velocity) = hero(&play);
    let body = play.game_mut().world.get_mut::<Character>(hero).unwrap();
    body.wall = Some(-body.walk.normalized());
    let own = wish(&play);
    assert!(own.path.is_none() && (own.speed.length() - velocity.length()).abs() < 0.05, "{own:?} {velocity:?}");
}

const CORNER: &str = r#"
[entities.wall]
at = [-10, 1, -2]
mesh.box.size = [24, 2, 0.2]
solid = {}
"#;

/// A figure below its character, without a place of its own and with one.
fn children() -> [String; 2] {
    ["", "at = [0, 0, 0]\n"].map(|at| {
        format!(
            "[entities.hero]\nat = [0, 0, 0]\ncharacter = {{}}\nturns = {{}}\n\
             collider = {{ shape.capsule = {{ radius = 0.3, height = 1.8 }}, offset = [0, 0.9, 0] }}\n\
             [entities.figure]\nparent = 'hero'\n{at}animator = {{ model = 'mannequin', graph = 'going' }}\n\
             feet = {{ stay = true }}\n"
        )
    })
}

/// Another graph from the first tick on.
fn with_graph(graph: &str, parts: &[&str]) -> (tempfile::TempDir, Play<Street>) {
    let (folder, _) = scene("game", parts);
    std::fs::write(folder.path().join("assets/animations/going.toml"), graph).unwrap();
    let mut play = Play::<Street>::in_folder(folder.path(), 1, None).unwrap();
    play.step(30);
    (folder, play)
}

#[test]
fn a_recording_that_leads_turns_the_character_above_its_figure() {
    let graph = "start = 'move'\n[states.move]\nmatch = 'steps'\nlead = 'clip'\n[states.going]\nclip = 'run'\n";
    for body in children() {
        let (_folder, mut play) = with_graph(graph, &[GROUND, &body]);
        let (hero, figure) = (hero(&play).0, figure(&play));
        // In degrees, for the character and for the figure.
        let off = |play: &Play<Street>, way: Vec3| {
            [hero, figure].map(|one| {
                let front = play.game().world.global(one).basis * Vec3::FORWARD;
                front.dot(way).clamp(-1., 1.).acos().to_degrees()
            })
        };
        play.send(Vec3::RIGHT * 1.3).step(300);
        let at = play.game().world.global(hero).origin;
        assert!(at.x() > 3., "{body}: only at {at:?}");
        let [above, own] = off(&play, Vec3::RIGHT);
        assert!((above - own).abs() < 0.1 && own < 15., "{body}: {above} and {own} degrees off");
        play.game_mut().world.get_mut::<Animator>(figure).unwrap().play("going", 0.2);
        play.step(120);
        assert!(off(&play, Vec3::RIGHT).into_iter().all(|off| off < 2.), "{body}: {:?}", off(&play, Vec3::RIGHT));
    }
}

#[test]
fn a_recording_that_fades_out_moves_and_turns_nobody() {
    let graph = "start = 'move'\n[states.move]\nmatch = 'steps'\nlead = 'clip'\n\
                 [states.other]\nmatch = 'steps'\nlead = 'clip'\n[states.going]\nclip = 'run'\n";
    let [plain, placed] = children();
    for body in [plain, placed, HERO.to_owned()] {
        let (_folder, mut play) = with_graph(graph, &[GROUND, &body]);
        let figure = figure(&play);
        // Where the figure is on its character, and the angle between both in degrees.
        let off = |play: &Play<Street>| {
            let world = &play.game().world;
            let own = world.global(hero(play).0).affine_inverse() * world.global(figure);
            let front = own.basis * Vec3::FORWARD;
            (own.origin.length(), real::atan2(front.x(), -front.z()).to_degrees().abs())
        };
        play.send(Vec3::RIGHT * 1.3).step(120);
        // The fastest tick in a fade and outside of one, in metres per second.
        let mut fastest = [0_f64, 1.3];
        for change in 0..10 {
            if change == 4 {
                play.send(Vec3::BACK * 1.3).step(10);
            }
            let state = ["going", "move", "other", "move"][change % 4];
            play.game_mut().world.get_mut::<Animator>(figure).unwrap().play(state, 0.2);
            for _ in 0..40 {
                let from = hero(&play).1;
                play.step(1);
                let fades = play.game().world.get::<Animator>(figure).unwrap().playing.len() > 1;
                let speed = &mut fastest[usize::from(!fades)];
                *speed = speed.max(level(from, hero(&play).1) * 60.);
                let (place, turn) = off(&play);
                assert!(place < 0.001 && turn < 0.1, "{body}: {place} m and {turn} degrees off after change {change}");
            }
        }
        assert!(fastest[0] < fastest[1] * 1.05, "{body}: {fastest:?} m/s");
    }
}

#[test]
fn a_save_goes_on_the_same_in_a_process_that_has_loaded_nothing() {
    let led = "[states.move]\nmatch = 'steps'\nlead = 'clip'\n";
    for graph in [led, "[states.move]\nclip = 'walk'\nwalk = 0.3\n"] {
        let (folder, mut play) = with_graph(graph, &[GROUND, HERO]);
        play.send(Vec3::RIGHT * 1.3).step(45);
        let mut fresh = Play::<Street>::in_folder(folder.path(), 1, None).unwrap();
        fresh.load_bytes(&play.save_bytes()).unwrap();
        for tick in 0..60 {
            assert_eq!(play.step(1).hash(), fresh.step(1).hash(), "{graph}: tick {tick}");
        }
    }
}

#[test]
fn a_body_that_hardly_changes_its_way_looks_for_a_step_only_in_its_turn() {
    let walker = |goal: &str| {
        HERO.replace("[entities.hero]", &format!("[entities.hero]\nwalker = {{ goal.point = {goal}, speed = 1.4 }}"))
    };
    let looks = HERO.replace("turns = {}", "turns.at.point = [3, 1, -3]");
    // How often it may look between its turns.
    for (body, walk, more) in [
        (walker("[0, 0, 20]"), Vec3::ZERO, 0),
        (walker("[13, 0, 17]"), Vec3::ZERO, 0),
        (looks, Vec3::RIGHT * 1.3, 0),
        (walker("[0, 0, -4]") + CORNER, Vec3::ZERO, 40),
    ] {
        for lead in ["game", "clip"] {
            let (_folder, mut play) = scene(lead, &[GROUND, &body]);
            play.send(walk).step(40);
            let sought = |play: &Play<Street>| {
                let playing = play.game().world.get::<Animator>(figure(play)).unwrap().current().unwrap().clone();
                (playing.at, playing.warp)
            };
            // A figure remembers the last wish that it looked for.
            let (mut last, mut looked) = (sought(&play), 0);
            for _ in 0..240 {
                play.step(1);
                let now = sought(&play);
                looked += usize::from(now != last);
                last = now;
            }
            assert!(looked <= 40 + more, "{lead}: {looked} times in 240 ticks\n{body}");
        }
    }
}

#[test]
fn a_game_without_recordings_has_no_wishes() {
    let library = crate::library::Library::new(Path::new("no such folder").into());
    let mut world = World::new();
    let hero = world.spawn("hero");
    world.with(hero, Character::default()).with(hero, Animator::playing("mannequin", "walk"));
    assert!(super::wishes(&world, &library.figures_of(&world)).is_empty());
}

/// How far a foot is above or below the ground on which it stands. At an edge it can be on either side.
fn off(toe: Vec3, rest: f64, ground: impl Fn(f64) -> f64) -> f64 {
    let gaps = [-0.02, 0., 0.02].map(|near| (toe.y() - ground(toe.z() + near) - rest).abs());
    gaps.into_iter().fold(f64::INFINITY, f64::min)
}

/// Walk up to the top for so many ticks and down again. `ground` is the height at a place on the way. How high a foot is
/// counts only 12 ticks after it came down and after the body made a step up or down: `Feet` brings a foot back to the
/// ground within these, as below every figure.
fn climbs(play: &mut Play<Street>, ticks: usize, top: f64, ground: impl Fn(f64) -> f64) {
    let rest = feet(play).map(|(toe, _)| toe.y());
    let (mut slid, mut way, mut long) = (0., 0., 0);
    for walk in [Vec3::FORWARD * 1.3, Vec3::BACK * 1.3] {
        play.send(walk);
        // How long each foot has stood, and the body has made no step.
        let (mut stood, mut calm) = ([0; 2], 0);
        for tick in 0..ticks {
            let (before, from) = (feet(play), hero(play).1);
            play.step(1);
            let (after, to) = (feet(play), hero(play).1);
            way += level(from, to);
            calm = if (to.y() - from.y()).abs() < 0.01 { calm + 1 } else { 0 };
            for (i, ((a, stays), (b, stands))) in before.into_iter().zip(after).enumerate() {
                stood[i] = if stays && stands { stood[i] + 1 } else { 0 };
                slid += if stays && stands { level(a, b) } else { 0. };
                if stood[i].min(calm) < 12 {
                    continue;
                }
                long += 1;
                let gap = off(b, rest[i], &ground);
                assert!(gap < 0.03, "foot {i} is {gap} m off the ground at {b:?} in tick {tick} of {walk:?}");
            }
            let own = wish(play);
            // The ground does not slow it down, so it goes on playing the same steps.
            assert!(tick < 60 || (own.speed - Vec3::FORWARD * 1.3).length() < 0.05, "{own:?} at {to:?}");
        }
        let (_, at, _) = hero(play);
        let wanted = if walk.z < 0. { top } else { 0. };
        assert!((at.y() - wanted).abs() < 0.03, "{at:?} instead of {wanted} m high");
    }
    assert!(long > 100, "a foot stood long enough in {long} ticks only");
    assert!(slid < 0.019 * way, "{slid} m of {way} m");
    play.check().unwrap();
}

#[test]
fn the_feet_that_stand_stay_on_a_slope() {
    let ramp = r#"
[entities.ramp]
at = [0, 0.75, -4]
mesh.wedge.size = [4, 1.5, 6]
solid = {}
[entities.top]
at = [0, 0.75, -12]
mesh.box.size = [4, 1.5, 10]
solid = {}
"#;
    let (_folder, mut play) = scene("game", &[GROUND, ramp, HERO]);
    climbs(&mut play, 420, 1.5, |z| (-0.25 * (z + 1.)).clamp(0., 1.5));
}

/// Eight steps of 15 cm, 40 cm deep, that begin one metre ahead, and a place at the top.
fn stairs() -> String {
    let step = |i: u8| format!("[0, {}, {}]", 0.075 + 0.15 * f64::from(i), -1.2 - 0.4 * f64::from(i));
    let steps: Vec<_> = (0..8).map(step).collect();
    format!(
        r#"
[entities.stair]
at = [{}]
mesh.box.size = [4, 0.15, 0.4]
solid = {{}}
[entities.top]
at = [0, 0.6, -9.2]
mesh.box.size = [4, 1.2, 10]
solid = {{}}
"#,
        steps.join(", ")
    )
}
fn stair(z: f64) -> f64 {
    (0.15 * ((-1. - z) / 0.4).ceil()).clamp(0., 1.2)
}

#[test]
fn the_feet_that_stand_stay_on_stairs_between_the_steps_of_the_body() {
    let (_folder, mut play) = scene("game", &[GROUND, &stairs(), HERO]);
    climbs(&mut play, 360, 1.2, stair);
}

#[test]
fn a_lift_takes_the_feet_along() {
    for side in [1_f64, -1.] {
        let lift = format!(
            r#"
[entities.lift]
at = [0, -0.5, 0]
mesh.box.size = [60, 1, 60]
solid = {{}}
body = {{ kind = "kinematic", velocity = [{}, {}, 0] }}
"#,
            0.4 * side,
            0.5 * side
        );
        let moved = Vec3::new(0.4, 0.5, 0.) * (side / 60.);
        let (_folder, mut play) = scene("game", &[&lift, HERO]);
        // Whoever only stands on it wants nothing and makes no steps.
        play.step(30);
        let (_, start, _) = hero(&play);
        for _ in 0..120 {
            assert!(feet(&play).iter().all(|(_, stays)| *stays) && wish(&play).speed.length() < 0.01);
            let (slid, way, _) = slides_on(&mut play, 1, moved);
            assert!(slid < 1e-3 && way < 1e-3, "{slid} m, and the body {way} m");
        }
        let (_, at, _) = hero(&play);
        assert!((at.y() - start.y() - side).abs() < 0.02, "{start:?} {at:?}");
        play.send(Vec3::FORWARD * 1.3);
        let (slid, way, stood) = slides_on(&mut play, 180, moved);
        assert!(way > 3.5 && slid < 0.019 * way, "{slid} m of {way} m");
        assert!(stood > 120, "a foot stands in {stood} of 180 ticks");
        assert!((wish(&play).speed - Vec3::FORWARD * 1.3).length() < 0.05, "{:?}", wish(&play));
        play.check().unwrap();
    }
}

#[test]
fn the_collider_above_a_figure_is_no_ground_for_its_feet() {
    let child = r#"
[entities.hero]
at = [0, 0, 0]
character = {}
collider = { shape.capsule = { radius = 0.3, height = 1.8 }, offset = [0, 0.9, 0] }
turns = {}
[entities.figure]
parent = "hero"
animator = { model = "mannequin", graph = "going" }
feet = { stay = true }
"#;
    let (_folder, mut play) = scene("game", &[GROUND, child]);
    let (mut slid, mut way, mut stood) = (0., 0., 0);
    for walk in [Vec3::FORWARD * 1.3, Vec3::RIGHT * 1.3, Vec3::ZERO] {
        play.send(walk);
        for _ in 0..60 {
            let (more, further, long) = slides(&mut play, 1);
            (slid, way, stood) = (slid + more, way + further, stood + long);
            let feet = play.game().world.get::<Feet>(figure(&play)).unwrap();
            assert!([feet.left, feet.right].iter().all(|sole| sole.lift.abs() < 0.02), "{feet:?}");
        }
        assert!((wish(&play).speed.length() - walk.length()).abs() < 0.05, "{:?}", wish(&play));
    }
    assert!(way > 2. && slid < 0.019 * way, "{slid} m of {way} m");
    assert!(stood > 120, "a foot stands in {stood} of 180 ticks");
    play.check().unwrap();
}
