//! Automatic checks as seen by the next caller. Nobody has asked to test anything.
use crate::helper::{Project, says, wait_until};
use serde_json::Value;
use std::fs;

fn project() -> Project {
    let mut game = Project::unchanged();
    game.more.extend([
        ("AGENTENGINE_PROMISES", "on".into()),
        ("AGENTENGINE_EAGER", "off".into()),
        ("AGENTENGINE_TURNS", game.root.with_file_name("line").display().to_string()),
    ]);
    game
}

#[test]
fn the_next_answer_names_a_break_once_and_the_private_game_leaves_ours_alone() {
    let game = project();
    game.write("tests/promises.toml", "'lands'='tests/lands.play'\n'ledge'='tests/ledge.play'");
    game.write("tests/lands.play", "step 40; expect ball/on_floor");
    game.write("tests/ledge.play", "step 7; expect ball/height > 20");
    let ready = || {
        let read = |name| {
            fs::read(game.root.join(".x/promises").join(name))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .unwrap_or_default()
        };
        wait_until("the checks on this build", || {
            let id = read("build");
            !id.is_null() && read("answer")["id"] == id
        });
    };
    game.good(&["run", "step 2"]);
    ready();
    let text = game.good(&["step"]);
    says(&text, &["promise broken", "ledge", "at tick 7", "agentengine test", "tick 3"]);
    assert!(!text.contains("lands"), "{text}");
    assert_eq!(game.good(&["step"]), "tick 4\n");
    game.good(&["restart", "--no-effect"]);
    ready();
    assert_eq!(game.good(&["step"]), "tick 5\n");
    says(&game.bad(1, &["promises"]), &["promise kept", "lands", "promise broken", "ledge"]);
    game.write("tests/ledge.play", "step 7; expect ball/height > 0");
    says(&game.bad(1, &["promises"]), &["no result"]);
    game.good(&["restart", "--no-effect"]);
    ready();
    says(&game.good(&["promises"]), &["promise kept", "ledge"]);
    game.write("tests/ledge.play", "step 7; expect ball/height > 20");
    game.good(&["build"]);
    ready();
    let out = game.command(&["--json", "step"]).output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice::<Value>(&out.stdout).unwrap();
    says(&String::from_utf8(out.stderr).unwrap(), &["promise broken", "at tick 7"]);
}

#[test]
fn an_edit_invalidates_an_unread_notice_and_mcp_only_gets_the_new_failure() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'");
    game.write("tests/ledge.play", "step 19; expect ball/height > 20");
    game.good(&["run"]);
    let answer = game.root.join(".x/promises/answer");
    wait_until("an unread result", || answer.is_file());
    game.write("tests/ledge.play", "step 15; expect ball/height > 20");
    assert_eq!(game.good(&["step"]), "tick 1\n");
    game.good(&["restart", "--no-effect"]);
    wait_until("the current result", || fs::read_to_string(&answer).is_ok_and(|s| s.contains("at tick 15")));
    let mut client = crate::mcp::Client::start(&game);
    let (text, failed, _) = client.tool("play", serde_json::json!({"script":"step"}));
    assert!(!failed, "{text}");
    says(&text, &["promise broken", "at tick 15", "tick 2"]);
    assert!(!text.contains("at tick 19"));
    assert_eq!(game.good(&["step"]), "tick 3\n");
}

