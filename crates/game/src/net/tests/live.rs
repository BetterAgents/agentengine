use super::*;
use crate::net::Joining;
use agentengine_net::peer::Patience;
use std::io::{BufRead, Write};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

/// Rounds and not seconds: on a busy computer 50 of them can take 12 s. On a free one all take as long.
/// Longer than a room waits for the other side, so that the room says what was missing.
pub(in crate::net) fn wait<T>(mut test: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    for _ in 0..10_000 {
        if let Some(value) = test()? {
            return Ok(value);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    Err(Fault::new("the local test session did not advance").fix("inspect the peer events and the first skipped tick"))
}
/// The guest opens its endpoint and the host lets it in, while no game takes a step. That can last, and a host sends away
/// who plays already and takes no step for ten seconds.
pub(in crate::net) fn enter<G: Multiplayer>(join: &mut Joining<G>) -> Result {
    wait(|| {
        assert!(join.poll()?.is_none());
        Ok(join.is_in().then_some(()))
    })
}
/// The ticks of a room in real time. A computer that was late for a moment makes up for it. For one that stood still
/// nobody does, like in a game: a host that hurries sends more than a line takes.
#[cfg(any(feature = "mods", feature = "voice"))]
pub(in crate::net) struct Pace {
    next: Instant,
    patience: Patience,
    limit: Duration,
}
#[cfg(any(feature = "mods", feature = "voice"))]
impl Pace {
    pub fn new(limit: Duration) -> Self {
        Self { next: Instant::now(), patience: Patience::default(), limit }
    }
    /// Waits for the next tick, and returns whether there is one before the limit.
    pub fn goes_on(&mut self) -> bool {
        let now = Instant::now();
        self.next += Duration::from_nanos(1_000_000_000 / u64::from(Tick::RATE));
        if now > self.next + Duration::from_millis(250) {
            self.next = now;
        }
        std::thread::sleep(self.next - now.min(self.next));
        self.patience.spent() < self.limit
    }
}
/// No input of this guest comes too late for the next step of the host, which stands still until then.
pub(in crate::net) fn hear<G: Multiplayer>(host: &mut Room<G>, guest: &mut Room<G>) -> Result {
    wait(|| {
        let is_ready = host.connection.has_heard(&host.host.session, &guest.connection)?;
        if !is_ready {
            guest.step()?;
        }
        Ok(is_ready.then_some(()))
    })
}
/// The guest presses these keys and reads them once or twice. The host has not heard of them yet, so what the guest shows
/// afterwards is its own prediction.
pub(in crate::net) fn press<G: Multiplayer>(host: &mut Room<G>, guest: &mut Room<G>, keys: &[&str]) -> Result {
    // Nobody predicts far beyond the last motor, and that of the join can be old.
    wait(|| {
        host.step()?;
        hear(host, guest)?;
        guest.step()?;
        let motor = guest.connection.stats(HOST)?.prediction.confirmed;
        Ok(motor.filter(|motor| motor.0 + 8 > host.tick().0).map(drop))
    })?;
    hear(host, guest)?;
    keys.iter().try_for_each(|key| guest.key(key, true))?;
    let before = guest.connection.next_input();
    // After a join over a line that was slow for a moment, there is no room for an input until the host has gone on.
    wait(|| {
        if guest.connection.next_input() == before {
            guest.step()?;
        }
        if guest.connection.next_input() == before {
            host.step()?;
            hear(host, guest)?;
            return Ok(None);
        }
        Ok(Some(()))
    })
}
pub(in crate::net) fn ticket<G: Multiplayer>(host: &mut Room<G>) -> Result<Invitation> {
    // The host stands still meanwhile, or a game that does something in its first seconds is over before anybody comes.
    let opened = wait(|| Ok(host.connection.can_invite().then_some(())));
    // Only a step tells why it did not open.
    host.step()?;
    opened?;
    host.connection.invite(Duration::from_secs(600))
}
pub(in crate::net) fn pair<G: Multiplayer>(host: &mut Room<G>, folder: &std::path::Path) -> Result<Room<G>> {
    let pass = ticket(host)?;
    let mut join = Room::join_in(folder, None, Route::local(), &pass)?;
    enter(&mut join)?;
    let mut guest = wait(|| {
        host.step()?;
        join.poll()
    })?;
    wait(|| {
        guest.step()?;
        host.step()?;
        Ok((guest.connection.roster() == host.connection.roster()).then_some(()))
    })?;
    Ok(guest)
}

#[test]
fn the_live_room_moves_each_player_once_and_stops_when_the_host_leaves() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Line>::host_in(folder.path(), 7, None, Route::local(), true)?;
    host.record()?;
    let mut guest = pair(&mut host, folder.path())?;
    assert!(guest.record().is_err());
    assert_eq!(guest.connection.local(), 2);
    assert_eq!(guest.connection.roster(), [1, 2]);
    assert_eq!(host.game().joined, [1, 2]);
    assert!(!guest.connection.is_host());
    assert!(guest.connection.invite(Duration::from_secs(2)).is_err());
    assert!(guest.connection.remove(1).is_err());
    let before = host.connection.stats(2)?.input.applied;
    host.key("left", true)?;
    guest.key("right", true)?;
    for _ in 0..60 {
        guest.step()?;
        host.step()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    host.key("left", false)?;
    // The guest can have waited for room for its first input.
    wait(|| {
        guest.step()?;
        host.step()?;
        Ok((guest.game().x[1] >= 55 && guest.game().x[0] == -60).then_some(()))
    })?;
    assert_eq!(host.game().steps as u64, host.tick().0);
    // At most 25 inputs from before the key were on their way.
    let applied = host.connection.stats(2)?.input.applied - before;
    assert!(host.game().x[1] as u64 + 25 >= applied, "{} of {applied}", host.game().x[1]);
    assert_eq!(guest.game().steps, 0);
    assert_eq!(host.connection.stats(2)?.route.path, Path::Direct);
    assert!(guest.connection.stats(HOST)?.route.received > 1000);
    let replay = host.finish()?;
    host.close();
    assert!(agentengine_sim::check::<crate::State<Line>>(&replay)?.difference.is_none());
    let fault = wait(|| Ok(guest.step().err()))?;
    assert!(fault.cause.contains("closed"), "{fault}");
    assert!(guest.step().is_err());
    assert!(!folder.path().join(".x/socket").exists());
    Ok(())
}

#[test]
fn rejoining_needs_a_new_pass_and_a_fresh_identity() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Line>::host_in(folder.path(), 7, None, Route::local(), false)?;
    let guest = pair(&mut host, folder.path())?;
    assert_eq!(host.connection.roster(), [2]);
    assert_eq!(host.game().joined, [2]);
    drop(guest);
    wait(|| {
        host.step()?;
        Ok(host.connection.roster().is_empty().then_some(()))
    })?;
    let next = pair(&mut host, folder.path())?;
    assert_eq!(next.connection.local(), 3);
    assert_eq!(host.game().joined, [2, 3]);
    assert!(matches!(host.connection.change(), Some(Change::Joined(2))));
    assert!(matches!(host.connection.change(), Some(Change::Left { id: 2, .. })));
    assert!(matches!(host.connection.change(), Some(Change::Joined(3))));
    host.connection.remove(3)?;
    host.step()?;
    assert!(host.connection.roster().is_empty());
    assert!(matches!(host.connection.change(), Some(Change::Left { id: 3, .. })));
    assert!(host.connection.change().is_none());
    Ok(())
}

// The child's only invitation travels through its private standard input.
#[test]
fn second_process() -> Result {
    if std::env::var_os("AGENTENGINE_TEST_GUEST").is_none() {
        return Ok(());
    }
    let mut private = String::new();
    std::io::stdin().lock().read_line(&mut private)?;
    let pass = Invitation::parse(&private)?;
    let mut join = Room::<Line>::join_in(".", None, Route::local(), &pass)?;
    let mut guest = wait(|| join.poll())?;
    guest.key("right", true)?;
    let mut patience = Patience::default();
    guest.headless(|g| {
        assert_eq!(g.game().steps, 0);
        assert!(patience.spent() < Duration::from_secs(8));
        Ok(g.game().x[1] < 10)
    })
}

#[test]
fn a_paced_authority_and_a_guest_in_two_processes() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Line>::host_in(folder.path(), 7, None, Route::local(), false)?;
    let pass = ticket(&mut host)?;
    let mut child = Process::new(std::env::current_exe()?)
        .args(["--exact", "net::tests::live::second_process", "--nocapture"])
        .env("AGENTENGINE_TEST_GUEST", "1")
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    writeln!(child.stdin.take().unwrap(), "{}", pass.text())?;
    let started = Instant::now();
    let (mut moved, mut patience) = (0, Patience::default());
    let outcome = host.headless(|room| {
        moved = room.game().x[1];
        // The child has its own limit as soon as it is in the room.
        if moved == 0 {
            patience = Patience::default();
        }
        Ok(child.try_wait()?.is_none() && patience.spent() < Duration::from_secs(12))
    });
    if child.try_wait()?.is_none() {
        let _ = child.kill();
    }
    let code = child.wait()?;
    outcome?;
    assert!(code.success(), "{code}");
    assert!(moved >= 10);
    assert!(started.elapsed() >= Duration::from_millis(120));
    Ok(())
}
