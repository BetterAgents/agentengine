//! Who works or waits. Each has a file that it keeps locked, whose name begins with the time when it came, and a text
//! beside it. So nobody has to clean up after a process that was killed.
use crate::places::open;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// So many long jobs run at the same time. While one links or runs a single test, the other has the processors.
const LONG: usize = 2;
/// And so many when those before leave half of the processors free.
const MOST: usize = 4;
/// Every job says so often that it is awake.
pub const BEAT: Duration = Duration::from_secs(5);
/// One that has said nothing for so long is stopped, and its places are for the others.
const ASLEEP: Duration = Duration::from_secs(40);

/// A stopped process must not keep the whole line locked, even if stopped while deciding who can start.
pub fn enter(order: &File) -> io::Result<()> {
    let began = Instant::now();
    loop {
        match order.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if began.elapsed() < ASLEEP => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// What right a job has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Somebody waits for it now, so it only waits for quiet.
    Short,
    /// It takes minutes, and waits until it is its turn.
    Long,
    /// Nobody waits for it. It gets what all others leave, and nobody notices it.
    Spare,
    /// One measurement alone, for a limited time.
    Quiet,
}

impl Kind {
    const ALL: [(Self, &str); 4] =
        [(Self::Short, "short"), (Self::Long, "long"), (Self::Spare, "spare"), (Self::Quiet, "quiet")];

    pub fn name(self) -> &'static str {
        Self::ALL.into_iter().find(|(kind, _)| *kind == self).map_or("", |(_, name)| name)
    }
    pub(crate) fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|(_, own)| *own == name).map(|(kind, _)| kind)
    }
}

/// What a job does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waits,
    Runs,
    /// Nothing of it has used a processor for a while: it is stuck, or waits for something else.
    Rests,
}

/// Somebody in the line.
#[derive(Clone, Debug)]
pub struct Job {
    pub process: u32,
    pub what: String,
    /// An optional label supplied by the caller. It grants no rights.
    pub who: String,
    pub folder: PathBuf,
    pub kind: Kind,
    pub state: State,
    pub since: SystemTime,
    /// When the wait for running jobs or the measurement itself must let others through.
    pub until: Option<SystemTime>,
    /// How many processors are kept for it. A spare job has none of its own.
    pub places: usize,
    /// The gate lock this check needs, also while it waits for it.
    pub gate: Option<PathBuf>,
    /// Waiting for the gate lock. Such a job has no place in the processor queue yet.
    pub gate_wait: bool,
    /// A short or spare job that had to wait for quiet precedes later measurements.
    pub(crate) held_back: bool,
    pub(crate) name: String,
}

impl Job {
    /// Who holds this job back in a snapshot, in order of arrival.
    pub fn waits_for<'a>(&self, jobs: &'a [Job]) -> Vec<&'a Job> {
        if self.state != State::Waits {
            return Vec::new();
        }
        if self.gate_wait {
            return jobs.iter().filter(|job| !job.gate_wait && job.gate == self.gate).collect();
        }
        self.ahead(jobs, false)
    }

    fn ahead<'a>(&self, jobs: &'a [Job], is_calm: bool) -> Vec<&'a Job> {
        let jobs = jobs.iter().filter(|job| job.name != self.name && job.state != State::Rests && !job.gate_wait);
        if let Some(active) = jobs.clone().find(|job| job.kind == Kind::Quiet && job.state == State::Runs) {
            return vec![active];
        }
        let in_line = |job: &Job| matches!(job.kind, Kind::Long | Kind::Quiet);
        let earlier = |job: &&Job| in_line(job) && job.name < self.name;
        match self.kind {
            Kind::Short | Kind::Spare => jobs
                .filter(earlier)
                .find(|job| job.state == State::Waits)
                .filter(|job| job.kind == Kind::Quiet)
                .into_iter()
                .collect(),
            Kind::Long => {
                let before: Vec<_> = jobs.filter(earlier).collect();
                let next = is_calm && before.iter().all(|job| job.state == State::Runs);
                if before.iter().any(|job| job.kind == Kind::Quiet) || before.len() >= if next { MOST } else { LONG } {
                    before
                } else {
                    Vec::new()
                }
            }
            Kind::Quiet => {
                if let Some(first) = jobs
                    .clone()
                    .find(|job| (in_line(job) || job.held_back) && job.name < self.name && job.state == State::Waits)
                {
                    return vec![first];
                }
                jobs.filter(|job| job.state == State::Runs).collect()
            }
        }
    }

    /// What somebody held back by a measurement should know.
    pub(crate) fn notice(&self) -> String {
        let folder = self.folder.file_name().unwrap_or_default().to_string_lossy();
        let left = self.until.and_then(|end| end.duration_since(SystemTime::now()).ok()).unwrap_or_default();
        let seconds = left.as_secs_f64().ceil() as u64;
        let time = match seconds {
            0 | 1 => "1 more second".into(),
            2..=60 => format!("{seconds} more seconds"),
            _ => format!("{} more minutes", seconds.div_ceil(60)),
        };
        if self.state == State::Runs {
            format!("`{}` in {folder} measures, for at most {time}. Then this begins by itself.", self.what)
        } else {
            format!(
                "`{}` in {folder} waits up to {time} for running jobs to finish. This begins by itself after quiet.",
                self.what
            )
        }
    }
}

