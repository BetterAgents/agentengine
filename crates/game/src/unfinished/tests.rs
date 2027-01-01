use super::*;
use crate::args::Args;
use crate::host::Host;
use crate::picture::Shot;
use crate::player::Player;
use crate::prelude::*;
use crate::report::Reports;
use crate::run::Screen;
use crate::saves::{Saves, shared};
use agentengine_gpu::{DEVICE_LOST, OUT_OF_MEMORY};
use std::path::Path;
use tempfile::TempDir;

/// Counts, keeps its best count, and saves when it is told to.
#[derive(Clone, Reflect)]
struct Count {
    world: World,
    count: u64,
    menu: bool,
}
#[derive(Clone, Reflect)]
enum Command {
    Save,
    Menu,
    Break,
}

impl Game for Count {
    const NAME: &str = "count";
    type Command = Command;
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world(), count: 0, menu: false })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn step(&mut self, step: &mut Step<Command>) {
        self.count += 1 + self.count % 5;
        step.keep("best", self.count);
        for command in step.commands {
            match command {
                Command::Save => step.save("unfinished"),
                Command::Menu => self.menu = true,
                Command::Break => panic!("here"),
            }
        }
    }
}

/// As a player starts it, whose profile is in `home`.
fn start(files: &Path, home: &Path) -> Session<Count> {
    let player = Player::open(home.join(crate::player::FILE));
    let mut session = Session::<Count>::begin(7, None, files.into(), player).unwrap();
    session.keeps = false;
    session.reports = Some(Reports::new("count", files, home));
    session.saves = shared(Saves::folder(home.into()));
    session
}
fn folders() -> (TempDir, TempDir) {
    (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
}
fn go(session: &mut Session<Count>, ticks: u64) {
    (0..ticks).for_each(|_| session.step());
    assert!(session.broken.is_none(), "{:?}", session.broken);
}
fn lost() -> Fault {
    Fault::new(DEVICE_LOST)
}
fn key(code: u32) -> Input {
    Input::Key { code, label: code, down: true, repeat: false }
}
fn window(session: Session<Count>) -> Screen<Count> {
    let offer = Offer::of(&session);
    let mut screen = Screen::new(Host::new(session), &Args { mute: true, ..Default::default() }).unwrap();
    screen.offer = offer;
    screen
}

#[test]
fn a_player_goes_on_where_the_card_has_stopped() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    go(&mut session, 40);
    // Their own game has the name that a room would get, and stays as it is.
    session.send(Command::Save);
    session.send(Command::Menu);
    go(&mut session, 30);
    session.saves.borrow_mut().take_faults(true);
    let own = std::fs::read(home.path().join("unfinished.json")).unwrap();
    let hash = session.hash();
    let mut old = window(session);
    assert!(old.offer.is_none());
    let told = old.keep(lost());
    assert!(told.cause.contains("graphics card has stopped") && told.fix.contains("offers to go on"), "{told}");
    assert!(!told.to_string().contains("evice"), "no word that only a programmer knows: {told}");
    drop(old);
    assert_eq!(std::fs::read(home.path().join("unfinished.json")).unwrap(), own);

    let session = start(files.path(), home.path());
    let names: Vec<_> = session.saves.borrow_mut().list().into_iter().map(|saved| saved.name).collect();
    assert_eq!(names, ["unfinished"], "it is no game of theirs");
    let mut screen = window(session);
    screen.advance(false, std::time::Duration::from_millis(200)).unwrap();
    assert_eq!(screen.host.session.tick.0, 0, "the game waits for the answer");
    screen.input(Input::Text("x".into()));
    // Should the card stop once more meanwhile, the same game is still there.
    assert!(screen.keep(lost()).fix.contains("offers to go on"));
    screen.input(key(KEY_ENTER));
    assert!(screen.offer.is_none());
    let session = &mut screen.host.session;
    assert_eq!((session.tick.0, session.hash(), session.state.game.menu), (70, hash, true));
    screen.advance(false, std::time::Duration::from_millis(200)).unwrap();
    assert!(screen.host.session.tick.0 > 70);
    drop(screen);
    // It is asked only once.
    assert!(Offer::of(&start(files.path(), home.path())).is_none());
}

