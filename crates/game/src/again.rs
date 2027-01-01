//! A window whose graphics card is gone, and the wait for the next one.
//!
//! The state, the sound and the connections go on without a card. All that was on it comes from them and from the files,
//! in the way of the first start, so [`Screen`](crate::run::Screen) throws it away as a whole and opens the next card.
use agentengine_core::{Fault, Result};
use std::time::{Duration, Instant};

/// So many cards may go within [`WITHIN`]. With one more the reason is most likely the game itself or a broken driver.
const MOST: usize = 3;
const WITHIN: Duration = Duration::from_secs(60);
/// A driver that starts again or is replaced is back before that.
const LONGEST: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(crate) struct Again {
    /// When the last ones went.
    gone: Vec<Instant>,
    wait: Option<Wait>,
}

struct Wait {
    fault: Fault,
    next: Instant,
    /// Of the next card, which has shown no picture yet.
    is_open: bool,
    /// Whether the last one was no card, but a program that draws.
    slow: bool,
}

impl Again {
    /// The card is gone. The fault comes back when it makes no sense to open another one.
    pub fn lost(&mut self, fault: Fault, slow: bool, now: Instant) -> Result<()> {
        self.gone.retain(|at| now.saturating_duration_since(*at) < WITHIN);
        self.gone.push(now);
        // What was on the last card does not fit on the next one either.
        if fault.cause == agentengine_gpu::OUT_OF_MEMORY || self.gone.len() > MOST {
            return Err(fault);
        }
        self.wait = Some(Wait { fault, next: now, is_open: false, slow });
        Ok(())
    }
    /// Whether there is no card at all now.
    pub fn waits(&self) -> bool {
        self.wait.as_ref().is_some_and(|wait| !wait.is_open)
    }
    /// Whether there is no picture of a new card yet. A game alone stands still meanwhile.
    pub fn is_pending(&self) -> bool {
        self.wait.is_some()
    }
    /// Whether to wait on with this one. While a driver is replaced, a system can have nothing else than a program that
    /// draws, and the game would stay with it.
    pub fn refuses(&self, slow: bool) -> bool {
        self.wait.as_ref().is_some_and(|wait| slow && !wait.slow)
    }
    /// Whether somebody should try to open one.
    pub fn is_due(&self, now: Instant) -> bool {
        self.wait.as_ref().is_some_and(|wait| !wait.is_open && now >= wait.next)
    }
    /// What came of it. The first fault comes back when none has opened for too long.
    pub fn tried(&mut self, opened: bool, now: Instant) -> Result<()> {
        let Some(wait) = &mut self.wait else { return Ok(()) };
        wait.is_open = opened;
        wait.next = now + PAUSE;
        let since = self.gone.last().map_or(Duration::ZERO, |at| now.saturating_duration_since(*at));
        if opened || since < LONGEST { Ok(()) } else { Err(wait.fault.clone()) }
    }
    /// The window takes no picture, because others cover it or the screen is off. Nobody waits for the first one then.
    pub fn covered(&mut self, now: Instant) -> Option<Duration> {
        if self.wait.as_ref().is_some_and(|wait| wait.is_open && now >= wait.next) { self.shown(now) } else { None }
    }
    /// A picture is in the window. How long there was none, if this is the first one of a new card.
    pub fn shown(&mut self, now: Instant) -> Option<Duration> {
        self.wait.take()?;
        self.gone.last().map(|at| now.saturating_duration_since(*at))
    }
}

#[cfg(test)]
mod tests;
