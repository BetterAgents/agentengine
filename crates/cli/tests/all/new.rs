//! A new game builds, runs and passes its own test.
use crate::folders;
use crate::helper::{CRATES, Project, says};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const DUST: &str = include_str!("../../../particles/effects/dust.toml");

fn a_new_game_runs_at_once(kind: &str, walk: &str) {
    let place = Project::empty();
    // Both are built in one folder, where cargo tells programs apart by the name of their package.
    let name = format!("big{}-ball", kind.trim_start_matches('-'));
    let engine = Path::new(CRATES).join("..");
    let said = place.good(&["new", &name, kind, "--engine", &engine.to_string_lossy()]);
    says(&said, &[&format!("made {name}, a game in "), &format!("next: cd {name} && agentengine run")]);
    says(&place.bad(1, &["new", &name]), &["is not empty: `"]);
    let mut game = Project::empty();
    game.root = place.root.join(&name);
    game.lock();
    // The whole engine, where the other tests do not wait for it.
    game.builds = "new-games";
    // While that is built, somebody writes what needs these names.
    for file in ["effects/wet.toml", "effects/more/dust.toml", "marks/star.svg"] {
        std::fs::create_dir_all(game.root.join("assets").join(file).parent().unwrap()).unwrap();
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'/>";
        game.write(&format!("assets/{file}"), if file.ends_with("svg") { svg } else { DUST });
    }
    let names = game.good(&["describe", "assets", "--all"]);
    says(&names, &["explosion", "scorch", "click (a button)", "marks/star.svg", "Effects: more/dust, wet"]);
    says(&game.good(&["describe", "assets", "scorch"]), &["Decals"]);
    // The first build takes in the whole engine: the call says so in time, and the next one waits for the rest.
    let script = format!("until world/player/*/on_ground; {walk} --for 60; state taken; shot a.png; describe commands");
    let said = folders::first(|| game.good(&["run", &script, "--timeout", "600"]));
    let runs = format!("{name} runs without a window, held at tick 0");
    let parts = [&*runs, "taken = 1", "a.png", "Walk during this tick"];
    says(&said, &parts);
    assert!(game.root.join("a.png").metadata().unwrap().len() > 10_000);
    let (head, names) = names.split_once('\n').unwrap();
    assert!(head.contains("No game runs"), "{head}");
    // The game says the same, below its tick.
    let running = game.good(&["describe", "assets", "--all"]);
    assert_eq!(running.split_once('\n').unwrap().1, names);
    for file in ["effects", "marks"] {
        std::fs::remove_dir_all(game.root.join("assets").join(file)).unwrap();
    }
    says(&game.good(&["restart", "hash"]), &["goes on", "held at tick "]);
    // It moves well, and the curves of that can be seen.
    let script = format!("motion {{ {walk} --for 60; step 30 }} --check --plot b.png");
    says(&game.good(&["do", &script]), &["camera   ok   it follows `player` evenly", "figures  ok", "b.png"]);
    assert!(game.root.join("b.png").metadata().unwrap().len() > 10_000);
    let said = game.bad(1, &["motion", "expect 1 == 2"]);
    says(&said, &["expect 1 == 2"]);
    // Each input tells its way, also afterwards, and asking changes nothing.
    let hash = game.good(&["hash"]);
    let said = game.good(&["try", "trace { press space; step 30; press k; step 5 }"]);
    says(&said, &["space, tick ", "free -> jump -> asked for -> command jump", "works after 1 tick"]);
    says(&said, &["k, tick ", "no action has this key", "jump = space"]);
    assert_eq!(game.good(&["hash"]), hash);
    game.good(&["do", "press space; step 20"]);
    says(&game.good(&["trace", "--last", "30"]), &["space, tick ", "command jump", "works after 1 tick"]);
    // What a picture is made of, and nothing is wrong in a new game.
    let made = game.good(&["passes", "c.png"]);
    match kind {
        "--space" => {
            says(&made, &["c.png (", "nothing wrong was found in albedo, normal, roughness, lighting, depth, overdraw"])
        }
        _ => says(&made, &["c.png (", "a flat game has no light"]),
    }
    // The critic knows what every new game has, and plays in games of its own.
    let hash = game.good(&["hash"]);
    let said = game.good(&["critic", &format!("{walk} --for 60; step 60"), "--timeout", "600"]);
    let new = "still what `agentengine new` has written";
    says(&said, &["nothing bad", new, "assets/scenes/main.toml", "critic.png"]);
    assert_eq!(game.good(&["hash"]), hash);
    says(&game.good(&["test", "--timeout", "600"]), &["1 test of cargo, 1 script passed"]);
    says(&game.good(&["check", "--timeout", "600"]), &["ok: the code compiles"]);
    // A model before it is in the game, and one that is not there.
    let hood = Path::new(CRATES).join("../kits/character/skeleton/assets/models/skeleton-hood.glb");
    let said = game.good(&["check", "--model", &hood.to_string_lossy(), "--timeout", "600"]);
    says(&said, &["skeleton-hood.glb, not in the game yet\nsize: ", "\ntriangles: ", "\ndraws: 1 for each copy"]);
    says(
        &game.bad(1, &["check", "--model", "hood", "--timeout", "600"]),
        &["assets/hood: there is no such file", "fix: "],
    );
    if kind == "--space" {
        the_look_is_measured_where_the_file_says(&game);
    }
    // Also a scene that nobody has played.
    game.write("assets/scenes/cave.toml", "[entities.wall]\nmesh = { box = {} }\nmaterial = \"roock\"\n");
    let said = game.bad(1, &["check", "--timeout", "600"]);
    says(&said, &["assets/scenes/cave.toml:3: ", "there is no material `roock`"]);
    game.good(&["quit"]);

    // The build for players has no server in it, and compiles.
    let cargo = |what: &[&str], features: &[&str]| {
        // Not the path of the one that built this test: without `rustup` in front, a package of another author chooses
        // the version of Rust that lies beside it.
        let mut cargo = std::process::Command::new("cargo");
        folders::build_in(&mut cargo, game.builds);
        cargo.args(what).arg("--offline");
        let out = cargo.args(features).current_dir(&game.root).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let (tree, players) =
        (["tree", "--edges", "normal", "--prefix", "none"], ["--no-default-features", "--features", "packaged"]);
    assert!(cargo(&tree, &[]).contains("agentengine-remote"));
    let parts = cargo(&tree, &players);
    assert!(parts.contains("agentengine-game") && !parts.contains("agentengine-remote"), "{parts}");
    cargo(&["check"], &players);
}

/// The same file tells the same another day, whatever game runs then.
fn the_look_is_measured_where_the_file_says(game: &Project) {
    let look = |more: &[&str]| game.good(&[&["critic", "--look"], more, &["--timeout", "600"]].concat());
    std::fs::copy(game.root.join("assets/scenes/main.toml"), game.root.join("assets/scenes/dunes.toml")).unwrap();
    game.write("tests/look.play", "start --scene dunes --seed 5\nstep 5\n");
    says(&look(&["--from", "a.png", "tests/look.play"]), &["wrote assets/lookdev.toml", "`dunes` at tick 5"]);
    says(&look(&[]), &["`dunes` at tick 5"]);
    says(&look(&["--scene", "main"]), &["`main` at tick 5"]);
    // A new file takes over where the game is that runs, and from then on that is no matter.
    std::fs::remove_file(game.root.join("assets/lookdev.toml")).unwrap();
    game.good(&["do", "scene dunes"]);
    says(&look(&["--from", "a.png", "step 3"]), &["`dunes` at tick 3"]);
    game.edit("assets/lookdev.toml", "start --scene dunes; ", "");
    says(&look(&[]), &["`main` at tick 3"]);
}

#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn a_new_flat_game_runs_at_once() {
    a_new_game_runs_at_once("--flat", "send walk 1");
}
#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn a_new_game_in_space_runs_at_once() {
    a_new_game_runs_at_once("--space", "send walk x=0 y=1");
}

