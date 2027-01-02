use super::*;
use crate::prelude::*;
use agentengine_platform::{KEY_D, KEY_ENTER, KEY_ESCAPE, KEY_F7, KEY_N, KEY_Q};
use agentengine_reflect::serde_json;
use agentengine_sim::Replay;
use agentengine_ui::Role;
use std::path::PathBuf;

/// These do something else than to walk.
const SAVE: f32 = 100.;
const LOAD: f32 = 101.;
const QUIT: f32 = 102.;
const FEED: f32 = 103.;

/// How it moves.
#[derive(Clone, Reflect, Component)]
struct Legs {
    speed: f32,
}
#[derive(Clone, Reflect)]
struct Pond {
    world: World,
    fish: u32,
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
        Ok(Self { world: start.load("level")?, fish: start.kept("fish").unwrap_or(3) })
    }
    fn controls(&self, keys: &Controls, commands: &mut Vec<f32>) {
        // Without an action.
        commands.extend(keys.pressed("f6").then_some(FEED));
        let walk = keys.axis("walk");
        commands.extend((walk != 0.).then_some(walk));
    }
    fn step(&mut self, step: &mut Step<f32>) {
        let Some(hero) = self.world.find("player") else { return };
        let speed = self.world.get::<Legs>(hero).map_or(0., |legs| legs.speed);
        for way in step.commands {
            match *way {
                SAVE => return step.save("slot"),
                LOAD => return step.load("slot"),
                QUIT => return step.quit(),
                FEED => {
                    self.fish += 1;
                    return;
                }
                _ => {}
            }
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
    fn ui(&self, ui: &mut Ui, send: &mut Vec<f32>) {
        ui.anchor(Anchor::TopLeft).id("hud").panel(|ui| ui.label("3 fish"));
        ui.anchor(Anchor::TopRight).id("menu").panel(|ui| {
            if ui.button("Feed").clicked() {
                send.push(FEED);
            }
            ui.id("key").binding("", &mut agentengine_ui::Binding::default());
        });
    }
}

const LEVEL: &str = "[entities.sky]\nsky.mood = 'day'\n\n\
                     [entities.camera]\ncamera = {}\nat = [0, 1, 8]\n\
                     [entities.player]\nmesh.ball = { radius = 0.6 }\nlegs.speed = 9\nat = [0, 1, 0]\n\
                     [entities.crate]\nmesh.box = { size = [1.2, 1.2, 1.2] }\nat = [2.5, 1, 0]\n";

fn pond() -> (tempfile::TempDir, Host<Pond>) {
    pond_with(LEVEL)
}
fn pond_with(level: &str) -> (tempfile::TempDir, Host<Pond>) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("assets/scenes")).unwrap();
    std::fs::write(folder.path().join("assets/scenes/level.toml"), level).unwrap();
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
    let holds = host.tend_notes(Place::Alone, Duration::from_millis(16));
    let size = host.size;
    host.describe_notes(size, true).unwrap();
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
    assert!(hands.contains("-1.00 walk 1 (d) down, q (no action) down\n"), "{hands}");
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
    let (kept, _) = kept(&mut host, &folder, 1);
    let again = || {
        let mut again = Host::new(Session::<Pond>::new(5, None, folder.path().to_owned()).unwrap());
        again.remember();
        again
    };
    let mut same = again();
    let way = same.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!((&way["played"], &way["said"]), (&json!(true), &json!([])), "{way}");
    assert_eq!((same.session.hash(), same.session.tick), (host.session.hash(), Tick(200)));
    // It remembers them without the recording: whoever goes back plays on alone, and can look at all of it.
    let at = x(&same.session.save());
    assert_eq!(same.history.get::<Tape<Pond>>().unwrap().len(), 200);
    same.back(60).unwrap();
    assert!((x(&same.session.save()) - (at - 9.)).abs() < 0.01 && !same.session.is_played());
    steps(&mut same, 30);
    assert!((x(&same.session.save()) - (at - 9.)).abs() < 0.01, "the recording goes on");
    same.session.controls.input(&key(KEY_D));
    steps(&mut same, 20);
    assert!((x(&same.session.save()) - (at - 6.)).abs() < 0.01, "{at} {}", x(&same.session.save()));
    let mut same = again();
    same.note_verb(&json!({"go": 1})).unwrap();
    let tape = same.history.take::<Tape<Pond>>().unwrap();
    let mut seen = 0;
    same.replay(&tape, &mut |host, _| {
        seen += 1;
        Ok(host.session.tick.0 == seen)
    })
    .unwrap();
    assert_eq!(seen, 200);

    // This build leads elsewhere from some tick on. What came of that is no way back from the state of the note.
    let mut state: Value = serde_json::from_slice(&std::fs::read(kept.join("now.state")).unwrap()).unwrap();
    let replay = std::fs::read(kept.join("last.replay")).unwrap();
    let mut other = Replay::from_bytes(&replay).unwrap();
    other.commands.retain(|(tick, _)| tick.0 != 101);
    std::fs::write(kept.join("last.replay"), other.to_bytes()).unwrap();
    let mut old = again();
    let way = old.note_verb(&json!({"go": 1})).unwrap();
    assert_eq!((&way["played"], &way["astray"], old.session.tick), (&json!(false), &json!(100), Tick(200)), "{way}");
    assert_eq!(old.session.hash(), host.session.hash());
    assert_eq!(old.history.get::<Tape<Pond>>().unwrap().len(), 0);
    std::fs::write(kept.join("last.replay"), replay).unwrap();

    // Another game would be reached with this build. The state counts.
    player(&mut state)["transform"]["position"][0] = 40.into();
    std::fs::write(kept.join("now.state"), state.to_string()).unwrap();
    let mut other = again();
    let way = other.note_verb(&json!({"go": 1})).unwrap();
    assert!(way["played"] == false && way["astray"] == 200, "{way}");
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
    let count = (0..2000).take_while(|_| {
        host.tend_notes(Place::Alone, Duration::from_millis(16));
        !crate_at.has_point(card(&host))
    });
    assert!(count.count() < 2000, "the stick does not move it there");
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
    for (size, pad) in
        [([480, 270], false), ([480, 270], true), ([640, 480], false), ([1280, 720], true), ([2560, 1440], false)]
    {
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
            picture
                .write_png(PathBuf::from(folder).join(format!("note-{}{}.png", size[0], if pad { "-pad" } else { "" })))
                .unwrap();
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
    assert!(host.notes.writing.len() == 1 && line(&host).starts_with("F7"), "the player has not said it");
    (host.notes.told, host.notes.line) = (false, None);
    window(&mut host, &[]);
    assert_eq!(line(&host), "");
}

