//! `rounds`: where the time of whoever makes a game went, and the mistakes.
//!
//! Each call in a game leaves a line in its `.x/rounds.jsonl`: when, how long, which command, its exit code, the size of
//! the answer and the kind of error. Nothing of what was typed is in it, and it is never sent anywhere. Nobody may
//! notice this: a line that cannot be written is left out, and a call waits for none.
use crate::args::{Args, duration};
use crate::games::ago;
use crate::out::{self, Context};
use crate::problem::{Problem, Result};
use crate::show;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NOW: &str = "rounds.jsonl";
const BEFORE: &str = "rounds.old.jsonl";
/// A file of this size makes room for the next, so both together hold some thousand calls.
const LARGE: u64 = 256 * 1024;
/// The longest kind of error, in letters.
const LONG: usize = 90;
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

    /// Leave the line. `words` are those of the call: none of them gets into it.
    pub fn end(&self, folder: &Path, command: &str, words: &[String], answer: Answer<'_>) {
        let Some(root) = root(folder) else { return };
        let mut line = json!({"at": self.at, "ms": self.began.elapsed().as_millis() as u64, "command": known(command),
            "code": answer.problem.map_or(answer.code, |problem| problem.kind as i32), "bytes": answer.bytes});
        if answer.pictures > 0 {
            line["pictures"] = answer.pictures.into();
        }
        if let Some(problem) = answer.problem.filter(|problem| !problem.is_told()) {
            line["error"] = kind(&problem.cause, words).into();
        }
        write(&root, &line);
    }
}

/// What came of a call.
#[derive(Default)]
pub struct Answer<'a> {
    pub problem: Option<&'a Problem>,
    /// Of another program, as with `turn`.
    pub code: i32,
    pub bytes: u64,
    pub pictures: usize,
}

/// The same for a call that somebody has killed, told by the process that did its work. It has no exit code.
pub fn killed(folder: &Path, command: &str, age: Duration, bytes: u64) {
    let Some(root) = root(folder) else { return };
    let ms = age.as_millis() as u64;
    let error = "killed before its answer";
    let line = json!({"at": now().saturating_sub(ms), "ms": ms, "command": known(command), "bytes": bytes,
        "error": error});
    write(&root, &line);
}

fn now() -> u64 {
    crate::launch::stamp() as u64
}

/// The nearest folder above with a `.x`: the game, and no other place where somebody calls this.
fn root(folder: &Path) -> Option<PathBuf> {
    if std::env::var_os("AGENTENGINE_ROUNDS").is_some_and(|value| value == "off") {
        return None;
    }
    folder.ancestors().find(|above| above.join(".x").is_dir()).map(|root| root.join(".x"))
}

/// What is no command could be anything.
fn known(command: &str) -> &str {
    let names = || crate::COMMANDS.iter().chain(crate::step::NAMES).chain(&["version", "build"]);
    names().find(|name| **name == command).unwrap_or(&"?")
}

/// All at once and only ever at the end, so calls side by side do not mix their lines.
fn write(x: &Path, line: &Value) {
    let path = x.join(NOW);
    let Ok(mut file) = File::options().create(true).append(true).open(&path) else { return };
    let _ = file.write_all(format!("{line}\n").as_bytes());
    let size = |path: &Path| path.metadata().map_or(0, |data| data.len());
    // Of two who find it full, the second finds the next file there, which is small.
    if size(&path) > LARGE && file.try_lock().is_ok() && size(&path) > LARGE {
        let _ = fs::rename(&path, x.join(BEFORE));
    }
}

/// What kind of error it is, so that the same mistake with another name counts as the same. What stands in quotes, looks
/// like a path or a key, or was typed by whoever called, is taken out.
fn kind(cause: &str, words: &[String]) -> String {
    let mut line = cause.lines().next().unwrap_or_default();
    // `step 4 of 6 (line 1) `send jump`: there is ..`
    if line.starts_with("step ") || line.starts_with("line ") {
        line = line.split_once("`: ").map_or(line, |(_, rest)| rest);
    }
    let typed: HashSet<&str> = words.iter().flat_map(|word| word.split(|c: char| !c.is_alphanumeric())).collect();
    let is_ours = |word: &str| known(word) != "?";
    let (mut out, mut inside) = (String::new(), None);
    let mut word = String::new();
    let end = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let bare = word.trim_matches(|c: char| ",.;:()!?'".contains(c));
        let is_plain = bare.chars().all(|c| c.is_ascii_alphabetic() || c == '\'' || c == '-') && bare.len() < 20;
        let said = if bare.is_empty() || bare == "_" {
            word.clone()
        } else if bare.bytes().all(|byte| byte.is_ascii_digit()) {
            word.replace(bare, "N")
        } else if is_plain && (is_ours(bare) || !bare.split('-').any(|part| typed.contains(part))) {
            word.clone()
        } else {
            word.replace(bare, "_")
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&said);
        word.clear();
    };
    for c in line.chars() {
        match inside {
            Some(quote) if c == quote => inside = None,
            Some(_) => {}
            None if c == '`' || c == '"' => {
                inside = Some(c);
                word.push('_');
            }
            None if c.is_whitespace() => end(&mut word, &mut out),
            None => word.push(c),
        }
    }
    end(&mut word, &mut out);
    out.chars().take(LONG).collect::<String>().trim_end().to_owned()
}