#[test]
fn a_style_selects_its_start_and_only_its_quality_prefab() {
    let place = Project::empty();
    let engine = Path::new(CRATES).join("..");
    let from = &engine.to_string_lossy();
    let make = |name: &str, flags: &[&str]| {
        let args = [&["new", name, "--engine", from][..], flags].concat();
        let said = place.good(&args);
        let root = place.root.join(name);
        assert!(root.join("routes/crossing.toml").is_file());
        let profile = format!("quality/{name}");
        says(&said, &["naturalistic", &profile, "critic --route crossing --release --check"]);
        for tier in ["economy", "balanced", "high"] {
            assert!(root.join(format!("assets/prefabs/quality/{tier}.toml")).is_file());
        }
        for sky in ["day", "evening", "dusk", "high", "economy"] {
            let prefab = root.join(format!("assets/prefabs/landscape/{sky}.toml"));
            assert!(!std::fs::read_to_string(prefab).unwrap().contains("water"));
        }
        let scene = std::fs::read_to_string(root.join("assets/scenes/main.toml")).unwrap();
        let chosen = format!("prefab = \"{profile}\"");
        assert_eq!(scene.matches(&chosen).count(), 1);
        scene.replace(&chosen, "")
    };
    let ordinary = make("balanced", &["--style", "naturalistic"]);
    assert_eq!(ordinary, make("economy", &["--start", "headland", "--quality", "economy"]));
    assert_eq!(ordinary, make("high", &["--style", "naturalistic", "--quality", "high"]));
    let grove = place.good(&[
        "new",
        "glade",
        "--engine",
        from,
        "--style",
        "naturalistic",
        "--start",
        "grove",
        "--quality",
        "high",
    ]);
    says(&grove, &["naturalistic", "quality/high", "critic --route spring --release --check"]);
    let glade = place.root.join("glade");
    assert!(glade.join("routes/spring.toml").is_file());
    assert!(glade.join("assets/prefabs/woodland.toml").is_file());
    assert!(glade.join("assets/prefabs/rill-valley.toml").is_file());
    assert!(!glade.join("assets/prefabs/headland.toml").exists());
    let scene = std::fs::read_to_string(glade.join("assets/scenes/main.toml")).unwrap();
    assert_eq!(scene.matches("prefab = \"quality/high\"").count(), 1);
    for (flags, why) in [
        (&["--start", "adventure", "--style", "naturalistic"][..], "does not offer"),
        (&["--quality", "high"], "no quality profiles"),
        (&["--style", "naturalistic", "--quality", "middle"], "choose economy"),
        (&["--style", "unknown"], "no style"),
        (&["--flat", "--style", "naturalistic"], "flat"),
    ] {
        let args = [&["new", "refused", "--engine", from][..], flags].concat();
        says(&place.bad(2, &args), &[why]);
        assert!(!place.root.join("refused").exists());
    }
}

