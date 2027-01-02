//! `rounds`: where the time of whoever makes a game went, and the mistakes.
//!
//! Each call in a game leaves a line in its `.x/rounds.jsonl`: when, how long, which command, its exit code, the size of
//! the answer and the kind of error. Only words of this program are in it, as nobody can tell which of a game or of a call
//! are private. It is never sent anywhere. Nobody may notice this: a line that cannot be written is left out.
use crate::args::{Args, duration};
use crate::games::ago;
use crate::out::{self, Context};
use crate::problem::{Kind, Problem, Result};
use crate::show;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NOW: &str = "rounds.jsonl";
const BEFORE: &str = "rounds.old.jsonl";
/// A file of this size makes room for the next, so both together hold some thousand calls.
const LARGE: u64 = 256 * 1024;
/// The kinds of errors that are worth telling apart: what stands in the message, and what the line says. The first that
/// fits counts. All others are told by their exit code.
const KINDS: &[(&str, &str)] = &[
    ("cancelled", "cancelled"),
    ("no component, type, field or function is called", "no type, field or function of this name"),
    ("has no part", "no part of this name"),
    ("has no option", "no option of this name"),
    ("there is no command", "no command of this name"),
    ("there is no step", "no step of this name"),
    ("there is no entity", "no entity of this name"),
    ("there is no widget", "no widget of this name"),
    ("there is no picture", "no picture of this name"),
    ("there is no type", "no type of this name"),
    ("there is no piece", "no piece of this name"),
    ("no recipe is about", "no recipe is about it"),
    ("only a game that runs can tell", "only a game that runs can tell it"),
    ("games run here", "several games run here"),
    ("in the files of the game", "mistakes in the files of the game"),
    (" failed; ", "tests failed"),
    ("does not agree", "a recording does not agree"),
    ("did not come true", "it did not come true in time"),
    ("expected ", "something else was expected"),
    ("does not know what to do with", "words that the command does not know"),
    ("do not go together", "options that do not go together"),
    ("cannot take a quiet turn", "no quiet turn"),
    ("GB are free", "the disk is nearly full"),
    ("panicked", "the game panicked"),
];
/// After a pause as long as this, in milliseconds, somebody begins anew. It counts for nobody's time.
const PAUSE: u64 = 30 * 60 * 1000;
/// So many commands, errors and slow calls are told without `--all`.
const MOST: usize = 8;

/// One call, from its beginning.
pub struct Round {
    began: Instant,
    at: u64,
}

impl Round {
    pub fn begin() -> Self {
        Self { began: Instant::now(), at: now() }
    }

    pub fn end(&self, folder: &Path, command: &str, answer: Answer<'_>) {
        let code = answer.problem.map_or(answer.code, |problem| problem.kind as i32);
        let mut line = json!({"at": self.at, "ms": self.began.elapsed().as_millis() as u64, "command": known(command),
            "code": code});
        if let Some(bytes) = answer.bytes {
            line["bytes"] = bytes.into();
        }
        if answer.pictures > 0 {
            line["pictures"] = answer.pictures.into();
        }
        match answer.problem {
            // It goes on, and `wait` is the next call.
            Some(problem) if problem.is_told() && problem.kind == Kind::Late => {}
            Some(problem) => line["error"] = kind(problem).into(),
            None if code != 0 => line["error"] = format!("exit code {code}").into(),
            None => {}
        }
        write(folder, &line);
    }
}

/// What came of a call.
#[derive(Default)]
pub struct Answer<'a> {
    pub problem: Option<&'a Problem>,
    /// Of another program, as with `turn`.
    pub code: i32,
    /// Nobody knows what another program has printed.
    pub bytes: Option<u64>,
    pub pictures: usize,
}

/// The same for a call that somebody has killed, told by the process that did its work. It has no exit code.
pub fn killed(folder: &Path, command: &str, age: Duration, bytes: u64) {
    let ms = age.as_millis() as u64;
    let error = "killed before its answer";
    let line = json!({"at": now().saturating_sub(ms), "ms": ms, "command": known(command), "bytes": bytes,
        "error": error});
    write(folder, &line);
}

fn now() -> u64 {
    crate::launch::stamp() as u64
}

/// A new game has no whole `.x` yet. Somebody who reads its log wants the beginning too.
pub fn begin(game: &Path) {
    if is_on() && !game.join(".x").is_symlink() {
        let _ = crate::games::folder(game, "log");
    }
}

fn is_on() -> bool {
    std::env::var_os("AGENTENGINE_ROUNDS").is_none_or(|value| value != "off")
}

