use super::*;
use std::io::{BufRead, Write};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

pub(in crate::net) fn wait<T>(mut test: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let limit = Instant::now() + Duration::from_secs(12);
    while Instant::now() < limit {
        if let Some(value) = test()? {
            return Ok(value);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    Err(Fault::new("the local test session did not advance").fix("inspect the peer events and the first skipped tick"))
}
pub(in crate::net) fn ticket<G: Multiplayer>(host: &mut Room<G>) -> Result<Invitation> {
    wait(|| {
        host.step()?;
        if host.connection.can_invite() {
            return Ok(Some(host.connection.invite(Duration::from_secs(30))?));
        }
        Ok(None)
    })
}
pub(in crate::net) fn pair<G: Multiplayer>(host: &mut Room<G>, folder: &std::path::Path) -> Result<Room<G>> {
    let pass = ticket(host)?;
    let mut join = Room::join_in(folder, None, Route::local(), &pass)?;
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
    host.key("left", true)?;
    guest.key("right", true)?;
    for _ in 0..60 {
        guest.step()?;
        host.step()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    host.key("left", false)?;
    guest.key("right", false)?;
    wait(|| {
        guest.step()?;
        host.step()?;
        Ok((guest.game().x[1] >= 55 && guest.game().x[0] == -60).then_some(()))
    })?;
    assert_eq!(host.game().steps as u64, host.tick().0);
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
    let deadline = Instant::now() + Duration::from_secs(8);
    guest.headless(|g| {
        assert_eq!(g.game().steps, 0);
        assert!(Instant::now() < deadline);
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
    let mut moved = 0;
    let outcome = host.headless(|room| {
        moved = room.game().x[1];
        Ok(child.try_wait()?.is_none() && started.elapsed() < Duration::from_secs(12))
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