#[test]
fn whoever_begins_as_usual_loses_nothing_of_their_profile() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    go(&mut session, 9);
    session.keep_unfinished(Place::Alone).unwrap();
    go(&mut session, 50);
    let best = session.state.game.count;
    drop(session);
    // What the player has reached since is no part of the game that they go on with.
    let mut session = start(files.path(), home.path());
    let offer = Offer::of(&session).unwrap();
    assert!(offer.settle(Answer::GoOn, &mut session).is_none());
    assert_eq!(session.tick.0, 9);
    assert_eq!(session.state.kept.read::<u64>("best").unwrap(), Some(best));
    drop(session);

    go(&mut start(files.path(), home.path()), 3);
    let mut session = start(files.path(), home.path());
    go(&mut session, 5);
    session.keep_unfinished(Place::Alone).unwrap();
    let mut screen = window(start(files.path(), home.path()));
    screen.input(Input::PadButton { pad: 1, button: 1, down: true });
    assert!(screen.offer.is_none());
    assert_eq!(screen.host.session.tick.0, 0);
    assert!(home.path().join("player.unfinished.old.json").is_file() && !home.path().join(FILE).exists());
}

#[test]
fn a_game_that_cannot_go_on_says_so_and_stays() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    go(&mut session, 5);
    session.keep_unfinished(Place::Alone).unwrap();
    let file = home.path().join(FILE);
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("\"game\":\"count\"", "\"game\":\"other\"")).unwrap();
    let mut screen = window(start(files.path(), home.path()));
    screen.input(key(KEY_ENTER));
    let said = screen.offer.as_ref().map(Offer::text).unwrap_or_default();
    assert!(said.contains("cannot go on here"), "{said}");
    assert_eq!(screen.host.session.tick.0, 0);
    screen.input(key(KEY_ENTER));
    assert!(screen.offer.is_none() && file.is_file(), "a mod can be on the next time");
    // The next loss does not take it away either.
    go(&mut screen.host.session, 3);
    screen.keep(Fault::new(OUT_OF_MEMORY));
    let before = std::fs::read_to_string(home.path().join("player.unfinished.old.json")).unwrap();
    assert!(before.contains("\"game\":\"other\""));
    // Nobody is asked about half a file.
    std::fs::write(&file, &text[..text.len() / 2]).unwrap();
    assert!(Offer::of(&start(files.path(), home.path())).is_none() && !file.exists());
}

#[test]
fn only_a_game_that_is_whole_is_kept() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    assert_eq!(session.keep_unfinished(Place::Alone).unwrap(), Kept::Nothing, "nobody has played");
    go(&mut session, 5);
    // The card can be gone before anybody knows that this is why there is no picture.
    session.has_no_picture(Fault::new("a symptom"));
    assert_eq!(session.keep_unfinished(Place::Alone).unwrap(), Kept::Offered);
    std::fs::remove_file(home.path().join(FILE)).unwrap();
    session.edited();
    session.send(Command::Break);
    session.step();
    assert_eq!(session.keep_unfinished(Place::Alone).unwrap(), Kept::Nothing, "half a step is no state");
    session.edited();
    // Where the file should be lies a folder.
    std::fs::create_dir_all(home.path().join(FILE).join("full")).unwrap();
    let told = told(&lost(), &session.keep_unfinished(Place::Alone));
    assert!(told.fix.contains("could not be kept"), "{told}");
    // Any other fault keeps its cause.
    let other = window(session).keep(Fault::new("the window has no format that can be drawn"));
    assert!(other.cause.starts_with("the window has no") && other.fix.contains("could not be kept"), "{other}");
}