/// `cargo test --workspace in engine (process 812, since 3 min)`
impl std::fmt::Display for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let folder = self.folder.file_name().unwrap_or_default().to_string_lossy();
        let seconds = self.since.elapsed().unwrap_or_default().as_secs();
        let since = if seconds < 120 { format!("{seconds} s") } else { format!("{} min", seconds / 60) };
        if !self.who.is_empty() {
            write!(f, "{} ", self.who)?;
        }
        write!(f, "`{}` in {folder} (process {}, since {since})", self.what, self.process)
    }
}

/// The place of this process in the line, until it is dropped.
pub struct Ticket {
    /// Only for its lock.
    _file: File,
    folder: PathBuf,
    pub job: Job,
}

impl Ticket {
    pub fn new(folder: &Path, what: &str, kind: Kind) -> std::io::Result<Self> {
        Self::start(folder, what, kind, None, false)
    }
    pub fn start(folder: &Path, what: &str, kind: Kind, gate: Option<&Path>, gate_wait: bool) -> io::Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let (since, process) = (SystemTime::now(), std::process::id());
        let stamp = since.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let name = format!("{stamp:020}-{process}-{}", COUNT.fetch_add(1, Ordering::Relaxed));
        let here = std::env::current_dir().unwrap_or_default();
        let what = what.replace(['\n', '\r'], " ");
        let job = Job {
            process,
            what,
            who: std::env::var("AGENTENGINE_WHO").unwrap_or_default().replace(char::is_control, " "),
            folder: here,
            kind,
            state: State::Waits,
            since,
            until: None,
            places: 0,
            gate: gate.map(Path::to_owned),
            gate_wait,
            held_back: false,
            name: name.clone(),
        };
        // It is locked before it has its name, or others would take it for one that was left behind.
        let hidden = folder.join(format!(".{name}"));
        let file = open(&hidden)?;
        file.lock()?;
        let ticket = Self { _file: file, folder: folder.to_owned(), job };
        ticket.tell()?;
        fs::rename(hidden, folder.join(name))?;
        Ok(ticket)
    }
    pub fn path(&self, ending: &str) -> PathBuf {
        self.folder.join(format!("{}.{ending}", self.job.name))
    }
    /// Say what it does, and that it is awake.
    pub fn tell(&self) -> std::io::Result<()> {
        let Job { process, what, folder, kind, state, places, until, .. } = &self.job;
        let kind = kind.name();
        // The old line format cannot name every folder. An unknown folder must never be
        // mistaken for another job's folder when deciding whether a build can be cleaned.
        let folder = folder.to_str().filter(|name| !name.contains(['\n', '\r'])).unwrap_or_default();
        let mut text = format!("{process}\n{kind}\n{state:?}\n{places}\n{folder}\n{what}\n");
        if let Some(end) = until.and_then(|end| end.duration_since(UNIX_EPOCH).ok()) {
            text.push_str(&end.as_nanos().to_string());
        }
        let held = if self.job.held_back { "held back" } else { "" };
        let gate = self.job.gate.as_deref().unwrap_or(Path::new("")).to_string_lossy().replace(['\n', '\r'], " ");
        let waiting = if self.job.gate_wait { "gate wait" } else { "" };
        text.push_str(&format!("\n{held}\n{}\n{gate}\n{waiting}\n", self.job.who));
        // Nobody may see an empty file between the truncate and the write of a heartbeat.
        let next = self.path("next");
        fs::write(&next, text)?;
        fs::rename(next, self.path("txt"))
    }
    /// Who holds this job back. A quiet job at the head of the queue lets those already running finish.
    pub fn before(&self, is_calm: bool) -> Option<Vec<Job>> {
        let jobs = all(&self.folder);
        let before = self.job.ahead(&jobs, is_calm);
        (!before.is_empty()).then(|| before.into_iter().cloned().collect())
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        forget(&self.folder, &self.job.name);
    }
}

fn forget(folder: &Path, name: &str) {
    for ending in ["", ".txt", ".next", ".jobs"] {
        let _ = fs::remove_file(folder.join(format!("{name}{ending}")));
    }
}

/// All who work or wait, in the order in which they came. Only participants reap abandoned tickets.
pub fn all(folder: &Path) -> Vec<Job> {
    scan(folder, true).unwrap_or_default()
}