#[test]
fn a_note_says_when_it_is_kept_and_when_it_is_not() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    let line = |host: &Host<Pond>| host.notes.line.as_ref().map(|(text, _)| text.clone()).unwrap_or_default();
    let done = |host: &mut Host<Pond>| {
        let until = Instant::now() + Duration::from_secs(20);
        while !host.notes.writing.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
            window(host, &[]);
        }
    };
    let write = |host: &mut Host<Pond>| {
        window(host, &[key(KEY_F7), up(KEY_F7)]);
        window(host, &[Input::Text("dark".into())]);
    };
    write(&mut host);
    window(&mut host, &[key(KEY_ENTER)]);
    assert!(line(&host).starts_with("Keeping note 1") || line(&host).contains("is kept"), "{}", line(&host));
    done(&mut host);
    assert_eq!(line(&host), "Note 1 is kept. The agent sees it.");
    assert!(!folder.path().join(keep::FOLDER).join("1/writing").exists());

    // Something lies where the note shall be.
    write(&mut host);
    std::fs::create_dir_all(folder.path().join(keep::FOLDER).join("2/note.json/x")).unwrap();
    window(&mut host, &[key(KEY_ENTER)]);
    done(&mut host);
    assert!(line(&host).starts_with("The note could not be kept: "), "{}", line(&host));
    let fault = host.session.log(Tick(0)).pop().unwrap().1;
    assert_eq!(fault["level"], "error", "{fault}");

    // An agent does not hold the window up, and asks.
    let number = host.note_verb(&json!({"text": "too fast"})).unwrap()["note"].as_u64().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while host.note_verb(&json!({"ready": number})).unwrap()["ready"] == false && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(host.note_verb(&json!({"ready": number})).unwrap()["ready"], true);
    assert!(host.note_verb(&json!({"ready": 2})).is_err());
}

