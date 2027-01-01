use crate::{Wire, decode, encode};
use agentengine_core::{Fault, Result, Tick};
use std::collections::{BTreeMap, VecDeque};

const INPUT: u8 = 1;
const COPIES: usize = 3;
/// How far a peer may ask the host to queue an input.
pub const WINDOW: u64 = 16;

fn fault(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("send one input per consecutive tick of the current control grant")
}

struct Batch<I> {
    grant: u32,
    newest_first: VecDeque<I>,
}

impl<I: Wire> Wire for Batch<I> {
    fn write(&self, bytes: &mut Vec<u8>) -> Result {
        self.grant.write(bytes)?;
        (self.newest_first.len() as u8).write(bytes)?;
        for value in &self.newest_first {
            value.write(bytes)?;
        }
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let grant = u32::read(bytes)?;
        let count = usize::from(u8::read(bytes)?);
        if !(1..=COPIES).contains(&count) {
            return Err(fault("wrong number of inputs in a packet"));
        }
        let newest_first = (0..count).map(|_| I::read(bytes)).collect::<Result<_>>()?;
        Ok(Self { grant, newest_first })
    }
}

/// The sender retains the last two inputs. Each packet can therefore fill two earlier holes.
pub struct History<I> {
    last: Option<Tick>,
    batch: Batch<I>,
}

