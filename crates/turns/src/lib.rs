//! A line for heavy work on one computer.
//!
//! Ten builds with as many jobs each as there are processors finish later than ten that share them, and whatever is
//! short waits longest. Everybody who builds or tests through this crate takes part, from every folder and program:
//!
//! - All jobs together are about as many as there are processors. Cargo gets its jobs as tokens, and this process adds
//!   some while others leave room, and takes back what cargo does not need.
//! - A short job waits only for a quiet turn. A few processors are kept for those that have just begun.
//! - Long jobs run two at a time, in the order in which they came. The next one also begins when those before it leave
//!   half of the processors free.
//! - A quiet turn measures alone for a bounded time, after earlier jobs finish.
//! - What nobody waits for, such as a build ahead of its time, only gets what all of these leave.
//!
//! There is no process in the background. The state is a folder of locked files, and the system unlocks those of a
//! process that ends, in whatever way.
mod disk;
mod jobs;
mod load;
mod places;
mod quiet;
mod rest;
mod tokens;

pub use disk::free;
use jobs::{BEAT, Ticket};
pub use jobs::{Job, Kind, State};
pub use load::{Load, outside};
pub use places::Places;
use quiet::Delay;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use tokens::Tokens;

/// `off`, or the folder of another line.
pub const SETTING: &str = "AGENTENGINE_TURNS";
/// Set for whatever runs in a turn, so that nothing waits for itself.
const INSIDE: &str = "AGENTENGINE_TURN";
/// So often a job looks at its tokens. A build wants more of them from one moment to the next.
const LOOK: Duration = Duration::from_millis(20);
/// And so often one that nobody waits for looks at the processors of all others.
const GLANCE: Duration = Duration::from_millis(100);
/// A job is young for so long, and may use the places that are kept.
const YOUNG: Duration = Duration::from_secs(10);
/// So many tokens lie ready for a young job, and one for others.
const READY: usize = 2;
/// After so many looks at a token that nobody takes it goes back, and after as many it is tried again.
const PATIENCE: u32 = 10;
/// Processors that are free for so long are free for another long job.
const CALM: Duration = Duration::from_secs(2);

/// At the head of the line a measurement may hold up new work for this long while other jobs finish.
const DRAIN: Duration = Duration::from_secs(120);
/// The longest time a single measurement may have the processors to itself.
pub const MAX_QUIET: Duration = Duration::from_secs(600);

/// The line of this computer.
#[derive(Clone)]
pub struct Line {
    folder: PathBuf,
    all: usize,
    /// This process has its turn there already, so it never waits.
    has_turn: bool,
}

/// Whether this process runs in the turn of another one, which has its share already.
pub fn inside() -> bool {
    std::env::var_os(INSIDE).is_some()
}

fn configured() -> Option<PathBuf> {
    match std::env::var_os(SETTING).filter(|value| !value.is_empty()) {
        Some(own) if own == "off" => None,
        Some(own) => Some(own.into()),
        None => usual(),
    }
}

/// Read the live tickets without creating a line, taking places or tidying up.
/// Resolve a relative line folder from `here`, as if a job started there.
/// Returns `None` when no line is configured and an error for an unreadable line.
pub fn snapshot(here: &Path) -> io::Result<Option<Vec<Job>>> {
    configured().map(|folder| jobs::scan(&here.join(folder).join("jobs"), false)).transpose()
}

/// Keep a linked checkout's build in use for the lifetime of a command, independent of
/// its line and of any reservation that might expire first. Every linked worktree has a
/// regular `.git` file of its own. A command in a submodule can use the outer build too.
pub fn using(folder: &Path) -> io::Result<Vec<fs::File>> {
    let mut locks = Vec::new();
    for parent in folder.canonicalize()?.ancestors() {
        let marker = parent.join(".git");
        match fs::symlink_metadata(&marker) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
            Ok(data) if data.is_file() => {}
            _ => continue,
        }
        let file = fs::File::open(marker)?;
        file.try_lock_shared().map_err(|e| match e {
            fs::TryLockError::WouldBlock => io::Error::other("the worktree is being cleaned"),
            fs::TryLockError::Error(error) => error,
        })?;
        locks.push(file);
    }
    Ok(locks)
}

