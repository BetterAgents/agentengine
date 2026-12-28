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
    pub folder: PathBuf,
    pub kind: Kind,
    pub state: State,
    pub since: SystemTime,
    /// When the wait for running jobs or the measurement itself must let others through.
    pub until: Option<SystemTime>,
    /// How many processors are kept for it. A spare job has none of its own.
    pub places: usize,
    /// A short or spare job that had to wait for quiet precedes later measurements.
    pub(crate) held_back: bool,
    pub(crate) name: String,
}

impl Job {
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
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let (since, process) = (SystemTime::now(), std::process::id());
        let stamp = since.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let name = format!("{stamp:020}-{process}-{}", COUNT.fetch_add(1, Ordering::Relaxed));
        let here = std::env::current_dir().unwrap_or_default();
        let what = what.replace(['\n', '\r'], " ");
        let job = Job {
            process,
            what,
            folder: here,
            kind,
            state: State::Waits,
            since,
            until: None,
            places: 0,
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
        let folder = folder.to_string_lossy().replace(['\n', '\r'], " ");
        let mut text = format!("{process}\n{kind}\n{state:?}\n{places}\n{folder}\n{what}\n");
        if let Some(end) = until.and_then(|end| end.duration_since(UNIX_EPOCH).ok()) {
            text.push_str(&end.as_nanos().to_string());
        }
        if self.job.held_back {
            text.push_str("\nheld back");
        }
        // Nobody may see an empty file between the truncate and the write of a heartbeat.
        let next = self.path("next");
        fs::write(&next, text)?;
        fs::rename(next, self.path("txt"))
    }
    /// Who holds this job back. A quiet job at the head of the queue lets those already running finish.
    pub fn before(&self, is_calm: bool) -> Option<Vec<Job>> {
        let mut jobs = all(&self.folder);
        jobs.retain(|job| job.name != self.job.name && job.state != State::Rests);
        if let Some(active) = jobs.iter().find(|job| job.kind == Kind::Quiet && job.state == State::Runs) {
            return Some(vec![active.clone()]);
        }
        let in_line = |job: &Job| matches!(job.kind, Kind::Long | Kind::Quiet);
        let earlier = |job: &Job| in_line(job) && job.name < self.job.name;
        match self.job.kind {
            Kind::Short | Kind::Spare => {
                let first = jobs.into_iter().find(|job| earlier(job) && job.state == State::Waits)?;
                (first.kind == Kind::Quiet).then(|| vec![first])
            }
            Kind::Long => {
                jobs.retain(earlier);
                let next = is_calm && jobs.iter().all(|job| job.state == State::Runs);
                (jobs.iter().any(|job| job.kind == Kind::Quiet) || jobs.len() >= if next { MOST } else { LONG })
                    .then_some(jobs)
            }
            Kind::Quiet => {
                if let Some(first) = jobs.iter().find(|job| {
                    (in_line(job) || job.held_back) && job.name < self.job.name && job.state == State::Waits
                }) {
                    return Some(vec![first.clone()]);
                }
                jobs.retain(|job| job.state == State::Runs);
                (!jobs.is_empty()).then_some(jobs)
            }
        }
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

/// Whether nobody holds this file any more.
fn is_left(path: &Path) -> bool {
    // Shared, so that two who look at once do not take each other for the owner.
    File::options().read(true).open(path).is_ok_and(|file| file.try_lock_shared().is_ok())
}

/// All who work or wait, in the order in which they came. What the dead have left is removed.
pub fn all(folder: &Path) -> Vec<Job> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let (path, age) = (entry.path(), |path: &Path| path.metadata().ok()?.modified().ok()?.elapsed().ok());
        if name.contains('.') {
            // Somebody was killed before it was there at all, or between two files.
            let owner = name.trim_start_matches('.').split('.').next().unwrap_or_default();
            let old = age(&path).is_some_and(|age| age > Duration::from_secs(3600));
            if old && !folder.join(owner).exists() {
                let _ = fs::remove_file(path);
            }
            continue;
        }
        if is_left(&path) {
            forget(folder, &name);
            continue;
        }
        let file = folder.join(format!("{name}.txt"));
        let asleep = age(&file).is_some_and(|age| age > ASLEEP);
        let text = fs::read_to_string(file).unwrap_or_default();
        if let Some(mut job) = read(&name, &text) {
            // A stopped holder cannot run its own timer until it wakes up.
            if asleep || job.until.is_some_and(|end| end <= SystemTime::now()) {
                job.state = State::Rests;
            }
            found.push(job);
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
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
            _ => State::Runs,
        },
        places: lines.next()?.parse().ok()?,
        folder: lines.next()?.into(),
        what: lines.next()?.into(),
        since: UNIX_EPOCH + Duration::from_nanos(nanos),
        until: lines.next().and_then(|line| line.parse().ok()).map(|ns| UNIX_EPOCH + Duration::from_nanos(ns)),
        held_back: lines.next() == Some("held back"),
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
