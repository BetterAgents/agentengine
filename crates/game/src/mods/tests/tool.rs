//! What `agentengine mod` hears from a game in development.
use super::*;
use crate::mods::told;

fn ask(root: &Path, home: Option<&Path>, asked: Value) -> Result<Value> {
    told::<Sample>(&asked.to_string(), root, || Ok(home.map(Path::to_owned)))
}

/// What the game finds out about the mod `one`, after 60 ticks.
fn check(root: &Path) -> Value {
    try_check::<Sample>(root, json!(null)).unwrap()
}

fn try_check<G: Game>(root: &Path, scene: Value) -> Result<Value> {
    let asked = json!({"do": "check", "name": "one", "ticks": 60, "scene": scene});
    told::<G>(&asked.to_string(), root, || Ok(None))
}

/// Why it does not know whether the mod is good.
fn unsure(says: &Value) -> String {
    assert_eq!((&says["good"], &says["faults"]), (&false.into(), &json!([])), "{says}");
    says["unsure"].to_string()
}

/// The files of a mod with what they do.
fn files(says: &Value) -> Vec<(&str, &str)> {
    let all = says["files"].as_array().unwrap().iter();
    all.map(|one| (one["file"].as_str().unwrap(), one["how"].as_str().unwrap())).collect()
}

fn texts(all: &Value) -> Vec<&str> {
    all.as_array().unwrap().iter().map(|one| one["text"].as_str().unwrap()).collect()
}

#[test]
fn the_first_file_of_a_mod_changes_the_game() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    let none = ask(root, None, json!({"do": "new"}))?;
    assert_eq!((&none["game"], &none["version"], &none["format"]), (&"sample".into(), &"1.5.0".into(), &1.into()));
    assert!(none["first"]["why"].as_str().unwrap().contains("assets/scenes/main.toml"), "{none}");

    let colors = "[entities.pen]\nprefab = 'tip'\n[entities.box]\nmesh.box.size = [1, 1, 1]\n\
        material = { color = '#ff3fa4', roughness = 0.5 }\n[entities.last]\nmaterial.color = '#ffffff'";
    write(root, "assets/scenes/main.toml", colors);
    let first = ask(root, None, json!({"do": "new"}))?["first"].take();
    assert_eq!((&first["entity"], &first["scene"]), (&"box".into(), &"main".into()));
    write(&install(root, "one", ""), first["file"].as_str().unwrap(), first["text"].as_str().unwrap());
    let says = check(root);
    assert_eq!((&says["good"], &says["ticks"], &says["scene"]), (&true.into(), &60.into(), &"main".into()), "{says}");
    assert_eq!(files(&says), [("scenes/main.add.toml", "adds to the one of the game")]);
    let play = Play::<Sample>::with_mods(root, 1, None, &selected(&["one"]))?;
    let plain = Play::<Sample>::in_folder(root, 1, None)?;
    let both = |path: &str| [&play, &plain].map(|play| play.value(path).unwrap());
    let [new, old] = both("world/box/material/color");
    assert_ne!(new, old, "it has another color also if it had that one before");
    let [new, old] = both("world/box/material/roughness");
    assert_eq!(new, old);
    Ok(())
}