/// Exclude commands using a linked worktree until the returned file is dropped.
/// Git must still be able to read the marker for the final check before cleanup.
pub fn cleaning(folder: &Path) -> io::Result<fs::File> {
    let file = fs::File::open(folder.join(".git"))?;
    #[cfg(not(windows))]
    file.try_lock()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::LockFile;
        // Windows enforces byte locks on reads. One byte at 4 GiB is beyond the
        // marker but inside the whole-file shared lock taken by `using`.
        // SAFETY: this is an open file handle, kept until cleanup finishes.
        #[allow(unsafe_code)]
        if unsafe { LockFile(file.as_raw_handle(), 0, 1, 1, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(file)
}

impl Line {
    /// `None` when it is switched off, or when its folder cannot be used: that must not keep anybody from working.
    pub fn here() -> Option<Self> {
        let folder = configured()?;
        let line = Self::at(&folder, std::thread::available_parallelism().map_or(4, usize::from)).ok()?;
        Some(Self { has_turn: inside(), ..line })
    }
    /// A line in this folder, for so many processors. A turn in the line of this computer is none in this one.
    pub fn at(folder: &Path, all: usize) -> io::Result<Self> {
        fs::create_dir_all(folder.join("jobs"))?;
        fs::create_dir_all(folder.join("places"))?;
        // Some disks in a network have no locks.
        let probe = places::open(&folder.join("probe"))?;
        probe.lock_shared()?;
        Ok(Self { folder: folder.to_owned(), all, has_turn: false })
    }
    pub fn folder(&self) -> &Path {
        &self.folder
    }
    /// How many processors there are to share.
    pub fn len(&self) -> usize {
        self.all
    }
    pub fn is_empty(&self) -> bool {
        self.all == 0
    }
    /// Who works and who waits, in the order in which they came.
    pub fn jobs(&self) -> Vec<Job> {
        jobs::all(&self.folder.join("jobs"))
    }
    /// For somebody who does several things at once by himself, and takes a place for each.
    pub fn places(&self) -> Places {
        Places::new(&self.folder.join("places"), self.all)
    }

    /// Begin at once unless a measurement has the line.
    pub fn short(&self, what: &str) -> io::Result<Turn> {
        self.begin(what, Kind::Short)
    }
    /// As for a short job, but only use what nobody else wants. No place is taken for it.
    pub fn spare(&self, what: &str) -> io::Result<Turn> {
        self.begin(what, Kind::Spare)
    }
    fn begin(&self, what: &str, kind: Kind) -> io::Result<Turn> {
        Ok(self.take(what, kind, Duration::ZERO, DRAIN, |_| true)?.expect("the callback always waits"))
    }
    /// Begin when it is the turn of this one. Until then `wait` is called several times a second with those who
    /// came before, and can give up with `false`.
    pub fn long(&self, what: &str, wait: impl FnMut(&[Job]) -> bool) -> io::Result<Option<Turn>> {
        self.take(what, Kind::Long, Duration::ZERO, DRAIN, wait)
    }
    /// Wait in the long line to measure alone for up to `most`, at most ten minutes. As in [Self::long],
    /// `wait` may give up. Once first, allow two minutes for running jobs to finish before returning a timeout.
    /// The turn ends on drop or at the limit, even when the command goes on.
    pub fn quiet(&self, what: &str, most: Duration, wait: impl FnMut(&[Job]) -> bool) -> io::Result<Option<Turn>> {
        if most.is_zero() || most > MAX_QUIET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "quiet needs a positive time of at most 10 minutes",
            ));
        }
        self.take(what, Kind::Quiet, most, DRAIN, wait)
    }

    /// As [Self::quiet], with the usual reservation for the line at the time of admission.
    /// Three minutes, or one once other jobs have waited more than ten minutes today.
    pub fn quiet_default(&self, what: &str, wait: impl FnMut(&[Job]) -> bool) -> io::Result<Option<Turn>> {
        self.take(what, Kind::Quiet, Duration::ZERO, DRAIN, wait)
    }

    /// Register a check before it waits for the gate lock. Join the processor queue only when it has
    /// the lock, behind any measurements already waiting. The caller keeps the file locked for the check.
    pub fn gate(&self, full: bool, path: &Path, lock: &fs::File) -> io::Result<Turn> {
        let (what, kind) =
            if full { ("agentengine-gate check --full", Kind::Long) } else { ("agentengine-gate check", Kind::Short) };
        let jobs = self.folder.join("jobs");
        let waiting = Ticket::start(&jobs, what, kind, Some(path), true)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                eprintln!("Waiting for another {}check", if full { "full " } else { "" });
                lock.lock()?;
            }
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        let order = places::open(&self.folder.join("order"))?;
        jobs::enter(&order)?;
        let ticket = Ticket::start(&jobs, what, kind, Some(path), false)?;
        drop(waiting);
        let mut told = false;
        let turn = self.admit(ticket, order, Duration::ZERO, DRAIN, |_| {
            if full && !std::mem::replace(&mut told, true) {
                eprintln!("Waiting for a long turn");
            }
            true
        })?;
        Ok(turn.expect("the gate always waits"))
    }

    fn take(
        &self,
        what: &str,
        kind: Kind,
        most: Duration,
        drain: Duration,
        wait: impl FnMut(&[Job]) -> bool,
    ) -> io::Result<Option<Turn>> {
        if self.has_turn && std::env::var_os(INSIDE).is_some_and(|kind| kind == Kind::Quiet.name()) {
            // Keep the outer deadline and environment, even for a spare job.
            return Ok(Some(Turn::inherited()));
        }
        if self.has_turn && kind == Kind::Quiet {
            return Err(io::Error::other("a quiet turn cannot start inside an ordinary turn"));
        }
        // Publish the decision before another job decides. Otherwise a short job and a measurement can
        // each see the other waiting and both start. Never hold this lock over a callback, sleep or command.
        let order = places::open(&self.folder.join("order"))?;
        jobs::enter(&order)?;
        let ticket = Ticket::new(&self.folder.join("jobs"), what, kind)?;
        self.admit(ticket, order, most, drain, wait)
    }

    fn admit(
        &self,
        mut ticket: Ticket,
        order: fs::File,
        most: Duration,
        drain: Duration,
        mut wait: impl FnMut(&[Job]) -> bool,
    ) -> io::Result<Option<Turn>> {
        let kind = ticket.job.kind;
        let (mut beat, mut told) = (Instant::now(), None);
        let (mut places, mut calm) = (self.places(), Instant::now());
        let mut clearing: Option<(Instant, String)> = None;
        let mut delay: Option<Delay> = None;
        loop {
            if self.has_turn {
                break;
            }
            if let Some((began, running)) = &clearing
                && began.elapsed() >= drain
            {
                let held = delay.take().map_or(Duration::ZERO, |delay| delay.finish(&ticket.job));
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "no quiet after {} s, still running at the last look: {running}. Others waited {:.2} s in total",
                        drain.as_secs(),
                        held.as_secs_f64()
                    ),
                ));
            }
            let before = match ticket.before(calm.elapsed() > CALM) {
                Some(jobs) => jobs,
                None if kind == Kind::Quiet => {
                    // A test runner can own places directly, without a ticket of its own.
                    // As for ordinary builds, replace places held by sleeping jobs.
                    let free = places.take(self.all, true, 0);
                    if free == self.all {
                        break;
                    }
                    // A suspended measurement can still hold its locks after its deadline.
                    let replacements = || {
                        self.jobs()
                            .iter()
                            .filter(|j| j.state == State::Rests)
                            .map(|j| j.places.min(self.all))
                            .sum::<usize>()
                    };
                    let need = self.all - free;
                    let more = replacements();
                    if more >= need && places.take(need, true, more) == need && replacements() >= need {
                        break;
                    }
                    places.give(places.held());
                    Vec::new()
                }
                None => break,
            };
            if matches!(kind, Kind::Short | Kind::Spare) && !ticket.job.held_back {
                ticket.job.held_back = true;
                ticket.tell()?;
            }
            if kind == Kind::Quiet && before.iter().all(|job| job.state == State::Runs && job.kind != Kind::Quiet) {
                // Time in the queue does not use up the two minutes at its head.
                let (_, running) = clearing.get_or_insert_with(|| (Instant::now(), String::new()));
                *running = if before.is_empty() {
                    "a program holding processor places directly".into()
                } else {
                    before.iter().map(Job::to_string).collect::<Vec<_>>().join(", ")
                };
                if ticket.job.until.is_none() {
                    let start = Instant::now();
                    delay = Some(Delay::new(&self.folder, start, start + drain));
                    ticket.job.until = Some(SystemTime::now() + drain);
                    ticket.tell()?;
                }
            }
            if beat.elapsed() >= BEAT {
                ticket.tell()?;
                if let Some(delay) = &mut delay {
                    delay.sample(&ticket.job);
                }
                beat = Instant::now();
            }
            order.unlock()?;
            if let Some(quiet) = before.iter().find(|job| job.kind == Kind::Quiet && job.until.is_some()) {
                let now = (quiet.name.clone(), quiet.state);
                if told.as_ref() != Some(&now) {
                    eprintln!("{}", quiet.notice());
                    told = Some(now);
                }
            }
            if !wait(&before) {
                if let Some(delay) = delay {
                    delay.finish(&ticket.job);
                }
                return Ok(None);
            }
            if kind == Kind::Long && places.free() < self.all.div_ceil(2) {
                calm = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(100));
            jobs::enter(&order)?;
        }
        ticket.job.state = State::Runs;
        if kind == Kind::Quiet {
            let most = if most.is_zero() { quiet::usual(&self.folder, SystemTime::now()) } else { most };
            return Turn::quiet(self, ticket, places, most, delay).map(Some);
        }
        ticket.tell()?;
        drop(order);
        Turn::new(self, ticket).map(Some)
    }
}

