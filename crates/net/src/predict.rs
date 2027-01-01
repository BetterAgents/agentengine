//! One owner's fixed-tick movement history. The values are canonical checkpoints, including all
//! state needed for the next step. A correction has no access to ordinary gameplay or its effects.
use agentengine_core::{Fault, Result, Tick};
use std::collections::VecDeque;

pub const HISTORY: usize = 128;
pub const REPLAY: usize = 32;
pub const INTERVAL: u64 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PredictionStats {
    pub confirmed: Option<Tick>,
    pub predicted: Option<Tick>,
    pub corrections: u64,
    pub replayed: u64,
    pub deepest: usize,
    pub last_replay: usize,
    pub resyncs: u64,
    pub waiting: bool,
}

struct Frame<I> {
    tick: Tick,
    input: I,
    after: Option<Vec<u8>>,
}

/// Push one canonical input per consecutive target tick. On each update supply at most the newest
/// checkpoint received for this grant. Older finalized slots can never be revised.
pub struct Prediction<I> {
    frames: VecDeque<Frame<I>>,
    current: Option<Vec<u8>>,
    first: Option<Tick>,
    /// The steps could come out otherwise now.
    doubts: bool,
    stats: PredictionStats,
}
impl<I> Default for Prediction<I> {
    fn default() -> Self {
        Self { frames: VecDeque::new(), current: None, first: None, doubts: false, stats: PredictionStats::default() }
    }
}
impl<I: Default> Prediction<I> {
    pub fn stats(&self) -> PredictionStats {
        self.stats
    }
    pub fn current(&self) -> Option<&[u8]> {
        self.current.as_deref()
    }
    pub fn push(&mut self, tick: Tick, input: I) -> Result {
        if self.frames.back().is_some_and(|f| f.tick.0.checked_add(1) != Some(tick.0)) {
            return Err(Fault::new(format!("prediction skipped an input before tick {}", tick.0))
                .fix("queue consecutive inputs or restart from a new control grant"));
        }
        self.first.get_or_insert(tick);
        if self.frames.len() == HISTORY {
            self.frames.pop_front();
        }
        self.frames.push_back(Frame { tick, input, after: None });
        Ok(())
    }
    /// Start a new contiguous run after the local game stopped sampling input.
    /// Keep the diagnostic totals, but never replay a move from the old run.
    pub fn restart(&mut self) {
        self.frames.clear();
        self.first = None;
        self.forget_pose();
    }
    /// Drop old poses on a teleport or a new lifetime. Retain the inputs in flight after the cut.
    pub fn cut(&mut self, tick: Tick) {
        self.retire(tick);
        self.forget_pose();
        for frame in &mut self.frames {
            frame.after = None;
        }
    }
    /// What the steps depend on is not the same any more, such as ground that somebody has dug. So the next checkpoint
    /// is replayed even if it is as expected.
    pub fn doubt(&mut self) {
        self.doubts = true;
    }
    fn forget_pose(&mut self) {
        self.current = None;
        self.stats.confirmed = None;
        self.stats.predicted = None;
        self.stats.waiting = false;
        self.stats.last_replay = 0;
    }
    fn retire(&mut self, tick: Tick) {
        while self.frames.front().is_some_and(|f| f.tick <= tick) {
            self.frames.pop_front();
        }
    }
    /// A true result means the pose changed due to a disagreement. Update a visual offset once,
    /// after the replay. Replaying an input never invokes the live input sampler.
    pub fn update(
        &mut self,
        checkpoint: Option<(Tick, Vec<u8>)>,
        mut step: impl FnMut(&[u8], &I, Tick) -> Result<Vec<u8>>,
    ) -> Result<bool> {
        self.stats.last_replay = 0;
        let mut corrected = false;
        let mut replay = false;
        let previous = self.stats.predicted;
        let mut doubted = None;
        if let Some((tick, state)) = checkpoint.filter(|(tick, _)| self.stats.confirmed.is_none_or(|old| *tick > old)) {
            let known = self.frames.iter().find(|f| f.tick == tick).and_then(|f| f.after.as_ref());
            let same = known.is_some_and(|s| *s == state);
            let doubts = std::mem::take(&mut self.doubts);
            if !same || doubts || self.stats.waiting {
                corrected = known.is_some() && !same;
                self.stats.corrections += u64::from(corrected);
                if self.stats.waiting || previous.is_some_and(|p| p < tick) {
                    self.stats.resyncs += 1;
                }
                replay = previous.is_some_and(|p| p > tick);
                let before = self.current.replace(state);
                doubted = before.filter(|_| doubts && same && replay);
                self.stats.predicted = Some(tick);
            }
            self.stats.waiting = false;
            self.stats.confirmed = Some(tick);
            self.retire(tick);
        }
        let (Some(confirmed), Some(mut at)) = (self.stats.confirmed, self.stats.predicted) else { return Ok(false) };
        let target = self.frames.back().map_or(at, |f| f.tick);
        if target.0.saturating_sub(confirmed.0) > REPLAY as u64 {
            self.stats.waiting = true;
            return Ok(corrected);
        }
        // A pawn may spawn before its first agreed input. Integrate the intervening neutral ticks,
        // including gravity, only at startup. Later gaps require a complete fresh sample.
        while at < target {
            let tick = at.next();
            let Some(state) = self.current.as_deref() else { break };
            let after = if let Some(frame) = self.frames.iter_mut().find(|f| f.tick == tick) {
                let after = step(state, &frame.input, tick)?;
                frame.after = Some(after.clone());
                after
            } else if self.first.is_some_and(|first| tick < first) {
                step(state, &I::default(), tick)?
            } else {
                self.stats.waiting = true;
                break;
            };
            if replay && previous.is_some_and(|p| tick <= p) {
                self.stats.last_replay += 1;
            }
            self.current = Some(after);
            at = tick;
            self.stats.predicted = Some(at);
        }
        if doubted.is_some_and(|before| self.current.as_ref() != Some(&before)) {
            corrected = true;
            self.stats.corrections += 1;
        }
        self.stats.deepest = self.stats.deepest.max(self.stats.last_replay);
        self.stats.replayed += self.stats.last_replay as u64;
        Ok(corrected)
    }
}