pub fn scan(folder: &Path, reap: bool) -> io::Result<Vec<Job>> {
    let mut found = Vec::new();
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        other => other?,
    };
    for entry in entries {
        let entry = match entry {
            Err(_) if reap => continue,
            other => other?,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.contains('.') {
            if reap {
                // Somebody was killed before it was there at all, or between two files.
                let owner = name.trim_start_matches('.').split('.').next().unwrap_or_default();
                let age = path.metadata().and_then(|m| m.modified()).ok().and_then(|time| time.elapsed().ok());
                if age.is_some_and(|age| age > Duration::from_secs(3600)) && !folder.join(owner).exists() {
                    let _ = fs::remove_file(path);
                }
            }
            continue;
        }
        match live(folder, &name, reap) {
            Ok(Some(job)) => found.push(job),
            Ok(None) => {}
            // A job may end between listing and reading it.
            Err(e) if !reap && !fs::symlink_metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) => {
                return Err(e);
            }
            Err(_) => {}
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

fn live(folder: &Path, name: &str, reap: bool) -> io::Result<Option<Job>> {
    let regular = |path: &Path| {
        if fs::symlink_metadata(path)?.is_file() {
            File::open(path)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is no job file", path.display())))
        }
    };
    // Shared, so that two readers do not take each other for the owner.
    let ticket = regular(&folder.join(name))?;
    match ticket.try_lock_shared() {
        Ok(()) => {
            if reap {
                forget(folder, name);
            }
            return Ok(None);
        }
        Err(fs::TryLockError::WouldBlock) => {}
        Err(fs::TryLockError::Error(e)) => return Err(e),
    }
    let file = regular(&folder.join(format!("{name}.txt")))?;
    let asleep = file.metadata()?.modified()?.elapsed().is_ok_and(|age| age > ASLEEP);
    let text = io::read_to_string(file)?;
    let mut job = read(name, &text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("cannot read job {name}")))?;
    // A stopped holder cannot run its own timer until it wakes up. Gate waiters own no processors.
    if !job.gate_wait && (asleep || job.until.is_some_and(|end| end <= SystemTime::now())) {
        job.state = State::Rests;
    }
    Ok(Some(job))
}

fn read(name: &str, text: &str) -> Option<Job> {
    let nanos = name.split('-').next()?.parse::<u64>().ok()?;
    let mut lines = text.lines();
    Some(Job {
        process: lines.next()?.parse().ok()?,
        kind: Kind::of(lines.next()?)?,
        state: match lines.next()? {
            "Waits" => State::Waits,
            "Rests" => State::Rests,
            "Runs" => State::Runs,
            _ => return None,
        },
        places: lines.next()?.parse().ok()?,
        folder: lines.next()?.into(),
        what: lines.next()?.into(),
        since: UNIX_EPOCH + Duration::from_nanos(nanos),
        until: lines.next().and_then(|line| line.parse().ok()).map(|ns| UNIX_EPOCH + Duration::from_nanos(ns)),
        held_back: lines.next() == Some("held back"),
        who: lines.next().unwrap_or_default().to_owned(),
        gate: lines.next().filter(|line| !line.is_empty()).map(PathBuf::from),
        gate_wait: lines.next() == Some("gate wait"),
        name: name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heartbeat_cannot_hide_quiet_and_an_expired_holder_cannot_block() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-beat-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut holder = Ticket::new(&folder, "measure", Kind::Quiet).unwrap();
        holder.job.state = State::Runs;
        holder.job.until = Some(SystemTime::now() + ASLEEP);
        holder.tell().unwrap();
        let other = Ticket::new(&folder, "build", Kind::Short).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..64 {
                    holder.tell().unwrap();
                }
            });
            for _ in 0..64 {
                assert_eq!(other.before(false).unwrap()[0].what, "measure");
            }
        });
        // The owner is stopped. Its file is still locked and looks fresh, but the deadline has passed.
        holder.job.until = Some(SystemTime::now() - BEAT);
        holder.tell().unwrap();
        assert!(other.before(false).is_none());
        drop((holder, other));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn nobody_waits_for_one_that_rests_or_is_gone() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-rests-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let _ahead = Ticket::new(&folder, "nobody waits for this one", Kind::Spare).unwrap();
        let ticket = |what: &str| {
            let mut ticket = Ticket::new(&folder, what, Kind::Long).unwrap();
            ticket.job.state = State::Runs;
            ticket.tell().unwrap();
            ticket
        };
        let (_first, mut second, last) = (ticket("a"), ticket("b\nc"), ticket("d"));
        assert_eq!(last.before(false).unwrap()[1].what, "b c");
        // It would begin beside them while nobody uses the processors.
        assert!(last.before(true).is_none());
        second.job.state = State::Rests;
        second.tell().unwrap();
        assert!(last.before(false).is_none());
        second.job.state = State::Runs;
        second.tell().unwrap();
        assert!(last.before(false).is_some());
        // One that is stopped says nothing any more.
        let file = File::options().append(true).open(second.path("txt")).unwrap();
        file.set_modified(SystemTime::now() - 2 * ASLEEP).unwrap();
        assert!(last.before(false).is_none());
        // What a killed process leaves has no lock, and goes away.
        fs::write(folder.join("00000000000000000001-1-0"), "").unwrap();
        assert_eq!(all(&folder).len(), 4);
        assert!(!folder.join("00000000000000000001-1-0").exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
