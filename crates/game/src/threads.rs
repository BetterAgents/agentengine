//! Whether the next large step gets several threads.
//!
//! Which is faster depends on what other programs do. With free cores several threads need less than half as long as
//! one, and with none free up to ten times as long. No system tells that in advance, so this measures it. It
//! begins with one thread and tries several. A single slow step ends the trial, and the next trial has to wait.
//! The state is the same with any number of threads, so a clock may decide here.
use agentengine_core::jobs;
use std::{cell::RefCell, rc::Rc, time::Instant};

/// So many steps with one thread tell how long it takes. The one in the middle counts, because any step can be held up.
const KNOWN: usize = 3;
/// A step with several threads is slow if it takes so many times as long as one with one thread.
const SLOW: f64 = 1.5;
/// It was the fault of the threads if one thread is so many times as fast right after it.
const FAULT: f64 = 1.2;
/// After so many steps several threads must have saved a tenth of the time.
const TRIAL: usize = 20;
const SAVED: f64 = 0.9;
/// Seconds before the next trial. They double with each that fails.
const WAIT: (f64, f64) = (1., 30.);
/// Seconds after which one step tells again how long one thread takes. The clock of a processor changes with its load.
const AGAIN: f64 = 3.;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// One thread, and no trial before this time.
    One {
        until: f64,
    },
    Several,
    /// One step with one thread, because several took too long. It was their fault if this one takes less for its size.
    /// Otherwise more has become to do, or the whole computer was held up.
    Compare {
        less: f64,
    },
}

/// It is told the time in seconds from any moment on and reads no clock itself.
#[derive(Debug)]
struct Choice {
    mode: Mode,
    /// Seconds for each unit of size of the last steps with one thread.
    one: Vec<f64>,
    /// When the last of them was.
    known: f64,
    /// Since when several threads do well, and for how many steps they took how long together.
    since: f64,
    steps: usize,
    sum: f64,
    /// How long the next trial waits if this one fails.
    wait: f64,
}

impl Default for Choice {
    fn default() -> Self {
        let mode = Mode::One { until: f64::NEG_INFINITY };
        Self { mode, one: Vec::new(), known: 0., since: 0., steps: 0, sum: 0., wait: WAIT.0 }
    }
}

impl Choice {
    /// Whether the step that begins now gets several threads.
    fn several(&mut self, now: f64) -> bool {
        match self.mode {
            Mode::One { until } if self.one.len() == KNOWN && now >= until => {
                self.mode = Mode::Several;
                (self.since, self.steps, self.sum) = (now, 0, 0.);
                true
            }
            Mode::Several => now - self.known < AGAIN,
            Mode::One { .. } | Mode::Compare { .. } => false,
        }
    }

    /// A step of this size has ended now and took so many seconds, with several threads or with one.
    fn took(&mut self, size: usize, seconds: f64, several: bool, now: f64) {
        let took = seconds / size.max(1) as f64;
        if !several {
            if self.one.len() == KNOWN {
                self.one.remove(0);
            }
            self.one.push(took);
            self.known = now;
            if let Mode::Compare { less } = self.mode {
                self.mode = Mode::Several;
                if took < less {
                    self.mode = Mode::One { until: now + self.wait };
                    self.wait = (self.wait * 2.).min(WAIT.1);
                }
            }
            return;
        }
        let mut one = self.one.clone();
        one.sort_by(f64::total_cmp);
        let one = one[one.len() / 2];
        (self.steps, self.sum) = (self.steps + 1, self.sum + took);
        if took > SLOW * one {
            self.mode = Mode::Compare { less: took / FAULT };
        } else if self.steps == TRIAL {
            let less = self.sum / TRIAL as f64 / SAVED;
            if one < less {
                self.mode = Mode::Compare { less };
            }
            (self.steps, self.sum) = (0, 0.);
        } else if now - self.since > self.wait {
            (self.since, self.wait) = (now, (self.wait / 2.).max(WAIT.0));
        }
    }
}

/// Chooses for the steps of a game in a window. See [`jobs::choosing`].
pub(crate) struct Threads {
    start: Instant,
    /// The choice, and the size and the beginning of the step that runs.
    now: RefCell<(Choice, usize, f64)>,
}

impl Threads {
    pub fn new() -> Rc<Self> {
        Rc::new(Self { start: Instant::now(), now: RefCell::default() })
    }
}

