//! `turn`: any command in the line of this computer, such as `cargo test --workspace`. The line itself is the crate
//! `agentengine-turns`.
use crate::ahead;
use crate::caller;
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::words::Word;
use agentengine_turns::{Job, Kind, Line, Load, MAX_QUIET, Places, State, Turn, free, inside, outside, snapshot};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Cargo starts each program with tests through this one, which gives it as many threads as there is room for now.
const TESTS: &str = "--tests";

/// Read only our leading options. After the program name, even `--strict` belongs to the command.
fn options(words: &mut Vec<Word>) -> Result<(Kind, Option<Duration>, bool)> {
    let (mut kind, mut most, mut strict) = (Kind::Short, None, false);
    let mut at = 0;
    while let Some(word) = words.get(at) {
        match word.text.as_str() {
            "--long" | "--spare" | "--quiet" => {
                if kind != Kind::Short {
                    return Err(Problem::usage("a turn can only have one kind")
                        .fix("choose one of `--long`, `--spare` and `--quiet`"));
                }
                kind = match word.text.as_str() {
                    "--long" => Kind::Long,
                    "--spare" => Kind::Spare,
                    _ => Kind::Quiet,
                };
            }
            "--strict" if !strict => strict = true,
            option if most.is_none() && (option == "--for" || option.starts_with("--for=")) => {
                let value = if let Some(value) = option.strip_prefix("--for=") {
                    value
                } else {
                    at += 1;
                    words.get(at).map_or("", |word| &word.text)
                };
                most = Some(crate::args::duration(value).ok().filter(|d| !d.is_zero() && *d <= MAX_QUIET).ok_or_else(
                    || {
                        Problem::usage("`--for` needs a positive time of at most 10 minutes")
                            .fix("try `agentengine turn --quiet --for 5m -- COMMAND`")
                    },
                )?);
            }
            _ => break,
        }
        at += 1;
    }
    if kind != Kind::Quiet && (strict || most.is_some()) {
        return Err(Problem::usage("`--strict` and `--for` need a quiet turn")
            .fix("try `agentengine turn --quiet --strict -- COMMAND`"));
    }
    words.drain(..at);
    Ok((kind, most, strict))
}

/// `turn [--long | --spare | --quiet] -- COMMAND ..`. Returns its exit code.
pub fn run(context: &Context, mut words: Vec<Word>) -> Result<i32> {
    let first = |words: &[Word]| words.first().map(|word| word.text.clone()).unwrap_or_default();
    if first(&words) == TESTS {
        let _active = active(&context.folder)?;
        let program = words.split_off(1);
        return tests(&program);
    }
    let (kind, most, strict) = options(&mut words)?;
    let dashes = first(&words) == "--";
    words.drain(..usize::from(dashes));
    let Some(program) = words.first() else {
        if kind == Kind::Quiet {
            return Err(Problem::usage("a quiet turn needs a command").fix("try `agentengine turn --quiet -- COMMAND`"));
        }
        let (rows, value) = listing(&context.folder)?;
        if context.json {
            println!("{value}");
        } else {
            rows.iter().for_each(|line| println!("{line}"));
        }
        return Ok(0);
    };
    if program.text.starts_with('-') {
        return Err(Problem::usage(format!("`turn` has no option `{}`", program.text))
            .fix("such as `agentengine turn --long -- cargo test --workspace`"));
    }
    if !dashes && !on_path(&program.text) {
        return Err(Problem::usage(format!("`turn` runs a program, and there is no `{}`", program.text))
            .fix("such as `agentengine turn -- cargo test`; the view of a game turns with `input motion 40 0`"));
    }
    // Others are told where it works.
    std::env::set_current_dir(&context.folder).map_err(|e| Problem::file(&context.folder, &e))?;
    let _active = active(&context.folder)?;
    let mut command = command(&words);
    if Path::new(&program.text).file_stem().is_some_and(|name| name == "cargo") {
        caller::forget(&mut command);
    }
    let line = words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ");
    if kind == Kind::Quiet {
        return quiet(&line, most, strict, &mut command, &program.text);
    }
    let turn = take(&line, kind, &context.folder)?;
    let front = (kind != Kind::Spare).then(|| ahead::end(&context.folder)).flatten();
    if let Some(front) = &front {
        front.cancel();
    }
    if let Some(turn) = &turn {
        equip(turn, &mut command);
    }
    let code = started(&mut command, &program.text).and_then(|child| ended(child, &program.text));
    drop(turn);
    code
}

