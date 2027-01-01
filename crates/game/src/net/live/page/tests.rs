use super::*;
use crate::net::tests::{Line, live::wait};
use crate::player::{self, Player};
use crate::saves::{Saved, Saves, shared};
use crate::session::Session;
use crate::unfinished::Kept;
use agentengine_reflect::json;

#[derive(Default)]
struct Memory {
    scans: usize,
    addresses: Vec<IpAddr>,
    pass: Option<Invitation>,
    reads: usize,
    copies: usize,
}
impl Exchange for Memory {
    fn addresses(&mut self) -> Vec<IpAddr> {
        self.scans += 1;
        self.addresses.clone()
    }
    fn paste(&mut self) -> Result<Invitation> {
        self.reads += 1;
        self.pass.clone().ok_or_else(|| Fault::new("nothing to paste").fix("copy an invitation"))
    }
    fn copy(&mut self, pass: &Invitation) -> Result {
        self.copies += 1;
        self.pass = Some(pass.clone());
        Ok(())
    }
}

fn draw(ui: &mut Ui, room: &Lobby) -> Option<Action> {
    if room.stage == Stage::Menu {
        ui.button("Host").clicked().then_some(Action::Host)
    } else {
        ui.no_focus().button("Leave").clicked().then_some(Action::Leave)
    }
}
/// A hop is one input, and none comes too late for the next step of the host.
fn hear(host: &mut Window, guest: &mut Window, clip: &mut Memory) -> Result {
    wait(|| {
        let Mode::Online { connection: own, .. } = &guest.driver.mode else { panic!("no guest") };
        let Mode::Online { connection, .. } = &mut host.driver.mode else { panic!("no host") };
        let is_ready = connection.has_heard(&host.host.session, own)?;
        if !is_ready {
            guest.tick(clip)?;
        }
        Ok(is_ready.then_some(()))
    })
}
struct Window {
    host: Host<Line>,
    driver: Driver<Line>,
}
impl Window {
    fn new(folder: &std::path::Path) -> Result<Self> {
        Self::of(folder, Player::default())
    }
    fn of(folder: &std::path::Path, player: Player) -> Result<Self> {
        let args = Args { files: Some(folder.to_path_buf()), ..Args::default() };
        let mut host = Host::new(Session::begin(7, None, folder.to_owned(), player)?);
        let driver = Driver::new(&mut host, &args, None, draw);
        Ok(Self { host, driver })
    }
    fn go(&mut self, action: Action, clip: &mut Memory) -> Result {
        self.host.menu.lobby.as_mut().unwrap().action = Some(action);
        self.tick(clip)
    }
    fn tick(&mut self, clip: &mut Memory) -> Result {
        self.driver.tick(&mut self.host, clip)
    }
    fn info(&self) -> &Lobby {
        &self.host.menu.lobby.as_ref().unwrap().info
    }
}

#[test]
fn an_idle_menu_opens_nothing_and_join_needs_a_private_invite() -> Result {
    let folder = tempfile::tempdir()?;
    let mut window = Window::new(folder.path())?;
    let mut clip = Memory::default();
    for _ in 0..10 {
        window.tick(&mut clip)?;
    }
    assert!(matches!(window.driver.mode, Mode::Menu));
    assert_eq!((clip.reads, clip.copies), (0, 0));
    window.go(Action::Join, &mut clip)?;
    assert_eq!(window.info().stage, Stage::Menu);
    assert!(window.info().notice.contains("nothing to paste"));
    assert_eq!((clip.reads, clip.copies), (1, 0));
    Ok(())
}

