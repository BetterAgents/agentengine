//! Voice, samples and changes together on a link that is too thin. `game` measures the same with a whole room.
use super::relay::{Link, Relay};
use super::*;
use std::net::Ipv6Addr;
use std::sync::atomic::Ordering::Relaxed;
use std::{thread, time::Instant};

/// A host that speaks and one guest that listens, with the relay between them.
struct Room {
    server: Pipe,
    client: Pipe,
    relay: Relay,
    guest: Node,
    host: Node,
}
impl Room {
    async fn open(rate: f64) -> Result<Self> {
        let link =
            Link { rate: Some(rate), buffer: Duration::from_millis(100), delay: Duration::from_millis(30), loss: 0. };
        let mut host = Node::listen_voice(Route::local(), identity(), None, true)?;
        let pass = invite(&mut host).await?;
        let address = pass.text().rsplit("lan:").next().unwrap().to_owned();
        let relay = Relay::new(address.parse().unwrap(), link).map_err(|e| Fault::new(e.to_string()))?;
        let pass = Invitation::parse(&pass.text().replace(&address, &relay.address.to_string()))?;
        let mut guest = Node::join_voice(Route::Lan(Ipv6Addr::LOCALHOST.into()), identity(), &pass, None)?;
        let mut server = until(|| host.poll()).await?;
        let client = until(|| guest.poll()).await?;
        let switch = host.switch().unwrap();
        switch.bind(&server, 2)?;
        let roster = switch.roster();
        client.set_voice(&roster, 2, 255)?;
        assert!(server.confirm_voice(roster.revision, 255, 0)?);
        switch.allow(1, 1);
        assert!(client.apply_voice_grant(&server.voice_grant()?)?);
        assert_eq!(server.poll()?.path, Path::Direct);
        Ok(Self { server, client, relay, guest, host })
    }
}

/// What arrived in eight seconds, of what was sent in the first six. The host sends the next frame when none waits.
struct Report {
    spoken: usize,
    heard: usize,
    /// How old each event was when it came, in ms, and at the end the oldest that has not come.
    events: Vec<f64>,
    came: usize,
}

fn play(room: &mut Room, frame: usize) -> Result<Report> {
    const EVENT: usize = 9;
    let (mouth, ear) = (room.host.switch().unwrap().voice(), room.client.voice());
    let count = room.relay.counts[1].clone();
    let before = (count.offered.load(Relaxed), room.server.poll()?.transport_sent);
    let start = Instant::now();
    // Counts what is due by now, so that a late turn of this thread sends the same amount.
    let mut done = [0; 4];
    let mut due = |n: usize, every: u128| {
        let next = start.elapsed().as_micros() / every >= done[n];
        done[n] += u128::from(next);
        next
    };
    let mut events = std::collections::VecDeque::new();
    let mut report = Report { spoken: 0, heard: 0, events: Vec::new(), came: 0 };
    let (mut number, mut sent) = (0u16, 0);
    while start.elapsed() < Duration::from_secs(8) {
        let stats = room.server.poll()?;
        room.client.poll()?;
        sent = stats.transport_sent;
        if due(0, 20_000) {
            // The size of 20 ms at 24 kbit/s.
            let [lo, hi] = number.to_le_bytes();
            let mut speech = vec![1, crate::VOICE, 0, 8, lo, hi];
            speech.resize(66, 7);
            mouth.send(&speech);
            number += 1;
            report.spoken += usize::from(number <= 300);
        }
        if due(1, 50_000) {
            let packets = 8usize.saturating_sub(2 * room.server.waiting() / DATAGRAM).max(1);
            for _ in 0..packets {
                room.server.datagram(vec![1; DATAGRAM])?;
            }
        }
        if due(2, 16_667) {
            room.client.datagram(vec![1; 32])?;
            if stats.queued == 0 {
                room.server.control(vec![2; frame])?;
            }
        }
        if due(3, 1_000_000) {
            room.server.control(vec![3; EVENT])?;
            events.push_back(Instant::now());
        }
        while let Some(packet) = ear.next() {
            report.heard += usize::from(u16::from_le_bytes([packet[4], packet[5]]) < 300);
        }
        while let Some(frame) = room.client.read_control() {
            if frame.len() == EVENT {
                report.events.push(events.pop_front().unwrap().elapsed().as_secs_f64() * 1e3);
                report.came += 1;
            }
        }
        while room.client.read_datagram().is_some() {}
        while room.server.read_datagram().is_some() {}
        thread::sleep(Duration::from_millis(1));
    }
    report.events.extend(events.front().map(|at: &Instant| at.elapsed().as_secs_f64() * 1e3));
    // Every packet of the host went through the relay, so no other way was found.
    let (offered, sent) = (count.offered.load(Relaxed) - before.0, sent - before.1);
    assert!(offered as f64 >= 0.95 * sent as f64, "{offered} of {sent}");
    Ok(report)
}

/// The limits are about twice what a quiet computer reaches. At 300 kbit/s one frame of 64 KiB takes longer than
/// this test, and longer than the five seconds that a whole frame has before admission.
#[test]
fn a_thin_link_throws_nobody_out_and_brings_voice_and_events() -> Result {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let thin = runtime.block_on(Room::open(300_000.))?;
    let wider = runtime.block_on(Room::open(600_000.))?;
    let run = |(mut room, frame): (Room, usize)| {
        let report = play(&mut room, frame);
        drop((room.server, room.client));
        room.guest.shutdown();
        room.host.shutdown();
        report
    };
    let (thin, wider) = thread::scope(|scope| {
        let thin = scope.spawn(move || run((thin, FRAME)));
        let wider = run((wider, 8 * 1024));
        (thin.join().unwrap(), wider)
    });
    let (thin, wider) = (thin?, wider?);
    for report in [&thin, &wider] {
        assert!(report.spoken == 300 && report.heard > 150, "{} heard", report.heard);
    }
    assert!(wider.came > 0 && wider.events.iter().all(|&ms| ms < 6000.), "{:?}", wider.events);
    Ok(())
}

/// The window of the guest has grown by then and stands before the first events. It shrinks as the guest reads. Without
/// that, only the three events before the change come in time.
#[test]
fn a_link_that_becomes_thin_keeps_the_guest_and_soon_brings_events_again() -> Result {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut room = runtime.block_on(Room::open(1e9))?;
    let link = room.relay.link.clone();
    let turn = thread::spawn(move || {
        thread::sleep(Duration::from_millis(2500));
        link.lock().unwrap().rate = Some(600_000.);
    });
    let report = play(&mut room, 8 * 1024)?;
    turn.join().unwrap();
    assert!(report.came >= 5, "{:?}", report.events);
    Ok(())
}