/// One line that was read again.
struct Call {
    at: u64,
    ms: u64,
    command: String,
    /// `None` if it was killed.
    code: Option<u64>,
    bytes: u64,
    error: Option<String>,
}

impl Call {
    fn read(line: &str) -> Option<Self> {
        // After a line that was cut off by a full disk the next one is in the same.
        let value: Value = serde_json::from_str(&line[line.rfind("{\"at\":")?..]).ok()?;
        let error = match value["code"].as_u64() {
            // It goes on, and `wait` is the next call.
            Some(0 | 6) if value["error"].is_null() => None,
            code => Some(value["error"].as_str().map_or_else(|| unnamed(code), str::to_owned)),
        };
        Some(Self {
            at: value["at"].as_u64()?,
            ms: value["ms"].as_u64()?,
            command: value["command"].as_str()?.to_owned(),
            code: value["code"].as_u64(),
            bytes: value["bytes"].as_u64().unwrap_or(0),
            error,
        })
    }
    fn end(&self) -> u64 {
        self.at.saturating_add(self.ms)
    }
}

fn unnamed(code: Option<u64>) -> String {
    match code {
        Some(5) => "it does not compile".into(),
        code => format!("exit code {}", code.map_or_else(|| "?".into(), |code| code.to_string())),
    }
}

/// The calls in this `.x`, in the order in which they began.
fn read(x: &Path) -> Vec<Call> {
    let text = [BEFORE, NOW].map(|name| fs::read(x.join(name)).unwrap_or_default());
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
    errors: u64,
}

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let since = args.text("--since")?.map(|text| duration(&text)).transpose()?;
    args.end()?;
    let Some(x) = root(&context.folder) else {
        return Err(Problem::no("no calls were kept here")
            .fix("call it in the folder of a game, without AGENTENGINE_ROUNDS=off"));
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
        (sum.calls, sum.ms, sum.bytes) = (sum.calls + 1, sum.ms + call.ms, sum.bytes + call.bytes);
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
            errors: rest.errors + sum.errors,
        };
    }
    let row = |name: &str, sum: &Sum| {
        vec![name.to_owned(), sum.calls.to_string(), time(sum.ms), size(sum.bytes), sum.errors.to_string()]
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
            "seconds": sum.ms as f64 / 1000., "bytes": sum.bytes, "errors": sum.errors})).collect::<Vec<_>>(),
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

    fn typed(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn the_kind_of_an_error_holds_nothing_that_was_typed() {
        let script = typed(&["until player/on_floor; type hunter2; type open sesame"]);
        for (cause, expected) in [
            (
                "no component, type, field or function is called `Jumpp`",
                "no component, type, field or function is called _",
            ),
            ("step 4 of 6 (line 1) `type hunter2`: there is no widget `hunter2`", "there is no widget _"),
            ("2 errors in the build\n/home/me/secret.rs", "N errors in the build"),
            ("/home/me/game is not empty: `a b` is there", "_ is not empty: _ is there"),
            ("it says \"my words\" and hunter2, sesame (sk-12ab)", "it says _ and _, _ (_)"),
            ("the key \u{fc}ber `never closed", "the key _ _"),
            ("there is no folder C:\\Users\\me", "there is no folder _"),
        ] {
            assert_eq!(kind(cause, &script), expected);
        }
        assert!(kind(&"word ".repeat(99), &[]).len() <= LONG);
        // The names of commands say nothing of whoever types them.
        assert_eq!(kind("`do` needs a step, or a file", &typed(&["step", "file"])), "_ needs a step, or a _");
        assert_eq!((known("restart"), known("state"), known("hunter2")), ("restart", "state", "?"));
    }

    fn call(at: u64, ms: u64, command: &str, code: u64) -> Call {
        Call::read(&json!({"at": at, "ms": ms, "command": command, "code": code, "bytes": 1500}).to_string()).unwrap()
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
            "1  it does not compile  (restart)",
            "60.0 s  run",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(value["in_calls"], 210.);
        assert_eq!(value["commands"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn it_stays_small_and_whole_with_many_who_write() {
        let folder = tempfile::tempdir().unwrap();
        let x = folder.path().join(".x");
        fs::create_dir(&x).unwrap();
        // Somebody was cut off in the middle of a line.
        fs::write(x.join(NOW), "{\"at\":1,\"ms\":2,\"comm").unwrap();
        let inside = folder.path().join("src");
        let each = 600;
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..each {
                        Round::begin().end(&inside, "state", &[], Answer { bytes: 7, ..Answer::default() });
                    }
                });
            }
        });
        assert_eq!(read(&x).len(), 8 * each);
        let problem = Problem::usage("x".repeat(5000)).fix("y".repeat(5000));
        for _ in 0..5000 {
            Round::begin().end(&inside, "state", &[], Answer { problem: Some(&problem), ..Answer::default() });
        }
        let size = |name: &str| x.join(name).metadata().unwrap().len();
        assert!(size(NOW) + size(BEFORE) < 2 * LARGE + 1000);
        assert_eq!(read(&x).last().unwrap().error.as_deref(), Some("_"));
        // Beside a game it leaves nothing.
        let other = tempfile::tempdir().unwrap();
        Round::begin().end(other.path(), "state", &[], Answer::default());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
