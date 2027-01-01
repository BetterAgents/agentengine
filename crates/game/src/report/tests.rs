use super::*;
use crate::player::Player;
use crate::prelude::*;
use crate::recording::play;
use crate::session::Session;
use tempfile::TempDir;

/// Counts what it is told, and breaks at `trap`.
#[derive(Clone, Reflect)]
struct Trap {
    world: World,
    count: u64,
    draws: bool,
}
#[derive(Clone, Reflect)]
enum Command {
    Add(u64),
    Break,
    /// From the next picture on.
    Smear,
}

impl Game for Trap {
    const NAME: &str = "trap";
    type Command = Command;
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        world.spawn("thing");
        Ok(Self { world, count: 0, draws: true })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn step(&mut self, step: &mut Step<Command>) {
        self.count += 1;
        for command in step.commands {
            match command {
                Command::Add(n) => self.count += n,
                Command::Break => {
                    panic!("the trap at {} has closed in /Users/jane smythe/Secret Plans/trap.rs", self.count)
                }
                Command::Smear => self.draws = false,
            }
        }
    }
}

/// The folder of the game, that of its player, and the game as it is for players.
fn installed() -> (TempDir, TempDir, Session<Trap>) {
    let (files, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(files.path().join(VERSION), "1.2.3\n").unwrap();
    let mut session = Session::<Trap>::begin(7, None, files.path().into(), Player::default()).unwrap();
    session.keeps = false;
    session.reports = Some(Reports::new("trap", files.path(), home.path()));
    (files, home, session)
}
fn go(session: &mut Session<Trap>, until: u64) {
    while session.tick.0 < until {
        if session.tick.0.is_multiple_of(7) {
            session.send(Command::Add(session.tick.0));
        }
        session.step();
        assert!(session.broken.is_none(), "{:?}", session.broken);
    }
}
fn left(home: &TempDir, ending: &str) -> Vec<PathBuf> {
    let files = std::fs::read_dir(home.path().join(FOLDER)).into_iter().flatten().map(|file| file.unwrap().path());
    files.filter(|file| file.extension().is_some_and(|end| end == ending)).collect()
}
fn recording(home: &TempDir) -> Replay {
    let [file] = &left(home, "replay")[..] else { panic!("one recording") };
    Replay::from_bytes(&std::fs::read(file).unwrap()).unwrap()
}
fn text(home: &TempDir) -> String {
    let [file] = &left(home, "txt")[..] else { panic!("one report") };
    std::fs::read_to_string(file).unwrap()
}

#[test]
fn a_panic_at_a_player_leads_to_the_same_one_at_the_author() {
    let (files, home, mut session) = installed();
    let part = session.reports.as_ref().unwrap().part;
    let end = 2 * part + part / 2;
    go(&mut session, end);
    session.send(Command::Break);
    session.step();
    let fault = session.broken.clone().unwrap();

    let replay = recording(&home);
    assert_eq!((replay.from.0, replay.until.0), (part, end + 1), "the last minutes");
    let (result, _) = play::<Trap>(&replay);
    let again = result.expect_err("it breaks here too");
    assert!(fault.cause.starts_with(&again.cause) || again.cause.starts_with(&fault.cause), "{fault}\n{again}");
    assert_eq!((again.file, again.line), (fault.file.clone(), fault.line));

    // The player hears where it lies, and nothing is beside the program.
    let told = session.notice().unwrap();
    assert!(told.contains("has closed") && told.contains(&*home.path().join(FOLDER).to_string_lossy()), "{told}");
    assert!(!files.path().join(".x/crash").exists());
}

#[test]
fn a_report_has_the_versions_and_no_names() {
    let (_files, home, mut session) = installed();
    session.fault(&Fault::new("warning: an old one").at(home.path().join("player.json").display().to_string(), 3));
    go(&mut session, 5);
    session.send(Command::Break);
    session.step();
    let text = text(&home);
    for part in
        ["trap 1.2.3, made with Agent Engine ", std::env::consts::OS, "card", "tick 5, seed 7", "report/tests.rs:"]
    {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(
        text.contains("closed in …/trap.rs (in tick 6)") && text.contains("…/player.json:3: warning: an old"),
        "{text}"
    );
    assert!(text.contains("--replay trap-"), "{text}");
    for name in ["jane", "smythe", "Secret", "Users", &*home.path().file_name().unwrap().to_string_lossy()] {
        assert!(!text.contains(name), "{name}: {text}");
    }
}

#[test]
fn what_is_no_step_leaves_the_ticks_before_it() {
    let (_files, home, mut session) = installed();
    go(&mut session, 90);
    session.has_no_picture(Fault::new("the picture broke"));
    let replay = recording(&home);
    let (result, _) = play::<Trap>(&replay);
    assert!(result.unwrap().is_none(), "the steps were good");
    assert_eq!((replay.from.0, replay.until.0), (0, 90));
    assert!(text(&home).contains("the picture broke"));
}

#[test]
fn many_commands_make_the_recording_shorter() {
    let start = |tick| Beginning { tick: Tick(tick), make: Box::new(move || (vec![tick as u8], tick)) };
    let mut minutes = Minutes::new(1, start(0));
    for tick in 1..=300 {
        if minutes.is_full(PART) {
            minutes.go_on(start(tick - 1));
        }
        minutes.record(Tick(tick), [vec![0; 1 << 20]].into_iter(), || 5);
        let held: usize = minutes.commands.iter().map(|(_, bytes)| bytes.len()).sum();
        assert!(held <= 2 * COMMANDS, "{held} bytes");
    }
    let replay = minutes.end(|| 9);
    replay.verify().unwrap();
    assert!(replay.from.0 >= 300 - 16 && replay.until.0 - replay.from.0 > 8, "{:?}", replay.from);
    assert_eq!((&replay.start[..], replay.hashes[0]), (&[replay.from.0 as u8][..], (replay.from, replay.from.0)));
}

#[test]
fn a_few_reports_stay_and_nothing_of_others_is_touched() {
    let home = tempfile::tempdir().unwrap();
    let reports = Reports::new("trap", home.path(), home.path());
    std::fs::create_dir(&reports.folder).unwrap();
    std::fs::write(reports.folder.join("mine.txt"), "a note of the player").unwrap();
    let old = SystemTime::now() - std::time::Duration::from_secs(1000);
    let put = |n: u64, size: u64| {
        for (end, size) in [("txt", 10), ("replay", size)] {
            let file = std::fs::File::create(reports.folder.join(format!("trap-{n}.{end}"))).unwrap();
            file.set_len(size).unwrap();
            file.set_modified(old + std::time::Duration::from_secs(n)).unwrap();
        }
    };
    (1..=8).for_each(|n| put(n, 100));
    reports.leave(Fault::new("one more"), &[], None);
    assert_eq!((left(&home, "txt").len(), left(&home, "replay").len()), (REPORTS + 1, REPORTS - 1));
    assert!(reports.folder.join("mine.txt").exists() && !reports.folder.join("trap-4.txt").exists());
    assert!(reports.folder.join("trap-5.replay").exists());

    // Large ones are fewer.
    (5..=8).for_each(|n| put(n, DISK / 3));
    reports.leave(Fault::new("one more"), &[], None);
    let size: u64 = left(&home, "replay").iter().map(|file| file.metadata().unwrap().len()).sum();
    assert_eq!(size, DISK / 3 * 2);
}

#[test]
fn paths_lose_their_folders() {
    for (text, plain) in [
        ("no file /home/jane/games/a b.png", "no file …/a b.png"),
        ("`C:\\Users\\Jane Doe\\x.toml` is damaged: 3/4", "`…\\x.toml` is damaged: 3/4"),
        ("C:/Users/jane/x.toml", "…/x.toml"),
        ("\\\\server\\jane\\x.toml", "…\\x.toml"),
        ("/Volumes/jane/crates/world/src/any.rs:12: it broke", "…/world/src/any.rs:12: it broke"),
        ("src/state.rs:3: a / b and ./x/y", "src/state.rs:3: a / b and ./x/y"),
        ("file:///home/jane/x", "file:…/x"),
        ("assets/ä/ö.png, /ä/ö.png", "assets/ä/ö.png, …/ö.png"),
    ] {
        assert_eq!(without_folders(text), plain);
    }
    let reports = Reports {
        names: vec!["/Users/jan".into(), "jan".into()],
        ..Reports::new("trap", Path::new("x"), Path::new("y"))
    };
    for (text, plain) in [
        ("/Users/jan/x and /Users/janet/y", "…/y"),
        ("jan's january: jan", "…'s january: …"),
        ("\"/Users/jan/x\" and \"/Users/janet/y\"", "\"…/x\" and \"…/y\""),
    ] {
        assert_eq!(reports.without_names(text), plain);
    }
}