#[test]
fn only_multiplayer_games_include_a_transport() {
    let place = Project::empty();
    let engine = Path::new(CRATES).join("..");
    let make = |name: &str, options: &[&str]| {
        place.good(&[&["new", name, "--engine", &engine.to_string_lossy()][..], options].concat());
        let path = place.root.join(name);
        let read = |file| std::fs::read_to_string(path.join(file)).unwrap();
        (read("Cargo.toml"), read("src/main.rs"), read("src/state.rs"))
    };
    for (name, world, pose) in [("waves", "--space", "Transform"), ("lights", "--flat", "Transform2")] {
        let (manifest, entry, game) = make(name, &["--multiplayer", world]);
        assert!(manifest.contains("\"p2p\""));
        assert!(entry.contains("net::lobby") && game.contains(&format!("sample::<{pose}>")));
        assert!(game.contains(&format!("const NAME: &str = \"{name}\";")));
        let root = place.root.join(name);
        assert!(root.join("src/kit/room.rs").is_file() && root.join("src/kit/glide.rs").is_file());
    }
    for (manifest, entry, _) in [make("plain", &[]), make("tiles", &["--start", "puzzle"])] {
        assert!(!manifest.contains("\"p2p\"") && !manifest.contains("\"multiplayer\""));
        assert!(!entry.contains("net::lobby"));
    }
    says(&place.bad(2, &["new", "both", "--multiplayer", "--start", "puzzle"]), &["already selects"]);
}