#[test]
fn words_that_are_taken_away_do_not_come_back() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("a".into())]);
    let root = folder.path().join(keep::FOLDER).join("1");
    assert!(root.join("draft.json").exists());
    window(&mut host, &[key(agentengine_platform::KEY_BACKSPACE)]);
    assert!(host.notes.is_open() && !root.join("draft.json").exists());
    window(&mut host, &[Input::Text("b".into())]);
    window(&mut host, &[key(KEY_ESCAPE)]);
    window(&mut host, &[key(KEY_ESCAPE)]);
    // At once, also if the program ends before the rest of it is gone.
    assert!(!host.notes.is_open() && !root.join("draft.json").exists());
}

#[test]
fn what_is_written_in_the_last_moment_counts() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    // All of it before the next picture, as on a slow computer. The letters of the game keys too.
    let all =
        [key(KEY_F7), up(KEY_F7), key(KEY_D), Input::Text("dark".into()), up(KEY_D), key(KEY_ENTER), up(KEY_ENTER)];
    window(&mut host, &all);
    assert!(!host.notes.is_open() && host.session.controls.axis("walk") == 0.);
    assert_eq!(kept(&mut host, &folder, 1).1["text"], "dark");
    // The key that ends it comes with the last word.
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("too ".into())]);
    window(&mut host, &[Input::Text("slow".into()), key(KEY_F7)]);
    assert_eq!(kept(&mut host, &folder, 2).1["text"], "too slow");
    // And so does the end of the window.
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("so ".into())]);
    host.note_window(&Input::Text("loud".into()));
    host.end_notes();
    assert_eq!(kept(&mut host, &folder, 3).1["text"], "so loud");
}

#[test]
fn what_was_held_before_the_card_ends_for_whoever_has_it() {
    let (_folder, mut host) = pond();
    host.session.controls.input(&key(KEY_Q));
    window(&mut host, &[key(KEY_F7), up(KEY_F7)]);
    assert!(host.note_window(&key(KEY_D)) && host.note_window(&up(KEY_D)));
    // A key for talking was down. It writes nothing, and whoever listens hears that it comes up.
    let repeat = Input::Key { code: KEY_Q, label: KEY_Q, down: true, repeat: true };
    window(&mut host, &[repeat, Input::Text("q".into())]);
    assert_eq!(host.notes.card.as_ref().unwrap().page.text, "");
    assert!(!host.note_window(&up(KEY_Q)));
    // What closes the card comes up for nobody else.
    window(&mut host, &[key(KEY_ESCAPE)]);
    assert!(!host.notes.is_open() && host.note_window(&up(KEY_ESCAPE)) && !host.note_window(&up(KEY_ESCAPE)));
}

#[test]
fn a_key_that_writes_opens_the_card_and_is_a_letter_on_it() {
    let (folder, mut host) = pond();
    host.session.settings.note_key = "n".into();
    let n = || [key(KEY_N), Input::Text("n".into()), up(KEY_N)];
    window(&mut host, &n());
    assert!(host.notes.is_open());
    window(&mut host, &n());
    window(&mut host, &[Input::Text("o".into()), key(KEY_ENTER)]);
    assert_eq!(kept(&mut host, &folder, 1).1["text"], "no");
}

#[test]
fn a_window_of_another_size_points_at_the_same_things() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    let old = host.place_of("crate").unwrap().get_center();
    window(&mut host, &[key(KEY_F7)]);
    host.size = [1000, 900];
    let now = host.place_of("crate").unwrap().get_center();
    assert!((old - now).length() > 50.);
    window(&mut host, &[Input::Move { at: now, delta: Vec2::ZERO }]);
    host.notes.card.as_mut().unwrap().looked -= LOOK;
    window(&mut host, &[]);
    let over = host.notes.card.as_ref().unwrap().page.over.clone().unwrap();
    assert!(over.0 == "crate" && over.1.has_point(now), "{over:?} {now:?}");
    let click = |down| Input::Button { button: 1, down, at: now, double: false };
    window(&mut host, &[click(true), click(false)]);
    window(&mut host, &[Input::Text("here".into()), key(KEY_ENTER)]);
    let (_, note) = kept(&mut host, &folder, 1);
    assert_eq!((&note["point"]["entity"]["name"], &note["size"]), (&json!("crate"), &json!([1280, 720])), "{note:#}");
    // The ring is drawn in the picture, which has the old size.
    let at = note["point"]["at"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap() as f32).collect::<Vec<_>>();
    assert!((Vec2::new(at[0], at[1]) - old).length() < 4., "{at:?} {old:?}");
}