#[test]
fn look_route_and_average_bots_use_the_same_game_protocol() {
    let mut game = Project::new();
    game.more.extend([
        ("AGENTENGINE_PROMISES", "on".into()),
        ("AGENTENGINE_EAGER", "off".into()),
        ("AGENTENGINE_TURNS", game.root.with_file_name("line").display().to_string()),
    ]);
    // Supply just the replies a real renderer and the game's playtest would return.
    game.edit("src/picture.rs", "fn png(", "pub fn png(");
    game.edit(
        "src/main.rs",
        r#""bot" => {"#,
        r#"
        "critic" => (|| {
            if args["limits"] == true { return Ok(json!({"script":"step 2"})); }
            let name=args["route"].as_str().or(args["sheet"].as_str()).unwrap();
            picture::png(&mut std::fs::File::create(name)?, [4,4], &[12;48])?;
            if args["look"] == true {
                return Ok(json!({"good":false,"text":"FAIL too dark"}))
            }
            Ok(json!({"seed":1,"size":[4,4],"tick":self.driver.tick().0,"state":"same"}))
        })(),
        "bot" => {"#,
    );
    game.edit(
        "src/main.rs",
        r#""--replay" => {"#,
        r#"
        "--playtest" => {
            let ask:Value=agentengine_reflect::serde_json::from_str(&value()?).unwrap();
            assert_eq!(ask["jobs"],1);
            assert_eq!(ask["watch"]["skills"],json!(["average"]));
            assert_eq!(ask["watch"]["games"],5);
            assert_eq!(ask["scene"],"one");
            println!("{}",json!({"text":[],"games":5,"missing":0,"rows":[
                {"games":5,"won":4,"cut":0,"ticks_to_win":4200,"seeds":{"lost":[3]}}
            ]}));
            return Ok(ExitCode::SUCCESS)
        }
        "--replay" => {"#,
    );
    for path in ["assets", "routes"] {
        fs::create_dir(game.root.join(path)).unwrap()
    }
    game.write("assets/lookdev.toml", "");
    game.write("routes/view.toml", "size=[4,4]\n[[view]]\nname='door'\nplay='step 9'\nexpect=['ball/height > 20']");
    game.write(
        "tests/promises.toml",
        "look='assets/lookdev.toml'\nroute='routes/view.toml'\ntime={scene='one',win='40s..60s'}",
    );
    game.good(&["build"]);
    wait_until("promises", || game.root.join(".x/promises/answer").is_file());
    let text = game.good(&["help", "test"]);
    says(&text, &["FAIL too dark", "look.png", "door at tick 9", "sheet.png", "median 70.00 s", "--seed 3"]);
}

#[test]
fn even_a_failed_round_checks_the_new_build_from_the_game_folder() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'");
    game.write("tests/ledge.play", "step 19; expect ball/height > 20");
    game.bad(1, &["run", "expect ball/height > 20"]);
    let dir = game.root.join(".x/promises");
    let ready = || wait_until("result", || dir.join("answer").is_file());
    ready();
    game.write("NOTES.md", "irrelevant");
    says(&game.good(&["-C", "src", "step"]), &["at tick 19"]);
    game.write("tests/ledge.play", "step 3; expect ball/height > 20");
    game.bad(1, &["restart", "--no-effect", "expect ball/height > 20"]);
    wait_until("different failure", || fs::read_to_string(dir.join("answer")).is_ok_and(|s| s.contains("at tick 3")));
    says(&game.good(&["-C", "..", "step"]), &["at tick 3"]);
}

#[test]
fn unrelated_notes_do_not_discard_a_check() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'");
    game.write("tests/ledge.play", "step 7; expect ball/height > 20");
    game.good(&["build"]);
    wait_until("result", || game.root.join(".x/promises/answer").is_file());
    game.write("NOTES.md", "irrelevant");
    says(&game.good(&["help", "test"]), &["at tick 7"]);
    game.write("scenes/start.toml", "");
    says(&game.bad(1, &["promises"]), &["no result"]);
}

#[test]
fn two_distinct_failures_are_each_told_once() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'");
    for n in [2, 3] {
        game.write("tests/ledge.play", &format!("step {n}; expect ball/height > 20"));
        game.good(&["build"]);
        let marker = format!("at tick {n}");
        wait_until("result", || {
            fs::read_to_string(game.root.join(".x/promises/answer")).is_ok_and(|s| s.contains(&marker))
        });
        says(&game.good(&["help", "test"]), &[&marker]);
    }
}

