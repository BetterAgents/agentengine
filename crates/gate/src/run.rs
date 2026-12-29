//! Longest program first, with at most two programs using the graphics card.
use crate::cargo::Test;
use crate::code;
use agentengine_core::{Fault, Result};
use agentengine_turns::{Line, Places};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::panic::{UnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

type Times = BTreeMap<String, u64>;

/// The two long suites on a first run. Later the elapsed milliseconds decide, also after a rebuild.
fn estimate(times: &Times, name: &str) -> u64 {
    times.get(name).copied().unwrap_or(match name {
        "agentengine-cli/test/all" => 228_000,
        "kits/bin/kits" => 166_000,
        _ => 0,
    })
}

pub fn programs(tests: &[Test], line: Option<&Line>, list: bool) -> Result<i32> {
    if tests.is_empty() {
        return Ok(0);
    }
    let folder = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| PathBuf::from("target"), PathBuf::from);
    let file = folder.join("gate-times.json");
    let mut times: Times =
        fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let mut pending: Vec<_> = (0..tests.len()).collect();
    pending.sort_by_key(|&i| {
        let name = &tests[i].name;
        let first = name.starts_with("agentengine-game/")
            || name.starts_with("agentengine-render/")
            || name.starts_with("recipes/");
        Reverse((estimate(&times, name), first))
    });
    let mut budget = Budget::new(line, &tests[0]);
    let mut finished = Vec::new();
    let (send, receive) = channel();
    thread::scope(|scope| {
        while finished.len() < tests.len() {
            while let Some((index, share)) = budget.next(&mut pending, tests, &times, list) {
                let test = &tests[index];
                worker(scope, &send, index, share.threads, move || start(test, share));
            }
            // The places of a program can come back before the program ends.
            let Ok((index, threads, elapsed, output)) = receive.recv_timeout(Duration::from_secs(1)) else { continue };
            let test = &tests[index];
            budget.give(test, threads);
            if !list {
                let unit = if threads == 1 { "thread" } else { "threads" };
                eprintln!("{:6.2} s  {} ({threads} {unit})", elapsed.as_secs_f64(), test.name);
                if output.as_ref().is_ok_and(|out| out.status.success()) {
                    times.insert(test.name.clone(), elapsed.as_millis() as u64);
                }
            }
            finished.push((index, output));
        }
    });
    if !list
        && let Ok(bytes) = serde_json::to_vec(&times)
        && let Err(error) = fs::create_dir_all(&folder).and_then(|_| fs::write(&file, bytes))
    {
        eprintln!("could not save times in {}: {error}", file.display());
    }
    // Cargo's order, regardless of who finished first. Keep every byte of a failure, including stderr.
    finished.sort_by_key(|(index, _)| *index);
    let mut result = 0;
    for (index, output) in finished {
        let name = &tests[index].name;
        let status = match output {
            Ok(out) => {
                if !out.status.success() {
                    eprintln!("\n{name}: {}", out.status);
                }
                io::stdout().write_all(&out.stdout)?;
                io::stderr().write_all(&out.stderr)?;
                code(out.status)
            }
            Err(error) => {
                eprintln!(
                    "{}",
                    Fault::new(format!("could not run {name}: {error}"))
                        .fix("run `cargo test --workspace` or retry with fewer jobs using `CARGO_BUILD_JOBS=1`")
                );
                1
            }
        };
        if result == 0 {
            result = status;
        }
    }
    Ok(result)
}

struct Share {
    threads: usize,
    extra: Option<Places>,
}

type Finished = (usize, usize, Duration, io::Result<Output>);

/// The scheduler needs exactly one answer for every share it gives out, even if the thread
/// cannot start or unwinds before it can return its result.
fn worker<'scope>(
    scope: &'scope thread::Scope<'scope, '_>,
    send: &'scope Sender<Finished>,
    index: usize,
    threads: usize,
    run: impl FnOnce() -> io::Result<Output> + Send + UnwindSafe + 'scope,
) {
    let began = Instant::now();
    let finish = move |output| {
        let _ = send.send((index, threads, began.elapsed(), output));
    };
    let started = thread::Builder::new().spawn_scoped(scope, move || {
        finish(catch_unwind(run).unwrap_or_else(|_| Err(io::Error::other("the test worker panicked"))));
    });
    if let Err(error) = started {
        finish(Err(io::Error::other(format!("cannot start a test worker: {error}"))));
    }
}

