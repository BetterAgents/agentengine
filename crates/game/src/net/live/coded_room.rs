//! In a room the code of mods runs at the host alone. `net/tests/coded.rs` has bad links.
use super::{Room, *};
use crate::mods::{Choice, Choosing, Consent, Selection};
use crate::net::tests::{coded::module, live::pair};
use crate::player::Player;
use crate::prelude::*;
use crate::session::Session;
use agentengine_reflect::json;
use std::fs;
use std::path::Path;
use tempfile::{TempDir, tempdir};

agentengine_net::message! {
    #[derive(Clone, Default, PartialEq)]
    pub(super) struct Push { by: i8 }
}
agentengine_net::message! {
    pub(super) struct Seen { score: u32 }
}
#[derive(Clone, Default, Reflect)]
pub(super) struct Coded {
    pub score: u32,
    /// Which code the input of a guest asks a yes for.
    digest: String,
}
#[derive(Clone, Reflect)]
pub(super) enum Command {
    Pushed(PeerId),
}
impl Game for Coded {
    const NAME: &str = "coded";
    type Command = Command;
    fn settings(settings: &mut crate::Settings) {
        settings.mods = crate::Mods {
            files: true,
            code: true,
            reads: &["score"],
            does: &["write:score", "tell"],
            answers: &[("price", u32::describe)],
            ..crate::Mods::off()
        };
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self::default())
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for Command::Pushed(_) in step.commands {
            step.allow_mod_code("loud", &self.digest);
        }
        // Whoever asks gets what stands here if no mod runs.
        if step.ask("price", 1_u32) != 1 {
            self.score += 1000;
        }
    }
}
impl Multiplayer for Coded {
    type Input = Push;
    type View = Seen;
    fn input(&self, _: PeerId, _: &Controls) -> Push {
        Push { by: 0 }
    }
    fn validate(_: &Push) -> Result {
        Ok(())
    }
    fn missing(_: Option<&Push>, _: u32) -> Push {
        Push { by: 0 }
    }
    fn joined(_: PeerId) -> Option<Command> {
        None
    }
    fn command(peer: PeerId, _: Push) -> Command {
        Command::Pushed(peer)
    }
    fn replica(_: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self::default())
    }
    fn view_for(&self, _: PeerId) -> Seen {
        Seen { score: self.score }
    }
    fn apply(&mut self, _: PeerId, view: Seen) -> Result {
        self.score = view.score;
        Ok(())
    }
}

pub(super) const MANIFEST: &str = "name = 'loud'\nversion = '1.0.0'\ngame = 'coded'\n[code]\nfile = 'mod.wasm'\n\
    reads = ['score']\ndoes = ['write:score', 'tell']\nanswers = ['price']";
/// What a guest reads, once.
const LINE: &str = "The host's mods `loud` run code on the host's computer. None of it runs on yours.";

