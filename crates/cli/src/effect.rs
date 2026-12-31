//! Compare the last seconds while the new game starts. Only the private copy may be written.
use crate::args::Args;
use crate::compile::Built;
use crate::digest::{self, Marks};
use crate::games::{self, Game};
use crate::out::{Context, PATIENCE};
use crate::problem::{Problem, Result};
use crate::{again, launch, suite};
use agentengine_core::Tick;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::sync::{atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

/// Private invocation of this tool that owns the disposable game.
pub const WORK: &str = "--play-effect";
/// Leave room to keep a late input within a tenth of a second.
const WAIT: Duration = Duration::from_millis(75);
const VALUES: usize = 8;

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    Auto,
    Wait,
    Skip,
}

impl Mode {
    pub fn read(args: &mut Args) -> Result<Self> {
        match (args.flag("--effect"), args.flag("--no-effect")) {
            (false, false) => Ok(Self::Auto),
            (true, false) => Ok(Self::Wait),
            (false, true) => Ok(Self::Skip),
            (true, true) => Err(Problem::usage("choose either `--effect` or `--no-effect`")),
        }
    }
}

/// Both the recording and its playback overlap the launch. Closing the pipe cancels a late playback
/// without waiting for the game's executable, output or exit. The helper reaps it even if this caller exits.
pub fn beside(
    context: &Context,
    built: &Built,
    old: &Game,
    mode: Mode,
    launch: impl FnOnce() -> Result<Game>,
) -> Result<(Game, String)> {
    if mode == Mode::Skip {
        return launch().map(|game| (game, String::new()));
    }
    let wait = if mode == Mode::Wait { context.one(PATIENCE) } else { WAIT };
    let began = Instant::now();
    let started = Pending::start(built, old.entry.pid, wait);
    let remaining = wait.saturating_sub(began.elapsed());
    let game = launch()?;
    let options = old.record.as_ref().map_or(&[][..], |record| &record.build[..]);
    let message = started.and_then(|pending| pending.finish(&built.root, remaining, options)).unwrap_or_else(skipped);
    Ok((game, format!("\n{message}")))
}

fn skipped(problem: Problem) -> String {
    format!("comparison skipped: {}", problem.to_string().trim_start_matches("error: "))
}

struct Pending {
    _pipe: ChildStdin,
    private: Private,
    answer: mpsc::Receiver<String>,
}

impl Pending {
    fn start(built: &Built, pid: u32, wait: Duration) -> Result<Self> {
        let private = Private::new(&built.root)?;
        let own = std::env::current_exe().map_err(|e| Problem::no(e.to_string()))?;
        let mut child = Command::new(&own)
            .current_dir(&built.root)
            .arg(WORK)
            .arg(pid.to_string())
            .arg(wait.as_millis().to_string())
            .arg(&built.exe)
            .arg(&built.name)
            .arg(&private.0)
            .args(built.voice.then_some("voice"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| Problem::file(&own, &e))?;
        let pipe = child.stdin.take().ok_or_else(|| Problem::no("no pipe to the replay"))?;
        let (send, answer) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(out) = child.wait_with_output()
                && out.status.success()
            {
                let _ = send.send(String::from_utf8_lossy(&out.stdout).trim().to_owned());
            }
        });
        Ok(Self { private, answer, _pipe: pipe })
    }

    fn finish(self, root: &Path, wait: Duration, options: &[String]) -> Result<String> {
        match self.answer.recv_timeout(wait) {
            Ok(message) => Ok(message),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(Problem::no("the replay ended without an answer")),
            Err(mpsc::RecvTimeoutError::Timeout) => self.private.late(root, options),
        }
    }
}

/// Keep all outputs away from the user's files, including on errors.
struct Private(PathBuf);

impl Private {
    fn new(root: &Path) -> Result<Self> {
        let folder = root.join(".x/effect");
        if root.join(".x").is_symlink() || folder.is_symlink() {
            return Err(Problem::no("the folder for the comparison is a symbolic link")
                .fix("use an ordinary folder for `.x/effect`"));
        }
        let folder = games::folder(root, "effect")?.join(format!("last-{}-{}", std::process::id(), launch::stamp()));
        fs::create_dir(&folder).map_err(|e| Problem::file(&folder, &e))?;
        Ok(Self(folder))
    }

    fn late(&self, root: &Path, options: &[String]) -> Result<String> {
        let file = self.0.join("last.replay");
        if !file.is_file() || file.is_symlink() {
            return Err(slow());
        }
        // A new game has empty history. Only the original input is kept for a retry.
        let saved = self.0.with_extension("late");
        fs::hard_link(&file, &saved).map_err(|e| Problem::file(&saved, &e))?;
        games::prune_those(&root.join(".x/effect"), "late", 3, |path| {
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else { return false };
            let Some((pid, when)) = stem.strip_prefix("last-").and_then(|rest| rest.split_once('-')) else {
                return false;
            };
            !path.is_symlink()
                && path.is_file()
                && pid.parse::<u32>().is_ok_and(|id| id.to_string() == pid)
                && when.len() == 13
                && when.bytes().all(|byte| byte.is_ascii_digit())
        });
        let name = saved.strip_prefix(root).unwrap_or(&saved).display();
        let mut retry = format!("agentengine -C {} replay --effect {name}", quoted(&root.to_string_lossy()));
        for option in options {
            retry += &format!(" {}", quoted(option));
        }
        Ok(format!("comparison took too long; `{retry}` checks these ticks"))
    }
}

