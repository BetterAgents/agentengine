//! Threads for one large piece of work that must be done before the program goes on, such as a step of the physics.
//!
//! They are not those of [`map`](super::map). A step wakes them all and they wait for each other, so there must not be
//! more of them than fast cores, and none of them may be busy with something else.
//!
//! **Only one piece of work has the team at a time.** Rapier 0.36.1 gives the care of its tree to another thread with
//! `rayon::spawn` when there is one. Later in the same step it waits for that in a plain `recv` of a channel, and a
//! thread that waits there takes up no other work. With several steps in one pool all of its threads can wait like
//! this, and none is left to do what they wait for: the program hangs for good. With one step at a time only one
//! thread waits. In a pool with one thread Rapier does that work in place and never waits.
//! So whoever finds the team taken does not queue, but works [`alone`].
use super::{
    ATTEMPTS, STACK, attempting, cores,
    watch::{Slot, clear, slot as slot_here, watch_for},
};
use rayon::{ThreadPool, ThreadPoolBuilder, current_thread_index};
use std::{
    backtrace::Backtrace,
    cell::{Cell, OnceCell},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, TryLockError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
};

/// What the threads of a team know about the one they work for.
#[derive(Default)]
struct Caller {
    /// Whether a panic ends in an [`attempt`](super::attempt).
    caught: AtomicBool,
    /// Where a panic is told.
    slot: Mutex<Option<Slot>>,
}

thread_local! {
    /// On a thread of a team.
    static CALLER: OnceCell<Arc<Caller>> = const { OnceCell::new() };
    static BY_ONE: Cell<bool> = const { Cell::new(false) };
}
/// See [`attempting`].
pub(super) fn caught() -> bool {
    CALLER.with(|caller| caller.get().is_some_and(|caller| caller.caught.load(Relaxed)))
}
/// See [`tell`](super::tell).
pub(super) fn slot() -> Option<Slot> {
    CALLER.with(|caller| caller.get()?.slot.lock().unwrap_or_else(PoisonError::into_inner).clone())
}

/// Whether the work that this thread panics in can never end, so that a panic hook has to end the program. Ask only in a
/// panic, because it looks at the whole stack.
///
/// The threads that share a stage of Rapier's solver wait for each other in a loop. When one of them panics, the others
/// wait for its part for good, and with them the caller of [`together`]. A panic anywhere else in a step comes back,
/// and so does one in the solver on a thread that is in no [`Team`], where no other has a part. **Without a panic hook
/// that asks this, a program hangs after a panic in the solver.** The hook of `agentengine-game` does.
pub fn never_returns() -> bool {
    CALLER.with(|caller| caller.get().is_some()) && is_stuck(&Backtrace::force_capture().to_string())
}

/// Rapier says nowhere that the solver runs, so the names on the stack have to tell. The solver may have found so little
/// to do that one thread did it all. Then the panic would come back, but nothing shows it.
fn is_stuck(stack: &str) -> bool {
    // A thread that waits for others in Rayon does other work meanwhile. What it waits in stands below that work.
    let work = stack.split("::wait_until").next().unwrap_or_default();
    // Every thread of a team stands in Rayon. If that has no name here, the program has lost its names: it was stripped,
    // or on Windows its `.pdb` is not beside it. It is better to end after any panic then than to hang after some.
    work.contains("staged_island_solver") || !stack.contains("rayon_core")
}

static TEAM: OnceLock<Team> = OnceLock::new();
fn team() -> &'static Team {
    TEAM.get_or_init(|| Team::new(cores::team()))
}

/// Run `work` on the threads of the program for large steps, or [`alone`] when somebody else has them. Whatever it
/// does with Rayon is shared out between them. They start with the first call: two thirds as many as there are
/// fast cores, at most 8 and at most `RAYON_NUM_THREADS`. A panic comes back to the caller, and the next call gets the
/// threads again. Only one in Rapier's solver does not, see [`never_returns`].
///
/// If other programs keep every core busy, the work can take much longer than on one thread. Rayon and Rapier give
/// their core away while they wait, and get it back some milliseconds later.
pub fn together<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if BY_ONE.get() { alone(work) } else { team().together(work) }
}

/// Until `work` ends, what this thread gives to [`together`] is done [`alone`]. Then all of it can be counted on this
/// thread. How often the threads of a team look for work or wait for each other is different each time.
pub fn by_one<R>(work: impl FnOnce() -> R) -> R {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            BY_ONE.set(self.0);
        }
    }
    let _before = Before(BY_ONE.replace(true));
    work()
}

