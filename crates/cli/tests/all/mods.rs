//! `mod`, with a small program that answers as a game does, so nothing here builds an engine. What a real game answers
//! is tested in `crates/game`, and the last test goes the whole way.
use crate::helper::{CRATES, Project, copy, real, says};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

mod code;

const GAME: &str = r#"
fn main() {
    let mut args = std::env::args().skip(1);
    assert_eq!(args.next().as_deref(), Some("--mod"));
    std::fs::write(std::env::current_dir().unwrap().join("asked"), args.next().unwrap()).unwrap();
    // In an application nothing else lies beside the program.
    let answer = std::fs::read_to_string("answer").or_else(|_| std::fs::read_to_string("../answer")).unwrap();
    if answer.starts_with('{') {
        return println!("{answer}");
    }
    if answer == "flood" {
        loop {
            println!("{answer}");
        }
    }
    if answer == "child" {
        // It has the output of this one, and does not end with it.
        std::fs::write("answer", "sleep").unwrap();
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--mod", "{}"]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        return;
    }
    if answer == "sleep" {
        std::thread::sleep(std::time::Duration::from_secs(6));
        return;
    }
    eprintln!("{answer}");
    std::process::exit(1);
}
"#;

/// A game in `ball`, and beside it an engine with a small stand-in for the game crate.
fn game() -> Project {
    let project = Project::empty();
    let engine = project.root.with_file_name("engine");
    let package = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{more}")
    };
    fs::create_dir_all(engine.join("crates/game/src")).unwrap();
    fs::write(engine.join("crates/game/Cargo.toml"), package("agentengine-game", "[workspace]\n")).unwrap();
    fs::write(engine.join("crates/game/src/lib.rs"), "").unwrap();
    let needs = "[dependencies]\nagentengine-game = { path = \"../engine/crates/game\" }\n[workspace]\n";
    project.write("Cargo.toml", &package("town", needs));
    fs::create_dir(project.root.join("src")).unwrap();
    project.write("src/main.rs", GAME);
    answer(&project, new());
    project
}

fn answer(project: &Project, mut says: Value) {
    says["format"] = 1.into();
    project.write("answer", &says.to_string());
}

fn new() -> Value {
    let text = "[entities.hall.material]\ncolor = \"#ff3fa4\"\n";
    let first = json!({"file": "scenes/main.add.toml", "text": text, "entity": "hall", "scene": "main"});
    json!({"game": "town", "version": "1.5.0", "first": first})
}

/// A mod by hand, of which only the game reads the mod.toml.
fn install(project: &Project, name: &str) {
    fs::create_dir_all(project.root.join("mods").join(name)).unwrap();
    project.write(&format!("mods/{name}/mod.toml"), "");
}

