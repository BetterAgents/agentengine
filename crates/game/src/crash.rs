//! What stays when a game panics: where it was, a recording that leads there, and the state before.
use crate::report::Reports;
use agentengine_core::{Fault, jobs};
use std::io::Write;
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, PoisonError};

/// The hash of a tick that never finished. A recording that ends with it was left by a panic.
pub const UNFINISHED: u64 = u64::from_le_bytes(*b"no end\0\0");

/// Where a panic leaves what helps to repair it, below the folder of the game.
pub const FOLDER: &str = ".x/crash";

/// The file of a place in the code. The compiler of Windows names it with backslashes.
pub fn file(at: &Location<'_>) -> String {
    at.file().replace('\\', "/")
}

/// Where the reports of this program go: for an author a file without its ending.
enum Place {
    Author(PathBuf),
    Player(Reports),
}
static REPORT: Mutex<Option<Place>> = Mutex::new(None);

/// Put the report about a panic that ends the program beside the recordings that others leave.
pub fn report_to(folder: &Path, name: &str) {
    let file = folder.join(format!("{name}-{}", std::process::id()));
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Place::Author(file));
}
/// The same for a player.
pub(crate) fn report_for(reports: Option<Reports>) {
    *REPORT.lock().unwrap_or_else(PoisonError::into_inner) = reports.map(Place::Player);
}
/// A player gets a report about a failure that ends the program, unless there is one. The fault then says where it lies.
pub(crate) fn last(fault: Fault) -> Fault {
    match &*REPORT.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Place::Player(reports)) => reports.leave(fault, &[], None),
        _ => fault,
    }
}

/// Hear of every panic from now on.
pub fn listen() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let ends = jobs::never_returns();
            // The backtrace, for those who ask for one with RUST_BACKTRACE.
            if ends || !jobs::watching() || std::env::var_os("RUST_BACKTRACE").is_some_and(|v| v != "0") {
                usual(info);
            }
            if !ends && !jobs::watching() {
                return;
            }
            let payload = info.payload();
            let text = payload.downcast_ref::<&str>().map(|s| (*s).to_owned());
            let text = text.or_else(|| payload.downcast_ref::<String>().cloned());
            let fault =
                Fault::new(format!("the game panicked: {}", text.unwrap_or_else(|| "without a message".into())));
            let place = info.location().map_or((String::new(), 0), |l| (file(l), l.line()));
            let fault = fault.at(place.0, place.1);
            if ends {
                end(fault);
            }
            jobs::tell(fault);
        }));
    });
}

/// The other threads of the step wait for this one for good, and the thread of the game waits for them. It has the
/// recording, so that is lost.
fn end(fault: Fault) -> ! {
    let told = fault.clone().fix(
        "a panic in the solver of the physics ends the program when several threads share the step, and then there is \
         no recording. `RAYON_NUM_THREADS=1` in the environment gives it: play the same again with that, and the \
         panic leaves the recording in `.x/crash`",
    );
    // The solver can panic on several threads at once. Whoever comes later waits here until the program is gone, or it
    // would end it before the report is written.
    let report = REPORT.lock().unwrap_or_else(PoisonError::into_inner);
    let told = match &*report {
        Some(Place::Player(reports)) => reports.leave(fault, &[], None),
        _ => told,
    };
    // `eprintln!` would tell it to the test that has started this thread, and nobody would read it there.
    let _ = writeln!(std::io::stderr(), "{told}");
    if let Some(Place::Author(file)) = &*report {
        let file = file.with_added_extension("txt");
        let _ = file.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(file, format!("{told}\n"));
    }
    std::process::exit(101)
}

/// Run a part of the game. A panic becomes a fault with its place, also one on a thread that helps with a step of the
/// physics. One in the solver there ends the program, see [`jobs::never_returns`].
pub fn guard<T>(work: impl FnOnce() -> T) -> Result<T, Fault> {
    listen();
    jobs::watched(work).map_err(|told| told.unwrap_or_else(|| Fault::new("the game panicked")))
}

#[test]
fn a_panic_becomes_a_fault_with_its_place() {
    assert_eq!(guard(|| 3).unwrap(), 3);
    let nothing: Vec<u8> = Vec::new();
    let fault = guard(|| nothing[2]).unwrap_err();
    assert!(fault.cause.contains("index is 2") && fault.file.ends_with("crash.rs") && fault.line > 0, "{fault}");
    // The threads for large steps, and the one that helps a worker of Rayon.
    let line = line!() + 1;
    let fail = || -> () { panic!("somewhere {}", 7) };
    let shared = || jobs::choosing(std::rc::Rc::new(true), || jobs::together(1, fail));
    let helped = jobs::map(&[()], |_| guard(|| jobs::alone(fail)).unwrap_err());
    for fault in [guard(shared).unwrap_err(), helped[0].clone()] {
        assert_eq!((&*fault.cause, fault.line), ("the game panicked: somewhere 7", line));
        assert!(fault.file.ends_with("crash.rs"), "{fault}");
    }
}

