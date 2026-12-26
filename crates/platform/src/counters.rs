//! What a piece of work costs, as numbers that do not depend on what else the computer does: instructions and
//! allocations of a thread. Times of the processor stand beside them.
//!
//! Only a Mac tells a program of its instructions without the rights of an administrator. Elsewhere [`instructions`] is
//! `None`, and nothing stands in for them: cycles, which Windows counts, change with the load.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write;
use std::time::Duration;

/// How many instructions this thread has run since it began.
pub fn instructions() -> Option<u64> {
    system::instructions()
}
/// How many instructions all threads of this program have run, those that have ended too.
pub fn all_instructions() -> Option<u64> {
    system::all_instructions()
}
/// How long all threads of this program have run, those that have ended too.
pub fn processor_time() -> Option<Duration> {
    system::processor_time()
}

/// For tests of all that needs these counters: whether to go on, now that they were `found` or not. A virtual machine and
/// a Mac with another processor may have none, and that is said on the error output. On a real Mac with Apple silicon
/// they are there, so it panics.
pub fn can_test(found: bool) -> bool {
    if !found {
        assert!(!system::must_count(), "this Mac has counters for instructions, but they were not read");
        // Not `eprintln!`, which nobody sees when a test passes.
        let _ = writeln!(std::io::stderr(), "NOT TESTED: this computer does not count instructions");
    }
    found
}

/// The allocator of the system, which also counts, see [`allocations`]:
///
/// ```ignore
/// #[global_allocator]
/// static ALLOCATOR: agentengine_platform::Counting = agentengine_platform::Counting;
/// ```
pub struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}
fn count() {
    // A thread that ends still frees and allocates.
    let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
}

/// How often this thread has asked for memory. `None` in a program without [`Counting`].
pub fn allocations() -> Option<u64> {
    // A thread with a name has allocated it, and the first one the arguments of the program.
    match ALLOCATIONS.get() {
        0 => {
            drop(std::hint::black_box(Box::new(0_u8)));
            Some(ALLOCATIONS.get()).filter(|count| *count > 0)
        }
        count => Some(count),
    }
}

// SAFETY: all goes to the allocator of the system as it came. The counter is a number of the thread and never allocates.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(at, layout, size) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use nix::libc;
    use std::sync::OnceLock;
    use std::time::Duration;

    /// `thread_selfcounts` of `sys/resource_private.h`. The system has it, but promises nothing, so it is looked up.
    type Counts = unsafe extern "C" fn(kind: u32, into: *mut [u64; 2], size: usize) -> libc::c_int;

    pub fn instructions() -> Option<u64> {
        static COUNTS: OnceLock<Option<Counts>> = OnceLock::new();
        let counts = (*COUNTS.get_or_init(|| {
            // SAFETY: the name ends with a zero, and what has this name is such a function.
            unsafe {
                let found = libc::dlsym(libc::RTLD_DEFAULT, c"thread_selfcounts".as_ptr());
                (!found.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, Counts>(found))
            }
        }))?;
        // The kind 1 is the instructions and the cycles.
        let mut both = [0; 2];
        // SAFETY: it writes at most as many bytes as it is told, and `both` has them.
        let failed = unsafe { counts(1, &raw mut both, size_of_val(&both)) };
        (failed == 0 && both[0] > 0).then_some(both[0])
    }

    pub fn must_count() -> bool {
        let (mut is_virtual, mut size) = (0_i32, size_of::<i32>());
        let name = c"kern.hv_vmm_present";
        // SAFETY: the name ends with a zero, and it writes at most `size` bytes, which `is_virtual` has.
        unsafe {
            libc::sysctlbyname(name.as_ptr(), (&raw mut is_virtual).cast(), &raw mut size, std::ptr::null_mut(), 0)
        };
        cfg!(target_arch = "aarch64") && is_virtual == 0
    }

    pub fn all_instructions() -> Option<u64> {
        // SAFETY: it is a list of numbers, which may all be zero.
        let mut all: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        // SAFETY: it writes what belongs to the version that it is asked for, and `all` is of this version.
        let failed = unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, (&raw mut all).cast()) };
        (failed == 0 && all.ri_instructions > 0).then_some(all.ri_instructions)
    }

    pub fn processor_time() -> Option<Duration> {
        let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: it writes one timespec.
        let failed = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &raw mut time) };
        (failed == 0).then(|| Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
    }
}
#[cfg(not(target_os = "macos"))]
mod system {
    pub fn instructions() -> Option<u64> {
        None
    }
    pub fn all_instructions() -> Option<u64> {
        None
    }
    pub fn processor_time() -> Option<std::time::Duration> {
        None
    }
    pub fn must_count() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    fn work(rounds: u64) -> u64 {
        (0..rounds).fold(1, |value: u64, i| std::hint::black_box(value.wrapping_mul(13) ^ i))
    }
    fn cost(rounds: u64) -> Option<u64> {
        let before = instructions()?;
        work(rounds);
        Some(instructions()? - before)
    }

    #[test]
    fn the_same_work_has_the_same_count() {
        if !cfg!(target_os = "macos") {
            assert_eq!(
                (instructions(), all_instructions(), processor_time()),
                (None, None, None),
                "nothing is made up"
            );
            return;
        }
        if !can_test(instructions().is_some() && all_instructions().is_some()) {
            return;
        }
        // Other programs interrupt this one, and the least is without them.
        let least = |rounds| (0..20).filter_map(|_| cost(rounds)).min().expect("a Mac counts") as f64;
        let (first, second, more) = (least(1_000_000), least(1_000_000), least(1_010_000));
        assert!((second / first - 1.).abs() < 0.001, "{first} and {second}");
        assert!((more / first - 1.01).abs() < 0.001, "one percent more is seen: {first} and {more}");
        let before = (all_instructions().expect("a Mac counts"), processor_time().expect("a Mac tells it"));
        std::thread::spawn(|| work(3_000_000)).join().expect("it only counts");
        let more = all_instructions().expect("a Mac counts") - before.0;
        assert!(more as f64 > first * 2.9, "that of another thread is in it: {more}");
        assert!(processor_time() > Some(before.1));
    }

    #[test]
    fn allocations_of_this_thread_are_counted() {
        let before = allocations().expect("this program counts");
        let mut list = std::hint::black_box(Vec::<u64>::with_capacity(4));
        list.reserve_exact(100);
        std::thread::spawn(|| drop(std::hint::black_box(vec![1_u8; 100]))).join().expect("it only allocates");
        let own = allocations().expect("this program counts") - before;
        // The two of the list, and those with which a thread is started.
        assert!((2..20).contains(&own), "{own}");
    }
}
