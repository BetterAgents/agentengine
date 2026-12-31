//! Parallel work whose result never depends on which thread finished first.
use crate::Tick;
#[cfg(feature = "table-scopes")]
use crate::table::Scope;
use rayon::prelude::*;
use std::{
    cell::Cell,
    collections::{BTreeMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

mod cores;
mod team;
mod watch;
pub use team::{Chooser, Team, alone, choosing, each_of_team, never_returns, together};
pub use watch::{tell, watched, watching};

/// How many threads share what this one gives to [`map`]: one within [`alone`]. No result may depend on it.
pub fn threads() -> usize {
    rayon::current_num_threads()
}

/// Run `work` for each item on the pool. Results come back in item order.
pub fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    // Also a panic on another thread is told to who watches this one.
    let slot = watch::begin();
    let here = || watch::Here::enter(slot.clone());
    #[cfg(feature = "table-scopes")]
    {
        // Enter once per partition, including for work stolen by a nested job.
        let scope = Scope::current();
        items.par_iter().map_init(|| (here(), Scope::enter(scope.as_ref())), |_, item| work(item)).collect()
    }
    #[cfg(not(feature = "table-scopes"))]
    items.par_iter().map_init(here, |_, item| work(item)).collect()
}

thread_local! {
    static ATTEMPTS: Cell<u32> = const { Cell::new(0) };
}
/// Run `work`, or return `None` if it panics. The program goes on.
pub fn attempt<T>(work: impl FnOnce() -> T) -> Option<T> {
    ATTEMPTS.set(ATTEMPTS.get() + 1);
    let result = catch_unwind(AssertUnwindSafe(work));
    ATTEMPTS.set(ATTEMPTS.get() - 1);
    result.ok()
}
/// Whether a panic on this thread ends in [`attempt`], also when the thread belongs to a [`Team`] that works for
/// another one. A panic hook can ask.
pub fn attempting() -> bool {
    ATTEMPTS.get() > 0 || team::caught()
}

/// A job started on one tick and collected on a fixed later tick, so the
/// simulation sees the result at the same moment on a fast and a slow computer.
/// What every thread of the game gets, the first one included. A Mac gives the first thread
/// this much, Windows only 1 MB and the standard library 2 MB, and a stage or a journey moved
/// a few times by value needs more in a build that is not optimised.
pub const STACK: usize = 8 << 20;

/// Gives the threads of the pool as much [`STACK`]. Call it before the first job.
pub fn prepare() {
    // Somebody was faster, for example a test: then the pool stays as it is.
    let _ = rayon::ThreadPoolBuilder::new().stack_size(STACK).build_global();
}

type Task = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    deadlines: BTreeMap<Tick, VecDeque<Task>>,
    running: bool,
}

/// Leave the frame pool available even when a teleport requests a whole new
/// neighbourhood. The loading workers share one cell's parallel work.
struct Loading {
    pool: rayon::ThreadPool,
    waiting: Arc<Mutex<Queue>>,
}

impl Loading {
    fn new(threads: usize) -> Option<Self> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(STACK)
            // The pool only runs caught work. A stolen part of a nested map
            // unwinds to the same attempt as the part on the calling thread.
            .start_handler(|_| ATTEMPTS.set(1))
            .build()
            .ok()?;
        Some(Self { pool, waiting: Arc::default() })
    }

    fn submit(&self, due: Tick, task: Task) {
        // While joining a stolen tile, Rayon can run any other task on
        // this stack. Expose only the current cell's work to the pool.
        // A later cell on the stack could delay this one past its deadline.
        {
            let mut queue = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            queue.deadlines.entry(due).or_default().push_back(task);
            if queue.running {
                return;
            }
            queue.running = true;
        }
        let waiting = self.waiting.clone();
        self.pool.spawn(move || {
            loop {
                let next = {
                    let mut queue = waiting.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some(mut first) = queue.deadlines.first_entry() else {
                        // Hand off to the next submitter under the same lock.
                        queue.running = false;
                        return;
                    };
                    let next = first.get_mut().pop_front().expect("a nonempty deadline");
                    if first.get().is_empty() {
                        first.remove_entry();
                    }
                    next
                };
                next();
            }
        });
    }
}

pub struct Pending<T> {
    receiver: std::sync::mpsc::Receiver<T>,
}

