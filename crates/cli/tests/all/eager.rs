//! Build one real game. The wrapper records which invocations of cargo did the work.
use crate::helper::{Project, says, wait_until};
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[test]
fn one_watcher_through_restarts_and_only_the_latest_edit_is_used() {
    let mut game = Project::new();
    let root = game.root.clone();
    let cli = Path::new(env!("CARGO_BIN_EXE_agentengine"));
    let path = std::env::var_os("PATH").unwrap();
    let paths = [root.clone(), cli.parent().unwrap().to_owned()].into_iter().chain(std::env::split_paths(&path));
    let cargo = std::env::split_paths(&path).map(|dir| dir.join("cargo")).find(|file| file.is_file()).unwrap();
    game.more.extend([
        ("PATH", std::env::join_paths(paths).unwrap().to_string_lossy().into_owned()),
        ("REAL_CARGO", cargo.to_string_lossy().into_owned()),
        ("AGENTENGINE_EAGER", "on".into()),
    ]);
    game.write(
        "cargo",
        r#"#!/bin/sh
if [ "$1" = build ]; then
    echo "$AGENTENGINE_TURN $*" >> builds
    if [ -e .x/slow ] && [ "$AGENTENGINE_TURN" = spare ]; then
        sleep 30 &
        echo $! > .x/started
        wait
        touch .x/obsolete
    fi
fi
exec "$REAL_CARGO" "$@"
"#,
    );
    fs::set_permissions(root.join("cargo"), fs::Permissions::from_mode(0o755)).unwrap();
    let dir = root.join(".x/eager");
    let read = |file| fs::read_to_string(dir.join(file)).unwrap_or_default();
    let pid = || read("pid").parse::<u32>().ok();
    let answer = || serde_json::from_str::<Value>(&read("answer")).unwrap_or_default();
    let builds = || fs::read_to_string(root.join("builds")).unwrap();
    game.good(&["run", "--bin", "ball", "--no-gpu"]);
    wait_until("the watcher is ready", || pid().is_some());
    let first = pid().unwrap();
    game.good(&["restart"]);
    assert_eq!(pid(), Some(first));
    let slow = |text| {
        game.write(".x/slow", "");
        game.write("src/extra.rs", text);
        let file = root.join(".x/started");
        wait_until("the spare build started", || file.metadata().is_ok_and(|m| m.len() > 0));
        let pid = fs::read_to_string(&file).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_file(root.join(".x/slow")).unwrap();
        pid.trim().to_owned()
    };
    let was_cancelled = |pid: &str| {
        wait_until("the superseded compiler ended", || {
            let out = Command::new("ps").args(["-o", "command=", "-p", pid]).output().unwrap();
            !String::from_utf8_lossy(&out.stdout).contains("sleep 30")
        });
        assert!(!root.join(".x/obsolete").exists(), "the obsolete build ran to completion");
    };
    let obsolete = slow("// one");
    assert!(builds().ends_with("spare build --bin ball --message-format=json\n"));
    let good = "const JUMP: f64 = 3.0";
    let bad = "const JUMP: f64 = \"x\"";
    game.edit("src/main.rs", good, bad);
    wait_until("the error for the new edit", || answer()["success"] == false);
    was_cancelled(&obsolete);
    let before = builds();
    says(&game.bad(5, &["restart"]), &["E0308", "the old game goes on"]);
    assert_eq!(builds(), before, "the error was ready");
    game.edit("src/main.rs", bad, good);
    wait_until("the repair is building", || builds() != before);
    game.good(&["restart"]);
    assert_eq!(builds().lines().count(), before.lines().count() + 1, "waited for exactly one build");
    assert_eq!(pid(), Some(first));
    let obsolete = slow("// two");
    game.good(&["run", "--no-gpu"]);
    was_cancelled(&obsolete);
    // The record of an interrupted watcher can stay. Its lock cannot.
    let obsolete = slow("// three");
    let process = first.to_string();
    let line = Command::new("ps").args(["-ww", "-o", "command=", "-p", &process]).output().unwrap();
    assert!(String::from_utf8_lossy(&line.stdout).contains("agentengine --eager"));
    assert!(Command::new("kill").args(["-9", &process]).status().unwrap().success());
    wait_until("the old watcher lost the lock", || fs::File::open(dir.join("watch")).unwrap().try_lock().is_ok());
    was_cancelled(&obsolete);
    game.good(&["restart"]);
    wait_until("another watcher took over", || pid().is_some_and(|id| id != first));
    // The next caller needs a different build environment. Its watcher must inherit that environment too.
    let previous = pid().unwrap();
    let before = builds();
    game.write("src/extra.rs", "// new options");
    wait_until("a build with the old settings", || builds() != before);
    let before = builds();
    game.more.push(("CARGO_TARGET_DIR", root.join("target").to_string_lossy().into_owned()));
    game.good(&["restart"]);
    assert_ne!(builds(), before, "different settings require a foreground build");
    wait_until("the watcher inherited those settings", || pid().is_some_and(|new| new != previous));
    game.good(&["quit"]);
    wait_until("the watcher ended with the game", || pid().is_none());
    game.more.push(("AGENTENGINE_EAGER", "off".into()));
    game.good(&["run", "--no-gpu"]);
    assert!(!dir.join("game").exists() && pid().is_none());
}
