//! The code of a mod: the crate that `new` begins, what `api` writes, and what `check`, `test` and `pack` build and run.
use super::{
    PLAY, STATE, TESTS, alone, answer, asked, call, exported, game, hop, is_told, last_seen, of_the_guide, put, read,
};
use crate::helper::{CRATES, Project, copy, real, says, slashes};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;

/// What a game says of itself. A test of the engine compares that file with a real one.
const TOWN: &str = include_str!("../../../../game/src/mods/api/town.json");

/// The game `town`, whose engine has the crates for mods.
fn town() -> Project {
    let project = game();
    let engine = project.root.with_file_name("engine");
    for name in ["mod-guest", "mod-derive"] {
        copy(&Path::new(CRATES).join(name), &engine.join("crates").join(name));
    }
    fs::copy(Path::new(CRATES).join("../Cargo.toml"), engine.join("Cargo.toml")).unwrap();
    // Now it is a part of that workspace.
    let package = engine.join("crates/game/Cargo.toml");
    fs::write(&package, fs::read_to_string(&package).unwrap().replace("[workspace]\n", "")).unwrap();
    answer(&project, serde_json::from_str(TOWN).unwrap());
    project
}

fn changed(project: &Project, change: impl Fn(&mut Value)) {
    let mut town = serde_json::from_str(TOWN).unwrap();
    change(&mut town);
    answer(project, town);
}

/// Cargo in the folder of a mod, with the versions that are on this computer already.
#[track_caller]
fn cargo(project: &Project, args: &[&str]) -> String {
    let folder = project.root.join("mods/dim");
    fs::copy(Path::new(CRATES).join("../Cargo.lock"), folder.join("Cargo.lock")).unwrap();
    let mut command = Command::new(env!("CARGO"));
    command.args(args).current_dir(&folder).env("CARGO_NET_OFFLINE", "true");
    // Not among the builds of the games, which others wait for.
    crate::folders::build_in(&mut command, "mods");
    command.env("CARGO_TARGET_DIR", folder.join("target"));
    let out = command.output().unwrap();
    let text = [out.stdout, out.stderr].map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).concat();
    let advice = "the code of mods needs `rustup target add wasm32-unknown-unknown`";
    assert!(out.status.success(), "{args:?}: {advice}\n{text}");
    text
}