/// A retry can be pasted in a shell in any folder, including one above the game.
fn quoted(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_alphanumeric() || "-_.,/+@".contains(c)) {
        word.to_owned()
    } else if cfg!(windows) {
        format!("'{}'", word.replace('\'', "''"))
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn slow() -> Problem {
    Problem::no("recording the last ticks took too long")
        .fix("use `restart --effect` next time to wait for the recording")
}

/// Private child of `restart`. Never share its connection with the calls to `resume` or `quit`.
pub fn work() -> ExitCode {
    let result = run().unwrap_or_else(skipped);
    let _ = writeln!(std::io::stdout(), "{result}");
    ExitCode::SUCCESS
}

fn run() -> Result<String> {
    let bad = || Problem::usage("incomplete request for the last ticks");
    let mut args = std::env::args_os().skip(2);
    let pid: u32 = args.next().and_then(|s| s.to_str()?.parse().ok()).ok_or_else(bad)?;
    let ms: u64 = args.next().and_then(|s| s.to_str()?.parse().ok()).ok_or_else(bad)?;
    let exe = PathBuf::from(args.next().ok_or_else(bad)?);
    let name = args.next().and_then(|s| s.into_string().ok()).ok_or_else(bad)?;
    let folder = PathBuf::from(args.next().ok_or_else(bad)?);
    let voice = args.next().is_some_and(|word| word == "voice");
    let root = std::env::current_dir().map_err(|e| Problem::no(e.to_string()))?;
    let context = Context::new(root.clone(), None, PATIENCE);
    let stop = context.cancelled.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0]);
        stop.store(true, Ordering::Release);
    });
    let entry = agentengine_remote::entries(&root).into_iter().find(|e| e.pid == pid).ok_or_else(bad)?;
    let mut old = entry.connect()?.ok_or_else(bad)?;
    old.timeout = Duration::from_millis(ms);
    let pending = folder.join("pending");
    context.go_on()?;
    let request = json!({"file": pending, "ms": ms.saturating_sub(10)});
    if let Err(failure) = old.call("effect", request) {
        if old.lost == Some(agentengine_remote::Lost::Silent) {
            return Err(slow());
        }
        if failure.cause.contains("unknown verb") {
            return Err(Problem::no("the old game cannot record its last ticks").fix("update agentengine-game"));
        }
        return Err(failure.into());
    }
    drop(old);
    context.go_on()?;
    // The caller can only take a complete input on timeout.
    let file = folder.join("last.replay");
    fs::hard_link(&pending, &file).map_err(|e| Problem::file(&file, &e))?;
    let output = Private::new(&root)?;
    let built = Built { exe, root, name, warnings: 0, voice };
    compare(&context, &built, &file, &output)
}

/// Read-only even when somebody gives the name of a recording that is a test.
pub fn retry(context: &mut Context, built: &Built, file: &Path) -> Result<()> {
    again::unedited(file)?;
    let private = Private::new(&built.root)?;
    let message = compare(context, built, file, &private)?;
    context.answer(message.lines().map(str::to_owned).collect(), &json!({"effect": message}), "");
    Ok(())
}

fn compare(context: &Context, built: &Built, file: &Path, private: &Private) -> Result<String> {
    context.go_on()?;
    // Verification checks every supplied hash. `--again` alone checks only once a second.
    let (status, out, errors) = suite::played(context, built, file, None)?;
    let played = suite::said(&out).unwrap_or_default();
    if let Some(fault) = played["fault"].as_str() {
        return Err(Problem::no(fault).fix("check the changed step and commands"));
    }
    if !matches!(status.code(), Some(0 | 1)) || played["ok"] != status.success() {
        return Err(suite::ended(status, &errors));
    }
    context.go_on()?;
    let answer = again::play_into(context, built, file, &private.0.join("new.replay")).map_err(|mut problem| {
        // The game may have broken after the first difference, or stopped winning.
        if let Some(tick) = played["differs_at"].as_u64() {
            problem.cause = format!("the state first differs at tick {tick}\n  {}", problem.cause);
        }
        problem
    })?;
    describe(&played, &answer)
}

