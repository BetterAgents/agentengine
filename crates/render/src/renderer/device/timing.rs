//! Processor intervals on the drawing thread, across all the views of one requested picture.
use super::{Gpu, Graph, Renderer, Result, Submitted};
use std::cell::RefCell;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(in crate::renderer) enum Phase {
    Stream,
    Lists,
    Materials,
    Upload,
    Record,
    Submit,
    Rest,
}

struct Clock {
    since: Instant,
    phase: Phase,
    times: [Duration; 7],
    changed: bool,
}

thread_local! {
    static CLOCK: RefCell<Option<Clock>> = const { RefCell::new(None) };
}

impl Clock {
    // Charge a nested call (such as a page upload in stream_cells) only to its own phase.
    fn switch(&mut self, next: Phase) -> Phase {
        let now = Instant::now();
        self.times[self.phase as usize] += now - self.since;
        self.since = now;
        std::mem::replace(&mut self.phase, next)
    }
}

#[must_use]
pub(in crate::renderer) struct Span(Phase);

impl Phase {
    #[inline]
    pub(in crate::renderer) fn start(self) -> Option<Span> {
        CLOCK.with_borrow_mut(|clock| Some(Span(clock.as_mut()?.switch(self))))
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        CLOCK.with_borrow_mut(|clock| {
            if let Some(clock) = clock {
                clock.switch(self.0);
            }
        });
    }
}

pub(super) fn changed() {
    CLOCK.with_borrow_mut(|clock| {
        if let Some(clock) = clock {
            clock.changed = true;
        }
    });
}

impl Renderer {
    /// Time the CPU work of a picture, including its composition in the caller. Returns
    /// disjoint intervals and whether any view built new lists. Without a capture the
    /// markers neither read the clock nor allocate. Calls on other threads are independent.
    pub fn time_frame<T>(draw: impl FnOnce() -> T) -> (T, [(&'static str, Duration); 7], bool) {
        struct Restore(Option<Clock>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CLOCK.set(self.0.take());
            }
        }
        let clock = Clock { since: Instant::now(), phase: Phase::Rest, times: [Duration::ZERO; 7], changed: false };
        let _restore = Restore(CLOCK.replace(Some(clock)));
        let result = draw();
        let mut clock = CLOCK.take().expect("a timed frame is in progress");
        clock.switch(Phase::Rest);
        let names = ["stream", "lists", "materials", "upload", "record", "submit", "rest"];
        (result, std::array::from_fn(|i| (names[i], clock.times[i])), clock.changed)
    }

    /// Submit a picture with the submission interval included in [`Self::time_frame`].
    pub fn submit(gpu: &Gpu, graph: &mut Graph) -> Result<Submitted> {
        let _submit = Phase::Submit.start();
        graph.submit(gpu)
    }
}