#[test]
fn only_selecting_another_route_checks_for_new_interfaces() -> Result {
    let folder = tempfile::tempdir()?;
    let mut window = Window::new(folder.path())?;
    let mut desktop = Memory::default();
    window.tick(&mut desktop)?;
    window.go(Action::Solo, &mut desktop)?;
    window.go(Action::Leave, &mut desktop)?;
    assert_eq!(desktop.scans, 0);

    window.go(Action::NextRoute, &mut desktop)?;
    assert_eq!(window.info().route, "This computer");
    assert!(window.info().notice.contains("private network"));
    desktop.addresses.push("192.168.1.2".parse().unwrap());
    window.go(Action::NextRoute, &mut desktop)?;
    assert_eq!(window.info().route, "LAN 192.168.1.2");
    assert!(window.info().notice.is_empty());

    desktop.addresses.clear();
    window.driver.relay = Some("https://relay.example".into());
    window.go(Action::NextRoute, &mut desktop)?;
    assert_eq!(window.info().route, "This computer");
    window.go(Action::NextRoute, &mut desktop)?;
    assert_eq!(window.info().route, "Internet via relay");
    assert!(!window.info().shares_address);
    window.go(Action::NextRoute, &mut desktop)?;
    assert!(window.info().shares_address);
    assert_eq!((desktop.scans, desktop.copies, desktop.reads), (3, 0, 0));
    assert!(matches!(window.driver.mode, Mode::Menu));
    Ok(())
}

#[test]
fn one_window_can_draw_a_room_and_then_its_original_menu() -> Result {
    let folder = tempfile::tempdir()?;
    let mut window = Window::new(folder.path())?;
    let mut clip = Memory::default();
    let shot = crate::picture::Shot::new([480, 270]);
    window.host.take(&shot)?;
    let card = std::ptr::from_mut(window.host.painter()?);
    window.go(Action::Host, &mut clip)?;
    assert_eq!(window.info().stage, Stage::Hosting);
    window.host.take(&shot)?;
    assert_eq!(std::ptr::from_mut(window.host.painter()?), card);
    window.go(Action::Leave, &mut clip)?;
    assert_eq!(window.info().stage, Stage::Menu);
    window.host.take(&shot)?;
    assert_eq!(std::ptr::from_mut(window.host.painter()?), card);
    assert_eq!((clip.reads, clip.copies), (0, 0));
    Ok(())
}

/// The files of an installed game belong to nobody who plays, and a room has no error output of its own.
#[test]
fn a_room_that_breaks_leaves_its_report_with_the_player() -> Result {
    let (folder, home) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut window = Window::new(folder.path())?;
    let mut clip = Memory::default();
    window.host.session.keeps = false;
    window.host.session.reports = Some(crate::report::Reports::new("line", folder.path(), home.path()));
    window.host.session.talk();
    window.go(Action::Host, &mut clip)?;
    assert!(window.host.session.talks);
    // As in a game for players.
    window.host.session.keeps = false;
    window.tick(&mut clip)?;
    window.host.session.state.game.joined.clear();
    window.tick(&mut clip)?;
    let notice = &window.info().notice;
    assert!(notice.contains("self.joined.contains") && notice.contains("a report lies in"), "{notice}");
    assert_eq!(window.info().stage, Stage::Menu);
    let files = || std::fs::read_dir(home.path().join("crash")).map(|files| files.count());
    assert_eq!(files()?, 2);
    assert!(!folder.path().join(".x/crash").exists());
    // The next one leaves its own.
    window.go(Action::Host, &mut clip)?;
    assert_eq!(window.info().stage, Stage::Hosting);
    Ok(())
}