/// Not in the folder for temporary files, which is another one for some programs.
fn usual() -> Option<PathBuf> {
    let folder = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        std::env::home_dir()?.join("Library/Caches")
    } else if cfg!(windows) {
        folder("LOCALAPPDATA")?
    } else {
        folder("XDG_CACHE_HOME").or_else(|| Some(std::env::home_dir()?.join(".cache")))?
    };
    Some(base.join("agentengine-turns"))
}

/// The share of one job, until it is dropped. A thread changes it while the job runs.
pub struct Turn {
    /// For `CARGO_MAKEFLAGS`, if cargo gets its jobs one by one.
    flags: Option<String>,
    /// How many jobs it may have at the start.
    jobs: usize,
    kind: Kind,
    deadline: Option<Instant>,
    end: Option<Sender<()>>,
    thread: Option<JoinHandle<Duration>>,
}

impl Turn {
    fn limit(line: &Line) -> usize {
        let limit = std::env::var("CARGO_BUILD_JOBS").ok().and_then(|text| text.parse::<usize>().ok());
        limit.filter(|limit| *limit > 0).unwrap_or(line.all).min(line.all).max(1)
    }

    fn inherited() -> Self {
        Self { flags: None, jobs: 0, kind: Kind::Quiet, deadline: None, end: None, thread: None }
    }