#[test]
fn a_note_has_what_the_game_counts_and_has_just_told() {
    let (folder, mut host) = pond();
    steps(&mut host, 30);
    host.session.note("the door opens");
    steps(&mut host, 30);
    host.note_verb(&json!({"text": "why"})).unwrap();
    let (_, note) = kept(&mut host, &folder, 1);
    assert_eq!((&note["state"]["fish"], &note["log"]), (&json!(3), &json!([[0.5, "the door opens"]])), "{note:#}");
    assert_eq!(note["self"]["own"], json!(["legs"]));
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
    assert!(screen.host.tend_notes(Place::Alone, Duration::ZERO));
    for input in [Input::Text("walk ".into()), key(KEY_D), up(KEY_D), Input::Text("d".into())] {
        screen.input(input);
    }
    screen.host.describe_notes([1280, 720], true).unwrap();
    assert!(screen.host.tend_notes(Place::Alone, Duration::ZERO));
    assert_eq!(screen.host.session.controls.axis("walk"), 0.);
    screen.input(key(KEY_F7));
    assert!(!screen.host.tend_notes(Place::Alone, Duration::ZERO));
    let (_, note) = kept(&mut screen.host, &folder, 1);
    assert_eq!(note["text"], "walk d");
    // The panel is as it was.
    assert!(screen.host.panel.open);
}

/// In a lobby somebody can play alone, and then nobody else waits. In a room the others do.
#[test]
fn only_a_room_goes_on_behind_the_card() {
    use std::cell::Cell;
    use std::rc::Rc;
    struct Live(Place, Rc<Cell<u32>>);
    impl crate::run::LiveStep<Pond> for Live {
        fn step(&mut self, _: &mut Host<Pond>) -> Result {
            self.1.set(self.1.get() + 1);
            Ok(())
        }
        fn place(&self) -> Place {
            self.0
        }
    }
    let places = [
        (Place::Alone, false),
        #[cfg(feature = "p2p")]
        (Place::Host, true),
        #[cfg(feature = "p2p")]
        (Place::Guest, true),
    ];
    for (place, goes_on) in places {
        let (folder, mut host) = pond();
        host.history = Held::default();
        let args = crate::args::Args { mute: true, ..Default::default() };
        let mut screen = crate::run::Screen::new(host, &args).unwrap();
        let steps = Rc::new(Cell::new(0));
        screen.live = Some(Box::new(Live(place, steps.clone())));
        screen.advance(false, Duration::from_millis(50)).unwrap();
        assert!(steps.replace(0) > 0);
        screen.input(key(KEY_F7));
        assert_eq!(screen.host.tend_notes(place, Duration::ZERO), !goes_on);
        screen.input(Input::Text("slow".into()));
        screen.advance(false, Duration::from_millis(50)).unwrap();
        assert_eq!(steps.get() > 0, goes_on, "{place:?}");
        screen.input(key(KEY_ENTER));
        screen.host.tend_notes(place, Duration::ZERO);
        let (_, note) = kept(&mut screen.host, &folder, 1);
        assert_eq!((&note["text"], note["room"] == true), (&json!("slow"), goes_on));
        let missing = note["missing"][0].as_str().unwrap();
        assert!(missing.contains(if goes_on { "a game in a room" } else { "does not remember" }), "{missing}");
    }
}

/// Whoever enters a room keeps the card, and the key for the next one.
#[cfg(feature = "p2p")]
#[test]
fn the_card_goes_along_into_a_room_and_back() {
    let (folder, mut host) = pond();
    steps(&mut host, 10);
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("the door".into())]);
    let (_other, mut room) = pond();
    room.notes = Notes::default();
    let old = host.exchange(room);
    window(&mut host, &[Input::Text(" is shut".into()), key(KEY_ENTER)]);
    let (_, note) = kept(&mut host, &folder, 1);
    assert_eq!((&note["text"], &note["tick"]), (&json!("the door is shut"), &json!(10)));
    window(&mut host, &[key(KEY_F7)]);
    assert!(host.notes.is_open());
    host.exchange(old);
    assert!(host.notes.is_open() && host.notes.is_in_window);
}