#[test]
fn check_tells_what_each_file_does_and_what_goes_wrong_only_with_the_mod() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    let folder = install(root, "one", "");
    // A mistake of the game itself is nothing that the mod can repair, also if it keeps each mod out.
    write(root, "assets/prefabs/own.toml", "inq.amount = 1");
    let fault = try_check::<Sample>(root, json!(null)).unwrap_err();
    assert!(fault.cause.contains("also without `one`, and starts with no mod until"), "{fault}");
    assert!(fault.file.contains("own.toml"), "{fault}");
    write(root, "assets/prefabs/own.toml", "ink.amount = 1\nsound = { file = 'nohting' }");
    let says = check(root);
    assert!(unsure(&says).contains("it changes nothing in the game"), "{says}");
    assert_eq!((&says["good"], files(&says).len(), texts(&says["faults"]).len()), (&false.into(), 0, 0), "{says}");

    write(&folder, "words.txt", "stock");
    write(&folder, "values.add.toml", "power = 1");
    write(&folder, "prefabs/flea.toml", "ink.amount = 1");
    let says = check(root);
    let same = "changes nothing, because all of it was so before";
    let unused = "is named in no file, so maybe nobody uses it";
    let all = [("prefabs/flea.toml", unused), ("values.add.toml", same), ("words.txt", same)];
    assert_eq!(files(&says), all);
    assert!(unsure(&says).contains("it has only new files"), "{says}");

    write(&folder, "values.add.toml", "power = 2");
    write(&folder, "words.txt", "mine");
    write(&folder, "tune.toml", "rate = 9\nextra = 5");
    write(&folder, "scenes/main.add.toml", "entities.flea.prefab = 'flea'");
    write(&folder, "hum.mp3", "unread");
    let says = check(root);
    let replaces = "replaces the one of the game";
    let all = [
        ("prefabs/flea.toml", "is new, and another file names it"),
        ("scenes/main.add.toml", "adds to the one of the game"),
        ("tune.toml", replaces),
        ("values.add.toml", "adds to the one of the game"),
        ("words.txt", replaces),
    ];
    assert_eq!((files(&says), &says["good"]), (all.into(), &true.into()), "{says}");
    assert!(matches!(texts(&says["notes"])[..], [note] if note.contains("hum.mp3") && note.contains(".ogg")), "{says}");

    // It starts and has a mistake, and then it does not start.
    write(&folder, "prefabs/flea.toml", "ink.amount = 1\nsound = { file = 'nohting' }");
    let says = check(root);
    assert_eq!((&says["good"], &says["ticks"]), (&false.into(), &60.into()), "{says}");
    let faults = texts(&says["faults"]);
    assert!(faults.iter().any(|text| text.contains("prefabs/flea.toml") && text.contains("nohting")), "{faults:?}");
    assert!(faults.iter().all(|text| !text.contains("own.toml")), "{faults:?}");
    write(&folder, "scenes/main.add.toml", "\n[entities.pen\nink.amount = 1");
    let says = check(root);
    assert_eq!((&says["good"], &says["ticks"]), (&false.into(), &0.into()), "{says}");
    assert!(texts(&says["faults"])[0].contains("scenes/main.add.toml:2"), "{says}");

    // What it needs is on too, and then only what the mod itself adds is told.
    fs::remove_file(folder.join("scenes/main.add.toml"))?;
    write(&folder, "mod.toml", declaration("one", "after = ['two']"));
    let missing = try_check::<Sample>(root, json!(null)).unwrap_err();
    assert!(missing.cause.contains("`two`") && missing.fix.contains("`after`"), "{missing}");
    write(&install(root, "two", ""), "words.txt", "mine");
    let says = check(root);
    assert!(files(&says).contains(&("words.txt", same)), "{says}");
    Ok(())
}

#[test]
fn check_does_not_call_good_what_nobody_has_seen() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    write(root, "assets/scenes/cave.toml", "entities.bat.ink.amount = 1");
    // The text of a comment or a part of a word is no name.
    write(root, "assets/scenes/hall.toml", "[entities.multiple]    # tap\nink.amount = 1");
    let noise = |level| crate::sound::wav(8000, &[level; 64]);
    write(root, "assets/sounds/hit.wav", noise(1));
    let folder = install(root, "one", "");
    write(&folder, "sounds/hit.wav", noise(1));
    write(&folder, "sounds/tap.wav", noise(2));
    let same = "changes nothing, because all of it was so before";
    let says = check(root);
    let sounds = [("sounds/hit.wav", same), ("sounds/tap.wav", "is named in no file, so maybe nobody uses it")];
    assert_eq!(files(&says), sounds);
    assert!(unsure(&says).contains("only new files"), "{says}");
    // Whoever asks for `hit` gets the one that lies deeper too.
    fs::remove_dir_all(folder.join("sounds"))?;
    write(&folder, "more/sounds/hit.wav", noise(3));
    let says = check(root);
    assert_eq!(
        (files(&says), &says["good"]),
        (vec![("more/sounds/hit.wav", "replaces the one of the game")], &true.into())
    );

    write(&folder, "scenes/cave.add.toml", "entities.bat.ink.amount = 2");
    let says = check(root);
    assert!(unsure(&says).contains("so nobody saw how it does: scenes/cave.toml"), "{says}");
    let says = try_check::<Sample>(root, json!("cave"))?;
    assert_eq!((&says["scene"], &says["good"]), (&"cave".into(), &true.into()), "{says}");
    let none = ask(root, None, json!({"do": "check", "name": "one"})).unwrap_err();
    assert!(none.fix.contains("--ticks 600"), "{none}");
    Ok(())
}

