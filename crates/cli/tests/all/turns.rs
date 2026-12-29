//! `turn`, with a line of its own for each test.
use crate::helper::{Project, finish, says, wait_until};
use std::process::Stdio;

fn project() -> Project {
    let mut project = Project::empty();
    let line = project.root.with_file_name("line").display().to_string();
    // These tests can run in a turn themselves.
    project.more = vec![("AGENTENGINE_TURNS", line), ("AGENTENGINE_FREE_GB", "0".into())];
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

#[test]
fn listing_is_read_only_and_shows_labels_quiet_and_blockers_as_json() {
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::time::Duration;

    let project = project();
    let line = project.root.with_file_name("line");
    let list = || -> serde_json::Value { serde_json::from_str(&project.good(&["turn", "--json"])).unwrap() };
    assert_eq!(list()["jobs"], serde_json::json!([]));
    says(&project.good(&["turn"]), &["nobody builds"]);
    assert!(!line.exists());

    let jobs = line.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let stale = jobs.join("00000000000000000001-1-0");
    fs::write(&stale, "").unwrap();
    fs::write(stale.with_extension("txt"), "stale").unwrap();
    assert!(list()["jobs"].as_array().unwrap().is_empty());
    assert_eq!(fs::read_dir(&jobs).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&line).unwrap().count(), 1);

    let queue = agentengine_turns::Line::at(&line, 4).unwrap();
    let measure = queue.quiet("measure", Duration::from_secs(30), |_| false).unwrap().unwrap();
    let mut child = project
        .command(&["turn", "--", "echo", "--json", "child"])
        .env_remove("AGENTENGINE_TURN")
        .env("AGENTENGINE_WHO", "desk 2")
        .env("AGENTENGINE_FREE_GB", "0")
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let notice = BufReader::new(child.stderr.take().unwrap()).lines().next().unwrap().unwrap();
    says(&notice, &["measures", "begins by itself"]);
    let rows = list();
    let rows = rows["jobs"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["kind"], "quiet");
    assert_eq!(rows[0]["state"], "running");
    assert_eq!(rows[1]["state"], "waiting");
    assert_eq!(rows[1]["who"], "desk 2");
    assert_eq!(rows[1]["waits_for"], serde_json::json!([std::process::id()]));
    says(&project.good(&["turn"]), &["quiet, ", "desk 2", "waits for process"]);
    drop(measure);
    let out = finish(child, &["turn"]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"--json child\n");
}

#[test]
fn both_gate_locks_and_their_waiters_are_visible() {
    use agentengine_turns::Line;
    use std::fs::File;

    let project = project();
    let line = Line::at(&project.root.with_file_name("line"), 4).unwrap();
    let path = project.root.join("agentengine-check.lock");
    let lock = File::create(&path).unwrap();
    let holder = line.gate(false, &path, &lock).unwrap();
    std::thread::scope(|scope| {
        let next = scope.spawn(|| {
            let another = File::open(&path).unwrap();
            let _turn = line.gate(false, &path, &another).unwrap();
        });
        wait_until("the gate waits", || line.jobs().iter().any(|job| job.gate_wait));
        let value: serde_json::Value = serde_json::from_str(&project.good(&["turn", "--json"])).unwrap();
        let pid = std::process::id();
        assert_eq!(value["gates"][0]["holder"], pid);
        assert_eq!(value["gates"][0]["waiters"], serde_json::json!([pid]));
        assert_eq!(value["jobs"][1]["waits_for"], serde_json::json!([pid]));
        assert_eq!(value["jobs"][1]["places"], 0);
        says(&project.good(&["turn"]), &["holds gate lock", "waits for gate lock", "agentengine-check.lock"]);
        drop(holder);
        lock.unlock().unwrap();
        next.join().unwrap();
    });
}

