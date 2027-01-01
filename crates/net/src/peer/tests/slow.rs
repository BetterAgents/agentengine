//! Slow is not dead: only who takes or gives nothing for long is out. The other end of the pipe is mostly a
//! bare QUIC connection here, so that a test can decide what it takes. The tests wait in real time, side by side, but what
//! this computer stands still for counts neither here nor in the pipe.
use super::super::pipe::{read, write};
use super::*;

type End = (iroh::endpoint::Connection, iroh::endpoint::SendStream, iroh::endpoint::RecvStream);
type Any<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// What the pipes of these tests allow, in place of ten seconds.
const STILL: Duration = Duration::from_millis(1500);
const STEP: Duration = Duration::from_millis(400);

/// The guest opens the control stream, as in a room. The endpoints have to live as long as the ends.
async fn ends() -> Any<([Endpoint; 2], End, End)> {
    let host = Route::local().builder()?.transport_config(transport(true, &Chat::Off)).bind().await?;
    let guest = Route::local().builder()?.transport_config(transport(false, &Chat::Off)).bind().await?;
    let (outgoing, incoming) = soon(async {
        tokio::join!(guest.connect(host.addr(), PROTOCOL), async { host.accept().await.unwrap().await })
    })
    .await?;
    let (outgoing, incoming) = (outgoing?, incoming?);
    let (mut tx, rx) = outgoing.open_bi().await?;
    write(&mut tx, &[1]).await?;
    let (send, mut recv) = incoming.accept_bi().await?;
    assert_eq!(read(&mut recv, 1).await?, [1]);
    Ok(([host, guest], (incoming, send, recv), (outgoing, tx, rx)))
}

fn pipe((conn, send, recv): End, host: bool) -> Pipe {
    Pipe::with(conn, send, recv, host, Chat::Off, STILL)
}

/// The two ends of a guest that has been let in.
fn member(host: End, guest: End) -> (Pipe, Pipe) {
    let (mut host, guest) = (pipe(host, true), pipe(guest, false));
    host.member = std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned().ok();
    (host, guest)
}

/// How long the pipe lives, up to 12 seconds.
async fn life(pipe: &mut Pipe) -> f64 {
    let mut patience = Patience::default();
    while pipe.poll().is_ok() && patience.spent() < Duration::from_secs(12) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    patience.spent().as_secs_f64()
}

#[tokio::test]
async fn a_guest_that_takes_a_frame_slowly_stays_and_one_that_takes_nothing_is_out() -> Any {
    let (_nodes, host, (_conn, _tx, mut rx)) = ends().await?;
    let mut host = pipe(host, true);
    host.control(vec![7; FRAME])?;
    host.control(vec![8; FRAME])?;
    let start = std::time::Instant::now();
    let mut some = vec![0; FRAME / 16];
    // The first half fits into the window. The rest of the frame goes out as the guest reads.
    for _ in 0..5 {
        tokio::time::sleep(STEP).await;
        rx.read_exact(&mut some).await?;
        host.poll()?;
    }
    assert!(start.elapsed() > STILL);
    let life = life(&mut host).await;
    assert!((1. ..10.).contains(&life), "{life}");
    Ok(())
}

#[tokio::test]
async fn a_frame_that_comes_slowly_arrives_and_one_that_stops_ends_the_pipe() -> Any {
    let (_nodes, (_conn, mut tx, _rx), guest) = ends().await?;
    let mut guest = pipe(guest, false);
    tx.write_all(&5u32.to_le_bytes()).await?;
    for n in 0..5 {
        tokio::time::sleep(STEP).await;
        guest.poll()?;
        tx.write_all(&[n]).await?;
    }
    assert_eq!(until(|| Ok(guest.read_control())).await?, (0..5).collect::<Vec<u8>>());
    tx.write_all(&10u32.to_le_bytes()).await?;
    tx.write_all(&[1]).await?;
    let life = life(&mut guest).await;
    assert!((1. ..10.).contains(&life), "{life}");
    Ok(())
}

/// The rest of a length counts as well, on both streams.
#[tokio::test]
async fn a_length_that_stops_ends_the_pipe() -> Any {
    let (_nodes, (_conn, mut tx, _rx), guest) = ends().await?;
    let (_others, (conn, _tx, _rx), other) = ends().await?;
    let (mut control, mut baseline) = (pipe(guest, false), pipe(other, false));
    tx.write_all(&[1, 0, 0]).await?;
    let mut stream = conn.open_uni().await?;
    stream.write_all(&[1, 0, 0]).await?;
    for life in <[f64; 2]>::from(tokio::join!(life(&mut control), life(&mut baseline))) {
        assert!((1. ..10.).contains(&life), "{life}");
    }
    Ok(())
}