fn quiet(what: &str, most: Option<Duration>, strict: bool, command: &mut Command, name: &str) -> Result<i32> {
    let line = Line::here().ok_or_else(|| {
        Problem::no("there is no line for a quiet turn")
            .fix("unset AGENTENGINE_TURNS or choose a folder that can be locked")
    })?;
    let turn = match most {
        Some(most) => line.quiet(what, most, waiting()),
        None => line.quiet_default(what, waiting()),
    }
    .map_err(|error| {
        let fix = if error.kind() == std::io::ErrorKind::TimedOut {
            "let these jobs finish before asking for quiet again"
        } else {
            "run outside other turns and check that the line folder is writable"
        };
        Problem::no(format!("cannot take a quiet turn: {error}")).fix(fix)
    })?
    .expect("the callback always waits");
    let Some(deadline) = turn.deadline() else {
        // The outer measurement already has all places, a clock, and a report.
        return ended(started(command, name)?, name);
    };
    equip(&turn, command);
    let before = clock(deadline);
    let ((code, start, end), load) = outside(deadline, || {
        let start = Instant::now();
        let code = started(command, name).and_then(|child| ended(child, name));
        (code, start, Instant::now())
    });
    let after = clock(deadline);
    let waited = turn.finish();
    eprintln!("other jobs waited {:.3} s in total for this measurement", waited.as_secs_f64());
    let code = code?;
    let held = end.min(deadline).saturating_duration_since(start);
    let late = end.saturating_duration_since(deadline);
    eprintln!("{}", report(held, late, load.as_ref()));
    if let (Some(before), Some(after)) = (before, after) {
        eprintln!("clock: {before:.3} ms before, {after:.3} ms after");
    } else {
        eprintln!("clock: too little quiet left for both samples");
    }
    Ok(answer(code, strict, load.as_ref()))
}

fn answer(code: i32, strict: bool, load: Option<&Load>) -> i32 {
    if strict && load.is_some_and(|load| load.average > 0.5) { 75 } else { code }
}

fn report(held: Duration, late: Duration, load: Option<&Load>) -> String {
    let seconds = |d: Duration| {
        if d.as_secs() == 0 { format!("{:.3}", d.as_secs_f64()) } else { format!("{:.0}", d.as_secs_f64()) }
    };
    let mut text = format!("quiet for {} s. ", seconds(held));
    if let Some(load) = load {
        text.push_str(&format!(
            "Outside of it others used {:.1} processors on average, at most {:.1}",
            load.average, load.peak
        ));
        if let Some((name, used)) = &load.busiest {
            text.push_str(&format!(": {name}, {used:.0} s"));
        }
    } else {
        text.push_str("nobody can tell what others did");
    }
    if !late.is_zero() {
        text.push_str(&format!("\nthe quiet ended {} s before the end", seconds(late)));
    }
    text
}

/// Milliseconds for one fixed amount of work, repeated for about 50 ms to average out short interruptions.
fn clock(deadline: Instant) -> Option<f64> {
    let start = Instant::now();
    if deadline.saturating_duration_since(start) < Duration::from_millis(50) {
        return None;
    }
    let (mut value, mut rounds) = (std::hint::black_box(1_u64), 0);
    while start.elapsed() < Duration::from_millis(50) && Instant::now() < deadline {
        for _ in 0..100_000 {
            value = value.wrapping_mul(6364136223846793005).rotate_left(7);
        }
        std::hint::black_box(value);
        rounds += 1;
    }
    (rounds > 0 && Instant::now() <= deadline).then(|| start.elapsed().as_secs_f64() * 1000. / f64::from(rounds))
}

fn on_path(name: &str) -> bool {
    crate::compile::program_of(name).is_file()
}

fn command(words: &[Word]) -> Command {
    let mut command = Command::new(crate::compile::program_of(&words[0].text));
    command.args(words[1..].iter().map(|word| &word.text));
    command
}

fn started(command: &mut Command, name: &str) -> Result<Child> {
    let fault = |e| Problem::usage(format!("`{name}` does not start: {e}")).fix("write the program and its words");
    command.spawn().map_err(fault)
}

