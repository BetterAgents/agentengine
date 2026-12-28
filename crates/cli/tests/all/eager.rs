//! Build one real game. The wrapper records which invocations of cargo did the work.
use crate::helper::{Project, says, wait_until};
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Execute the actual command from each project file. The shell and its client do not share
/// the build's working directory or environment, and the game may have been started over MCP.
fn edit_hooks(root: &Path, expected: &str) {
    let cli = Path::new(env!("CARGO_BIN_EXE_agentengine")).parent().unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths([cli.to_owned()].into_iter().chain(std::env::split_paths(&path))).unwrap();
    for file in [".codex/hooks.json", ".claude/settings.json", ".cursor/hooks.json"] {
        let config: Value = serde_json::from_slice(&fs::read(root.join(file)).unwrap()).unwrap();
        let cursor = file.starts_with(".cursor");
        let hooks = &config["hooks"];
        let handler = if cursor { &hooks["postToolUse"][0] } else { &hooks["PostToolUse"][0]["hooks"][0] };
        let out = Command::new("sh")
            .args(["-c", handler["command"].as_str().unwrap()])
            .current_dir(if cursor { root.to_owned() } else { root.join("src") })
            .env("PATH", &path)
            .env("SHLVL", "27")
            .env("CLAUDE_PROJECT_DIR", root)
            .env("AGENTENGINE_EAGER", "on")
            .env_remove("AGENTENGINE_GAME")
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        if cursor {
            assert_eq!(value["additional_context"], expected);
        } else {
            assert_eq!(value["hookSpecificOutput"]["hookEventName"], "PostToolUse");
            assert_eq!(value["hookSpecificOutput"]["additionalContext"], expected);
        }
    }
}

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
        ("AGENTENGINE_TURNS", root.with_file_name("line").display().to_string()),
        ("AGENTENGINE_RELAY", "first".into()),
    ]);
    fs::create_dir_all(root.join(".x")).unwrap();
    game.write("CREDITS.md", "before");
    game.write("choice.txt", "3");
    game.edit(
        "src/main.rs",
        "fn main() -> ExitCode {",
        r#"fn main() -> ExitCode {
    let choice: u8 = include!("../choice.txt");
    let credits = include_str!("../CREDITS.md");
    let relay = option_env!("AGENTENGINE_RELAY").unwrap();
    std::fs::write(".x/compiled", format!("{choice} {credits} {relay}")).unwrap();"#,
    );
    let compiled = || fs::read_to_string(root.join(".x/compiled")).unwrap();
    game.write(
        "cargo",
        r#"#!/bin/sh
if [ "$1" = build ]; then
    echo "$AGENTENGINE_TURN $*" >> .x/builds
    if [ -e .x/reply ]; then
        if [ "$AGENTENGINE_TURN" = spare ]; then cat .x/reply; exit 0; fi
        if [ -e .x/eager/job ]; then echo "error: checked while warming" >&2; fi
        exit 1
    fi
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
    let builds = || fs::read_to_string(root.join(".x/builds")).unwrap();
    game.good(&["mcp", "--setup"]);
    assert!(game.good(&["hook"]).is_empty());
    game.good(&["run", "--bin", "ball", "--no-gpu"]);
    wait_until("the watcher is ready", || pid().is_some());
    let first = pid().unwrap();
    assert_eq!(compiled(), "3 before first");
    game.good(&["restart"]);
    assert_eq!(pid(), Some(first));
    let slow = |game: &Project, text: &str| {
        game.write(".x/slow", "");
        game.write("src/extra.rs", text);
        let file = root.join(".x/started");
        wait_until("the spare build started despite unrelated writes", || {
            game.write("events.log", "another line");
            file.metadata().is_ok_and(|m| m.len() > 0)
        });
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
    let obsolete = slow(&game, "// one");
    assert!(game.good(&["hook", "--timeout", "40ms"]).is_empty());
    assert!(builds().ends_with("spare build --bin ball --message-format=json\n"));
    let good = "const JUMP: f64 = 3.0";
    let bad = "const JUMP: f64 = \"x\"";
    game.edit("src/main.rs", good, bad);
    wait_until("the error for the new edit", || answer()["success"] == false);
    was_cancelled(&obsolete);
    let before = builds();
    let error = game.good(&["hook"]);
    says(&error, &["1 error in the build", "error[E0308] src/main.rs:", "mismatched types"]);
    edit_hooks(&root, error.trim());
    assert!(game.good(&["hook", "--game", "another"]).is_empty());
    assert!(game.good(&["hook", "--timeout", "0"]).is_empty());
    assert_eq!(before, builds(), "an edit hook never starts or consumes a build");
    says(&game.bad(5, &["restart"]), &["E0308", "the old game goes on"]);
    assert_eq!(builds().lines().count(), before.lines().count() + 1, "Cargo checks the failure");
    let before = builds();
    game.edit("src/main.rs", bad, good);
    assert!(game.good(&["hook", "claude", "--timeout", "50ms"]).is_empty());
    wait_until("the repair is building", || builds() != before);
    game.good(&["restart"]);
    assert_eq!(builds().lines().count(), before.lines().count() + 2, "one spare build and a Cargo check");
    assert_eq!(answer()["success"], true, "the spare build finished before restart");
    assert_eq!(pid(), Some(first));

    // Neither of these files is in src. Cargo must notice a change after a successful build,
    // and a repair after a compiler error, even if there was no new notification.
    let spare = |text: &str| {
        let previous = answer()["id"].clone();
        game.write("src/extra.rs", text);
        wait_until("the next answer", || {
            let now = answer();
            now["id"].is_string() && now["id"] != previous
        });
    };
    spare("// before a change in credits");
    assert_eq!(answer()["success"], true);
    assert!(game.good(&["hook", "cursor"]).is_empty());
    game.write("CREDITS.md", "after");
    game.good(&["restart"]);
    assert_eq!(compiled(), "3 after first");
    game.write("choice.txt", "false");
    spare("// before a repair outside src");
    assert_eq!(answer()["success"], false);
    says(&game.good(&["hook"]), &["error[E0308]", "choice.txt"]);
    game.write("choice.txt", "4");
    assert!(game.good(&["hook"]).is_empty());
    game.good(&["restart"]);
    assert_eq!(compiled(), "4 after first");
    // A new external include missed by both the last good .d and the file watcher.
    game.edit("src/main.rs", "../choice.txt", "../../unseen.txt");
    spare("// missing input");
    assert_eq!(answer()["success"], false);
    let unseen = root.parent().unwrap().join("unseen.txt");
    fs::write(&unseen, "false").unwrap();
    assert!(game.good(&["hook"]).is_empty());
    // The compiler now sees the file and writes dep-info, but it was never stamped before this build.
    spare("// new input");
    assert_eq!(answer()["success"], false);
    fs::write(&unseen, "4").unwrap();
    assert!(game.good(&["hook"]).is_empty());
    game.edit("src/main.rs", "../../unseen.txt", "../choice.txt");
    game.edit("src/main.rs", good, "const JUMP: f64 = ");
    spare("// syntax error");
    says(&game.good(&["hook"]), &["src/main.rs", "expected expression"]);
    game.edit("src/main.rs", "const JUMP: f64 = ;", &format!("{good};"));
    assert!(game.good(&["hook", "codex", "--timeout", "50ms"]).is_empty());
    spare("// before an environment change");
    assert_eq!(answer()["success"], true);
    game.more.push(("AGENTENGINE_RELAY", "second".into()));
    game.good(&["restart"]);
    assert_eq!(compiled(), "4 after second");
    wait_until("the watcher took the new environment", || pid().is_some_and(|id| id != first));
    let first = pid().unwrap();
    let obsolete = slow(&game, "// two");
    game.good(&["run", "--no-gpu"]);
    was_cancelled(&obsolete);
    // The record of an interrupted watcher can stay. Its lock cannot.
    let obsolete = slow(&game, "// three");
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
    #[cfg(target_os = "macos")]
    recheck_while_warming(&game);
    game.good(&["quit"]);
    wait_until("the watcher ended with the game", || pid().is_none());
    game.more.push(("AGENTENGINE_EAGER", "off".into()));
    game.good(&["run", "--no-gpu"]);
    assert!(!dir.join("game").exists() && pid().is_none());
}

/// Stand in for Cargo and a slow first launch. The matching foreground Cargo must run while the
/// launch is still alive. Its failure must stop that launch and leave the game alone.
#[cfg(target_os = "macos")]
fn recheck_while_warming(game: &Project) {
    use serde_json::json;
    let root = &game.root;
    let original = fs::read_to_string(root.join("src/main.rs")).unwrap();
    game.write(".x/slow-start", "#!/bin/sh\necho \"$*\" >> .x/attempted\nexec sleep 30\n");
    let exe = root.join(".x/slow-start");
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    let target = json!({"kind":["bin"], "name":"ball", "src_path":root.join("src/main.rs")});
    let reply = format!(
        r#"{{"reason":"compiler-artifact","target":{{"name":"agentengine_game"}}}}
{{"reason":"compiler-artifact","target":{target},"executable":{},"manifest_path":{}}}
"#,
        json!(exe),
        json!(root.join("Cargo.toml"))
    );
    game.write(".x/reply", &reply);
    game.write("src/main.rs", include_str!("../../templates/common/src/main.rs"));
    let attempted = root.join(".x/attempted");
    wait_until("the first launch started", || attempted.metadata().is_ok_and(|m| m.len() > 0));
    says(&game.bad(5, &["restart"]), &["checked while warming", "the old game goes on"]);
    assert!(!root.join(".x/eager/job").exists());
    wait_until("the failed check ended the launch", || {
        fs::File::open(root.join(".x/eager/worker")).unwrap().try_lock().is_ok()
    });
    assert_eq!(fs::read_to_string(attempted).unwrap(), "--help --agentengine-warm\n");
    fs::remove_file(root.join(".x/reply")).unwrap();
    game.write("src/main.rs", &original);
}
