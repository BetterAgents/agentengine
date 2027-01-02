use super::*;
use crate::prelude::*;

const SCRIPT: &str = r#"
[[beat]]
label = "arrival"
seconds = 4
camera = "wide"
moves.ada = [1, 0, 0]
moves.ben = [2, 0, 0]
looks.ada = [2, 0, 0]
animations.ada = "idle"
hook = "arrive"
[[beat]]
label = "knock"
seconds = 5
camera = "close"
speaker = "ada"
say = "Who is there?"
sound = "coin"
hook = "knock"
[[beat]]
label = "door"
seconds = 3
moves.door = [0, 4, 0]
hook = "open"
[[beat]]
label = "enter"
camera = "inside"
seconds = 8
moves.ben = [0, 0, -5]
fade = 1
"#;

static INTRO: Tuning<Sequence> = Tuning::new("intro.toml", SCRIPT);

#[derive(Clone, Reflect)]
struct Test {
    world: World,
    scene: Cutscene,
    hooks: Vec<String>,
    short: bool,
}

impl Game for Test {
    const NAME: &str = "entrance";
    type Command = bool;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world =
            if start.files().text("scenes/main.toml").is_some() { start.load("main")? } else { start.world() };
        for name in ["ada", "ben", "door", "wide", "close", "inside"] {
            let who = world.spawn(name);
            world.with(who, Transform::default());
            if name == "ada" {
                world.with(who, Animator::new("mannequin"));
            }
            if matches!(name, "wide" | "close" | "inside") {
                world.with(who, Camera::fov(60.));
            }
        }
        Ok(Self { world, scene: Cutscene::start(), hooks: Vec::new(), short: false })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<bool>) {
        if step.commands.contains(&true) {
            self.scene.skip();
        }
        let script = if self.short { &SHORT } else { &INTRO };
        let read = step.commands.contains(&false);
        self.scene.play(
            script,
            &mut self.world,
            step,
            |name, _| name == "read" && read,
            |key| self.hooks.push(key.to_owned()),
        );
    }
}

#[test]
fn watching_skipping_and_resuming_leave_the_same_game() {
    let folder = tempfile::tempdir().unwrap();
    let start = || Play::<Test>::in_folder(folder.path(), 1, None).unwrap().still();
    let mut play = start();
    play.step(1199);
    assert!(play.game().scene.active());
    play.step(1);
    assert!(!play.game().scene.active());
    assert_eq!(play.game().hooks, ["arrive", "knock", "open"]);
    assert_eq!(play.game().world.global(play.game().world.find("door").unwrap()).origin.y, 4.);
    for tenth in 0..10 {
        let mut other = start();
        other.step(120 * tenth);
        let saved = other.save_bytes();
        other.send(true).step(1);
        assert_eq!(other.hash(), play.hash(), "skip at {tenth}/10");
        other.load_bytes(&saved).unwrap();
        other.step(1200 - 120 * tenth);
        assert_eq!(other.hash(), play.hash(), "resume at {tenth}/10");
    }
}

#[test]
fn a_bad_first_file_and_rejected_edits() {
    static FILE: Tuning<Sequence> = Tuning::new("bad.toml", "[[beat]]\nlabel='bad'\nsecond=1");
    assert!(FILE.try_get().unwrap_err().iter().any(|f| f.line == 3 && f.fix.contains("seconds")));
    FILE.replace(SCRIPT).unwrap();
    assert!(FILE.replace(&SCRIPT.replace("arrival", "door")).is_err());
    assert_eq!(FILE.get().beat[0].label, "arrival");
}

static SHORT: Tuning<Sequence> = Tuning::new(
    "short.toml",
    r#"
[[beat]]
label = "start"
seconds = 0.05
wait = "read"
hook = "ask"
[[beat]]
label = "end"
seconds = 0.05
moves.door = [0, 4, 0]
hook = "open"
"#,
);

