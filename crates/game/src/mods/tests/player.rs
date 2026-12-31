//! What a player chooses, how the game starts with it, and what becomes of their saved games.
use super::*;
use crate::saves::{Saved, Saves};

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
        self.begin_as()
    }
    fn begin_as<G: Game>(&self) -> Result<Play<G>> {
        let player = Player::open(self.player.path().join("player.json"));
        let session = Session::<G>::begin(1, None, self.root.path().into(), player)?;
        let mut play = Play::from_session(session);
        play.host.session.loud = false;
        play.host.session.saves = crate::saves::shared(Saves::folder(self.player.path().into()));
        Ok(play)
    }
    fn mark(&self) -> PathBuf {
        Selection::path(self.player.path(), Sample::NAME).with_extension("trial")
    }
}

fn why<G: Game>(play: &Play<G>) -> Option<String> {
    play.host.session.without_mods.as_ref().map(Fault::to_string)
}

/// Nobody has taken the mark away, and nobody holds it any more. `tests/program.rs` does it with a real program.
fn ended_by_the_system<G: Game>(mut play: Play<G>) {
    play.host.session.trial.take().unwrap().leave();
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
    ended_by_the_system(play);
    assert!(why(&home.begin()?).is_some());

    // After a second a stop has another reason, and so it has after an orderly end.
    let mut play = home.begin()?;
    play.step(59);
    assert!(home.mark().exists());
    play.step(1);
    assert!(!home.mark().exists());
    play.send("crash".into()).step(1);
    // Now it is the player who has to know what to do.
    let notice = play.host.session.notice().unwrap();
    let file = Selection::path(home.player.path(), Sample::NAME);
    assert!(notice.contains("stop mid-tick") && notice.contains("`one`"), "{notice}");
    assert!(notice.contains(&file.display().to_string()), "{notice}");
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

/// `agentengine run` and `restart` start the next game while the old one still runs.
#[test]
fn a_game_that_still_runs_did_not_fail() -> Result<()> {
    let home = Home::new()?;
    home.choose(&["one"])?;
    let mut old = home.begin()?;
    old.step(3);
    let new = home.begin()?;
    assert!(why(&new).is_none(), "{:?}", why(&new));
    assert_eq!(new.game().greeting, "one");
    // The end of the old one says nothing about the new one, and the other way round.
    drop(old);
    let third = home.begin()?;
    assert!(why(&third).is_none());
    ended_by_the_system(new);
    assert!(why(&home.begin()?).is_some());
    assert!(why(&home.begin()?).is_none(), "once for each");
    assert!(third.host.session.trial.is_some());
    drop(third);
    assert_eq!(fs::read_dir(home.player.path())?.count(), 1, "only the choices are left");
    Ok(())
}

#[test]
fn a_mod_that_breaks_a_picture_leads_to_a_start_without_mods() -> Result<()> {
    /// Its page stops on words that it does not expect.
    #[derive(Clone, Reflect)]
    struct Page(String);
    impl Game for Page {
        const NAME: &str = "sample";
        type Command = String;
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn types(types: &mut Types) {
            Sample::types(types);
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self(start.read("assets/words.txt")?))
        }
        fn step(&mut self, _: &mut Step<String>) {}
        fn ui(&self, _: &mut crate::prelude::Ui, _: &mut Vec<String>) {
            assert_eq!(self.0, "stock");
        }
    }
    let home = Home::new()?;
    home.choose(&["one"])?;
    let mut play = home.begin_as::<Page>()?;
    let fault = play.host.describe_ui([640, 360], false).unwrap_err();
    // As the window does it with what it cannot show.
    play.host.session.has_no_picture(fault);
    play.step(3);
    assert_eq!(play.tick().0, 0);
    drop(play);
    let mut plain = home.begin_as::<Page>()?;
    assert!(why(&plain).is_some_and(|why| why.contains("`one`")), "{:?}", why(&plain));
    plain.host.describe_ui([640, 360], false)?;
    Ok(())
}