/// What `agentengine new --start` makes is a game of its own, that builds, runs and passes its tests.
fn a_start_is_a_whole_game(place: &Project, start: &str, builds: &'static str) {
    let name = format!("my-{start}");
    let engine = Path::new(CRATES).join("..");
    place.good(&["new", &name, "--engine", &engine.to_string_lossy(), "--start", start]);
    let mut game = Project::empty();
    game.root = place.root.join(&name);
    game.lock();
    game.builds = builds;
    if matches!(start, "beacons" | "beacons-flat") {
        let script = "step 24; peer 2 hold d; step 60; peer 2 release d; step 30; peer 2 expect score == 1; net check";
        let test = ["net", "test", "--rtt-ms", "100", "--trace", "two.net", script, "--timeout", "600"];
        says(&game.good(&test), &["verified the host replay", "tick 114"]);
        says(&game.good(&["net", "replay", "two.net", "--timeout", "600"]), &["matched peer 2 for 114 ticks"]);
    }
    let said = folders::first(|| game.good(&["run", "step 60", "--timeout", "600"]));
    says(&said, &[&name, " runs without a window", "tick 60"]);
    says(&game.good(&["test", "--timeout", "600"]), &["ok: "]);
    says(&game.good(&["check", "--timeout", "600"]), &["ok: the code compiles"]);
}

/// The smallest of them. The tests of the package `kits` hold the code of all of them.
#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn a_new_game_from_a_starting_point_passes_its_own_tests() {
    a_start_is_a_whole_game(&Project::empty(), "puzzle", "new-games");
}

#[test]
#[ignore = "builds whole games. Part of `agentengine-gate check --full`"]
fn a_new_game_from_each_starting_point_passes_its_own_tests() {
    let place = Project::empty();
    let names = std::fs::read_dir(Path::new(CRATES).join("../kits/start")).unwrap().flatten();
    let names: Vec<String> = names.map(|start| start.file_name().to_string_lossy().into_owned()).collect();
    // The first one builds the engine, and the others go on from copies of that: one build at a time is in a folder.
    a_start_is_a_whole_game(&place, &names[0], "new-games");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let copy = |lane: &str| {
        let _ = std::fs::remove_dir_all(folder.join(lane));
        folders::copy(lane)
    };
    let next = AtomicUsize::new(1);
    let work = |lane| {
        while let Some(start) = names.get(next.fetch_add(1, Relaxed)) {
            a_start_is_a_whole_game(&place, start, lane);
        }
    };
    std::thread::scope(|scope| {
        for lane in ["new-games-2", "new-games-3", "new-games-4"].into_iter().filter(|lane| copy(lane)) {
            scope.spawn(move || {
                work(lane);
                std::fs::remove_dir_all(folder.join(lane)).unwrap();
            });
        }
        work("new-games");
    });
}