fn start(test: &Test, share: Share) -> io::Result<Output> {
    let mut command = test.call.command();
    command.env("RUST_TEST_THREADS", share.threads.to_string());
    let Some(places) = share.extra.filter(|places| places.held() > 0) else { return command.output() };
    thread::scope(|scope| {
        // Start the follower first. If a thread cannot be created there is no child to lose.
        // If the program fails to start, dropping the sender releases the follower and its places.
        let (started, process) = channel();
        let (end, ends) = channel();
        thread::Builder::new()
            .spawn_scoped(scope, move || {
                if let Ok(id) = process.recv() {
                    places.follow(id, &ends);
                }
            })
            .map_err(|error| io::Error::other(format!("cannot start the thread that follows the program: {error}")))?;
        let child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let _ = started.send(child.id());
        let output = child.wait_with_output();
        drop(end);
        output
    })
}

/// The outer turn has one place for us. Hold another for each concurrent program after the first.
/// Extra threads get a separate set that follows their program and gives back idle processors.
struct Budget<'a> {
    line: Option<&'a Line>,
    places: Option<Places>,
    limit: usize,
    most: usize,
    running: usize,
    drawing: usize,
    assigned: usize,
}

impl<'a> Budget<'a> {
    fn new(line: Option<&'a Line>, test: &Test) -> Self {
        let all = thread::available_parallelism().map_or(1, usize::from);
        let number = |name| test.call.get(name).and_then(|s| s.parse().ok()).filter(|&n| n > 0).unwrap_or(all);
        let limit = number("CARGO_BUILD_JOBS").min(all);
        let most = number("RUST_TEST_THREADS").min(limit);
        // Without a jobserver (Windows), the turn already holds the places for its whole share.
        let line = line.filter(|_| test.call.get("CARGO_MAKEFLAGS").is_some());
        Self { line, places: line.map(Line::places), limit, most, running: 0, drawing: 0, assigned: 0 }
    }

    fn next(&mut self, pending: &mut Vec<usize>, tests: &[Test], times: &Times, list: bool) -> Option<(usize, Share)> {
        let at = pending.iter().position(|&i| !tests[i].draws || self.drawing < 2)?;
        let test = &tests[pending[at]];
        let count_all = self.line.is_none_or(|line| self.limit < line.len());
        let free = self.limit.saturating_sub(if count_all { self.assigned } else { self.running });
        if free == 0 || self.running > 0 && self.places.as_mut().is_some_and(|places| places.take(1, false, 0) == 0) {
            return None;
        }
        // CLI tests spend much of their time waiting for other processes and build locks.
        let parts = if test.name == "agentengine-cli/test/all" { 3 } else { 2 };
        let wanted = if list { 1 } else { self.limit.div_ceil(parts).min(free).min(self.most) };
        let mut extra = self.line.filter(|_| wanted > 1).map(Line::places);
        let threads = extra.as_mut().map_or(wanted, |places| 1 + places.take(wanted - 1, false, 0));
        // A harness cannot add threads after it starts. Do not commit a long suite to just one
        // processor when the program ahead of it is about to return places. The first always starts.
        if self.running > 0 && threads < self.limit.div_ceil(4).min(wanted) && estimate(times, &test.name) >= 30_000 {
            if let Some(places) = &mut self.places {
                places.give(1);
            }
            return None;
        }
        self.running += 1;
        self.drawing += usize::from(test.draws);
        self.assigned += threads;
        Some((pending.remove(at), Share { threads, extra }))
    }