    /// End of the reservation made by [Line::quiet]. An inherited turn makes no new reservation.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn quiet(
        line: &Line,
        mut ticket: Ticket,
        mut places: Places,
        most: Duration,
        delay: Option<Delay>,
    ) -> io::Result<Self> {
        // No pipe: after the deadline cargo must be able to finish without our token thread.
        debug_assert_eq!(places.held(), line.all);
        let start = Instant::now();
        let deadline = start + most;
        let mut delay = delay.unwrap_or_else(|| Delay::new(&line.folder, start, deadline));
        delay.reserve(deadline);
        ticket.job.until = Some(SystemTime::now() + most);
        ticket.job.places = places.held();
        ticket.tell()?;
        let (end, ends) = channel();
        let thread = std::thread::Builder::new().name("quiet".into()).spawn(move || {
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                if ends.recv_timeout(BEAT.min(left)) != Err(RecvTimeoutError::Timeout) || left <= BEAT {
                    break;
                }
                let _ = ticket.tell();
                delay.sample(&ticket.job);
            }
            let held = delay.finish(&ticket.job);
            places.give(places.held());
            held
        })?;
        Ok(Self {
            flags: None,
            jobs: Self::limit(line),
            kind: Kind::Quiet,
            deadline: Some(deadline),
            end: Some(end),
            thread: Some(thread),
        })
    }

    fn new(line: &Line, ticket: Ticket) -> io::Result<Self> {
        let limit = Self::limit(line);
        let tokens = Tokens::new(ticket.path("jobs"));
        let (flags, kind) = (tokens.as_ref().map(Tokens::flags), ticket.job.kind);
        let mut share =
            Share { line: line.clone(), ticket, places: line.places(), tokens, limit, given: 0, more: 0, spare: 1 };
        // Without tokens it keeps what it has at the start, and the least is what it would get beside others.
        let jobs = match (&share.tokens, kind) {
            (Some(_), _) => limit,
            (None, Kind::Spare) => share.places.free().min(limit) / 2,
            (None, _) => share.places.take(limit, kind == Kind::Short, 0).max(line.all / 4),
        };
        if kind != Kind::Spare {
            share.begin();
        }
        let (end, ends) = channel();
        let thread = std::thread::Builder::new().name("turn".into()).spawn(move || {
            share.tend(&ends);
            Duration::ZERO
        })?;
        Ok(Self { flags, jobs: jobs.max(1), kind, deadline: None, end: Some(end), thread: Some(thread) })
    }

    /// Tell a program, such as cargo, how much it may do at once.
    pub fn equip(&self, command: &mut Command) {
        if self.thread.is_none() {
            return;
        }
        command.env(INSIDE, self.kind.name()).env("CARGO_BUILD_JOBS", self.jobs.to_string());
        if let Some(flags) = &self.flags {
            command.env("CARGO_MAKEFLAGS", flags);
        }
    }

    /// Release this turn and report the combined wait of other jobs during a quiet turn.
    pub fn finish(mut self) -> Duration {
        self.stop()
    }

    fn stop(&mut self) -> Duration {
        drop(self.end.take());
        self.thread.take().and_then(|thread| thread.join().ok()).unwrap_or_default()
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the thread of a turn knows.
struct Share {
    line: Line,
    // Release the places before the ticket, so the next measurement can take them all.
    places: Places,
    ticket: Ticket,
    tokens: Option<Tokens>,
    /// The most jobs that it may have.
    limit: usize,
    /// So many tokens are in the pipe or used.
    given: usize,
    /// Places of others who sleep.
    more: usize,
    /// How many share what is left, for one that nobody waits for.
    spare: usize,
}

impl Share {
    fn is_young(&self) -> bool {
        self.ticket.job.kind == Kind::Short && self.ticket.job.since.elapsed().is_ok_and(|age| age < YOUNG)
    }
    /// One place is for the first job, which cargo runs without a token.
    fn begin(&mut self) {
        let wanted = if self.tokens.is_some() { READY + 1 } else { 0 };
        self.places.take(wanted.min(self.limit), self.is_young(), 0);
        self.put(self.places.held().saturating_sub(1));
    }
    fn put(&mut self, count: usize) {
        if let Some(tokens) = &self.tokens {
            tokens.put(count);
            self.given += count;
        }
    }

    /// As many tokens as there are processors that nobody has now. What it holds is not locked, so others never find
    /// less than they would without it.
    fn tend_spare(&mut self) {
        let free = self.places.free() / self.spare.max(1);
        let Some(tokens) = &self.tokens else { return };
        let (idle, most) = (tokens.take(), free.min(self.limit).saturating_sub(1));
        self.given -= idle;
        self.put(most.saturating_sub(self.given));
    }

    fn tend(mut self, ends: &std::sync::mpsc::Receiver<()>) {
        let is_spare = self.ticket.job.kind == Kind::Spare;
        let look = if is_spare { GLANCE } else { LOOK };
        let (mut idle_for, mut pause) = (0, 0);
        let (mut beat, mut second, mut told) = (Instant::now(), Instant::now(), usize::MAX);
        let mut rest = rest::Rest::new();
        while ends.recv_timeout(look) == Err(RecvTimeoutError::Timeout) {
            if second.elapsed() > Duration::from_secs(1) {
                second = Instant::now();
                let sleeps = |job: &Job| job.state == State::Rests && job.process != self.ticket.job.process;
                let jobs = self.line.jobs();
                self.more = jobs.iter().filter(|job| sleeps(job)).map(|job| job.places).sum();
                self.spare = jobs.iter().filter(|job| job.kind == Kind::Spare && job.state == State::Runs).count();
                let state = if rest.is_long() { State::Rests } else { State::Runs };
                if state == State::Rests && !is_spare {
                    self.rest();
                }
                if told != self.places.held() || state != self.ticket.job.state || beat.elapsed() > BEAT {
                    (beat, told) = (Instant::now(), self.places.held());
                    (self.ticket.job.places, self.ticket.job.state) = (told, state);
                    let _ = self.ticket.tell();
                }
            }
            if is_spare {
                self.tend_spare();
                continue;
            }
            if self.ticket.job.state == State::Rests {
                self.rest();
                continue;
            }
            let Some(tokens) = &self.tokens else { continue };
            let idle = tokens.take();
            // The place of its first job, unless none was free.
            let own = self.places.held() - self.given;
            let ready = if self.is_young() { READY } else { 1 };
            if idle == 0 {
                (idle_for, pause) = (0, u32::saturating_sub(pause, 1));
                // All are used, so it could want more. Twice as many each time, or two who begin would take all.
                if pause == 0 {
                    let wanted = self.given.max(1).min((self.limit - 1).saturating_sub(self.given));
                    let got = self.places.take(wanted + 1 - own, self.is_young(), self.more);
                    self.put((got + own).saturating_sub(1));
                }
                continue;
            }
            idle_for += 1;
            let mut back = idle.saturating_sub(ready);
            if ready == 1 && idle_for > PATIENCE {
                (back, pause) = (idle, PATIENCE);
            }
            tokens.put(idle - back);
            self.given -= back;
            self.places.give(back);
        }
    }

    fn rest(&mut self) {
        let Some(tokens) = &self.tokens else { return };
        self.given -= tokens.take();
        let back = self.places.held() - self.given;
        if back == 0 {
            return;
        }
        // Never leave an inflated count that could let a measurement replace somebody
        // else's lock. Publish the smaller count before making these places available.
        if self.ticket.job.state == State::Rests {
            self.ticket.job.places = self.given;
            let _ = self.ticket.tell();
        }
        self.places.give(back);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suspended_measurement_cannot_hold_the_next_one_past_its_deadline() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-suspended-{}", std::process::id()));
        let line = Line::at(&folder, 4).unwrap();
        let mut held = line.places();
        let mut previous = Ticket::new(&folder.join("jobs"), "previous", Kind::Quiet).unwrap();
        previous.job.state = State::Runs;
        previous.job.places = held.take(4, true, 0);
        previous.job.until = Some(SystemTime::UNIX_EPOCH);
        previous.tell().unwrap();
        let next = line.quiet("next", BEAT, |_| false).unwrap().unwrap();
        assert_eq!(line.jobs().iter().find(|job| job.what == "next").unwrap().places, 4);
        drop((next, held, previous));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_blocker_vanishing_after_the_deadline_cannot_start_a_measurement() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-deadline-{}", std::process::id()));
        let line = Line::at(&folder, 4).unwrap();
        let mut running = Some(line.short("blocker").unwrap());
        let limit = Duration::from_millis(10);
        let result = line.take("measure", Kind::Quiet, BEAT, limit, |_| {
            std::thread::sleep(limit);
            drop(running.take());
            true
        });
        let error = result.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("blocker"));
        assert!(line.jobs().is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn quiet_times_out_only_at_the_front_and_names_only_running_jobs() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-timeout-{}", std::process::id()));
        let line = Line::at(&folder, 4).unwrap();
        let jobs = folder.join("jobs");
        let mut earlier = Some(Ticket::new(&jobs, "earlier", Kind::Long).unwrap());
        let waiting = Ticket::new(&jobs, "waiting", Kind::Spare).unwrap();
        let mut idle = Ticket::new(&jobs, "resting", Kind::Long).unwrap();
        idle.job.state = State::Rests;
        idle.tell().unwrap();
        let active = line.short("running build").unwrap();
        let mut seen = Vec::new();
        let result = line.take("measure", Kind::Quiet, BEAT, Duration::from_millis(20), |before| {
            seen.push(before[0].what.clone());
            drop(earlier.take());
            true
        });
        let error = result.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(seen, ["earlier", "running build"]);
        let message = error.to_string();
        assert!(message.contains("running build") && !message.contains("resting") && !message.contains("waiting"));
        assert!(!line.jobs().iter().any(|job| job.kind == Kind::Quiet));
        drop(active);
        // Neither the sleeper nor the waiting spare is in the way.
        let turn = line.quiet("retry", BEAT, |_| false).unwrap().unwrap();
        drop((turn, idle, waiting));
        fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn one_that_nobody_waits_for_gets_what_others_leave() {
        let folder = std::env::temp_dir().join(format!("agentengine-turns-spare-{}", std::process::id()));
        let line = Line::at(&folder, 6).unwrap();
        let ticket = Ticket::new(&folder.join("jobs"), "ahead", Kind::Spare).unwrap();
        let tokens = Tokens::new(ticket.path("jobs"));
        let mut share =
            Share { line: line.clone(), ticket, places: line.places(), tokens, limit: 6, given: 0, more: 0, spare: 1 };
        let mut given = || {
            share.tend_spare();
            share.given
        };
        // One processor is for its first job. All of them are still free for others.
        assert_eq!(given(), 5);
        let mut others = line.places();
        assert_eq!(others.take(4, true, 0), 4);
        assert_eq!(given(), 1);
        assert_eq!((others.take(9, true, 0), given()), (2, 0));
        others.give(6);
        assert_eq!(given(), 5);
        // What its jobs use now goes away when they give it back.
        let cargo = |share: &Share| share.tokens.as_ref().map_or(0, Tokens::take);
        assert_eq!(cargo(&share), 5);
        others.take(6, true, 0);
        share.tend_spare();
        assert_eq!(share.given, 5);
        share.tokens.as_ref().unwrap().put(5);
        share.tend_spare();
        assert_eq!((share.given, cargo(&share)), (0, 0));
        drop(share);
        fs::remove_dir_all(folder).unwrap();
    }
}