/// Let `threads` choose for all large steps in `work`. `None` stands for a game without a window: they have one thread.
pub(crate) fn chosen<R>(threads: Option<Rc<dyn jobs::Chooser>>, work: impl FnOnce() -> R) -> R {
    match threads {
        Some(threads) => jobs::choosing(threads, work),
        None => work(),
    }
}

impl jobs::Chooser for Threads {
    fn begins(&self, size: usize) -> bool {
        let now = self.start.elapsed().as_secs_f64();
        let mut own = self.now.borrow_mut();
        (own.1, own.2) = (size, now);
        own.0.several(now)
    }
    fn ended(&self, shared: bool) {
        let now = self.start.elapsed().as_secs_f64();
        let (choice, size, began) = &mut *self.now.borrow_mut();
        choice.took(*size, now - *began, shared, now);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(feature = "physics")]
    use crate::{prelude::*, session::Session};
    #[cfg(feature = "physics")]
    use std::thread;

    /// Steps 60 times a second for so many seconds, and gives how many of them were shared and when each trial began.
    /// `takes` tells how long a step at this time takes with several threads or with one.
    fn play(choice: &mut Choice, from: f64, long: f64, takes: impl Fn(f64, bool) -> f64) -> (f64, Vec<f64>) {
        let (steps, mut shared, mut trials, mut before) = ((long * 60.) as usize, 0, Vec::new(), false);
        for step in 0..steps {
            let now = from + step as f64 / 60.;
            let several = choice.several(now);
            if several && !before {
                trials.push(now);
            }
            shared += usize::from(several);
            before = several;
            let seconds = takes(now, several);
            choice.took(1000, seconds, several, now + seconds);
        }
        (shared as f64 / steps as f64, trials)
    }
    const ONE: f64 = 0.001;

    #[test]
    fn free_cores_are_used_at_once_and_one_thread_is_measured_again() {
        let mut choice = Choice::default();
        let (shared, trials) = play(&mut choice, 0., 30., |_, several| if several { 0.4 * ONE } else { ONE });
        assert!(shared > 0.98 && trials.len() == 10, "{shared} {trials:?}");
        assert!(trials[0] < 0.1);
    }

    #[test]
    fn a_full_computer_costs_one_slow_step_and_then_a_longer_wait_each_time() {
        let mut choice = Choice::default();
        let (shared, trials) = play(&mut choice, 0., 120., |_, several| if several { 12. * ONE } else { ONE });
        let gaps: Vec<_> = trials.windows(2).map(|two| (two[1] - two[0]).round()).collect();
        assert_eq!(gaps, [1., 2., 4., 8., 16., 30., 30.]);
        assert!(shared * 120. * 60. < 9., "one step for each trial: {shared}");
        // The other programs have ended. The next trial goes on, and the wait gets short again.
        let (shared, _) = play(&mut choice, 120., 120., |_, several| if several { 0.4 * ONE } else { ONE });
        assert!(shared > 0.7 && choice.wait == 1., "{shared} {choice:?}");
    }

    #[test]
    fn a_lucky_step_does_not_shorten_the_wait() {
        let mut choice = Choice::default();
        // Each tenth step is slow.
        let slow = |now: f64, several| if several && (now * 60.).round() % 10. == 0. { 12. * ONE } else { ONE };
        let (_, trials) = play(&mut choice, 0., 60., slow);
        assert!(trials.windows(2).all(|two| two[1] - two[0] >= 1.) && choice.wait > 8., "{trials:?} {choice:?}");
    }

    #[test]
    fn several_threads_that_save_nothing_are_given_up() {
        let mut choice = Choice::default();
        let (shared, trials) = play(&mut choice, 0., 60., |_, _| ONE);
        assert!(trials.len() < 8 && shared < 0.05, "{shared} {trials:?}");
    }

    #[test]
    fn more_to_do_and_a_held_up_computer_are_no_fault_of_the_threads() {
        let mut choice = Choice::default();
        // From the tenth second on everything takes three times as long for its size.
        let grown = |now, several| if now < 10. { ONE } else { 3. * ONE } * if several { 0.4 } else { 1. };
        let (shared, _) = play(&mut choice, 0., 20., grown);
        assert!(shared > 0.95 && choice.wait == 1., "{shared} {choice:?}");
        // One step that was held up costs one trial and no more.
        let held = |now: f64, several| if (now - 22.).abs() < 0.008 { 0.3 } else { grown(now, several) };
        let (shared, _) = play(&mut choice, 20., 20., held);
        assert!(shared > 0.9 && choice.wait <= 2., "{shared} {choice:?}");
    }