fn read(project: &Project, file: &str) -> String {
    fs::read_to_string(project.root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn asked(project: &Project) -> Value {
    serde_json::from_str(&read(project, "asked")).unwrap()
}

#[test]
fn a_new_mod_has_a_file_that_changes_something_and_says_what_is_next() {
    let project = game();
    let said = project.good(&["mod", "new", "dim"]);
    says(&said, &["made mods/dim: mod.toml, scenes/main.add.toml", "gives `hall` in the scene `main` another color"]);
    says(&said, &["next: agentengine mod check dim"]);
    assert_eq!(asked(&project), json!({"do": "new"}));
    let manifest: toml::Table = read(&project, "mods/dim/mod.toml").parse().unwrap();
    let text = |key: &str| manifest[key].as_str().unwrap();
    assert_eq!(["name", "version", "game", "needs", "about"].map(text), ["dim", "0.1.0", "town", "1.5.0", ""]);
    says(&read(&project, "mods/dim/scenes/main.add.toml"), &["[entities.hall.material]"]);
    says(&project.bad(1, &["mod", "new", "dim"]), &["mods/dim is there already", "choose another name"]);

    answer(&project, json!({"game": "x\"\n[evil]", "version": "", "first": {"why": "there is no scene"}}));
    says(&project.good(&["mod", "new", "2-quiet"]), &["changes nothing yet, because there is no scene"]);
    let manifest: toml::Table = read(&project, "mods/2-quiet/mod.toml").parse().unwrap();
    assert_eq!((manifest["game"].as_str(), manifest.get("needs")), (Some("x\"\n[evil]"), None));

    project.write("answer", "this game takes no mods (fix: set it)");
    says(&project.bad(1, &["mod", "new", "more"]), &["this game takes no mods", "fix: set it"]);
    project.write("answer", "a \u{1b}[2Jfault\nand more");
    let said = project.bad(1, &["mod", "list"]);
    says(&said, &["fault", "and more"]);
    assert!(!said.contains('\u{1b}'), "{said}");
    project.write("answer", "{\"format\": 2}");
    says(&project.bad(1, &["mod", "list"]), &["does not know", "same version as the game"]);
}

#[test]
fn a_mod_and_its_files_stay_in_their_folder() {
    let project = game();
    for name in ["../dim", "a b", "con", "AUX", "nul", "com1", "a/b", "-dim", ""] {
        for what in ["new", "check", "pack"] {
            says(&project.bad(2, &["mod", what, name]), &["invalid mod name"]);
        }
    }
    for file in
        ["../../evil.toml", "scenes/../../evil.toml", "/evil.toml", "src/lib.rs", "scenes\\..\\evil.toml", "C:evil"]
    {
        let mut says_of = new();
        says_of["first"]["file"] = file.into();
        answer(&project, says_of);
        says(&project.bad(1, &["mod", "new", "dim"]), &["outside", "not from this engine"]);
        assert!(!project.root.join("mods/dim").exists() && !project.root.join("evil.toml").exists(), "{file}");
    }
}

#[test]
fn an_installed_game_is_enough() {
    let project = game();
    project.good(&["mod", "new", "dim"]);
    let name = format!("town{}", std::env::consts::EXE_SUFFIX);
    // As an application for the Mac has it, and beside its files as on the others.
    let app = project.root.with_file_name("Town.app");
    let inside = app.join("Contents/MacOS");
    fs::create_dir_all(&inside).unwrap();
    fs::copy(project.root.join("target/debug").join(&name), inside.join(&name)).unwrap();
    fs::copy(project.root.join("answer"), app.join("Contents/answer")).unwrap();
    let mut other = Project::empty();
    other.root = project.root.with_file_name("elsewhere");
    fs::create_dir(&other.root).unwrap();
    says(&other.bad(2, &["mod", "list"]), &["there is no game here", "--program FILE"]);
    says(&other.bad(2, &["mod", "list", "--program", "nothing"]), &["is no program"]);
    let app = app.to_string_lossy();
    says(&other.good(&["mod", "new", "dim", "--program", &app]), &["next: agentengine mod pack dim --program FILE"]);
    says(&other.bad(2, &["mod", "check", "dim", "--program", &app]), &["go to the folder of the game", "`mod pack`"]);
    let mut packed = packed();
    packed["install"] = "/home/ada/town/mods".into();
    fs::write(inside.join("../answer"), packed.to_string()).unwrap();
    let program = inside.join(&name);
    let said = other.good(&["mod", "pack", "dim", "--program", &program.to_string_lossy()]);
    says(&said, &["packed dim 1.0.0 into .x/mods/dim.mod (3 KB)", "puts it into /home/ada/town/mods"]);
    let asked: Value = serde_json::from_str(&fs::read_to_string(inside.join("asked")).unwrap()).unwrap();
    for (key, path) in [("folder", "mods/dim"), ("file", ".x/mods/dim.mod")] {
        let whole = Path::new(asked[key].as_str().unwrap());
        assert!(whole.is_absolute() && whole.ends_with(path), "{asked}");
    }
}

fn packed() -> Value {
    let note = json!({"cause": "the engine does not read this format", "fix": "convert it to .ogg or .wav",
        "place": "hum.mp3"});
    json!({"format": 1, "name": "dim", "version": "1.0.0", "bytes": 2049, "files": ["mod.toml", "own.txt"],
        "notes": [note]})
}

#[test]
fn pack_makes_one_file_where_no_game_looks() {
    let project = game();
    says(&project.bad(1, &["mod", "pack", "dim"]), &["there is no mod `dim`", "`agentengine mod new dim` makes it"]);
    install(&project, "dim");
    says(&project.bad(1, &["mod", "pack", "dmi"]), &["there is no mod `dmi`", "did you mean `dim`?"]);
    answer(&project, packed());
    let said = project.good(&["mod", "pack", "dim"]);
    says(&said, &["packed dim 1.0.0 into .x/mods/dim.mod (3 KB)", "in it: mod.toml, own.txt", "and switches it on"]);
    says(&said, &["note: mods/dim/hum.mp3: the engine does not read", "fix: convert it to .ogg or .wav"]);
    assert!(read(&project, ".x/.gitignore").contains('*'));
    let said = project.good(&["mod", "pack", "dim", "--out", "../out", "--json"]);
    let said: Value = serde_json::from_str(&said).unwrap();
    assert!(Path::new(said["file"].as_str().unwrap()).ends_with("out/dim.mod"), "{said}");
    project.write(".x/mods/dim.mod", "");
    let mut many = packed();
    many["files"] = (0..23).map(|number| format!("{number}.png")).collect();
    answer(&project, many);
    says(&project.good(&["mod", "pack", "dim"]), &["packed again: dim 1.0.0", "19.png and 3 more"]);
    for place in ["mods", ".x/saves/mods"] {
        says(&project.bad(2, &["mod", "pack", "dim", "--out", place]), &["`dim` twice", "leave out `--out`"]);
    }
    let fault = json!({"cause": "unknown field `abuot`", "fix": "did you mean `about`?", "place": "mod.toml:4"});
    answer(&project, json!({"faults": [fault]}));
    let said = project.bad(1, &["mod", "pack", "dim"]);
    says(&said, &["fault: mods/dim/mod.toml:4: unknown field `abuot`", "fix: did you mean `about`?"]);
    says(&said, &["next: repair that", "agentengine mod pack dim"]);
    assert!(!said.contains("packed"), "{said}");
}

#[test]
fn check_tells_what_the_game_found_and_what_is_next() {
    let project = game();
    install(&project, "dim");
    let good = json!({"mod": "dim", "good": true, "scene": "main", "ticks": 600, "faults": [], "notes": [],
        "files": [{"file": "prefabs/fly.toml", "how": "replaces the one of the game"},
            {"file": "scenes/main.add.toml", "how": "adds to it", "new": "`plyer` (did you mean `player`?)"}]});
    answer(&project, good.clone());
    let said = project.good(&["mod", "check", "dim"]);
    says(
        &said,
        &["played with dim for 600 ticks in the scene `main`", "prefabs/fly.toml replaces the one of the game"],
    );
    says(&said, &["\n  new in it: `plyer` (did you mean `player`?)\n"]);
    says(&said, &["next: switch dim on in the game to see it, or: agentengine mod pack dim"]);
    assert_eq!(asked(&project), json!({"do": "check", "name": "dim", "ticks": 600, "scene": null}));
    project.good(&["mod", "check", "dim", "--ticks", "90", "--scene", "hall"]);
    assert_eq!(asked(&project), json!({"do": "check", "name": "dim", "ticks": 90, "scene": "hall"}));

    // The words of a mod can be anything, and are only shown.
    let mut bad = good;
    bad["good"] = false.into();
    bad["faults"] = json!([{"tick": 7, "text": "mods/dim/prefabs/fly.toml:3: \u{1b}[2Jthere is no `helth`"}]);
    answer(&project, bad.clone());
    let said = project.bad(1, &["mod", "check", "dim"]);
    says(&said, &["fault in tick 7: mods/dim/prefabs/fly.toml:3: ", "there is no `helth`", "next: repair that"]);
    assert!(!said.contains('\u{1b}'), "{said}");
    bad["faults"] = json!([]);
    bad["unsure"] = json!([{"cause": "nobody saw scenes/cave.toml", "fix": "`--scene NAME` begins there"}]);
    answer(&project, bad);
    let said = project.bad(1, &["mod", "check", "dim"]);
    says(&said, &["not known: nobody saw scenes/cave.toml", "fix: `--scene NAME`", "next: nobody knows yet whether"]);
    says(&project.bad(1, &["mod", "check", "dmi"]), &["there is no mod `dmi`", "did you mean `dim`?"]);
}

#[test]
fn list_tells_the_order_and_who_wins() {
    let project = game();
    let bad = json!({"name": "bad", "on": false, "fault": "mods/bad/mod.toml:2: unknown field `versoin`"});
    let files = json!([{"file": "prefabs/fly.toml", "how": "replaces the one of the game"}]);
    let base = json!({"name": "base", "on": true, "version": "1.0.0", "about": "A start", "files": files});
    let dim = json!({"name": "dim", "on": true, "version": "0.1.0", "about": "", "files": []});
    let note = json!({"cause": "both `base` and `dim` write `lamp/power`, `dim` wins", "fix": "change the mod order",
        "place": "fly.toml"});
    answer(&project, json!({"mods": [base, dim, bad], "notes": [note], "faults": []}));
    // `bad` is broken, and it is off.
    let said = project.good(&["mod", "list"]);
    says(&said, &["1. base 1.0.0: A start", "prefabs/fly.toml replaces the one of the game", "2. dim 0.1.0"]);
    says(
        &said,
        &["off bad", "fault: ", "versoin", "note: fly.toml: both `base` and `dim`", "fix: change the mod order"],
    );
    let mut bad = bad;
    answer(&project, json!({"mods": [bad]}));
    says(&project.good(&["mod", "list"]), &["none is on. The player switches them on"]);
    bad["on"] = true.into();
    answer(&project, json!({"mods": [bad]}));
    says(
        &project.bad(1, &["mod", "list"]),
        &["1. bad", "versoin", "the game starts without any mod until", "next: repair that or switch"],
    );
    // Only its code is broken, and the game starts with its files.
    bad["fault"] = "mods/bad/mod.wasm: No such file".into();
    bad["code"] = "does not run until that is repaired".into();
    let mut code = json!({"name": "dim", "on": true, "code": "waits until the player allows it"});
    answer(&project, json!({"mods": [bad, code], "faults": []}));
    let said = project.bad(1, &["mod", "list"]);
    says(&said, &["1. bad", "its code does not run until", "2. dim", "its code waits until", "next: repair that"]);
    assert!(!said.contains("without any mod"), "{said}");
    code["code"] = "\u{1b}[2Jruns".into();
    answer(&project, json!({"mods": [code]}));
    assert!(!project.good(&["mod", "list"]).contains('\u{1b}'));
    answer(&project, json!({"mods": []}));
    says(&project.good(&["mod", "list"]), &["there are no mods here", "`agentengine mod new NAME` begins one"]);
}

#[test]
fn a_program_that_is_no_game_is_told_and_not_waited_for() {
    let project = game();
    project.good(&["mod", "new", "dim"]);
    let program = project.root.join("target/debug").join(format!("town{}", std::env::consts::EXE_SUFFIX));
    let call = ["mod", "list", "--program", &*program.to_string_lossy(), "--timeout", "2"];
    for answer in ["flood", "child", "{\"a\": 1}"] {
        fs::write(program.with_file_name("answer"), answer).unwrap();
        says(&project.bad(1, &call), &["is no game of this engine"]);
    }
}

const GUIDE: &str = include_str!("../../../../docs/Mods.md");

/// Of the guide, from this line to the one before `end`, without the lines that its reader does not see.
fn of_the_guide(begin: &str, end: &str) -> String {
    let at = GUIDE.find(begin).unwrap_or_else(|| panic!("the guide has no {begin:?}"));
    let lines = GUIDE[at..][..GUIDE[at..].find(end).unwrap()].lines();
    lines.filter(|line| *line != "#" && !line.starts_with("# ")).map(|line| format!("{line}\n")).collect()
}

/// What a player sees, for a run without a window, and a choice as the page of the guide keeps it. It also breaks when a
/// test wants that.
const SEEN: &str = r##"
pub fn seen(world: &World) {
    let shape = |one| world.get::<Shape2>(one).unwrap();
    let (player, coin) = (world.first::<Player>().unwrap().0, world.first::<Coin>().unwrap().0);
    eprintln!("seen {} {:?}", shape(player).fill == Color::html("#ff3fa4"), shape(coin).form);
    static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let tick = TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    assert!(tick < 90 || std::env::var_os("HOP_BREAKS").is_none(), "the coin has sunk");
}

pub fn choose() -> bool {
    use agentengine_game::mods::{Choice, Selection};
    let args: Vec<_> = std::env::args().collect();
    let [_, word, home] = &args[..] else { return false };
    let choice = Selection { active: vec![Choice::files("glow")] };
    word == "--choose" && choice.save(home.as_ref(), State::NAME).is_ok()
}
"##;

fn is_told(words: &str) {
    assert!(GUIDE.contains(words), "the guide has no {words}");
}

/// A command that stands in the guide, without a time, as the guide has it. A build takes longer than one call waits,
/// and `wait` brings the answer.
fn call(words: &str) -> Vec<&str> {
    is_told(&format!("agentengine {words}"));
    words.split(' ').collect()
}

/// For as long as somebody builds a `hop`. All of them build in one folder, where cargo takes two for the same.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `hop` of the guide after its steps 1 and 2: it takes mods, and has a page for them. `home` is the folder of its player.
fn hop(place: &Project, home: &Path) -> Project {
    let engine = real(Path::new(CRATES).join("..")).to_string_lossy().into_owned();
    let words = of_the_guide("agentengine new hop", "\n");
    let words = words.split_whitespace().skip(1).chain(["--engine", &engine]);
    place.good(&words.collect::<Vec<_>>());
    let mut game = Project::empty();
    game.root = place.root.join("hop");
    game.builds = "new-games";
    game.lock();
    game.more = vec![("HOP_PROFILE", home.to_string_lossy().into_owned())];
    is_told("`agentengine wait`");
    game.edit(
        "Cargo.toml",
        "default-features = false, features = [",
        "default-features = false, features = [\"mods\", ",
    );
    says(&game.bad(1, &["mod", "new", "glow"]), &["settings.mods.files = true", "docs/Mods.md"]);
    let title = "        settings.title = ";
    game.edit(STATE, title, &format!("{}{title}", of_the_guide("settings.mods.files = true;", "```")));
    put(&game, "Mods(Vec<String>),", "}\n\n/// Whom the player moves.");
    put(&game, "Command::Mods(names) => step.choose_mods(names),", "                Command::Quit => step.quit(),");
    put(&game, "mods(ui, send);", "                if ui.button(\"Begin again\")");
    game.edit(STATE, TESTS, &format!("{}\n{TESTS}", of_the_guide("/// A switch for each mod.", "```")));
    game
}

const STATE: &str = "src/state.rs";
const TESTS: &str = "#[cfg(test)]\nmod tests {";

/// Write a line that stands in a table of the guide before another one.
fn put(game: &Project, line: &str, before: &str) {
    is_told(&format!("| `{line}` |"));
    game.edit(STATE, before, &format!("{line}\n{before}"));
}

/// The game as players get it: what they are given, the program in that, and the folder of its files.
fn exported(game: &Project) -> (PathBuf, PathBuf, PathBuf) {
    is_told("cargo run -- --export dist");
    let mut export = Command::new("cargo");
    crate::folders::build_in(&mut export, game.builds);
    let out = export.args(["run", "--offline", "--", "--export", "dist"]).current_dir(&game.root).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let dist = game.root.join("dist");
    let files = fs::read_dir(&dist).unwrap().flatten().map(|one| one.path());
    let app = files.into_iter().find(|one| one.extension() == Some("app".as_ref()));
    assert_eq!(app.is_some(), cfg!(target_os = "macos"));
    // An application for the Mac has its files in a folder of its own.
    match app {
        Some(app) => {
            let inside = app.join("Contents");
            let program = fs::read_dir(inside.join("MacOS")).unwrap().flatten().next().unwrap().path();
            (app, program, inside.join("Resources"))
        }
        None => {
            let program = dist.join(format!("hop{}", std::env::consts::EXE_SUFFIX));
            (program.clone(), program, dist)
        }
    }
}

/// What the game for players has said last with `seen`.
fn last_seen(program: &Path, home: &Path, args: &[&str]) -> String {
    let mut run = Command::new(program);
    let out = run.args(args).env("HOP_PROFILE", home).current_dir(home.parent().unwrap()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{said}");
    said.lines().rfind(|line| line.starts_with("seen ")).unwrap_or_default().to_owned()
}

const PLAY: &[&str] = &["--headless", "--no-gpu", "--ticks", "120"];

/// From nothing to a player who sees the mod, with the words of the guide and no step beside its commands.
#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn a_mod_goes_all_the_way_to_a_player() {
    let _alone = alone();
    // Near the engine, or the game would take it from the network.
    let place = Project::empty_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    let home = place.root.join("home");
    let game = hop(&place, &home);
    let good = |words: &'static str| game.good(&call(words));
    game.edit(STATE, TESTS, &format!("{SEEN}\n{TESTS}"));
    game.edit(STATE, "        self.fall(step);", "        seen(&self.world);\n        self.fall(step);");
    game.edit("src/main.rs", "fn main() {", "fn main() {\n    if state::choose() {\n        return;\n    }");

    // The mod.
    says(&good("mod new glow"), &["made mods/glow: mod.toml, scenes/main.add.toml", "gives `player`"]);
    is_told("`mods/glow/prefabs/coin.add.toml`");
    fs::create_dir(game.root.join("mods/glow/prefabs")).unwrap();
    game.write("mods/glow/prefabs/coin.add.toml", &of_the_guide("shape2.form.circle.radius", "```"));
    let scene = "mods/glow/scenes/main.add.toml";
    game.write(scene, &format!("{}\n{}", read(&game, scene), of_the_guide("[entities.moon]", "```")));
    let said = good("mod check glow");
    says(&said, &["played with glow for 600 ticks in the scene `main`", "prefabs/coin.add.toml adds to the one of"]);
    says(
        &said,
        &["scenes/main.add.toml adds to the one of the game\n  new in it: `moon`\n", "agentengine mod pack glow"],
    );
    let script = "send menu true; step 1; act menu/glow click; step 1; ui";
    let page = game.good(&["run", script]);
    says(&page, &["toggle \"glow\" = true"]);
    assert!(!page.contains("problem: "), "{page}");
    // As the guide does it without a window.
    let runs = of_the_guide("agentengine run --player", "```");
    let runs: Vec<_> = runs.lines().map(|line| line.split_once(" \"").unwrap()).collect();
    let run = |(words, script): (&str, &str)| {
        let words = words.split(' ').skip(1).chain([script.trim_end_matches('"')]);
        game.good(&words.collect::<Vec<_>>())
    };
    run(runs[0]);
    let said = run(runs[1]);
    assert!(!said.contains("without mods"), "{said}");
    says(&said, &[".png"]);
    // One that `run` replaces was no failure. One that somebody ends by force in its first second is, once.
    let without = "the game runs without mods: the last start with the mods `glow` did not last a second";
    for (is_without, is_killed) in [(false, false), (false, true), (true, false), (false, false)] {
        let said = run((runs[1].0, "step 1"));
        assert_eq!(said.contains(without), is_without, "{said}");
        let process = said.split_once("; process ").unwrap().1.split(';').next().unwrap();
        let end = if cfg!(windows) { ["taskkill", "/F", "/PID"] } else { ["kill", "-s", "KILL"] };
        assert!(!is_killed || Command::new(end[0]).args(&end[1..]).arg(process).status().unwrap().success());
    }
    let said = good("mod pack glow");
    let install = home.join("mods");
    says(&said, &["packed glow 0.1.0 into .x/mods/glow.mod", "puts it into", &install.to_string_lossy()]);
    let pack = fs::read(game.root.join(".x/mods/glow.mod")).unwrap();
    says(&good("mod list"), &["1. glow 0.1.0", "new in it: `moon`"]);

    let (given, program, beside) = exported(&game);

    // Whoever has only that makes the same file.
    let mut other = Project::empty();
    other.more = game.more.clone();
    let given = given.to_string_lossy();
    copy(&game.root.join("mods"), &other.root.join("mods"));
    says(
        &other.good(&["mod", "pack", "glow", "--program", &given]),
        &["packed glow 0.1.0", &install.to_string_lossy()],
    );
    assert!(fs::read(other.root.join(".x/mods/glow.mod")).unwrap() == pack, "both programs make the same file");

    // The player.
    let run = |args: &[&str]| last_seen(&program, &home, args);
    let play = || run(PLAY);
    let (plain, glowing) = ("seen false Circle { radius: 0.28 }", "seen true Circle { radius: 0.5 }");
    fs::create_dir_all(&install).unwrap();
    fs::copy(game.root.join(".x/mods/glow.mod"), install.join("glow.mod")).unwrap();
    assert_eq!(play(), plain, "nobody has switched it on");
    run(&["--choose", &home.to_string_lossy()]);
    assert_eq!(play(), glowing);
    says(&other.good(&["mod", "list", "--program", &given]), &["1. glow 0.1.0", "prefabs/coin.add.toml adds to"]);
    // It breaks there, and the author sees the same with what it leaves, which tells nobody who the player is.
    let broke = Command::new(&program).args(PLAY).env("HOP_PROFILE", &home).env("HOP_BREAKS", "1").output().unwrap();
    assert_eq!(broke.status.code(), Some(1));
    let crash = |ending: &str| {
        let mut files = fs::read_dir(home.join("crash")).unwrap().map(|file| file.unwrap().path());
        files.find(|file| file.extension() == Some(ending.as_ref())).unwrap()
    };
    let report = fs::read_to_string(crash("txt")).unwrap();
    says(&report, &["hop 0.1.0, made with Agent Engine", "the coin has sunk (in tick 90)", "glow"]);
    assert!(!report.contains(&*place.root.to_string_lossy()), "{report}");
    assert!(!beside.join(".x").exists());
    let mut again = Command::new("cargo");
    crate::folders::build_in(&mut again, game.builds);
    again.args(["run", "--offline", "--", "--replay"]).arg(crash("replay")).current_dir(&game.root);
    let again = again.env("HOP_BREAKS", "1").output().unwrap();
    assert_eq!(again.status.code(), Some(1));
    says(&String::from_utf8_lossy(&again.stdout), &["the coin has sunk", "\"ticks\":90"]);

    // A loose folder is no mod for a player, wherever it lies.
    fs::remove_file(install.join("glow.mod")).unwrap();
    for place in [&beside.join("mods"), &install] {
        copy(&game.root.join("mods"), place);
    }
    assert_eq!(play(), plain);
    says(&other.bad(1, &["mod", "list", "--program", &given]), &["1. glow", "put its pack `glow.mod` into `mods`"]);
}
