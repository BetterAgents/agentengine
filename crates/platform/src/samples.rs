//! Where threads are while they work, looked up many times a second by another thread of the same program. That needs no
//! rights, which the profilers of the system want. Only on a Mac with an arm64 processor; elsewhere there are no samples.
//!
//! The thread stands still while its frames are read. Whatever it holds then, such as the lock of the allocator, stays
//! locked, so [`mac::look`] neither allocates nor waits for anything, and cannot panic.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use mac::Helper;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// One look at the thread.
#[derive(Clone, Debug)]
pub struct Sample {
    /// What the thread has run since the look before.
    pub instructions: u64,
    /// Where it is.
    pub at: u64,
    /// Where it returns to, if the function where it is has no frame of its own. If it has one, this lies in that
    /// function, or is the first of `frames`.
    pub link: u64,
    /// Where each function returns to, from the inside to the outside.
    pub frames: Vec<u64>,
}

#[derive(Debug, Default)]
pub struct Samples {
    /// Only those at which it had run since the one before.
    pub all: Vec<Sample>,
    /// The same of each [`Helper`]. Also those where it only looks for work.
    pub helpers: Vec<Sample>,
    /// All looks, and those at which it waited: for a lock, a thread, the graphics card, time.
    pub looks: usize,
    pub waited: usize,
    /// They ended before the work did, so they say nothing about the rest of it.
    pub early: bool,
    /// By its own clocks and counters, for all of the work that counts: how long that took, how long it ran, and how many
    /// instructions. Where it did not run and did not wait either, others had the processor.
    pub own: Own,
    /// The program and where it lies in the memory. While developing, the engine and the library of Rust can be files
    /// beside it, which follow.
    pub files: Vec<(PathBuf, u64)>,
}