#[test]
fn off_and_side_programs_do_not_queue_checks_and_only_the_newest_waiter_runs() {
    let game = project();
    let dir = game.root.join(".x/promises");
    game.write("tests/promises.toml", "height='tests/height.play'");
    game.write("tests/height.play", "step 11; expect ball/height > 10");
    let out = game.command(&["build"]).env("AGENTENGINE_PROMISES", "off").output().unwrap();
    assert!(out.status.success() && !dir.exists(), "{out:?}");
    fs::create_dir(game.root.join("examples")).unwrap();
    game.write("examples/side.rs", "fn main(){}");
    game.good(&["build", "--example", "side"]);
    assert!(!dir.exists());
    fs::create_dir_all(&dir).unwrap();
    let held = fs::File::options().read(true).write(true).create_new(true).open(dir.join("worker")).unwrap();
    held.try_lock().unwrap();
    game.good(&["build"]);
    let first = fs::read(dir.join("build")).unwrap();
    game.write("tests/height.play", "step 12; expect ball/height > 10");
    game.good(&["build"]);
    let second = fs::read(dir.join("build")).unwrap();
    assert_ne!(first, second);
    assert!(!dir.join("answer").exists());
    held.unlock().unwrap();
    wait_until("latest check", || dir.join("answer").is_file());
    let answer: Value = serde_json::from_slice(&fs::read(dir.join("answer")).unwrap()).unwrap();
    assert_eq!(answer["id"], serde_json::from_slice::<Value>(&second).unwrap());
    says(&game.good(&["help", "test"]), &["at tick 12"]);
}

#[test]
fn a_check_queued_behind_quiet_holds_no_processor_that_quiet_needs() {
    use std::time::{Duration, Instant};
    let game = project();
    let dir = game.root.join(".x/promises");
    game.write("tests/promises.toml", "height='tests/height.play'");
    game.write("tests/height.play", "step 11; expect ball/height > 10");
    fs::create_dir_all(&dir).unwrap();
    let held = fs::File::options().read(true).write(true).create_new(true).open(dir.join("worker")).unwrap();
    held.try_lock().unwrap();
    game.good(&["build"]);
    let all = std::thread::available_parallelism().unwrap().get();
    let line = agentengine_turns::Line::at(&game.root.with_file_name("line"), all).unwrap();
    let first = line.spare("previous check").unwrap();
    std::thread::scope(|scope| {
        let quiet = scope.spawn(|| {
            let start = Instant::now();
            let time = Duration::from_secs(5);
            line.quiet("measure", time, |_| start.elapsed() < time).unwrap().is_some()
        });
        wait_until("quiet to wait for the first check", || line.jobs().iter().any(|j| j.until.is_some()));
        held.unlock().unwrap();
        wait_until("the next check to queue", || line.jobs().iter().any(|j| j.what == "promises"));
        drop(first);
        assert!(quiet.join().unwrap(), "a check waiting for quiet held a processor");
    });
    wait_until("check after quiet", || dir.join("answer").is_file());
}

#[test]
fn a_stale_unread_check_does_not_repeat_another_break() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'\nother='tests/other.play'");
    game.write("tests/ledge.play", "step 8; expect ball/height > 20");
    let build = |n| {
        game.write("tests/other.play", &format!("step {n}; expect ball/height > 20"));
        game.good(&["build"]);
        wait_until("result", || {
            fs::read_to_string(game.root.join(".x/promises/answer")).is_ok_and(|s| s.contains(&format!("at tick {n}")))
        });
    };
    build(4);
    says(&game.good(&["help", "test"]), &["at tick 8", "at tick 4"]);
    build(5);
    game.write("tests/other.play", "step 6");
    assert!(!game.good(&["help", "test"]).contains("at tick 5"));
    build(6);
    let text = game.good(&["help", "test"]);
    says(&text, &["at tick 6"]);
    assert!(!text.contains("at tick 8"), "{text}");
}

#[test]
fn a_save_checks_the_new_program_and_only_that_games_next_answer_tells() {
    let mut game = Project::new();
    game.more.extend([
        ("AGENTENGINE_PROMISES", "on".into()),
        ("AGENTENGINE_EAGER", "on".into()),
        ("AGENTENGINE_TURNS", game.root.with_file_name("line").display().to_string()),
    ]);
    game.write("tests/promises.toml", "height='tests/height.play'");
    game.write("tests/height.play", "step 3; expect ball/height > 0.5");
    game.good(&["run"]);
    let answer = game.root.join(".x/promises/answer");
    wait_until("first check and watcher", || answer.is_file() && game.root.join(".x/eager/pid").is_file());
    says(&game.good(&["promises"]), &["promise kept"]);
    game.edit("src/main.rs", "height: 1.0", "height: 0.1");
    wait_until("the edit to break the promise", || fs::read_to_string(&answer).is_ok_and(|s| s.contains("at tick 3")));
    let other = project();
    other.good(&["run"]);
    assert_eq!(other.good(&["step"]), "tick 1\n");
    says(&game.good(&["step"]), &["promise broken", "at tick 3", "tick 1"]);
    game.good(&["expect", "ball/height", ">", "0.5"]);
}