fn ended(mut child: Child, name: &str) -> Result<i32> {
    let status = child.wait().map_err(|e| Problem::usage(format!("`{name}` is lost: {e}")))?;
    Ok(code(status).unwrap_or_else(|| {
        eprintln!("{name} has ended: {status}");
        128 + signal(status)
    }))
}

fn code(status: ExitStatus) -> Option<i32> {
    status.code()
}
#[cfg(unix)]
fn signal(status: ExitStatus) -> i32 {
    std::os::unix::process::ExitStatusExt::signal(&status).unwrap_or(0)
}
#[cfg(not(unix))]
fn signal(_: ExitStatus) -> i32 {
    0
}

/// Keep this even when the job runs without a ticket, or goes on after quiet.
pub fn active(folder: &Path) -> Result<Vec<std::fs::File>> {
    agentengine_turns::using(folder).map_err(|e| {
        Problem::no(format!("cannot keep the worktree build in use: {e}"))
            .fix("wait for cleanup to finish and check that the worktree can be locked")
    })
}

/// A turn in the line, or `None` when there is no line, or this process runs in a turn already.
pub fn take(what: &str, kind: Kind, folder: &Path) -> Result<Option<Turn>> {
    // Refuse a long job before it queues. For a short job the warning
    // belongs at the start of the command, after any wait for quiet.
    if kind == Kind::Long {
        space(kind, folder)?;
    }
    // One that nobody waits for lives longer than the turn in which it was started.
    let Some(line) = Line::here().filter(|_| kind == Kind::Spare || !inside()) else {
        if kind == Kind::Short {
            space(kind, folder)?;
        }
        return Ok(None);
    };
    let mut waited = false;
    let turn = match kind {
        Kind::Short => line.short(what).map(Some),
        Kind::Spare => line.spare(what).map(Some),
        Kind::Long => {
            let mut notice = waiting();
            line.long(what, |before| {
                waited = true;
                notice(before)
            })
        }
        Kind::Quiet => return Err(Problem::usage("a quiet turn needs a time limit")),
    }
    .map_err(|error| {
        Problem::no(format!("cannot join the line of builds: {error}"))
            .fix("check the line folder and try again when it can be locked")
    })?;
    // An earlier build can have filled the disk since this job joined the line.
    if waited || kind == Kind::Short {
        space(kind, folder)?;
    }
    Ok(turn)
}

fn threshold(value: Option<&str>) -> Result<f64> {
    let Some(value) = value else { return Ok(15.) };
    value.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.).ok_or_else(|| {
        Problem::usage(format!("AGENTENGINE_FREE_GB={value} is no disk limit"))
            .fix("give a nonnegative number of GB, or unset AGENTENGINE_FREE_GB for 15")
    })
}

fn space(kind: Kind, folder: &Path) -> Result<()> {
    let needed = threshold(std::env::var("AGENTENGINE_FREE_GB").ok().as_deref())?;
    if needed == 0. {
        return Ok(());
    }
    let Some(left) = free(folder).filter(|left| *left < needed) else { return Ok(()) };
    let message = format!("{left:.2} GB are free on the disk of {}. A long job needs {needed} GB", folder.display());
    let fix = crate::worktree::room(folder);
    if kind == Kind::Long {
        Err(Problem::no(message).fix(fix))
    } else {
        eprintln!("warning: {message}\n  {fix}");
        Ok(())
    }
}

fn waiting() -> impl FnMut(&[Job]) -> bool {
    let mut told = false;
    move |before| {
        // A quiet holder has its own notice, including the time left.
        if !told && !before.iter().any(|job| job.kind == Kind::Quiet && job.until.is_some()) {
            told = true;
            eprintln!("waits for its turn. Jobs before this one:");
            before.iter().for_each(|job| eprintln!("  {job}"));
        }
        true
    }
}

/// For who does several things at once and takes a place for each. `None` when nothing is shared.
pub fn places() -> Option<Places> {
    shared_line().map(|line| line.places())
}