/// The `.x` of the nearest game above, and of no other project. Git has to leave out what lies in it.
fn place(folder: &Path) -> Option<PathBuf> {
    // `-C ../other` is not below this folder.
    let folder = fs::canonicalize(folder).ok()?;
    for above in folder.ancestors() {
        let x = above.join(".x");
        if is(&x, fs::FileType::is_dir) {
            let ignored = fs::read_to_string(x.join(".gitignore")).unwrap_or_default();
            return ignored.lines().any(|line| line.trim() == "*").then_some(x);
        }
        if above.join(".git").exists() {
            break;
        }
    }
    None
}

/// What it is itself. A link could lead out of the game.
fn is(path: &Path, what: fn(&fs::FileType) -> bool) -> bool {
    path.symlink_metadata().is_ok_and(|data| what(&data.file_type()))
}

/// What is no command could be anything.
fn known(command: &str) -> &str {
    let name = match command.trim_start_matches('-') {
        "h" => "help",
        name => name,
    };
    let names = || crate::COMMANDS.iter().chain(crate::step::NAMES).chain(&["version", "build"]);
    names().find(|known| **known == name).unwrap_or(&"?")
}

/// So that the same mistake with another name counts as the same.
fn kind(problem: &Problem) -> &'static str {
    let line = problem.cause.lines().next().unwrap_or_default();
    // What was typed stands between these, and could hold any of the words.
    let line = line.split('`').step_by(2).collect::<Vec<_>>().join("`");
    let known = KINDS.iter().find(|(part, _)| line.contains(part)).map(|(_, told)| *told);
    known.unwrap_or(match problem.kind {
        Kind::No => "refused, failed or different",
        Kind::Usage => "wrong usage",
        Kind::NoGame => "no game runs, or it is not clear which",
        Kind::Lost => "the game crashed, ended or is stuck",
        Kind::Build => "it does not compile",
        Kind::Late => "the time was over",
    })
}