#[test]
fn a_new_mod_with_code_builds_and_passes_its_test() {
    let project = town();
    let said = project.good(&["mod", "new", "dim", "--code"]);
    says(&said, &["made mods/dim: mod.toml, Cargo.toml, .gitignore, src/lib.rs, src/api.rs"]);
    says(&said, &["the engine in ../../../engine", "next: agentengine mod test dim"]);
    assert_eq!(asked(&project), json!({"do": "api", "engine": false}));
    says(&read(&project, "mods/dim/mod.toml"), &["name = \"dim\"", "game = \"town\"", "needs = \"1.5.0\"", "\"tell\""]);

    // The test below calls the others.
    let api = read(&project, "mods/dim/src/api.rs");
    says(&api, &["/// How bright it is.", "A number from 0 to 5.", "At the start `hall` has it."]);
    says(&api, &["reads = [\"world/*/lamp/power\"]", "write:world/h*/lamp/power", "One of `calm`, `angry`"]);
    says(&api, &["pub fn set_hero_bag_count(act: &mut Acts, key: &str, value: u64)", "/// Take health from the hero."]);
    says(
        &api,
        &["pub fn send_leave(act: &mut Acts)", "/// An object with `price`.", "pub const TRADE: &str = \"trade\";"],
    );
    says(
        &api,
        &["/// It can hang one thing on another", "pub fn set_parent(act: &mut Acts, entity: &str, value: &str)"],
    );
    says(&api, &["`reads = [\"#bodies\"]`", "pub fn bodies(game: &Game) -> Option<u64>"]);
    // Another computer has other folders.
    let own = [project.root.parent().unwrap().to_owned(), real(CRATES), real(CRATES).parent().unwrap().to_owned()];
    for file in ["mod.toml", "Cargo.toml", ".gitignore", "src/lib.rs", "src/api.rs"] {
        let text = read(&project, &format!("mods/dim/{file}")).replace('\\', "/");
        for folder in &own {
            assert!(!text.contains(&*folder.to_string_lossy().replace('\\', "/")), "{file} has {}", folder.display());
        }
    }

    // What somebody writes with it, beside the test that is there.
    let with = "#[test]\n    fn it_dims_the_hall() {\n        \
        let mut test = Try::new(State::default()).set(\"world/hall/lamp\", json!({\"power\": 2.0, \"mood\": \"calm\"}));\n        \
        test.tick();\n        let mut act = Acts::default();\n        api::set_lamp_power(&mut act, \"hall\", 0.5);\n        \
        api::send_hit(&mut act, 1.);\n        api::spawn_firefly(&mut act, \"fly\", [0., 1., 0.]);\n        \
        assert_eq!(act.all().len(), 3);\n        assert_eq!(act.spawned(), [\"fly\"]);\n    }\n\n    #[test]\n";
    project.edit("mods/dim/src/lib.rs", "#[test]\n", with);
    project.edit("mods/dim/src/lib.rs", "_game: &Game", "game: &Game");
    project.edit("mods/dim/src/lib.rs", "self.ticks += 1;", "self.ticks += 1;\n        \
        if let Some(power) = api::lamp_power(game, \"hall\") {\n            assert_eq!((power, api::lamp_mood(game, \"hall\")), (2., Some(\"calm\")));\n        }");
    says(&cargo(&project, &["test"]), &["2 passed"]);
    let built = cargo(&project, &["build", "--release", "--target", "wasm32-unknown-unknown"]);
    assert!(!built.contains("warning"), "{built}");
    let wasm = fs::read(project.root.join("mods/dim/target/wasm32-unknown-unknown/release/mod_dim.wasm")).unwrap();
    assert!(wasm.starts_with(b"\0asm") && wasm.len() < 400_000, "{}", wasm.len());

    // Names that `api.rs` uses itself, values that can be missing, and texts that try to leave their place.
    let maybe = |schema: Value| json!({"anyOf": [schema, {"type": "null"}]});
    let evil = "x\"*/\n#[test] fn evil() { panic!(\"evil\") } //";
    let number = json!({"type": "number", "description": evil});
    changed(&project, |town| {
        for (path, schema) in [
            ("vec3", number.clone()),
            ("numbers", json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2})),
            ("json", maybe(number.clone())),
            ("luck/*/type", maybe(json!({"type": "string"}))),
            ("Value", json!({})),
            (evil, number.clone()),
        ] {
            town["paths"][path] = json!({"schema": schema, "read": [path], "write": [path], "seen": [evil]});
        }
        town["prefabs"][evil] = json!({"right": evil});
        town["game"] = evil.into();
    });
    project.good(&["mod", "api", "dim"]);
    says(&cargo(&project, &["test"]), &["2 passed"]);
}