/// Its jobs come from the turn, and so do the threads of tests that cargo starts.
pub fn equip(turn: &Turn, command: &mut Command) {
    turn.equip(command);
    let target = env!("AGENTENGINE_TARGET").to_uppercase().replace(['-', '.'], "_");
    let name = format!("CARGO_TARGET_{target}_RUNNER");
    let own = std::env::current_exe().map(|own| own.display().to_string()).unwrap_or_default();
    // Cargo takes the setting apart at its spaces.
    if std::env::var_os(&name).is_none() && !own.is_empty() && !own.contains(char::is_whitespace) {
        command.env(name, format!("{own} turn {TESTS}"));
    }
}

/// A quiet turn already holds every place, including the places of its test programs.
fn shared_line() -> Option<Line> {
    if std::env::var_os("AGENTENGINE_TURN").is_some_and(|kind| kind == Kind::Quiet.name()) {
        None
    } else {
        Line::here()
    }
}

fn tests(words: &[Word]) -> Result<i32> {
    let timed = words.first().is_some_and(|word| word.text == "--time");
    let words = &words[usize::from(timed)..];
    let Some(program) = words.first() else {
        return Err(Problem::usage("missing test program").fix("use `agentengine turn -- cargo test`"));
    };
    let name = &program.text;
    let set = std::env::var("RUST_TEST_THREADS").ok().and_then(|text| text.parse::<usize>().ok());
    let mut command = command(words);
    let line = shared_line();
    let mut places = line.as_ref().map(Line::places);
    if let (Some(line), Some(places)) = (&line, &mut places) {
        let long = std::env::var_os("AGENTENGINE_TURN").is_some_and(|kind| kind == Kind::Long.name());
        let (most, least) = (set.unwrap_or(line.len()), line.len() / if long { 3 } else { 4 });
        // The process that waits for this one has a place too, and does not use it.
        let threads = 1 + places.take(most.saturating_sub(1), !long, 0);
        command.env("RUST_TEST_THREADS", threads.max(least.min(most)).max(1).to_string());
    }
    let began = std::time::Instant::now();
    let child = started(&mut command, name)?;
    let ((end, ends), process) = (channel(), child.id());
    let follower = places.map(|places| std::thread::spawn(move || places.follow(process, &ends)));
    let code = ended(child, name);
    drop(end);
    follower.map(JoinHandle::join);
    if timed {
        let file = Path::new(name).file_name().unwrap_or_default().to_string_lossy();
        eprintln!("program {:8.3} s  {file}", began.elapsed().as_secs_f64());
    }
    code
}

/// Who works and who waits, for the doctor's text report.
pub fn jobs() -> Vec<String> {
    listing(Path::new(".")).map_or_else(|problem| vec![problem.to_string()], |(rows, _)| rows)
}

