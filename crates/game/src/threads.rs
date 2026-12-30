//! Whether the large steps of the next tick get several threads.
//!
//! Which is faster depends on what other programs do. With free cores several threads need less than half as long as
//! one, and with none free up to ten times as long. No system tells that in advance, so this measures it. It
//! begins with one thread and tries several. A single slow step ends the trial, and the next trial has to wait.
//! The state is the same with any number of threads, so a clock may decide here.
use agentengine_core::jobs;
use std::{
    cell::RefCell,
    mem::{replace, take},
    rc::Rc,
    time::Instant,
};

/// So many steps with one thread tell how long it takes. The one in the middle counts, because any step can be held up.
const KNOWN: usize = 3;
/// A step with several threads is slow if it takes so many times as long as one with one thread.
const SLOW: f64 = 1.5;
/// It was the fault of the threads if one thread is so many times as fast right after it.
const FAULT: f64 = 1.2;
/// After so many steps several threads must have saved a tenth of the time.
const TRIAL: usize = 20;
const SAVED: f64 = 0.9;
/// Seconds before the next trial. They double with each that fails at once.
const WAIT: (f64, f64) = (1., 30.);
/// A trial that did well for so many seconds was worth it, even if it ends with a slow step. The next one waits short.
const WELL: f64 = 0.5;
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
        /// This was the second slow step in a second. That is enough, whoever is at fault.
        again: bool,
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
    /// When several threads were slow the last time.
    slow: f64,
    /// Since when this trial runs, and for how many steps several threads took how long together.
    since: f64,
    steps: usize,
    sum: f64,
    /// How long the next trial waits if this one fails.
    wait: f64,
}

impl Default for Choice {
    fn default() -> Self {
        let mode = Mode::One { until: f64::NEG_INFINITY };
        let slow = f64::NEG_INFINITY;
        Self { mode, one: Vec::new(), known: 0., slow, since: 0., steps: 0, sum: 0., wait: WAIT.0 }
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
            if let Mode::Compare { less, again } = self.mode {
                self.mode = Mode::Several;
                if took < less {
                    self.mode = Mode::One { until: now + self.wait };
                    self.wait = (self.wait * 2.).min(WAIT.1);
                } else if again {
                    self.mode = Mode::One { until: now + WAIT.0 };
                }
            }
            return;
        }
        let mut one = self.one.clone();
        one.sort_by(f64::total_cmp);
        let one = one[one.len() / 2];
        (self.steps, self.sum) = (self.steps + 1, self.sum + took);
        if took > SLOW * one {
            let again = now - replace(&mut self.slow, now) < WAIT.0;
            self.mode = Mode::Compare { less: took / FAULT, again };
        } else if self.steps >= TRIAL {
            let less = self.sum / self.steps as f64 / SAVED;
            if one < less {
                self.mode = Mode::Compare { less, again: false };
            } else if now - self.since > WELL {
                self.wait = WAIT.0;
            }
            (self.steps, self.sum) = (0, 0.);
        }
    }
}

/// Chooses once for all large steps of a tick, and judges them together. A unit of size can cost many times as much in
/// one world of a game as in another, so a step tells nothing about the next one, but a tick does.
#[derive(Debug, Default)]
struct Ticks {
    choice: Choice,
    /// What it said for this tick. `None` before the first large step.
    several: Option<bool>,
    /// Whether another session had the team in one of the steps. Such a tick tells nothing.
    refused: bool,
    /// The size and the beginning of the step that runs.
    step: (usize, f64),
    /// The size of all steps that have ended, their seconds, and when the last one did.
    done: (usize, f64, f64),
}

impl Ticks {
    fn next(&mut self) {
        let (size, seconds, now) = self.done;
        if let (Some(several), false, 1..) = (self.several, self.refused, size) {
            self.choice.took(size, seconds, several, now);
        }
        *self = Self { choice: take(&mut self.choice), ..Self::default() };
    }
    fn begins(&mut self, size: usize, now: f64) -> bool {
        self.step = (size, now);
        *self.several.get_or_insert_with(|| self.choice.several(now))
    }
    fn ended(&mut self, shared: bool, now: f64) {
        self.refused |= self.several != Some(shared);
        let (size, began) = self.step;
        self.done = (self.done.0 + size, self.done.1 + now - began, now);
    }
}

/// Chooses for the ticks of a session.
pub(crate) trait Chooser: jobs::Chooser {
    /// The next tick begins.
    fn tick(&self) {}
    /// One for a copy of the session. It learns nothing from this one and teaches it nothing.
    fn anew(&self) -> Rc<dyn Chooser>;
}

/// Chooses for a game in a window. See [`jobs::choosing`].
pub(crate) struct Threads {
    start: Instant,
    ticks: RefCell<Ticks>,
}

impl Threads {
    pub fn new() -> Rc<Self> {
        Rc::new(Self { start: Instant::now(), ticks: RefCell::default() })
    }
}

/// Let `threads` choose for all large steps in the tick `work`. `None` stands for a game without a window: they have one
/// thread.
pub(crate) fn chosen<R>(threads: Option<Rc<dyn Chooser>>, work: impl FnOnce() -> R) -> R {
    let Some(threads) = threads else { return work() };
    threads.tick();
    jobs::choosing(threads, work)
}

