use super::*;
use crate::prelude::*;
use agentengine_platform::{KEY_D, KEY_ENTER, KEY_ESCAPE, KEY_F7, KEY_N, KEY_Q};
use agentengine_reflect::serde_json;
use agentengine_sim::Replay;
use std::path::PathBuf;

/// How it moves.
#[derive(Clone, Reflect, Component)]
struct Legs {
    speed: f32,
}
#[derive(Clone, Reflect)]
struct Pond {
    world: World,
}
impl Game for Pond {
    const NAME: &str = "pond";
    type Command = f32;
    fn types(types: &mut Types) {
        types.add::<Legs>();
    }
    fn settings(settings: &mut Settings) {
        settings.bindings.axis("walk", ["a/d", "pad left x"]);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("level")? })
    }
    fn controls(&self, keys: &Controls, commands: &mut Vec<f32>) {
        let walk = keys.axis("walk");
        commands.extend((walk != 0.).then_some(walk));
    }
    fn step(&mut self, step: &mut Step<f32>) {
        let Some(hero) = self.world.find("player") else { return };
        let speed = self.world.get::<Legs>(hero).map_or(0., |legs| legs.speed);
        for way in step.commands {
            if let Some(place) = self.world.get_mut::<Transform>(hero) {
                place.position.x += way * speed * Tick::DT as f32;
            }
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn ui(&self, ui: &mut Ui, _: &mut Vec<f32>) {
        ui.anchor(Anchor::TopLeft).id("hud").panel(|ui| ui.label("3 fish"));
    }
}

const LEVEL: &str = "[entities.sky]\nsky.mood = 'day'\n\n\
                     [entities.camera]\ncamera = {}\nat = [0, 1, 8]\n\
                     [entities.player]\nmesh.ball = { radius = 0.6 }\nlegs.speed = 9\nat = [0, 1, 0]\n\
                     [entities.crate]\nmesh.box = { size = [1.2, 1.2, 1.2] }\nat = [2.5, 1, 0]\n";

fn pond() -> (tempfile::TempDir, Host<Pond>) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("assets/scenes")).unwrap();
    std::fs::write(folder.path().join("assets/scenes/level.toml"), LEVEL).unwrap();
    let mut host = Host::new(Session::<Pond>::new(1, None, folder.path().to_owned()).unwrap());
    host.remember();
    (host.notes.is_in_window, host.notes.shows) = (true, true);
    (folder, host)
}
fn kept(host: &mut Host<Pond>, folder: &tempfile::TempDir, number: u32) -> (PathBuf, Value) {
    for one in std::mem::take(&mut host.notes.writing) {
        one.wait().unwrap();
    }
    let folder = folder.path().join(keep::FOLDER).join(number.to_string());
    let text = std::fs::read_to_string(folder.join(keep::NOTE)).unwrap();
    (folder, serde_json::from_str(&text).unwrap())
}
/// As a window does it: the input, and then the next picture.
fn window(host: &mut Host<Pond>, all: &[Input]) -> bool {
    for input in all {
        if !host.note_window(input) {
            host.session.controls.input(input);
        }
    }
    let holds = host.tend_notes(false, Duration::from_millis(16));
    if host.notes.is_open() {
        let size = host.size;
        host.describe_notes(size, true).unwrap();
        host.tend_notes(false, Duration::from_millis(16));
    }
    holds
}
fn key(code: u32) -> Input {
    Input::Key { code, label: code, down: true, repeat: false }
}
fn up(code: u32) -> Input {
    Input::Key { code, label: code, down: false, repeat: false }
}
fn steps(host: &mut Host<Pond>, ticks: u32) {
    (0..ticks).for_each(|_| host.step());
}
fn player(state: &mut Value) -> &mut Value {
    let all = state["state"]["world"]["entities"].as_array_mut().unwrap();
    &mut all.iter_mut().find(|one| one["name"] == "player").unwrap()["with"]
}
/// Where the player stands in a saved state.
fn x(state: &[u8]) -> f64 {
    let (_folder, mut host) = pond();
    host.session.load(state).unwrap();
    let world = host.session.world().unwrap();
    f64::from(world.global(world.find("player").unwrap()).origin.x)
}