fn describe(played: &Value, answer: &Value) -> Result<String> {
    if answer["scenes_changed"] == true {
        return Err(Problem::no("the scene files have changed").fix("use `run` to begin with the new scenes"));
    }
    if played["same_twice"] == false {
        return Err(Problem::no("two runs of the new game differ").fix(played["parts"].as_str().unwrap_or_default()));
    }
    let Some(tick) = played["differs_at"].as_u64() else {
        if played["ok"] != true || answer["same"] != true {
            return Err(Problem::no("the replay did not confirm the result").fix("check that two runs agree"));
        }
        return Ok(match played["ticks"].as_u64() {
            Some(n) if n == 5 * u64::from(Tick::RATE) => "the last 5 s play the same".into(),
            Some(1) => "the last tick plays the same".into(),
            Some(n) => format!("the last {n} ticks play the same"),
            None => "the recording plays the same".into(),
        });
    };
    let mut text = format!("the state first differs at tick {tick}");
    if answer["same"] == true {
        text += &format!(", but agrees again at tick {}", played["until"]);
    } else if !answer["before"].is_null() && !answer["after"].is_null() {
        let changes = digest::changes(&answer["before"], &answer["after"], &Marks::read(&answer["marks"]), false);
        if !changes.is_empty() {
            text += &format!("\n  at tick {}", played["until"]);
            for change in changes.iter().take(VALUES) {
                text += &format!("\n  {change}");
            }
            if changes.len() > VALUES {
                text += &format!("\n  and {} more changes", changes.len() - VALUES);
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_tick_and_eight_values_without_noise() {
        let played = json!({"ok": false, "differs_at": 13, "until": 120});
        let state = |n: i32| {
            let mut state = json!({"cache": n, "y": 2.0 + f64::from(n) * 0.000001});
            for i in 1..=10 {
                state[format!("value-{i}")] = n.into();
            }
            state
        };
        let answer = json!({"same": false, "differs_at": 60, "marks": {"memory": ["cache"]},
            "before": state(0), "after": state(1)});
        let report = describe(&played, &answer).unwrap();
        assert!(report.contains("tick 13") && report.contains("2 more changes"), "{report}");
        assert_eq!(report.matches(" -> ").count(), 8);
        assert!(!report.contains("cache") && !report.contains("y:") && !report.contains("--all"), "{report}");
        assert!(describe(&played, &json!({"same": true})).unwrap().contains("agrees again at tick 120"));
    }

    #[test]
    fn only_late_inputs_from_restart_are_pruned() {
        let root = tempfile::tempdir().unwrap();
        let folder = games::folder(root.path(), "effect").unwrap();
        let keep = ["my.replay", "saved.late", "last-1-note.late", "last-2-12.late"];
        for name in keep {
            fs::write(folder.join(name), "user").unwrap();
        }
        for pid in 1..=4 {
            let path = folder.join(format!("last-{pid}-1700000000000"));
            fs::create_dir(&path).unwrap();
            fs::write(path.join("last.replay"), "original").unwrap();
            fs::write(path.join("new.replay"), "changed").unwrap();
            let options = ["--bin", "test", "--features", "sound game"].map(str::to_owned);
            let message = Private(path).late(root.path(), &options).unwrap();
            let command = format!("agentengine -C {} replay --effect", quoted(&root.path().to_string_lossy()));
            assert!(message.contains(&command), "{message}");
            assert!(message.contains("--bin test --features 'sound game'"), "{message}");
        }
        for name in keep {
            assert_eq!(fs::read(folder.join(name)).unwrap(), b"user");
        }
        let kept =
            fs::read_dir(folder).unwrap().flatten().filter(|entry| fs::read(entry.path()).unwrap() == b"original");
        assert_eq!(kept.count(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_retry_in_a_folder_with_an_apostrophe_and_spaces() {
        let path = "test game's files";
        let result = Command::new("sh").args(["-c", &format!("printf %s {}", quoted(path))]).output().unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout, path.as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn refuse_a_symbolic_link_to_other_recordings() {
        let root = tempfile::tempdir().unwrap();
        let folder = games::folder(root.path(), "recordings").unwrap();
        std::os::unix::fs::symlink(&folder, root.path().join(".x/effect")).unwrap();
        assert!(Private::new(root.path()).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let file = folder.join("marked.replay");
        let link = crate::play::edited(&file);
        std::os::unix::fs::symlink("missing", link).unwrap();
        assert!(again::unedited(&file).is_err());
    }

    #[test]
    fn never_report_success_on_incomplete_or_incompatible_answers() {
        let ok = json!({"ok": true, "ticks": 300});
        assert!(describe(&ok, &Value::Null).is_err());
        let same = json!({"same": true});
        assert!(describe(&Value::Null, &same).is_err());
        assert!(describe(&ok, &json!({"same": true, "scenes_changed": true})).is_err());
        assert_eq!(describe(&ok, &same).unwrap(), "the last 5 s play the same");
        let mut words = Args::new("restart", vec!["--no-effect".into(), "--effect".into()]);
        assert!(Mode::read(&mut words).is_err());
    }
}