impl<T: Send + 'static> Pending<T> {
    fn channel(work: impl FnOnce() -> T + Send + 'static) -> (Self, impl FnOnce() + Send + 'static) {
        let (sender, receiver) = std::sync::mpsc::channel();
        #[cfg(feature = "table-scopes")]
        let scope = Scope::current();
        // A panic that leaves the closure would end the whole program.
        let job = move || {
            #[cfg(feature = "table-scopes")]
            let _tables = Scope::enter(scope.as_ref());
            drop(attempt(move || sender.send(work())));
        };
        (Self { receiver }, job)
    }
    pub fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (pending, job) = Self::channel(work);
        rayon::spawn(job);
        pending
    }
    /// Share a small pool for loading, earliest due tick first. The caller
    /// still collects at the promised tick. Use a weak input for work that
    /// can be cancelled. Never wait here on another job of this pool.
    pub fn loading(due: Tick, work: impl FnOnce() -> T + Send + 'static) -> Self {
        static POOL: OnceLock<Option<Loading>> = OnceLock::new();
        let pool = POOL.get_or_init(|| {
            let threads = std::env::var("RAYON_NUM_THREADS")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|&n| n > 0)
                .unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| (n.get() / 4).max(2)));
            Loading::new(threads)
        });
        let Some(pool) = pool else { return Self::spawn(work) };
        let (pending, job) = Self::channel(work);
        pool.submit(due, Box::new(job));
        pending
    }
    /// The same on a thread of its own, for work that waits for a disk or holds a lock. On
    /// the pool such a job could take up another one that waits for the same lock.
    pub fn apart(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (pending, job) = Self::channel(work);
        // Without a thread the sender is dropped, and the owner sees a job without a result.
        let _ = std::thread::Builder::new().stack_size(STACK).spawn(job);
        pending
    }
    /// Long shader builds and distant cooks must not occupy workers needed by a frame or a loading deadline.
    pub fn isolated(work: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::apart(move || {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                // This private pool only runs the caught job, including its stolen subtasks.
                .start_handler(|_| ATTEMPTS.set(1))
                .stack_size(STACK)
                .build()
                .expect("Cannot start background workers");
            #[cfg(feature = "table-scopes")]
            let scope = Scope::current();
            pool.install(move || {
                #[cfg(feature = "table-scopes")]
                let _tables = Scope::enter(scope.as_ref());
                work()
            })
        })
    }
    /// Poll a presentation job without waiting. A ready value is consumed.
    /// Simulation code must use collect at a predetermined tick instead.
    pub fn try_collect(&self) -> Result<T, std::sync::mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
    /// The result, waiting for it if necessary. `None` if the job panicked.
    pub fn collect(self) -> Option<T> {
        self.receiver.recv().ok()
    }
}

#[cfg(all(test, feature = "table-scopes"))]
#[test]
fn jobs_keep_the_callers_tables_through_nested_maps_and_restore_even_after_a_panic() {
    use crate::table::Table;
    static COUNT: Table<u32> = Table::new("count.json", "1");
    let make = |n| Scope::build(&[(&COUNT, n)]).unwrap();
    let nested = || {
        assert_eq!(*COUNT.get(), 3);
        map(&[(); 64], |_| {
            assert_eq!(*COUNT.get(), 3);
            let other = Scope::build(&[(&COUNT, "7")]).unwrap();
            let _selected = Scope::enter(Some(&other));
            assert_eq!(map(&[(); 8], |_| *COUNT.get()), [7; 8]);
            let _plain = Scope::enter(None);
            assert_eq!(map(&[(); 8], |_| *COUNT.get()), [1; 8]);
        });
        *COUNT.get()
    };
    let jobs = {
        let _selected = Scope::enter(Some(&make("3")));
        [Pending::spawn(nested), Pending::apart(nested), Pending::loading(Tick(1), nested), Pending::isolated(nested)]
    };
    let _selected = Scope::enter(Some(&make("9")));
    for job in jobs {
        assert_eq!(job.collect(), Some(3));
    }
    assert_eq!(Pending::loading(Tick(2), || -> u32 { panic!("stop") }).collect(), None);
    assert_eq!(*COUNT.get(), 9);
    let _plain = Scope::enter(None);
    assert_eq!(Pending::loading(Tick(3), || *COUNT.get()).collect(), Some(1));
}