#[test]
fn the_player_points_and_says_it_and_the_game_goes_on() {
    let (folder, mut host) = pond();
    steps(&mut host, 360);
    window(&mut host, &[key(KEY_Q), key(KEY_D)]);
    steps(&mut host, 60);
    assert!(window(&mut host, &[key(KEY_F7)]), "it does not hold");
    assert!(!host.session.controls.held("walk") && host.session.controls.axis("walk") == 0.);
    let tick = host.session.tick;
    // The crate is right of the middle. A click on it says what is meant, and the field still has the keys.
    let at = host.place_of("crate").unwrap().get_center();
    let click = |down| Input::Button { button: 1, down, at, double: false };
    window(&mut host, &[Input::Move { at, delta: Vec2::ZERO }, click(true), click(false)]);
    window(&mut host, &[Input::Text("too fast ".into())]);
    window(&mut host, &[Input::Commit("hier".into())]);
    assert!(window(&mut host, &[]), "it still holds");
    window(&mut host, &[key(KEY_ENTER)]);
    assert!(!host.notes.is_open() && !window(&mut host, &[]) && host.session.tick == tick);

    let (folder, note) = kept(&mut host, &folder, 1);
    assert_eq!((&note["text"], &note["tick"], &note["scene"]), (&json!("too fast hier"), &json!(420), &json!("level")));
    let point = &note["point"];
    assert_eq!((&point["entity"]["name"], &point["chosen"]), (&json!("crate"), &json!(true)), "{note:#}");
    assert_eq!(note["self"]["values"]["legs"]["speed"], 9.);
    assert_eq!(note["self"]["from"]["legs"], "assets/scenes/level.toml:9");
    assert!(note["missing"].is_null() && !folder.join("draft.json").exists(), "{note:#}");
    // A key that does nothing is the one that somebody looks for.
    let hands = std::fs::read_to_string(folder.join("hands.txt")).unwrap();
    assert!(hands.contains("-1.00 walk (d) down, q (no action) down\n"), "{hands}");
    let (now, before) = (std::fs::read(folder.join("now.state")).unwrap(), folder.join("before.state"));
    let before = std::fs::read(before).unwrap();
    assert!(x(&now) > 8. && x(&before) == 0., "{} {}", x(&now), x(&before));
    let replay = Replay::from_bytes(&std::fs::read(folder.join("last.replay")).unwrap()).unwrap();
    assert_eq!((note["recorded"].clone(), note["ago"].clone()), (json!([0, 420]), json!(300)));
    assert_eq!((replay.from, replay.until), (Tick(0), Tick(420)));
    let mut again = Host::new(Session::<Pond>::new(5, None, host.session.root.clone()).unwrap());
    again.session.load(&before).unwrap();
    assert_eq!((again.session.tick, again.session.seed), (Tick(120), 1));
    assert!(folder.join("picture.png").metadata().unwrap().len() > 1000);
}

#[test]
fn another_game_goes_to_that_moment_and_says_what_is_different() {
    let (folder, mut host) = pond();
    window(&mut host, &[key(KEY_D)]);
    steps(&mut host, 200);
    host.note_verb(&json!({"text": "too fast"})).unwrap();
    let kept = folder.path().join(keep::FOLDER).join("1");
    let again = || {
        let mut again = Host::new(Session::<Pond>::new(5, None, folder.path().to_owned()).unwrap());
        again.remember();
        again
    };
    let mut same = again();
    let way = same.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!((&way["played"], &way["said"]), (&json!(true), &json!([])), "{way}");
    assert_eq!((same.session.hash(), same.session.tick), (host.session.hash(), Tick(200)));
    // It remembers them, and whoever holds a key now plays on.
    assert_eq!(same.history.get::<Tape<Pond>>().unwrap().len(), 200);
    let at = x(&same.session.save());
    same.session.controls.input(&key(KEY_D));
    steps(&mut same, 10);
    assert!(x(&same.session.save()) > at + 0.5);

    // Another game would be reached with this build. The state counts.
    let mut state: Value = serde_json::from_slice(&std::fs::read(kept.join("now.state")).unwrap()).unwrap();
    player(&mut state)["transform"]["position"][0] = 40.into();
    std::fs::write(kept.join("now.state"), state.to_string()).unwrap();
    let mut other = again();
    let way = other.note_verb(&json!({"go": 1})).unwrap();
    assert!(way["played"] == false && way["said"][0].as_str().unwrap().contains("leads elsewhere"), "{way}");
    assert_eq!((x(&other.session.save()), other.session.tick), (40., Tick(200)));

    // What this build does not know is told, and what does not fit is an error. The game then stays where it is.
    player(&mut state)["legs"] = json!({"speed": 9, "strides": 3});
    std::fs::write(kept.join("now.state"), state.to_string()).unwrap();
    std::fs::remove_file(kept.join("last.replay")).unwrap();
    let way = again().note_verb(&json!({"go": 1})).unwrap();
    assert!(way["said"].to_string().contains("strides"), "{way}");
    player(&mut state)["legs"] = json!({"speed": "fast"});
    std::fs::write(kept.join("now.state"), state.to_string()).unwrap();
    let mut old = again();
    let fault = old.note_verb(&json!({"go": 1})).unwrap_err().to_string();
    assert!(fault.contains("speed") && old.session.tick == Tick(0), "{fault}");
}

