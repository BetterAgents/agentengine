//! The sender counts packets. The listener measures time in samples on its own clock.
use crate::{FRAME, RATE};
use std::collections::{BTreeMap, VecDeque};

const SECOND: i64 = RATE as i64;
const WINDOW: i64 = 10 * SECOND;
const MAX_JUMP: i64 = 5 * SECOND;
// Room for ten seconds at the transport limit, even across a rate-limit boundary.
const HISTORY: usize = 640;
// At half a turn of the 16-bit clock a signed distance becomes ambiguous.
const HALF_CYCLE: i64 = (1 << 15) * FRAME as i64;
// A second of speech shows the jitter of a line. Until then a late packet says more than the window.
const LEARNED: usize = 50;
const PATIENCE: i64 = SECOND / 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    New(i64),
    Restart(i64),
    Duplicate,
    Old,
}

/// A sliding histogram of arrival minus sender time. Keeping the absolute bins
/// lets a new fastest packet (or expiry of the old one) move *all* delays at once.
#[derive(Default)]
pub(super) struct Wait {
    newest: Option<(i64, i64)>,
    muted_through: Option<(u16, i64)>,
    seen: u64,
    arrivals: VecDeque<(i64, i64)>,
    bins: BTreeMap<i64, usize>,
    /// The target before a long silence, until the line has shown its jitter again.
    known: i64,
    /// The line has shown its jitter since the last long silence.
    learned: bool,
}

impl Wait {
    /// Keep only the upper bound on discarded speech. It includes packets
    /// already in the queue and gaps the decoder has already concealed.
    pub fn muted(&self, played: Option<i64>) -> Self {
        let muted_through = self.newest.map(|(head, at)| (head.max(played.unwrap_or(head)) as u16, at));
        Self { muted_through: muted_through.or(self.muted_through), ..Self::default() }
    }

    /// Track only the number of a valid packet received during temporary mute.
    pub fn discard(&mut self, number: u16, now: i64) {
        if !self.suppressed(number, now) {
            self.muted_through = Some((number, now));
        }
    }

    fn suppressed(&self, number: u16, now: i64) -> bool {
        self.muted_through
            .is_some_and(|(through, at)| now - at < HALF_CYCLE && number.wrapping_sub(through) as i16 <= 0)
    }

    pub fn arrive(&mut self, number: u16, now: i64) -> Arrival {
        let mut seq = i64::from(number);
        let mut restart = false;
        let delta = self.newest.map_or(0, |(head, _)| i64::from(number.wrapping_sub(head as u16) as i16));
        // Test the mute boundary before the five-second discontinuity rule.
        // A delayed copy must not start a fresh talkspurt, even after silence.
        if self.suppressed(number, now) {
            // A fast sender may cross half a turn before our clock does.
            // Only continuous forward progress can prove the crossing.
            if delta <= 0 || delta * FRAME as i64 > MAX_JUMP {
                return Arrival::Old;
            }
            self.muted_through = None;
        }
        if let Some((head, at)) = self.newest {
            if delta.abs() * FRAME as i64 > MAX_JUMP || now - at > MAX_JUMP {
                // Numbers advance through silence. If they agree with our clock it is the same line.
                let passed = ((now - at) / FRAME as i64) as u16;
                let same = number.wrapping_sub(head as u16).wrapping_sub(passed) as i16;
                self.known = if same.unsigned_abs() < LEARNED as u16 { self.remembered() } else { 0 };
                self.learned = false;
                self.arrivals.clear();
                self.bins.clear();
                self.seen = 0;
                self.newest = None;
                restart = true;
            } else {
                seq = head + delta;
                if delta > 0 {
                    self.seen = self.seen.checked_shl(delta as u32).unwrap_or(0);
                } else if delta <= -64 {
                    return Arrival::Old;
                } else if self.seen & (1 << -delta) != 0 {
                    return Arrival::Duplicate;
                }
            }
        }
        if let Some((head, _)) = self.newest
            && seq <= head
        {
            self.seen |= 1 << (head - seq);
        } else {
            self.newest = Some((seq, now));
            self.seen |= 1;
        }

        while self.arrivals.len() >= HISTORY || self.arrivals.front().is_some_and(|&(at, _)| now - at >= WINDOW) {
            let (_, transit) = self.arrivals.pop_front().unwrap();
            let count = self.bins.get_mut(&transit).unwrap();
            *count -= 1;
            if *count == 0 {
                self.bins.remove(&transit);
            }
        }
        let transit = now - seq * FRAME as i64;
        self.arrivals.push_back((now, transit));
        *self.bins.entry(transit).or_default() += 1;
        if self.arrivals.len() >= LEARNED {
            self.learned = true;
            self.known = 0;
        }
        if restart { Arrival::Restart(seq) } else { Arrival::New(seq) }
    }

    /// Arrival on the fastest path seen in the window, in local samples.
    pub fn earliest(&self, seq: i64) -> i64 {
        seq * FRAME as i64 + self.fastest()
    }

    fn fastest(&self) -> i64 {
        self.bins.first_key_value().map_or(0, |(&transit, _)| transit)
    }