/// In a split screen they mean their own half.
#[test]
fn each_half_of_the_picture_has_its_own_player() {
    let halves = "[entities.sky]\nsky.mood = 'day'\n\
                  [entities.camera]\ncamera.player = 1\nrig = { target = 'player' }\nat = [0, 1, 8]\n\
                  [entities.second]\ncamera.player = 2\nrig = { target = 'other' }\nat = [0, 1, 8]\n\
                  [entities.player]\nmesh.ball = { radius = 0.6 }\nlegs.speed = 9\nat = [0, 1, 0]\n\
                  [entities.other]\nmesh.ball = { radius = 0.6 }\nlegs.speed = 3\nat = [20, 1, 0]\n";
    let (folder, mut host) = pond_with(halves);
    steps(&mut host, 2);
    for (number, x, name) in [(1, 320, "player"), (2, 960, "other")] {
        host.note_verb(&json!({"text": "slow", "at": [x, 360]})).unwrap();
        let (_, note) = kept(&mut host, &folder, number);
        assert_eq!((&note["point"]["player"], &note["self"]["name"]), (&json!(number), &json!(name)), "{note:#}");
    }
}

#[test]
fn each_half_of_a_flat_picture_has_its_own_player() {
    let halves = "[entities.one]\ncamera2 = { player = 1, follow = 'player' }\n\
                  [entities.two]\ncamera2 = { player = 2, follow = 'other' }\n\
                  [entities.player]\ntransform2 = {}\n[entities.other]\ntransform2.position = [50, 0]\n";
    let (folder, mut host) = pond_with(halves);
    steps(&mut host, 2);
    for (number, x, name) in [(1, 320, "player"), (2, 960, "other")] {
        host.note_verb(&json!({"text": "slow", "at": [x, 360]})).unwrap();
        let (_, note) = kept(&mut host, &folder, number);
        assert_eq!((&note["point"]["player"], &note["self"]["name"]), (&json!(number), &json!(name)), "{note:#}");
    }
}

#[test]
fn only_what_nobody_runs_into_is_told_as_that() {
    let floor = "[entities.floor]\nsolid = {}\nmesh.box = {}\n[entities.crate]";
    // In the other world nothing stops anybody, so that says nothing.
    for (level, is_passed) in [(LEVEL.replace("[entities.crate]", floor), true), (LEVEL.to_owned(), false)] {
        let (folder, mut host) = pond_with(&level);
        let at = host.place_of("crate").unwrap().get_center();
        host.note_verb(&json!({"text": "slow", "at": [at.x, at.y]})).unwrap();
        let (_, note) = kept(&mut host, &folder, 1);
        let entity = &note["point"]["entity"];
        assert_eq!((&entity["name"], entity["passed"] == true), (&json!("crate"), is_passed), "{note:#}");
    }
}

/// On a part of the interface of the game, which has not seen it yet.
fn click_on(host: &mut Host<Pond>, role: Role) {
    let size = host.size;
    host.describe_ui(size, true).unwrap();
    let layers = host.menu.ui().unwrap().layers();
    let at = layers.iter().find(|one| one.widget.role == role).unwrap().widget.rect.get_center();
    let at = at * f64::from(host.menu.scale);
    for input in [
        Input::Move { at, delta: Vec2::ZERO },
        Input::Button { button: 1, down: true, at, double: false },
        Input::Button { button: 1, down: false, at, double: false },
    ] {
        host.menu.window(&host.session.controls, &input);
    }
}

