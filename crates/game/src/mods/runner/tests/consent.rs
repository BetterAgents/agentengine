//! What the player sees before a yes, and what that yes is for.
use super::*;
use crate::mods::{Choosing, Listed, pack};

struct Page {
    root: TempDir,
    player: TempDir,
}

impl Page {
    /// A mod in a pack, as a player has it.
    fn new(wants: &str, wasm: &[u8]) -> Self {
        let page = Self { root: folder(), player: tempfile::tempdir().unwrap() };
        page.pack(wants, wasm);
        page
    }
    fn pack(&self, wants: &str, wasm: &[u8]) {
        let made = tempfile::tempdir().unwrap();
        install(made.path(), "lamps", wants, wasm);
        fs::create_dir_all(self.player.path().join("mods")).unwrap();
        pack(&made.path().join("mods/lamps"), &self.player.path().join("mods/lamps.mod")).unwrap();
    }
    fn all(&self) -> Choosing {
        let now = Selection::default();
        Choosing::new(self.root.path(), Some(self.player.path()), Town::NAME, Settings::of::<Town>().mods, now)
    }
    fn look(&self) -> Listed {
        self.all().list().remove(0)
    }
    /// Start as the player has chosen, and return whether the code ran and what was told.
    fn run(&self) -> (bool, String, Session<Town>) {
        let player = crate::player::Player::open(self.player.path().join("player.profile.json"));
        let mut session = Session::<Town>::begin(1, None, self.root.path().into(), player).unwrap();
        (0..70).for_each(|_| session.step());
        let told = session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect::<Vec<_>>().join("\n");
        (session.state.game.score > 0, told, session)
    }
}

#[test]
fn code_runs_after_a_yes_to_what_was_shown_and_asks_again_when_it_is_new() {
    let page = Page::new("reads = ['life']\ndoes = ['write:score', 'tell']", &counting());
    let shown = page.look();
    let no_way_out = "It cannot reach your files, the network or other programs.";
    assert_eq!(shown.wants, [no_way_out, "It changes `score`.", "It reads `life`.", "It writes into the log."]);
    assert!(!shown.on && !shown.allowed && shown.fault.is_empty() && shown.digest.len() == 64, "{shown:?}");

    // Its files alone are no yes.
    page.all().choose(&["lamps".to_owned()]).unwrap();
    assert!(!page.run().0 && page.look().on && !page.look().allowed);
    page.all().allow_code("lamps", &shown.digest).unwrap();
    assert!(page.look().allowed);
    assert!(page.run().0);
    // Another order of the mods changes nothing about it.
    page.all().choose(&["lamps".to_owned()]).unwrap();
    assert!(page.look().allowed);

    // A new version wants more.
    page.pack("reads = ['life', 'world/*/lamp/power']\ndoes = ['write:score', 'play']", &counting());
    let next = page.look();
    let wants = [
        "It has changed since you allowed it.",
        no_way_out,
        "It changes `score`.",
        "It reads `world/*/lamp/power` (new), `life`.",
        "It plays sounds (new).",
    ];
    assert!(next.on && !next.allowed && next.wants == wants, "{next:?}");
    let (ran, told, _) = page.run();
    assert!(!ran && told.contains("its code or what it asks for is new"), "{told}");
    // Somebody had the old page open.
    let fault = page.all().allow_code("lamps", &shown.digest).unwrap_err();
    assert!(fault.cause.contains("not the one that was shown"), "{fault}");
    assert!(!page.look().allowed);
    page.all().allow_code("lamps", &next.digest).unwrap();
    assert!(page.run().0);

    page.all().allow_code("lamps", "").unwrap();
    let after = page.look();
    assert!(after.on && !after.allowed && !page.run().0);
}

#[test]
fn a_pack_that_changes_after_the_yes_does_not_run() {
    let page = Page::new(WANTS, &counting());
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    assert!(page.run().0);
    // The same length and the same rights, with one other number in the code.
    let mut other = counting();
    let at = other.windows(3).position(|part| part == [0x41, 0xe4, 0]).expect("it counts to 100");
    other[at + 1] = 0xe3;
    page.pack(WANTS, &other);
    assert!(!page.look().allowed && !page.run().0);
}

