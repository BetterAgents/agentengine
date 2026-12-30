//! What `agentengine mod` hears from a game in development.
use super::*;
use crate::mods::told;

fn ask(root: &Path, home: Option<&Path>, asked: Value) -> Result<Value> {
    told::<Sample>(&asked.to_string(), root, || Ok(home.map(Path::to_owned)))
}

/// What the game finds out about the mod `one`, after 60 ticks.
fn check(root: &Path) -> Value {
    ask(root, None, json!({"do": "check", "name": "one", "ticks": 60})).unwrap()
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
    // A mistake of the game itself is nothing that the mod can repair.
    write(root, "assets/prefabs/own.toml", "inq.amount = 1");
    let folder = install(root, "one", "");
    let says = check(root);
    assert_eq!((&says["good"], files(&says).len(), texts(&says["faults"]).len()), (&false.into(), 0, 0), "{says}");

    write(&folder, "words.txt", "stock");
    write(&folder, "values.add.toml", "power = 1");
    write(&folder, "prefabs/flea.toml", "ink.amount = 1");
    let says = check(root);
    let same = "changes nothing, because all of it was so before";
    let unused = "is named in no file, so maybe nobody uses it";
    let all = [("prefabs/flea.toml", unused), ("values.add.toml", same), ("words.txt", same)];
    assert_eq!((files(&says), &says["good"]), (all.into(), &false.into()));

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
    let missing = ask(root, None, json!({"do": "check", "name": "one"})).unwrap_err();
    assert!(missing.cause.contains("`two`") && missing.fix.contains("`after`"), "{missing}");
    write(&install(root, "two", ""), "words.txt", "mine");
    let says = check(root);
    assert!(files(&says).contains(&("words.txt", same)), "{says}");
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
