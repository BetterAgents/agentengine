//! What each call leaves for `rounds`.
use crate::helper::{Project, finish, says, wait_until};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

fn lines(game: &Project) -> Vec<Value> {
    let text = fs::read_to_string(game.root.join(".x/rounds.jsonl")).unwrap_or_default();
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// As a game that has run.
fn keeps(root: &Path) {
    fs::create_dir_all(root.join(".x")).unwrap();
    fs::write(root.join(".x/.gitignore"), "*\n").unwrap();
}

#[test]
fn each_call_leaves_one_line_without_what_was_typed() {
    let game = Project::unchanged();
    // Nobody has built here, so nothing says yet that this is a game.
    game.good(&["help", "run"]);
    assert!(!game.root.join(".x").exists());
    keeps(&game.root);
    assert!(game.good(&["rounds"]).contains("no calls were kept"));
    assert!(game.bad(3, &["type", "hunter2"]).contains("no game runs"));
    game.bad(2, &["hunter2", "hunter2"]);
    game.bad(2, &["do", "step 5; stepp hunter2"]);
    // A call that ends before it knows its own words, and one of another program.
    game.bad(2, &["state", "--timeout", "hunter2"]);
    game.bad(7, &["turn", "--", "sh", "-c", "exit 7; hunter2"]);
    let said = game.good(&["help", "run"]);
    let all = lines(&game);
    let one = |line: &Value| (line["command"].as_str().unwrap().to_owned(), line["code"].as_i64().unwrap());
    let expected = [("rounds", 0), ("type", 3), ("?", 2), ("do", 2), ("?", 2), ("turn", 7), ("help", 0)];
    assert_eq!(all.iter().map(one).collect::<Vec<_>>(), expected.map(|(name, code)| (name.to_owned(), code)));
    assert_eq!(all[6]["bytes"], said.len());
    assert!(all[2]["bytes"].as_u64().unwrap() > 20 && all[6]["error"].is_null(), "{all:?}");
    assert!(!fs::read_to_string(game.root.join(".x/rounds.jsonl")).unwrap().contains("hunter"));
    let said = game.good(&["rounds"]);
    says(
        &said,
        &[
            "7 calls in ",
            "in these calls",
            "between them",
            "command",
            "errors, 5 of 7 calls:",
            "no game runs",
            "(type)",
        ],
    );
    let value: Value = serde_json::from_str(&game.good(&["rounds", "--json", "--since", "1h"])).unwrap();
    assert_eq!(value["calls"], 8);
    // Without it nothing is kept, also in a folder of the game.
    let mut off = game.command(&["help"]);
    off.env("AGENTENGINE_ROUNDS", "off").stdout(Stdio::piped()).stderr(Stdio::piped());
    assert!(finish(off.spawn().unwrap(), &["help"]).status.success());
    assert_eq!(lines(&game).len(), 9);
    // Another folder is not this game, also with a wrong word behind it.
    keeps(&game.root.join("../other"));
    fs::create_dir_all(game.root.join("../public/.x")).unwrap();
    game.good(&["-C", "../public", "help"]);
    assert_eq!(fs::read_dir(game.root.join("../public/.x")).unwrap().count(), 0);
    fs::create_dir_all(game.root.join("../none")).unwrap();
    game.good(&["-C", "../none", "help"]);
    game.bad(1, &["-C", "../none", "rounds"]);
    game.bad(2, &["-C", "../other", "--lines", "many", "help"]);
    game.bad(2, &["-C", "../hunter2", "help"]);
    assert_eq!(fs::read_to_string(game.root.join("../other/.x/rounds.jsonl")).unwrap().lines().count(), 1);
    assert_eq!(lines(&game).len(), 9);
    let mut inside = game.command(&["help"]);
    inside.current_dir(game.root.join("src")).stdout(Stdio::piped()).stderr(Stdio::piped());
    assert!(finish(inside.spawn().unwrap(), &["help"]).status.success());
    assert_eq!(lines(&game).len(), 10);
}

#[test]
fn a_build_tells_its_call_once_also_when_that_is_killed() {
    let game = Project::new();
    game.write("src/main.rs", "fn main() { let a: u32 = \"b\"; }");
    keeps(&game.root);
    game.bad(5, &["check", "--types"]);
    let all = lines(&game);
    assert!(all.iter().all(|line| line["command"] == "check" || line["command"] == "wait"), "{all:?}");
    let last = all.last().unwrap();
    assert!(last["code"] == 5 && last["bytes"].as_u64().unwrap() > 50, "{last}");
    let before = all.len();
    // It waits here for the end of something that does not come.
    game.write("build.rs", "fn main() { std::thread::sleep(std::time::Duration::from_secs(600)) }");
    let mut child = game.command(&["check", "--types"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    child.kill().unwrap();
    child.wait().unwrap();
    wait_until("the line of the killed call", || lines(&game).len() > before);
    let last = lines(&game).pop().unwrap();
    assert!(last["command"] == "check" && last["code"].is_null(), "{last}");
    assert!((1000..60_000).contains(&last["ms"].as_u64().unwrap()), "{last}");
    says(&game.good(&["rounds"]), &["killed before its answer  (check)"]);
}

#[test]
fn a_call_that_is_killed_leaves_a_line_also_when_its_work_is_fast() {
    let game = Project::unchanged();
    keeps(&game.root);
    // What its caller leaves behind when it is killed at once.
    let call = game.root.join("../call");
    fs::create_dir(&call).unwrap();
    let asks = json!({"command": "check", "words": [["--hunter2", false]], "folder": game.root, "json": false});
    fs::write(call.join("call.json"), asks.to_string()).unwrap();
    let status = game.command(&["--call", call.to_str().unwrap()]).stdout(Stdio::null()).status().unwrap();
    let all = lines(&game);
    assert!(status.code().is_some() && all.len() == 1, "{all:?}");
    assert_eq!(all[0]["error"], "killed before its answer");
}

#[test]
fn a_tool_call_leaves_its_command() {
    let game = Project::unchanged();
    keeps(&game.root);
    keeps(&game.root.join("../other"));
    let mut server = game.command(&["mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let (mut input, mut output) = (server.stdin.take().unwrap(), BufReader::new(server.stdout.take().unwrap()));
    for (id, (name, args)) in [
        ("look", json!({"paths": ["hunter2"]})),
        ("recipes", json!({"hunter2": 1})),
        ("look", json!({"what": "fly"})),
        ("recipes", json!({"hunter2": 1, "folder": "../other"})),
    ]
    .into_iter()
    .enumerate()
    {
        let call =
            json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
        writeln!(input, "{call}").unwrap();
        let mut answer = String::new();
        output.read_line(&mut answer).unwrap();
        assert!(answer.contains("\"isError\":true"), "{answer}");
    }
    drop(input);
    assert!(server.wait().unwrap().success());
    let all = lines(&game);
    let names: Vec<_> = all.iter().map(|line| (line["command"].as_str().unwrap(), line["code"].as_u64())).collect();
    assert_eq!(names, [("state", Some(3)), ("recipes", Some(2)), ("?", Some(2))]);
    assert!(fs::read_to_string(game.root.join("../other/.x/rounds.jsonl")).unwrap().contains("recipes"));
    assert!(all.iter().all(|line| line["bytes"].as_u64() > Some(20)) && !json!(all).to_string().contains("hunter"));
}

#[test]
fn a_new_game_begins_with_its_first_call() {
    let game = Project::empty();
    let engine = crate::helper::real(crate::helper::CRATES).join("..");
    let make = ["new", "hop", "--flat", "--engine", engine.to_str().unwrap()];
    game.good(&["new", "--help"]);
    assert!(!game.root.join(".x").exists());
    game.good(&make);
    let text = fs::read_to_string(game.root.join("hop/.x/rounds.jsonl")).unwrap();
    assert!(text.lines().count() == 1 && text.contains("\"command\":\"new\""), "{text}");
}