#[test]
fn loading_keeps_nested_work_and_panics_off_the_frame_pool() {
    let frame = rayon::broadcast(|_| std::thread::current().id());
    let workers = Pending::loading(Tick(1), || {
        assert!(attempting());
        let ids = rayon::broadcast(|_| {
            assert!(attempting());
            std::thread::current().id()
        });
        for id in map(&[(); 128], |_| std::thread::current().id()) {
            assert!(ids.contains(&id));
        }
        ids
    })
    .collect()
    .unwrap();
    assert!(workers.iter().all(|id| !frame.contains(id)));
    assert_eq!(Pending::loading(Tick(2), || map(&[1, 2], |_| panic!("nested loading job"))).collect(), None);
    assert_eq!(Pending::loading(Tick(3), || 7).collect(), Some(7));
    assert!(!attempting());
}

#[test]
fn joining_tiles_cannot_start_a_later_cell_on_the_same_stack() {
    let pool = Loading::new(1).unwrap();
    let (started, ready) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    let (mark, order) = std::sync::mpsc::channel();
    let later = mark.clone();
    pool.submit(
        Tick(1),
        Box::new(move || {
            started.send(()).unwrap();
            wait.recv().unwrap();
            rayon::join(
                || mark.send("left").unwrap(),
                || {
                    mark.send("right").unwrap();
                    // Ask for work just as a worker waiting for a stolen tile can.
                    rayon::yield_now();
                },
            );
            mark.send("joined").unwrap();
        }),
    );
    ready.recv().unwrap();
    pool.submit(Tick(2), Box::new(move || later.send("later").unwrap()));
    resume.send(()).unwrap();
    assert_eq!(order.into_iter().collect::<Vec<_>>(), ["left", "right", "joined", "later"]);
}

#[test]
fn a_full_loading_queue_starts_the_earliest_deadline_next() {
    let pool = Loading::new(1).unwrap();
    let (started, ready) = std::sync::mpsc::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    pool.submit(
        Tick(1),
        Box::new(move || {
            started.send(()).unwrap();
            wait.recv().unwrap();
        }),
    );
    ready.recv().unwrap();
    let (send, done) = std::sync::mpsc::channel();
    for (due, item) in [(90, 1), (90, 2), (5, 3), (7, 4)] {
        let send = send.clone();
        pool.submit(Tick(due), Box::new(move || send.send(item).unwrap()));
    }
    drop(send);
    resume.send(()).unwrap();
    assert_eq!(done.into_iter().collect::<Vec<_>>(), [3, 4, 1, 2]);
}

#[test]
fn isolated_jobs_keep_nested_maps_off_the_frame_pool() {
    let task = Pending::isolated(|| map(&[0; 4], |_| rayon::current_num_threads()));
    assert_eq!(task.collect(), Some(vec![2; 4]));
    let task = Pending::isolated(|| {
        assert!(attempting());
        rayon::broadcast(|_| attempting())
    });
    assert_eq!(task.collect(), Some(vec![true; 2]));
    assert!(!attempting());
}

#[test]
fn a_panicking_job_has_no_result() {
    for start in [Pending::spawn as fn(fn() -> i32) -> _, Pending::apart] {
        assert_eq!(start(|| panic!("a job of the test")).collect(), None);
        let job = start(|| panic!("another job of the test"));
        let state = loop {
            match job.try_collect() {
                Err(std::sync::mpsc::TryRecvError::Empty) => std::thread::yield_now(),
                state => break state,
            }
        };
        assert_eq!(state, Err(std::sync::mpsc::TryRecvError::Disconnected));
        assert_eq!(start(|| 7).collect(), Some(7));
    }
    assert_eq!(attempt(attempting), Some(true));
    assert!(attempt(|| panic!("in the test")).is_none_or(|()| false) && !attempting());
}

/// `.cargo/config.toml` gives it to every test.
#[test]
fn tests_have_the_stack_of_the_game() {
    let size = std::env::var("RUST_MIN_STACK").expect("set by Cargo").parse::<usize>().expect("bytes");
    assert!(size >= STACK, "tests have {size} bytes of stack and need at least {STACK}");
}