/// The player has gone on since, and their saved games with them.
#[test]
fn whoever_goes_to_a_note_writes_loads_and_ends_nothing() {
    let (folder, mut host) = pond();
    steps(&mut host, 5);
    let slot = folder.path().join(".x/saves/slot.json");
    for (number, last) in [(1, SAVE), (2, LOAD), (3, QUIT)] {
        steps(&mut host, 20);
        host.session.send(last);
        steps(&mut host, 1);
        host.note_verb(&json!({"text": "why"})).unwrap();
        kept(&mut host, &folder, number);
    }
    drop(host);
    let wanted = std::fs::read(&slot).unwrap();
    std::fs::write(&slot, [&wanted[..], b" "].concat()).unwrap();
    for number in 1..=3 {
        let mut host = Host::new(Session::<Pond>::new(1, None, folder.path().to_owned()).unwrap());
        host.remember();
        // As the program does that is started for a note.
        host.session.leave_no_trace();
        host.go_to_note(number, false).unwrap();
        assert!(!host.session.quit, "{number}");
        host.session.send(SAVE);
        steps(&mut host, 1);
        drop(host);
        assert_eq!(std::fs::read(&slot).unwrap().len(), wanted.len() + 1, "{number}");
    }
}

#[test]
fn a_key_that_comes_up_behind_another_window_is_new_later() {
    let (_folder, mut host) = pond();
    window(&mut host, &[key(KEY_F7), up(KEY_F7), key(KEY_D)]);
    window(&mut host, &[Input::Focus(false), Input::Focus(true)]);
    window(&mut host, &[key(KEY_ESCAPE), up(KEY_ESCAPE)]);
    assert!(!host.notes.is_open() && !host.note_window(&key(KEY_D)) && !host.note_window(&up(KEY_D)));
}

#[test]
fn a_letter_that_is_held_is_written_again_and_again() {
    let (_folder, mut host) = pond();
    let repeat = |code| Input::Key { code, label: code, down: true, repeat: true };
    // In a field of the game.
    for input in [key(KEY_D), Input::Text("d".into()), repeat(KEY_D), Input::Text("d".into()), up(KEY_D)] {
        assert!(!host.note_window(&input), "{input:?}");
    }
    // On the card, but not the one that has opened it.
    host.session.settings.note_key = "n".into();
    let n = || Input::Text("n".into());
    window(&mut host, &[key(KEY_N), n(), repeat(KEY_N), n()]);
    window(&mut host, &[repeat(KEY_N), n(), up(KEY_N)]);
    window(&mut host, &[key(KEY_N), n(), repeat(KEY_N), n(), up(KEY_N)]);
    assert_eq!(host.notes.card.as_ref().unwrap().page.text, "nn");
}

#[test]
fn what_was_clicked_just_before_still_counts() {
    let (_folder, mut host) = pond();
    steps(&mut host, 2);
    click_on(&mut host, Role::Button);
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[key(KEY_ESCAPE)]);
    steps(&mut host, 1);
    assert_eq!(host.session.state.game.fish, 4);
}

#[test]
fn a_note_that_cannot_be_written_stays_on_the_card() {
    let (folder, mut host) = pond();
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("da".into())]);
    // Nobody can write over a folder.
    let draft = folder.path().join(keep::FOLDER).join("1/draft.json");
    std::fs::remove_file(&draft).unwrap();
    std::fs::create_dir_all(draft.join("x")).unwrap();
    window(&mut host, &[Input::Text("rk".into()), key(KEY_ENTER)]);
    let card = host.notes.card.as_ref().unwrap();
    assert!(card.page.text == "dark" && !card.page.fault.is_empty());
    std::fs::remove_dir_all(&draft).unwrap();
    window(&mut host, &[key(KEY_ENTER)]);
    assert_eq!(kept(&mut host, &folder, 1).1["text"], "dark");
    // The end of the window tells it too.
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("slow".into())]);
    std::fs::create_dir_all(folder.path().join(keep::FOLDER).join("2/note.json/x")).unwrap();
    host.end_notes();
    assert_eq!(host.session.log(Tick(0)).pop().unwrap().1["level"], "error");
}

#[test]
fn a_room_has_what_the_hands_did_too() {
    let (folder, mut host) = pond();
    host.history = Held::default();
    for tick in 0..40 {
        if tick == 10 {
            host.session.controls.input(&key(KEY_D));
        }
        // Two pictures for a tick.
        host.keep_hands(true);
        host.keep_hands(true);
        steps(&mut host, 1);
    }
    let card = host.begin_note(Vec2::ZERO, true).unwrap();
    host.notes.writing.push(card.draft.publish(card.facts, [0.; 2], false).unwrap());
    let (note, _) = kept(&mut host, &folder, 1);
    let hands = std::fs::read_to_string(note.join("hands.txt")).unwrap();
    assert!(hands.contains("-0.50 walk 1 (d) down"), "{hands}");
    host.keep_hands(false);
    assert!(host.notes.hands.is_empty());
}