    /// Whether a packet missing at its deadline may still come. Once later
    /// packets are there it is lost, unless the line has shown jitter and it
    /// can still be no later than those before.
    pub fn may_come(&self, seq: i64, now: i64) -> bool {
        let overtaken = self.newest.is_some_and(|(head, _)| head > seq);
        let patience = match self.spread() {
            _ if !overtaken => PATIENCE,
            steady if steady < FRAME as i64 => return false,
            spread => PATIENCE.min(spread + FRAME as i64),
        };
        !self.learned && now + FRAME as i64 <= self.earliest(seq) + patience
    }

    /// How long after its earliest arrival a packet plays, up to 200 ms.
    pub fn target(&self) -> i64 {
        self.measured().max(self.known)
    }

    fn measured(&self) -> i64 {
        (self.spread() + FRAME as i64).min(SECOND / 5)
    }

    /// The target for after a silence. A steady word lowers it by as much of a
    /// second as it has lasted, so that one late packet does not stay forever.
    fn remembered(&self) -> i64 {
        let (new, count) = (self.measured(), self.arrivals.len().min(LEARNED) as i64);
        new + (self.known - new).max(0) * (LEARNED as i64 - count) / LEARNED as i64
    }

    /// Nearest-rank 97th percentile. The target adds a whole packet for in-band repair.
    fn spread(&self) -> i64 {
        let mut skip = self.arrivals.len() * 3 / 100;
        for (&transit, &count) in self.bins.iter().rev() {
            if skip < count {
                return transit - self.fastest();
            }
            skip -= count;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: i64 = FRAME as i64;

    #[test]
    fn ninety_seven_of_a_hundred_plus_a_packet_and_no_votes_from_duplicates() {
        let mut wait = Wait::default();
        for number in 0..100 {
            let jitter = match number {
                0..=95 => 0,
                96 => 3 * PACKET,
                _ => 8 * PACKET,
            };
            let at = i64::from(number) * PACKET + jitter;
            assert_eq!(wait.arrive(number, at), Arrival::New(i64::from(number)));
        }
        assert_eq!(wait.target(), 4 * PACKET);
        for _ in 0..64 {
            assert_eq!(wait.arrive(99, 114 * PACKET), Arrival::Duplicate);
        }
        assert_eq!(wait.target(), 4 * PACKET);
        assert_eq!(wait.arrive(100, 120 * PACKET), Arrival::New(100));
        assert_eq!(wait.target(), 9 * PACKET);
        for n in 101..=104 {
            wait.arrive(n, (i64::from(n) + 20) * PACKET);
        }
        assert_eq!(wait.target(), SECOND / 5);
    }

    #[test]
    fn the_fastest_path_can_arrive_later_and_expires_after_ten_seconds() {
        let mut wait = Wait::default();
        wait.arrive(0, 3 * PACKET);
        wait.arrive(3, 3 * PACKET);
        wait.arrive(1, 4 * PACKET);
        wait.arrive(2, 5 * PACKET);
        assert_eq!(wait.earliest(3), 3 * PACKET);
        assert_eq!(wait.target(), 4 * PACKET);
        for n in 4..500 {
            wait.arrive(n, (i64::from(n) + 3) * PACKET);
        }
        assert_eq!(wait.target(), 4 * PACKET);
        wait.arrive(500, 503 * PACKET);
        assert_eq!(wait.earliest(500), 503 * PACKET);
        assert_eq!(wait.target(), PACKET);
    }

    #[test]
    fn the_mute_cutoff_includes_concealment_and_expires_at_half_a_turn() {
        let mut wait = Wait::default();
        wait.arrive(65534, 0);
        let mut wait = wait.muted(Some(65536)).muted(None);
        assert_eq!(wait.arrive(65535, 6 * SECOND), Arrival::Old);
        assert_eq!(wait.arrive(0, 6 * SECOND), Arrival::Old);
        assert_eq!(wait.arrive(1, 6 * SECOND), Arrival::New(1));
        assert_eq!(wait.target(), PACKET);
        let mut quiet = wait.muted(None);
        assert_eq!(quiet.arrive(32769, 6 * SECOND + HALF_CYCLE), Arrival::New(32769));
        let mut fast = wait.muted(None);
        assert_eq!(fast.arrive(32768, 6 * SECOND + HALF_CYCLE - 3 * PACKET), Arrival::New(32768));
        assert_eq!(fast.arrive(32770, 6 * SECOND + HALF_CYCLE - PACKET), Arrival::New(32770));
    }

    #[test]
    fn wrapping_and_restart_are_distinct_even_after_gated_silence() {
        let mut wait = Wait::default();
        assert_eq!(wait.arrive(65534, 0), Arrival::New(65534));
        assert_eq!(wait.arrive(0, PACKET), Arrival::New(65536));
        assert_eq!(wait.arrive(65535, 2 * PACKET), Arrival::New(65535));
        assert_eq!(wait.arrive(65535, 3 * PACKET), Arrival::Duplicate);
        assert_eq!(wait.arrive(250, 4 * PACKET), Arrival::New(65536 + 250));
        assert_eq!(wait.arrive(501, 5 * PACKET), Arrival::Restart(501));
        assert_eq!(wait.target(), PACKET);
        assert_eq!(wait.arrive(500, 6 * SECOND), Arrival::Restart(500));
        assert_eq!(wait.arrive(500 + 32768, 6 * SECOND), Arrival::Restart(33268));
        assert_eq!(wait.target(), PACKET);
    }
}