#[test]
fn nothing_is_left_of_a_note_that_nobody_keeps() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    let count = || std::fs::read_dir(folder.path().join(keep::FOLDER)).unwrap().count();
    window(&mut host, &[key(KEY_F7)]);
    assert_eq!(count(), 1);
    // Words are not lost by one press.
    window(&mut host, &[Input::Text("hm".into())]);
    window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
    assert!(host.notes.is_open());
    window(&mut host, &[key(KEY_ESCAPE)]);
    assert!(!host.notes.is_open());
    let until = Instant::now() + Duration::from_secs(20);
    while count() > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(count(), 0);
}

#[test]
fn words_on_the_card_outlive_the_window_and_the_program() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("stuck here".into())]);
    // If it ends now without another word, this is what is left.
    let draft = folder.path().join(keep::FOLDER).join("1/draft.json");
    let draft: Value = serde_json::from_str(&std::fs::read_to_string(draft).unwrap()).unwrap();
    assert_eq!((&draft["text"], &draft["pid"]), (&json!("stuck here"), &json!(std::process::id())));
    host.end_notes();
    let root = folder.path().join(keep::FOLDER).join("1");
    drop(host);
    let note: Value = serde_json::from_str(&std::fs::read_to_string(root.join(keep::NOTE)).unwrap()).unwrap();
    assert_eq!(note["text"], "stuck here");
}

#[test]
fn a_gamepad_alone_says_it_too() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    let pad = |button, down| Input::PadButton { pad: 1, button, down };
    let start = pad(6, true);
    assert!(!host.note_window(&start), "Start alone is for the game");
    host.note_window(&pad(6, false));
    host.session.controls.input(&pad(4, true));
    window(&mut host, &[pad(4, true), start.clone(), pad(6, false), pad(4, false)]);
    assert!(host.notes.is_open() && !host.session.controls.pressed("pad start"));
    // To the right, until the crate is there.
    let crate_at = host.place_of("crate").unwrap();
    host.note_window(&Input::PadAxis { pad: 1, axis: 0, value: 1. });
    let card = |host: &Host<Pond>| host.notes.card.as_ref().unwrap().pointer;
    host.notes.card.as_mut().unwrap().pointer = Vec2::new(crate_at.position.x - 5., crate_at.get_center().y);
    while !crate_at.has_point(card(&host)) {
        host.tend_notes(false, Duration::from_millis(16));
    }
    host.note_window(&Input::PadAxis { pad: 1, axis: 0, value: 0. });
    window(&mut host, &[Input::PadAxis { pad: 1, axis: 5, value: 1. }]);
    host.notes.menu.ui().unwrap().act("note/words/too-slow", agentengine_ui::Act::Click).unwrap();
    window(&mut host, &[]);
    window(&mut host, &[start]);
    let (_, note) = kept(&mut host, &folder, 1);
    assert_eq!((&note["text"], &note["point"]["entity"]["name"]), (&json!("too slow"), &json!("crate")), "{note:#}");
}

