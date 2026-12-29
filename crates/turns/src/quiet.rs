//! How long others wait for measurements. Only a UTC day number and a total in nanoseconds
//! survive a turn. Each line has its own total, including a line made by a test.
use crate::jobs::{self, Job, State};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOTAL: &str = "quiet-time";
const DAY: u64 = 86_400;
const BUDGET: Duration = Duration::from_secs(600);

fn today(time: SystemTime) -> (u64, Duration) {
    let age = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let day = age.as_secs() / DAY;
    (day, age - Duration::from_secs(day * DAY))
}

fn open(folder: &Path, write: bool) -> std::io::Result<File> {
    let path = folder.join(TOTAL);
    match fs::symlink_metadata(&path) {
        Ok(data) if data.is_file() => File::options().read(true).write(write).open(path),
        Ok(_) => Err(std::io::ErrorKind::InvalidData.into()),
        Err(e) if write && e.kind() == std::io::ErrorKind::NotFound => {
            File::options().read(true).write(true).create_new(true).open(path)
        }
        Err(e) => Err(e),
    }
}

fn read(file: &File) -> Option<(u64, Duration)> {
    let mut text = String::new();
    file.take(64).read_to_string(&mut text).ok()?;
    let (date, nanos) = text.trim().split_once(' ')?;
    Some((date.parse().ok()?, Duration::from_nanos(nanos.parse().ok()?)))
}

pub(super) fn usual(folder: &Path, now: SystemTime) -> Duration {
    let used = open(folder, false).ok().and_then(|f| read(&f));
    Duration::from_secs(if used.is_some_and(|(day, d)| day == today(now).0 && d > BUDGET) { 60 } else { 180 })
}

/// Sample on the existing heartbeat and once on release, including the time spent draining.
/// Count disjoint intervals, clipping new arrivals to their actual wait. No list of names, and
/// no watcher after the reservation expires. A waiter killed between samples can go unseen.
pub(super) struct Delay {
    folder: PathBuf,
    last: Instant,
    until: Instant,
    total: Duration,
    day: u64,
    today: Duration,
}

impl Delay {
    pub fn new(folder: &Path, start: Instant, until: Instant) -> Self {
        Self { folder: folder.to_owned(), last: start, until, total: Duration::ZERO, day: 0, today: Duration::ZERO }
    }

    pub fn reserve(&mut self, until: Instant) {
        self.until = until;
    }

    pub fn sample(&mut self, owner: &Job) {
        let now = Instant::now();
        let end = now.min(self.until);
        let wall = SystemTime::now().checked_sub(now - end).unwrap_or(UNIX_EPOCH);
        let jobs = jobs::scan(&self.folder.join("jobs"), false).unwrap_or_default();
        // Only the head measurement counts. A lock waiter has yet to join the processor queue.
        let waiting = jobs.iter().filter(|j| j.name != owner.name && j.state == State::Waits && !j.gate_wait);
        self.add(end, wall, waiting.map(|j| j.since));
    }

    fn add(&mut self, end: Instant, wall: SystemTime, waiting: impl Iterator<Item = SystemTime>) {
        let span = end.saturating_duration_since(self.last);
        self.last = end;
        let (day, since_midnight) = today(wall);
        if self.day != day {
            self.day = day;
            self.today = Duration::ZERO;
        }
        for since in waiting {
            let delay = wall.duration_since(since).unwrap_or_default().min(span);
            self.today = self.today.saturating_add(delay.min(since_midnight));
            self.total = self.total.saturating_add(delay);
        }
    }

    pub fn finish(mut self, owner: &Job) -> Duration {
        self.sample(owner);
        // A failed accounting write must never keep the next build waiting.
        if !self.today.is_zero() {
            let _ = self.save();
        }
        self.total
    }

    fn save(&self) -> std::io::Result<()> {
        self.save_to(open(&self.folder, true)?)
    }

    fn save_to(&self, mut file: File) -> std::io::Result<()> {
        file.try_lock()?;
        // A child starting on another thread may still hold a copy of this
        // handle. Release the lock before the next turn records its wait.
        let saved = self.write_total(&mut file);
        saved.and(file.unlock())
    }

    fn write_total(&self, file: &mut File) -> std::io::Result<()> {
        let previous = match read(file) {
            // A suspended owner may wake after another day has already been recorded.
            Some((day, _)) if day > self.day => return Ok(()),
            Some((day, used)) if day == self.day => used,
            _ => Duration::ZERO,
        };
        let nanos = previous.saturating_add(self.today).as_nanos().min(u128::from(u64::MAX));
        file.rewind()?;
        file.set_len(0)?;
        writeln!(file, "{} {nanos}", self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_releases_the_daily_total_even_if_another_handle_remains_open() {
        let folder = std::env::temp_dir().join(format!("agentengine-quiet-handle-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let start = Instant::now();
        let mut delay = Delay::new(&folder, start, start + BUDGET);
        let wall = UNIX_EPOCH + Duration::from_secs(20);
        delay.add(start + Duration::from_secs(1), wall, [UNIX_EPOCH].into_iter());
        let file = open(&folder, true).unwrap();
        let other = file.try_clone().unwrap();
        delay.save_to(file).unwrap();
        delay.save().unwrap();
        assert_eq!(std::fs::read_to_string(folder.join(TOTAL)).unwrap(), "0 2000000000\n");
        drop(other);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn disjoint_intervals_and_new_arrivals_use_only_their_share_of_the_day() {
        let folder = std::env::temp_dir().join(format!("agentengine-quiet-day-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let start = Instant::now();
        let wall = UNIX_EPOCH + Duration::from_secs(123 * DAY + 1000);
        let mut delay = Delay::new(&folder, start, start + BUDGET);
        let sec = Duration::from_secs;
        let arrivals = [wall, wall + sec(100)];
        delay.add(start + sec(200), wall + sec(200), arrivals.into_iter());
        delay.add(start + sec(200), wall + sec(200), arrivals.into_iter());
        delay.add(start + sec(350), wall + sec(350), arrivals.into_iter());
        assert_eq!(delay.total, BUDGET);
        delay.save().unwrap();
        assert_eq!(usual(&folder, wall), sec(180));
        let mut later = Delay::new(&folder, start, start + BUDGET);
        later.add(start + sec(1), wall + sec(1), [wall].into_iter());
        later.save().unwrap();
        assert_eq!(usual(&folder, wall), sec(60));
        assert_eq!(usual(&folder, wall + sec(DAY)), sec(180));
        let midnight = UNIX_EPOCH + sec(124 * DAY);
        later.add(start + sec(10), midnight + sec(4), [midnight - sec(5)].into_iter());
        assert_eq!((later.total, later.today), (sec(10), sec(4)));
        later.save().unwrap();
        delay.save().unwrap();
        assert_eq!(std::fs::read_to_string(folder.join(TOTAL)).unwrap(), "124 4000000000\n");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
