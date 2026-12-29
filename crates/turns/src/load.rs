//! Work outside a command. Compare processor times, as the percentages of `ps` include work before the turn.
#[cfg(windows)]
mod windows;
#[cfg(any(not(windows), test))]
use crate::rest::time;
use std::collections::BTreeMap;
#[cfg(any(not(windows), test))]
use std::path::Path;
#[cfg(not(windows))]
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::sample;

const EVERY: Duration = Duration::from_secs(5);

/// What other programs used during a measurement, in processors.
#[derive(Debug)]
pub struct Load {
    /// Processor seconds divided by elapsed seconds.
    pub average: f64,
    /// Most processors in any one sample.
    pub peak: f64,
    /// The busiest program and its processor seconds, summed over processes with the same name.
    pub busiest: Option<(String, f64)>,
}

/// Run a command and sample the work outside this process and its children until it returns or quiet ends.
/// Uses a Windows job object or `ps`. If accounting fails, the command still runs with unknown load.
pub fn outside<T>(deadline: Instant, run: impl FnOnce() -> T) -> (T, Option<Load>) {
    if Instant::now() >= deadline {
        return (run(), None);
    }
    let Some(mut previous) = sample() else { return (run(), None) };
    let (done, ends) = channel::<()>();
    let start = Instant::now();
    let watch = std::thread::Builder::new().name("outside".into()).spawn(move || {
        let mut work = Work::default();
        let mut last = start;
        while last < deadline {
            let wait = EVERY.min(deadline.saturating_duration_since(Instant::now()));
            let finished = ends.recv_timeout(wait) != Err(RecvTimeoutError::Timeout);
            let now = sample()?;
            let at = Instant::now();
            #[cfg(not(windows))]
            work.add(&previous, &now, at.duration_since(last));
            #[cfg(windows)]
            work.add_system(&previous, &now, at.duration_since(last))?;
            (previous, last) = (now, at);
            if finished {
                break;
            }
        }
        work.load()
    });
    let result = run();
    drop(done);
    (result, watch.ok().and_then(|thread| thread.join().ok().flatten()))
}

#[cfg(any(not(windows), test))]
struct Process {
    name: String,
    seconds: f64,
    own: bool,
}

#[cfg(any(not(windows), test))]
type Snapshot = BTreeMap<u32, Process>;