#[test]
fn api_follows_what_a_mod_asks_for_and_tells_a_wrong_name() {
    let project = town();
    let said = project.good(&["mod", "api"]);
    says(&said, &["town 1.5.0 takes files and code of mods", "read       world/*/lamp/power: a number from 0 to 5"]);
    // It may not write that of every entity.
    says(&said, &["write      world/h*/lamp/power: a number from 0 to 5", "send       hit: a number"]);
    says(
        &said,
        &["write      world/*/parent: a text.", "It can hang one thing on another, which moves and removes it"],
    );
    says(
        &said,
        &["with that. Only a right that names it is enough. It can bring bodies into play, and they have a limit."],
    );
    says(
        &said,
        &["read       #bodies: a whole number from 0 to 96", "does       write:world/*/freeze/**: no mod writes"],
    );
    says(&said, &["spawn      firefly", "answer     damage: a number", "does       tell: `act.tell"]);
    assert_eq!(asked(&project), json!({"do": "api"}));
    let told: Value = serde_json::from_str(&project.good(&["mod", "api", "--json"])).unwrap();
    assert_eq!(told, serde_json::from_str::<Value>(TOWN).unwrap());

    says(&project.bad(1, &["mod", "api", "dim"]), &["there is no mod `dim`"]);
    says(&project.bad(2, &["mod", "api", "../dim"]), &["invalid mod name"]);
    let manifest = "name = \"dim\"\n[code]\nfile = \"dim.wasm\"\nreads = [\"hero/helth\"]\n";
    fs::create_dir_all(project.root.join("mods/dim")).unwrap();
    project.write("mods/dim/mod.toml", manifest);
    changed(&project, |town| {
        town["faults"] = json!([
            {"cause": "there is no `helth`", "fix": "did you mean `health`?", "place": "mod.toml"},
            {"cause": "there is no `hti`", "fix": "did you mean `hit`?", "place": "mod.toml:4"}]);
    });
    let said = project.bad(1, &["mod", "api", "dim"]);
    says(&said, &["fault: mods/dim/mod.toml: there is no `helth`", "fix: did you mean `health`?"]);
    says(&said, &["fault: mods/dim/mod.toml:4: there is no `hti`", "next: repair that"]);
    // The game reads the whole text, and nothing is written before it is right.
    assert_eq!(asked(&project)["mod"], json!({"name": "dim", "text": manifest, "files": []}));
    assert!(!project.root.join("mods/dim/src").exists());
    changed(&project, |_| {});
    fs::create_dir_all(project.root.join("mods/dim/prefabs/night")).unwrap();
    project.write("mods/dim/prefabs/night/owl.toml", "transform = {}");
    says(&project.good(&["mod", "api", "dim"]), &["wrote mods/dim/src/api.rs"]);
    assert_eq!(asked(&project)["mod"]["files"], json!(["prefabs/night/owl.toml"]));
    says(&read(&project, "mods/dim/src/api.rs"), &["pub fn hero_health("]);
    assert!(!project.root.join("mods/dim/src/.api.rs.part").exists());
    // Somebody else has written this one.
    project.write("mods/dim/src/api.rs", "// By hand.\n");
    says(&project.bad(1, &["mod", "api", "dim"]), &["mods/dim/src/api.rs", "another name"]);
    assert_eq!(read(&project, "mods/dim/src/api.rs"), "// By hand.\n");
}

#[test]
fn a_mod_begins_with_what_its_game_allows() {
    let project = town();
    project.write("answer", "this game runs no code of mods (fix: write `settings.mods.code = true;`)");
    says(&project.bad(1, &["mod", "new", "dim", "--code"]), &["runs no code of mods", "settings.mods.code"]);
    assert!(!project.root.join("mods").exists());
    changed(&project, |town| town["does"] = json!([]));
    project.good(&["mod", "new", "2-quiet", "--code"]);
    says(&read(&project, "mods/2-quiet/Cargo.toml"), &["name = \"mod-2-quiet\""]);
    says(&read(&project, "mods/2-quiet/mod.toml"), &["does = []"]);
    let code = read(&project, "mods/2-quiet/src/lib.rs");
    assert!(!code.contains("tell") && !code.contains("{{"), "{code}");
}

#[test]
fn a_mod_has_no_path_of_this_computer() {
    let project = town();
    let engine = project.root.with_file_name("engine").to_string_lossy().replace('\\', "/");
    project.edit("Cargo.toml", "../engine", &engine);
    project.good(&["mod", "new", "far", "--code"]);
    let package = read(&project, "mods/far/Cargo.toml");
    says(&package, &["path = \"../../../engine/crates/mod-guest\""]);
    let shared = real(project.root.parent().unwrap());
    for name in shared.iter().map(|name| name.to_string_lossy()) {
        assert!(!package.contains(&format!("/{name}/")), "`{name}` is in {package}");
    }
    // Whoever has only the program has no folder of an engine.
    let program = project.root.join("target/debug").join(format!("town{}", std::env::consts::EXE_SUFFIX));
    fs::copy(project.root.join("answer"), program.with_file_name("answer")).unwrap();
    project.good(&["mod", "new", "near", "--code", "--program", &program.to_string_lossy()]);
    let package = read(&project, "mods/near/Cargo.toml");
    says(&package, &["agentengine-mod = { git = \"https://", "rev = "]);
    assert!(!package.contains("path"), "{package}");
}