#[test]
fn the_menu_can_host_join_play_and_return_after_host_loss() -> Result {
    let folder = tempfile::tempdir()?;
    let mut a = Window::new(folder.path())?;
    let mut b = Window::new(folder.path())?;
    let mut clip = Memory::default();
    a.host.act("host", agentengine_ui::Act::Click)?;
    assert_eq!(a.host.menu.lobby.as_ref().unwrap().action, Some(Action::Host));
    wait(|| {
        a.tick(&mut clip)?;
        assert_eq!(a.info().stage, Stage::Hosting, "{:?}", a.info());
        Ok(a.info().can_invite.then_some(()))
    })?;
    assert_eq!(a.info().stage, Stage::Hosting);
    assert_eq!(a.info().players, [1]);
    assert!(clip.pass.is_none());
    a.go(Action::Copy, &mut clip)?;
    assert_eq!(clip.copies, 1);
    assert!(!format!("{:?}", a.info()).contains(clip.pass.as_ref().unwrap().text()));
    b.go(Action::Join, &mut clip)?;
    assert_eq!(b.info().stage, Stage::Joining);
    wait(|| {
        a.tick(&mut clip)?;
        b.tick(&mut clip)?;
        assert_ne!(b.info().stage, Stage::Menu, "{:?}", b.info());
        Ok((b.info().players == [1, 2]).then_some(()))
    })?;
    assert_eq!(b.info().stage, Stage::Guest);
    assert_eq!(b.info().local, Some(2));
    assert_eq!((clip.reads, clip.copies), (1, 1));
    let received = b.host.key("right", true, None)?;
    assert!(b.host.session.controls.held("right"), "{received}");
    wait(|| {
        b.tick(&mut clip)?;
        a.tick(&mut clip)?;
        assert_eq!(b.info().stage, Stage::Guest, "{:?}", b.info());
        Ok((b.host.session.state.game.x[1] > 0).then_some(()))
    })?;
    a.host.act("leave", agentengine_ui::Act::Click)?;
    a.tick(&mut clip)?;
    wait(|| {
        b.tick(&mut clip)?;
        Ok((b.info().stage == Stage::Menu).then_some(()))
    })?;
    assert!(!b.info().notice.is_empty());
    for w in [&a, &b] {
        assert!(w.info().players.is_empty());
        assert_eq!(w.host.session.tick.0, 0);
        assert!(!w.host.session.controls.held("right"));
    }
    Ok(())
}

fn save(window: &Window, level: &str) {
    let saved = Saved { name: "auto".into(), about: json!(level), ..Saved::default() };
    let text = json!({"about": level, "state": {}}).to_string();
    window.host.session.saves.borrow_mut().write(saved, Box::new(move || text.into_bytes()), None);
}

#[test]
fn a_room_has_the_settings_of_its_player_and_gives_the_changes_back() -> Result {
    let folder = tempfile::tempdir()?;
    let homes = [tempfile::tempdir()?, tempfile::tempdir()?];
    let files = homes.each_ref().map(|home| home.path().join(player::FILE));
    let open = |file: &PathBuf| -> Result<Window> {
        let mut window = Window::of(folder.path(), Player::open(file.clone()))?;
        for (path, value) in [("keys/hop", json!(["h"])), ("preferences/volume", json!(0.5)), ("kept/steps", json!(7))]
        {
            window.host.session.change_player(path, &value)?;
        }
        // The game has this axis only with a mod that is not on.
        window.host.session.player.change(|profile| drop(profile.keys.insert("fly".into(), vec!["a/d".into()])));
        window.host.session.saves = shared(Saves::folder(file.with_file_name("saves")));
        window.driver.saves = shared(window.host.session.saves.borrow().of_room());
        save(&window, "alone");
        Ok(window)
    };
    let level = |window: &Window| window.host.session.saves.borrow_mut().list()[0].about.clone();
    let has = |window: &Window, volume: f32, key: &str| {
        let session = &window.host.session;
        assert_eq!(session.preferences().volume, volume);
        assert_eq!(session.controls.bindings().sources_of("hop"), Some(&vec![key.to_owned()]));
    };
    let (mut a, mut b, mut new) = (open(&files[0])?, open(&files[1])?, Window::new(folder.path())?);
    let mut clip = Memory::default();

    // The state and the recording of a room are the same for everybody.
    let [known, unknown] = [&mut a, &mut new].map(|w| -> Result<_> {
        w.go(Action::Host, &mut clip)?;
        w.host.session.record()?;
        (0..5).try_for_each(|_| w.tick(&mut clip))?;
        Ok((w.host.session.hash(), w.host.session.finish()?.to_bytes()))
    });
    assert!(known? == unknown?);

    wait(|| {
        a.tick(&mut clip)?;
        Ok(a.info().can_invite.then_some(()))
    })?;
    a.go(Action::Copy, &mut clip)?;
    b.go(Action::Join, &mut clip)?;
    wait(|| {
        a.tick(&mut clip)?;
        b.tick(&mut clip)?;
        assert_ne!(b.info().stage, Stage::Menu, "{:?}", b.info());
        Ok((b.info().players == [1, 2]).then_some(()))
    })?;
    for w in [&a, &b] {
        has(w, 0.5, "h");
        // The same name in a room is another game.
        assert!(w.host.session.saves.borrow_mut().list().is_empty());
        save(w, "together");
        assert_eq!(level(w), json!("together"));
    }
    // Both hop with the key that they have chosen, and then with another one from inside of the room.
    let mut hops = 0;
    for key in ["h", "j"] {
        if key == "j" {
            for w in [&mut a, &mut b] {
                w.host.session.controls.rebind("hop", &["j"]);
                w.host.session.player.change(|profile| profile.preferences.volume = 0.25);
            }
            wait(|| {
                a.tick(&mut clip)?;
                b.tick(&mut clip)?;
                let ready = |w: &Window| w.host.session.player.profile.keys["hop"] == ["j"];
                Ok((ready(&a) && ready(&b)).then_some(()))
            })?;
        }
        for guest in [false, true] {
            hops += 1;
            hear(&mut a, &mut b, &mut clip)?;
            let w = if guest { &mut b } else { &mut a };
            w.host.key(key, true, None)?;
            wait(|| {
                b.tick(&mut clip)?;
                hear(&mut a, &mut b, &mut clip)?;
                a.tick(&mut clip)?;
                Ok((a.host.session.state.game.view_for(HOST).edges == hops).then_some(()))
            })?;
        }
    }
    // One leaves, and the other one loses the room.
    a.go(Action::Leave, &mut clip)?;
    wait(|| {
        b.tick(&mut clip)?;
        Ok((b.info().stage == Stage::Menu).then_some(()))
    })?;
    for w in [&a, &b] {
        has(w, 0.25, "j");
        assert_eq!(level(w), json!("alone"));
    }
    drop((a, b));
    for file in files {
        assert!(file.with_file_name("saves/room/auto.json").is_file());
        let profile = Player::open(file).profile.clone();
        assert_eq!((profile.preferences.volume, &profile.keys["hop"]), (0.25, &vec!["j".to_owned()]));
        assert_eq!(profile.keys["fly"], ["a/d"]);
        assert_eq!(profile.kept["steps"], json!(7), "a room keeps nothing for one of its players");
    }
    Ok(())
}