/// All at once and only ever at the end, so calls side by side do not mix their lines.
fn write(folder: &Path, line: &Value) {
    if !is_on() {
        return;
    }
    let Some(x) = place(folder) else { return };
    let (path, before) = (x.join(NOW), x.join(BEFORE));
    let size = || path.symlink_metadata().map_or(0, |data| data.len());
    // With one look, as somebody can make room between two.
    let is_ours = |path: &Path| path.symlink_metadata().map_or(true, |data| data.is_file());
    // Windows locks only what can be read.
    let open = || File::options().create(true).read(true).append(true).open(&path).ok().filter(|_| is_ours(&path));
    if !is_ours(&path) {
        return;
    }
    let Some(mut file) = open() else { return };
    // Of two who find it full, the second finds the next file there, which is small.
    if size() > LARGE && file.try_lock().is_ok() && size() > LARGE && is_ours(&before) {
        let _ = fs::rename(&path, before);
        let Some(next) = open() else { return };
        file = next;
    }
    // Nobody could make room.
    if size() > 2 * LARGE {
        return;
    }
    let line = format!("{line}\n");
    for _ in 0..3 {
        // On Windows it fails while another one holds the lock, which is for a moment.
        if file.write_all(line.as_bytes()).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// One line that was read again.
struct Call {
    at: u64,
    ms: u64,
    command: String,
    /// `None` if it was killed.
    code: Option<i64>,
    /// `None` if nobody knows.
    bytes: Option<u64>,
    error: Option<String>,
}

impl Call {
    fn read(line: &str) -> Option<Self> {
        // After a line that was cut off by a full disk the next one is in the same.
        let value: Value = serde_json::from_str(&line[line.rfind("{\"at\":")?..]).ok()?;
        // So large that no sum of them is too large, whatever stands in the file.
        let number = |name: &str| value[name].as_u64().map(|number| number.min(1 << 48));
        Some(Self {
            at: number("at")?,
            ms: number("ms")?,
            command: value["command"].as_str()?.to_owned(),
            code: value["code"].as_i64(),
            bytes: number("bytes"),
            error: value["error"].as_str().map(str::to_owned),
        })
    }
    fn end(&self) -> u64 {
        self.at.saturating_add(self.ms)
    }
}

/// The calls in this `.x`, in the order in which they began.
fn read(x: &Path) -> Vec<Call> {
    let text = [BEFORE, NOW].map(|name| {
        let (path, mut bytes) = (x.join(name), Vec::new());
        if is(&path, fs::FileType::is_file)
            && let Ok(file) = File::open(path)
        {
            let _ = file.take(3 * LARGE).read_to_end(&mut bytes);
        }
        bytes
    });
    let mut calls: Vec<Call> = text
        .iter()
        .flat_map(|text| String::from_utf8_lossy(text).lines().filter_map(Call::read).collect::<Vec<_>>())
        .collect();
    calls.sort_by_key(|call| call.at);
    calls
}

/// Where each stretch of work without a long pause begins.
fn stretches(calls: &[Call]) -> Vec<usize> {
    let mut last = 0;
    let mut begins = Vec::new();
    for (i, call) in calls.iter().enumerate() {
        if i == 0 || call.at > last + PAUSE {
            begins.push(i);
        }
        last = last.max(call.end());
    }
    begins
}

/// How long it took from the first call to the last without the long pauses, and for how much of it a call was at work.
/// Those side by side count once.
fn times(calls: &[Call]) -> (u64, u64) {
    let (mut whole, mut busy, mut last) = (0, 0, None);
    for call in calls {
        let from = last.unwrap_or(call.at);
        let pause = call.at.saturating_sub(from);
        whole += if pause > PAUSE { 0 } else { pause };
        let more = call.end().saturating_sub(from.max(call.at));
        (whole, busy) = (whole + more, busy + more);
        last = Some(from.max(call.end()));
    }
    (whole, busy)
}

#[derive(Default)]
struct Sum {
    calls: u64,
    ms: u64,
    bytes: u64,
    /// So many of the calls do not know how much they said.
    silent: u64,
    errors: u64,
}

impl Sum {
    /// Half of the answer would be wrong.
    fn text(&self) -> Option<u64> {
        (self.silent == 0).then_some(self.bytes)
    }
}

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let since = args.text("--since")?.map(|text| duration(&text)).transpose()?;
    args.end()?;
    let Some(x) = place(&context.folder) else {
        return Err(Problem::no("no calls were kept here").fix("call it in the folder of a game that has run"));
    };
    let mut calls = read(&x);
    let first = match since {
        Some(since) => {
            let from = now().saturating_sub(since.as_millis() as u64);
            calls.iter().position(|call| call.at >= from).unwrap_or(calls.len())
        }
        None => stretches(&calls).last().copied().unwrap_or(0),
    };
    let calls = calls.split_off(first);
    if calls.is_empty() {
        context.answer(vec!["no calls were kept of that time".into()], &json!({"calls": 0, "earlier": first}), "");
        return Ok(());
    }
    let most = if context.most == usize::MAX || context.json { usize::MAX } else { MOST };
    let (text, value) = tell(&calls, first, most);
    context.answer(text, &value, "`--all`");
    Ok(())
}

fn tell(calls: &[Call], earlier: usize, most: usize) -> (Vec<String>, Value) {
    let (whole, busy) = times(calls);
    let mut commands: BTreeMap<&str, Sum> = BTreeMap::new();
    let mut errors: BTreeMap<&str, (u64, Vec<&str>)> = BTreeMap::new();
    for call in calls {
        let sum = commands.entry(&call.command).or_default();
        (sum.calls, sum.ms) = (sum.calls + 1, sum.ms + call.ms);
        sum.bytes += call.bytes.unwrap_or(0);
        sum.silent += u64::from(call.bytes.is_none());
        if let Some(error) = &call.error {
            sum.errors += 1;
            let (count, by) = errors.entry(error).or_default();
            *count += 1;
            if !by.contains(&call.command.as_str()) {
                by.push(&call.command);
            }
        }
    }
    let mut commands: Vec<(&str, Sum)> = commands.into_iter().collect();
    commands.sort_by_key(|(_, sum)| std::cmp::Reverse(sum.ms));
    let mut errors: Vec<_> = errors.into_iter().collect();
    errors.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let mut slow: Vec<&Call> = calls.iter().filter(|call| call.ms >= 1000).collect();
    slow.sort_by_key(|call| std::cmp::Reverse(call.ms));
    let wrong: u64 = errors.iter().map(|(_, (count, _))| count).sum();
    let share = |part: u64, of: u64| format!("{} %", (100 * part + of / 2) / of.max(1));

    let before = match earlier {
        0 => String::new(),
        count => format!(". {count} earlier ones: --since 24h"),
    };
    let mut text = vec![
        format!("{} calls in {}{before}", calls.len(), time(whole)),
        format!("  {:>4}  {}  in these calls", share(busy, whole), time(busy)),
        format!(
            "  {:>4}  {}  between them: thinking, writing, other programs",
            share(whole - busy, whole),
            time(whole - busy)
        ),
        String::new(),
    ];
    let mut rest = Sum::default();
    for (_, sum) in commands.iter().skip(most) {
        rest = Sum {
            calls: rest.calls + sum.calls,
            ms: rest.ms + sum.ms,
            bytes: rest.bytes + sum.bytes,
            silent: rest.silent + sum.silent,
            errors: rest.errors + sum.errors,
        };
    }
    let row = |name: &str, sum: &Sum| {
        vec![
            name.to_owned(),
            sum.calls.to_string(),
            time(sum.ms),
            sum.text().map_or_else(|| "?".into(), size),
            sum.errors.to_string(),
        ]
    };
    let mut rows: Vec<_> = commands.iter().take(most).map(|(name, sum)| row(name, sum)).collect();
    rows.extend((rest.calls > 0).then(|| row("others", &rest)));
    text.extend(show::table(&["command", "calls", "time", "text", "errors"], &rows));
    if wrong > 0 {
        text.push(format!("\nerrors, {wrong} of {} calls:", calls.len()));
        text.extend(
            errors.iter().take(most).map(|(error, (count, by))| format!("  {count:>3}  {error}  ({})", by.join(", "))),
        );
        text.extend((errors.len() > most).then(|| format!("  and {} other kinds: --all", errors.len() - most)));
    }
    if !slow.is_empty() {
        let began = |call: &Call| ago(now().saturating_sub(call.at) / 1000);
        text.push("\nslowest:".into());
        text.extend(
            slow.iter()
                .take(most.min(5))
                .map(|call| format!("  {:>8}  {}, {} ago", time(call.ms), call.command, began(call))),
        );
    }
    let value = json!({
        "calls": calls.len(), "earlier": earlier, "seconds": whole as f64 / 1000., "in_calls": busy as f64 / 1000.,
        "commands": commands.iter().map(|(name, sum)| json!({"command": name, "calls": sum.calls,
            "seconds": sum.ms as f64 / 1000., "bytes": sum.text(), "errors": sum.errors})).collect::<Vec<_>>(),
        "errors": errors.iter().map(|(error, (count, by))| json!({"error": error, "count": count, "commands": by}))
            .collect::<Vec<_>>(),
        "slowest": slow.iter().take(5).map(|call| json!({"at": call.at, "command": call.command,
            "seconds": call.ms as f64 / 1000., "code": call.code})).collect::<Vec<_>>(),
    });
    (text, value)
}

fn time(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        1000..120_000 => format!("{:.1} s", ms as f64 / 1000.),
        _ => format!("{:.1} min", ms as f64 / 60_000.),
    }
}
fn size(bytes: u64) -> String {
    if bytes < 1000 { format!("{bytes} B") } else { format!("{:.1} kB", bytes as f64 / 1000.) }
}