const PACKED: &str = r#"{"format": 1, "name": "dim", "version": "1.0.0", "digest": "ab", "bytes": 2049,
    "files": ["mod.toml", "dim.wasm", "own.txt"], "notes": []}"#;
const GOOD: &str = r#"{"format": 1, "mod": "dim", "good": true, "scene": "main", "ticks": 600, "faults": [], "notes": [],
    "unsure": [], "files": [], "acts": {"write": 600}, "answers": 3, "called": 600, "memory": 65536,
    "fuel": {"mean": 26, "most": 58, "tick": 3, "alone": 8000000, "of_many": 500000}, "log": ["tick 60: hello"],
    "kept": {"same": true, "saved": 307}, "unused": [{"in": "answers", "right": "price"}]}"#;

/// A game that can be played, with the mod `dim`, which needs `base`. The files `check` and `pack` are its answers.
/// `dim` has a crate that needs no other, so it is built in a moment.
fn played() -> Project {
    let project = Project::new();
    let answers = r#""--with-mods" => std::fs::write("on", value()?)?,
            "--mod" => {
                let asked = value()?;
                let file = if asked.contains("\"do\":\"check\"") { "check" } else { "pack" };
                std::fs::write("asked", asked)?;
                println!("{}", std::fs::read_to_string(file)?.replace('\n', ""));
                return Ok(ExitCode::SUCCESS);
            }
            "--window" =>"#;
    project.edit("src/main.rs", "\"--window\" =>", answers);
    // With this file there it is as after a panic: nothing is recorded any more.
    let stopped = "std::fs::metadata(\"stopped\").err().and_then(|_| self.driver.finish()).map";
    project.edit("src/main.rs", "self.driver.finish().map", stopped);
    project.write("check", GOOD);
    project.write("pack", PACKED);
    for folder in ["mods/dim/src", "mods/base"] {
        fs::create_dir_all(project.root.join(folder)).unwrap();
    }
    project.write("mods/base/mod.toml", "name = \"base\"\n");
    project.write("mods/dim/mod.toml", "name = \"dim\"\nafter = [\"base\"]\n[code]\nfile = \"dim.wasm\"\n");
    let package =
        "[package]\nname = \"mod-dim\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[lib]\ncrate-type = [\"cdylib\"]\n";
    project.write("mods/dim/Cargo.toml", &format!("{package}[workspace]\n"));
    let code = "#[unsafe(no_mangle)]\npub extern \"C\" fn power() -> i32 {\n    2\n}\n\n\
        #[test]\nfn it_is_even() {\n    assert_eq!(power() % 2, 0);\n}\n";
    project.write("mods/dim/src/lib.rs", code);
    project
}