#[test]
fn the_menu_goes_on_with_a_room_and_opens_a_copy_of_a_game_alone() -> Result {
    let folder = tempfile::tempdir()?;
    let lie = folder.path().join("lie");
    let open = || -> Result<Window> {
        let mut window = Window::of(folder.path(), Player::open(folder.path().join(player::FILE)))?;
        window.host.session.saves = shared(Saves::folder(lie.clone()));
        window.driver.saves = shared(window.host.session.saves.borrow().of_room());
        Ok(window)
    };
    let keep = |window: &Window| {
        let session = &window.host.session;
        let saved = Saved { name: "auto".into(), when: crate::saves::now(), ..Saved::default() };
        let bytes = session.save();
        session.saves.borrow_mut().write(saved, Box::new(move || bytes), None);
        assert!(session.saves.borrow_mut().take_faults(true).is_empty());
    };
    let mut clip = Memory::default();
    let mut a = open()?;
    a.tick(&mut clip)?;
    assert!(a.info().saves.is_empty());
    a.go(Action::Solo, &mut clip)?;
    a.host.session.state.game.x[0] = 40;
    keep(&a);
    a.go(Action::Leave, &mut clip)?;
    a.tick(&mut clip)?;
    let alone = std::fs::read(lie.join("auto.json"))?;
    let saves = |w: &Window| w.info().saves.iter().map(|one| (one.saved.name.clone(), one.solo)).collect::<Vec<_>>();
    assert_eq!(saves(&a), [("auto".to_owned(), true)]);

    // The world of the game alone is open to others, and what the room saves is its own.
    a.go(Action::Continue(0), &mut clip)?;
    assert_eq!((a.info().stage, a.host.session.state.game.x[0]), (Stage::Hosting, 40), "{}", a.info().notice);
    assert!(a.info().saves.is_empty());
    a.host.session.state.game.x[0] = 50;
    std::thread::sleep(Duration::from_millis(5));
    keep(&a);
    a.go(Action::Leave, &mut clip)?;
    a.tick(&mut clip)?;
    assert_eq!(saves(&a), [("auto".to_owned(), false), ("auto".to_owned(), true)]);
    drop(a);
    assert_eq!(std::fs::read(lie.join("auto.json"))?, alone);

    let mut a = open()?;
    a.tick(&mut clip)?;
    a.go(Action::Continue(0), &mut clip)?;
    assert_eq!((a.info().stage, a.host.session.state.game.x[0]), (Stage::Hosting, 50), "{}", a.info().notice);
    a.go(Action::Leave, &mut clip)?;
    a.go(Action::Continue(2), &mut clip)?;
    assert!(a.info().notice.contains("is gone"));
    assert_eq!(a.info().stage, Stage::Menu);
    drop(a);

    // One that cannot be read opens no room, and the menu says why.
    std::fs::write(lie.join("room/auto.json"), "{\"game\": \"another\", \"when\": 9e12}")?;
    let _ = std::fs::remove_file(lie.join("room/auto.old.json"));
    let mut a = open()?;
    a.tick(&mut clip)?;
    a.go(Action::Continue(0), &mut clip)?;
    assert_eq!(a.info().stage, Stage::Menu);
    assert!(a.info().notice.contains("belongs to the game `another`"), "{}", a.info().notice);
    a.go(Action::Continue(1), &mut clip)?;
    assert_eq!(a.info().stage, Stage::Hosting, "{}", a.info().notice);

    // The disk takes no more, and the player leaves at once.
    std::fs::remove_dir_all(lie.join("room"))?;
    std::fs::write(lie.join("room"), "")?;
    let saved = Saved { name: "late".into(), ..Saved::default() };
    a.host.session.saves.borrow_mut().write(saved, Box::new(Vec::new), None);
    a.go(Action::Leave, &mut clip)?;
    assert_eq!(a.info().stage, Stage::Menu);
    assert!(!a.info().notice.is_empty());

    // No network is no reason to take the saved game from the player.
    a.driver.choices = vec![("bad".into(), Route::Internet { relay: "http://127.0.0.1".into(), relay_only: true })];
    a.tick(&mut clip)?;
    a.go(Action::Continue(0), &mut clip)?;
    assert!(a.info().notice.contains("relay"), "{}", a.info().notice);
    assert!(a.info().saves[0].saved.fault.is_empty());
    Ok(())
}