#[cfg(feature = "physics-flat")]
#[test]
fn check_hears_what_only_a_played_game_tells_and_whether_it_was_played_to_the_end() -> Result<()> {
    use crate::physics::Physics2;

    /// In tick 10 it does what `words.txt` says.
    #[derive(Clone, Reflect)]
    struct Room {
        world: World,
        physics: Physics2,
        words: String,
    }
    impl Game for Room {
        const NAME: &str = "sample";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let world = start.load(start.scene.clone().as_deref().unwrap_or("main"))?;
            Ok(Self { world, physics: Physics2::new(), words: start.read("assets/words.txt")? })
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.physics2(&mut self.world, &mut self.physics);
            match self.words.as_str() {
                "panic" if step.tick.0 == 10 => panic!("the roof falls"),
                "quit" if step.tick.0 == 10 => step.quit(),
                _ => {}
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }

    let root = tempdir()?;
    let root = root.path();
    let hero = "[entities.hero]\nat = [0, 0]\ncharacter2 = {}\ncollider2.shape.box.size = [1, 1]";
    write(root, "assets/scenes/main.toml", hero);
    write(root, "assets/scenes/cave.toml", hero);
    write(root, "assets/words.txt", "stay");
    let folder = install(root, "one", "");
    let check = |scene: Value| try_check::<Room>(root, scene);
    write(&folder, "scenes/cave.add.toml", "entities.hero.body2 = {}");
    let says = check(json!(null))?;
    assert!(unsure(&says).contains("scenes/cave.toml") && says["unsure"].to_string().contains("--scene"), "{says}");
    let says = check(json!("cave"))?;
    assert!(texts(&says["faults"]).iter().any(|text| text.contains("it has a character and a body")), "{says}");
    assert_eq!((&says["good"], &says["ticks"]), (&false.into(), &60.into()), "{says}");
    write(&folder, "scenes/cave.add.toml", "entities.hero.at = [1, 0]");
    assert_eq!(check(json!("cave"))?["good"], true);

    // Only the mod ends it, and then the game does so itself.
    write(&folder, "words.txt", "panic");
    let says = check(json!("cave"))?;
    assert!(texts(&says["faults"])[0].contains("the roof falls"), "{says}");
    assert_eq!(says["good"], false);
    write(&folder, "words.txt", "quit");
    assert!(unsure(&check(json!("cave"))?).contains("in tick 10 of 60"));
    write(root, "assets/words.txt", "quit");
    fs::remove_file(folder.join("words.txt"))?;
    assert!(unsure(&check(json!("cave"))?).contains("--ticks 10"));
    write(root, "assets/words.txt", "panic");
    let fault = check(json!("cave")).unwrap_err();
    assert!(fault.cause.contains("also without `one`") && fault.cause.contains("the roof falls"), "{fault}");
    Ok(())
}

#[test]
fn a_game_that_breaks_only_with_the_mod_is_never_good() -> Result<()> {
    /// Says `words.txt` as a fault, and breaks under a rate of 13.
    #[derive(Clone, Reflect)]
    struct Bridge {
        words: String,
    }
    impl Game for Bridge {
        const NAME: &str = "sample";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
            settings.tables.push(&RULES);
        }
        fn new(start: &mut Start) -> Result<Self> {
            Ok(Self { words: start.read("assets/words.txt")? })
        }
        fn step(&mut self, step: &mut Step<()>) {
            step.log(json!({"level": "error", "text": self.words}));
            assert!(RULES.rate != 13 || step.tick.0 < 10, "too heavy");
        }
    }

    let root = tempdir()?;
    let root = root.path();
    write(root, "tune.toml", "rate = 2\nextra = 5");
    write(root, "assets/words.txt", "ready");
    let folder = install(root, "one", "");
    let check = || try_check::<Bridge>(root, json!(null));
    write(&folder, "tune.add.toml", "rate = 12");
    assert_eq!(check()?["good"], true);
    // This game does not begin where it is asked to.
    write(root, "assets/scenes/cave.toml", "entities.bat.at = [0, 0]");
    let elsewhere = try_check::<Bridge>(root, json!("cave")).unwrap_err().to_string();
    assert!(elsewhere.contains("did not load the scene file `cave`"), "{elsewhere}");
    write(&folder, "tune.add.toml", "rate = 13");
    let says = check()?;
    let broken = texts(&says["faults"]);
    assert!(broken.len() == 1 && broken[0].contains("too heavy"), "{says}");
    // Also if the game says the very same without the mod, and does not break.
    write(root, "assets/words.txt", broken[0]);
    let again = check()?;
    assert_eq!((&again["good"], texts(&again["faults"])), (&false.into(), broken), "{again}");
    Ok(())
}

