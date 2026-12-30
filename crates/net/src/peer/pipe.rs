//! One long-lived ordered stream plus QUIC datagrams. Bounded queues in both directions.
//! The game thread never waits for a write, an acknowledgement or the network runtime.
#[cfg(feature = "voice")]
use super::voice;
use super::{Chat, problem};
use crate::{
    DATAGRAM,
    stream::{BACKLOG, FRAME, MESSAGES, full, malformed},
    window::Window,
};
use agentengine_core::{Fault, Result};
use concurrent_queue::ConcurrentQueue;
use iroh::endpoint::{Connection, PathId, RecvStream, SendStream};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::timeout;

const FAST: usize = 64;
const BASELINE: usize = 2 * FRAME;
/// For a whole frame before admission. A stranger cannot hold a place with a byte now and then.
const DEADLINE: Duration = Duration::from_secs(5);
/// After admission a stream may be slow, but not stand still for longer. A guest that loads a map may take
/// nothing for some seconds, and the game waits as long for a sign of life.
const STILL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Path {
    #[default]
    Connecting,
    Direct,
    Relay,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RouteStats {
    pub path: Path,
    pub changes: u64,
    pub rtt: Duration,
    /// Smoothed absolute change between successive RTT estimates on the same path.
    pub jitter: Duration,
    /// QUIC transport counters, including packets that do not carry game messages.
    pub transport_sent: u64,
    pub transport_received: u64,
    pub lost_packets: u64,
    pub queued: usize,
    /// Application bytes, before transport framing or retries.
    pub sent: u64,
    pub received: u64,
    /// Old datagrams evicted from the receive queue to admit fresher ones.
    pub dropped: u64,
    /// Outgoing voice datagrams accepted by QUIC, including host relays.
    #[cfg(feature = "voice")]
    pub voice_sent: u64,
    /// Incoming voice datagrams before validation, including rejected frames.
    #[cfg(feature = "voice")]
    pub voice_received: u64,
    /// Invalid, rate-limited or locally dropped voice datagrams, including evictions.
    #[cfg(feature = "voice")]
    pub voice_dropped: u64,
    /// Of those drops, old frames evicted from a full speaker queue.
    #[cfg(feature = "voice")]
    pub voice_evicted: u64,
    /// Frames withheld by the host from this listener by policy or loudness.
    #[cfg(feature = "voice")]
    pub voice_filtered: u64,
}

// A receiver can pause while the network thread keeps running. Preserve arrival
// order among the newest packets, so recovery doesn't start from a stale window.
struct Datagrams {
    queue: ConcurrentQueue<Vec<u8>>,
    dropped: AtomicU64,
}
impl Datagrams {
    fn new() -> Self {
        Self { queue: ConcurrentQueue::bounded(FAST), dropped: AtomicU64::new(0) }
    }
    fn push(&self, bytes: &[u8]) -> Result {
        if bytes.is_empty() || bytes.len() > DATAGRAM {
            return Err(malformed());
        }
        if self.queue.force_push(bytes.to_vec()).map_err(|_| gone())?.is_some() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
    fn pop(&self) -> Option<Vec<u8>> {
        self.queue.pop().ok()
    }
}

struct Frame {
    data: Vec<u8>,
    _space: OwnedSemaphorePermit,
}
impl Frame {
    fn new(data: Vec<u8>, space: &Arc<Semaphore>) -> Result<Self> {
        if data.is_empty() || data.len() > FRAME {
            return Err(malformed());
        }
        let permit = space.clone().try_acquire_many_owned(data.len() as u32).map_err(|_| full())?;
        Ok(Self { data, _space: permit })
    }
}

pub(super) async fn write(stream: &mut SendStream, bytes: &[u8]) -> Result {
    timeout(DEADLINE, write_slowly(stream, bytes, DEADLINE)).await.map_err(|_| full())?
}
pub(super) async fn read(stream: &mut RecvStream, limit: usize) -> Result<Vec<u8>> {
    let mut word = [0; 4];
    stream.read_exact(&mut word).await.map_err(|_| gone())?;
    let mut bytes = vec![0; length(word, limit)?];
    timeout(DEADLINE, stream.read_exact(&mut bytes)).await.map_err(|_| full())?.map_err(|_| gone())?;
    Ok(bytes)
}
/// Fails only if QUIC takes nothing for as long as `still`.
async fn write_slowly(stream: &mut SendStream, bytes: &[u8], still: Duration) -> Result {
    if bytes.is_empty() || bytes.len() > BASELINE {
        return Err(malformed());
    }
    for mut rest in [&(bytes.len() as u32).to_le_bytes(), bytes] {
        while !rest.is_empty() {
            let taken = timeout(still, stream.write(rest)).await.map_err(|_| full())?.map_err(|_| gone())?;
            rest = &rest[taken..];
        }
    }
    Ok(())
}
/// Waits for a frame as long as it takes. From its first byte on, it fails only if nothing comes for as long as `still`.
async fn read_slowly(stream: &mut RecvStream, limit: usize, still: Duration, came: &AtomicU64) -> Result<Vec<u8>> {
    let mut word = [0; 4];
    stream.read_exact(&mut word[..1]).await.map_err(|_| gone())?;
    fill(stream, &mut word[1..], still, came).await?;
    let mut bytes = vec![0; length(word, limit)?];
    fill(stream, &mut bytes, still, came).await?;
    Ok(bytes)
}
async fn fill(stream: &mut RecvStream, mut bytes: &mut [u8], still: Duration, came: &AtomicU64) -> Result {
    while !bytes.is_empty() {
        let next = timeout(still, stream.read(bytes)).await.map_err(|_| full())?;
        let some = next.ok().flatten().ok_or_else(gone)?;
        came.fetch_add(some as u64, Ordering::Relaxed);
        bytes = &mut bytes[some..];
    }
    Ok(())
}
fn length(word: [u8; 4], limit: usize) -> Result<usize> {
    let length = u32::from_le_bytes(word) as usize;
    if length == 0 || length > limit {
        return Err(malformed());
    }
    Ok(length)
}
/// The path in use and its round trip in seconds.
fn route(conn: &Connection) -> Option<(PathId, f64)> {
    let paths = conn.paths();
    paths.iter().find(|path| path.is_selected()).map(|path| (path.id(), path.rtt().as_secs_f64()))
}
pub(super) fn gone() -> Fault {
    problem("the multiplayer connection closed")
}

/// One authenticated connection for a single membership. Dropping it closes both directions.
pub struct Pipe {
    pub(super) member: Option<OwnedSemaphorePermit>,
    #[cfg(feature = "voice")]
    pub(super) voice: Option<Arc<voice::Channel>>,
    conn: Connection,
    /// What the send buffer reports as free with nothing in it.
    empty_space: usize,
    send: mpsc::Sender<Frame>,
    recv: mpsc::Receiver<Frame>,
    bulk_send: mpsc::Sender<Vec<u8>>,
    baselines: u32,
    bulk_recv: mpsc::Receiver<Vec<u8>>,
    incoming: Arc<Datagrams>,
    space: Arc<Semaphore>,
    error: mpsc::Receiver<Fault>,
    stats: RouteStats,
}
impl Drop for Pipe {
    fn drop(&mut self) {
        #[cfg(feature = "voice")]
        if let Some(channel) = &self.voice {
            channel.leave();
        }
        self.incoming.queue.close();
        self.conn.close(0u32.into(), b"left");
    }
}
impl Pipe {
    #[cfg(all(test, feature = "relay-tests"))]
    pub(super) fn has_direct_path(&self) -> bool {
        self.conn.paths().iter().any(|p| p.is_ip())
    }
    pub(super) fn open(conn: Connection, send: SendStream, recv: RecvStream, host: bool, chat: Chat) -> Self {
        Self::with(conn, send, recv, host, chat, STILL)
    }
    pub(super) fn with(
        conn: Connection,
        mut send: SendStream,
        mut recv: RecvStream,
        host: bool,
        _chat: Chat,
        still: Duration,
    ) -> Self {
        #[cfg(feature = "voice")]
        let voice = voice::Channel::open(_chat, &conn);
        #[cfg(feature = "voice")]
        let speech = voice.clone();
        let (tx, mut output) = mpsc::channel::<Frame>(MESSAGES);
        let (input, rx) = mpsc::channel(MESSAGES);
        let incoming = Arc::new(Datagrams::new());
        let fast = incoming.clone();
        // A busy host may need both replacements before its worker runs again. The remote
        // side admits only one snapshot to the game queue at a time and can await space on
        // this independent stream without blocking input or control traffic.
        let (bulk_send, mut bulk_out) = mpsc::channel::<Vec<u8>>(super::BASELINES as usize);
        let (bulk_in, bulk_recv) = mpsc::channel(1);
        let (fail, error) = mpsc::channel(1);
        let worker = conn.clone();
        tokio::spawn(async move {
            // The bytes that both streams have brought, and the space in the queue for the game.
            let (came, space) = (AtomicU64::new(0), Arc::new(Semaphore::new(BACKLOG)));
            let sending = async {
                while let Some(frame) = output.recv().await {
                    write_slowly(&mut send, &frame.data, still).await?;
                }
                Err::<(), Fault>(gone())
            };
            let receiving = async {
                loop {
                    let data = read_slowly(&mut recv, FRAME, still, &came).await?;
                    if host {
                        // No guest may fill the memory of the host.
                        input.try_send(Frame::new(data, &space)?).map_err(|_| full())?;
                        continue;
                    }
                    // A game that stands still for a moment lets QUIC hold back the host, which then sends less.
                    // Datagrams go on. After ten seconds without space the write of the host ends the connection.
                    let permit = space.clone().acquire_many_owned(data.len() as u32).await.map_err(|_| gone())?;
                    input.send(Frame { data, _space: permit }).await.map_err(|_| gone())?;
                }
            };
            // A separate one-way stream keeps admission traffic out of the control queue.
            let baselines = async {
                let mut received = 0;
                loop {
                    if host {
                        let bytes = bulk_out.recv().await.ok_or_else(gone)?;
                        let mut stream =
                            timeout(still, worker.open_uni()).await.map_err(|_| full())?.map_err(|_| gone())?;
                        write_slowly(&mut stream, &bytes, still).await?;
                        stream.finish().map_err(|_| gone())?;
                    } else {
                        let mut stream = worker.accept_uni().await.map_err(|_| gone())?;
                        received += 1;
                        if received > super::BASELINES {
                            return Err(malformed());
                        }
                        let bytes = read_slowly(&mut stream, BASELINE, still, &came).await?;
                        bulk_in.send(bytes).await.map_err(|_| gone())?;
                    }
                }
            };
            // Only the guest knows how fast the changes come, and only the receiver can change a window.
            let measuring = async {
                if host {
                    return std::future::pending().await;
                }
                let mut window = Window::new();
                let (mut start, mut before, mut held) = (Instant::now(), 0, false);
                loop {
                    tokio::time::sleep(Duration::from_secs_f64(window.pause())).await;
                    let (now, bytes) = (Instant::now(), came.load(Ordering::Relaxed));
                    // A game that takes nothing holds the stream back, and then all comes at once. Neither is the link.
                    let holds = space.available_permits() < FRAME || input.capacity() == 0;
                    if !(holds || held)
                        && let Some((path, trip)) = route(&worker)
                    {
                        let took = (now - start).as_secs_f64();
                        worker.set_receive_window(window.next(path, trip, bytes - before, took).into());
                    }
                    (start, before, held) = (now, bytes, holds);
                }
            };
            let packets = async {
                #[cfg(feature = "voice")]
                let mut rate = voice::Rate::default();
                let mut burst = 0;
                loop {
                    let bytes = worker.read_datagram().await.map_err(|_| gone())?;
                    // Even a malformed or unnegotiated voice packet must never displace input.
                    if bytes.get(1) == Some(&crate::VOICE) {
                        #[cfg(feature = "voice")]
                        if let Some(channel) = &speech {
                            channel.receive(&bytes, &mut rate);
                        }
                        burst += 1;
                        if burst == 32 {
                            // A stream of ready datagrams must yield to control and baselines.
                            tokio::task::yield_now().await;
                            burst = 0;
                        }
                        continue;
                    }
                    fast.push(&bytes)?;
                }
            };
            let result: Result = tokio::select! {
                result=sending=>result,
                result=receiving=>result,
                result=packets=>result,
                result=baselines=>result,
                result=measuring=>result,
                _=worker.closed()=>Err(gone()),
            };
            if let Err(fault) = result {
                let _ = fail.try_send(fault);
            }
            worker.close(0u32.into(), b"end");
        });
        Self {
            member: None,
            #[cfg(feature = "voice")]
            voice,
            bulk_send,
            baselines: 0,
            bulk_recv,
            empty_space: conn.datagram_send_buffer_space(),
            conn,
            send: tx,
            recv: rx,
            incoming,
            space: Arc::new(Semaphore::new(BACKLOG)),
            error,
            stats: RouteStats::default(),
        }
    }
    /// The host sends one baseline at a time. A guest can only receive it. Both streams share what may be on its way,
    /// so send control only after the guest has confirmed its last baseline, and no baseline after that. If more than
    /// the game has space for stands before a baseline, the pipe ends after ten seconds unless the game reads control.
    pub fn baseline(&mut self, data: Vec<u8>) -> Result {
        if self.member.is_none() || data.is_empty() || data.len() > BASELINE {
            return Err(malformed());
        }
        let size = data.len();
        if self.baselines >= super::BASELINES {
            return Err(full());
        }
        self.bulk_send.try_send(data).map_err(|_| full())?;
        self.baselines += 1;
        self.stats.sent += size as u64;
        Ok(())
    }
    pub fn read_baseline(&mut self) -> Option<Vec<u8>> {
        let data = self.bulk_recv.try_recv().ok()?;
        self.stats.received += data.len() as u64;
        Some(data)
    }
    pub fn control(&mut self, data: Vec<u8>) -> Result {
        let size = data.len();
        self.send.try_send(Frame::new(data, &self.space)?).map_err(|_| full())?;
        self.stats.sent += size as u64;
        Ok(())
    }
    pub fn datagram(&mut self, data: Vec<u8>) -> Result {
        if data.get(1) == Some(&crate::VOICE) {
            return Err(Fault::new("kind 40 is reserved for voice chat")
                .fix("send game datagrams with their own kind, and speech through a negotiated voice endpoint"));
        }
        let limit = self.conn.max_datagram_size().unwrap_or(0).min(DATAGRAM);
        if data.is_empty() || data.len() > limit {
            return Err(Fault::new(format!("this path allows {limit} bytes for a datagram, got {}", data.len()))
                .fix("send a smaller input, view or motor checkpoint"));
        }
        let size = data.len();
        self.send_packet(data)?;
        self.stats.sent += size as u64;
        Ok(())
    }
    /// The bytes and the frames of the control stream that QUIC has yet to take.
    pub fn queue(&self) -> (usize, usize) {
        (BACKLOG - self.space.available_permits(), MESSAGES - self.send.capacity())
    }
    /// Bytes of datagrams, speech too, that QUIC has yet to send. When its buffer is full, a new
    /// datagram pushes out the oldest, so send less while many wait. It differs between runs:
    /// let it decide what to send, and nothing in the state of the game.
    pub fn waiting(&self) -> usize {
        self.empty_space.saturating_sub(self.conn.datagram_send_buffer_space())
    }
    fn send_packet(&self, data: Vec<u8>) -> Result {
        #[cfg(feature = "voice")]
        let guard = self.voice.as_ref().map(|voice| voice.game_send());
        self.conn.send_datagram(data.into()).map_err(|_| gone())?;
        #[cfg(feature = "voice")]
        if let Some(mut submitted) = guard {
            *submitted = submitted.saturating_add(1);
        }
        Ok(())
    }
    pub fn read_control(&mut self) -> Option<Vec<u8>> {
        let frame = self.recv.try_recv().ok()?;
        self.stats.received += frame.data.len() as u64;
        Some(frame.data)
    }
    pub fn read_datagram(&mut self) -> Option<Vec<u8>> {
        let data = self.incoming.pop()?;
        self.stats.received += data.len() as u64;
        Some(data)
    }
    /// Poll once per update, even with no messages, to observe closed connections and route changes.
    pub fn poll(&mut self) -> Result<RouteStats> {
        if let Ok(fault) = self.error.try_recv() {
            return Err(fault);
        }
        if self.conn.close_reason().is_some() {
            return Err(gone());
        }
        if let Some(path) = self.conn.paths().iter().find(|p| p.is_selected()) {
            let route = if path.is_relay() { Path::Relay } else { Path::Direct };
            if self.stats.path != Path::Connecting && self.stats.path != route {
                self.stats.changes += 1;
            }
            let rtt = path.rtt();
            self.stats.jitter = if self.stats.path == route {
                (self.stats.jitter * 15 + rtt.abs_diff(self.stats.rtt)) / 16
            } else {
                Duration::ZERO
            };
            self.stats.path = route;
            self.stats.rtt = rtt;
        }
        let counters = self.conn.stats();
        self.stats.transport_sent = counters.udp_tx.bytes;
        self.stats.transport_received = counters.udp_rx.bytes;
        self.stats.lost_packets = counters.lost_packets;
        self.stats.queued = BACKLOG - self.space.available_permits();
        self.stats.dropped = self.incoming.dropped.load(Ordering::Relaxed);
        #[cfg(feature = "voice")]
        if let Some(channel) = &self.voice {
            channel.stats(&mut self.stats);
        }
        Ok(self.stats)
    }

    /// Public endpoint key authenticated by this connection. A temporary key lasts one room.
    #[cfg(feature = "voice")]
    pub fn remote_key(&self) -> [u8; 32] {
        *self.conn.remote_id().as_bytes()
    }

    #[cfg(test)]
    pub(super) fn raw_datagram(&self, data: Vec<u8>) -> Result {
        self.send_packet(data)
    }

    #[cfg(all(test, feature = "voice"))]
    pub(super) fn closed(&self) -> bool {
        self.conn.close_reason().is_some()
    }
}

#[test]
fn a_paused_receiver_keeps_the_latest_datagrams_in_arrival_order() -> Result {
    let packets = Datagrams::new();
    let total = 3 * FAST + 1;
    for i in 0..total {
        packets.push(&i.to_le_bytes())?;
    }
    assert!(packets.push(&[]).is_err());
    assert!(packets.push(&[0; DATAGRAM + 1]).is_err());
    assert_eq!(packets.dropped.load(Ordering::Relaxed), (total - FAST) as u64);
    for i in total - FAST..total {
        assert_eq!(packets.pop(), Some(i.to_le_bytes().to_vec()));
    }
    assert!(packets.pop().is_none());
    packets.queue.close();
    assert!(packets.push(&[1]).is_err());
    Ok(())
}

#[test]
fn a_stalled_stream_reserves_only_its_own_queue() -> Result {
    let space = Arc::new(Semaphore::new(BACKLOG));
    let mut waiting = Vec::new();
    for _ in 0..BACKLOG / FRAME {
        waiting.push(Frame::new(vec![1; FRAME], &space)?);
    }
    assert_eq!(space.available_permits(), 0);
    assert!(Frame::new(vec![1], &space).is_err());
    assert!(Frame::new(vec![1], &Arc::new(Semaphore::new(BACKLOG))).is_ok());
    waiting.pop();
    assert_eq!(space.available_permits(), FRAME);
    assert!(Frame::new(vec![1; FRAME], &space).is_ok());
    Ok(())
}