#[cfg(feature = "mods")]
#[test]
fn a_room_after_a_room_still_has_the_mods_of_the_menu() -> Result {
    use crate::mods::{Choice, Selection};
    let folder = tempfile::tempdir()?;
    let choices = Selection { active: vec![Choice::files("loud")] };
    let homes = [tempfile::tempdir()?, tempfile::tempdir()?];
    let open = |home: &std::path::Path| -> Result<Window> {
        // Each player has it in their own folder.
        let of_mod = home.join("mods/loud");
        std::fs::create_dir_all(of_mod.join("tuning"))?;
        std::fs::write(of_mod.join("mod.toml"), "name = 'loud'\nversion = '1.0.0'\ngame = 'line'")?;
        std::fs::write(of_mod.join("tuning/points.toml"), "points = 9")?;
        choices.save(home, "line")?;
        Window::of(folder.path(), Player::open(home.join("player.json")))
    };
    let (mut a, mut b) = (open(homes[0].path())?, open(homes[1].path())?);
    let trials = homes.each_ref().map(|home| Selection::path(home.path(), "line").with_extension("trial"));
    assert!(trials.iter().all(|file| file.exists()));
    let mut clip = Memory::default();
    // The last game on this thread has no mods, and each window still has its own.
    let plain = || Session::<Line>::new(1, None, folder.path().to_owned());
    for _ in 0..2 {
        let _other = plain()?;
        a.go(Action::Host, &mut clip)?;
        assert_eq!(a.info().stage, Stage::Hosting, "{:?}", a.info());
        assert_eq!(a.host.session.base().mod_names(), ["loud"]);
        let listed = a.host.session.mods.borrow_mut().list();
        assert!(listed.len() == 1 && listed[0].on && listed[0].fault.is_empty(), "{listed:?}");
        assert_eq!(a.info().notice, "Guests need the same files of `loud`.");
        wait(|| {
            a.tick(&mut clip)?;
            Ok(a.info().can_invite.then_some(()))
        })?;
        a.go(Action::Copy, &mut clip)?;
        let _other = plain()?;
        b.go(Action::Join, &mut clip)?;
        wait(|| {
            a.tick(&mut clip)?;
            b.tick(&mut clip)?;
            assert_ne!(b.info().stage, Stage::Menu, "{:?}", b.info());
            Ok((b.info().stage == Stage::Guest && !trials.iter().any(|file| file.exists())).then_some(()))
        })?;
        assert_eq!(b.host.session.base().mod_names(), ["loud"]);
        b.go(Action::Leave, &mut clip)?;
        a.go(Action::Leave, &mut clip)?;
        assert_eq!(a.host.session.base().mod_names(), ["loud"]);
    }
    Ok(())
}