/// Input arrival feedback in ticks. A negative margin means this first copy was late.
/// Change rate occasionally, without stretching a simulation tick or jumping over inputs.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    lead: u8,
    early: u16,
    late: u8,
    last: Option<Tick>,
    degraded: bool,
}
impl Timing {
    /// Maximum number of ticks to lead the estimated host time.
    pub const MAX_LEAD: u8 = 12;

    pub fn new(rtt_ms: u32) -> Self {
        let estimate = (u64::from(rtt_ms) * u64::from(Tick::RATE)).div_ceil(2000) + 2;
        let limit = u64::from(Self::MAX_LEAD);
        Self { lead: estimate.min(limit) as u8, early: 0, late: 0, last: None, degraded: estimate > limit }
    }
    pub fn lead(&self) -> u8 {
        self.lead
    }
    pub fn with_lead(lead: u8) -> Self {
        Self { lead: lead.min(Self::MAX_LEAD), degraded: lead > Self::MAX_LEAD, ..Self::new(0) }
    }
    pub fn degraded(&self) -> bool {
        self.degraded
    }
    pub fn report(&mut self, target: Tick, margin: i16) {
        if self.last.is_some_and(|t| t >= target) {
            return;
        }
        self.last = Some(target);
        if margin < 1 && (self.lead > 0 || margin < 0) {
            self.early = 0;
            self.late += 1;
            if self.late >= 3 {
                self.degraded = self.lead == Self::MAX_LEAD;
                self.lead = (self.lead + 1).min(Self::MAX_LEAD);
                self.late = 0;
            }
        } else {
            self.late = self.late.saturating_sub(1);
            self.early = if margin >= 3 { self.early + 1 } else { 0 };
            if self.early >= 120 {
                self.lead = self.lead.saturating_sub(1).max(2);
                self.early = 0;
                self.degraded = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(state: &[u8], input: &u8, _: Tick) -> Result<Vec<u8>> {
        Ok(vec![state[0].wrapping_add(*input), state[1]])
    }

    #[test]
    fn after_tick_s_replay_only_later_inputs_and_compare_the_whole_motor() -> Result {
        let mut p = Prediction::default();
        p.update(Some((Tick(0), vec![0, 4])), walk)?;
        for t in 6..=14 {
            p.push(Tick(t), 1)?;
            p.update(None, walk)?;
        }
        assert_eq!(p.current(), Some([9, 4].as_slice()));
        assert!(p.update(Some((Tick(6), vec![0, 4])), walk)?);
        assert_eq!(p.stats().last_replay, 8);
        assert_eq!(p.current(), Some([8, 4].as_slice()));
        assert!(!p.update(Some((Tick(6), vec![8, 0])), walk)?);
        assert!(p.update(Some((Tick(8), vec![2, 3])), walk)?);
        assert_eq!(p.current(), Some([8, 3].as_slice()));
        assert!(!p.update(Some((Tick(9), vec![3, 3])), walk)?);
        assert_eq!(p.stats().last_replay, 0);
        Ok(())
    }
    #[test]
    fn a_long_silence_freezes_then_recovers_in_bounded_work() -> Result {
        let mut p = Prediction::default();
        p.update(Some((Tick(0), vec![0, 1])), walk)?;
        for t in 1..=500 {
            p.push(Tick(t), 1)?;
            p.update(None, walk)?;
        }
        assert_eq!(p.frames.len(), HISTORY);
        assert_eq!(p.current(), Some([32, 1].as_slice()));
        assert!(p.stats().waiting);
        let mut calls = 0;
        p.update(Some((Tick(495), vec![9, 1])), |state, input, t| {
            calls += 1;
            walk(state, input, t)
        })?;
        assert_eq!(calls, 5);
        assert_eq!(p.current(), Some([14, 1].as_slice()));
        assert!(!p.stats().waiting);
        assert_eq!(p.stats().resyncs, 1);
        assert!(p.push(Tick(502), 1).is_err());
        p.cut(Tick(498));
        p.update(Some((Tick(498), vec![1, 1])), walk)?;
        assert_eq!(p.current(), Some([3, 1].as_slice()));
        Ok(())
    }
    #[test]
    fn restarting_after_a_pause_keeps_totals_and_forgets_old_inputs() -> Result {
        let mut p = Prediction::default();
        p.update(Some((Tick(0), vec![0, 1])), walk)?;
        for t in 1..=3 {
            p.push(Tick(t), 5)?;
            p.update(None, walk)?;
        }
        assert!(p.update(Some((Tick(1), vec![0, 1])), walk)?);
        assert_eq!(p.stats().last_replay, 2);

        p.restart();
        assert_eq!(p.current(), None);
        assert_eq!(p.stats().predicted, None);
        assert_eq!(p.stats().last_replay, 0);
        p.push(Tick(66), 1)?;
        p.update(None, walk)?;
        assert_eq!(p.current(), None);
        p.update(Some((Tick(60), vec![4, 1])), walk)?;
        assert_eq!(p.current(), Some([5, 1].as_slice()));
        assert_eq!(p.stats().predicted, Some(Tick(66)));
        assert_eq!((p.stats().corrections, p.stats().replayed, p.stats().deepest), (1, 2, 2));
        Ok(())
    }
    #[test]
    fn only_new_feedback_changes_the_lead() {
        let mut t = Timing::new(100);
        assert_eq!(t.lead(), 5);
        for _ in 0..10 {
            t.report(Tick(1), -1);
        }
        assert_eq!(t.lead(), 5);
        for i in 2..30 {
            t.report(Tick(i), -1);
        }
        assert_eq!(t.lead(), 12);
        assert!(t.degraded());
        for i in 30..150 {
            t.report(Tick(i), 4);
        }
        assert_eq!(t.lead(), 11);
        assert!(!t.degraded());
    }
}
