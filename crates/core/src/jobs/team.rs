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
use super::{ATTEMPTS, STACK, attempting, cores};
use rayon::{ThreadPool, ThreadPoolBuilder, current_thread_index};
use std::{
    cell::OnceCell,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc, Mutex, OnceLock, TryLockError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
};

thread_local! {
    /// On a thread of a team: whether a panic of the present work ends in an [`attempt`](super::attempt).
    static CAUGHT: OnceCell<Arc<AtomicBool>> = const { OnceCell::new() };
}
/// See [`attempting`].
pub(super) fn caught() -> bool {
    CAUGHT.with(|caught| caught.get().is_some_and(|caught| caught.load(Relaxed)))
}

/// Run `work` on the threads of the program for large steps, or [`alone`] when somebody else has them. Whatever it
/// does with Rayon is shared out between them. They start with the first call: as many as there are fast cores, at
/// most 8 and at most `RAYON_NUM_THREADS`. A panic comes back to the caller, and the next call gets the threads again.
pub fn together<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    static TEAM: OnceLock<Team> = OnceLock::new();
    TEAM.get_or_init(|| Team::new(cores::team())).together(work)
}

/// The threads behind [`together`]. A program needs no other team. A test makes some to compare sizes.
pub struct Team {
    /// `None` works alone: it was asked for one thread, or the threads could not start.
    pool: Option<ThreadPool>,
    taken: Mutex<()>,
    caught: Arc<AtomicBool>,
}

impl Team {
    pub fn new(threads: usize) -> Self {
        let caught = Arc::<AtomicBool>::default();
        let mark = caught.clone();
        let pool = (threads > 1).then(|| {
            ThreadPoolBuilder::new()
                .num_threads(threads)
                .stack_size(STACK)
                .thread_name(|index| format!("team {index}"))
                .start_handler(move |_| CAUGHT.with(|caught| drop(caught.set(mark.clone()))))
                // Otherwise a panic in what the work has spawned ends the program. The work itself misses the result
                // then and panics on the caller.
                .panic_handler(|_| {})
                .build()
        });
        Self { pool: pool.and_then(Result::ok), taken: Mutex::new(()), caught }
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
        self.caught.store(attempting(), Relaxed);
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
    let (mut work, caught) = (Some(with_tables(work)), attempting());
    let result = thread::scope(|scope| {
        let helper = thread::Builder::new().name("alone".into()).stack_size(STACK).spawn_scoped(scope, || {
            ATTEMPTS.set(caught.into());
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
    use super::super::attempt;
    use super::*;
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
    fn the_team_of_the_program_starts_once_and_works_again_and_again() {
        for _ in 0..100 {
            assert_eq!(together(busy).1, SUM);
        }
    }
}