/// A game with a menu for rooms, whose player has allowed the code of a mod.
#[cfg(feature = "mods")]
mod with_code {
    use super::super::super::coded_room::{Coded, MANIFEST, code};
    use super::*;
    use crate::Game;
    use crate::mods::{Choice, Consent, Selection};

    struct Menu {
        dir: tempfile::TempDir,
        host: Host<Coded>,
        driver: Driver<Coded>,
        clip: Memory,
    }
    impl Menu {
        fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let folder = dir.path().join("mods/loud");
            std::fs::create_dir_all(&folder)?;
            std::fs::write(folder.join("mod.toml"), MANIFEST)?;
            std::fs::write(folder.join("mod.wasm"), code(7))?;
            std::fs::write(folder.join("words.txt"), "loud")?;
            let yes = Consent::Folder(std::fs::canonicalize(&folder)?);
            let choice = Choice { code: Some(yes), ..Choice::files("loud") };
            Selection { active: vec![choice] }.save(dir.path(), Coded::NAME)?;
            let player = Player::open(dir.path().join("player.json"));
            let mut host = Host::new(Session::begin(1, None, dir.path().to_owned(), player)?);
            let args = Args { files: Some(dir.path().to_owned()), ..Args::default() };
            let driver = Driver::new(&mut host, &args, None, draw);
            Ok(Self { dir, host, driver, clip: Memory::default() })
        }
        fn go(&mut self, action: Action) -> Result<Stage> {
            self.host.menu.lobby.as_mut().unwrap().action = Some(action);
            self.tick()
        }
        fn tick(&mut self) -> Result<Stage> {
            self.driver.tick(&mut self.host, &mut self.clip)?;
            Ok(self.host.menu.lobby.as_ref().unwrap().info.stage)
        }
        fn ticks(&mut self, count: u32) -> Result {
            (0..count).try_for_each(|_| self.tick().map(drop))
        }
        fn has_trial(&self) -> bool {
            self.host.session.trial.is_some()
        }
        fn runs_code(&self) -> bool {
            self.host.session.state.mods_live_here()
        }
        /// Whether the next start would doubt the mods if the system ended this program now.
        fn is_marked(&self) -> bool {
            Selection::path(self.dir.path(), Coded::NAME).with_extension("trial").exists()
        }
    }

    /// Otherwise code that ends the game in its first tick is on again at the next start, and nobody gets to the page
    /// that switches it off.
    #[test]
    fn code_that_has_not_run_has_not_passed() -> Result {
        let mut menu = Menu::new()?;
        for _ in 0..100 {
            assert_eq!(menu.tick()?, Stage::Menu);
            menu.host.session.pictured(0.25, false);
        }
        assert!(menu.is_marked(), "after a while in the menu");
        // Alone and in an own room the code runs, and the ticks of both count. Each action makes the first one.
        for action in [Action::Solo, Action::Host] {
            menu.go(action)?;
            assert!(menu.runs_code() && menu.host.session.state.game.score == 1007);
            menu.ticks(19)?;
            assert!(menu.is_marked() && menu.has_trial(), "{action:?}");
            assert_eq!(menu.go(Action::Leave)?, Stage::Menu);
            assert!(menu.is_marked() && menu.has_trial(), "after {action:?}");
        }
        assert_eq!(menu.go(Action::Host)?, Stage::Hosting);
        menu.ticks(18)?;
        assert!(menu.is_marked());
        menu.tick()?;
        assert!(!menu.is_marked() && !menu.has_trial());
        menu.go(Action::Leave)?;
        assert!(!menu.is_marked() && !menu.has_trial());
        Ok(())
    }

    /// A room goes on for the others, and a game alone has none.
    #[test]
    fn a_game_alone_waits_while_the_room_menu_is_open() -> Result {
        let mut menu = Menu::new()?;
        for (action, ticks) in [(Action::Solo, 6), (Action::Host, 6)] {
            let alone = action == Action::Solo;
            menu.go(action)?;
            menu.ticks(5)?;
            let tick = |menu: &Menu| menu.host.session.tick.0;
            assert_eq!(tick(&menu), ticks);
            menu.go(Action::Controls)?;
            menu.ticks(5)?;
            assert_eq!(tick(&menu), if alone { ticks } else { ticks + 6 });
            menu.go(Action::Controls)?;
            assert_eq!(tick(&menu), if alone { ticks + 1 } else { ticks + 7 });
            menu.go(Action::Leave)?;
        }
        Ok(())
    }

    #[test]
    fn a_game_that_waits_shows_its_last_tick_and_does_not_tremble() -> Result {
        let mut menu = Menu::new()?;
        menu.go(Action::Solo)?;
        let Menu { dir: _dir, host, driver, .. } = menu;
        let mut screen = crate::run::Screen::new(host, &Args { mute: true, ..Args::default() })?;
        screen.live = Some(Box::new(driver));
        let mut weights = |controls: bool| -> Result<Vec<f64>> {
            screen.host.menu.lobby.as_mut().unwrap().info.controls = controls;
            (0..5)
                .map(|_| screen.advance(false, Duration::from_millis(7)).map(|()| screen.shot(false).weight))
                .collect()
        };
        assert!(weights(false)?.iter().any(|weight| *weight < 1.));
        assert_eq!(weights(true)?, [1.; 5]);
        Ok(())
    }

    /// A game alone goes on behind the menu, and that waits for the answer before it does.
    #[test]
    fn the_menu_goes_on_with_the_game_alone_whose_card_has_stopped() -> Result {
        let home = tempfile::tempdir()?;
        let open = || -> Result<Menu> {
            let mut menu = Menu::new()?;
            menu.host.session.player = Player::open(home.path().join(player::FILE));
            menu.host.session.reports = Some(crate::report::Reports::new("menu", home.path(), home.path()));
            Ok(menu)
        };
        let mut menu = open()?;
        menu.go(Action::Solo)?;
        (0..5).try_for_each(|_| menu.tick().map(drop))?;
        assert_eq!(menu.driver.place(), Place::Alone);
        let (tick, hash) = (menu.host.session.tick, menu.host.session.hash());
        assert_eq!(menu.host.session.keep_unfinished(menu.driver.place())?, Kept::Offered);
        let Menu { dir: _dir, host, driver, .. } = open()?;
        let mut screen = crate::run::Screen::new(host, &Args { mute: true, ..Args::default() })?;
        screen.live = Some(Box::new(driver));
        screen.offer = crate::unfinished::Offer::of(&screen.host.session);
        screen.advance(false, Duration::from_millis(100))?;
        let code = agentengine_platform::KEY_ENTER;
        screen.input(agentengine_platform::Input::Key { code, label: code, down: true, repeat: false });
        assert_eq!((screen.host.session.tick, screen.host.session.hash()), (tick, hash));
        screen.advance(false, Duration::from_millis(100))?;
        assert!(screen.host.session.tick > tick);
        assert_eq!(screen.host.menu.lobby.as_ref().unwrap().info.stage, Stage::Solo);
        Ok(())
    }

    /// The same mod with the same yes is on at both, and a guest runs none of it.
    #[test]
    fn a_guest_learns_nothing_about_its_own_code() -> Result {
        let (mut host, mut guest) = (Menu::new()?, Menu::new()?);
        host.go(Action::Host)?;
        wait(|| {
            host.tick()?;
            Ok(host.host.menu.lobby.as_ref().unwrap().info.can_invite.then_some(()))
        })?;
        host.go(Action::Copy)?;
        guest.clip.pass = host.clip.pass.clone();
        guest.go(Action::Join)?;
        let mut first = None;
        wait(|| {
            host.tick()?;
            let stage = guest.tick()?;
            assert_ne!(stage, Stage::Menu, "{:?}", guest.host.menu.lobby.as_ref().unwrap().info);
            if stage != Stage::Guest {
                return Ok(None);
            }
            let now = guest.host.session.tick.0;
            Ok((now > *first.get_or_insert(now) + 70).then_some(()))
        })?;
        assert!(host.runs_code() && !host.is_marked(), "the host has played for a second with its code");
        assert!(!guest.runs_code() && guest.host.session.state.game.score == 1007, "it only sees what the code does");
        assert!(guest.is_marked() && !guest.has_trial(), "after a second as a guest");
        guest.go(Action::Leave)?;
        assert!(guest.runs_code() && guest.is_marked() && guest.has_trial());
        guest.go(Action::Solo)?;
        guest.ticks(58)?;
        assert!(guest.is_marked(), "nothing of the room counts");
        guest.tick()?;
        assert!(!guest.is_marked());
        Ok(())
    }

    #[test]
    fn a_slow_mod_goes_off_alone_and_in_the_room_of_its_player() -> Result {
        let runs = |menu: &mut Menu| {
            menu.host.session.state.game.score = 0;
            menu.tick().map(|_| menu.host.session.state.game.score > 0)
        };
        for action in [Action::Solo, Action::Host] {
            let mut menu = Menu::new()?;
            menu.go(action)?;
            assert!(runs(&mut menu)?, "{action:?}");
            for _ in 0..40 {
                menu.host.session.state.mods_took(Duration::from_millis(100));
                menu.tick()?;
            }
            assert!(!runs(&mut menu)?, "{action:?}");
        }
        Ok(())
    }
}

