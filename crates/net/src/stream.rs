//! A bounded in-order stream for changes that must survive packet loss.
use crate::{Conditions, Link, Wire, take};
use agentengine_core::{Fault, Result, Tick};
use std::collections::VecDeque;

pub const FRAME: usize = 64 * 1024;
pub const BACKLOG: usize = 4 * FRAME;
pub const MESSAGES: usize = 256;

pub fn full() -> Fault {
    Fault::new("a peer is not keeping up with reliable messages")
        .fix("reduce reliable changes or reconnect with a new baseline")
}

pub fn malformed() -> Fault {
    Fault::new("invalid multiplayer control frame").fix("check the game versions and rejoin from a fresh invitation")
}

pub fn put(out: &mut Vec<u8>, data: &[u8]) -> Result {
    let length = u16::try_from(data.len()).map_err(|_| full())?;
    if out.len() + 2 + data.len() > FRAME {
        return Err(full());
    }
    length.write(out)?;
    out.extend(data);
    Ok(())
}

pub fn get<'a>(bytes: &mut &'a [u8]) -> Result<&'a [u8]> {
    let len = u16::read(bytes)?;
    take(bytes, usize::from(len))
}

/// The test equivalent of a reliable, ordered byte stream carrying framed messages.
/// Loss delays the head of the queue. It cannot let a later message overtake it.
pub struct Stream {
    link: Link,
    queue: VecDeque<(Tick, Vec<u8>)>,
    queued: usize,
    bytes: u64,
}
impl Stream {
    pub fn new(seed: u64, settings: Conditions) -> Result<Self> {
        Ok(Self { link: Link::new(seed, settings)?, queue: VecDeque::new(), queued: 0, bytes: 0 })
    }
    pub fn set(&mut self, settings: Conditions) -> Result {
        self.link.set(settings)
    }
    pub fn queued(&self) -> usize {
        self.queued
    }
    pub fn frames(&self) -> usize {
        self.queue.len()
    }
    /// Application bytes enqueued, counting each reliable message once.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn send(&mut self, now: Tick, frame: Vec<u8>) -> Result {
        if frame.len() > FRAME || self.queue.len() >= MESSAGES || self.queued + frame.len() > BACKLOG {
            return Err(full());
        }
        self.queued += frame.len();
        self.bytes += frame.len() as u64;
        let at = self.link.arrival(now);
        self.queue.push_back((at, frame));
        Ok(())
    }
    pub fn receive(&mut self, now: Tick) -> Option<Vec<u8>> {
        let (at, _) = self.queue.front_mut()?;
        if *at > now {
            return None;
        }
        if self.link.lost() {
            *at = self.link.arrival(Tick(now.0.saturating_add(1)));
            return None;
        }
        let (_, frame) = self.queue.pop_front()?;
        self.queued -= frame.len();
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loss_holds_up_the_stream_with_a_limit() -> Result {
        let mut stream = Stream::new(1, Conditions { loss: 1., ..Default::default() })?;
        for i in 0..4 {
            stream.send(Tick(0), vec![i; FRAME])?;
        }
        assert!(stream.send(Tick(1), vec![0]).is_err());
        assert!(stream.receive(Tick(1)).is_none());
        stream.set(Conditions::default())?;
        for i in 0..4 {
            assert_eq!(stream.receive(Tick(2)), Some(vec![i; FRAME]));
        }
        assert_eq!(stream.queued(), 0);
        Ok(())
    }
}
