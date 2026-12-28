//! `turn`, with a line of its own for each test.
use crate::helper::{Project, finish, says, wait_until};
use std::process::Stdio;

fn project() -> Project {
    let mut project = Project::empty();
    let line = project.root.with_file_name("line").display().to_string();
    // These tests can run in a turn themselves.
    project.more = vec![("AGENTENGINE_TURNS", line)];
    project
}

#[test]
fn timing_a_test_keeps_its_output_arguments_and_exit_code() {
    let project = project();
    let run = ["sh", "-c", "echo \"$1\"; exit 7", "test", "two words"];
    let plain = project.bad(7, &[&["turn", "--tests"][..], &run].concat());
    assert_eq!(plain, "two words\n");
    let timed = project.bad(7, &[&["turn", "--tests", "--time"][..], &run].concat());
    says(&timed, &["two words\n", "program ", " s  sh\n"]);
    says(&project.bad(2, &["turn", "--tests", "--time"]), &["missing test program"]);
}

#[test]
fn a_command_has_its_own_answer() {
    let project = project();
    let mut turn = project.command(&["turn", "--", "sh", "-c", "echo $RUST_TEST_THREADS $CARGO_MAKEFLAGS; exit 7"]);
    let turn =
        turn.env_remove("AGENTENGINE_TURN").env_remove("CARGO_MAKEFLAGS").stdout(Stdio::piped()).spawn().unwrap();
    let out = finish(turn, &["turn"]);
    assert_eq!(out.status.code(), Some(7));
    says(&String::from_utf8(out.stdout).unwrap(), &["--jobserver-auth=fifo:"]);
    // What nobody waits for outlives the turn in which it was started, and has one of its own.
    let mut spare = project.command(&["turn", "--spare", "--", "sh", "-c", "echo $AGENTENGINE_TURN $CARGO_MAKEFLAGS"]);
    let spare = spare.env("AGENTENGINE_TURN", "long").env_remove("CARGO_MAKEFLAGS").stdout(Stdio::piped()).spawn();
    let out = finish(spare.unwrap(), &["turn"]);
    says(&String::from_utf8(out.stdout).unwrap(), &["spare -j --jobserver-fds=fifo:"]);
    // Its words are its own, also those that this program knows.
    for words in [&["turn", "--", "echo"][..], &["turn", "echo"], &["-C", ".", "turn", "--long", "echo"]] {
        let said = project.good(&[words, &["fmt", "--all", "--json", "-C", "there", "--lines", "5"]].concat());
        assert!(said.ends_with("fmt --all --json -C there --lines 5\n"), "{words:?}: {said}");
    }
    says(&project.bad(2, &["turn", "--lng", "ls"]), &["no option `--lng`", "`agentengine turn --long -- cargo test"]);
    says(&project.bad(2, &["turn", "there-is-no-such-program"]), &["there is no `there-is-no-such-program`"]);
    says(&project.good(&["turn"]), &["nobody builds or tests in turns"]);
}

#[test]
fn who_waits_says_for_whom_and_comes_when_that_one_is_killed() {
    let project = project();
    let long = |script: &str| {
        let mut command = project.command(&["turn", "--long", "--", "sh", "-c", script]);
        command.env_remove("AGENTENGINE_TURN").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    };
    let jobs = || project.good(&["turn"]);
    let running = |count| jobs().matches(": long, ").count() == count;
    // They end by themselves when this test does not come to its end. The second starts later, or it can come first.
    let first = long("read a; sleep 60");
    wait_until("the first runs", || running(1));
    let mut held = [first, long("sleep 60")];
    wait_until("both run", || running(2));
    // The processors are not free, so nobody else may begin.
    let all = std::thread::available_parallelism().unwrap().get();
    let mut places = agentengine_turns::Line::at(&project.root.with_file_name("line"), all).unwrap().places();
    places.take(usize::MAX, true, 0);
    let next = long("echo it runs");
    wait_until("the third waits", || jobs().contains(": long, waits"));
    held[1].kill().unwrap();
    held[1].wait().unwrap();
    let out = finish(next, &["turn"]);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "it runs\n");
    says(
        &String::from_utf8(out.stderr).unwrap(),
        &["waits for its turn", "`sh -c read a; sleep 60` in ball", "`sh -c sleep 60`"],
    );
    held[0].kill().unwrap();
    held[0].wait().unwrap();
}

/// Apple's python3 sets variables that the build scripts of C libraries watch.
#[cfg(target_os = "macos")]
#[test]
fn cargo_does_not_see_through_whom_it_was_called() {
    use std::os::unix::fs::PermissionsExt;
    let project = project();
    let tell = "#!/bin/sh\necho \"$1: ${SDKROOT-none} ${CPATH-none} ${LIBRARY_PATH-none}\"\n";
    for name in ["cargo", "other"] {
        project.write(name, tell);
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(project.root.join(name), mode).unwrap();
    }
    let call = "import subprocess, sys; sys.exit(subprocess.run(sys.argv[1:]).returncode)";
    let said = |sdk: Option<&str>, name: &str| {
        let ours = project.command(&["turn", "--", &project.root.join(name).to_string_lossy(), "a"]);
        let mut command = std::process::Command::new("/usr/bin/python3");
        command.args(["-c", call, env!("CARGO_BIN_EXE_agentengine")]).args(ours.get_args()).current_dir(&project.root);
        command.envs(ours.get_envs().filter_map(|(key, value)| Some((key, value?))));
        command.env_remove("SDKROOT").env_remove("CPATH").env_remove("LIBRARY_PATH");
        command.envs(sdk.map(|sdk| ("SDKROOT", sdk)));
        String::from_utf8(command.output().unwrap().stdout).unwrap()
    };
    assert_eq!(said(None, "cargo"), "a: none none none\n");
    // Another program gets what the caller has, and so does cargo with an SDK that somebody has chosen.
    says(&said(None, "other"), &["a: /", ".sdk /usr/local/include /usr/local/lib\n"]);
    says(&said(Some("/there/is/none.sdk"), "cargo"), &["a: /there/is/none.sdk "]);
}
