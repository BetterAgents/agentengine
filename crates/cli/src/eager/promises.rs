//! Keep checks out of the foreground, including the restart comparison. Only a build can supply
//! the program to run. Files in the game can select checks, never an executable.
mod checks;
pub use checks::script;

use super::{lock, read, sources, write};
use crate::compile::Built;
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::{games, kept, process, turn};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const WORK: &str = "--promises";
const FILE: &str = "tests/promises.toml";
const DIR: &str = ".x/promises";
const SWITCH: &str = "AGENTENGINE_PROMISES";

fn off() -> bool {
    std::env::var_os(SWITCH).is_some_and(|s| s == "off")
}

#[cfg(any(test, target_os = "linux"))]
fn discharging(supply: &Path) -> bool {
    let is = |key: &str, expected: &str| fs::read_to_string(supply.join(key)).is_ok_and(|s| s.trim() == expected);
    !is("scope", "Device") && is("status", "Discharging")
}

fn battery() -> bool {
    if std::env::var_os(SWITCH).is_some_and(|s| s == "on") {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        process::ask("/usr/bin/pmset", &["-g", "batt"]).is_some_and(|s| s.contains("'Battery Power'"))
    }
    #[cfg(target_os = "linux")]
    {
        fs::read_dir("/sys/class/power_supply")
            .into_iter()
            .flatten()
            .flatten()
            .any(|supply| discharging(&supply.path()))
    }
    #[cfg(windows)]
    {
        process::ask("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; [Windows.Forms.SystemInformation]::PowerStatus.PowerLineStatus"])
            .is_some_and(|s| s.trim() == "Offline")
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        false
    }
}

fn game_folder(folder: &Path) -> Option<&Path> {
    let game = folder.ancestors().find(|path| path.join("Cargo.toml").is_file())?;
    game.join(FILE).is_file().then_some(game)
}

pub struct Build {
    root: PathBuf,
    id: Value,
}

impl Build {
    /// Supersede even a worker that has not started yet. No lock or source scan on the way to Cargo.
    pub fn begin(folder: &Path, target: &[String]) -> Option<Self> {
        if off() || target.iter().any(|word| word == "--example") {
            return None;
        }
        let root = kept::real(game_folder(folder)?)?;
        // An auxiliary binary must not retire or exercise promises belonging to the main game.
        let option = |key: &str| target.windows(2).find(|words| words[0] == key).map(|words| words[1].as_str());
        if option("--bin").is_some() || option("--package").is_some() {
            let table = fs::read_to_string(root.join("Cargo.toml")).ok()?.parse::<toml::Table>().ok()?;
            let package = table.get("package")?;
            let package_name = package.get("name")?.as_str()?;
            if option("--package").is_some_and(|name| name != package_name) {
                return None;
            }
            let main = package
                .get("default-run")
                .and_then(toml::Value::as_str)
                .or_else(|| table.get("bin")?.as_array()?.first()?.get("name")?.as_str())
                .unwrap_or(package_name);
            if option("--bin").is_some_and(|name| name != main) {
                return None;
            }
        }
        let dir = root.join(DIR);
        fs::create_dir_all(&dir).ok()?;
        let id = json!([std::process::id(), SystemTime::now()]);
        write(&dir.join("build"), &id)?;
        Some(Self { root, id })
    }