    #[test]
    fn a_step_that_got_no_team_tells_of_one_thread() {
        let mut choice = Choice::default();
        for step in 0..100 {
            let now = step as f64 / 60.;
            choice.several(now);
            // Another session has the team each time.
            choice.took(1000, ONE, false, now + ONE);
        }
        assert_eq!((choice.mode, choice.one.len(), choice.steps), (Mode::Several, KNOWN, 0));
    }

    #[test]
    fn a_step_is_timed_and_a_panic_in_it_is_forgotten() {
        use jobs::Chooser;
        let threads = Threads::new();
        for _ in 0..KNOWN {
            assert!(!threads.begins(5000));
            threads.ended(false);
        }
        // This one never ends.
        assert!(threads.begins(5000));
        threads.begins(3000);
        threads.ended(false);
        assert_eq!(threads.now.borrow().0.one.len(), KNOWN);
    }

    /// Boxes that fall on each other, enough for several threads.
    #[cfg(feature = "physics")]
    #[derive(Clone, Reflect)]
    pub(crate) struct Heap {
        world: World,
        physics: Physics,
        /// The tick in which it panics.
        fails: u64,
    }
    #[cfg(feature = "physics")]
    impl Game for Heap {
        const NAME: &str = "heap";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let ground = world.spawn("ground");
            world.with(ground, Transform::at(Vec3::DOWN * 0.5));
            world.with(ground, Collider::cuboid(Vec3::new(90., 1., 90.)));
            for i in 0..1000 {
                let at = Vec3::new((i % 10) as f32 * 1.1, 0.6 + (i / 100) as f32 * 1.2, (i / 10 % 10) as f32 * 1.1);
                let one = world.spawn("");
                let body = Body { can_sleep: false, ..Body::dynamic() };
                world.with(one, Transform::at(at)).with(one, Collider::cuboid(Vec3::ONE)).with(one, body);
            }
            Ok(Self { world, physics: Physics::new(), fails: 0 })
        }
        fn step(&mut self, step: &mut Step<()>) {
            self.physics.step(&mut self.world);
            assert!(step.tick.0 != self.fails, "in the test");
        }
    }

    #[cfg(feature = "physics")]
    #[test]
    fn the_choice_changes_no_state_and_no_save_and_stays_with_its_session() {
        use agentengine_reflect::{save, state_hash};

        /// Another answer each time. Counts how often it was yes.
        struct Turns(std::cell::Cell<bool>, std::cell::Cell<usize>);
        impl jobs::Chooser for Turns {
            fn begins(&self, _: usize) -> bool {
                let yes = self.0.replace(!self.0.get());
                self.1.set(self.1.get() + usize::from(yes));
                yes
            }
            fn ended(&self, _: bool) {}
        }
        let folder = tempfile::tempdir().unwrap();
        let turns = [true, false].map(|first| Rc::new(Turns(first.into(), 0.into())));
        let [a, b] = turns.clone().map(|turns| {
            let mut session = Session::<Heap>::new(1, None, folder.path().into()).unwrap();
            session.threads = Some(turns);
            (0..90).for_each(|_| session.step());
            session
        });
        assert_eq!((a.broken.as_ref(), state_hash(&a.state.game)), (None, state_hash(&b.state.game)));
        assert!(save(&a.state.game) == save(&b.state.game), "the saves differ");
        // A small computer has no team, and nobody is asked. Another test may have it, then a yes is not enough.
        let has_team = !jobs::each_of_team(|| ()).is_empty();
        assert!(!has_team || turns.iter().all(|turns| turns.1.get() > 20), "{:?}", turns.map(|turns| turns.1.get()));

        // A copy looks ahead or plays again, and has one thread.
        assert!(a.copy().unwrap().threads.is_none() && a.saved().unwrap().threads.is_none());
    }

    #[cfg(feature = "physics")]
    #[test]
    fn after_a_panic_the_thread_has_no_team_any_more() {
        let folder = tempfile::tempdir().unwrap();
        let mut session = Session::<Heap>::new(1, None, folder.path().into()).unwrap();
        session.threads = Some(Rc::new(true));
        session.state.game.fails = 3;
        (0..5).for_each(|_| session.step());
        assert!(session.broken.is_some() && session.tick.0 == 2, "{:?}", session.broken);
        assert_eq!(jobs::together(1, || thread::current().id()), thread::current().id());
    }
}