#[test]
fn a_signal_timeout_or_skip_all_open_the_door_once() {
    let folder = tempfile::tempdir().unwrap();
    let start = || {
        let mut game = Play::<Test>::in_folder(folder.path(), 1, None).unwrap().still();
        game.game_mut().short = true;
        game
    };
    let mut watched = start();
    watched.step(6);
    assert!(watched.log().iter().any(|s| s.contains("timed out waiting for `read`")), "{:?}", watched.log());
    assert_eq!(watched.game().hooks, ["ask", "open"]);
    let mut read = start();
    read.send(false).step(4);
    assert_eq!(read.hash(), watched.hash());
    for tick in 0..6 {
        let mut skipped = start();
        skipped.step(tick).send(true).step(1);
        assert_eq!(skipped.hash(), watched.hash(), "at {tick}");
    }
}

#[test]
fn edits_reach_the_world_that_resumes_play() {
    check_edit(false);
}

#[test]
fn recording_just_after_an_edit_captures_the_resuming_world() {
    check_edit(true);
}

fn check_edit(record: bool) {
    let root = tempfile::tempdir().unwrap();
    let scenes = root.path().join("assets/scenes");
    std::fs::create_dir_all(&scenes).unwrap();
    let path = scenes.join("main.toml");
    std::fs::write(&path, "[entities.lamp]\nat = [0, 1, 2]").unwrap();
    let mut game = Play::<Test>::in_folder(root.path(), 1, None).unwrap();
    game.step(1);
    game.load_bytes(&game.save_bytes()).unwrap();
    std::fs::write(&path, "[entities.lamp]\nat = [0, 7, 2]").unwrap();
    game.host.session.reload_scenes().unwrap();
    assert_eq!(game.get("world/lamp/transform/position/y").unwrap(), 7.);
    if record {
        game.host.session.record().unwrap();
        game.send(true).step(1);
        let replay = game.host.session.finish().unwrap();
        game.host.session.play(replay).unwrap();
        game.step(1);
    } else {
        game.load_bytes(&game.save_bytes()).unwrap();
        game.send(true).step(1);
    }
    assert_eq!(game.get("world/lamp/transform/position/y").unwrap(), 7.);
}

#[test]
fn reordering_beats_cannot_skip_a_hook() {
    let root = tempfile::tempdir().unwrap();
    let mut game = Play::<Test>::in_folder(root.path(), 1, None).unwrap();
    game.step(241);
    let (before, rest) = SCRIPT.split_once("[[beat]]\nlabel = \"knock\"").unwrap();
    let (knock, rest) = rest.split_once("[[beat]]\nlabel = \"door\"").unwrap();
    INTRO.replace(&format!("{before}[[beat]]\nlabel = \"door\"{rest}\n[[beat]]\nlabel = \"knock\"{knock}")).unwrap();
    game.send(true).step(1);
    assert_eq!(game.game().hooks, ["arrive", "knock", "open"]);
}

#[test]
fn edited_labels_do_not_replay_hooks_or_consume_the_next_beat() {
    let root = tempfile::tempdir().unwrap();
    let mut game = Play::<Test>::in_folder(root.path(), 1, None).unwrap();
    game.step(721);
    INTRO.replace(&SCRIPT.replace("arrival", "opening")).unwrap();
    game.send(true).step(1);
    assert_eq!(game.game().hooks, ["arrive", "knock", "open"]);
    assert_eq!(game.get("world/ben/transform/position/z").unwrap(), -5.);
}

#[test]
fn a_hook_can_have_the_same_name_in_two_beats() {
    let root = tempfile::tempdir().unwrap();
    let mut game = Play::<Test>::in_folder(root.path(), 1, None).unwrap();
    let text = "[[beat]]\nlabel='a'\nseconds=5\nhook='bell'\n";
    let next = text.replace("'a'", "'c'");
    INTRO.replace(&format!("{text}{next}")).unwrap();
    game.step(240);
    INTRO.replace(&next).unwrap();
    game.step(1);
    assert_eq!(game.game().hooks, ["bell", "bell"]);
    assert_eq!(game.game().scene.elapsed, 1);
}