/// Stands for the solver of Rapier: this name is on the stack there, of a module or of a file.
#[cfg(test)]
#[inline(never)]
fn staged_island_solver() {
    panic!("in the solver");
}

/// Runs the rest of a test in a program of its own, with this name of a test, and gives what became of it.
#[cfg(test)]
fn apart(name: &str, folder: &Path, work: impl FnOnce(&Path)) -> Option<std::process::Output> {
    const CHILD: &str = "AGENTENGINE_CRASH_CHILD";
    if let Some(folder) = std::env::var_os(CHILD) {
        work(Path::new(&folder));
        return None;
    }
    let mut program = std::process::Command::new(std::env::current_exe().unwrap());
    // Several threads, also where the tests run with one.
    let program =
        program.args([&format!("crash::{name}"), "--exact"]).env(CHILD, folder).env_remove("RAYON_NUM_THREADS");
    Some(program.output().unwrap())
}

#[cfg(test)]
fn team() -> jobs::Team {
    let team = jobs::Team::new(3);
    assert_eq!(team.threads(), 3);
    team
}

#[test]
fn a_panic_in_the_solver_on_a_thread_of_the_team_ends_the_program_with_a_report() {
    let folder = tempfile::tempdir().unwrap();
    let name = "a_panic_in_the_solver_on_a_thread_of_the_team_ends_the_program_with_a_report";
    let ended = apart(name, folder.path(), |folder| {
        report_to(folder, "trap");
        // Catching it does not help, because the other threads of the stage would wait for good.
        let _ = team().together(|| guard(staged_island_solver));
        std::process::exit(0);
    });
    let Some(ended) = ended else { return };
    let told = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.code(), Some(101), "{told}");
    let files: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().path()).collect();
    assert!(files.len() == 1 && files[0].extension().is_some_and(|end| end == "txt"), "{files:?}");
    let report = std::fs::read_to_string(&files[0]).unwrap();
    assert!(report.contains("the game panicked: in the solver") && report.contains("crash.rs"), "{report}");
    assert!(report.contains("RAYON_NUM_THREADS=1") && told.contains(report.trim()), "{report}\n{told}");
}

#[test]
fn panics_in_the_solver_on_all_threads_at_once_leave_one_whole_report() {
    let name = "panics_in_the_solver_on_all_threads_at_once_leave_one_whole_report";
    for _ in 0..20 {
        let folder = tempfile::tempdir().unwrap();
        let ended = apart(name, folder.path(), |folder| {
            report_to(folder, "trap");
            let team = team();
            let all = std::sync::Barrier::new(team.threads());
            let panic = |_: &()| {
                all.wait();
                staged_island_solver();
            };
            let _ = team.together(|| guard(|| jobs::map(&[(); 3], panic)));
            std::process::exit(0);
        });
        let Some(ended) = ended else { return };
        let told = String::from_utf8_lossy(&ended.stderr);
        assert_eq!(ended.status.code(), Some(101), "{told}");
        let files: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().path()).collect();
        let [file] = &files[..] else { panic!("{files:?}\n{told}") };
        let report = std::fs::read_to_string(file).unwrap();
        assert!(report.contains("in the solver") && report.contains("RAYON_NUM_THREADS=1"), "{report}\n{told}");
    }
}

#[test]
fn a_panic_outside_of_the_solver_comes_back_and_the_team_goes_on() {
    let name = "a_panic_outside_of_the_solver_comes_back_and_the_team_goes_on";
    let ended = apart(name, &std::env::temp_dir(), |_| {
        let team = team();
        for n in 0..3 {
            let fault = guard(|| team.together(|| -> () { panic!("beside it {n}") })).unwrap_err();
            assert_eq!(fault.cause, format!("the game panicked: beside it {n}"));
            // Also when somebody else catches it, and nobody waits for a fault.
            assert_eq!(jobs::attempt(|| team.together(|| -> () { panic!("beside it") })), None);
            // One thread does all of the solver, so nobody waits for it.
            let fault = guard(|| jobs::alone(staged_island_solver)).unwrap_err();
            assert_eq!(fault.cause, "the game panicked: in the solver");
            assert_eq!(team.together(|| 7), 7);
        }
    });
    if let Some(ended) = ended {
        let told = [&ended.stdout, &ended.stderr].map(|text| String::from_utf8_lossy(text)).concat();
        assert!(ended.status.success() && told.contains("1 passed"), "{told}");
    }
}