/// Let each thread behind [`together`] say something, for example who it is. They start if they have not yet. These
/// threads never end. Empty if there are none, or if this is a worker of Rayon itself.
pub fn each_of_team<R: Send>(say: impl Fn() -> R + Sync) -> Vec<R> {
    let team = team();
    let Some(pool) = team.pool.as_ref().filter(|_| current_thread_index().is_none()) else { return Vec::new() };
    let _only = team.taken.lock().unwrap_or_else(PoisonError::into_inner);
    pool.broadcast(|_| say())
}

/// The threads behind [`together`]. A program needs no other team. A test makes some to compare sizes.
pub struct Team {
    /// `None` works alone: it was asked for one thread, or the threads could not start.
    pool: Option<ThreadPool>,
    taken: Mutex<()>,
    caller: Arc<Caller>,
}

impl Team {
    pub fn new(threads: usize) -> Self {
        let caller = Arc::<Caller>::default();
        let mark = caller.clone();
        let pool = (threads > 1).then(|| {
            ThreadPoolBuilder::new()
                .num_threads(threads)
                .stack_size(STACK)
                .thread_name(|index| format!("team {index}"))
                .start_handler(move |_| CALLER.with(|caller| drop(caller.set(mark.clone()))))
                // Otherwise a panic in what the work has spawned ends the program. The work itself misses the result
                // then and panics on the caller.
                .panic_handler(|_| {})
                .build()
        });
        Self { pool: pool.and_then(Result::ok), taken: Mutex::new(()), caller }
    }

    pub fn threads(&self) -> usize {
        self.pool.as_ref().map_or(1, ThreadPool::current_num_threads)
    }

    /// See [`together`].
    pub fn together<R: Send>(&self, work: impl FnOnce() -> R + Send) -> R {
        let work = with_tables(work);
        // From a worker of Rayon `install` would take up other work while it waits, perhaps another step.
        let Some(pool) = self.pool.as_ref().filter(|_| current_thread_index().is_none()) else { return alone(work) };
        let _only = match self.taken.try_lock() {
            Ok(only) => only,
            // The last work panicked. There is nothing behind the lock that could be broken.
            Err(TryLockError::Poisoned(only)) => only.into_inner(),
            Err(TryLockError::WouldBlock) => return alone(work),
        };
        self.caller.caught.store(attempting(), Relaxed);
        let slot = slot_here();
        slot.as_ref().inspect(|slot| clear(slot));
        *self.caller.slot.lock().unwrap_or_else(PoisonError::into_inner) = slot;
        pool.install(work)
    }
}

/// The same work, which sees the data tables of this thread wherever it runs.
fn with_tables<R>(work: impl FnOnce() -> R + Send) -> impl FnOnce() -> R + Send {
    #[cfg(feature = "table-scopes")]
    let scope = crate::table::Scope::current();
    move || {
        #[cfg(feature = "table-scopes")]
        let _tables = crate::table::Scope::enter(scope.as_ref());
        work()
    }
}

/// Run `work` on this thread, together with all that it does with Rayon. No other thread takes part and none is
/// started. It costs about a microsecond. A panic comes back to the caller.
pub fn alone<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if current_thread_index().is_some() { apart(work) } else { here(work) }
}

fn here<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    // This thread becomes the only worker of a pool that lives as long as the call.
    let mut seat = None;
    let pool = ThreadPoolBuilder::new().num_threads(1).spawn_handler(|thread| {
        seat = Some(thread);
        Ok(())
    });
    // It starts nothing, so it does not fail. If it ever does, the pool of `map` helps, which others share.
    let (Ok(pool), Some(seat)) = (pool.build(), seat) else { return work() };
    let mut result = None;
    // A panic that leaves a job of Rayon ends the program.
    let job: Box<dyn FnOnce() + Send + '_> = Box::new(|| result = Some(catch_unwind(AssertUnwindSafe(work))));
    // SAFETY: only the lifetime changes. The job borrows from this call and is gone before it returns: `run` ends when
    // the pool was dropped and every job in it has run. Nothing between here and there returns or panics, and a panic
    // inside of `run` ends the program.
    #[allow(unsafe_code)]
    let job = unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + '_>, Box<dyn FnOnce() + Send>>(job) };
    pool.spawn(job);
    drop(pool);
    seat.run();
    result.expect("the pool has run its job").unwrap_or_else(|panic| resume_unwind(panic))
}

