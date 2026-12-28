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
