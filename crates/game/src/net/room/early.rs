//! Motors and places that arrive before the change that brings their revision.
use super::super::motion::OWNER;
use agentengine_core::Tick;
use agentengine_net::stream::FRAME;
use std::collections::BTreeSet;

/// So many packets at most, and no more bytes than a frame has.
const MOST: usize = 64;

/// In the order in which they are due: the revision, the tick and the packet.
pub type Early = BTreeSet<(u64, Tick, Vec<u8>)>;

/// A motor replaces the older one of the same revision. Without space the last revision gives way, its oldest packet
/// first: the next one is due first, and a guest that only kept the newest would never have any in time.
/// Returns how many packets had to go.
pub fn keep(early: &mut Early, revision: u64, tick: Tick, packet: &[u8]) -> u64 {
    let before = early.len() + 1;
    if packet[1] == OWNER {
        early.retain(|(of, at, old)| *of != revision || old[1] != OWNER || *at >= tick);
    }
    early.insert((revision, tick, packet.to_vec()));
    while early.len() > MOST || early.iter().map(|(.., packet)| packet.len()).sum::<usize>() > FRAME {
        let last = early.last().map_or(0, |one| one.0);
        let oldest = early.range((last, Tick(0), Vec::new())..).next().cloned();
        early.retain(|one| Some(one) != oldest.as_ref());
    }
    (before - early.len()) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(early: &Early) -> Vec<(u64, u64)> {
        early.iter().map(|(revision, tick, _)| (*revision, tick.0)).collect()
    }

    #[test]
    fn the_next_revision_stays_and_the_last_one_gives_way() {
        let mut early = Early::default();
        for tick in 0..200 {
            assert_eq!(keep(&mut early, u64::MAX, Tick(tick), &[0, 3]), u64::from(tick >= MOST as u64));
        }
        assert_eq!(left(&early)[0].1, 200 - MOST as u64);
        // What is due sooner has space all the same.
        assert_eq!(keep(&mut early, 5, Tick(7), &[0, 3]), 1);
        for revision in 6..200 {
            keep(&mut early, revision, Tick(revision), &[3; 1200]);
            assert!(early.len() <= MOST && early.iter().map(|one| one.2.len()).sum::<usize>() <= FRAME);
        }
        assert_eq!(left(&early)[..3], [(5, 7), (6, 6), (7, 7)]);
    }

    #[test]
    fn a_motor_replaces_the_older_one_of_its_revision_alone() {
        let (mut early, motor) = (Early::default(), [0, OWNER]);
        assert_eq!([(1, 3), (2, 6), (2, 9)].map(|(of, at)| keep(&mut early, of, Tick(at), &motor)), [0, 0, 1]);
        assert_eq!(left(&early), [(1, 3), (2, 9)]);
        // One that comes twice counts once, and places do not replace each other, because they can be of other roots.
        assert_eq!(keep(&mut early, 2, Tick(9), &motor), 1);
        assert_eq!([6, 9].map(|at| keep(&mut early, 2, Tick(at), &[0, 3])), [0, 0]);
        assert_eq!(left(&early), [(1, 3), (2, 6), (2, 9), (2, 9)]);
    }
}
