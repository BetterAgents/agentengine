//! One running game, including while it records. Every trial must have its own state, files and lifetime.
use crate::helper::{Project, says};
use crate::mcp::Client;
use serde_json::{Value, json};
use std::fs;

#[test]
fn one_save_many_games() {
    let game = Project::new();
    // Stand in for the game's tuning table and for a player file that the game writes on startup.
    game.edit(
        "src/main.rs",
        r#""--window" => {}"#,
        r#"
            "--player" => std::fs::write(value()?, "the game started")?,
            "--window" => {}
    "#,
    );
    game.edit(
        "src/main.rs",
        r#""where" => {"#,
        r#"
            "tune" if args["do"] == "set" && args["path"] == "tune.toml/speed" => {
                assert_eq!(std::fs::read_to_string("tune.toml").unwrap(), "speed = 0");
                self.driver.sim_mut().ball.speed = args["value"].as_f64().unwrap();
                std::fs::write("tune.toml", "the copy changed this").unwrap();
                Ok(Value::Null)
            }
            "where" => {
    "#,
    );
    game.write("tune.toml", "speed = 0");
    game.good(&["run", "--player", "player.txt", "--seed", "41", "step 4; record start live.replay"]);
    game.write("player.txt", "original");
    let hash = game.good(&["hash"]);
    let live = game.games();

    ordered_grid(&game);
    tuning(&game);
    threshold(&game);
    no_threshold(&game);
    failed_rows(&game);
    private_files(&game);
    over_mcp(&game);

    for name in ["save.state", "old.replay", "old.replay.edited", "kept.png", "player.txt"] {
        assert_eq!(fs::read_to_string(game.root.join(name)).unwrap(), "original", "{name}");
    }
    assert_eq!(fs::read_dir(game.root.join(".x/aside")).unwrap().count(), 0);
    assert_eq!(game.games(), live);
    assert_eq!(game.good(&["hash"]), hash);
    game.good(&["do", "step 1; record stop"]);
    assert!(game.root.join("live.replay").is_file());
    assert!(!game.root.join("live.replay.edited").exists());
}

fn ordered_grid(game: &Project) {
    let grid = |jobs: &str| {
        game.good(&[
            "sweep",
            "ball/speed=1..2/0.5",
            "ball/name=red,blue",
            "expect seed == 41; repeat 2 { step 3 }",
            "--measure",
            "ball/name,ball/at",
            "--jobs",
            jobs,
        ])
    };
    let table = grid("1");
    assert_eq!(table, grid("1"));
    assert_eq!(table, grid("8"));
    assert_eq!(table.lines().count(), 7, "{table}");
    says(
        &table,
        &[
            "ball/speed",
            "ball/name",
            "tick",
            "ball/name",
            "ball/at",
            "result",
            "1 ",
            "red",
            "10",
            "red",
            "0.1",
            "ok",
            "blue",
            "1.5",
            "red",
            "blue",
            "2 ",
            "red",
            "blue",
            "0.2",
            "ok",
        ],
    );
    let (code, said) = game.call(&["sweep", "ball/speed=1", "-", "--measure", "ball/at"], "step 6\n");
    assert_eq!(code, 0, "{said}");
    says(&said, &["ball/at", "10", "0.1", "ok"]);
}

fn tuning(game: &Project) {
    let tuned = game.good(&[
        "sweep",
        "tune.toml/speed=1,3",
        "until ball/on_floor; send jump; step 1; expect ball/height > 0",
        "--measure",
        "ball/on_floor,ball/speed",
        "--json",
    ]);
    let values: Value = serde_json::from_str(&tuned).unwrap();
    assert_eq!(values["rows"][0]["measured"], json!([false, 1.0]));
    assert_eq!(values["rows"][1]["measured"], json!([false, 3.0]));
    assert_eq!(fs::read_to_string(game.root.join("tune.toml")).unwrap(), "speed = 0");
}

fn threshold(game: &Project) {
    let grid = |jobs| {
        game.good(&[
            "sweep",
            "ball/speed=0..8",
            "step 6",
            "--measure",
            "ball/at",
            "--find",
            "ball/at >= 0.43",
            "--within",
            "0.25",
            "--jobs",
            jobs,
            "--json",
        ])
    };
    let answer = grid("1");
    assert_eq!(answer, grid("8"));
    let answer: Value = serde_json::from_str(&answer).unwrap();
    let rows = answer["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    for (row, speed) in rows.iter().zip([0., 2., 4., 4.25, 4.5, 5., 6., 8.]) {
        assert_eq!(row["values"][0].as_f64(), Some(speed));
        assert_eq!(row["tick"], 10);
        assert_eq!(row["passes"], speed >= 4.5);
        assert_eq!(row["passes"], row["measured"][0].as_f64().unwrap() >= 0.43);
        assert_eq!(row["error"], Value::Null);
    }
    assert_eq!(answer["find"], json!({"last_failing":4.25, "first_passing":4.5, "smallest_passing":4.5}));

    let integer = game.good(&[
        "sweep",
        "clicks=0..10/1",
        "if clicks >= 6 { set ball/on_floor true }",
        "--find",
        "ball/on_floor == true",
    ]);
    says(&integer, &["last failing 5", "first passing 6", "smallest passing 6"]);

    let falling = game.good(&[
        "sweep",
        "tune.toml/speed=0..4/0.25",
        "let limit coins/near/at; step",
        "--find",
        "ball/speed <= $limit",
    ]);
    says(&falling, &["pass", "fail", "last passing 0.5", "first failing 0.75", "smallest passing 0"]);
    assert_eq!(fs::read_to_string(game.root.join("tune.toml")).unwrap(), "speed = 0");
    let all = game.good(&["sweep", "ball/speed=-2..2/1", "step", "--find", "pushed_by == Nobody"]);
    says(&all, &["all five samples pass", "smallest passing -2"]);
}

fn no_threshold(game: &Project) {
    let search = |script, condition| game.bad(1, &["sweep", "ball/speed=0..4/0.5", script, "--find", condition]);
    let twice = search("step", "ball/speed in [1,2]");
    says(&twice, &["fail", "pass", "pass", "fail", "fail", "no single threshold"]);
    assert!(!twice.contains("smallest passing"));
    // One coin matches, but as in `expect`, both must.
    let none = search("step", "coins/*/at < 1");
    assert_eq!(none.matches("fail").count(), 5, "{none}");
    assert!(none.contains("no passing value"), "{none}");
    let typo = search("step", "ball/speeed > 2");
    says(&typo, &["did you mean `speed`", "a run failed"]);
    // The first midpoint is a script failure, not the false side of the threshold.
    let failed = search("expect ball/speed != 1.5", "ball/speed > 1");
    says(&failed, &["1.5", "expected", "pass", "a run failed"]);
    assert!(!failed.contains("smallest passing"));
    let failed = game.bad(
        1,
        &["sweep", "ball/speed=0..4/1", "step", "--find", "ball/speed > 1", "--measure", "ball/speeed", "--json"],
    );
    let failed: Value = serde_json::from_str(&failed).unwrap();
    assert!(failed["find"].is_null() && failed["error"]["code"] == 1);
    let rows = failed["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert!(rows.iter().all(|row| row["error"]["code"] == 1 && row["passes"].is_null()));
    says(
        &game.bad(2, &["sweep", "ball/speed=0..4", "step", "--find", "ball/on_floor", "--within", "0"]),
        &["positive", "--within"],
    );
}

fn failed_rows(game: &Project) {
    let bad = game.bad(1, &["sweep", "ball/speeed=1", "step"]);
    says(&bad, &["ball/speeed", "error", "did you mean `speed`"]);
    let script = "if ball/name == red { send burst; step }
                  if ball/name == pink { load missing.state }
                  expect ball/name == blue";
    let fails = |jobs| game.bad(1, &["sweep", "ball/name=green,red,pink,blue", script, "--jobs", jobs]);
    let failed = fails("1");
    assert_eq!(failed, fails("8"));
    assert_eq!(failed.lines().count(), 5, "{failed}");
    says(
        &failed,
        &[
            "green",
            "expected",
            "red",
            "ball panicked after tick 4",
            "the red ball burst",
            "pink",
            "missing.state",
            "blue",
            "ok",
        ],
    );
    assert!(!failed.contains(".x/aside"), "{failed}");
}

fn private_files(game: &Project) {
    for name in ["save.state", "old.replay", "old.replay.edited", "kept.png"] {
        game.write(name, "original");
    }
    game.write(
        "safe.play",
        "save save.state; record start old.replay --replace; step 3; record stop; load save.state\n",
    );
    game.good(&["sweep", "ball/name=red,blue", "safe.play"]);
    let replaced = game.bad(1, &["sweep", "ball/name=red", "shot kept.png --size 96x54; save kept.png"]);
    says(&replaced, &["red", "error", "missing or was replaced", "different filenames"]);
    for step in [
        "shot ../kept.png",
        "call tune do=save",
        "record start ../old.replay --replace",
        "tune --save",
        "film { step } ../movie.mp4",
        "trace { if ball/on_floor { save ../save.state } }",
        "motion { step } --plot ../kept.png",
        "while ball/on_floor { load ../save.state }",
        "repeat 2 { sheet front,top ../kept.png }",
        "film { if ball/on_floor { step } else { call save file=../save.state } }",
        &format!("shot \"{}\"", game.root.join("kept.png").display()),
        &format!("call shot file=\"{}\"", game.root.join("kept.png").display()),
    ] {
        says(&game.bad(2, &["sweep", "ball/name=red", step]), &["outside its copy"]);
    }
}

fn over_mcp(game: &Project) {
    let mut client = Client::start(game);
    let args = json!({"sweep": ["ball/speed=1,2"], "measure": ["ball/at"], "jobs": 2,
        "script": "step 6; shot kept.png --size 96x54; step 3; shot --size 96x54"});
    for _ in 0..2 {
        let (said, failed, pictures) = client.tool("play", args.clone());
        assert_eq!((failed, pictures), (false, 1), "{said}");
        says(&said, &["ball/speed", "ball/at", "0.15", "0.3", "sheet ", ".x/shots/sweep-", ".png"]);
    }
    assert_eq!(fs::read_dir(game.root.join(".x/shots")).unwrap().count(), 2);
    let (said, failed, pictures) = client.tool(
        "play",
        json!({"sweep": ["ball/name=red,blue"],
        "script": "shot --size 96x54; expect ball/name == blue"}),
    );
    assert_eq!((failed, pictures), (true, 1), "{said}");
    says(&said, &["red", "error", "expected", "blue", "ok", "sheet "]);
    assert_eq!(said.matches("error:").count(), 1, "{said}");
    let (said, failed, pictures) = client.tool(
        "play",
        json!({"sweep":["ball/speed=0..8"], "script":"step 6; shot kept.png --size 96x54",
            "measure":["ball/at"], "find":"ball/at >= 0.43", "within":0.25, "jobs":8}),
    );
    assert_eq!((failed, pictures), (false, 1), "{said}");
    says(
        &said,
        &["ball/at", "fail", "pass", "last failing 4.25", "first passing 4.5", "smallest passing 4.5", "sheet "],
    );
    let (said, failed, _) =
        client.tool("play", json!({"sweep":["ball/speed=0..4/1"], "script":"step", "find":"ball/speed == 2"}));
    assert!(failed && said.contains("no single threshold"), "{said}");
    for args in [
        json!({"sweep": [], "script": "step"}),
        json!({"measure": ["ball/at"], "script": "step"}),
        json!({"find":"ball/on_floor", "script":"step"}),
        json!({"within":0.1, "script":"step"}),
        json!({"sweep": ["ball/speed=1"], "record": "old.replay", "script": "step"}),
    ] {
        let (said, failed, _) = client.tool("play", args);
        assert!(failed && said.contains("sweep"), "{said}");
    }
    let (said, failed, _) = client.tool("play", json!({"sweep": ["ball/name=a,b"], "script": "step", "try": true}));
    assert!(failed && said.contains("sweep") && said.contains("try"), "{said}");
    for key in ["find", "within"] {
        let (said, failed, _) = client.tool("play", json!({key:false, "script":"step"}));
        assert!(failed && said.contains(key), "{said}");
    }
    let (said, failed, _) =
        client.tool("play", json!({"sweep": ["ball/name=green"], "script": "wait 0.1s; step", "timeout": 0.001}));
    assert!(!failed && said.contains("not done yet"), "{said}");
    let (said, failed, _) = client.tool("game", json!({"action": "wait"}));
    assert!(!failed && said.contains("green") && said.contains("ok"), "{said}");
}