#[test]
fn a_game_that_waits_passes_after_ten_seconds_of_pictures() -> Result<()> {
    let home = Home::new()?;
    home.choose(&["one"])?;
    let mut play = home.begin()?;
    let session = &mut play.host.session;
    // One picture took very long, and with the others the game went on.
    session.pictured(1000., false);
    (0..100).for_each(|_| session.pictured(0.25, true));
    (0..38).for_each(|_| session.pictured(0.25, false));
    assert!(home.mark().exists());
    session.pictured(0.25, false);
    assert!(!home.mark().exists());

    // The reason for a start without mods goes away in a lobby too.
    fs::remove_dir_all(home.root.path().join("mods/one"))?;
    let mut plain = home.begin()?;
    let session = &mut plain.host.session;
    assert!(session.notice().unwrap().contains("not installed"));
    (0..40).for_each(|_| session.pictured(0.25, false));
    assert!(session.notice().is_none() && session.tick.0 == 0);
    Ok(())
}

#[test]
fn a_run_without_a_player_says_that_it_has_no_mods() -> Result<()> {
    let home = Home::new()?;
    let told = |root: &Path| -> Result<usize> {
        let mut session = Session::<Sample>::begin(1, None, root.into(), Player::default())?;
        session.tell_unused_mods();
        let log = session.log(agentengine_core::Tick(0));
        Ok(log.iter().filter(|(_, line)| line.to_string().contains("without a player")).count())
    };
    assert_eq!(told(home.root.path())?, 1);
    fs::remove_dir_all(home.root.path().join("mods"))?;
    assert_eq!(told(home.root.path())?, 0);
    Ok(())
}

#[test]
fn a_test_sees_the_tables_of_the_mods_where_it_asks_for_them() -> Result<()> {
    let home = Home::new()?;
    write(home.root.path(), "mods/one/tune.add.toml", "rate = 77");
    let play = Play::<Sample>::with_mods(home.root.path(), 1, None, &selected(&["one"]))?;
    assert_eq!(play.with_tables(|game| (game.greeting.clone(), RULES.rate)), ("one".into(), 77));
    assert_ne!(RULES.rate, 77);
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
    // Without the folder of the player it can lie there.
    let unknown =
        Choosing::new(home.root.path(), None, GameKind::of::<Sample>(), allow(), selected(&["two"])).list().remove(0);
    assert!(unknown.on && unknown.name == "two" && unknown.fault.is_empty(), "{unknown:?}");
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
    // The new one cannot be written, as on a full disk.
    fs::create_dir(slot("here").with_extension("tmp"))?;
    plain.send("save".into()).step(1);
    plain.host.session.look_at_saves(true);
    assert_eq!(fs::read(slot("here"))?, old);
    assert_eq!(fs::read(slot("here").with_extension("png"))?, b"its picture");
    assert!(!other.exists() && slot("here").with_extension("old.json").exists());
    fs::remove_dir(slot("here").with_extension("tmp"))?;

    plain.send("save".into()).step(1);
    plain.host.session.look_at_saves(true);
    assert_eq!(fs::read(&other)?, old);
    assert_eq!(fs::read(other.with_extension("png"))?, b"its picture");
    // The one before it needs the mod too, and is not the one before the new one.
    assert!(!slot("here").with_extension("old.json").exists() && other.with_extension("old.json").exists());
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

    // A name that is just short enough for a file.
    let mut saves = Saves::folder(tempdir()?.path().into());
    let name = format!("{}ä{}", "a".repeat(229), "a".repeat(19));
    for text in [r#"{"file_mods":[{"name":"one"}]}"#, "{}", "{}"] {
        let saved = Saved { name: name.clone(), ..Saved::default() };
        saves.write(saved, Box::new(|| text.into()), Some(Vec::new()));
    }
    let told = saves.take_faults(true);
    assert!(matches!(&told[..], [one] if one.cause.contains("with mods")), "{told:?}");
    assert_eq!(saves.list().len(), 2);
    Ok(())
}

#[test]
fn a_page_learns_what_a_load_left_out_even_if_nobody_had_listed_the_saves() -> Result<()> {
    let home = Home::new()?;
    home.choose(&["one", "two"])?;
    home.begin()?.send("save".into()).step(1);
    home.choose(&["one"])?;
    let after = |command: &str| -> Result<Saved> {
        let mut play = home.begin()?;
        play.send(command.into()).step(1);
        let list = play.host.session.saves.borrow_mut().list();
        Ok(list.into_iter().next().unwrap())
    };
    let refused = after("load")?;
    assert!(refused.fault.contains("`two`") && refused.omitted.is_empty(), "{refused:?}");
    let loaded = after("recover")?;
    assert!(loaded.fault.is_empty() && loaded.omitted.iter().any(|one| one.contains("two")), "{loaded:?}");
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