/// In each tick it writes the number into the score and tells it, and it answers each question with it.
pub(super) fn code(number: u32) -> Vec<u8> {
    module(&[json!([["write", "score", number], ["tell", "the code runs"]])], None, json!(number))
}
fn install(has_files: bool, wasm: &[u8]) -> Result<TempDir> {
    let dir = tempdir()?;
    let folder = dir.path().join("mods/loud");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("mod.toml"), MANIFEST)?;
    fs::write(folder.join("mod.wasm"), wasm)?;
    if has_files {
        fs::write(folder.join("words.txt"), "loud")?;
    }
    Ok(dir)
}
/// The game from whose menu a room is opened or joined.
fn menu(dir: &Path, choices: &[Choice]) -> Result<crate::Play<Coded>> {
    crate::Play::with_mods(dir, 1, None, &Selection { active: choices.to_vec() })
}
fn open(dir: &Path) -> Result<Room<Coded>> {
    Room::host_in(dir, 7, None, Route::local(), true)
}
fn log(room: &Room<Coded>) -> String {
    room.host.session.log(Tick(0)).iter().map(|(_, event)| format!("{event}\n")).collect()
}
/// So many ticks of the host and as many steps of the guest.
fn go(room: &mut Room<Coded>, guest: &mut Room<Coded>, ticks: u32) -> Result {
    for _ in 0..ticks {
        guest.step()?;
        room.step()?;
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    Ok(())
}
fn runs_code(room: &Room<Coded>) -> bool {
    room.host.session.state.mods.is_some()
}

#[test]
fn code_of_the_host_runs_there_alone_and_each_guest_is_told() -> Result {
    for has_files in [true, false] {
        let dir = install(has_files, &code(7))?;
        let _menu = menu(dir.path(), &[Choice::with_code("loud")])?;
        let mut room = open(dir.path())?;
        // The page of the guest has the same code running, and none of it comes along.
        let mut other = menu(dir.path(), &[Choice::with_code("loud")])?;
        other.step(5);
        assert_eq!(other.game().score, 1007, "{:?}", other.log());
        let mut guest = pair(&mut room, dir.path())?;
        go(&mut room, &mut guest, 80)?;
        assert_eq!((room.game().score, guest.game().score), (1007, 1007));
        assert!(runs_code(&room) && !runs_code(&guest));
        for one in [&room, &guest] {
            let session = &one.host.session;
            assert_eq!(session.notice(), None);
            // Without files a guest needs nothing of it.
            let texts = session.base().layers.as_ref().and_then(|layers| layers.text("words.txt").cloned());
            assert_eq!(texts.as_deref(), has_files.then_some("loud"));
        }
        let [here, there] = [log(&room), log(&guest)];
        assert!(here.contains("the code runs") && !here.contains("The host's mods"), "{here}");
        assert_eq!(here.contains("Guests need the same files of `loud`."), has_files, "{here}");
        assert!(!there.contains("the code runs") && there.matches(LINE).count() == 1, "{there}");
        assert_eq!(guest.connection.note.as_deref(), Some(LINE));

        // Whoever has no code on joins too, and so does one who has left.
        let own = if has_files { vec![Choice::files("loud")] } else { Vec::new() };
        let _menu = menu(dir.path(), &own)?;
        let mut late = pair(&mut room, dir.path())?;
        go(&mut room, &mut late, 20)?;
        assert_eq!((late.game().score, late.host.session.notice()), (1007, None));
        drop(guest);
        let mut back = pair(&mut room, dir.path())?;
        go(&mut room, &mut back, 20)?;
        assert_eq!((back.game().score, back.connection.note.as_deref()), (1007, Some(LINE)));
        assert!(!runs_code(&late) && !runs_code(&back));
    }
    Ok(())
}

#[test]
fn a_saved_yes_in_the_folder_of_a_guest_starts_nothing_in_a_room() -> Result {
    for has_files in [true, false] {
        let [here, there] = [install(has_files, &code(7))?, install(has_files, &code(7))?];
        let _menu = menu(here.path(), &[Choice::with_code("loud")])?;
        let mut room = open(here.path())?;

        // The guest says yes on their own page, and the next start has it.
        let home = tempdir()?;
        let mods = crate::Settings::of::<Coded>().mods;
        let mut own = Choosing::new(
            there.path(),
            Some(home.path()),
            crate::any::GameKind::of::<Coded>(),
            mods,
            Selection::default(),
        );
        let digest = own.list().remove(0).digest;
        own.allow_code("loud", &digest)?;
        let player = Player::open(home.path().join("player.json"));
        let mut page = Session::<Coded>::begin(1, None, there.path().to_owned(), player)?;
        (0..5).for_each(|_| page.step());
        assert!(page.state.mods.is_some() && page.state.game.score == 1007, "{}", page.state.game.score);

        let mut guest = pair(&mut room, there.path())?;
        go(&mut room, &mut guest, 80)?;
        assert!(runs_code(&room) && !runs_code(&guest));
        // What it shows comes from the host.
        assert_eq!((room.game().score, guest.game().score), (1007, 1007));
        let log = log(&guest);
        assert!(!log.contains("the code runs") && log.matches(LINE).count() == 1, "{log}");
        assert!(own.list().remove(0).allowed, "the yes stays for a solo game");
    }
    Ok(())
}

#[test]
fn code_that_only_a_guest_has_allowed_rests() -> Result {
    let dir = install(true, &code(7))?;
    let _menu = menu(dir.path(), &[Choice::files("loud")])?;
    let mut room = open(dir.path())?;
    let _menu = menu(dir.path(), &[Choice::with_code("loud")])?;
    let mut guest = pair(&mut room, dir.path())?;
    go(&mut room, &mut guest, 30)?;
    assert_eq!((room.game().score, guest.game().score), (0, 0));
    assert!(!runs_code(&room) && !runs_code(&guest));
    let notice = guest.host.session.notice().unwrap_or_default();
    assert!(notice.contains("only the host runs code of mods, so that of `loud` rests"), "{notice}");
    assert!(!notice.contains("runs without mods") && guest.connection.note.is_none(), "{notice}");
    assert!(!log(&guest).contains("The host's mods"), "{}", log(&guest));
    Ok(())
}

#[test]
fn a_guest_cannot_allow_code_for_the_host() -> Result {
    let (dir, home) = (install(true, &code(7))?, tempdir()?);
    let choices = Selection { active: vec![Choice::files("loud")] };
    choices.save(home.path(), Coded::NAME)?;
    let player = Player::open(home.path().join("player.json"));
    let _page = Session::<Coded>::begin(1, None, dir.path().to_owned(), player)?;
    let mut room = open(dir.path())?;
    // Even if the guest knows just what the page of the host would show.
    let mods = crate::Settings::of::<Coded>().mods;
    let listed = Choosing::new(dir.path(), Some(home.path()), crate::any::GameKind::of::<Coded>(), mods, choices)
        .list()
        .remove(0);
    assert!(listed.digest.len() == 64 && !listed.allowed, "{listed:?}");
    room.host.session.state.game.digest = listed.digest;
    let file = Selection::path(home.path(), Coded::NAME);
    let before = fs::read(&file)?;

    let _menu = menu(dir.path(), &[Choice::files("loud")])?;
    let mut guest = pair(&mut room, dir.path())?;
    go(&mut room, &mut guest, 30)?;
    assert!(log(&room).contains("an open room keeps its mods"), "{}", log(&room));
    assert!(!runs_code(&room) && room.game().score == 0);
    drop((guest, room));
    assert_eq!(fs::read(&file)?, before);
    Ok(())
}

/// It follows from the settings of the game, not from the mods that somebody has on.
#[cfg(feature = "physics")]
#[test]
fn host_and_guest_have_the_same_limit_for_a_crowd_whatever_mods_they_have() -> Result {
    let limit = |room: &Room<Coded>| {
        let mut own = 0;
        room.host.session.base().limit_crowd(&mut own);
        own
    };
    let dir = install(false, &code(7))?;
    let all = [Vec::new(), vec![Choice::with_code("loud")]];
    for (here, there) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let _menu = menu(dir.path(), &all[here])?;
        let mut room = open(dir.path())?;
        let _menu = menu(dir.path(), &all[there])?;
        let guest = pair(&mut room, dir.path())?;
        assert_eq!(runs_code(&room), here == 1);
        let set = crate::Settings::of::<Coded>().mods.crowd_limit;
        assert!(set > 0 && limit(&room) == set && limit(&guest) == set, "{} and {}", limit(&room), limit(&guest));
    }
    Ok(())
}