impl<I: Wire> History<I> {
    pub fn new(grant: u32) -> Self {
        Self { last: None, batch: Batch { grant, newest_first: VecDeque::with_capacity(COPIES) } }
    }
    /// The tick of the last packet.
    pub fn last(&self) -> Option<Tick> {
        self.last
    }
    pub fn packet(&mut self, target: Tick, input: I) -> Result<Vec<u8>> {
        if target.0 == 0 || self.last.is_some_and(|last| last.0.checked_add(1) != Some(target.0)) {
            return Err(fault(format!("input tick {} is out of sequence", target.0)));
        }
        self.batch.newest_first.push_front(input);
        let oldest = if self.batch.newest_first.len() > COPIES { self.batch.newest_first.pop_back() } else { None };
        let result = encode(INPUT, target, &self.batch);
        if result.is_ok() {
            self.last = Some(target);
        } else {
            self.batch.newest_first.pop_front();
            if let Some(oldest) = oldest {
                self.batch.newest_first.push_back(oldest);
            }
        }
        result
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputStats {
    pub applied: u64,
    pub missing: u64,
    pub duplicate: u64,
    /// Packets whose newest input arrived after its tick.
    pub late: u64,
    pub stale_grant: u64,
    /// Target of the newest valid input and how many ticks early its first copy arrived.
    pub arrival: Arrival,
}
crate::message! {
    #[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
    pub struct Arrival { target:u64, margin:i16 }
}

/// Host input queue for one admitted player. Replace it on a change of ownership.
/// The connection identifies the player. A grant distinguishes consecutive lives on that connection.
pub struct Inputs<I> {
    grant: u32,
    next: Tick,
    future: BTreeMap<Tick, I>,
    last: Option<I>,
    misses: u32,
    stats: InputStats,
}

impl<I: Wire + Clone + PartialEq> Inputs<I> {
    pub fn new(grant: u32, first: Tick) -> Self {
        Self { grant, next: first, future: BTreeMap::new(), last: None, misses: 0, stats: InputStats::default() }
    }
    pub fn stats(&self) -> InputStats {
        self.stats
    }
    /// Validate the entire packet first. A bad trailing copy cannot let a fresh input through.
    pub fn accept(&mut self, packet: &[u8], validate: impl Fn(&I) -> Result) -> Result {
        self.accept_at(self.next, packet, validate)
    }
    pub fn accept_at(&mut self, now: Tick, packet: &[u8], validate: impl Fn(&I) -> Result) -> Result {
        let (latest, batch) = decode::<Batch<I>>(INPUT, packet)?;
        if batch.grant != self.grant {
            self.stats.stale_grant += 1;
            return Ok(());
        }
        if latest.0 < batch.newest_first.len() as u64 {
            return Err(fault("an input packet reaches before tick one"));
        }
        let feedback = |stats: &mut InputStats| {
            if stats.arrival.target < latest.0 {
                let margin = i128::from(latest.0) - i128::from(now.0);
                stats.arrival = Arrival {
                    target: latest.0,
                    margin: margin.clamp(i128::from(i16::MIN), i128::from(i16::MAX)) as i16,
                };
            }
        };
        if latest < self.next {
            feedback(&mut self.stats);
            self.stats.late += 1;
            return Ok(());
        }
        if latest.0 - self.next.0 >= WINDOW {
            return Err(fault(format!("input tick {} is too far ahead of {}", latest.0, self.next.0)));
        }
        let due = |i: usize| Tick(latest.0 - i as u64);
        for (i, input) in batch.newest_first.iter().enumerate() {
            let tick = due(i);
            if tick < self.next {
                break;
            }
            validate(input)?;
            if self.future.get(&tick).is_some_and(|other| other != input) {
                return Err(fault(format!("conflicting inputs for tick {}", tick.0)));
            }
        }
        feedback(&mut self.stats);
        for (i, input) in batch.newest_first.into_iter().enumerate() {
            let tick = due(i);
            if tick < self.next {
                break;
            }
            if let std::collections::btree_map::Entry::Vacant(slot) = self.future.entry(tick) {
                slot.insert(input);
            } else {
                self.stats.duplicate += 1;
            }
        }
        Ok(())
    }
    /// Decide this slot once. A held button, a relative movement or a button edge needs a different
    /// missing-input rule, supplied by the game. Before control begins there is no command.
    pub fn resolve(&mut self, tick: Tick, missing: impl FnOnce(Option<&I>, u32) -> I) -> Result<Option<I>> {
        if tick < self.next {
            return Ok(None);
        }
        if tick != self.next || tick.0 == u64::MAX {
            return Err(fault(format!("expected input tick {}, got {}", self.next.0, tick.0)));
        }
        self.next = tick.next();
        if let Some(input) = self.future.remove(&tick) {
            self.stats.applied += 1;
            self.misses = 0;
            self.last = Some(input.clone());
            Ok(Some(input))
        } else {
            self.stats.missing += 1;
            self.misses = self.misses.saturating_add(1);
            Ok(Some(missing(self.last.as_ref(), self.misses)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_a_gap_once_and_never_change_history() -> Result {
        let mut source = History::new(3);
        let packets = (1..=4u8).map(|i| source.packet(Tick(u64::from(i)), i)).collect::<Result<Vec<_>>>()?;
        let mut dest = Inputs::<u8>::new(3, Tick(1));
        for index in [3, 2, 2] {
            dest.accept(&packets[index], |_| Ok(()))?;
        }
        for t in 1..=4 {
            assert_eq!(dest.resolve(Tick(t), |_, _| 0)?, Some(t as u8));
        }
        dest.accept(&packets[0], |_| Ok(()))?;
        assert_eq!(dest.stats().late, 1);
        assert_eq!(dest.stats().applied, 4);
        assert_eq!(dest.resolve(Tick(5), |last, n| *last.unwrap() + n as u8)?, Some(5));
        assert_eq!(dest.resolve(Tick(6), |last, n| *last.unwrap() + n as u8)?, Some(6));
        Ok(())
    }

    #[test]
    fn a_conflict_or_invalid_copy_rejects_the_whole_packet() -> Result {
        let mut dest = Inputs::<i8>::new(1, Tick(1));
        let mut source = History::new(1);
        let valid = source.packet(Tick(1), 1i8)?;
        let second = source.packet(Tick(2), 2)?;
        assert!(dest.accept(&second, |i| if *i == 1 { Err(fault("bad axis")) } else { Ok(()) }).is_err());
        assert!(dest.future.is_empty());
        dest.accept(&valid, |_| Ok(()))?;
        let mut replacement = History::new(1);
        replacement.packet(Tick(1), -1i8)?;
        assert!(dest.accept(&replacement.packet(Tick(2), 2)?, |_| Ok(())).is_err());
        assert_eq!(dest.future.len(), 1);
        assert!(dest.accept(&History::new(1).packet(Tick(1 + WINDOW), 3i8)?, |_| Ok(())).is_err());
        dest.accept(&History::new(2).packet(Tick(1), 4i8)?, |_| Ok(()))?;
        assert_eq!(dest.resolve(Tick(1), |_, _| 0)?, Some(1));
        assert_eq!(dest.resolve(Tick(2), |_, _| 0)?, Some(0));
        Ok(())
    }
}
