//! What a player chooses, how the game starts with it, and what becomes of their saved games.
use super::*;
use crate::saves::Saved;

/// A game and the folder of its player.
struct Home {
    root: tempfile::TempDir,
    player: tempfile::TempDir,
}

impl Home {
    fn new() -> Result<Self> {
        let home = Self { root: tempdir()?, player: tempdir()? };
        stock(home.root.path());
        for (name, words) in [("one", "one"), ("two", "two")] {
            write(&install(home.root.path(), name, ""), "words.txt", words);
        }
        Ok(home)
    }
    fn choose(&self, names: &[&str]) -> Result<()> {
        selected(names).save(self.player.path(), Sample::NAME)
    }
    fn begin(&self) -> Result<Play<Sample>> {
        let player = Player::open(self.player.path().join("player.json"));
        let session = Session::<Sample>::begin(1, None, self.root.path().into(), player)?;
        let mut play = Play::from_session(session);
        play.host.session.loud = false;
        play.host.session.saves = crate::saves::shared(crate::saves::Saves::folder(self.player.path().into()));
        Ok(play)
    }
    fn mark(&self) -> PathBuf {
        Selection::path(self.player.path(), Sample::NAME).with_extension("trial")
    }
}

fn why(play: &Play<Sample>) -> Option<String> {
    play.host.session.without_mods.as_ref().map(Fault::to_string)
}

#[test]
fn a_start_that_did_not_last_a_second_leads_to_one_without_mods() -> Result<()> {
    let home = Home::new()?;
    let choices = || fs::read(Selection::path(home.player.path(), Sample::NAME)).unwrap();
    home.choose(&["one"])?;
    let chosen = choices();

    // The game stops in its first second.
    let mut play = home.begin()?;
    assert!(home.mark().exists() && why(&play).is_none());
    play.step(5).send("crash".into()).step(1);
    assert!(play.host.session.broken.is_some());
    drop(play);
    let plain = home.begin()?;
    assert!(why(&plain).is_some_and(|why| why.contains("`one`") && why.contains("second")), "{:?}", why(&plain));
    assert_eq!((plain.game().greeting.as_str(), choices()), ("stock", chosen));
    drop(plain);

    // The system has ended one that hung, so nobody took the mark away.
    let play = home.begin()?;
    assert_eq!(play.game().greeting, "one");
    std::mem::forget(play);
    assert!(why(&home.begin()?).is_some());

    // After a second a stop has another reason, and so it has after an orderly end.
    let mut play = home.begin()?;
    play.step(59);
    assert!(home.mark().exists());
    play.step(1);
    assert!(!home.mark().exists());
    play.send("crash".into()).step(1);
    drop(play);
    home.begin()?.step(3);
    assert!(!home.mark().exists());
    assert!(why(&home.begin()?).is_none());

    // Without mods nothing is written, and neither without a player.
    home.choose(&[])?;
    let mut plain = home.begin()?;
    plain.step(1);
    assert!(!home.mark().exists());
    let mut test = Play::<Sample>::with_mods(home.root.path(), 1, None, &selected(&["one"]))?;
    test.step(1).send("choose one".into()).step(1);
    assert_eq!(fs::read_dir(home.player.path())?.count(), 1);
    Ok(())
}

#[test]
fn a_player_sees_what_is_installed_and_chooses_for_the_next_start() -> Result<()> {
    let home = Home::new()?;
    write(home.root.path(), "mods/torn/mod.toml", "bad = [");
    write(&install(home.root.path(), "later", ""), "mod.toml", declaration("later", "").replace("1.4", "9"));
    let mut settings = selected(&["two"]);
    settings.active[0].files = true;
    settings.save(home.player.path(), Sample::NAME)?;
    let mut play = home.begin()?;
    let list = |play: &Play<Sample>| play.host.session.mods.borrow_mut().list();
    let short = |play: &Play<Sample>| list(play).into_iter().map(|one| (one.name, one.on)).collect::<Vec<_>>();
    let on = |name: &str, on| (name.to_owned(), on);
    assert_eq!(short(&play), [on("two", true), on("later", false), on("one", false), on("torn", false)]);
    let all = list(&play);
    assert!(all[1].fault.contains("9") && all[1].manifest.is_some(), "{all:?}");
    assert!(all[2].fault.is_empty() && all[3].fault.contains("mod.toml") && all[3].manifest.is_none(), "{all:?}");

    play.send("choose one two".into()).step(1);
    assert_eq!(short(&play)[..2], [on("one", true), on("two", true)]);
    assert_eq!(play.file_mods().len(), 1);
    drop(play);
    assert_eq!(home.begin()?.file_mods().len(), 2);
    // One that is gone stays in the list, so that the player can switch it off.
    fs::remove_dir_all(home.root.path().join("mods/two"))?;
    let mut play = home.begin()?;
    assert!(why(&play).is_some());
    let gone = list(&play).remove(1);
    assert!(gone.on && gone.name == "two" && gone.fault.contains("not installed"), "{gone:?}");
    play.send("choose one".into()).step(1);
    drop(play);
    assert!(why(&home.begin()?).is_none());

    // A replay of the click does not choose again.
    let mut play = home.begin()?;
    play.host.session.record()?;
    play.send("choose".into()).step(1);
    let replay = play.host.session.finish()?;
    home.choose(&["one"])?;
    play.host.session.play(replay)?;
    play.step(1);
    assert_eq!(Selection::load(home.player.path(), Sample::NAME)?, selected(&["one"]));
    Ok(())
}