/// A repository with a page and the tools of an agent is a good place, and keeps both.
#[test]
fn a_game_in_a_repository_gives_agents_its_tools() {
    let place = Project::empty();
    place.write("README.md", "Mine.\n");
    place.write(".mcp.json", "{\"mcpServers\": {\"docs\": {\"url\": \"https://example.com\"}}}");
    std::fs::create_dir(place.root.join(".claude")).unwrap();
    place.write(
        ".claude/settings.json",
        r#"{"model":"mine","hooks":{"PostToolUse":[
        {"matcher":"Write","hooks":[{"type":"command","command":"another","timeout":5}]}]}}"#,
    );
    let said = place.good(&["new", ".", "--engine", "https://example.com/engine#12"]);
    says(&said, &["made ball, ", ".mcp.json, .cursor/mcp.json, .codex/config.toml", "next: agentengine run"]);
    let read = |file: &str| std::fs::read_to_string(place.root.join(file)).unwrap();
    assert_eq!(read("README.md"), "Mine.\n");
    let servers: serde_json::Value = serde_json::from_str(&read(".mcp.json")).unwrap();
    assert_eq!(servers["mcpServers"]["docs"]["url"], "https://example.com");
    // By its name, because these tests have it in the PATH.
    assert_eq!(servers["mcpServers"]["agentengine"]["command"], "agentengine");
    let files = [".codex/hooks.json", ".claude/settings.json", ".cursor/hooks.json"];
    let hooks = files.map(read);
    let [codex, claude, cursor] = hooks.each_ref().map(|text| serde_json::from_str::<serde_json::Value>(text).unwrap());
    let group = &codex["hooks"]["PostToolUse"][0];
    assert_eq!(group["matcher"], "^apply_patch$");
    assert_eq!(group["hooks"][0]["command"], "agentengine hook codex");
    assert_eq!(claude["model"], "mine");
    let groups = &claude["hooks"]["PostToolUse"];
    assert_eq!(groups[0]["hooks"][0]["command"], "another");
    assert_eq!(groups[0]["hooks"][0]["timeout"], 5);
    assert_eq!(groups[1]["matcher"], "Edit|Write");
    assert_eq!(groups[1]["hooks"][0]["command"], "agentengine hook claude");
    assert_eq!(cursor["version"], 1);
    assert_eq!(cursor["hooks"]["postToolUse"][0]["matcher"], "Write|Delete");
    assert_eq!(cursor["hooks"]["postToolUse"][0]["command"], "agentengine hook cursor");

    // One that is gone is told, and named again.
    place.edit(".mcp.json", "\"agentengine\",", "\"/no/agentengine\",");
    says(&place.call(&["doctor"], "").1, &["BAD  mcp: .mcp.json: `/no/agentengine` is not there", "mcp --setup"]);
    says(&place.good(&["mcp", "--setup"]), &[".mcp.json, "]);
    assert_eq!(files.map(read), hooks);
    says(&place.call(&["doctor"], "").1, &["ok   mcp: .mcp.json, .cursor/mcp.json, .codex/config.toml"]);
}

#[test]
fn malformed_hook_files_stay_untouched() {
    let place = Project::empty();
    place.good(&["mcp", "--setup"]);
    let files = [
        (".codex/hooks.json", "not JSON"),
        (".claude/settings.json", r#"{"hooks":{"PostToolUse":{}}}"#),
        (".cursor/hooks.json", r#"{"version":2,"hooks":{}}"#),
    ];
    for (name, old) in files {
        place.write(name, old);
    }
    let error = place.bad(1, &["mcp", "--setup"]);
    for (name, old) in files {
        assert!(error.contains(name));
        assert_eq!(std::fs::read_to_string(place.root.join(name)).unwrap(), old);
    }
}

#[test]
fn a_bad_name_or_engine_is_told() {
    let place = Project::empty();
    says(&place.bad(2, &["new", "4ball"]), &["cannot name a game", "start with a letter"]);
    says(&place.bad(2, &["new", "ball", "--engine", "."]), &["there is no Agent Engine in", "`git`, `submodule`"]);
    says(&place.bad(1, &["new", "ball", "--engine", "submodule=file:///nowhere"]), &["git submodule: "]);
    // The place is free for the next try.
    says(&place.good(&["new", "ball", "--engine", "https://example.com/engine#12"]), &["made ball", "at 12"]);
    let manifest = std::fs::read_to_string(place.root.join("ball/Cargo.toml")).unwrap();
    says(&manifest, &["agentengine-game = { git = \"https://example.com/engine\", rev = \"12\", "]);
}