#[test]
fn a_short_turn_warns_and_a_long_turn_refuses_before_the_command_starts() {
    let project = project();
    let run = |kind: &[&str], limit: &str| {
        let words = [&["turn"], kind, &["--", "sh", "-c", "echo started; exit 7"]].concat();
        project.command(&words).env_remove("AGENTENGINE_TURN").env("AGENTENGINE_FREE_GB", limit).output().unwrap()
    };
    let long = run(&["--long"], "10000000");
    assert_eq!(long.status.code(), Some(1));
    assert!(long.stdout.is_empty());
    says(&String::from_utf8(long.stderr).unwrap(), &["GB are free", "long job needs 10000000 GB", "free space"]);
    assert!(!project.root.with_file_name("line").exists());
    let short = run(&[], "10000000");
    assert_eq!(short.status.code(), Some(7));
    assert_eq!(short.stdout, b"started\n");
    says(&String::from_utf8(short.stderr).unwrap(), &["warning:", "GB are free"]);
    let off = run(&["--long"], "0");
    assert_eq!(off.status.code(), Some(7));
    assert_eq!(off.stdout, b"started\n");
    assert!(off.stderr.is_empty());
    for bad in ["-1", "NaN", "inf", "bad"] {
        let out = run(&["--long"], bad);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        says(&String::from_utf8(out.stderr).unwrap(), &["AGENTENGINE_FREE_GB"]);
    }
}

fn disk_fills_during_quiet(kind: &[&str]) -> std::process::Output {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let project = project();
    let folder = project.root.join("nested");
    fs::create_dir(&folder).unwrap();
    let line = agentengine_turns::Line::at(&folder.join("line"), 4).unwrap();
    let quiet = line.quiet("measure", Duration::from_secs(30), |_| false).unwrap().unwrap();
    let script = r#"#!/bin/sh
if [ -f full ]; then free=1000; else free=41943040; fi
printf 'header\ndisk 50000000 5000 %s 10%% /\n' "$free"
"#;
    project.write("df", script);
    fs::set_permissions(project.root.join("df"), fs::Permissions::from_mode(0o755)).unwrap();
    let words = [&["-C", "nested", "turn"], kind, &["--", "sh", "-c", "echo started; exit 7"]].concat();
    let mut command = project.command(&words);
    let path = std::env::var_os("PATH").unwrap();
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_agentengine")).parent().unwrap();
    let first = [project.root.clone(), bin.to_owned()];
    let path = std::env::join_paths(first.into_iter().chain(std::env::split_paths(&path))).unwrap();
    command.env("PATH", path).env_remove("AGENTENGINE_TURN").env("AGENTENGINE_TURNS", "line");
    let child =
        command.env_remove("AGENTENGINE_FREE_GB").stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    wait_until("the job waits for quiet", || line.jobs().len() == 2);
    let rows = project.command(&["-C", "nested", "turn", "--json"]).env("AGENTENGINE_TURNS", "line").output().unwrap();
    let value: serde_json::Value = serde_json::from_slice(&rows.stdout).unwrap();
    assert_eq!(value["jobs"][1]["state"], "waiting");
    fs::write(folder.join("full"), "").unwrap();
    drop(quiet);
    let result = finish(child, &["turn"]);
    assert!(line.jobs().is_empty());
    result
}

#[test]
fn a_long_turn_checks_again_when_an_earlier_job_fills_the_disk() {
    let result = disk_fills_during_quiet(&["--long"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    says(&String::from_utf8(result.stderr).unwrap(), &["measures", "GB are free", "long job needs 15 GB"]);
}

#[test]
fn a_short_turn_warns_if_the_disk_fills_while_it_waits_for_quiet() {
    let result = disk_fills_during_quiet(&[]);
    assert_eq!(result.status.code(), Some(7));
    assert_eq!(result.stdout, b"started\n");
    let text = String::from_utf8(result.stderr).unwrap();
    says(&text, &["measures", "warning:", "GB are free"]);
    assert_eq!(text.matches("warning:").count(), 1);
}

#[test]
fn a_measurement_reports_waits_and_does_not_run_clock_samples_after_expiry() {
    let project = project();
    let out = project
        .command(&["turn", "--quiet", "--for", "1ms", "--", "sh", "-c", "echo measured; exit 7"])
        .env_remove("AGENTENGINE_TURN")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(out.stdout, b"measured\n");
    says(&String::from_utf8(out.stderr).unwrap(), &["other jobs waited 0.000 s", "clock: too little quiet"]);
}
