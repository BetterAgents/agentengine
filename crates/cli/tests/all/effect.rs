//! A recording from the old build beside a real restart. No pictures.
use crate::helper::{CRATES, Project, says, wait_until};
use std::fs;
use std::path::Path;

const GAME: &str = r#"
use agentengine_game::prelude::*;
#[derive(Default, Clone, Reflect)]
#[reflect(default)]
struct Hop { height: i32 }
#[derive(Clone, Reflect)]
enum Command { Jump, Land, Break, Slow }
impl Game for Hop {
    const NAME: &str = "hop";
    type Command = Command;
    fn new(_: &mut Start) -> Result<Self> { Ok(Self::default()) }
    fn step(&mut self, step: &mut Step<Command>) {
        const JUMP: i32 = 3;
        // A long build can run the live game past any particular command on the tape.
        // Stall the recording worker on its first step, however much time has passed.
        static LIVE: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();
        let here = std::thread::current().id();
        if *LIVE.get_or_init(|| here) != here && std::path::Path::new("bad-start").is_file() {
            std::fs::write("capturing", "").unwrap();
            std::thread::sleep(std::time::Duration::from_secs(15));
            std::fs::remove_file("capturing").unwrap();
        }
        for command in step.commands {
            let checking = std::env::args().any(|arg| arg == "--replay");
            match command {
                Command::Jump => self.height += JUMP,
                Command::Land => self.height = 0,
                Command::Break if checking => panic!("broken spring"),
                Command::Slow if checking => {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    self.height += 1;
                }
                _ => {}
            }
        }
    }
}
fn main() {
    if std::path::Path::new("bad-start").is_file() && std::env::args().any(|arg| arg == "--state") {
        std::thread::sleep(std::time::Duration::from_millis(400));
        eprintln!("cannot read the old state");
        std::process::exit(1);
    }
    agentengine_game::run::<Hop>()
}
"#;

