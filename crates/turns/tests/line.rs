//! Several jobs in one line, in a folder of its own.
use agentengine_turns::{Kind, Line, State, Turn};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::{
    fs::File,
    io::{Read, Write},
};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        Self(folder)
    }
    fn line(&self, all: usize) -> Line {
        Line::at(&self.0, all).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[track_caller]
fn wait_until(what: &str, mut so: impl FnMut() -> bool) {
    let began = Instant::now();
    while !so() {
        assert!(began.elapsed() < Duration::from_secs(30), "waited in vain: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn long(line: &Line, what: &str) -> Turn {
    line.long(what, |_| true).unwrap().unwrap()
}

#[test]
fn cleanup_excludes_commands_but_git_can_still_read_the_marker() {
    use agentengine_turns::{cleaning, using};
    use std::fs;
    let folder = Folder::new("checkout");
    let nested = folder.0.join("src");
    fs::create_dir_all(&nested).unwrap();
    let marker = folder.0.join(".git");
    fs::write(&marker, "gitdir: elsewhere\n").unwrap();
    let first = using(&nested).unwrap();
    let second = using(&folder.0).unwrap();
    drop(first);
    assert!(cleaning(&folder.0).is_err());
    drop(second);
    let lock = cleaning(&folder.0).unwrap();
    assert_eq!(fs::read_to_string(marker).unwrap(), "gitdir: elsewhere\n");
    assert!(using(&nested).is_err());
    drop(lock);
    assert!(!using(&nested).unwrap().is_empty());
}

#[test]
fn long_jobs_run_two_at_a_time_and_nobody_is_overtaken() {
    let folder = Folder::new("order");
    let line = folder.line(4);
    let mut held = vec![long(&line, "a"), long(&line, "b")];
    // With free processors the next one would begin.
    let mut busy = line.places();
    busy.take(9, true, 0);
    // Somebody who gives up is not in the way later.
    assert!(line.long("c", |before| before.len() < 2).unwrap().is_none());
    let (came, comes) = channel();
    std::thread::scope(|scope| {
        for (i, name) in ["d", "e"].into_iter().enumerate() {
            let (came, line) = (came.clone(), &line);
            scope.spawn(move || {
                let turn = long(line, name);
                came.send(name).unwrap();
                drop(turn);
            });
            wait_until("it is in the line", || {
                line.jobs().iter().filter(|job| job.state == State::Waits).count() == i + 1
            });
        }
        // A short one does not care.
        drop(line.short("s").unwrap());
        assert!(comes.try_recv().is_err());
        held.pop();
        assert_eq!([comes.recv().unwrap(), comes.recv().unwrap()], ["d", "e"]);
    });
    assert_eq!(line.jobs().iter().map(|job| job.what.as_str()).collect::<Vec<_>>(), ["a"]);
}

/// What cargo does with its tokens: take one for each job, and write it back.
#[cfg(unix)]
struct Cargo(File);

#[cfg(unix)]
impl Cargo {
    fn new(turn: &Turn) -> Self {
        let mut command = Command::new("cargo");
        turn.equip(&mut command);
        let flags = command.get_envs().find(|(name, _)| *name == "CARGO_MAKEFLAGS").unwrap().1.unwrap();
        let path = flags.to_str().unwrap().rsplit_once("fifo:").unwrap().1.to_owned();
        Self(File::options().read(true).write(true).open(path).unwrap())
    }
    /// Waits for as many tokens.
    fn take(&mut self, count: usize) {
        self.0.read_exact(&mut vec![0; count]).unwrap();
    }
    fn give(&mut self, count: usize) {
        self.0.write_all(&vec![b'+'; count]).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_build_gets_what_others_leave_and_gives_it_back() {
    // This line simulates six processors. A lower limit from the outer build would leave the
    // reader waiting forever for tokens that can never be issued. Bound the wait even if the
    // token count regresses, without changing the environment of any other test.
    let Some(folder) = std::env::var_os("TURNS_TEST_SHARE") else {
        struct Running(std::process::Child);
        impl Drop for Running {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let folder = Folder::new("share");
        let mut test = Command::new(std::env::current_exe().unwrap());
        test.args(["--exact", stringify!(a_build_gets_what_others_leave_and_gives_it_back), "--nocapture"])
            .env_remove("CARGO_BUILD_JOBS")
            .env("TURNS_TEST_SHARE", &folder.0)
            .stdout(Stdio::null());
        let mut child = Running(test.spawn().unwrap());
        wait_until("the simulated builds finish", || child.0.try_wait().unwrap().is_some());
        assert!(child.0.wait().unwrap().success());
        assert!(folder.0.join("jobs").is_dir(), "the child did not run the test");
        return;
    };
    let folder = PathBuf::from(folder);
    let line = Line::at(&folder, 6).unwrap();
    let (first, second) = (long(&line, "a"), long(&line, "b"));
    let (mut a, mut b) = (Cargo::new(&first), Cargo::new(&second));
    // Of six processors one is kept, and each of the two has one for its first job. So three are left.
    a.take(3);
    let free = || {
        let mut places = line.places();
        places.take(9, true, 0)
    };
    assert!(free() <= 1);
    // A job that has just begun finds the one that is kept.
    let short = line.short("s").unwrap();
    assert_eq!(free(), 0);
    drop(short);
    a.give(3);
    b.take(3);
    b.give(3);
    // What nobody uses is there for all others.
    wait_until("the tokens are back", || free() >= 3);
    drop((first, second));
    assert_eq!(free(), 6);
    assert!(std::fs::read_dir(folder.join("jobs")).unwrap().next().is_none());
}

/// Not a test: the process that the next one kills.
#[test]
fn a_holder() {
    let Some(folder) = std::env::var_os("TURNS_TEST") else { return };
    let line = Line::at(folder.as_ref(), 6).unwrap();
    let mut places = line.places();
    let _turns = if std::env::var_os("TURNS_TEST_QUIET").is_some() {
        vec![quiet(&line, "alone")]
    } else {
        vec![long(&line, "a"), long(&line, "b")]
    };
    println!("\nholds {}", places.take(9, true, 0));
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn a_process_that_is_killed_gives_its_places_back() {
    let folder = Folder::new("killed");
    let line = folder.line(6);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "a_holder", "--nocapture"]).env("TURNS_TEST", &folder.0).env_remove("AGENTENGINE_TURN");
    let mut holder = command.stdout(Stdio::piped()).spawn().unwrap();
    let said = BufReader::new(holder.stdout.take().unwrap()).lines().map(Result::unwrap);
    said.take_while(|line| !line.starts_with("holds ")).for_each(drop);
    let jobs = line.jobs();
    assert!(jobs.len() == 2 && jobs.iter().all(|job| job.process == holder.id() && job.kind == Kind::Long), "{jobs:?}");
    assert_eq!(line.places().take(9, true, 0), 0);
    // On Unix that is `kill -9`.
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(line.places().take(9, true, 0), 6);
    let began = Instant::now();
    drop(long(&line, "c"));
    assert!(began.elapsed() < Duration::from_secs(5) && line.jobs().is_empty());
}

/// As a program with tests whose last one only waits.
#[test]
#[cfg(unix)]
fn a_program_that_only_waits_gives_its_places_back() {
    let folder = Folder::new("idle");
    let line = folder.line(6);
    let mut places = line.places();
    assert_eq!((places.take(4, true, 0), line.places().free()), (4, 2));
    let mut program = Command::new("sleep").arg("60").spawn().unwrap();
    let ((end, ends), process) = (std::sync::mpsc::channel(), program.id());
    let follower = std::thread::spawn(move || places.follow(process, &ends));
    wait_until("all are free", || line.places().free() == 6);
    drop(end);
    follower.join().unwrap();
    program.kill().unwrap();
    program.wait().unwrap();
}

#[test]
fn a_folder_that_cannot_be_used_is_no_line() {
    let folder = Folder::new("file");
    std::fs::write(&folder.0, "").unwrap();
    assert!(Line::at(&folder.0, 4).is_err());
    std::fs::remove_file(&folder.0).unwrap();
}

#[test]
fn the_next_long_job_begins_when_there_is_nothing_to_do() {
    let folder = Folder::new("calm");
    let line = folder.line(8);
    let _held = [long(&line, "a"), long(&line, "b")];
    // On Windows a build keeps the places that it found, so there it needs a computer with more of them.
    let line = folder.line(if cfg!(windows) { 24 } else { 8 });
    let mut told = 0;
    let third = line.long("c", |before| {
        told = before.len();
        true
    });
    assert!(third.unwrap().is_some() && told == 2);
}

fn quiet(line: &Line, what: &str) -> Turn {
    line.quiet(what, Duration::from_secs(10), |_| true).unwrap().unwrap()
}

#[test]
fn quiet_waits_for_running_jobs_and_holds_back_all_new_work() {
    let folder = Folder::new("quiet");
    let line = folder.line(6);
    let (send, ready) = channel();
    let next = || ready.recv_timeout(Duration::from_secs(5)).unwrap();
    std::thread::scope(|scope| {
        let running = [long(&line, "build"), line.short("test").unwrap(), line.spare("ahead").unwrap()];
        scope.spawn(|| send.send(("measure", quiet(&line, "measure"))).unwrap());
        wait_until("first in line", || {
            line.jobs().iter().any(|job| job.what == "measure" && job.state == State::Waits && job.until.is_some())
        });
        scope.spawn(|| send.send(("short", line.short("short").unwrap())).unwrap());
        scope.spawn(|| send.send(("spare", line.spare("spare").unwrap())).unwrap());
        scope.spawn(|| send.send(("long", long(&line, "long"))).unwrap());
        wait_until("all wait", || line.jobs().iter().filter(|job| job.state == State::Waits).count() == 4);
        assert!(ready.try_recv().is_err());
        drop(running);
        let (name, measure) = next();
        assert_eq!(name, "measure");
        assert_eq!(line.places().free(), 0);
        let jobs = line.jobs();
        let active: Vec<_> = jobs.iter().filter(|job| job.state == State::Runs).collect();
        assert_eq!(active.len(), 1);
        assert_eq!((active[0].kind, active[0].places), (Kind::Quiet, 6));
        assert!(ready.try_recv().is_err());
        drop(measure);
        let mut names = [next().0, next().0, next().0];
        names.sort();
        assert_eq!(names, ["long", "short", "spare"]);
    });
    assert!(line.jobs().is_empty());
}

#[test]
fn quiet_turns_observe_the_long_queue_and_each_other() {
    let folder = Folder::new("queue");
    let line = folder.line(4);
    let (send, ready) = channel();
    std::thread::scope(|scope| {
        let mut held = vec![long(&line, "a"), long(&line, "b")];
        let mut busy = line.places();
        busy.take(4, true, 0);
        scope.spawn(|| send.send(("earlier", long(&line, "earlier"))).unwrap());
        wait_until("an earlier long job waits", || line.jobs().iter().any(|job| job.what == "earlier"));
        for name in ["first", "second"] {
            let (line, send) = (&line, &send);
            scope.spawn(move || send.send((name, quiet(line, name))).unwrap());
            wait_until("in the queue", || line.jobs().iter().any(|job| job.what == name));
        }
        // Until the earlier long job starts, short jobs can still come and go.
        drop(line.short("can still start").unwrap());
        assert!(ready.try_recv().is_err());
        drop((held.pop(), busy));
        let (name, earlier) = ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(name, "earlier");
        drop((earlier, held));
        for name in ["first", "second"] {
            let (came, turn) = ready.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(came, name);
            assert!(ready.try_recv().is_err());
            drop(turn);
        }
    });
}

#[test]
fn the_quiet_expires_even_if_the_owner_goes_on() {
    let folder = Folder::new("expires");
    let line = folder.line(6);
    let turn = line.quiet("slow", Duration::from_millis(200), |_| true).unwrap().unwrap();
    assert!(line.long("later", |_| false).unwrap().is_none());
    assert!(line.quiet("other", Duration::from_secs(1), |_| false).unwrap().is_none());
    wait_until("the deadline frees the ticket and places", || line.jobs().is_empty() && line.places().free() == 6);
    let _next = line.short("now").unwrap();
    drop(turn);
}

#[test]
fn a_direct_holder_of_places_must_finish_before_quiet() {
    let folder = Folder::new("direct-holder");
    let line = folder.line(4);
    let mut held = line.places();
    assert_eq!(held.take(1, true, 0), 1);
    assert!(line.quiet("give up", Duration::from_secs(2), |_| false).unwrap().is_none());
    assert_eq!(held.free(), 3);
    let turn = line
        .quiet("retry", Duration::from_secs(2), |_| {
            held.give(1);
            true
        })
        .unwrap()
        .unwrap();
    assert_eq!(held.free(), 0);
    assert_eq!(line.jobs()[0].places, 4);
    drop(turn);
    // A program that another test has just started holds a copy of the locks for a moment.
    wait_until("the places come back", || held.free() == 4);
}

#[test]
fn a_later_measurement_does_not_overtake_a_short_job_waiting_for_the_first() {
    let folder = Folder::new("quiet-fair");
    let line = folder.line(4);
    let first = quiet(&line, "first");
    let (send, ready) = channel();
    std::thread::scope(|scope| {
        scope.spawn(|| send.send(("short", line.short("short").unwrap())).unwrap());
        wait_until("short waits", || line.jobs().iter().any(|j| j.what == "short" && j.state == State::Waits));
        scope.spawn(|| send.send(("second", quiet(&line, "second"))).unwrap());
        wait_until("second waits", || line.jobs().iter().any(|j| j.what == "second"));
        drop(first);
        let (name, short) = ready.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(name, "short");
        assert!(ready.try_recv().is_err());
        drop(short);
        assert_eq!(ready.recv_timeout(Duration::from_secs(5)).unwrap().0, "second");
    });
}

#[test]
fn a_killed_quiet_holder_frees_the_whole_line() {
    let folder = Folder::new("killed-quiet");
    let line = folder.line(6);
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_holder", "--nocapture"])
        .env("TURNS_TEST", &folder.0)
        .env("TURNS_TEST_QUIET", "yes")
        .env_remove("AGENTENGINE_TURN")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = BufReader::new(holder.stdout.take().unwrap()).lines().map(Result::unwrap);
    assert!(said.into_iter().any(|line| line.starts_with("holds 0")));
    assert_eq!(line.places().free(), 0);
    assert!(line.long("later", |_| false).unwrap().is_none());
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(line.places().free(), 6);
    assert!(line.jobs().is_empty());
    drop(quiet(&line, "again"));
}

#[test]
fn a_turn_inside_quiet_keeps_the_outer_reservation() {
    if std::env::var_os("TURNS_INSIDE_QUIET").is_some() {
        assert_eq!(std::env::var("AGENTENGINE_TURN").unwrap(), "quiet");
        let line = Line::here().unwrap();
        let nested = [
            line.short("short").unwrap(),
            line.spare("spare").unwrap(),
            line.long("long", |_| panic!("waited for itself")).unwrap().unwrap(),
            line.quiet("quiet", Duration::from_secs(1), |_| panic!("waited for itself")).unwrap().unwrap(),
        ];
        assert!(nested.iter().all(|turn| turn.deadline().is_none()));
        assert_eq!(line.jobs().len(), 1);
        return;
    }
    let folder = Folder::new("reentry");
    let line = folder.line(6);
    let turn = quiet(&line, "outside");
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", stringify!(a_turn_inside_quiet_keeps_the_outer_reservation)])
        .env("AGENTENGINE_TURNS", &folder.0)
        .env("TURNS_INSIDE_QUIET", "yes");
    turn.equip(&mut command);
    let out = command.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(line.places().free(), 0);
}

#[test]
fn default_quiet_uses_only_the_wait_of_its_own_line_and_day() {
    let folder = Folder::new("daily");
    let line = folder.line(4);
    let day = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs() / 86_400;
    let total = folder.0.join("quiet-time");
    std::fs::write(&total, format!("{day} 600000000001\n")).unwrap();
    let first = line.quiet_default("shorter", |_| true).unwrap().unwrap();
    assert!(first.deadline().unwrap().duration_since(Instant::now()).as_secs() <= 60);
    std::thread::scope(|scope| {
        let second = scope.spawn(|| line.short("waiting").unwrap());
        wait_until("the short job waits", || line.jobs().len() == 2);
        assert!(!first.finish().is_zero());
        drop(second.join().unwrap());
    });
    let used = std::fs::read_to_string(&total).unwrap();
    assert!(used.split_whitespace().all(|word| word.parse::<u64>().is_ok()));
    let explicit = line.quiet("explicit", Duration::from_secs(180), |_| true).unwrap().unwrap();
    assert!(explicit.deadline().unwrap().duration_since(Instant::now()).as_secs() > 120);
    drop(explicit);
    let other = Folder::new("other-day");
    let usual = other.line(4).quiet_default("other", |_| true).unwrap().unwrap();
    assert!(usual.deadline().unwrap().duration_since(Instant::now()).as_secs() > 120);
}