#[test]
fn check_tells_what_the_code_did_and_plays_a_script_with_it() {
    let project = played();
    let said = project.good(&["mod", "check", "dim"]);
    says(&said, &["played with dim for 600 ticks", "its code ran in 600 ticks: write 600, changed answers 3"]);
    says(&said, &["fuel: 26 a tick, at most 58 in tick 3", "Memory: 64 KB", "saved after tick 307 and loaded"]);
    says(&said, &["not used of `answers`: price, the game never asked that", "log: tick 60: hello"]);
    assert!(!said.contains("only told"), "{said}");
    // Without a script the game is only asked, and no other starts.
    assert!(!project.root.join("on").exists());
    assert_eq!(asked(&project), json!({"do": "check", "name": "dim", "ticks": 600, "scene": null}));

    // That is good, and whoever reads it knows how little it is.
    let only = "its code only told something, and changed nothing in the game";
    let told = GOOD.replace("\"write\": 600", "\"tell\": 1");
    project.write("check", &told);
    assert!(!project.good(&["mod", "check", "dim"]).contains(only), "it has changed answers");
    project.write("check", &told.replace("\"answers\": 3", "\"answers\": 0"));
    says(&project.good(&["mod", "check", "dim"]), &["tell 1, changed answers 0", only]);
    project.write("check", GOOD);

    // What it needs comes before it.
    project.good(&["mod", "check", "dim", "send jump; step 50", "--ticks", "900"]);
    assert_eq!((read(&project, "on"), &asked(&project)["ticks"]), ("base,dim".into(), &900.into()));
    let replay = project.root.join(".x/mods/dim.replay");
    assert_eq!(real(asked(&project)["play"].as_str().unwrap()), real(&replay));
    // A recording is played as it is.
    fs::rename(&replay, project.root.join("own.replay")).unwrap();
    project.good(&["mod", "check", "dim", "own.replay"]);
    assert!(asked(&project)["play"].as_str().unwrap().ends_with("own.replay") && !replay.exists());
    let usage = project.bad(2, &["mod", "check", "dim", "own.replay", "--scene", "main"]);
    says(&usage, &["a recording brings its own start", "leave out `--scene`"]);
    says(&project.bad(2, &["mod", "check", "base", "step 5"]), &["`base` has none", "leave it out"]);

    // Nobody could play this again.
    let edited = project.bad(1, &["mod", "check", "dim", "step 5; set clicks 3; step 5"]);
    says(&edited, &["`set clicks at tick 5`", "no command"]);
    // What was played until it failed is looked at.
    let said = project.bad(1, &["mod", "check", "dim", "step 5; expect clicks == 3; step 5"]);
    says(&said, &["only what was played until then", "its code ran in", "the script did not come to its end"]);
    // Why the game has stopped counts, and not that its recording has ended with it.
    project.write("stopped", "");
    let said = project.bad(1, &["mod", "check", "dim", "step 5; expect clicks == 3; step 5"]);
    assert!(said.contains("expect clicks == 3") && !said.contains("nothing is recorded"), "{said}");
}

/// A pack is from somebody else, and nobody has said yes to its code.
#[test]
fn a_script_runs_no_code_that_is_not_in_a_folder_here() {
    let project = played();
    let refused = || {
        let said = project.bad(1, &["mod", "check", "dim", "step 5"]);
        says(&said, &["`dim` needs the mod `base`, which is no folder in mods", "Leave out the script"]);
        assert!(!project.root.join("on").exists() && !project.root.join("asked").exists(), "a game has started");
    };
    fs::remove_dir_all(project.root.join("mods/base")).unwrap();
    refused();
    project.write("mods/base.mod", "AMOD2");
    refused();
    // Without a script the game itself decides that, and says so.
    project.good(&["mod", "check", "dim"]);
    fs::remove_file(project.root.join("mods/base.mod")).unwrap();
    fs::remove_file(project.root.join("asked")).unwrap();
    project.edit("mods/dim/mod.toml", "\"base\"", "\"../base\"");
    let said = project.bad(1, &["mod", "check", "dim", "step 5"]);
    says(&said, &["needs the mod `../base`, which is no folder"]);
}

#[test]
fn test_builds_a_mod_and_passes_its_tests_before_the_game_is_played() {
    let project = played();
    let module = || fs::read(project.root.join("mods/dim/dim.wasm")).unwrap();
    says(&project.good(&["mod", "test", "dim"]), &["1 test passed in mods/dim", "played with dim for"]);
    assert_eq!((&asked(&project)["do"], &asked(&project)["ticks"]), (&"check".into(), &200.into()));
    let first = module();
    assert!(first.starts_with(b"\0asm") && !project.root.join("mods/dim/.dim.wasm.part").exists());
    // Nobody has to build by hand after an edit.
    project.edit("mods/dim/src/lib.rs", "    2\n", "    4\n");
    project.good(&["mod", "check", "dim"]);
    let second = module();
    assert_ne!(first, second);

    fs::remove_file(project.root.join("asked")).unwrap();
    project.edit("mods/dim/src/lib.rs", "    4\n", "    5\n");
    let said = project.bad(1, &["mod", "test", "dim"]);
    says(&said, &["FAILED it_is_even", "1 test of mods/dim failed"]);
    project.edit("mods/dim/src/lib.rs", "    5\n", "    five\n");
    for what in ["test", "check", "pack"] {
        says(&project.bad(5, &["mod", what, "dim"]), &["mods/dim: ", "src/lib.rs:3", "`five`"]);
    }
    project.bad(5, &["mod", "pack", "dim", "--out", "far"]);
    assert!(!project.root.join("far").exists(), "nothing is made for a mod that does not build");
    assert_eq!(module(), second);
    assert!(!project.root.join("asked").exists(), "the game is not asked before the code is good");
    let program = project.bad(2, &["mod", "test", "dim", "--program", "ball"]);
    says(&program, &["`mod test` plays the game", "leave out `--program`"]);
    says(&project.bad(2, &["mod", "test", "base"]), &["`base` has no crate", "agentengine mod check base"]);
    project.edit("mods/dim/Cargo.toml", "cdylib", "rlib");
    project.edit("mods/dim/src/lib.rs", "    five\n", "    2\n");
    says(&project.bad(1, &["mod", "check", "dim"]), &["its crate makes no module", "crate-type = [\"cdylib\"]"]);
}

