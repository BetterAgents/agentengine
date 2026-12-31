//! `tools/plan-checks.sh` with a GitHub that a few files play. It asks the gate for the tests since which commit.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{TempDir, tempdir};

/// `main` with the commits `zero`, `one` and `two`, and a pull request that was checked on top of `one`.
struct Repository {
    root: TempDir,
    one: String,
    two: String,
    checked: String,
}

fn git(folder: &Path, words: &str) -> String {
    let who = ["-c", "user.name=test", "-c", "user.email=test@localhost", "-c", "commit.gpgsign=false"];
    let out = Command::new("git").current_dir(folder).args(who).args(words.split(' ')).output().unwrap();
    assert!(out.status.success(), "git {words}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

impl Repository {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let origin = root.path().join("origin");
        git(root.path(), "init --quiet --initial-branch=main origin");
        git(&origin, "config uploadpack.allowAnySHA1InWant true");
        let commit = |name: &str| {
            git(&origin, &format!("commit --quiet --allow-empty -m {name}"));
            git(&origin, "rev-parse HEAD")
        };
        let (_, one) = (commit("zero"), commit("one"));
        git(&origin, "checkout --quiet -b work");
        commit("work");
        git(&origin, "checkout --quiet --detach main");
        git(&origin, "merge --quiet --no-ff -m merge work");
        let checked = git(&origin, "rev-parse HEAD");
        git(&origin, "checkout --quiet main");
        let two = commit("two");
        git(root.path(), "clone --quiet origin here");
        // What GitHub answers. A missing file is a failed request.
        let gh = "#!/bin/sh\ncase \"$2\" in\n*event=push*) f=green ;;\n*event=pull_request*) f=run ;;\n*/jobs*) f=checked ;;\n\
                  */commits/*/pulls) f=number ;;\n*/pulls/*) f=head ;;\nesac\ncat \"$ANSWERS/$f\"\n";
        let repository = Self { root, one, two, checked };
        for (name, text) in [("gh", gh), ("gate", "#!/bin/sh\necho \"$@\"\n")] {
            fs::create_dir_all(repository.path("bin")).unwrap();
            fs::write(repository.path("bin").join(name), text).unwrap();
            fs::set_permissions(repository.path("bin").join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir(repository.path("answers")).unwrap();
        repository.answer("green", &repository.one);
        repository.answer("run", "7");
        repository.answer("checked", &repository.checked);
        repository.answer("number", "12");
        repository.answer("head", "abc");
        repository
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn answer(&self, name: &str, text: &str) {
        fs::write(self.path("answers").join(name), format!("{text}\n")).unwrap();
    }

    /// The words for the gate.
    fn asks(&self, event: &str) -> String {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/plan-checks.sh");
        let paths = std::env::join_paths(
            [self.path("bin")].into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        );
        let out = Command::new("bash")
            .arg(script)
            .current_dir(self.path("here"))
            .env("PATH", paths.unwrap())
            .env("ANSWERS", self.path("answers"))
            .env("GATE", self.path("bin").join("gate"))
            .env("GITHUB_REPOSITORY", "someone/engine")
            .env("GITHUB_EVENT_NAME", event)
            .env("GITHUB_SHA", &self.two)
            .env("GITHUB_REF", "refs/heads/gh-readonly-queue/main/pr-12-0123")
            .env("BEFORE", &self.one)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
}

#[test]
fn a_pull_request_is_checked_against_main() {
    assert_eq!(Repository::new().asks("pull_request"), "jobs HEAD^1");
    assert_eq!(Repository::new().asks("workflow_dispatch"), "jobs HEAD^1 --main");
}

#[test]
fn the_queue_leaves_out_what_the_pull_request_has_run() {
    let all = Repository::new();
    assert_eq!(all.asks("merge_group"), format!("jobs HEAD^1 --queue --tested {}", all.checked));
    // No run that has passed, a run of an older kind without a commit, a commit that is gone, and a failed request.
    for (name, text) in [("run", ""), ("checked", ""), ("checked", "0123456789012345678901234567890123456789")] {
        let all = Repository::new();
        all.answer(name, text);
        assert_eq!(all.asks("merge_group"), "jobs HEAD^1 --queue", "{name} {text}");
    }
    let all = Repository::new();
    fs::remove_file(all.path("answers/head")).unwrap();
    assert_eq!(all.asks("merge_group"), "jobs HEAD^1 --queue");
}

#[test]
fn main_checks_everything_since_it_last_passed() {
    let all = Repository::new();
    assert_eq!(all.asks("push"), format!("jobs {} --main --tested {}", all.one, all.checked));
    // `one` was broken or not checked yet. The pull request on top of it says nothing about what broke there.
    let zero = git(&all.path("origin"), &format!("rev-parse {}^1", all.one));
    all.answer("green", &zero);
    assert_eq!(all.asks("push"), format!("jobs {zero} --main"));
    // Without a commit that has passed, at least the last merge.
    all.answer("green", "");
    all.answer("number", "");
    assert_eq!(all.asks("push"), format!("jobs {} --main", all.one));
    fs::remove_file(all.path("answers/green")).unwrap();
    assert_eq!(all.asks("push"), format!("jobs {} --main", all.one));
}