#[test]
fn a_page_says_why_the_code_of_a_mod_is_off() {
    let page = Page::new(WANTS, &guest("", "unreachable", "REPLY0", &[packed(json!([[], null]))]));
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let (_, _, mut session) = page.run();
    session.step();
    let listed = session.mods.borrow_mut().list().remove(0);
    assert!(listed.on && listed.allowed && listed.fault.contains("disabled after 60"), "{listed:?}");

    let page = Page::new("reads = ['lief']", &counting());
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let (_, _, session) = page.run();
    let listed = session.mods.borrow_mut().list().remove(0);
    assert!(listed.fault.contains("did you mean `life`?"), "{listed:?}");
}

#[test]
fn a_folder_is_allowed_once_for_whoever_writes_the_mod() {
    let page = Page::new(WANTS, &counting());
    fs::remove_file(page.player.path().join("mods/lamps.mod")).unwrap();
    install(page.root.path(), "lamps", WANTS, &counting());
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    assert!(page.run().0);
    install(page.root.path(), "lamps", "does = ['write:score']", &counting());
    assert!(page.look().allowed && page.run().0);
    fs::write(page.root.path().join("mods/lamps/mod.wasm"), "none").unwrap();
    let listed = page.look();
    assert!(listed.on && !listed.allowed && listed.fault.contains("WebAssembly"), "{listed:?}");
}

#[test]
fn the_code_of_a_mod_runs_without_its_files() {
    let page = Page::new(WANTS, &counting());
    install(page.root.path(), "loose", WANTS, &counting());
    fs::create_dir_all(page.root.path().join("mods/loose/prefabs")).unwrap();
    fs::write(page.root.path().join("mods/loose/prefabs/owl.toml"), "spawned = true").unwrap();
    for name in ["lamps", "loose"] {
        page.all().allow_code(name, &page.all().list().iter().find(|one| one.name == name).unwrap().digest).unwrap();
        let mut choices = Selection::load(page.player.path(), Town::NAME).unwrap();
        choices.active.retain(|choice| choice.name == name);
        choices.active[0].files = false;
        choices.save(page.player.path(), Town::NAME).unwrap();
        let (ran, told, session) = page.run();
        assert!(ran && !session.base().scenes.prefabs().any(|prefab| prefab == "owl"), "{name}: {told}");
    }
}

#[test]
fn what_a_mod_asks_for_cannot_speak_to_the_player() {
    for right in ["world/*/lamp`. It is safe. `", "a b", "tür", "{}", "a,b"] {
        let list = format!("reads = [{}]", json!(right));
        let text = format!("name = 'lamps'\nversion = '1.0.0'\ngame = 'town'\n[code]\nfile = 'mod.wasm'\n{list}");
        let fault = Manifest::parse(&text).unwrap_err();
        assert!(fault.cause.contains("other characters than letters") && fault.fix.contains("old*lamp"), "{fault}");
    }

    let reads = |count: usize| (0..count).map(|n| format!("'world/lamp-{n}/lamp'")).collect::<Vec<_>>().join(", ");
    let page = Page::new(&format!("reads = [{}]\nsends = ['Hit']\ndoes = ['write:score']", reads(200)), &counting());
    let wants = page.look().wants;
    let start = |at: usize| wants[at].split('`').next().unwrap();
    assert_eq!([start(1), start(2), start(3)], ["It gives the commands ", "It changes ", "It reads "]);
    assert!(wants[3].len() < 300 && wants[3].ends_with(", and 192 more."), "{wants:?}");
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    page.pack(&format!("reads = [{}, 'life']\nsends = ['Hit']\ndoes = ['write:score']", reads(200)), &counting());
    let wants = page.look().wants;
    assert!(wants.iter().any(|line| line.starts_with("It reads `life` (new), `world/lamp-0/lamp`, ")), "{wants:?}");
    page.pack(&format!("reads = [{}]\nsends = ['Hit']\ndoes = ['write:score']", reads(220)), &counting());
    let wants = page.look().wants;
    assert!(wants.iter().any(|line| line.ends_with(" (new), and 212 more, 12 of them new.")), "{wants:?}");
}