impl jobs::Chooser for Threads {
    fn begins(&self, size: usize) -> bool {
        self.ticks.borrow_mut().begins(size, self.start.elapsed().as_secs_f64())
    }
    fn ended(&self, shared: bool) {
        self.ticks.borrow_mut().ended(shared, self.start.elapsed().as_secs_f64());
    }
}
impl Chooser for Threads {
    fn tick(&self) {
        self.ticks.borrow_mut().next();
    }
    fn anew(&self) -> Rc<dyn Chooser> {
        Self::new()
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

    /// The same answer each time.
    impl Chooser for bool {
        fn anew(&self) -> Rc<dyn Chooser> {
            Rc::new(*self)
        }
    }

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
    fn a_slow_step_that_ends_the_first_steps_does_not_end_the_check_of_the_average() {
        // The slow one is step `TRIAL`, and the one with one thread after it is as slow. Later several threads take longer.
        let mut choice = Choice::default();
        let (mut shared, mut later) = (0, 0);
        for step in 0..60 * 60 {
            let (now, after) = (step as f64 / 60., shared == TRIAL);
            let several = choice.several(now);
            shared += usize::from(several);
            let took = match several {
                true if shared == TRIAL => 2.,
                true if shared > 2 * TRIAL => 1.3,
                true => 0.45,
                false if after => 2.,
                false => 1.,
            };
            later += usize::from(took == 1.3);
            choice.took(1000, took * ONE, several, now);
        }
        assert!(shared > 2 * TRIAL && later < 10 * TRIAL, "{shared} {later} {choice:?}");
    }

    #[test]
    fn a_rare_slow_step_costs_one_second() {
        let mut choice = Choice::default();
        // One in five seconds. In between several threads do well.
        let rare = |now: f64, several| match several {
            true if (now * 60.).round() % 300. == 299. => 8. * ONE,
            true => 0.45 * ONE,
            false => ONE,
        };
        let (shared, trials) = play(&mut choice, 0., 120., rare);
        assert!(shared > 0.75 && choice.wait <= 2., "{shared} {trials:?} {choice:?}");
    }

    #[test]
    fn two_slow_steps_in_a_second_are_enough_whoever_is_at_fault() {
        let mut choice = Choice::default();
        play(&mut choice, 0., 1., |_, several| if several { 0.4 * ONE } else { ONE });
        // Now everything is slow at random, and one thread always more than several.
        let mut slow = Vec::new();
        for step in 60..120 {
            let now = step as f64 / 60.;
            let several = choice.several(now);
            if several {
                slow.push(now);
            }
            let known = choice.one.iter().copied().fold(0., f64::max) * 1000.;
            choice.took(1000, if several { 2. * known } else { 4. * known }, several, now);
        }
        assert_eq!((slow.len(), choice.wait), (2, 1.), "{slow:?} {choice:?}");
    }

    /// Two worlds in each tick, where a unit costs so many times as much in the second.
    fn two_worlds(ticks: &mut Ticks, costs: f64, several: f64) -> f64 {
        let mut shared = 0;
        for tick in 0..60 * 60 {
            let mut now = tick as f64 / 60.;
            ticks.next();
            let answers = [(1000, 1.), (500, costs)].map(|(size, cost)| {
                let yes = ticks.begins(size, now);
                now += size as f64 * 1e-6 * cost * if yes { several } else { 1. };
                ticks.ended(yes, now);
                yes
            });
            assert_eq!(answers[0], answers[1], "one choice for a tick");
            shared += usize::from(answers[0]);
        }
        shared as f64 / 3600.
    }

    #[test]
    fn worlds_whose_units_cost_more_are_judged_together() {
        for costs in [1., 4., 30.] {
            let shared = two_worlds(&mut Ticks::default(), costs, 0.45);
            assert!(shared > 0.98, "{costs}: {shared}");
            let shared = two_worlds(&mut Ticks::default(), costs, 8.);
            assert!(shared < 0.01, "{costs}: {shared}");
        }
    }

    #[test]
    fn a_tick_without_the_team_and_one_that_panics_tell_nothing() {
        let mut ticks = Ticks::default();
        let mut play = |begun: usize, ended: &[bool]| {
            ticks.next();
            let yes = (0..begun).map(|_| ticks.begins(1000, 0.)).last();
            ended.iter().for_each(|shared| ticks.ended(*shared, 9.));
            (yes, ticks.choice.one.len(), ticks.choice.steps)
        };
        for known in 0..KNOWN {
            assert_eq!(play(1, &[false]), (Some(false), known, 0));
        }
        // Another session has the team for one step of two, and then for all.
        assert_eq!(play(2, &[true, false]), (Some(true), KNOWN, 0));
        assert_eq!(play(1, &[false]), (Some(true), KNOWN, 0));
        // The step of this one never ends.
        assert_eq!(play(1, &[]), (Some(true), KNOWN, 0));
        // A tick with nothing large.
        assert_eq!(play(0, &[]), (None, KNOWN, 0));
        play(0, &[]);
        assert_eq!((ticks.choice.mode, ticks.choice.steps), (Mode::Several, 0));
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
        impl Chooser for Turns {
            fn anew(&self) -> Rc<dyn Chooser> {
                unreachable!("only `hot` asks for it")
            }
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
