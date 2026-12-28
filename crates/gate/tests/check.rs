//! `check` in a small repository with an origin of its own.
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;

fn git(folder: &Path, words: &str) {
    let who = ["-c", "user.name=test", "-c", "user.email=test@localhost", "-c", "commit.gpgsign=false"];
    let out = Command::new("git").current_dir(folder).args(who).args(words.split(' ')).output().unwrap();
    assert!(out.status.success(), "git {words}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The exit code, and all that it said.
fn check(folder: &Path, words: &[&str]) -> (i32, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agentengine-gate"));
    command.arg("check").args(words).current_dir(folder);
    let out = command.env("CARGO_NET_OFFLINE", "true").env("AGENTENGINE_TURNS", "off").output().unwrap();
    let said = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(said).unwrap())
}

#[test]
fn a_branch_is_checked_as_it_will_be_on_main() {
    let root = tempdir().unwrap();
    let repo = root.path().join("game");
    let write = |name: &str, text: &str| {
        let path = repo.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("Cargo.toml", "[workspace]\nmembers = ['one', 'two']\nresolver = '3'\n");
    write(".gitignore", "target\n");
    write("one/Cargo.toml", "[package]\nname = 'one'\nversion = '0.1.0'\nedition = '2024'\n");
    write("one/src/lib.rs", "pub fn value() -> u32 {\n    7\n}\n");
    let two =
        "[package]\nname = 'two'\nversion = '0.1.0'\nedition = '2024'\n[dependencies]\none = { path = '../one' }\n";
    write("two/Cargo.toml", two);
    write("two/src/lib.rs", "#[test]\nfn seven() {\n    assert_eq!(one::value(), 7);\n}\n");
    write("notes.md", "first\n");
    git(root.path(), "init --quiet --bare origin");
    git(root.path(), "init --quiet --initial-branch=main game");
    let done = Command::new("cargo").args(["generate-lockfile", "--offline"]).current_dir(&repo).status().unwrap();
    assert!(done.success());
    git(&repo, "add .");
    git(&repo, "commit --quiet -m first");
    git(&repo, "remote add origin ../origin");
    git(&repo, "push --quiet origin main");

    // Nothing is built for a document, and what is not committed is only told.
    git(&repo, "checkout --quiet -b work");
    write("notes.md", "second\n");
    git(&repo, "commit --quiet -am notes");
    write("one/src/lib.rs", "this is no code");
    let (code, said) = check(&repo, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Only the format") && said.contains("1 files") && !said.contains("clippy"), "{said}");

    // The package that uses the changed one fails. `main` has gone on meanwhile, and nobody has to rebase for that.
    write("one/src/lib.rs", "pub fn value() -> u32 {\n    8\n}\n");
    git(&repo, "commit --quiet -am eight");
    git(&repo, "checkout --quiet main");
    write("two/src/lib.rs", "#[test]\nfn eight_after_all() {\n    assert_eq!(one::value(), 9);\n}\n");
    git(&repo, "commit --quiet -am nine");
    git(&repo, "push --quiet origin main");
    git(&repo, "checkout --quiet work");
    let (code, said) = check(&repo, &[]);
    assert_eq!(code, 1, "{said}");
    for part in ["tests of one, two", "ok      fmt", "ok      clippy", "FAILED  tests", "eight_after_all"] {
        assert!(said.contains(part), "`{part}` is missing in {said}");
    }
    assert!(repo.join("target/check/tests.log").is_file());

    // The one who asks goes on to another branch meanwhile. The answer names the commit that was checked.
    let leaves = "#[test]
fn leaves() {
    let mut git = std::process::Command::new(\"git\");
    git.args([\"-C\", \"../../game\", \"checkout\", \"--quiet\", \"main\"]);
    assert!(git.status().unwrap().success());
}
";
    write("one/src/lib.rs", &format!("pub fn value() -> u32 {{\n    9\n}}\n\n{leaves}"));
    git(&repo, "commit --quiet -am nine");
    let checked = Command::new("git").args(["rev-parse", "--short=8", "HEAD"]).current_dir(&repo).output().unwrap();
    let checked = String::from_utf8(checked.stdout).unwrap();
    let (code, said) = check(&repo, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains(&format!("{} on `main`", checked.trim())), "{said}");
    assert!(said.contains("no full check"), "{said}");

    write("one/src/lib.rs", "pub fn value() -> u32 {\n    10\n}\n");
    git(&repo, "commit --quiet -am ten");
    git(&repo, "push --quiet origin main");
    git(&repo, "checkout --quiet work");
    let (code, said) = check(&repo, &[]);
    assert_eq!(code, 2, "{said}");
    assert!(said.contains("both sides changed one/src/lib.rs"), "{said}");
    assert_eq!(check(&repo, &["--ful"]).0, 2);
}

#[test]
fn a_standalone_gate_protects_the_checkout_while_waiting_and_running_tests() {
    use agentengine_turns::Line;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;

    let root = tempdir().unwrap();
    let repo = root.path().join("repo");
    let linked = root.path().join("linked");
    git(root.path(), "init --quiet --initial-branch=main repo");
    git(&repo, "commit --quiet --allow-empty -m first");
    git(&repo, "worktree add -q -b topic ../linked");
    fs::write(linked.join("Cargo.toml"), "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n").unwrap();
    fs::create_dir(linked.join("src")).unwrap();
    fs::write(
        linked.join("src/lib.rs"),
        r#"#[test]
fn held_after_cargo_exits() {
    let marker = std::fs::File::open(".git").unwrap();
    assert!(matches!(marker.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
}
"#,
    )
    .unwrap();
    let marker = fs::File::open(linked.join(".git")).unwrap();
    let line = Line::at(&root.path().join("line"), 4).unwrap();
    let quiet = line.quiet("measure", Duration::from_secs(30), |_| false).unwrap().unwrap();
    let mut gate = Command::new(env!("CARGO_BIN_EXE_agentengine-gate"))
        .current_dir(&linked)
        .env("CARGO_NET_OFFLINE", "true")
        .env("AGENTENGINE_TURNS", line.folder())
        .env_remove("AGENTENGINE_TURN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(gate.stderr.take().unwrap()).lines();
    let waiting = said.next().unwrap().unwrap();
    let held = matches!(marker.try_lock(), Err(fs::TryLockError::WouldBlock));
    drop(quiet);
    let output = gate.wait_with_output().unwrap();
    let error = said.collect::<std::io::Result<Vec<_>>>().unwrap().join("\n");
    assert!(waiting.contains("measures") && held, "{waiting}, {error}");
    assert!(output.status.success(), "{output:?}, {error}");
    assert!(String::from_utf8(output.stdout).unwrap().contains("held_after_cargo_exits ... ok"));
    marker.try_lock().unwrap();
}

#[test]
fn a_check_waiting_for_the_lock_does_not_hold_back_a_measurement() {
    use agentengine_turns::{Kind, Line, State};
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;

    let root = tempdir().unwrap();
    let repo = root.path().join("repo");
    git(root.path(), "init --quiet --initial-branch=main repo");
    git(&repo, "commit --quiet --allow-empty -m first");
    git(&repo, "remote add origin ../absent");
    let line = Line::at(&root.path().join("line"), 4).unwrap();
    for full in [false, true] {
        let file = if full { "agentengine-full.lock" } else { "agentengine-check.lock" };
        let path = repo.join(".git").join(file);
        let lock = fs::File::create(&path).unwrap();
        lock.lock().unwrap();
        let mut check = Command::new(env!("CARGO_BIN_EXE_agentengine-gate"))
            .current_dir(&repo)
            .arg("check")
            .args(full.then_some("--full"))
            .env("AGENTENGINE_TURNS", line.folder())
            .env_remove("AGENTENGINE_TURN")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(check.stderr.take().unwrap()).lines();
        assert!(said.next().unwrap().unwrap().contains("Waiting for another"));
        let jobs = line.jobs();
        assert_eq!(jobs.len(), 1);
        let job = &jobs[0];
        assert_eq!((job.process, job.state, job.places), (check.id(), State::Waits, 0));
        assert!(job.gate_wait && job.gate.as_ref().unwrap().ends_with(file));
        assert_eq!(job.kind, if full { Kind::Long } else { Kind::Short });
        let quiet = line.quiet("measure", Duration::from_secs(10), |_| false).unwrap().unwrap();
        lock.unlock().unwrap();
        // It now holds the gate lock, but still has to wait for the running measurement.
        assert!(said.next().unwrap().unwrap().contains("measures"));
        let jobs = line.jobs();
        let job = jobs.iter().find(|job| job.process == check.id()).unwrap();
        assert!(!job.gate_wait && job.state == State::Waits && job.places == 0);
        assert_eq!(job.waits_for(&jobs)[0].what, "measure");
        drop(quiet);
        // The intentionally absent local origin stops it before it builds anything.
        assert!(!check.wait().unwrap().success());
        assert!(line.jobs().is_empty());
        lock.try_lock().unwrap();
    }
}

#[test]
fn a_switch_during_quiet_does_not_change_the_commit_being_checked() {
    use agentengine_turns::Line;
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::Duration;

    let root = tempdir().unwrap();
    let repo = root.path().join("repo");
    git(root.path(), "init --quiet --initial-branch=main repo");
    git(&repo, "remote add origin .");
    let change = |what: &str| {
        fs::write(repo.join("notes"), what).unwrap();
        git(&repo, "add notes");
        git(&repo, "commit --quiet -m change");
    };
    change("base");
    git(&repo, "branch topic");
    change("main");
    git(&repo, "switch --quiet topic");
    change("topic");
    let line = Line::at(&root.path().join("line"), 4).unwrap();
    let quiet = line.quiet("measure", Duration::from_secs(30), |_| false).unwrap().unwrap();
    let mut check = Command::new(env!("CARGO_BIN_EXE_agentengine-gate"))
        .current_dir(&repo)
        .arg("check")
        .env("AGENTENGINE_TURNS", line.folder())
        .env_remove("AGENTENGINE_TURN")
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(check.stderr.take().unwrap()).lines();
    assert!(said.next().unwrap().unwrap().contains("measures"));
    git(&repo, "switch --quiet main");
    drop(quiet);
    // The requested topic conflicts with main. Checking the new HEAD would report success.
    let result = check.wait_with_output().unwrap();
    let error = said.collect::<std::io::Result<Vec<_>>>().unwrap().join("\n");
    assert_eq!(result.status.code(), Some(2), "{result:?}, {error}");
    assert!(error.contains("both sides changed notes"), "{error}");
}