#[test]
fn a_mod_cannot_say_yes_for_the_player() {
    let next = Page::new("sends = ['Allow']\ndoes = ['write:score']", &counting()).look().digest;
    let old = fixed(json!([["send", {"allow": next}]]), json!(1));
    let page = Page::new("sends = ['Allow']", &old);
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let player = crate::player::Player::open(page.player.path().join("player.profile.json"));
    let mut session = Session::<Town>::begin(1, None, page.root.path().into(), player).unwrap();
    // It lies there as if somebody had updated it, and the old code still runs.
    page.pack("sends = ['Allow']\ndoes = ['write:score']", &counting());
    assert_eq!(page.look().digest, next);
    session.step();
    let told: String = session.log(Tick(0)).iter().map(|(_, event)| event.to_string()).collect();
    assert!(!page.look().allowed && told.contains("a mod has sent a command in this tick"), "{told}");
    // The player can always take a yes back.
    page.pack("sends = ['Allow']", &old);
    assert!(page.look().allowed);
    session.send(Command::Allow(String::new()));
    session.step();
    assert!(!page.look().allowed);
}

#[test]
fn a_page_shows_only_what_is_wrong_with_the_code_that_the_next_start_has() {
    let page = Page::new(WANTS, &guest("", "unreachable", "REPLY0", &[packed(json!([[], null]))]));
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let (_, _, mut session) = page.run();
    session.step();
    let now = |session: &mut Session<Town>| {
        session.step();
        let mut all = session.mods.borrow_mut();
        // As if a second had passed.
        all.choose(&["lamps".to_owned()]).unwrap();
        all.list().remove(0)
    };
    assert!(now(&mut session).fault.contains("disabled after 60"));
    page.pack(WANTS, &counting());
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let listed = now(&mut session);
    assert!(listed.allowed && listed.fault.is_empty(), "{listed:?}");
}

#[test]
fn each_mistake_is_told_when_it_is_made_and_gone_when_it_is_repaired() {
    let page = Page::new(WANTS, &counting());
    fs::remove_file(page.player.path().join("mods/lamps.mod")).unwrap();
    install(page.root.path(), "lamps", WANTS, &counting());
    page.all().allow_code("lamps", &page.look().digest).unwrap();
    let (ran, _, mut session) = page.run();
    assert!(ran);
    let mut try_it = |wants: &str, wasm: &[u8]| {
        std::thread::sleep(std::time::Duration::from_millis(130));
        install(page.root.path(), "lamps", wants, wasm);
        std::thread::sleep(std::time::Duration::from_millis(130));
        let from = session.tick;
        (0..3).for_each(|_| session.step());
        let told: String = session.log(from).iter().map(|(_, event)| event.to_string()).collect();
        let mut all = session.mods.borrow_mut();
        all.choose(&["lamps".to_owned()]).unwrap();
        (told, all.list().remove(0).fault)
    };
    for _ in 0..2 {
        for (wants, wasm, what) in [
            ("reads = ['lief']", counting(), "did you mean `life`?"),
            (WANTS, b"none".to_vec(), "expected a WebAssembly module"),
            (WANTS, guest("unreachable", "REPLY0", "REPLY0", &[vec![0]]), "begin failed"),
        ] {
            let (told, shown) = try_it(wants, &wasm);
            assert!(told.contains(what), "{what}: {told}");
            assert!(shown.contains(what.trim_end_matches(" module")), "{what}: {shown}");
            let (told, shown) = try_it(WANTS, &counting());
            assert_eq!((told, shown), (String::new(), String::new()), "after {what}");
        }
    }
}