#[test]
fn check_tells_of_a_surface_without_room() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    let plain = "fn surface(at: Point) -> Look { return plain(at); }";
    (0..16).for_each(|i| write(root, &format!("shaders/f{i:02}.wgsl"), plain));
    let folder = install(root, "one", "");
    let scene = "[entities.pool]\nmesh.box.size = [1, 1, 1]\nmaterial.shader = 'lava'";
    write(&folder, "scenes/main.add.toml", scene);
    write(&folder, "shaders/lava.wgsl", plain);
    let says = check(root);
    assert!(texts(&says["faults"]).iter().any(|text| text.contains("no room") && text.contains("`lava`")), "{says}");
    assert_eq!((&says["good"], files(&says)[1].1), (&false.into(), "is new, and another file names it"), "{says}");
    fs::remove_file(root.join("shaders/f15.wgsl"))?;
    assert_eq!(check(root)["good"], true);
    Ok(())
}

#[test]
fn list_tells_the_order_and_who_wins() -> Result<()> {
    let (root, home) = (tempdir()?, tempdir()?);
    let root = root.path();
    stock(root);
    for name in ["first", "second", "third"] {
        let amount = name.len();
        write(&install(root, name, ""), "prefabs/tip.add.toml", format!("ink.amount = {amount}"));
    }
    write(root, "mods/broken/mod.toml", "name = 'broken'\nversoin = '1'");
    let list = || ask(root, Some(home.path()), json!({"do": "list"}));
    let names = |says: &Value, on: bool| -> Vec<String> {
        let all = says["mods"].as_array().unwrap().iter().filter(|one| one["on"] == on);
        all.map(|one| one["name"].as_str().unwrap().to_owned()).collect()
    };
    let says = list()?;
    assert_eq!((names(&says, true).len(), names(&says, false).len(), &says["notes"]), (0, 4, &json!([])), "{says}");
    selected(&["second", "first"]).save(home.path(), "sample")?;
    let says = list()?;
    assert_eq!((names(&says, true), &says["faults"]), (vec!["second".into(), "first".into()], &json!([])), "{says}");
    assert_eq!(files(&says["mods"][1]), [("prefabs/tip.add.toml", "adds to the one of the game")]);
    let broken = says["mods"].as_array().unwrap().iter().find(|one| one["name"] == "broken").unwrap();
    assert!(broken["fault"].as_str().unwrap().contains("versoin"), "{says}");
    let notes = says["notes"].to_string();
    assert!(notes.contains("tip") && notes.contains("`second`") && !notes.contains("third"), "{notes}");
    // One that cannot be read does not hide the others.
    write(root, "mods/first/prefabs/tip.add.toml", "ink = ");
    let says = list()?;
    assert!(says["faults"][0]["place"].as_str().unwrap().contains("tip.add.toml"), "{says}");
    assert_eq!(names(&says, true).len(), 2);
    Ok(())
}