#[test]
fn what_cannot_be_kept_is_said() {
    let (folder, mut host) = pond();
    steps(&mut host, 100);
    host.other("tune", &json!({"do": "set", "path": "player/legs/speed", "value": 5})).unwrap().unwrap();
    host.other("note", &json!({"text": "why", "at": [1, 1]})).unwrap().unwrap();
    let (_, note) = kept(&mut host, &folder, 1);
    assert!(note["missing"][0].as_str().is_some_and(|text| text.contains("changed from outside")), "{note:#}");
    assert!(note["tuned"].is_string() && note["by"] == "agent" && note["point"]["entity"].is_null(), "{note:#}");
    // Only what nobody has interrupted is in the next one.
    steps(&mut host, 40);
    host.other("note", &json!({"text": "fish", "at": [60, 55]})).unwrap().unwrap();
    let (_, note) = kept(&mut host, &folder, 2);
    assert_eq!((&note["recorded"], &note["ago"]), (&json!([100, 140]), &json!(40)), "{note:#}");
    assert!(note["point"]["widget"].as_str().unwrap().starts_with("hud"), "{note:#}");
    for (args, says) in [
        (json!({"text": " "}), "needs the `text`"),
        (json!({"text": "a", "at": [5000, 2]}), "outside of the picture"),
        (json!({"text": "a", "at": 3}), "no pixel"),
    ] {
        let fault = host.other("note", &args).unwrap().unwrap_err().to_string();
        assert!(fault.contains(says), "{fault}");
    }
}

#[test]
fn a_game_keeps_its_own_key() {
    let (_folder, mut host) = pond();
    host.session.settings.note_key.clear();
    window(&mut host, &[key(KEY_F7)]);
    assert!(!host.notes.is_open());
    host.session.settings.note_key = "d".into();
    window(&mut host, &[key(KEY_D)]);
    assert!(!host.notes.is_open());
    host.session.settings.note_key = "n".into();
    window(&mut host, &[key(KEY_N)]);
    assert!(host.notes.is_open());
}

/// With `AGENTENGINE_LOOK=folder` the pictures stay there, for somebody who looks at them.
#[test]
fn the_card_is_whole_in_every_window() {
    let (_folder, mut host) = pond();
    steps(&mut host, 10);
    for (size, pad) in [([480, 270], false), ([640, 480], false), ([1280, 720], true), ([2560, 1440], false)] {
        host.size = size;
        window(&mut host, &[key(KEY_F7)]);
        host.notes.card.as_mut().unwrap().page.pad = pad;
        let at = host.place_of("crate").unwrap().get_center();
        window(&mut host, &[Input::Move { at, delta: Vec2::ZERO }]);
        host.notes.card.as_mut().unwrap().looked -= LOOK;
        window(&mut host, &[]);
        window(&mut host, &[Input::Text("too fast here, and the crate does not fall".into())]);
        let picture = host.take(&Shot::new(size)).unwrap();
        if let Some(folder) = std::env::var_os("AGENTENGINE_LOOK") {
            picture.write_png(PathBuf::from(folder).join(format!("note-{}.png", size[0]))).unwrap();
        }
        let ui = host.notes.menu.ui().unwrap();
        assert!(ui.problems().is_empty(), "{size:?} {:#?}\n{}", ui.problems(), ui.tree());
        window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
        window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
        assert!(!host.notes.is_open());
    }
}

#[test]
fn the_window_says_which_key_it_is_until_there_is_a_note() {
    let (_folder, mut host) = pond();
    let line = |host: &Host<Pond>| host.notes.line.as_ref().map(|(text, _)| text.clone()).unwrap_or_default();
    window(&mut host, &[]);
    assert_eq!(line(&host), "F7: tell the agent what is wrong");
    host.note_verb(&json!({"text": "slow"})).unwrap();
    (host.notes.told, host.notes.line) = (false, None);
    window(&mut host, &[]);
    assert_eq!(line(&host), "");
}

/// The whole way of an event in a window, with the offers, the chat, the panel and the menu that also want it.
#[test]
fn the_window_gives_the_card_everything_before_all_others() {
    let (folder, mut host) = pond();
    steps(&mut host, 5);
    host.panel.open = true;
    let args = crate::args::Args { mute: true, ..Default::default() };
    let mut screen = crate::run::Screen::new(host, &args).unwrap();
    screen.input(key(KEY_F7));
    assert!(screen.host.tend_notes(false, Duration::ZERO));
    for input in [Input::Text("walk ".into()), key(KEY_D), up(KEY_D), Input::Text("d".into())] {
        screen.input(input);
    }
    screen.host.describe_notes([1280, 720], true).unwrap();
    assert!(screen.host.tend_notes(false, Duration::ZERO));
    assert_eq!(screen.host.session.controls.axis("walk"), 0.);
    screen.input(key(KEY_F7));
    assert!(!screen.host.tend_notes(false, Duration::ZERO));
    let (_, note) = kept(&mut screen.host, &folder, 1);
    assert_eq!(note["text"], "walk d");
    // The panel is as it was.
    assert!(screen.host.panel.open);
}