/// Where a function is from.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// One of [`Samples::files`].
    File(usize),
    /// The system, with the name of the function.
    System(String),
}
impl Samples {
    /// There are no more than these, so that a long look does not fill the memory.
    pub const MOST: usize = 50_000;
    pub fn origin(&self, address: u64) -> Origin {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return mac::origin(&self.files, address);
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        {
            let _ = address;
            Origin::File(0)
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Own {
    pub time: Duration,
    pub ran: Duration,
    pub instructions: u64,
}
/// When a part of the work has begun, how long the thread had run by then, and how many instructions.
type Begun = (Instant, Duration, u64);
/// What this thread has done since it began.
fn now() -> (Duration, u64) {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let ran = mac::ran();
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let ran = Duration::ZERO;
    (ran, crate::instructions().unwrap_or_default())
}

/// Another thread that takes over some of the work, see [`sample`].
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub enum Helper {}
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
impl Helper {
    /// This thread. `None` where it cannot be looked at.
    pub fn here() -> Option<Self> {
        None
    }
}

/// Says which part of the work counts.
#[derive(Default)]
pub struct Switch {
    /// How often it was turned: with an odd number the work counts. So the short time between two parts is noticed too.
    turned: AtomicUsize,
    /// What the thread had run when the part began.
    before: AtomicU64,
    end: AtomicBool,
    /// What was done, and where the part that goes on has begun. Whoever looks never touches this lock.
    own: Mutex<(Own, Option<Begun>)>,
}
impl Switch {
    /// Only the thread that works calls this.
    pub fn set(&self, on: bool) {
        if (self.turned.load(Ordering::Acquire) % 2 == 1) == on {
            return;
        }
        let mut own = self.own.lock().unwrap_or_else(PoisonError::into_inner);
        let (ran, instructions) = now();
        self.before.store(instructions, Ordering::Release);
        self.turned.fetch_add(1, Ordering::AcqRel);
        match own.1.take() {
            None => own.1 = Some((Instant::now(), ran, instructions)),
            Some((began, before, count)) => {
                own.0.time += began.elapsed();
                own.0.ran += ran.saturating_sub(before);
                own.0.instructions += instructions.saturating_sub(count);
            }
        }
    }
}

/// Less than this was not the work, but the way into a wait and out of it.
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
const FEW: u64 = 20_000;
/// Shares what the thread has run among the looks at it.
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
#[derive(Default)]
struct Shares {
    /// In which part of the work the last look was, and what the thread had run by then.
    last: Option<(usize, u64)>,
}
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
impl Shares {
    /// What it has run since the look before in this part, or since the part `began`. `None` is so little that it goes to
    /// the next look.
    fn next(&mut self, part: usize, began: u64, now: u64) -> Option<u64> {
        let before = self.last.filter(|(other, _)| *other == part).map_or(began, |(_, before)| before);
        let own = now.saturating_sub(before);
        (own >= FEW).then(|| {
            self.last = Some((part, now));
            own
        })
    }
}

/// The end of the work, by a panic too.
struct End<'a>(&'a Switch);
impl Drop for End<'_> {
    fn drop(&mut self) {
        self.0.end.store(true, Ordering::Release);
    }
}

/// Do `work` on this thread, and look at it where it has turned the switch on, or at one of the `helpers` in turn while
/// it waits. The looks end with the work, and in any case after `most` or with [`Samples::MOST`]. `None` where that is not possible.
pub fn sample<T>(most: Duration, helpers: &[Helper], work: impl FnOnce(&Switch) -> T) -> (T, Option<Samples>) {
    let switch = Switch::default();
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let thread = mac::Thread::here();
        std::thread::scope(|scope| {
            let watcher = std::thread::Builder::new().name("samples".into());
            let watcher = watcher.spawn_scoped(scope, || mac::watch(thread?, helpers, &switch, most));
            let end = End(&switch);
            let done = work(&switch);
            switch.set(false);
            drop(end);
            let samples = watcher.ok().and_then(|watcher| watcher.join().ok()).flatten();
            let own = switch.own.lock().unwrap_or_else(PoisonError::into_inner).0;
            (done, samples.map(|samples| Samples { own, ..samples }))
        })
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (most, helpers);
        let _end = End(&switch);
        (work(&switch), None)
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac {
    use super::*;
    use nix::libc;
    use std::ffi::{CStr, c_char, c_void};
    use std::path::Path;
    use std::sync::Arc;

    const PAUSE: Duration = Duration::from_micros(200);
    const DEPTH: usize = 128;
    /// Return addresses can carry a signature above these bits.
    const ADDRESS: u64 = 0x7fff_ffff_ffff;

    /// `arm_thread_state64_t`.
    #[repr(C)]
    #[derive(Default)]
    struct Registers {
        x: [u64; 29],
        fp: u64,
        lr: u64,
        sp: u64,
        pc: u64,
        flags: [u32; 2],
    }
    const ARM_THREAD_STATE64: i32 = 6;

    /// `struct proc_threadcounts` of `sys/proc_info_private.h`: one entry for each kind of core.
    #[repr(C)]
    #[derive(Default)]
    struct Counts {
        kinds: u16,
        reserved: [u16; 3],
        /// Instructions, cycles, time of the program and of the system, energy.
        each: [[u64; 5]; 4],
    }
    const PROC_PIDTHREADCOUNTS: i32 = 34;

    #[repr(C)]
    struct Header {
        magic: u32,
        cpu: [i32; 2],
        kind: u32,
    }
    const MH_EXECUTE: u32 = 2;

    unsafe extern "C" {
        fn thread_suspend(thread: u32) -> i32;
        fn thread_resume(thread: u32) -> i32;
        fn thread_get_state(thread: u32, kind: i32, into: *mut Registers, words: *mut u32) -> i32;
        fn _dyld_image_count() -> u32;
        fn _dyld_get_image_header(index: u32) -> *const Header;
        fn _dyld_get_image_name(index: u32) -> *const c_char;
    }

    /// How long this thread has run.
    pub fn ran() -> Duration {
        let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: it writes one timespec.
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }

    /// The thread that is looked at.
    #[derive(Clone, Copy)]
    pub struct Thread {
        port: u32,
        id: u64,
        /// The lowest address of its stack, and the first one above it.
        stack: [u64; 2],
    }

    impl Thread {
        pub fn here() -> Option<Self> {
            let mut id = 0;
            // SAFETY: a thread asks about itself, and `id` has the place for the answer.
            unsafe {
                let own = libc::pthread_self();
                if libc::pthread_threadid_np(own, &raw mut id) != 0 {
                    return None;
                }
                let top = libc::pthread_get_stackaddr_np(own) as u64;
                let low = top.checked_sub(libc::pthread_get_stacksize_np(own) as u64)?;
                Some(Self { port: libc::pthread_mach_thread_np(own), id, stack: [low, top] })
            }
        }
        /// While it runs this is the number of when it last left its processor, which can be long ago. So stop it first.
        fn instructions(self) -> Option<u64> {
            let mut counts = Counts::default();
            let size = size_of::<Counts>() as i32;
            // SAFETY: the system writes at most `size` bytes, and `counts` has them.
            let written = unsafe {
                let into = (&raw mut counts).cast::<c_void>();
                libc::proc_pidinfo(std::process::id() as i32, PROC_PIDTHREADCOUNTS, self.id, into, size)
            };
            let each = counts.each.get(..counts.kinds.into())?;
            Some(each.iter().map(|kind| kind[0]).sum()).filter(|sum| written > 0 && *sum > 0)
        }
        /// Whether it waits for something. If not, it runs, or would if it got a processor.
        fn waits(self) -> bool {
            // SAFETY: it is a list of numbers, which may all be zero.
            let mut info: libc::thread_basic_info = unsafe { std::mem::zeroed() };
            let mut words = libc::THREAD_BASIC_INFO_COUNT;
            // SAFETY: it writes at most so many words, and `info` has them.
            let failed = unsafe {
                libc::thread_info(self.port, libc::THREAD_BASIC_INFO as u32, (&raw mut info).cast(), &raw mut words)
            };
            failed == 0 && info.run_state != libc::TH_STATE_RUNNING
        }
        fn registers(self) -> Option<Registers> {
            let mut all = Registers::default();
            let mut words = (size_of::<Registers>() / 4) as u32;
            // SAFETY: it writes at most so many words, and `all` has them.
            let failed = unsafe { thread_get_state(self.port, ARM_THREAD_STATE64, &raw mut all, &raw mut words) };
            (failed == 0).then_some(all)
        }
    }

    /// Another thread that takes over some of the work, see [`sample`](super::sample).
    pub struct Helper {
        thread: Thread,
        /// Nobody looks at a thread that has ended, and none ends while somebody holds this.
        lives: Arc<Mutex<bool>>,
    }
    impl Helper {
        /// This thread. `None` where it cannot be looked at.
        pub fn here() -> Option<Self> {
            struct Life(Arc<Mutex<bool>>);
            impl Drop for Life {
                fn drop(&mut self) {
                    *self.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
                }
            }
            thread_local!(static LIFE: Life = Life(Arc::new(Mutex::new(true))));
            Some(Self { thread: Thread::here()?, lives: LIFE.with(|life| life.0.clone()) })
        }
        fn living<T>(&self, look: impl FnOnce(Thread) -> Option<T>) -> Option<T> {
            let lives = self.lives.lock().unwrap_or_else(PoisonError::into_inner);
            lives.then(|| look(self.thread)).flatten()
        }
    }

    /// Goes on when this is dropped.
    struct Stopped(u32);
    impl Stopped {
        fn new(thread: Thread) -> Option<Self> {
            // SAFETY: the thread lives: it waits for the one that calls this before it ends, or see `Helper::living`.
            (unsafe { thread_suspend(thread.port) } == 0).then_some(Self(thread.port))
        }
    }
    impl Drop for Stopped {
        fn drop(&mut self) {
            // SAFETY: as above, and it was stopped once.
            unsafe { thread_resume(self.0) };
        }
    }

    /// Its instructions so far, where the thread is, where it returns to, and how many `frames` were found. Between the
    /// first and the last line it stands still.
    fn look(thread: Thread, frames: &mut [u64; DEPTH]) -> Option<(u64, u64, u64, usize)> {
        let stopped = Stopped::new(thread)?;
        let instructions = thread.instructions()?;
        let now = thread.registers()?;
        let [low, top] = thread.stack;
        let mut found = 0;
        let mut frame = now.fp & ADDRESS;
        // What lies below the stack pointer is no frame, and may not even be there.
        let mut least = (now.sp & ADDRESS).max(low);
        for slot in frames.iter_mut() {
            if frame < least || frame.saturating_add(16) > top || !frame.is_multiple_of(8) {
                break;
            }
            // SAFETY: both words lie in the used part of its stack, and it cannot change or free it now.
            let [next, back]: [u64; 2] =
                unsafe { std::ptr::read_volatile(std::ptr::with_exposed_provenance(frame as usize)) };
            *slot = back & ADDRESS;
            found += 1;
            // Outwards only, so this ends.
            (least, frame) = (frame + 16, next & ADDRESS);
        }
        drop(stopped);
        Some((instructions, now.pc & ADDRESS, now.lr & ADDRESS, found))
    }

    pub fn watch(thread: Thread, helpers: &[Helper], switch: &Switch, most: Duration) -> Option<Samples> {
        // SAFETY: it only says that this thread is urgent, or the samples would lie far apart on a busy computer.
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
        // Once while it runs, so that nothing is prepared for the first time while it stands still.
        thread.registers()?;
        thread.instructions()?;
        let mut samples = Samples { files: files()?, ..Samples::default() };
        let mut frames = [0; DEPTH];
        let mut shares = Shares::default();
        let mut others: Vec<_> = helpers.iter().map(|helper| (helper, Shares::default())).collect();
        let (mut last, mut turn) = (0, 0);
        let began = Instant::now();
        while !switch.end.load(Ordering::Acquire) {
            if began.elapsed() >= most || samples.all.len().max(samples.helpers.len()) >= Samples::MOST {
                samples.early = true;
                break;
            }
            std::thread::sleep(PAUSE);
            let part = switch.turned.load(Ordering::Acquire);
            if part.is_multiple_of(2) {
                continue;
            }
            if part != last {
                // The thread that works tells what it had run when the part began. The others are asked now.
                for (helper, shares) in &mut others {
                    shares.last = helper.living(Thread::instructions).map(|now| (part, now));
                }
                last = part;
            }
            samples.looks += 1;
            // It stands somewhere for long that has cost nothing. What it ran before that goes to the next look.
            if thread.waits() {
                samples.waited += 1;
                // Otherwise the helpers have nothing of this thread to do, but perhaps of another one. Only one of them:
                // while it stands still, the others may wait for it.
                turn = (turn + 1) % others.len().max(1);
                if let Some((helper, shares)) = others.get_mut(turn)
                    && let Some((now, at, link, count)) =
                        helper.living(|helper| if helper.waits() { None } else { look(helper, &mut frames) })
                    && switch.turned.load(Ordering::Acquire) == part
                    && let Some(instructions) = shares.next(part, now, now)
                {
                    samples.helpers.push(Sample { instructions, at, link, frames: frames[..count].to_vec() });
                }
                continue;
            }
            let Some((now, at, link, count)) = look(thread, &mut frames) else { continue };
            if switch.turned.load(Ordering::Acquire) != part {
                continue;
            }
            if let Some(instructions) = shares.next(part, switch.before.load(Ordering::Acquire), now) {
                samples.all.push(Sample { instructions, at, link, frames: frames[..count].to_vec() });
            }
        }
        Some(samples)
    }

    /// The program, which is not always the first image, and then what Rust has built beside it.
    fn files() -> Option<Vec<(PathBuf, u64)>> {
        let (mut program, mut libraries) = (None, Vec::new());
        // SAFETY: the system answers with null for an image that is not there, and neither the program nor what it was
        // linked with ever goes.
        for i in 0..unsafe { _dyld_image_count() } {
            let (Some(image), name) =
                (unsafe { _dyld_get_image_header(i).as_ref() }, unsafe { _dyld_get_image_name(i) })
            else {
                continue;
            };
            if name.is_null() {
                continue;
            }
            let path = PathBuf::from(unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned());
            let file = (path, (&raw const *image) as u64);
            if image.kind == MH_EXECUTE {
                program = program.or(Some(file));
            } else if is_of_rust(&file.0) {
                libraries.push(file);
            }
        }
        Some(program.into_iter().chain(libraries).collect()).filter(|files: &Vec<_>| !files.is_empty())
    }

    /// `crates/shared` and the library of Rust that belongs to it.
    pub fn is_of_rust(file: &Path) -> bool {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name == "libagentengine_shared.dylib" || name.starts_with("libstd-")
    }

    pub fn origin(files: &[(PathBuf, u64)], address: u64) -> Origin {
        // SAFETY: all fields may be zero, it only reads the address as a number, and the names stay for as long as the
        // libraries do.
        unsafe {
            let mut found = std::mem::zeroed::<libc::Dl_info>();
            if libc::dladdr(std::ptr::without_provenance(address as usize), &raw mut found) == 0 {
                return Origin::System("nowhere".into());
            }
            if let Some(i) = files.iter().position(|(_, base)| found.dli_fbase as u64 == *base) {
                return Origin::File(i);
            }
            let name = [found.dli_sname, found.dli_fname].into_iter().find(|name| !name.is_null());
            Origin::System(name.map_or("nowhere".into(), |name| CStr::from_ptr(name).to_string_lossy().into_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[inline(never)]
    fn busy(end: &AtomicBool) -> u64 {
        let mut value = 1_u64;
        while !end.load(Ordering::Relaxed) {
            // The lock of the allocator is what a careless sampler would wait for.
            let list = std::hint::black_box((0..50).map(|i| value ^ i).collect::<Vec<_>>());
            value = list.iter().fold(value, |all, one| all.wrapping_mul(13) ^ one);
        }
        value
    }
    fn timer(end: &AtomicBool, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
        end.store(true, Ordering::Relaxed);
    }

    #[test]
    fn frames_lead_from_the_work_to_whoever_wants_it() {
        let end = AtomicBool::new(false);
        let (_, samples) = std::thread::scope(|scope| {
            scope.spawn(|| timer(&end, 300));
            sample(Duration::from_secs(10), &[], |switch| {
                switch.set(true);
                busy(&end)
            })
        });
        if !crate::can_test(samples.is_some()) {
            return;
        }
        let samples = samples.unwrap_or_default();
        assert!(samples.all.len() > 5 && !samples.early, "{} samples in 300 ms", samples.all.len());
        // Within the function, or in something that it calls. What has no frame of its own knows it only by the link.
        let begin = busy as *const () as u64;
        let within = |at: &u64| (begin..begin + 4096).contains(at);
        let found = samples.all.iter().filter(|one| [one.at, one.link].iter().chain(&one.frames).any(within));
        let found = found.count();
        assert!(found * 10 > samples.all.len() * 8, "{found} of {}", samples.all.len());
        assert_eq!(samples.origin(begin), Origin::File(0));
        assert!(samples.all.iter().all(|one| one.instructions > 0 && one.frames.len() > 3));
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn the_engine_in_a_library_is_no_part_of_the_system() {
        let is = |file: &str| mac::is_of_rust(std::path::Path::new(file));
        assert!(is("/a/ship/.x/bin/library/1-2/libagentengine_shared.dylib") && is("/a/libstd-3bb7ccccee13ac74.dylib"));
        assert!(!is("/usr/lib/libSystem.B.dylib") && !is("/a/libsteam_api.dylib") && !is("/usr/lib/libstdc++.6.dylib"));
    }

    #[test]
    fn helpers_are_seen_while_they_work_and_live() {
        let end = AtomicBool::new(false);
        let (send, come) = std::sync::mpsc::channel();
        // One ends before it is looked at, one sleeps, one works.
        let (_, samples) = std::thread::scope(|scope| {
            for i in 0..3 {
                let (send, end) = (send.clone(), &end);
                let helper = std::thread::Builder::new().spawn_scoped(scope, move || {
                    send.send(Helper::here()).unwrap();
                    match i {
                        0 => {}
                        1 => timer(end, 300),
                        _ => drop(busy(end)),
                    }
                });
                if i == 0 {
                    helper.unwrap().join().unwrap();
                }
            }
            let helpers: Vec<_> = come.iter().take(3).flatten().collect();
            sample(Duration::from_secs(10), &helpers, |switch| {
                switch.set(true);
                while !end.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        });
        if !crate::can_test(samples.is_some()) {
            return;
        }
        let samples = samples.unwrap_or_default();
        let begin = busy as *const () as u64;
        let within =
            |one: &&Sample| [one.at, one.link].iter().chain(&one.frames).any(|at| (begin..begin + 4096).contains(at));
        let (all, found) = (samples.helpers.len(), samples.helpers.iter().filter(within).count());
        assert!(all > 5 && found * 10 > all * 8, "{found} of {all}");
        assert!(samples.helpers.iter().all(|one| one.instructions > 0));
    }

    #[test]
    fn it_tells_who_waits_who_runs_and_who_gets_no_processor() {
        let of = |work: &dyn Fn(&Switch)| {
            let (_, samples) = sample(Duration::from_secs(10), &[], |switch| {
                switch.set(true);
                work(switch);
            });
            samples
        };
        let Some(slept) = of(&|_| std::thread::sleep(Duration::from_millis(200))) else {
            crate::can_test(false);
            return;
        };
        // How many looks there are, and how many of them come while it waits for a processor after its sleep, depends on
        // what else runs. So only what always holds is asked for here.
        assert!(slept.waited > 0 && slept.waited <= slept.looks, "{} of {}", slept.waited, slept.looks);
        assert!(slept.own.time.as_millis() >= 200 && slept.own.ran < slept.own.time / 2, "{:?}", slept.own);
        // It begins and ends many times, and always wants to run, however many others do.
        let end = AtomicBool::new(false);
        let busy = std::thread::scope(|scope| {
            scope.spawn(|| timer(&end, 400));
            (0..32).for_each(|_| drop(scope.spawn(|| busy(&end))));
            of(&|switch| {
                while !end.load(Ordering::Relaxed) {
                    switch.set(false);
                    std::hint::black_box((0..10_000).fold(1_u64, |all, i| std::hint::black_box(all ^ i)));
                    switch.set(true);
                    let began = Instant::now();
                    while began.elapsed() < Duration::from_millis(3) {
                        std::hint::black_box((0..10_000).fold(1_u64, |all, i| std::hint::black_box(all ^ i)));
                    }
                }
            })
            .expect("it had them just now")
        });
        assert!(busy.waited < busy.looks, "{} of {} looks", busy.waited, busy.looks);
        assert!(busy.own.ran <= busy.own.time && busy.own.instructions > 1_000_000, "{:?}", busy.own);
        let seen: u64 = busy.all.iter().map(|one| one.instructions).sum();
        assert!(0 < seen && seen <= busy.own.instructions, "{seen} of {:?}", busy.own);
    }

    #[test]
    fn each_look_has_what_was_run_since_the_one_before() {
        let mut shares = Shares::default();
        // The first part begins at 100 thousand. What is too little for one look goes to the next.
        let first = [150_000, 160_000, 165_000, 200_000].map(|now| shares.next(1, 100_000, now));
        assert_eq!(first, [Some(50_000), None, None, Some(50_000)]);
        // What was run between two parts belongs to nobody.
        let second = [1_010_000, 1_030_000, 1_060_000].map(|now| shares.next(3, 1_000_000, now));
        assert_eq!(second, [None, Some(30_000), Some(30_000)]);
        // A count that has not gone on is no work, and none that has gone back.
        assert_eq!([1_060_000, 900_000].map(|now| shares.next(3, 1_000_000, now)), [None, None]);
    }

    #[test]
    fn it_ends_by_itself_and_after_a_panic() {
        let switch_off = sample(Duration::from_secs(10), &[], |_| 7);
        assert_eq!(switch_off.0, 7);
        assert!(switch_off.1.is_none_or(|samples| samples.all.is_empty()));
        // The looks are over long before the work is.
        let end = AtomicBool::new(false);
        let (_, samples) = std::thread::scope(|scope| {
            scope.spawn(|| timer(&end, 200));
            sample(Duration::from_millis(20), &[], |switch| {
                switch.set(true);
                busy(&end)
            })
        });
        assert!(samples.is_none_or(|samples| samples.early && samples.all.len() < 150));
        let failed = std::panic::catch_unwind(|| {
            sample(Duration::from_secs(60), &[], |switch| {
                switch.set(true);
                panic!("in the test");
            })
        });
        assert!(failed.is_err(), "and it has not waited for a minute");
    }
}
