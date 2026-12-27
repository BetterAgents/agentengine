use crate::DATAGRAM;
use agentengine_core::{Fault, Result, Tick};
use std::collections::{BTreeMap, VecDeque};

/// One direction of a link. Probabilities are between zero and one. Zeroes mean immediate, exact delivery.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Conditions {
    pub delay_ms: u32,
    /// Add a uniform number of milliseconds from minus this much to plus this much.
    pub jitter_ms: u32,
    pub loss: f32,
    pub duplicate: f32,
}

impl Conditions {
    pub fn validate(self) -> Result {
        if self.delay_ms.saturating_add(self.jitter_ms) > 1500 {
            return Err(Fault::new("the simulated delay plus jitter exceeds 1500 ms")
                .fix("use at most 1500 ms in either direction, or drop packets for an outage"));
        }
        for (name, value) in [("loss", self.loss), ("duplicate", self.duplicate)] {
            if !(0. ..=1.).contains(&value) {
                return Err(Fault::new(format!("the probability of {name} is {value}"))
                    .fix("give a number from 0 to 1, such as 0.05 for five percent"));
            }
        }
        Ok(())
    }

    /// Round up. A packet on the boundary arrives before that tick is resolved.
    pub fn ticks(self) -> u64 {
        ticks(self.delay_ms)
    }
}

fn ticks(ms: u32) -> u64 {
    (u64::from(ms) * u64::from(Tick::RATE)).div_ceil(1000)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub sent: u64,
    pub bytes: u64,
    pub dropped: u64,
    pub duplicated: u64,
    pub delivered: u64,
    pub queued: usize,
}

/// What the simulated link did with one datagram. Zero copies means a loss.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub at: Tick,
    pub copies: u8,
}

/// One bounded, lossy datagram queue. Every send consumes the same number of random draws, so two
/// settings can be compared with the same seed. Equal delivery ticks preserve send order.
pub struct Link {
    random: u64,
    conditions: Conditions,
    queue: BTreeMap<Tick, VecDeque<Vec<u8>>>,
    traffic: Traffic,
}

const CAPACITY: usize = 256;

impl Link {
    pub fn new(seed: u64, conditions: Conditions) -> Result<Self> {
        conditions.validate()?;
        Ok(Self { random: seed, conditions, queue: BTreeMap::new(), traffic: Traffic::default() })
    }
    /// A change affects only packets sent from now on.
    pub fn set(&mut self, conditions: Conditions) -> Result {
        conditions.validate()?;
        self.conditions = conditions;
        Ok(())
    }
    pub fn conditions(&self) -> Conditions {
        self.conditions
    }
    pub fn traffic(&self) -> Traffic {
        self.traffic
    }

    fn draw(&mut self) -> u32 {
        self.random = self.random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.random >> 32) as u32
    }
    pub(crate) fn arrival(&mut self, now: Tick) -> Tick {
        let settings = self.conditions;
        let jitter = self.draw() % (2 * settings.jitter_ms + 1);
        let delay = (settings.delay_ms + jitter).saturating_sub(settings.jitter_ms);
        Tick(now.0.saturating_add(ticks(delay)))
    }
    pub(crate) fn lost(&mut self) -> bool {
        f64::from(self.draw()) < f64::from(self.conditions.loss) * 4294967296.
    }
    pub fn send(&mut self, now: Tick, packet: Vec<u8>) -> Result {
        self.schedule(now, packet).map(|_| ())
    }
    /// Like send, also returning the exact decision for a test trace.
    pub fn schedule(&mut self, now: Tick, packet: Vec<u8>) -> Result<Delivery> {
        if packet.len() > DATAGRAM {
            return Err(
                Fault::new(format!("a datagram has {} bytes", packet.len())).fix(format!("fit it in {DATAGRAM} bytes"))
            );
        }
        let at = self.arrival(now);
        let dropped = self.lost();
        let duplicate = f64::from(self.draw()) < f64::from(self.conditions.duplicate) * 4294967296.;
        self.traffic.sent += 1;
        self.traffic.bytes += packet.len() as u64;
        if dropped || self.traffic.queued + 1 + usize::from(duplicate) > CAPACITY {
            self.traffic.dropped += 1;
            return Ok(Delivery { at, copies: 0 });
        }
        let due = self.queue.entry(at).or_default();
        if duplicate {
            due.push_back(packet.clone());
            self.traffic.duplicated += 1;
            self.traffic.queued += 1;
        }
        due.push_back(packet);
        self.traffic.queued += 1;
        Ok(Delivery { at, copies: 1 + u8::from(duplicate) })
    }

    pub fn receive(&mut self, now: Tick) -> Option<Vec<u8>> {
        let mut due = self.queue.first_entry()?;
        if *due.key() > now {
            return None;
        }
        let packet = due.get_mut().pop_front()?;
        if due.get().is_empty() {
            due.remove();
        }
        self.traffic.queued -= 1;
        self.traffic.delivered += 1;
        Some(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_reorders_and_zero_seed_repeats() -> Result {
        let run = |seed| -> Result<_> {
            let mut link = Link::new(seed, Conditions { delay_ms: 60, jitter_ms: 50, loss: 0.1, duplicate: 0.25 })?;
            let mut got = Vec::new();
            for t in 1..=100 {
                if t <= 90 {
                    link.send(Tick(t), vec![t as u8])?;
                }
                while let Some(value) = link.receive(Tick(t)) {
                    got.push((t, value[0]));
                }
            }
            let flow = link.traffic();
            assert!(flow.duplicated > 0 && flow.dropped > 0);
            assert_eq!(flow.delivered, flow.sent + flow.duplicated - flow.dropped);
            assert!(got.windows(2).any(|w| w[0].1 > w[1].1));
            Ok(got)
        };
        assert_eq!(run(0)?, run(0)?);
        assert_ne!(run(0)?, run(1)?);
        Ok(())
    }

    #[test]
    fn bounded_and_checked() -> Result {
        for bad in [-0.001, 1.01, f32::NAN] {
            assert!(Link::new(1, Conditions { loss: bad, ..Conditions::default() }).is_err());
        }
        let mut link = Link::new(3, Conditions { delay_ms: 50, ..Conditions::default() })?;
        for _ in 0..1000 {
            link.send(Tick(1), vec![5])?;
        }
        assert_eq!(link.traffic().queued, CAPACITY);
        assert_eq!(link.traffic().dropped, 1000 - CAPACITY as u64);
        assert!(link.receive(Tick(3)).is_none());
        assert_eq!(link.receive(Tick(4)), Some(vec![5]));
        Ok(())
    }
}