    pub fn start(self, built: &Built) {
        if built.root != self.root {
            return;
        }
        let Ok(own) = std::env::current_exe() else { return };
        let job = json!({"id":self.id,"exe":built.exe,"name":built.name,"voice":built.voice});
        let mut command = process::behind_command(&own, &[WORK, &job.to_string()], &self.root);
        // The check outlives any enclosing turn. It must respect a later quiet measurement.
        command.env_remove("AGENTENGINE_TURN").env_remove("CARGO_MAKEFLAGS").env_remove("CARGO_BUILD_JOBS");
        if let Ok(mut child) = command.spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
}

/// Only one check at a time in this game. An obsolete waiter leaves, the newest waits for the
/// old check to let go. A spare ticket respects quiet, processor places stay available to the foreground.
pub fn work(arg: Option<std::ffi::OsString>) -> Option<()> {
    let job: Value = serde_json::from_str(arg?.to_str()?).ok()?;
    let root = std::env::current_dir().ok()?;
    let built = Built {
        root: root.clone(),
        exe: job["exe"].as_str()?.into(),
        name: job["name"].as_str()?.to_owned(),
        warnings: 0,
        voice: job["voice"].as_bool()?,
    };
    let dir = root.join(DIR);
    let current = || root.join(FILE).is_file() && read(&dir.join("build")).as_ref() == Some(&job["id"]);
    let until = Instant::now() + crate::out::LONG;
    let worker = lock(&dir.join("worker"))?;
    while let Err(error) = worker.try_lock() {
        if !matches!(error, fs::TryLockError::WouldBlock) {
            return None;
        }
        if !current() || Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !current() || off() {
        return None;
    }
    let _using = turn::active(&root).ok()?;
    let version = version_of(&root, &built.exe, &job["id"])?;
    let file = dir.join("answer");
    let mut answer = json!({"id":job["id"],"exe":built.exe,"version":version,"rows":[]});
    if battery() {
        answer["skipped"] = "on battery power".into();
    } else if let Some(previous) =
        read(&file).filter(|old| old["covered"] == job["id"] && old["version"] == version && old["skipped"].is_null())
    {
        // The previous worker finished while this identical build was already in progress.
        answer["rows"] = previous["rows"].clone();
    } else {
        // A newer build retires the answer immediately. Let an in-flight check keep running
        // across no-op builds, but stop on the first actual change to its program or inputs.
        let seen = std::sync::Mutex::new(job["id"].clone());
        let active = || {
            let Ok(mut last) = seen.lock() else { return false };
            let Some(id) = read(&dir.join("build")) else { return false };
            if id != *last {
                if version_of(&root, &built.exe, &job["id"]) != Some(version) {
                    return false;
                }
                *last = id;
            }
            root.join(FILE).is_file()
        };
        // Cargo on Windows cannot replace a running program. Use the same copy as a window.
        #[cfg(windows)]
        let built = Built { exe: crate::launch::own_copy(&built).ok()?.path, ..built };
        answer["rows"] = checks(&built, until, active)?;
    }
    answer["covered"] = read(&dir.join("build"))?;
    if version != version_of(&root, &built.exe, &job["id"])? {
        return None;
    }
    let delivery = lock(&dir.join("delivery"))?;
    delivery.lock().ok()?;
    // A skipped or inconclusive check cannot close a break that was already reported.
    let mut told = read(&file).and_then(|a| a["told"].as_object().cloned()).unwrap_or_default();
    if answer["skipped"].is_null() {
        told.retain(|name, _| {
            answer["rows"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["name"] == *name && row["state"] != "kept"))
        });
    }
    answer["told"] = Value::Object(told);
    write(&file, &answer)
}

fn checks(built: &Built, until: Instant, current: impl Fn() -> bool + Copy + Sync) -> Option<Value> {
    let path = built.root.join(FILE);
    let text = fs::read_to_string(&path).map_err(|e| e.to_string());
    let list = text.and_then(|text| toml::from_str::<serde_json::Map<String, Value>>(&text).map_err(|e| e.to_string()));
    let items = match list {
        Ok(items) if !items.is_empty() => items,
        other => {
            let detail = other.err().unwrap_or_else(|| "no checks".into());
            return Some(
                json!([{"name":FILE,"state":"broken","detail":format!("{detail} · agentengine help promises")}]),
            );
        }
    };
    let mut rows = Vec::new();
    for (index, (name, spec)) in items.into_iter().enumerate() {
        let (state, detail) = confirm(|| attempt(built, &spec, index, until, current))
            .unwrap_or_else(|| ("unchecked", "no spare turn".into()));
        rows.push(json!({"name":name,"check":spec,"state":state,"detail":detail}));
    }
    Some(Value::Array(rows))
}

fn attempt(
    built: &Built,
    spec: &Value,
    index: usize,
    until: Instant,
    current: impl Fn() -> bool + Sync,
) -> Option<Result<()>> {
    // A spare turn must never lock places. Quiet waits for the ticket and foreground jobs
    // can take every free processor even while a check is running.
    let line = agentengine_turns::Line::here();
    loop {
        if !current() || Instant::now() >= until {
            return None;
        }
        let Some(line) = &line else { return run(built, spec, index, until, &current, None) };
        let ticket = line.spare("promises").ok()?;
        // Without a plan, watch can start six learners before playing the games in sequence.
        let count = if spec.is_object() { line.len().min(6) } else { 1 };
        if line.places().free() >= count {
            if !current() || Instant::now() >= until {
                return None;
            }
            if let Some(result) = run(built, spec, index, until, &current, Some(line)) {
                return Some(result);
            }
            // Interrupted by a quiet measurement. Rejoin the line behind it.
        }
        drop(ticket);
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run(
    built: &Built,
    spec: &Value,
    index: usize,
    until: Instant,
    current: &(impl Fn() -> bool + Sync),
    line: Option<&agentengine_turns::Line>,
) -> Option<Result<()>> {
    let budget =
        if spec.is_object() { checks::budget(spec) + Duration::from_secs(15) } else { Duration::from_secs(45) };
    let mut context = Context::new(built.root.clone(), Some(budget), Duration::ZERO);
    context.collect();
    let cancelled = context.cancelled.clone();
    let deadline = context.until.min(until);
    let result = std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            let mut looked = Instant::now();
            while receive.recv_timeout(Duration::from_millis(100)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let quiet = looked.elapsed() >= Duration::from_secs(1) && {
                    looked = Instant::now();
                    line.is_some_and(|line| {
                        line.jobs().iter().any(|job| job.kind == agentengine_turns::Kind::Quiet && job.until.is_some())
                    })
                };
                if !current() || Instant::now() >= deadline || quiet {
                    cancelled.store(true, std::sync::atomic::Ordering::Release);
                    break;
                }
            }
        });
        let result = checks::run(&mut context, built, spec, index);
        drop(send);
        result
    });
    if Instant::now() >= deadline {
        Some(Err(Problem::new(Kind::Late, "out of time")))
    } else if context.cancelled.load(std::sync::atomic::Ordering::Acquire) {
        None
    } else {
        Some(result)
    }
}

