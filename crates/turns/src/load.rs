//! Work outside a command. Compare processor times, as the percentages of `ps` include work before the turn.
use crate::rest::time;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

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
/// Without `ps` the command still runs and the load is unknown.
pub fn outside<T>(deadline: Instant, run: impl FnOnce() -> T) -> (T, Option<Load>) {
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
            work.add(&previous, &now, at.duration_since(last));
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

struct Process {
    name: String,
    seconds: f64,
    own: bool,
}

type Snapshot = BTreeMap<u32, Process>;

fn sample() -> Option<Snapshot> {
    if cfg!(windows) {
        return None;
    }
    let out = Command::new("ps").args(["-axo", "pid=,ppid=,time=,comm="]).stdin(Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    read(&String::from_utf8_lossy(&out.stdout), std::process::id())
}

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

#[derive(Default)]
struct Work {
    elapsed: Duration,
    peak: f64,
    seconds: BTreeMap<String, f64>,
}

impl Work {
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
        self.elapsed += elapsed;
        self.peak = self.peak.max(total / elapsed.as_secs_f64());
    }

    fn load(self) -> Option<Load> {
        if self.elapsed.is_zero() {
            return None;
        }
        let average = self.seconds.values().sum::<f64>() / self.elapsed.as_secs_f64();
        let busiest = self.seconds.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
        Some(Load { average, peak: self.peak, busiest })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