#[test]
fn a_picture_that_fails_does_not_take_the_game_away() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    go(&mut session, 12);
    let hash = session.hash();
    let mut screen = window(session);
    for _ in 0..2 {
        screen.has_no_picture(Fault::new("a symptom"));
        let broken = screen.host.session.broken.clone().unwrap();
        assert_eq!(
            (broken.cause.as_str(), broken.fix.matches("offers to go on").count()),
            ("a symptom", 1),
            "{broken}"
        );
        assert!(broken.fix.contains("begin as usual. And a report lies in"), "{broken}");
    }
    // What ends the window then says nothing new, and does not take away what is kept.
    assert_eq!(screen.keep(Fault::new("the end")).to_string(), Fault::new("the end").to_string());
    drop(screen);

    let mut screen = window(start(files.path(), home.path()));
    // A picture that fails while they are asked leaves it there as well, and promises nothing.
    screen.has_no_picture(Fault::new("a symptom"));
    assert!(!screen.host.session.broken.as_ref().unwrap().fix.contains("offers to go on"));
    drop(screen);
    let mut session = start(files.path(), home.path());
    assert!(Offer::of(&session).unwrap().settle(Answer::GoOn, &mut session).is_none());
    assert_eq!((session.tick.0, session.hash()), (12, hash));

    // The same if the window ends for a reason of its own.
    go(&mut session, 3);
    let told = window(session).keep(Fault::new("the window is gone").fix("open another one"));
    assert!(told.cause == "the window is gone" && told.fix.contains("offers to go on"), "{told}");
    assert!(told.fix.ends_with("And open another one"), "{told}");
    assert!(Offer::of(&start(files.path(), home.path())).is_some());

    // An author looks at the state where it is.
    let mut session = Session::<Count>::new(7, None, files.path().into()).unwrap();
    go(&mut session, 12);
    let mut screen = window(session);
    screen.has_no_picture(Fault::new("a symptom"));
    assert_eq!(screen.host.session.broken.as_ref().unwrap().to_string(), Fault::new("a symptom").to_string());
    assert!(!files.path().join(crate::crash::FOLDER).exists());
}

#[test]
fn an_author_gets_a_state_to_start_with() {
    let (files, _) = folders();
    let mut session = Session::<Count>::new(7, None, files.path().into()).unwrap();
    go(&mut session, 12);
    let Kept::State(file) = session.keep_unfinished(Place::Alone).unwrap() else { panic!("a state") };
    assert!(file.starts_with(files.path().join(crate::crash::FOLDER)));
    let mut again = Session::<Count>::new(8, None, files.path().into()).unwrap();
    again.load(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!((again.tick, again.hash()), (session.tick, session.hash()));
}

/// The step has never to do with the card, so the state is whole at whatever moment it stops.
#[test]
fn a_picture_without_its_card_tells_why() {
    let (files, home) = folders();
    let mut session = start(files.path(), home.path());
    go(&mut session, 5);
    let hash = session.hash();
    let mut screen = window(session);
    let shot = Shot::new([64, 64]);
    screen.host.take(&shot).unwrap();
    // As that of a window, which opens the next one itself.
    let painter = screen.host.painter().unwrap();
    painter.windowless = false;
    painter.gpu.device.destroy();
    let fault = screen.host.take(&shot).err().unwrap();
    let told = screen.keep(fault.clone());
    assert!(told.fix.contains("offers to go on"), "{fault}: {told}");
    assert_eq!(screen.host.session.hash(), hash);
}

#[test]
fn a_player_reads_sentences() {
    let full = for_player(&told(&Fault::new(OUT_OF_MEMORY), &Ok(Kept::Offered)));
    assert!(full.starts_with("The graphics card has no memory left, so the game had to end.\n\nNothing is lost"));
    assert!(!full.contains("driver") && full.contains("lower quality"), "{full}");
    assert_eq!(for_player(&Fault::new("no").at("profile.json", 0)), "No (profile.json).");
}