/// The world of a room is at its host, and the way into a saved one is the list of this menu.
#[test]
fn a_room_goes_on_after_the_card_of_its_host_has_stopped() -> Result {
    let (folder, home) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let open = || -> Result<Window> {
        let mut window = Window::of(folder.path(), Player::open(home.path().join(player::FILE)))?;
        window.host.session.saves = shared(Saves::folder(home.path().into()));
        window.driver.saves = shared(window.host.session.saves.borrow().of_room());
        Ok(window)
    };
    let mut clip = Memory::default();
    let mut window = open()?;
    assert_eq!(window.driver.place(), Place::Menu);
    assert_eq!(window.host.session.keep_unfinished(Place::Menu)?, Kept::Nothing);
    window.go(Action::Host, &mut clip)?;
    for _ in 0..20 {
        window.tick(&mut clip)?;
    }
    assert_eq!(window.driver.place(), Place::Host);
    // A saved room of the player has the name already.
    let own = json!({"about": "own", "state": {}}).to_string();
    std::fs::create_dir_all(home.path().join("room"))?;
    std::fs::write(home.path().join("room/Unfinished.json"), &own)?;
    let tick = window.host.session.tick;
    for name in ["unfinished 2", "unfinished 3"] {
        assert_eq!(window.host.session.keep_unfinished(window.driver.place())?, Kept::Room(name.into()));
    }
    assert_eq!(std::fs::read_to_string(home.path().join("room/Unfinished.json"))?, own);
    assert_eq!(window.host.session.keep_unfinished(Place::Guest)?, Kept::AtHost);

    let mut window = open()?;
    window.tick(&mut clip)?;
    let place = window.info().saves.iter().position(|one| one.saved.name == "unfinished 2").unwrap();
    window.go(Action::Continue(place), &mut clip)?;
    assert_eq!(window.info().stage, Stage::Hosting, "{}", window.info().notice);
    assert!(window.host.session.tick >= tick && window.host.session.tick.0 <= tick.0 + 1);
    Ok(())
}