    fn give(&mut self, test: &Test, threads: usize) {
        self.running -= 1;
        self.drawing -= usize::from(test.draws);
        self.assigned -= threads;
        if let Some(places) = &mut self.places {
            places.give(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_that_panics_or_cannot_start_a_program_still_answers_once_and_returns_its_places() {
        let folder = tempfile::tempdir().unwrap();
        let line = Line::at(folder.path(), 6).unwrap();
        let tests = [Test::default(), Test::default()];
        let mut budget = Budget {
            line: Some(&line),
            places: Some(line.places()),
            limit: 6,
            most: 2,
            running: 0,
            drawing: 0,
            assigned: 0,
        };
        let mut queue = vec![0, 1];
        let times = Times::new();
        let (send, receive) = channel();
        thread::scope(|scope| {
            while let Some((index, share)) = budget.next(&mut queue, &tests, &times, false) {
                let test = &tests[index];
                worker(scope, &send, index, share.threads, move || {
                    if index == 0 {
                        panic!("a test worker failed");
                    }
                    // An empty program path fails after the follower has started.
                    start(test, share)
                });
            }
            assert!(queue.is_empty());
            let mut seen = [false; 2];
            for _ in &tests {
                let (index, threads, _, result) = receive.recv_timeout(Duration::from_secs(10)).unwrap();
                assert!(!std::mem::replace(&mut seen[index], true));
                assert_eq!(threads, 2);
                let error = result.unwrap_err();
                if index == 0 {
                    assert!(error.to_string().contains("panicked"), "{error}");
                }
                budget.give(&tests[index], threads);
            }
        });
        assert!(receive.try_recv().is_err());
        assert_eq!((budget.running, budget.assigned), (0, 0));
        wait_for(&line, 6);
    }

    /// A process that another test starts just now has a copy of our locks for a moment.
    fn wait_for(line: &Line, free: usize) {
        let began = Instant::now();
        while line.places().free() < free {
            assert!(began.elapsed() < Duration::from_secs(10), "a place is lost");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn two_drawing_programs_leave_room_for_one_without_a_card() {
        let graphics = || Test { draws: true, ..Test::default() };
        let tests = [graphics(), graphics(), graphics(), Test::default()];
        let mut queue = vec![0, 1, 2, 3];
        let mut budget = Budget { line: None, places: None, limit: 3, most: 1, running: 0, drawing: 0, assigned: 0 };
        let times = Times::new();
        let next = |budget: &mut Budget, queue: &mut Vec<_>| budget.next(queue, &tests, &times, false).map(|(i, _)| i);
        for i in [0, 1, 3] {
            assert_eq!(next(&mut budget, &mut queue), Some(i));
        }
        budget.give(&tests[3], 1);
        assert_eq!(next(&mut budget, &mut queue), None);
        budget.give(&tests[0], 1);
        assert_eq!(next(&mut budget, &mut queue), Some(2));
    }

    #[test]
    fn a_busy_line_never_blocks_the_first_or_takes_places_for_a_waiting_program() {
        let folder = tempfile::tempdir().unwrap();
        let line = Line::at(folder.path(), 12).unwrap();
        let mut others = line.places();
        assert_eq!(others.take(12, false, 0), 10);
        let mut budget = Budget {
            line: Some(&line),
            places: Some(line.places()),
            limit: 12,
            most: 12,
            running: 0,
            drawing: 0,
            assigned: 0,
        };
        let tests = [Test::default(), Test { name: "kits/bin/kits".into(), ..Test::default() }];
        let times = Times::new();
        let mut queue = vec![0, 1];
        let (_, first) = budget.next(&mut queue, &tests, &times, false).unwrap();
        assert_eq!(first.threads, 1);
        others.give(2);
        wait_for(&line, 4);
        assert!(budget.next(&mut queue, &tests, &times, false).is_none());
        assert_eq!(others.take(12, false, 0), 2);
        others.give(6);
        wait_for(&line, 8);
        let (_, second) = budget.next(&mut queue, &tests, &times, false).unwrap();
        assert_eq!(second.threads, 6);
        assert_eq!(others.take(12, false, 0), 0);
        budget.give(&tests[1], second.threads);
        drop(second);
        wait_for(&line, 8);
        assert_eq!(others.take(12, false, 0), 6);
    }
}