#[test]
fn restart_checks_the_old_commands_without_accepting_any_recordings() {
    agentengine_testkit::at_night!();
    let place = Project::empty();
    let engine = Path::new(CRATES).join("..");
    place.good(&["new", "hop", "--flat", "--engine", &engine.to_string_lossy()]);
    let mut game = Project::empty();
    game.root = place.root.join("hop");
    game.builds = "new-games";
    game.lock();
    game.write("src/main.rs", GAME);
    crate::folders::first(|| game.good(&["run", "--no-gpu", "--timeout", "600"]));
    game.good(&["record", "start", "live.replay"]);
    game.good(&["step", "2"]);
    let old = game.games();
    says(&game.bad(1, &["call", "effect", "file=live.replay"]), &["recording is running", "record stop"]);
    assert!(!game.root.join("live.replay").exists());
    says(&game.bad(1, &["restart"]), &["recording is running", "record stop"]);
    assert_eq!(game.games(), old);
    game.good(&["record", "stop"]);
    let live = fs::read(game.root.join("live.replay")).unwrap();
    assert!(!live.is_empty());
    game.write("stale.replay.edited", "set height at tick 1");
    says(&game.bad(1, &["call", "effect", "file=stale.replay"]), &["stale.replay.edited", "unused file"]);
    assert!(!game.root.join("stale.replay").exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("nowhere", game.root.join("link.replay.edited")).unwrap();
        says(&game.bad(1, &["call", "effect", "file=link.replay"]), &["link.replay.edited", "unused file"]);
        assert!(!game.root.join("link.replay").exists());
    }
    game.good(&["do", "record start edited.replay; step; set height 2; step; record stop"]);
    let edited = fs::read(game.root.join("edited.replay")).unwrap();
    says(&game.bad(1, &["replay", "--effect", "edited.replay"]), &["set height at tick 3", "no command"]);
    assert_eq!(fs::read(game.root.join("edited.replay")).unwrap(), edited);
    game.good(&["run", "--no-gpu"]);
    says(&game.good(&["restart", "--effect"]), &["comparison skipped", "nothing has happened"]);
    let disabled = game.good(&["restart", "--no-effect", "step 300"]);
    assert!(!disabled.contains("comparison") && !disabled.contains("play the same"), "{disabled}");

    game.edit("src/main.rs", "self.height += JUMP", "self.height = self.height + JUMP");
    says(&game.good(&["restart", "--effect"]), &["held at tick 300", "the last 5 s play the same"]);
    // The game can also write one explicitly. These are the player's recordings.
    game.good(&["do", "step 7; send jump; step; send land; step 51; call effect file=brief.replay"]);
    let brief = game.root.join("brief.replay");
    let original = fs::read(&brief).unwrap();
    game.good(&["do", "send break; step; call effect file=panic.replay"]);
    game.good(&["do", "step 300; send jump; step 9"]);
    assert!(game.bad(1, &["call", "effect", "file=brief.replay"]).contains("unused file"));
    game.edit("src/main.rs", "JUMP: i32 = 3", "JUMP: i32 = 6");
    let said = game.good(&["restart", "--effect", "state height"]);
    says(&said, &["held at tick 669", "first differs at tick 661", "height: 3 -> 6", "height = 3"]);
    let again = game.good(&["replay", "--effect", "brief.replay"]);
    says(&again, &["first differs at tick 308", "agrees again at tick 359"]);
    says(&game.bad(1, &["replay", "--effect", "panic.replay"]), &["panicked", "broken spring"]);
    assert_eq!(fs::read(&brief).unwrap(), original);
    assert_eq!(game.root.join(".x/effect").read_dir().unwrap().count(), 0);
    game.good(&["step", "300"]);
    game.edit("src/main.rs", "height", "rise");
    says(&game.good(&["restart", "--effect", "state rise"]), &["first differs at tick 669", "rise = 0"]);
    game.good(&["do", "step; set rise 1; step"]);
    says(&game.good(&["restart", "--effect"]), &["comparison skipped", "`set`", "`load`"]);
    game.good(&["do", "step; save right; step; load right"]);
    says(&game.good(&["restart", "--effect"]), &["comparison skipped", "`load`"]);
    game.good(&["step", "10"]);
    game.write("assets/scenes/other.toml", "[entities.empty]\n");
    says(&game.good(&["restart", "--effect"]), &["comparison skipped", "scene files have changed"]);

    // Force a delay in the new build only. A retry must still see the input from before restart.
    game.good(&["do", "send break; step"]);
    says(&game.good(&["restart", "--effect", "state rise"]), &["comparison skipped", "broken spring", "rise = 1"]);
    game.good(&["do", "step 298; send slow; step; send jump; step"]);
    let mut sub = Project::empty();
    sub.root = game.root.join("src");
    sub.builds = game.builds;
    let late = sub.good(&["restart"]);
    says(&late, &["comparison took too long", "agentengine -C ", " replay --effect "]);
    let retry = late.split_once("`agentengine -C ").unwrap().1.split('`').next().unwrap();
    let (root, file) = retry.split_once(" replay --effect ").unwrap();
    let root = root.trim_matches('\'');
    assert_eq!(Path::new(root), game.root);
    says(&sub.good(&["-C", root, "replay", "--effect", file]), &["first differs at tick", "rise: 7 -> 8"]);
    assert_eq!(fs::read(game.root.join("live.replay")).unwrap(), live);
    assert_eq!(fs::read(&brief).unwrap(), original);
    assert_eq!(game.root.join(".x/effect").read_dir().unwrap().count(), 1);
    assert_eq!(game.games().len(), 1);

    // The old game hits a slow step while replaying. It still has to resume on launch failure.
    let old = game.games();
    game.good(&["do", "step; resume"]);
    game.write("bad-start", "");
    says(&game.bad(4, &["restart", "--effect"]), &["cannot read the old state", "the old game goes on"]);
    assert_eq!(game.games(), old);
    says(&game.good(&["list"]), &["runs"]);
    let before = game.good(&["hash"]);
    wait_until("the old game advances", || game.good(&["hash"]) != before);
    // It advanced even while the worker was still inside the slow step.
    assert!(game.root.join("capturing").is_file());
    assert_eq!(game.root.join(".x/effect").read_dir().unwrap().count(), 1);
}