#[test]
fn restarting_after_an_edit_dates_the_last_break() {
    let game = project();
    game.write("tests/promises.toml", "height='tests/height.play'");
    game.write("tests/height.play", "step 9; expect ball/height > 10");
    game.good(&["run"]);
    let dir = game.root.join(".x/promises");
    wait_until("a confirmed break", || dir.join("answer").is_file());
    game.write("src/extra.rs", "// edit");
    says(&game.bad(1, &["promises"]), &["no result"]);
    says(&game.good(&["restart", "--no-effect"]), &["before your edits", "at tick 9"]);
}

#[test]
fn another_package_cannot_cancel_checks() {
    let game = project();
    game.write("tests/promises.toml", "height='tests/height.play'");
    game.write("tests/height.play", "step 9; expect ball/height > 10");
    let dir = game.root.join(".x/promises");
    game.good(&["build"]);
    let id = fs::read(dir.join("build")).unwrap();
    game.bad(5, &["build", "-p", "other"]);
    assert_eq!(fs::read(dir.join("build")).unwrap(), id);
}

#[test]
fn an_unchanged_build_lets_the_bots_finish_and_keeps_all_places_available() {
    let mut game = Project::new();
    game.more.extend([
        ("AGENTENGINE_PROMISES", "on".into()),
        ("AGENTENGINE_EAGER", "off".into()),
        ("AGENTENGINE_TURNS", game.root.with_file_name("line").display().to_string()),
    ]);
    game.edit(
        "src/main.rs",
        r#""--replay" => {"#,
        r#"
        "--playtest" => {
            use std::io::Write;
            let mut log=std::fs::File::options().append(true).create(true).open(".x/count").unwrap();
            log.write_all(b"x").unwrap();
            std::fs::File::open(".x/start").unwrap().lock_shared().unwrap();
            println!("{}",json!({"text":[],"games":5,"missing":0,"rows":[
                {"games":5,"won":4,"cut":0,"ticks_to_win":3000}
            ]}));
            return Ok(ExitCode::SUCCESS)
        }
        "--replay" => {"#,
    );
    game.write("tests/promises.toml", "level={win='40s..60s'}");
    let dir = game.root.join(".x");
    fs::create_dir_all(&dir).unwrap();
    let lock = fs::File::create(dir.join("start")).unwrap();
    lock.lock().unwrap();
    game.good(&["build"]);
    wait_until("bot starts", || dir.join("count").is_file());
    let all = std::thread::available_parallelism().unwrap().get();
    let line = agentengine_turns::Line::at(&game.root.with_file_name("line"), all).unwrap();
    let free = line.places().free();
    game.good(&["build"]);
    lock.unlock().unwrap();
    wait_until("the latest result", || {
        let read = |s| {
            fs::read(dir.join(s)).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()).unwrap_or_default()
        };
        read("promises/answer")["id"] == read("promises/build")
    });
    assert_eq!((free, fs::read(dir.join("count")).unwrap().len()), (all, 1));
}

#[test]
fn a_changed_measurement_of_the_same_failed_expectation_is_not_a_new_break() {
    let game = project();
    game.write("tests/promises.toml", "ledge='tests/ledge.play'");
    for height in [2, 3] {
        game.write("tests/ledge.play", &format!("set ball/height {height}; expect ball/height > 20"));
        game.good(&["build"]);
        let marker = format!("it is {height}");
        wait_until("measurement", || {
            fs::read_to_string(game.root.join(".x/promises/answer")).is_ok_and(|s| s.contains(&marker))
        });
        let said = game.good(&["help", "test"]);
        assert_eq!(said.contains("promise broken"), height == 2, "{said}");
    }
}