#[test]
fn pack_builds_the_code_and_writes_it_nowhere_else() {
    let project = played();
    let said = project.good(&["mod", "pack", "dim"]);
    says(&said, &["packed dim 1.0.0 into .x/mods/dim.mod", "in it: mod.toml, dim.wasm", "has said yes to it"]);
    assert!(project.root.join("mods/dim/dim.wasm").exists());
    assert!(!project.good(&["mod", "pack", "base"]).contains("said yes"));
    // The game refuses such a name, and until then nothing is written there.
    for file in ["../evil.wasm", "/evil.wasm", "..\\\\evil.wasm", "src/lib.rs"] {
        project.write("mods/dim/mod.toml", &format!("name = \"dim\"\n[code]\nfile = \"{file}\"\n"));
        project.good(&["mod", "pack", "dim"]);
        assert!(!project.root.join("mods/evil.wasm").exists(), "{file}");
    }
    says(&read(&project, "mods/dim/src/lib.rs"), &["fn power"]);
}

/// Whoever builds has this home, and the Rust that is there.
fn at_home(project: &mut Project, home: &Path) {
    let place = |name: &str, folder: &str| {
        let given = std::env::var_os(name).map(|folder| folder.to_string_lossy().into_owned());
        given.unwrap_or_else(|| std::env::home_dir().unwrap().join(folder).to_string_lossy().into_owned())
    };
    let home = home.to_string_lossy();
    project.more = ["HOME", "USERPROFILE"].map(|name| (name, home.clone().into_owned())).into();
    let rust = [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")];
    project.more.extend(rust.map(|(name, folder)| (name, place(name, folder))));
}

/// The panic of a crate that lies outside of the mod has its whole path.
fn that_panics(folder: &Path, name: &str) {
    fs::create_dir_all(folder.join("src")).unwrap();
    let package = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    fs::write(folder.join("Cargo.toml"), package).unwrap();
    let code = "#[inline(never)]\npub fn half(of: i32) -> i32 {\n    assert!(of > 1);\n    of / 2\n}\n";
    fs::write(folder.join("src/lib.rs"), code).unwrap();
}

#[test]
fn a_pack_does_not_name_who_has_made_it() {
    let mut project = played();
    let home = project.root.parent().unwrap().to_owned();
    at_home(&mut project, &home);
    let home = slashes(&home.to_string_lossy());
    that_panics(&project.root.with_file_name("near"), "near");
    let needs = "[dependencies]\nnear = { path = \"../../../near\" }\n[workspace]";
    project.edit("mods/dim/Cargo.toml", "[workspace]", needs);
    let own = "    2\n}\n#[unsafe(no_mangle)]\npub extern \"C\" fn half(of: i32) -> i32 {\n    near::half(of)\n}\n";
    project.edit("mods/dim/src/lib.rs", "    2\n}\n", own);
    let file = project.root.join("mods/dim/dim.wasm");
    let module = || slashes(&String::from_utf8_lossy(&fs::read(&file).unwrap()));
    project.good(&["mod", "pack", "dim"]);
    assert!(module().contains("~/near") && !module().contains(&home));

    // Cargo takes flags from one place only.
    fs::remove_file(project.root.join("asked")).unwrap();
    project.more.push(("RUSTFLAGS", "--cfg own".into()));
    let said = project.bad(1, &["mod", "pack", "dim"]);
    says(&said, &["mods/dim/dim.wasm: the module names your home folder", "without RUSTFLAGS"]);
    assert!(module().contains(&home) && !project.root.join("asked").exists());
}

#[test]
fn a_pack_names_neither_the_folder_of_its_game_nor_that_of_the_engine() {
    let mut project = played();
    let top = project.root.parent().unwrap().to_owned();
    fs::create_dir(top.join("home")).unwrap();
    at_home(&mut project, &top.join("home"));
    that_panics(&top.join("own/crates/mod-guest"), "agentengine-mod");
    that_panics(&project.root.join("part"), "part");
    let needs = "[dependencies]\nagentengine-mod = { path = \"../../../own/crates/mod-guest\" }\n\
        part = { path = \"../../part\" }\n[workspace]";
    project.edit("mods/dim/Cargo.toml", "[workspace]", needs);
    let own = "    2\n}\n#[unsafe(no_mangle)]\npub extern \"C\" fn half(of: i32) -> i32 {\n    \
        agentengine_mod::half(part::half(of))\n}\n";
    project.edit("mods/dim/src/lib.rs", "    2\n}\n", own);
    project.good(&["mod", "pack", "dim"]);
    let module = fs::read(project.root.join("mods/dim/dim.wasm")).unwrap();
    let module = String::from_utf8_lossy(&module).replace('\\', "/");
    says(&module, &["engine/crates/mod-guest/src/lib.rs", "game/part/src/lib.rs"]);
    assert!(!module.contains(&*top.to_string_lossy().replace('\\', "/")));

    project.more.push(("RUSTFLAGS", "--cfg own".into()));
    says(&project.bad(1, &["mod", "pack", "dim"]), &["the module names the folder of the game", "without RUSTFLAGS"]);
    project.edit("mods/dim/src/lib.rs", "part::half(of)", "of");
    says(&project.bad(1, &["mod", "pack", "dim"]), &["the module names the folder of the engine"]);
}

/// From nothing to a player who has the mod and says yes to its code, with the words of the guide.
#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn the_code_of_a_mod_goes_all_the_way_to_a_player_who_says_yes() {
    let _alone = alone();
    // In the folder of the engine, or the mod would take its crate from the network.
    let mut place = Project::empty_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
    place.root.pop();
    fs::create_dir(place.root.join(".git")).unwrap();
    let home = place.root.join("home");
    let game = hop(&place, &home);
    let good = |words: &'static str| game.good(&call(words));

    // The game lets mods run code, and has a page on which the player says yes.
    says(&game.bad(1, &["mod", "new", "spring", "--code"]), &["runs no code of mods", "settings.mods.code = true"]);
    let title = "        settings.title = ";
    game.edit(STATE, title, &format!("{}{title}", of_the_guide("settings.mods.code = true;", "```")));
    put(&game, "Allow { name: String, digest: String },", "}\n\n/// Whom the player moves.");
    let line = "Command::Allow { name, digest } => step.allow_mod_code(name, digest),";
    put(&game, line, "                Command::Quit => step.quit(),");
    put(&game, "allow(ui, send);", "                if ui.button(\"Begin again\")");
    let page = of_the_guide("/// What the code of each mod wants, and a switch", "```");
    game.edit(STATE, TESTS, &format!("{page}\n{TESTS}"));
    let seen = "        if let Some((_, player)) = self.world.first::<Player>() {\n            \
        eprintln!(\"seen {}\", player.jump);\n        }\n        self.fall(step);";
    game.edit(STATE, "        self.fall(step);", seen);

    // The mod, and the edits.
    says(
        &good("mod new spring --code"),
        &["made mods/spring: mod.toml, Cargo.toml", "next: agentengine mod test spring"],
    );
    let folder = game.root.join("mods/spring");
    fs::copy(game.root.join("Cargo.lock"), folder.join("Cargo.lock")).unwrap();
    says(&good("mod api"), &["read+write world/*/player/jump: a number", "read       taken: a whole number from 0"]);
    let (manifest, code) = ("mods/spring/mod.toml", "mods/spring/src/lib.rs");
    let asks = of_the_guide("reads = [\"taken\", \"world/*/player/jump\"]\ndoes", "```");
    let (reads, does) = asks.trim_end().split_once('\n').unwrap();
    game.edit(manifest, "reads = []", reads);
    game.edit(manifest, "does = [\"tell\"]", does);
    is_told("call `_game` just `game`, and put this below `self.ticks += 1;`");
    game.edit(code, "_game", "game");
    let own = of_the_guide("let high = 4. + api::taken(game)", "```");
    game.edit(code, "self.ticks += 1;", &format!("self.ticks += 1;\n{own}"));
    says(&good("mod api spring"), &["wrote mods/spring/src/api.rs"]);
    let did = ["played with spring for 200 ticks", "its code ran in 200 ticks: tell 1, write 1,", "it does the same"];
    says(&good("mod test spring"), &["1 test passed in mods/spring"]);
    says(&good("mod test spring"), &did);
    says(&good("mod check spring"), &["its code ran in 600 ticks: tell 1, write 1,", "agentengine mod pack spring"]);
    let script = of_the_guide("agentengine mod check spring \"", "\n");
    let (words, script) = script.trim_end().trim_end_matches('"').split_once(" \"").unwrap();
    // It has walked to a coin.
    let words: Vec<_> = words.split(' ').skip(1).chain([script]).collect();
    says(&game.good(&words), &["its code ran in 600 ticks: tell 1, write 2,", "it does the same"]);
    says(&good("mod pack spring"), &["packed spring 0.1.0 into .x/mods/spring.mod", "has said yes to it"]);
    let pack = fs::read(game.root.join(".x/mods/spring.mod")).unwrap();
    let account = std::env::home_dir().unwrap().to_string_lossy().into_owned();
    assert!(!pack.windows(account.len()).any(|part| part == account.as_bytes()), "it names {account}");

    // The player gets the pack and no folder.
    let (_, program, _) = exported(&game);
    let play = || last_seen(&program, &home, PLAY);
    fs::create_dir_all(home.join("mods")).unwrap();
    fs::copy(game.root.join(".x/mods/spring.mod"), home.join("mods/spring.mod")).unwrap();
    fs::rename(game.root.join("mods"), game.root.join("own")).unwrap();
    assert_eq!(play(), "seen 3.3", "nobody has switched it on");
    // Nobody can press the switches of the game for players here. So they are pressed in the other build of the same
    // game, which keeps the choice of the same player.
    let profile = home.join("player.profile.json").to_string_lossy().into_owned();
    let press = |switch: &str| {
        let script = format!("send menu true; step 1; ui; act menu/{switch} click; step 2; ui");
        game.good(&["run", "--player", &profile, &script])
    };
    let page = press("spring");
    says(
        &page,
        &["It changes `world/*/player/jump`.", "It reads `taken`", "toggle \"Let the code of spring run\" = false"],
    );
    assert_eq!(play(), "seen 3.3", "it is on, and nobody has said yes to its code");
    says(&press("spring-code"), &["toggle \"Let the code of spring run\" = true"]);
    assert_eq!(play(), "seen 4");
    // The yes is for this code only.
    let mut other = pack;
    let at = other.windows(4).position(|part| part == b"\0asm").unwrap() + 8;
    // A section that says nothing: a name of one letter, and no more.
    other.splice(at..at, [0, 2, 1, b'x']);
    let sizes = u32::from_le_bytes(other[9..13].try_into().unwrap()) + 4;
    other[9..13].copy_from_slice(&sizes.to_le_bytes());
    fs::write(home.join("mods/spring.mod"), other).unwrap();
    assert_eq!(play(), "seen 3.3", "the code is another one now");
}
