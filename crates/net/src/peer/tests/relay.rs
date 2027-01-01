//! A link that is too thin, on loopback, for the tests of this crate and of `game`. A relay of UDP packets stands
//! between the guest and the host. The guest only has an IPv6 address and the host only an IPv4 one, so no direct way
//! exists that iroh could find around it.
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc::channel};
use std::{thread, time::Duration, time::Instant};

/// The headers of IPv4 and UDP, which take room on a real link too.
const HEADERS: usize = 28;

/// One direction. A packet that would wait longer than `buffer` is lost, as in a router whose queue is full.
#[derive(Clone, Copy)]
pub struct Link {
    /// In bits per second. `None` takes everything.
    pub rate: Option<f64>,
    pub buffer: Duration,
    pub delay: Duration,
    /// This share of the packets is lost, wherever the queue stands.
    pub loss: f64,
}
impl Link {
    /// When a packet arrives that comes at `now`, or `None` if it is lost. `free` is when the link has sent all before it.
    fn pass(&self, free: &mut Option<Instant>, now: Instant, bytes: usize) -> Option<Instant> {
        let start = free.map_or(now, |free| free.max(now));
        if start - now > self.buffer {
            return None;
        }
        let took = self.rate.map_or(0., |rate| 8. * (bytes + HEADERS) as f64 / rate);
        let end = start + Duration::from_secs_f64(took);
        *free = Some(end);
        Some(end + self.delay)
    }
}

#[derive(Default)]
pub struct Count {
    pub passed: AtomicU64,
    pub bytes: AtomicU64,
    /// With what is lost.
    pub offered: AtomicU64,
    pub lost: AtomicU64,
    /// Sent on more than 20 ms after it was due, because this computer was busy.
    pub late: AtomicU64,
}

pub struct Relay {
    /// Where the guest finds the host.
    pub address: SocketAddr,
    /// To the host and to the guest.
    pub counts: [Arc<Count>; 2],
    /// For both directions. A test may change it at any time.
    pub link: Arc<Mutex<Link>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
impl Relay {
    pub fn new(host: SocketAddr, link: Link) -> std::io::Result<Self> {
        let front = Arc::new(UdpSocket::bind((Ipv6Addr::LOCALHOST, 0))?);
        let back = Arc::new(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
        let link = Arc::new(Mutex::new(link));
        let relay = Self { address: front.local_addr()?, counts: Default::default(), link, stop: Arc::default() };
        let guest = Arc::new(Mutex::new(None));
        relay.carry(&front, &back, 0, {
            let guest = guest.clone();
            move |source| {
                *guest.lock().unwrap() = Some(source);
                Some(host)
            }
        })?;
        relay.carry(&back, &front, 1, move |_| *guest.lock().unwrap())?;
        Ok(relay)
    }
    /// One thread stamps what arrives and the other sends it on when it is due, so that neither delays the other.
    fn carry(
        &self,
        from: &Arc<UdpSocket>,
        to: &Arc<UdpSocket>,
        way: usize,
        target: impl Fn(SocketAddr) -> Option<SocketAddr> + Send + 'static,
    ) -> std::io::Result<()> {
        from.set_read_timeout(Some(Duration::from_millis(100)))?;
        let (from, to, stop, count) = (from.clone(), to.clone(), self.stop.clone(), self.counts[way].clone());
        let link = self.link.clone();
        let late = count.clone();
        let (send, due) = channel::<(Instant, SocketAddr, Vec<u8>)>();
        thread::spawn(move || {
            let (mut bytes, mut free, mut dice) = (vec![0; 65536], None, 1u32);
            while !stop.load(Relaxed) {
                let Ok((size, source)) = from.recv_from(&mut bytes) else { continue };
                let Some(target) = target(source) else { continue };
                count.offered.fetch_add(size as u64, Relaxed);
                let link = *link.lock().unwrap();
                dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let falls = f64::from(dice >> 8) < link.loss * f64::from(1 << 24);
                let Some(at) = link.pass(&mut free, Instant::now(), size).filter(|_| !falls) else {
                    count.lost.fetch_add(1, Relaxed);
                    continue;
                };
                count.passed.fetch_add(1, Relaxed);
                count.bytes.fetch_add((size + HEADERS) as u64, Relaxed);
                let _ = send.send((at, target, bytes[..size].to_vec()));
            }
        });
        thread::spawn(move || {
            for (at, target, bytes) in due {
                thread::sleep(at.saturating_duration_since(Instant::now()));
                if at.elapsed() > Duration::from_millis(20) {
                    late.late.fetch_add(1, Relaxed);
                }
                let _ = to.send_to(&bytes, target);
            }
        });
        Ok(())
    }
}

#[test]
fn the_relay_keeps_its_rate_and_loses_what_its_buffer_cannot_hold() {
    let link =
        Link { rate: Some(800_000.), buffer: Duration::from_millis(100), delay: Duration::from_millis(30), loss: 0. };
    let (start, mut free) = (Instant::now(), None);
    // A packet of 1,000 bytes with its headers takes 10 ms. Ten wait behind the first one.
    let arrivals: Vec<_> = (0..20).map_while(|_| link.pass(&mut free, start, 1000 - HEADERS)).collect();
    let ms: Vec<_> = arrivals.iter().map(|&at| (at - start).as_secs_f64() * 1000.).collect();
    assert_eq!(ms.len(), 11);
    assert!(ms.iter().enumerate().all(|(i, ms)| (ms - (40. + 10. * i as f64)).abs() < 0.01), "{ms:?}");
    // Once it is empty, it takes the next one at once.
    let later = start + Duration::from_secs(1);
    assert_eq!(link.pass(&mut free, later, 1000 - HEADERS), Some(later + Duration::from_millis(40)));
}