/// What this process has printed.
pub fn said() -> u64 {
    out::SAID.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_of_an_error_holds_only_words_of_this_program() {
        for (problem, expected) in [
            (Problem::no("no component, type, field or function is called `hunter2`"), KINDS[1].1),
            (Problem::new(Kind::NoGame, "no game runs: it panicked after tick 5: hunter2"), "the game panicked"),
            (Problem::new(Kind::NoGame, "no game runs in /home/hunter2"), "no game runs, or it is not clear which"),
            (Problem::usage("there is no command `panicked`"), "no command of this name"),
            (Problem::usage("`has no part`"), "wrong usage"),
            (Problem::told(Kind::Build), "it does not compile"),
        ] {
            assert_eq!(kind(&problem), expected);
        }
        assert_eq!(
            ["restart", "state", "--help", "-h", "hunter2"].map(known),
            ["restart", "state", "help", "help", "?"]
        );
    }

    #[test]
    fn only_a_folder_that_git_leaves_out_gets_a_log() {
        let game = tempfile::tempdir().unwrap();
        let x = game.path().join(".x");
        // `new` has noted something there before it is done.
        fs::create_dir_all(x.join("tool")).unwrap();
        assert!(place(game.path()).is_none());
        begin(game.path());
        assert!(place(game.path()).is_some());
        fs::write(x.join(".gitignore"), "*.log\n").unwrap();
        assert!(place(game.path()).is_none());
    }

    fn call(at: u64, ms: u64, command: &str, code: u64) -> Call {
        let mut line = json!({"at": at, "ms": ms, "command": command, "code": code, "bytes": 1500});
        if ![0, 6].contains(&code) {
            line["error"] = format!("exit code {code}").into();
        }
        Call::read(&line.to_string()).unwrap()
    }

    #[test]
    fn calls_side_by_side_and_long_pauses_do_not_count_twice() {
        let minute = 60_000;
        let calls = [
            call(0, minute, "run", 6),
            call(minute / 2, minute, "describe", 0),
            call(minute, 10, "state", 1),
            call(3 * minute, minute, "restart", 5),
            call(90 * minute, minute, "state", 0),
        ];
        assert_eq!(times(&calls[..4]), (4 * minute, 5 * minute / 2));
        assert_eq!(times(&calls), (5 * minute, 7 * minute / 2));
        assert_eq!(stretches(&calls), [0, 4]);
        // A build that outlasts the pause is none.
        assert_eq!(stretches(&[call(0, 50 * minute, "test", 0), call(51 * minute, 1, "state", 0)]), [0]);
        let (text, value) = tell(&calls, 3, 2);
        let text = text.join("\n");
        for part in [
            "5 calls in 5.0 min. 3 earlier ones",
            "70 %  3.5 min  in these calls",
            "30 %  90.0 s  between them",
            "others    2      2.0 min",
            "errors, 2 of 5 calls:",
            "1  exit code 5  (restart)",
            "60.0 s  run",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        // Nonsense in the file is no reason to panic.
        let huge = format!("{{\"at\":{0},\"ms\":{0},\"command\":\"turn\",\"code\":0}}", u64::MAX);
        let text = tell(&[Call::read(&huge).unwrap(), Call::read(&huge).unwrap()], 0, 8).0.join("\n");
        assert!(text.contains("  ?  "), "{text}");
        // One of two sizes is no sum, and a crash on Windows has a code below zero.
        let crash = r#"{"at":9,"ms":1200,"command":"turn","code":-1073741819,"bytes":6}"#;
        let (_, sum) = tell(&[Call::read(&huge).unwrap(), Call::read(crash).unwrap()], 0, 8);
        assert!(sum["commands"][0]["bytes"].is_null() && sum["slowest"][1]["code"] == -1_073_741_819, "{sum}");
        assert_eq!(value["in_calls"], 210.);
        assert_eq!(value["commands"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn it_stays_small_and_whole_with_many_who_write() {
        let folder = tempfile::tempdir().unwrap();
        let x = folder.path().join(".x");
        crate::games::folder(folder.path(), "log").unwrap();
        // Somebody was cut off in the middle of a line.
        fs::write(x.join(NOW), "{\"at\":1,\"ms\":2,\"comm").unwrap();
        let inside = folder.path().join("src");
        fs::create_dir(&inside).unwrap();
        let each = 600;
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..each {
                        Round::begin().end(&inside, "state", Answer { bytes: Some(7), ..Answer::default() });
                    }
                });
            }
        });
        assert_eq!(read(&x).len(), 8 * each);
        let problem = Problem::usage("x".repeat(5000)).fix("y".repeat(5000));
        for _ in 0..5000 {
            Round::begin().end(&inside, "state", Answer { problem: Some(&problem), ..Answer::default() });
        }
        let size = |name: &str| x.join(name).metadata().unwrap().len();
        assert!(size(NOW) + size(BEFORE) < 2 * LARGE + 1000 && size(BEFORE) > LARGE);
        assert_eq!(read(&x).last().unwrap().error.as_deref(), Some("wrong usage"));
        // If nothing can make room it stays as it is, and nobody follows a link.
        fs::remove_file(x.join(BEFORE)).unwrap();
        fs::create_dir(x.join(BEFORE)).unwrap();
        fs::write(x.join(NOW), vec![b' '; 2 * LARGE as usize + 1]).unwrap();
        Round::begin().end(&inside, "state", Answer::default());
        assert_eq!(size(NOW), 2 * LARGE + 1);
        // Later it can.
        fs::remove_dir(x.join(BEFORE)).unwrap();
        Round::begin().end(&inside, "state", Answer::default());
        assert!(size(BEFORE) > LARGE && read(&x).len() == 1);
        #[cfg(unix)]
        {
            let other = folder.path().join("other");
            fs::write(&other, "").unwrap();
            fs::remove_file(x.join(NOW)).unwrap();
            std::os::unix::fs::symlink(&other, x.join(NOW)).unwrap();
            Round::begin().end(&inside, "state", Answer::default());
            assert_eq!(fs::read(&other).unwrap(), b"");
        }
        // Beside a game it leaves nothing.
        let other = tempfile::tempdir().unwrap();
        Round::begin().end(other.path(), "state", Answer::default());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