#[cfg(not(windows))]
fn sample() -> Option<Snapshot> {
    let out = Command::new("ps").args(["-axo", "pid=,ppid=,time=,comm="]).stdin(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    read(&String::from_utf8_lossy(&out.stdout), std::process::id())
}

#[cfg(any(not(windows), test))]
fn read(list: &str, root: u32) -> Option<Snapshot> {
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut found = Snapshot::new();
    for line in list.lines() {
        let mut rest = line;
        let mut word = || {
            let (first, left) = rest.trim_start().split_once(char::is_whitespace)?;
            rest = left;
            Some(first)
        };
        let mut number = || word()?.parse::<u32>().ok();
        let (Some(pid), Some(parent), Some(cpu)) = (number(), number(), word()) else { continue };
        let name = Path::new(rest.trim()).file_name().unwrap_or_default().to_string_lossy();
        children.entry(parent).or_default().push(pid);
        found.insert(pid, Process { name: name.into_owned(), seconds: time(cpu), own: false });
    }
    // Even the sampler itself belongs to this tree. The order of rows in ps does not matter.
    found.get(&root)?;
    let mut own = vec![root];
    while let Some(pid) = own.pop() {
        found.get_mut(&pid)?.own = true;
        own.extend(children.remove(&pid).unwrap_or_default());
    }
    Some(found)
}

/// Processor time in 100 ns ticks. Kernel time includes the idle processors.
#[cfg(any(windows, test))]
struct Times {
    idle: u64,
    kernel: u64,
    user: u64,
    own: u64,
}

#[derive(Default)]
struct Work {
    total: f64,
    elapsed: Duration,
    peak: f64,
    seconds: BTreeMap<String, f64>,
}

impl Work {
    #[cfg(any(windows, test))]
    fn add_system(&mut self, previous: &Times, now: &Times, elapsed: Duration) -> Option<()> {
        let idle = now.idle.checked_sub(previous.idle)?;
        let kernel = now.kernel.checked_sub(previous.kernel)?;
        let user = now.user.checked_sub(previous.user)?;
        let own = now.own.checked_sub(previous.own)?;
        // The counters are read a little apart, so the difference can be slightly negative.
        let ticks = kernel.checked_add(user)?.saturating_sub(idle).saturating_sub(own);
        self.interval(ticks as f64 / 10_000_000., elapsed);
        Some(())
    }

    #[cfg(any(not(windows), test))]
    fn add(&mut self, previous: &Snapshot, now: &Snapshot, elapsed: Duration) {
        if elapsed.is_zero() {
            return;
        }
        let mut total = 0.;
        for (pid, Process { name, seconds, own }) in now {
            // A background child may have lost its parent since the previous sample.
            // Its accumulated work still belongs to the command for this interval.
            if *own || previous.get(pid).is_some_and(|process| process.own) {
                continue;
            }
            // A new process has done all its work since the last look. A reused number can go backwards.
            let before = previous.get(pid).map_or(0., |process| process.seconds);
            let used = if *seconds >= before { seconds - before } else { *seconds };
            if used > 0. && used.is_finite() {
                *self.seconds.entry(name.clone()).or_default() += used;
                total += used;
            }
        }
        self.interval(total, elapsed);
    }

    fn interval(&mut self, total: f64, elapsed: Duration) {
        if elapsed.is_zero() {
            return;
        }
        self.total += total;
        self.elapsed += elapsed;
        self.peak = self.peak.max(total / elapsed.as_secs_f64());
    }

    fn load(self) -> Option<Load> {
        if self.elapsed.is_zero() {
            return None;
        }
        let average = self.total / self.elapsed.as_secs_f64();
        let busiest = self.seconds.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
        Some(Load { average, peak: self.peak, busiest })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_reservation_still_runs_the_command() {
        let (result, load) = outside(Instant::now(), || 7);
        assert_eq!(result, 7);
        assert!(load.is_none());
    }

    #[test]
    fn system_times_subtract_idle_and_every_process_in_our_job() {
        let start = Times { idle: 20, kernel: 30, user: 50, own: 10 };
        let then = Times { idle: 10_000_020, kernel: 20_000_030, user: 30_000_050, own: 25_000_010 };
        let end = Times { idle: 10_000_020, kernel: 20_000_030, user: 30_000_051, own: 25_000_012 };
        let mut work = Work::default();
        work.add_system(&start, &then, Duration::from_secs(1)).unwrap();
        work.add_system(&then, &end, Duration::from_secs(2)).unwrap();
        assert!(work.add_system(&end, &start, EVERY).is_none());
        let load = work.load().unwrap();
        assert_eq!((load.average, load.peak, load.busiest), (0.5, 1.5, None));
    }

    #[test]
    fn only_work_outside_the_whole_tree_and_since_the_first_look() {
        let list = |others: &str| {
            let own = " 4  3 0:52.00 grandchild\n 2 1 0:01.00 turn\n 3 2 01:00:00 command\n 5 2 0:01 ps\n";
            read(&format!("{own}{others}"), 2).unwrap()
        };
        let start = list("1 0 1-00:00:00 system\n6 1 0:50 old\n7 1 0:03 /bin/rustc\n");
        let later = list("1 0 1-00:00:01 system\n7 1 0:05 /bin/rustc\n8 1 0:03 rustc\n");
        let end = list("1 0 1-00:00:01 system\n7 1 0:05 /bin/rustc\n8 1 0:01 other job\n");
        assert_eq!(start.values().filter(|p| !p.own).count(), 3);
        assert!(read("no process list", 2).is_none());
        let mut work = Work::default();
        work.add(&start, &later, Duration::from_secs(5));
        work.add(&later, &end, Duration::from_secs(2));
        let load = work.load().unwrap();
        assert_eq!((load.average, load.peak), (1., 1.2));
        assert_eq!(load.busiest, Some(("rustc".to_owned(), 5.)));
    }

    #[test]
    fn a_child_outliving_its_shell_does_not_charge_its_past_work_to_others() {
        let first = read("2 1 0:01 turn\n3 2 0:01 sh\n4 3 0:20 worker\n", 2).unwrap();
        let second = read("2 1 0:02 turn\n4 1 0:25 worker\n", 2).unwrap();
        let last = read("2 1 0:02 turn\n4 1 0:26 worker\n", 2).unwrap();
        let mut work = Work::default();
        work.add(&first, &second, EVERY);
        work.add(&second, &last, EVERY);
        assert_eq!(work.load().unwrap().average, 0.1);
    }
}