#[test]
fn a_new_entity_is_named_and_so_is_a_name_with_a_mistake() -> Result<()> {
    let (root, home) = (tempdir()?, tempdir()?);
    let root = root.path();
    stock(root);
    let main = "include = ['base', 'more/*']\nentities.player.ink.amount = 1\nentities.coin-6.ink.amount = 1";
    write(root, "assets/scenes/main.toml", main);
    write(root, "assets/scenes/base.toml", "entities.floor.ink.amount = 1");
    write(root, "assets/scenes/more/tree.toml", "entities.tree.ink.amount = 1");
    let folder = install(root, "one", "");
    let new = |says: &Value| says["files"][0]["new"].as_str().map(str::to_owned);
    let ink = |names: &[&str]| names.iter().map(|name| format!("entities.{name}.ink.amount = 2\n")).collect::<String>();
    write(&folder, "scenes/main.add.toml", ink(&["player", "floor", "tree"]));
    let says = check(root);
    assert_eq!((new(&says), &says["good"]), (None, &true.into()), "{says}");
    // Both are legal, and only somebody who reads it knows which one is a mistake.
    write(&folder, "scenes/main.add.toml", ink(&["moon", "plyer", "coin-7"]));
    let says = check(root);
    let named = "`moon`, `plyer` (did you mean `player`?), `coin-7`";
    assert_eq!((new(&says).as_deref(), &says["good"]), (Some(named), &true.into()), "{says}");
    selected(&["one"]).save(home.path(), "sample")?;
    let says = ask(root, Some(home.path()), json!({"do": "list"}))?;
    assert_eq!(new(&says["mods"][0]).as_deref(), Some(named), "{says}");
    write(&folder, "scenes/main.add.toml", ink(&["a1", "b1", "c1", "d1", "e1", "f1", "g1"]));
    assert_eq!(new(&check(root)).as_deref(), Some("`a1`, `b1`, `c1`, `d1`, `e1`, and 2 more"));
    Ok(())
}

#[test]
fn pack_refuses_a_text_that_nobody_can_read_and_leaves_the_good_pack() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    let folder = install(root, "one", "");
    let out = root.join("out");
    fs::create_dir(&out)?;
    let file = out.join("one.mod");
    let pack = || ask(root, None, json!({"do": "pack", "folder": folder, "file": file}));
    // The game has none of these files, and that is nothing for `pack`.
    write(&folder, "prefabs/coin.add.toml", "ink.amount = 2");
    write(&folder, "words.txt", "radius = = 0.5");
    assert!(pack()?["faults"].is_null());
    let good = fs::read(&file)?;
    for (name, text) in [("prefabs/coin.add.toml", "\nradius = = 0.5"), ("prefabs/own.toml", "\n[ink")] {
        write(&folder, name, text);
        let says = pack()?;
        let fault = &says["faults"][0];
        assert_eq!(fault["place"], format!("{name}:2"), "{says}");
        assert!(fault["fix"].as_str().unwrap().contains("repair this line"), "{says}");
        assert!(fs::read(&file)? == good && fs::read_dir(&out)?.count() == 1, "only the good pack lies there");
        write(&folder, name, "ink.amount = 2");
    }
    assert!(pack()?["faults"].is_null() && fs::read(&file)? != good);
    // A file that cannot be cooked has its place in the same words.
    stock(root);
    write(&folder, "sounds/tap.wav", "no sound");
    assert_eq!(pack()?["faults"][0]["place"], "sounds/tap.wav");
    let text = check(root)["faults"][0]["text"].as_str().unwrap().to_owned();
    assert!(text.starts_with("mods/one/sounds/tap.wav: "), "{text}");
    Ok(())
}

#[test]
fn a_wrong_question_says_what_to_ask() {
    #[derive(Clone, Reflect)]
    struct Closed {}
    impl Game for Closed {
        const NAME: &str = "closed";
        type Command = u32;
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self {})
        }
        fn step(&mut self, _: &mut Step<u32>) {}
    }
    let root = tempdir().unwrap();
    let ask = |asked: &str| told::<Sample>(asked, root.path(), || Ok(None)).unwrap_err().to_string();
    assert!(ask("list").contains("needs JSON"));
    assert!(ask("{\"do\": \"lsit\"}").contains("did you mean `list`?"));
    let closed = told::<Closed>("{\"do\": \"list\"}", root.path(), || Ok(None)).unwrap_err();
    assert!(closed.fix.contains("settings.mods.files = true"), "{closed}");
}

/// Allows code too, so that its mods could do something.
#[derive(Clone, Reflect)]
struct Coded {
    score: u32,
}
impl Game for Coded {
    const NAME: &str = "sample";
    type Command = bool;
    fn settings(settings: &mut Settings) {
        settings.mods = Mods { code: true, does: &["write:score"], ..allow() };
    }
    fn types(types: &mut Types) {
        Sample::types(types);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { score: start.read("assets/words.txt")?.len() as u32 })
    }
    fn step(&mut self, step: &mut Step<bool>) {
        assert_ne!(self.score, 7, "the code runs, in tick {}", step.tick.0);
    }
}