/// The same for a worker of Rayon. It cannot join a second pool, so another thread does the work. Meanwhile the worker
/// takes up nothing else, because that could be a step that waits for this one.
fn apart<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let (mut work, caught, slot) = (Some(with_tables(work)), attempting(), slot_here());
    let result = thread::scope(|scope| {
        let helper = thread::Builder::new().name("alone".into()).stack_size(STACK).spawn_scoped(scope, || {
            ATTEMPTS.set(caught.into());
            watch_for(slot);
            here(work.take().expect("it runs once"))
        });
        helper.ok().map(thread::ScopedJoinHandle::join)
    });
    match result {
        Some(result) => result.unwrap_or_else(|panic| resume_unwind(panic)),
        // No thread is left in the whole system. Go on in the pool of this worker.
        None => work.take().expect("nobody took it")(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{attempt, tell, watched, watching};
    use super::*;
    use crate::Fault;
    use rayon::prelude::*;
    use std::sync::mpsc::channel;

    /// The threads that share out some work, and what it adds up to.
    fn busy() -> (Vec<thread::ThreadId>, u64) {
        let ids = rayon::broadcast(|_| thread::current().id());
        (ids, (0..10_000u64).into_par_iter().sum())
    }
    const SUM: u64 = 49_995_000;

    fn message(work: impl FnOnce()) -> String {
        let panic = catch_unwind(AssertUnwindSafe(work)).unwrap_err();
        panic.downcast::<String>().map_or_else(|panic| (*panic.downcast::<&str>().unwrap()).to_owned(), |text| *text)
    }

    #[test]
    fn alone_all_work_stays_on_the_calling_thread_and_is_done_at_the_end() {
        let here = thread::current().id();
        let (tell, told) = channel();
        let words = ["borrowed".to_owned()];
        let result = alone(|| {
            rayon::spawn(move || tell.send(thread::current().id()).unwrap());
            (busy(), words[0].len())
        });
        assert_eq!(result, ((vec![here], SUM), 8));
        assert_eq!(told.try_recv(), Ok(here));
        assert!(current_thread_index().is_none());
    }

    #[test]
    fn one_piece_of_work_has_the_team_and_the_others_work_alone() {
        let team = Team::new(3);
        assert_eq!((team.threads(), Team::new(1).threads(), Team::new(0).threads()), (3, 1, 1));
        let here = thread::current().id();
        let (ids, sum) = team.together(|| {
            // Another caller while the team is busy. This one waits as Rapier does.
            thread::scope(|scope| {
                let other = scope.spawn(|| (thread::current().id(), team.together(busy)));
                let (id, work) = other.join().unwrap();
                assert_eq!(work, (vec![id], SUM));
            });
            busy()
        });
        assert_eq!((ids.len(), ids.contains(&here), sum), (3, false, SUM));
        assert_eq!(Team::new(1).together(busy), (vec![here], SUM));
    }

    #[test]
    fn a_worker_of_rayon_waits_for_a_thread_of_its_own() {
        let team = Team::new(2);
        let done = rayon::broadcast(|_| {
            let here = thread::current().id();
            [alone(busy), team.together(busy)].map(|(ids, sum)| ids.len() == 1 && ids[0] != here && sum == SUM)
        });
        assert!(done.into_iter().flatten().all(|good| good));
        // Also one of the team itself, and one that already works alone.
        assert_eq!(team.together(|| team.together(busy).0.len()), 1);
        assert_eq!(alone(|| alone(busy).1), SUM);
    }

    #[test]
    fn a_panic_comes_back_and_leaves_the_team_free() {
        let team = Team::new(2);
        let words = "in the test".to_owned();
        assert_eq!(message(|| alone(|| panic!("{words} 1"))), "in the test 1");
        assert_eq!(message(|| rayon::scope(|_| alone(|| panic!("{words} 2")))), "in the test 2");
        for _ in 0..3 {
            assert_eq!(message(|| team.together(|| panic!("{words} 3"))), "in the test 3");
            let shared = || (0..100).into_par_iter().for_each(|n| assert!(n != 70, "{words} 4"));
            assert_eq!(message(|| team.together(shared)), "in the test 4");
            // Nobody waits for this one. It must not end the program.
            team.together(|| rayon::spawn(|| panic!("in the test 5")));
            assert_eq!(team.together(busy).0.len(), 2);
        }
    }

    #[test]
    fn all_threads_of_the_team_know_whether_a_panic_is_caught() {
        let team = Team::new(3);
        let ask = || team.together(|| rayon::broadcast(|_| attempting()));
        assert_eq!(ask(), [false; 3]);
        assert_eq!(attempt(ask), Some(vec![true; 3]));
        assert_eq!(rayon::scope(|_| (attempt(|| alone(attempting)), alone(attempting))), (Some(true), false));
        assert_eq!(ask(), [false; 3]);
    }

    #[test]
    fn a_panic_on_another_thread_is_told_to_who_watches() {
        let team = Team::new(3);
        let fail = |words: &str| {
            assert!(watching());
            tell(Fault::new(words.to_owned()));
            panic!("in the test 6")
        };
        // The first one is the cause, whoever comes back with a panic.
        let both = || {
            rayon::join(|| (0..100).into_par_iter().for_each(|n| assert!(n != 70 || fail("one"))), || ());
        };
        let told = |work: &(dyn Fn() + Sync)| watched(work).unwrap_err().map(|fault| fault.cause);
        for _ in 0..3 {
            assert_eq!(told(&|| team.together(both)).as_deref(), Some("one"));
            assert_eq!(told(&|| alone(both)).as_deref(), Some("one"));
            // Here a worker of Rayon watches, and a thread of its own works for it.
            let there = rayon::scope(|_| watched(|| alone(both)).unwrap_err());
            assert_eq!(there.map(|fault| fault.cause).as_deref(), Some("one"));
        }
        // What was caught on the way is forgotten.
        let caught = || {
            assert!(catch_unwind(|| fail("caught")).is_err());
            team.together(|| assert!(catch_unwind(|| rayon::join(|| fail("one"), || ())).is_err()));
            team.together(|| fail("two"));
        };
        assert_eq!(told(&caught).as_deref(), Some("two"));
        assert_eq!(told(&|| panic!("in the test 7")), None);
        assert!(!watching() && team.together(|| rayon::broadcast(|_| !watching())) == [true; 3]);
    }

    /// Stands for the solver of Rapier: these names are on the stack there.
    mod staged_island_solver {
        #[inline(never)]
        pub fn run_worker<R>(work: impl FnOnce() -> R) -> R {
            std::hint::black_box(work())
        }
    }

    #[test]
    fn only_a_panic_in_the_solver_on_a_thread_of_the_team_never_returns() {
        use staged_island_solver::run_worker;
        let team = Team::new(2);
        assert_eq!(team.together(|| (never_returns(), run_worker(never_returns))), (false, true));
        // On each thread that has a part of it.
        assert_eq!(team.together(|| rayon::broadcast(|_| run_worker(never_returns))), [true; 2]);
        // Other threads do all of the solver themselves.
        assert!(!run_worker(never_returns) && !alone(|| run_worker(never_returns)));
        assert!(!Team::new(1).together(|| run_worker(never_returns)));
        assert!(!rayon::scope(|_| alone(|| run_worker(never_returns))));
        // One that waits in the solver for the others may take up something else.
        let waits = || {
            run_worker(|| {
                let (tell, told) = channel();
                rayon::scope(|scope| {
                    for _ in 0..64 {
                        let tell = tell.clone();
                        scope.spawn(move |_| tell.send(never_returns()).unwrap());
                    }
                });
                drop(tell);
                told.into_iter().any(|stuck| stuck)
            })
        };
        assert!(!team.together(waits));
    }

    #[test]
    fn a_stack_without_names_is_taken_for_the_solver() {
        let solver = "0: rapier3d::dynamics::solver::staged_island_solver::worker::run_worker\n1: \
                      rayon_core::registry::WorkerThread::wait_until_cold";
        let other = "0: parry3d::partitioning::bvh::Bvh::refit\n1: rayon_core::registry::WorkerThread::wait_until_cold\n\
                     2: rapier3d::dynamics::solver::staged_island_solver::init::init_and_solve";
        let bare = "0: <unknown>\n1: <unknown>";
        assert_eq!([solver, other, bare].map(is_stuck), [true, false, true]);
    }

    #[test]
    fn the_team_of_the_program_starts_once_and_can_be_left_out() {
        for _ in 0..100 {
            assert_eq!(together(busy).1, SUM);
        }
        let here = thread::current().id();
        assert_eq!(by_one(|| (by_one(|| together(busy)).0, together(busy).0)), (vec![here], vec![here]));
        assert!(catch_unwind(|| by_one(|| panic!("in the test 8"))).is_err() && !BY_ONE.get());
        let all = each_of_team(|| thread::current().id());
        assert!(all.len() == team().threads() || all.is_empty() && team().threads() == 1);
        assert!(!all.contains(&here));
        assert_eq!(rayon::scope(|_| each_of_team(|| ())), []);
    }
}