#[test]
fn a_stick_goes_from_one_end_to_the_other() {
    let (folder, mut host) = pond();
    for value in [-1., 1.] {
        host.session.controls.input(&Input::PadAxis { pad: 0, axis: 0, value });
        steps(&mut host, 2);
    }
    host.note_verb(&json!({"text": "slow"})).unwrap();
    let (note, _) = kept(&mut host, &folder, 1);
    let hands = std::fs::read_to_string(note.join("hands.txt")).unwrap();
    assert!(hands.contains(" -1.00") && hands.contains(" 1.00") && !hands.contains("down"), "{hands}");
}

#[test]
fn a_half_stays_with_its_player_when_the_window_gets_another_form() {
    let (wide, high) = ([1280, 720], [720, 1280]);
    let go = |at, from, to| Way::of(at, 2, from, to).go(at);
    // The middle of the right half is that of the lower one.
    let (right, below) = (Vec2::new(961., 360.), Vec2::new(360., 961.));
    assert!((go(right, wide, high) - below).length() < 2. && (go(below, high, wide) - right).length() < 2.);
    // And nothing lies outside of its part.
    let far = go(Vec2::new(719., 1000.), high, [2560, 200]);
    assert!(far.x > 1280. && far.x < 2560. && far.y < 200., "{far:?}");
    assert_eq!(go(right, wide, wide), right);
}

#[test]
fn a_key_that_the_game_reads_or_the_player_chooses_opens_no_card() {
    let (_folder, mut host) = pond();
    steps(&mut host, 1);
    host.session.settings.note_key = "f6".into();
    window(&mut host, &[key(agentengine_platform::KEY_F6)]);
    assert!(!host.notes.is_open(), "the game asks for it by its name");
    host.session.settings.note_key = "f7".into();
    click_on(&mut host, Role::Binding);
    let size = host.size;
    host.describe_ui(size, true).unwrap();
    assert!(host.menu.ui().unwrap().waits_for_key());
    assert!(!host.note_window(&key(KEY_F7)));
}

#[test]
fn the_pointer_is_where_it_is_and_not_where_the_game_saw_it() {
    let (folder, mut host) = pond();
    steps(&mut host, 2);
    host.describe_ui([1280, 720], true).unwrap();
    let at = Vec2::new(900., 200.);
    // It goes on to a button, which takes it from the game.
    host.note_window(&Input::Move { at, delta: Vec2::ZERO });
    window(&mut host, &[key(KEY_F7)]);
    window(&mut host, &[Input::Text("dark".into()), key(KEY_ENTER)]);
    let (_, note) = kept(&mut host, &folder, 1);
    assert_eq!(note["point"]["at"], json!([900, 200]), "{note:#}");
}

#[test]
fn a_short_press_of_a_guest_is_told_before_the_host_goes_on() {
    let (folder, mut host) = pond();
    host.history = Held::default();
    steps(&mut host, 5);
    for input in [key(KEY_D), up(KEY_D)] {
        host.session.controls.input(&input);
        host.keep_hands(true);
        // It is sent, and no new tick has come.
        host.session.controls.end_tick();
        host.keep_hands(true);
    }
    assert!(host.notes.hands.len() < 4);
    steps(&mut host, 3);
    let card = host.begin_note(Vec2::ZERO, true).unwrap();
    host.notes.writing.push(card.draft.publish(card.facts, [0.; 2], false).unwrap());
    let (note, _) = kept(&mut host, &folder, 1);
    let hands = std::fs::read_to_string(note.join("hands.txt")).unwrap();
    assert!(hands.contains("walk 1 (d) down") && hands.contains("d up"), "{hands}");
    // Without a key for notes it costs nothing.
    host.session.settings.note_key.clear();
    host.keep_hands(true);
    assert!(host.notes.hands.is_empty());
}

mod again;