#[test]
fn a_save_loads_with_the_mods_of_now_and_only_a_missing_one_asks() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let one = install(root.path(), "one", "");
    write(&one, "tune.add.toml", "rate = 3");
    write(&install(root.path(), "two", ""), "words.txt", "two");
    let open = |names: &[&str]| Play::<Sample>::with_mods(root.path(), 1, None, &selected(names));
    let saves: Vec<_> = [&[][..], &["one"], &["one", "two"]]
        .iter()
        .map(|names| Ok(open(names)?.step(4).save_bytes()))
        .collect::<Result<_>>()?;
    let [plain, with_one, with_both] = &saves[..] else { unreachable!() };
    let told = |play: &Play<Sample>| {
        play.log().into_iter().filter(|line| line.contains("have changed since")).collect::<Vec<_>>()
    };
    let loads = |names: &[&str], save: &[u8], words: &[&str]| -> Result<()> {
        let mut play = open(names)?;
        play.load_bytes(save)?;
        assert_eq!(play.tick().0, 4);
        let told = told(&play);
        assert_eq!(told.len(), usize::from(!words.is_empty()), "{told:?}");
        assert!(words.iter().all(|word| told[0].contains(word)), "{words:?}: {told:?}");
        play.step(1).check()
    };
    loads(&["one"], with_one, &[])?;
    loads(&["one"], plain, &["`one` was added"])?;
    loads(&["one", "two"], with_one, &["`two` was added"])?;
    loads(&["two", "one"], with_both, &["the order is now `two`, `one`"])?;
    let fault = text_failure(open(&["one"])?.load_bytes(with_both));
    assert!(fault.contains("missing file mod `two`"), "{fault}");

    // The player goes on without the mod, saves, and has the mod back later.
    let mut without = open(&["one"])?;
    assert_eq!(without.load_without_missing_mods(with_both)?.len(), 1);
    assert!(told(&without).is_empty());
    loads(&["one", "two"], &without.save_bytes(), &["`two` was added"])?;

    write(&one, "tune.add.toml", "rate = 5");
    loads(&["one"], with_one, &["`one` has other files"])?;
    write(&one, "mod.toml", declaration("one", "").replace("1.2.3", "2.0.0"));
    loads(&["two", "one"], with_both, &["`one` was version 1.2.3 and is 2.0.0", "the order"])
}

#[test]
fn an_old_save_with_a_mod_that_is_off_stays_when_its_slot_is_written() -> Result<()> {
    let home = Home::new()?;
    home.choose(&["one"])?;
    let mut play = home.begin()?;
    play.send("save".into()).step(1).send("save".into()).step(1);
    drop(play);
    let slot = |name: &str| home.player.path().join(format!("{name}.json"));
    let (old, other) = (fs::read(slot("here"))?, slot("here with mods"));
    write(home.player.path(), "here.png", "its picture");
    assert!(!other.exists());

    home.choose(&[])?;
    let mut plain = home.begin()?;
    plain.send("save".into()).step(1);
    plain.host.session.look_at_saves(true);
    assert_eq!(fs::read(&other)?, old);
    assert_eq!(fs::read(other.with_extension("png"))?, b"its picture");
    let told = plain.log().into_iter().filter(|line| line.contains("here with mods") && line.contains("`one`"));
    assert_eq!(told.count(), 1);
    // The next one replaces a plain save.
    plain.send("save".into()).step(1);
    plain.host.session.look_at_saves(true);
    assert!(!slot("here with mods 2").exists());
    let list = plain.host.session.saves.borrow_mut().list();
    let mut names: Vec<_> = list.iter().map(|saved: &Saved| saved.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["here", "here with mods"]);
    Ok(())
}

#[test]
fn a_recording_names_its_mods_and_says_which_one_is_off() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    write(&install(root.path(), "one", ""), "tune.add.toml", "rate = 3");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["one"]))?;
    play.host.session.record()?;
    play.step(4);
    let replay = play.host.session.finish()?;
    let reason = |play: &Play<Sample>| crate::recording::recorded_reason(&replay, play.host.session.base());
    assert!(reason(&play).is_none());
    let mut plain = Play::<Sample>::in_folder(root.path(), 1, None)?;
    let fault = reason(&plain).unwrap();
    assert!(fault.cause.contains("`one`") && fault.fix.contains("--player"), "{fault}");
    plain.host.session.play(replay.clone())?;
    assert!(plain.log().iter().any(|line| line.contains("`one`")), "{:?}", plain.log());
    Ok(())
}