#[test]
fn a_room_runs_the_code_that_lies_in_the_folder_now() -> Result {
    let dir = install(false, &code(7))?;
    let mut solo = menu(dir.path(), &[Choice::with_code("loud")])?.still();
    fs::write(dir.path().join("mods/loud/mod.wasm"), code(8))?;
    let mut room = open(dir.path())?;
    let mut guest = pair(&mut room, dir.path())?;
    go(&mut room, &mut guest, 30)?;
    assert_eq!((room.game().score, guest.game().score), (1008, 1008));
    solo.step(1);
    assert_eq!(solo.game().score, 1007, "the menu goes on with what it began with");
    Ok(())
}

#[test]
fn a_start_with_mods_passes_its_trial_in_a_room_whose_code_runs() -> Result {
    let (dir, home) = (install(true, &code(7))?, tempdir()?);
    let folder = fs::canonicalize(dir.path().join("mods/loud"))?;
    let choice = Choice { code: Some(Consent::Folder(folder)), ..Choice::files("loud") };
    Selection { active: vec![choice] }.save(home.path(), Coded::NAME)?;
    let trial = Selection::path(home.path(), Coded::NAME).with_extension("trial");
    let player = Player::open(home.path().join("player.json"));
    // The player goes from the menu into a room before the first tick.
    let mut window = Host::new(Session::<Coded>::begin(1, None, dir.path().to_owned(), player)?);
    assert!(trial.exists());
    let Room { host, mut connection } = open(dir.path())?;
    let _menu = window.exchange(host);
    for tick in 1..=90 {
        connection.step(&mut window)?;
        assert_eq!(window.session.tick, Tick(tick));
        assert_eq!(window.session.state.game.score, 1007);
        assert_eq!(trial.exists(), tick < 60, "tick {tick}");
    }
    Ok(())
}