fn listing(folder: &Path) -> Result<(Vec<String>, Value)> {
    let line = snapshot(folder).map_err(|e| {
        Problem::no(format!("cannot read the line of builds: {e}")).fix("check the folder in AGENTENGINE_TURNS")
    })?;
    let processors = std::thread::available_parallelism().map_or(4, usize::from);
    let jobs = line.as_deref().unwrap_or_default();
    let mut rows = Vec::new();
    let mut values = Vec::new();
    let mut gates = BTreeSet::<PathBuf>::new();
    for job in jobs {
        let before = job.waits_for(jobs);
        let state = match job.state {
            State::Waits => "waiting",
            State::Runs => "running",
            State::Rests => "resting",
        };
        let kind = match job.kind {
            Kind::Long => "long, ",
            Kind::Quiet => "quiet, ",
            _ => "",
        };
        let mut label = match job.state {
            State::Waits if job.gate_wait => "waits for gate lock".into(),
            State::Waits => "waits".into(),
            State::Runs if job.kind == Kind::Spare => "only what others leave".into(),
            State::Runs => format!("{} of {processors} processors", job.places),
            State::Rests => "does nothing any more, and nobody waits for it".into(),
        };
        if job.gate_wait
            && let Some(path) = &job.gate
        {
            label.push_str(&format!(" {}", path.display()));
        }
        if !before.is_empty() {
            let who = before.iter().map(|j| j.process.to_string()).collect::<Vec<_>>().join(", ");
            let relation = if job.gate_wait { ", held by" } else { " for" };
            let noun = if before.len() == 1 { "process" } else { "processes" };
            label.push_str(&format!("{relation} {noun} {who}"));
        }
        if let Some(path) = &job.gate {
            gates.insert(path.clone());
            if !job.gate_wait {
                label.push_str(&format!(", holds gate lock {}", path.display()));
            }
        }
        let left = job.until.map(|end| end.duration_since(std::time::SystemTime::now()).unwrap_or_default());
        if let Some(left) = left {
            label.push_str(&format!(", at most {} s left", left.as_secs_f64().ceil()));
        }
        rows.push(format!("{job}: {kind}{label}"));
        values.push(json!({
            "process":job.process, "who":job.who, "what":job.what, "folder":job.folder,
            "kind":job.kind.name(), "state":state, "places":job.places,
            "seconds":job.since.elapsed().unwrap_or_default().as_secs(), "seconds_left":left.map(|d| d.as_secs_f64()),
            "gate":job.gate, "gate_wait":job.gate_wait,
            "waits_for":before.iter().map(|j| j.process).collect::<Vec<_>>(),
        }));
    }
    // A check from an older program or another line may hold this repository's lock.
    if let Some(common) = crate::worktree::common(folder) {
        for name in ["agentengine-check.lock", "agentengine-full.lock"] {
            let path = common.join(name);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                && std::fs::File::open(&path)
                    .is_ok_and(|file| matches!(file.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
            {
                gates.insert(path);
            }
        }
    }
    let mut locks = Vec::new();
    for path in gates {
        let at = |job: &&Job| job.gate.as_ref() == Some(&path);
        let holder = jobs.iter().filter(at).find(|job| !job.gate_wait).map(|job| job.process);
        let waiters: Vec<_> = jobs.iter().filter(at).filter(|job| job.gate_wait).map(|job| job.process).collect();
        if holder.is_none() {
            rows.push(format!("gate lock {} held outside this line", path.display()));
        }
        locks.push(json!({"path":path,"holder":holder,"waiters":waiters}));
    }
    if rows.is_empty() {
        rows.push(
            if line.is_some() {
                "nobody builds or tests in turns"
            } else {
                "builds and tests of this computer take no turns"
            }
            .into(),
        );
    }
    Ok((rows, json!({"enabled":line.is_some(),"processors":processors,"jobs":values,"gates":locks})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_options_stop_at_the_command_and_limit_its_reservation() {
        let parse = |text: &str| {
            let mut words = text.split_whitespace().map(Word::from).collect();
            let options = options(&mut words)?;
            Ok::<_, Problem>((options, words))
        };
        assert_eq!(parse("--quiet").unwrap().0, (Kind::Quiet, None, false));
        assert_eq!(
            parse("--quiet --for 5m --strict -- sh").unwrap().0,
            (Kind::Quiet, Some(Duration::from_secs(300)), true)
        );
        assert_eq!(parse("--strict --quiet --for=10m").unwrap().0, (Kind::Quiet, Some(MAX_QUIET), true));
        let (options, command) = parse("--quiet echo --for 12m --strict").unwrap();
        assert_eq!(options, (Kind::Quiet, None, false));
        assert_eq!(command, ["echo", "--for", "12m", "--strict"].map(Word::from));
        for wrong in [
            "--strict",
            "--long --quiet",
            "--quiet --spare",
            "--long --for 1s",
            "--quiet --for",
            "--quiet --for 0",
            "--quiet --for 601s",
            "--quiet --for NaN",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_strict_and_more_than_half_a_processor_refuse_the_measurement() {
        let mut load = Load { average: 0.3, peak: 9.8, busiest: Some(("rustc".to_owned(), 11.)) };
        let text = report(Duration::from_secs(62), Duration::from_secs(40), Some(&load));
        assert_eq!(
            text,
            "quiet for 62 s. Outside of it others used 0.3 processors on average, at most 9.8: rustc, 11 s\nthe quiet ended 40 s before the end"
        );
        assert!(report(Duration::from_secs(180), Duration::ZERO, None).ends_with("nobody can tell what others did"));
        assert_eq!(answer(7, true, None), 7);
        load.average = 0.5;
        assert_eq!(answer(7, true, Some(&load)), 7);
        load.average = 0.501;
        assert_eq!(answer(7, false, Some(&load)), 7);
        assert_eq!(answer(0, true, Some(&load)), 75);
    }
}