/// It writes 7 into the score in each tick.
fn seven() -> Vec<u8> {
    let acts = agentengine_mods::pack::encode(&json!([[["write", "score", 7]], null])).unwrap();
    let bytes: String = acts.iter().map(|byte| format!("\\{byte:02x}")).collect();
    let text = format!(
        r#"(module (memory (export "memory") 24) (data (i32.const 1024) "{bytes}")
        (func (export "mod_abi") (result i32) i32.const 1)
        (func (export "mod_space") (param i32) (result i32) i32.const 1310720)
        (func (export "mod_call") (param $what i32) (param i32) (param i32) (result i64)
            local.get $what i32.const 1 i32.eq if i64.const {} return end
            i64.const 1))"#,
        (1024_usize << 32) | acts.len()
    );
    wat::parse_str(&text).unwrap()
}

#[test]
fn the_tools_run_no_code_and_say_so() -> Result<()> {
    let root = tempdir()?;
    let root = root.path();
    stock(root);
    let home = root.join("home");
    let folder = install(root, "one", "[code]\nfile = 'mod.wasm'\ndoes = ['write:score']");
    write(&folder, "mod.wasm", seven());
    let ask = |asked: Value| told::<Coded>(&asked.to_string(), root, || Ok(Some(home.clone())));
    let choose = |choice: Choice| Selection { active: vec![choice] }.save(&home, "sample");
    let of_list = |says: &Value, key: &str| says["mods"][0][key].as_str().unwrap_or_default().to_owned();

    // First the proof that it would run: the game breaks then.
    let mut play = Play::<Coded>::with_mods(root, 1, None, &Selection { active: vec![Choice::with_code("one")] })?;
    let fault = crate::crash::guard(|| play.step(3).tick()).err().map(|fault| fault.to_string());
    let broken = play.host.session.broken.as_ref().map(Fault::to_string).or(fault).unwrap_or_default();
    assert!(broken.contains("the code runs"), "{broken}");
    drop(play);

    assert!(of_list(&ask(json!({"do": "list"}))?, "code").contains("waits until the player allows it"));
    choose(Choice::files("one"))?;
    assert!(of_list(&ask(json!({"do": "list"}))?, "code").contains("waits until the player allows it"));
    // Also with a yes for just this folder nothing runs here.
    let yes = Consent::Folder(fs::canonicalize(&folder)?);
    choose(Choice { code: Some(yes), ..Choice::files("one") })?;
    let says = ask(json!({"do": "list"}))?;
    assert!(of_list(&says, "code").contains("the player has allowed it. Nobody has looked"), "{says}");
    assert_eq!((&says["mods"][0]["on"], &says["faults"]), (&true.into(), &json!([])), "{says}");
    ask(json!({"do": "new"}))?;

    let look = || ask(json!({"do": "check", "name": "one", "ticks": 60}));
    let says = look()?;
    let words = unsure(&says);
    assert!(words.contains("`one` has code") && words.contains("--with-mods one"), "{says}");
    assert!(!words.contains("it changes nothing"), "{says}");
    assert_eq!(says["ticks"], 60);
    // Files that are good do not make the code good.
    write(&folder, "words.txt", "mine");
    assert!(unsure(&look()?).contains("`one` has code"));
    // The same for one that is on only because another needs it.
    write(&install(root, "two", "after = ['one']"), "words.txt", "yours");
    let says = ask(json!({"do": "check", "name": "two", "ticks": 60}))?;
    assert!(unsure(&says).contains("`one` has code"), "{says}");

    let file = root.join("one.mod");
    let pack = || ask(json!({"do": "pack", "folder": folder, "file": file}));
    let says = pack()?;
    assert_eq!(says["files"], json!(["mod.toml", "mod.wasm", "words.txt"]));
    assert!(says["notes"].to_string().contains("nobody has looked at this code"), "{says}");
    assert_eq!(&fs::read(&file)?[..5], b"AMOD2");
    pack()?;

    // One that cannot run stands there as what it is, and the files of the mod still work.
    fs::remove_file(folder.join("mod.wasm"))?;
    let says = ask(json!({"do": "list"}))?;
    assert!(of_list(&says, "fault").contains("mod.wasm"), "{says}");
    assert!(of_list(&says, "code").starts_with("does not run until that is repaired"), "{says}");
    assert_eq!(says["faults"], json!([]), "{says}");
    assert_eq!(&fs::read(&file)?[..5], b"AMOD2");
    assert!(pack().is_err());
    Ok(())
}