fn confirm(mut check: impl FnMut() -> Option<Result<()>>) -> Option<(&'static str, String)> {
    let Err(first) = check()? else { return Some(("kept", String::new())) };
    if first.kind == Kind::Late || first.cause.contains("there is no graphics card") {
        return Some(("unchecked", first.to_string()));
    }
    match check()? {
        Err(again) if again.kind == Kind::Late => Some(("unchecked", again.to_string())),
        Err(again) if again.kind == first.kind && again.cause == first.cause => Some(("broken", again.to_string())),
        _ => Some(("unstable", first.to_string())),
    }
}

fn version_of(root: &Path, exe: &Path, id: &Value) -> Option<u64> {
    let began: SystemTime = serde_json::from_value(id[1].clone()).ok()?;
    let (version, newest) = sources::checked(root, exe)?;
    (newest <= began).then_some(version)
}

fn current_answer(root: &Path, answer: &Value) -> Option<()> {
    let exe = Path::new(answer["exe"].as_str()?);
    let build = root.join(DIR).join("build");
    (read(&build)? == answer["id"]
        && answer["version"] == version_of(root, exe, &answer["id"])?
        && read(&build)? == answer["id"])
        .then_some(())
}

fn line(row: &Value) -> String {
    let detail = row["detail"].as_str().unwrap_or_default().trim_start_matches("error: ");
    format!(
        "promise {} · {}  {}",
        row["state"].as_str().unwrap_or_default(),
        row["name"].as_str().unwrap_or_default(),
        detail
    )
    .trim_end()
    .to_owned()
}