/// Both ends are pipes here, as in a room. The game of the guest reads nothing while it loads.
#[tokio::test]
async fn a_guest_that_loads_stays_and_gets_everything_in_order_and_one_that_never_reads_again_is_out() -> Any {
    let (_nodes, host, guest) = ends().await?;
    let (mut host, mut guest) = (pipe(host, true), pipe(guest, false));
    let frame = |n: u8| vec![n; 8192];
    let mut sent = 0;
    // The host sends as much as it may, until nothing moves for half of the time.
    let mut still = Patience::default();
    while still.spent() < STILL / 2 {
        while host.poll()?.queued + 8192 <= crate::stream::BACKLOG {
            host.control(frame(sent))?;
            sent += 1;
            still = Patience::default();
        }
        guest.poll()?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(host.control(frame(sent)).is_err());
    // A backlog at each end, the window, and the frames that are partly in two of them.
    let backlog = (crate::stream::BACKLOG / 8192) as u8;
    assert!((2 * backlog..=2 * backlog + 8).contains(&sent), "{sent}");
    for n in 0..sent {
        assert_eq!(until(|| Ok(guest.read_control())).await?, frame(n));
    }
    assert_eq!(until(|| Ok(Some(host.poll()?.queued).filter(|&queued| queued == 0))).await?, 0);
    for n in 0..sent - 4 {
        until(|| Ok((host.poll()?.queued + 8192 <= crate::stream::BACKLOG).then_some(()))).await?;
        host.control(frame(n))?;
    }
    let life = life(&mut host).await;
    assert!((1. ..10.).contains(&life), "{life}");
    Ok(())
}

/// The order of a room. More control follows than the queue of the game holds, and the game does not read it at first.
#[tokio::test]
async fn three_baselines_and_then_more_control_than_the_queue_holds_all_arrive() -> Any {
    let (_nodes, host, guest) = ends().await?;
    let (mut host, mut guest) = member(host, guest);
    for n in 0..BASELINES as u8 {
        host.baseline(vec![n; 2 * FRAME])?;
    }
    tokio::time::sleep(STILL / 2).await;
    for n in 0..BASELINES as u8 {
        assert_eq!(until(|| Ok(guest.read_baseline())).await?, vec![n; 2 * FRAME]);
        guest.control(vec![n])?;
        assert_eq!(until(|| Ok(host.read_control())).await?, [n]);
    }
    for n in 0..64 {
        until(|| Ok((host.poll()?.queued + 8192 <= crate::stream::BACKLOG).then_some(()))).await?;
        host.control(vec![n; 8192])?;
    }
    tokio::time::sleep(STILL / 2).await;
    for n in 0..64 {
        assert_eq!(until(|| Ok(guest.read_control())).await?, vec![n; 8192]);
    }
    guest.poll()?;
    host.poll()?;
    Ok(())
}

/// The wrong order: the control that the game does not read takes the space of the baseline.
#[tokio::test]
async fn a_baseline_behind_more_control_than_the_queue_holds_ends_the_pipe() -> Any {
    let (_nodes, host, guest) = ends().await?;
    let (mut host, mut guest) = member(host, guest);
    for _ in 0..64 {
        until(|| Ok((host.poll()?.queued + 8192 <= crate::stream::BACKLOG).then_some(()))).await?;
        host.control(vec![1; 8192])?;
    }
    host.baseline(vec![2; 2 * FRAME])?;
    let life = life(&mut host).await;
    assert!((1. ..10.).contains(&life), "{life}");
    assert!(guest.read_baseline().is_none());
    Ok(())
}

#[tokio::test]
async fn a_stranger_cannot_hold_a_place_with_a_byte_now_and_then() -> Any {
    let mut host = Node::listen(Route::local(), identity())?;
    let (address, _) = invite(&mut host).await?.connect(&Route::local())?;
    let stranger = Route::local().builder()?.bind().await?;
    let conn = stranger.connect(address, PROTOCOL).await?;
    let (mut tx, _rx) = conn.open_bi().await?;
    let (start, mut patience) = (std::time::Instant::now(), Patience::default());
    tx.write_all(&200u32.to_le_bytes()).await?;
    while conn.close_reason().is_none() && patience.spent() < Duration::from_secs(12) {
        let _ = tx.write_all(&[1]).await;
        for _ in 0..7 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            patience.spent();
        }
    }
    // The whole handshake may take ten seconds, so this was the limit for the frame.
    let life = patience.spent().as_secs_f64();
    assert!(start.elapsed().as_secs_f64() > 4. && life < 9.5, "{life}");
    host.shutdown();
    Ok(())
}
