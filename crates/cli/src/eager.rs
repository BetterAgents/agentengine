//! A save starts the next build, as long as a game is alive. Everything here is optional. A missing
//! lock, a late notification or an interrupted process must leave the ordinary foreground build usable.
mod sources;
#[cfg(target_os = "macos")]
mod warm;

use crate::compile::{self, Output};
use crate::games::{Game, Record};
use crate::out::{Context, LONG};
use crate::problem::{Problem, Result};
use crate::{ahead, launch, process};
use serde_json::{Value, json};
use sources::Sources;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant, SystemTime};

pub const WORK: &str = "--eager";
const QUIET: Duration = Duration::from_millis(200);
const FOLDER: &str = ".x/eager";

fn enabled() -> bool {
    !std::env::var_os("AGENTENGINE_EAGER").is_some_and(|value| value == "off")
}

fn lock(path: &Path) -> Option<File> {
    File::options().read(true).write(true).create(true).truncate(false).open(path).ok()
}

fn busy(path: &Path) -> bool {
    File::open(path).is_ok_and(|file| matches!(file.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

/// The note appears whole. A process never moves another one's unfinished file into place.
fn write(path: &Path, value: &Value) -> Option<()> {
    let next = path.with_extension(std::process::id().to_string());
    fs::write(&next, value.to_string()).ok()?;
    fs::rename(&next, path).ok()
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// A replacement is ready before the previous game ends. Prefer the newest successful start when
/// several games share a folder. The lock, unlike a process number, cannot outlive a killed watcher.
pub fn begin(game: &Game) {
    let dir = game.root.join(FOLDER);
    if !enabled() {
        let _ = fs::remove_file(dir.join("game"));
        return;
    }
    let target = dir.join("game");
    let settings = sources::environment();
    let active = busy(&dir.join("watch"));
    let same = read(&target).is_some_and(|old| old["settings"] == settings);
    let game_note = json!({"pid":game.entry.pid, "settings":settings});
    if fs::create_dir_all(&dir).is_err() || write(&target, &game_note).is_none() || active && same {
        return;
    }
    // A watcher inherits its environment. Hand over when the user changes how to build.
    let words: &[&str] = if active { &[WORK, "replace"] } else { &[WORK] };
    if let Ok(own) = std::env::current_exe()
        && let Some(mut child) = process::behind(&own, words, &game.root)
    {
        std::thread::spawn(move || child.wait());
    }
}

/// The watcher starts a short-lived worker for each build. The worker itself owns cargo and can end
/// its whole process group even if someone kills the watcher. No process ends a pid read from a file.
pub fn work(job: Option<String>) {
    if enabled()
        && let Ok(root) = std::env::current_dir()
    {
        match job.as_deref() {
            None => watch(&root, false),
            Some("replace") => watch(&root, true),
            Some(id) => build(&root, id),
        };
    }
}

/// Never connect to a game to check that it is there. That would keep it alive forever.
fn running(root: &Path, verify: bool) -> Option<Record> {
    let note = read(&root.join(FOLDER).join("game"))?;
    if note["settings"] != sources::environment() {
        return None;
    }
    let preferred = note["pid"].as_u64()?;
    let mut entries = agentengine_remote::entries(root);
    entries.sort_by_key(|entry| (u64::from(entry.pid) == preferred, entry.started));
    entries
        .into_iter()
        .rev()
        .filter_map(|entry| Record::read(root, entry.pid))
        .find(|game| !verify || process::is_program(game.pid, &game.exe))
}

fn watch(root: &Path, replace: bool) -> Option<()> {
    let dir = root.join(FOLDER);
    let watcher = lock(&dir.join("watch"))?;
    let began = Instant::now();
    while let Err(error) = watcher.try_lock() {
        if !replace || began.elapsed() > Duration::from_secs(5) || !matches!(error, fs::TryLockError::WouldBlock) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Forget interrupted work before this watcher can say anything about it.
    let clear = || {
        for name in ["job", "pid", "answer"] {
            let _ = fs::remove_file(dir.join(name));
        }
    };
    clear();
    let result = follow(root, &dir);
    clear();
    result
}

fn follow(root: &Path, dir: &Path) -> Option<()> {
    let game = running(root, true)?;
    let launched = Record::file(root, game.pid).metadata().ok()?.modified().ok()?;
    let (send, changes) = sync_channel(1);
    let mut sources = Sources::read(root).ok()?;
    let mut notify = sources.watch(send.clone())?;
    // An edit may already have arrived while the operating system was setting up the watches.
    let mut pending = Some(Instant::now() + QUIET);
    let mut needed = sources.newest > launched;
    let mut checked = Instant::now();
    let mut next = checked + Duration::from_secs(1);
    let front = dir.join("front");
    let job = dir.join("job");
    write(&dir.join("pid"), &json!(std::process::id()))?;
    loop {
        let wait = pending.map_or(next, |time| time.min(next)).saturating_duration_since(Instant::now());
        if changes.recv_timeout(wait).is_ok() {
            pending = Some(Instant::now() + QUIET);
        }
        let now = Instant::now();
        let ready = pending.is_some_and(|time| now >= time);
        if !ready && now < next {
            continue;
        }
        // Even a continuous stream of events cannot keep the watcher alive after its game has gone.
        next = now + Duration::from_secs(1);
        let verify = checked.elapsed() >= Duration::from_secs(5) || ready;
        let Some(game) = running(root, verify) else { break };
        if verify {
            checked = now;
        }
        if !ready {
            continue;
        }
        pending = None;
        let Ok(now) = Sources::read(root) else { continue };
        if !now.same_folders(&sources) {
            notify = now.watch(send.clone())?;
        }
        needed |= sources.version != now.version;
        sources = now;
        if !needed {
            continue;
        }
        let _ = fs::remove_file(&job);
        let _ = fs::remove_file(dir.join("answer"));
        let guard = lock(&front)?;
        let building = busy(&dir.join("worker"));
        if guard.try_lock().is_err() || building {
            // An immediate foreground build already includes this save. A later edit or an edit
            // during a spare build needs a new turn once the old one lets go.
            let since = guard.metadata().and_then(|m| m.modified()).unwrap_or(launched);
            needed = sources.newest > since || building;
            if needed {
                pending = Some(Instant::now() + QUIET);
            }
            continue;
        }
        ahead::end_first(root);
        let id = format!("{}-{}", std::process::id(), launch::stamp());
        let request = json!({"id": id, "version": sources.version, "args": game.build});
        write(&job, &request)?;
        // Inherit the watcher's low priority and closed pipes. Calling nice again would lower it twice.
        let own = std::env::current_exe().ok()?;
        let mut child = std::process::Command::new(own).args([WORK, &id]).spawn().ok()?;
        std::thread::spawn(move || child.wait());
        needed = false;
    }
    let _ = fs::remove_file(job);
    drop(notify);
    Some(())
}

fn build(root: &Path, id: &str) -> Option<()> {
    let dir = root.join(FOLDER);
    let worker = lock(&dir.join("worker"))?;
    worker.try_lock().ok()?;
    let file = dir.join("job");
    let job = read(&file)?;
    let active = || busy(&dir.join("watch")) && read(&file).is_some_and(|request| request["id"] == id);
    if job["id"] != id || !active() {
        return None;
    }
    let game = running(root, false)?;
    if job["args"] != json!(game.build) {
        return None;
    }
    let mut args = vec!["build"];
    args.extend(game.build.iter().map(String::as_str));
    let context = Context::new(root.to_owned(), None, LONG);
    let mut output = compile::run(&context, &args, Some(&active)).ok()?;
    if !active() || job["version"] != Sources::read(root).ok()?.version {
        return None;
    }
    let mut exe = None;
    if output.success {
        let programs: Vec<_> = output.messages.iter().filter_map(compile::program).collect();
        let [built] = &programs[..] else { return None };
        exe = Some(sources::executable(&built.exe)?);
        #[cfg(target_os = "macos")]
        warm::prepare(built, &output, &active);
    }
    // Cargo lists every crate. Only the program and the diagnostics belong to the answer.
    output.messages.retain(|m| m["reason"] == "compiler-message" || compile::program(m).is_some());
    if active() {
        let answer = json!({"id": id, "success": output.success, "messages": output.messages, "errors": output.errors, "exe": exe});
        write(&dir.join("answer"), &answer)?;
    }
    Some(())
}

/// Many foreground commands may run together, including commands inside a turn.
pub struct Foreground {
    root: PathBuf,
    held: File,
}

/// Do not let another Cargo package below the game use its program or interrupt its work.
fn game_folder(folder: &Path) -> Option<&Path> {
    let root = folder.ancestors().find(|dir| dir.join("Cargo.toml").is_file() || dir.join(FOLDER).is_dir())?;
    root.join(FOLDER).is_dir().then_some(root)
}

pub fn foreground(folder: &Path) -> Option<Foreground> {
    let root = game_folder(folder)?.to_owned();
    let dir = root.join(FOLDER);
    if !enabled() {
        let _ = fs::remove_file(dir.join("game"));
    }
    let held = lock(&dir.join("front"))?;
    let began = Instant::now();
    while let Err(error) = held.try_lock_shared() {
        if !matches!(error, fs::TryLockError::WouldBlock) || began.elapsed() > QUIET {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(Foreground { root, held })
}

impl Foreground {
    pub fn cancel(&self) {
        let _ = self.held.set_modified(SystemTime::now());
        let _ = fs::remove_file(self.root.join(FOLDER).join("job"));
    }

    pub fn take(&self, context: &Context, args: &[&str]) -> Result<Option<Output>> {
        let dir = self.root.join(FOLDER);
        let job = read(&dir.join("job"));
        let same = |job: &Value| {
            enabled()
                && context.folder == self.root
                && args.first() == Some(&"build")
                && job["args"] == json!(&args[1..])
        };
        let output = match job.filter(same) {
            Some(job) => self.wait(context, &dir, &job),
            None => Ok(None),
        };
        self.cancel();
        output
    }

    fn wait(&self, context: &Context, dir: &Path, job: &Value) -> Result<Option<Output>> {
        let began = Instant::now();
        let mut checked = None;
        loop {
            context.go_on()?;
            if let Some(output) = answer(dir, job) {
                if output.success {
                    return Ok(current(&self.root, job).then_some(output));
                }
                return failure(&self.root).map_or(Ok(None), Err);
            }
            // Check before the first wait, then rely on the watcher to cancel for an edit. Look
            // again every second in case the notification was lost, and always before returning.
            if checked.is_none_or(|time: Instant| time.elapsed() >= Duration::from_secs(1)) {
                if !current(&self.root, job) {
                    return Ok(None);
                }
                checked = Some(Instant::now());
            }
            if !busy(&dir.join("watch"))
                || !dir.join("job").exists()
                || context.left().is_zero()
                || began.elapsed() > Duration::from_secs(1) && !busy(&dir.join("worker"))
            {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}

fn current(root: &Path, job: &Value) -> bool {
    let dir = root.join(FOLDER);
    busy(&dir.join("watch"))
        && running(root, false).is_some_and(|game| job["args"] == json!(game.build))
        && Sources::read(root).is_ok_and(|now| job["version"] == now.version)
        && read(&dir.join("job")).as_ref() == Some(job)
}

fn answer(dir: &Path, job: &Value) -> Option<Output> {
    let mut value = read(&dir.join("answer"))?;
    if value["id"] != job["id"] {
        return None;
    }
    let success = value["success"].as_bool()?;
    let messages = std::mem::take(value["messages"].as_array_mut()?);
    if success {
        let program = messages.iter().find_map(compile::program)?;
        if value["exe"] != sources::executable(&program.exe)? {
            return None;
        }
    }
    Some(Output { success, messages, errors: value["errors"].as_str()?.to_owned(), text: String::new() })
}

/// The compiler errors for this edit, if the watcher has them already. A hook may ask without
/// consuming the result that the next build will use.
pub fn failure(folder: &Path) -> Option<Problem> {
    let root = game_folder(folder)?;
    let dir = root.join(FOLDER);
    let job = read(&dir.join("job"))?;
    let output = answer(&dir, &job)?;
    if !enabled() || output.success || !current(root, &job) {
        return None;
    }
    Some(compile::failed(&output, &compile::diagnostics(&output.messages)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_or_a_dead_watcher_puts_the_error_out_of_date_immediately() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let dir = root.join(FOLDER);
        for path in [".x/eager", ".x/run", ".x/tool", "src"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        let pid = std::process::id();
        let record = Record {
            pid,
            exe: std::env::current_exe().unwrap(),
            log: root.join(".x/log/test.log"),
            ..Record::default()
        };
        record.write(root).unwrap();
        write(
            &root.join(".x/run/test.json"),
            &json!({"pid":pid, "name":"test", "port":1, "token":"", "started":0, "build":""}),
        )
        .unwrap();
        write(&dir.join("game"), &json!({"pid":pid, "settings":sources::environment()})).unwrap();
        let watcher = lock(&dir.join("watch")).unwrap();
        watcher.try_lock().unwrap();
        let version = Sources::read(root).unwrap().version;
        write(&dir.join("job"), &json!({"id":"one", "version":version, "args":[]})).unwrap();
        write(&dir.join("answer"), &json!({"id":"one", "success":false, "messages":[], "errors":"error: bad file"}))
            .unwrap();
        assert_eq!(failure(root).unwrap().cause, "bad file");
        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("Cargo.toml"), "").unwrap();
        assert!(foreground(&nested).is_none());
        assert!(failure(&nested).is_none());
        assert!(failure(root).is_some());
        // Another test can fork while this file is open. Release the lock even before that child execs.
        watcher.unlock().unwrap();
        assert!(failure(root).is_none());
        watcher.try_lock().unwrap();
        fs::write(root.join("src/main.rs"), "fixed").unwrap();
        assert!(failure(root).is_none());
        let context = Context::new(root.to_owned(), None, LONG);
        assert!(foreground(root).unwrap().take(&context, &["build"]).unwrap().is_none());
        assert!(!dir.join("job").exists());
    }
}