/// The lock of whoever writes the answer. They hold it for one small file, and the answer is there just before they let go.
/// Who gives up at once says nothing of it until the next command. Somebody who was stopped holds up nobody for long.
fn soon(path: &Path) -> Option<fs::File> {
    let file = lock(path)?;
    let until = Instant::now() + Duration::from_millis(250);
    while let Err(error) = file.try_lock() {
        if !matches!(error, fs::TryLockError::WouldBlock) || Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Some(file)
}

pub fn tell(context: &mut Context, rebuilding: bool) -> Option<()> {
    if off() {
        return None;
    }
    let root = game_folder(&context.folder)?.to_owned();
    tell_at(context, &root, rebuilding)
}

pub fn tell_at(context: &mut Context, root: &Path, rebuilding: bool) -> Option<()> {
    if off() || !root.join(FILE).is_file() {
        return None;
    }
    let dir = root.join(DIR);
    let file = dir.join("answer");
    if !file.is_file() {
        return None;
    }
    let _delivery = soon(&dir.join("delivery"))?;
    let mut answer = read(&file)?;
    let mut told = answer["told"].as_object()?.clone();
    let mut lines = Vec::new();
    for row in answer["rows"].as_array()? {
        let name = row["name"].as_str()?;
        if row["state"] != "broken" {
            continue;
        }
        // A new measured value for the same failed expectation is still the same break.
        // Preserve the script location and tick, so a different failure can get through.
        let detail = row["detail"].as_str()?;
        let key = if detail.contains("average bots won ") && row["check"].is_object() {
            "win range"
        } else {
            detail.split_once(" it is ").map_or(detail, |(before, _)| before)
        };
        let failure = json!([row["check"], key]);
        if told.get(name) != Some(&failure) {
            lines.push(line(row));
            told.insert(name.to_owned(), failure);
        }
    }
    if lines.is_empty() {
        return None;
    }
    if current_answer(root, &answer).is_none() {
        // A restart may be the first command after every edit. Date a confirmed failure
        // explicitly, and never attribute it to a build that has since started.
        if !rebuilding || read(&dir.join("build"))? != answer["id"] {
            return None;
        }
        lines.insert(0, "These checks failed in the last build before your edits.".into());
    }
    answer["told"] = Value::Object(told);
    write(&file, &answer)?;
    let text = lines.join("\n");
    if context.json {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{text}");
    } else {
        context.say(&text);
    }
    Some(())
}

pub fn status(context: &mut Context) -> Result<()> {
    let root = game_folder(&context.folder).map(Path::to_owned).or_else(|| {
        let roots = games::roots(&context.folder);
        let [root] = roots.as_slice() else { return None };
        game_folder(root).map(Path::to_owned)
    });
    let Some(root) = root else {
        return Err(Problem::no(format!("there is no {FILE}")).fix("see `agentengine help promises`"));
    };
    if off() {
        return Err(Problem::no("promise checks are off").fix("unset AGENTENGINE_PROMISES and restart"));
    }
    let answer =
        read(&root.join(DIR).join("answer")).filter(|a| current_answer(&root, a).is_some()).ok_or_else(|| {
            Problem::no("no result for this build yet")
                .fix("use `run` or `restart`, then try again when processors are free")
        })?;
    if let Some(reason) = answer["skipped"].as_str() {
        return Err(Problem::no(format!("checks skipped {reason}")).fix("use AGENTENGINE_PROMISES=on and restart"));
    }
    let rows = answer["rows"].as_array().map(Vec::as_slice).unwrap_or_default();
    context.answer(rows.iter().map(line).collect(), &answer["rows"], "`--all` shows every promise");
    if rows.iter().all(|row| row["state"] == "kept") { Ok(()) } else { Err(Problem::told(Kind::No)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite;

    #[test]
    fn peripheral_batteries_do_not_stop_checks() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("status"), "Discharging\n").unwrap();
        assert!(discharging(folder.path()));
        fs::write(folder.path().join("scope"), "Device\n").unwrap();
        assert!(!discharging(folder.path()));
    }

    #[test]
    fn noise_and_timeouts_are_not_breaks() {
        let fail = || Err(Problem::no("not on the ledge"));
        let state = |second| {
            let mut answers = [fail(), second].into_iter();
            confirm(|| answers.next()).unwrap().0
        };
        assert_eq!(state(Ok(())), "unstable");
        assert_eq!(state(Err(Problem::no("another fault"))), "unstable");
        assert_eq!(state(Err(Problem::new(Kind::Late, "busy"))), "unchecked");
        assert_eq!(state(fail()), "broken");
    }

    #[test]
    fn unattended_scripts_cannot_write_files_or_open_windows() {
        let allowed = |text: &str| {
            let (options, steps) = suite::read_script(text).unwrap();
            script(&options.into_iter().map(|w| w.text).collect::<Vec<_>>(), &steps).is_ok()
        };
        assert!(allowed("start --scene one --seed 5; bot 5s; expect at_ledge"));
        for bad in ["start --window; step", "repeat 3 { save a }", "if ok { shot a.png }", "call shot file=x.png"] {
            assert!(!allowed(bad), "{bad}");
        }
    }

    #[test]
    fn an_answer_that_is_just_being_written_is_told() {
        let folder = tempfile::tempdir().unwrap();
        let (root, dir) = (folder.path(), folder.path().join(DIR));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(root.join("tests")).unwrap();
        fs::write(root.join(FILE), "").unwrap();
        let id = json!([1, SystemTime::now()]);
        write(&dir.join("build"), &id).unwrap();
        let row = json!({"name":"ledge","check":"ledge.play","state":"broken","detail":"at tick 3"});
        write(&dir.join("answer"), &json!({"id":id,"exe":"","version":0,"rows":[row],"told":{}})).unwrap();
        let held = lock(&dir.join("delivery")).unwrap();
        held.lock().unwrap();
        let mut context = Context::new(root.to_owned(), None, Duration::ZERO);
        context.collect();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                drop(held);
            });
            assert!(tell_at(&mut context, root, true).is_some());
        });
        assert!(tell_at(&mut context, root, true).is_none(), "only once");
        let held = lock(&dir.join("delivery")).unwrap();
        held.lock().unwrap();
        assert!(soon(&dir.join("delivery")).is_none(), "nobody waits for ever");
    }

    #[test]
    fn edit_between_build_and_check_invalidates_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exe = root.join("target/program");
        fs::create_dir(root.join("target")).unwrap();
        fs::create_dir_all(root.join(DIR)).unwrap();
        fs::write(&exe, "").unwrap();
        fs::write(exe.with_extension("d"), "program: main.rs").unwrap();
        let id = json!([123, SystemTime::UNIX_EPOCH]);
        write(&root.join(DIR).join("build"), &id).unwrap();
        fs::write(root.join("main.rs"), "edited").unwrap();
        let version = sources::checked(root, &exe).unwrap().0;
        assert!(current_answer(root, &json!({"exe":exe,"id":id,"version":version})).is_none());
    }
}
