//! `notes`: what the player has said in the window, and the way to that moment.
//!
//! The game writes a folder for each, `.x/notes/3`. Nothing in it is ever changed: an answer and a sign that somebody
//! has read it are files of their own. So several agents and windows can be at it at once, and each ends only the game
//! that it has sent to a moment itself.
use crate::args::Args;
use crate::games::{self, Game, Record, age, ago};
use crate::launch::{self, Start};
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::show;
use crate::step::Step;
use crate::{compile, play};
use serde_json::{Value, json};
use std::fs::{self, File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const FOLDER: &str = ".x/notes";
/// As long as this nobody notices that somebody waits for a file.
const OFTEN: Duration = Duration::from_millis(250);
/// A window that starts again is away for a moment.
const AWAY: Duration = Duration::from_secs(20);
/// So many of the last changes of the keys are told.
const HANDS: usize = 8;
/// A component can hold a whole table.
const WIDE: usize = 150;
/// So many changes since a note are told.
const REPAIRED: usize = 8;

pub struct Note {
    pub number: u32,
    folder: PathBuf,
    facts: Value,
    done: Option<Value>,
    /// What the player thinks of each answer that they have tried, the first one first.
    verdicts: Vec<Verdict>,
    is_read: bool,
}

/// Still wrong is a new note of its own, and this names it. Better is only said here.
struct Verdict {
    facts: Value,
    /// The answer that they have tried, if there is a later one.
    about: Option<String>,
    /// Its file without the ending, for the sign that somebody knows it.
    file: PathBuf,
}

/// What a file says, or why nobody can know that.
fn read(file: &Path) -> std::result::Result<Value, String> {
    let text = fs::read(file).map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    if value.is_object() { Ok(value) } else { Err("it is no object".into()) }
}

/// Whether the game still writes there. The system unlocks the file when that ends.
fn is_written(folder: &Path) -> bool {
    File::open(folder.join("writing")).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

fn is_read(folder: &Path) -> bool {
    folder.join("read").exists()
}

impl Verdict {
    /// Those of all answers. Two windows can have tried the same one.
    fn all(folder: &Path) -> Vec<Self> {
        let all: Vec<Value> = files(folder, "done").map(|(_, file)| read(&file).unwrap_or_default()).collect();
        let mut verdicts = Vec::new();
        for (i, done) in all.iter().enumerate() {
            let name = format!("verdict-{}", i + 1);
            let first = folder.join(&name).with_extension("json");
            let others = (2..).map(|n| folder.join(format!("{name}-{n}.json"))).take_while(|file| file.exists());
            let about = || (i + 1 < all.len()).then(|| done["text"].as_str().unwrap_or_default().to_owned());
            // One that somebody is writing comes the next time.
            let readable = std::iter::once(first).chain(others).filter_map(|file| {
                Some(Self { facts: read(&file).ok()?, about: about(), file: file.with_extension("") })
            });
            verdicts.extend(readable);
        }
        verdicts
    }
    fn is_better(&self) -> bool {
        self.facts["better"] == true
    }
    /// `sign` is `read` for whoever waits or lists, and `told` for the line at the end of other commands.
    fn is(&self, sign: &str) -> bool {
        self.file.with_extension(sign).exists()
    }
    fn to_value(&self) -> Value {
        let mut value = self.facts.clone();
        if let Some(about) = &self.about {
            value["about"] = about.as_str().into();
        }
        value
    }
    fn mark(&self, sign: &str) {
        let _ = File::create(self.file.with_extension(sign));
    }
    fn words(&self) -> String {
        let words =
            match (self.is_better(), self.facts["text"].as_str().unwrap_or_default(), self.facts["note"].as_u64()) {
                (true, "", _) => "better, says the player".into(),
                (true, text, _) => format!("better, says the player: \"{text}\""),
                (false, _, Some(note)) => format!("still wrong, see note {note}"),
                (false, ..) => "still wrong, says the player".into(),
            };
        match &self.about {
            Some(about) => format!("{words} (about \"{about}\")"),
            None => words,
        }
    }
    /// It is better, and nobody has this `sign` of it.
    fn is_news(&self, sign: &str) -> bool {
        self.is_better() && !self.is(sign)
    }
}

impl Note {
    /// `None` if nobody has said anything there, or is still at it.
    fn open((number, folder): (u32, PathBuf)) -> Option<std::result::Result<Self, String>> {
        let (note, draft) = (folder.join("note.json"), folder.join("draft.json"));
        let file = if note.exists() { note } else { draft };
        if !file.exists() || file.ends_with("draft.json") && is_written(&folder) {
            return None;
        }
        let bad = |what: &Path, why: String| format!("note {number} cannot be read: {}: {why}", what.display());
        let facts = match read(&file) {
            Ok(facts) => facts,
            Err(why) => return Some(Err(bad(&file, why))),
        };
        let done = answers(&folder).pop();
        Some(Ok(Self { number, is_read: is_read(&folder), done, verdicts: Verdict::all(&folder), facts, folder }))
    }
    fn said(&self) -> &str {
        self.facts["text"].as_str().unwrap_or_default()
    }
    /// What the player has pointed at, in two words.
    fn at(&self) -> &str {
        let point = &self.facts["point"];
        point["widget"].as_str().or(point["entity"]["name"].as_str()).unwrap_or_default()
    }
    fn who(&self) -> &str {
        if self.facts["by"] == "agent" { "an agent" } else { "the player" }
    }
    fn age(&self) -> String {
        ago(age(self.facts["when"].as_f64().unwrap_or_default() as u64))
    }
    fn line(&self) -> String {
        let at = if self.at().is_empty() { String::new() } else { format!(", at {}", self.at()) };
        let state = match &self.done {
            Some(done) => {
                let verdicts: String = self.verdicts.iter().map(|verdict| format!("  {}", verdict.words())).collect();
                format!("  done: {}{verdicts}", done["text"].as_str().unwrap_or_default())
            }
            None if self.is_read => "  read".into(),
            None => "  new".into(),
        };
        format!("{}  \"{}\"{at}, {} ago{state}", self.number, self.said(), self.age())
    }
    fn to_value(&self) -> Value {
        let mut value = self.facts.clone();
        value["note"] = self.number.into();
        value["read"] = self.is_read.into();
        value["folder"] = self.folder.to_string_lossy().into();
        if let Some(done) = &self.done {
            value["done"] = done.clone();
        }
        if !self.verdicts.is_empty() {
            value["verdicts"] = self.verdicts.iter().map(Verdict::to_value).collect();
        }
        value
    }
    fn file(&self, root: &Path, name: &str) -> Option<String> {
        let file = self.folder.join(name);
        file.exists().then(|| file.strip_prefix(root).unwrap_or(&file).display().to_string())
    }
}

/// The answers to a note, the first one first. One that somebody could not finish, or has only begun, is none.
fn answers(folder: &Path) -> Vec<Value> {
    files(folder, "done").filter_map(|(_, file)| read(&file).ok()).collect()
}
/// `done-1.json` and so on, as far as they go.
fn files(folder: &Path, name: &str) -> impl Iterator<Item = (u32, PathBuf)> {
    let all = (1..).map(move |n| (n, format!("{name}-{n}.json")));
    let folder = folder.to_owned();
    all.map(move |(n, name)| (n, folder.join(name))).take_while(|(_, file)| file.exists())
}

/// The folders of one game with their numbers, the oldest first.
fn folders(root: &Path) -> Vec<(u32, PathBuf)> {
    let all = fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten();
    let numbered = all.filter_map(|one| Some((one.file_name().to_str()?.parse().ok()?, one.path())));
    let mut all: Vec<(u32, PathBuf)> = numbered.filter(|(number, _)| *number > 0).collect();
    all.sort();
    all
}

fn all(root: &Path) -> Vec<Note> {
    folders(root).into_iter().filter_map(Note::open).flatten().collect()
}
/// Why some cannot be read.
fn spoiled(root: &Path) -> Vec<String> {
    folders(root).into_iter().filter_map(Note::open).filter_map(std::result::Result::err).collect()
}
/// Those that nobody has read or answered. This is asked at the end of each command, so it opens no other.
fn unread(root: &Path) -> Vec<Note> {
    let new = |folder: &Path| !is_read(folder) && answers(folder).is_empty();
    let folders = folders(root).into_iter().filter(|(_, folder)| new(folder));
    folders.filter_map(Note::open).flatten().collect()
}

/// Those that are better now, which nobody has this `sign` of.
fn better(root: &Path, sign: &str) -> Vec<Note> {
    let new = |folder: &Path| Verdict::all(folder).iter().any(|verdict| verdict.is_news(sign));
    let folders = folders(root).into_iter().filter(|(_, folder)| new(folder));
    folders.filter_map(Note::open).flatten().collect()
}

/// The folder of the game around this one. Every command asks for it, so it looks at no folder below.
fn near(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|above| above.join(FOLDER).is_dir()).map(Path::to_owned)
}

/// What nobody has read yet, for the end of every answer.
pub fn news(folder: &Path) -> Option<String> {
    let root = near(folder)?;
    let new = unread(&root);
    let Some(first) = new.first() else {
        // Nobody has to do anything about it, so it is said once.
        let better = better(&root, "told");
        let all = better.iter().flat_map(|note| note.verdicts.iter().map(move |verdict| (note, verdict)));
        let lines = all.filter(|(_, verdict)| verdict.is_news("told")).map(|(note, verdict)| {
            verdict.mark("told");
            format!("note {}, \"{}\": {}", note.number, note.said(), verdict.words())
        });
        return Some(lines.collect::<Vec<_>>().join("\n")).filter(|text| !text.is_empty());
    };
    let more = if new.len() > 1 { format!(" and {} more", new.len() - 1) } else { String::new() };
    let at = if first.at().is_empty() { String::new() } else { format!(" at {}", first.at()) };
    Some(format!(
        "note {} from {}: \"{}\"{at}{more}. Go there: agentengine notes {}",
        first.number,
        first.who(),
        first.said(),
        first.number
    ))
}

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let waits = args.flag("--wait");
    let done = args.text("--done")?;
    let at = args.text("--at")?;
    let beside = args.flag("--beside");
    let again = args.flag("--again");
    let root = near(&context.folder).or_else(|| games::roots(&context.folder).into_iter().next());
    let root = root.unwrap_or_else(|| context.folder.clone());
    let first = args.maybe()?.map(|word| word.text);
    match first.as_deref() {
        Some("add") => {
            let text = args.rest()?.into_iter().map(|word| word.text).collect::<Vec<_>>().join(" ");
            return add(context, &text, at.as_deref());
        }
        _ if at.is_some() => return Err(Problem::usage("`--at` is for `notes add`")),
        None if again => {
            return Err(
                Problem::usage("which note shall be played again?").fix("such as `agentengine notes 3 --again`")
            );
        }
        None if done.is_some() => {
            return Err(Problem::usage("which note is done?").fix("such as `agentengine notes 3 --done \"TEXT\"`"));
        }
        None if waits => return wait(context, &root),
        None => return list(context, &root),
        Some(_) if waits => return Err(Problem::usage("`--wait` is for the next note, whatever its number")),
        Some(_) => {}
    }
    let number = first.unwrap_or_default();
    let wanted = folders(&root).into_iter().find(|(known, _)| known.to_string() == number);
    let note = wanted.and_then(Note::open).transpose().map_err(Problem::no)?.ok_or_else(|| {
        let known: Vec<String> = all(&root).iter().map(|note| note.number.to_string()).collect();
        let fix = if known.is_empty() { "there is none yet".into() } else { format!("there is {}", known.join(", ")) };
        Problem::usage(format!("there is no note `{number}`")).fix(fix)
    })?;
    match done {
        Some(_) if again => Err(Problem::usage("`--again` plays and `--done` answers").fix("play it first")),
        Some(text) => {
            args.end()?;
            answer(context, &root, &note, text.trim())
        }
        None => {
            let steps = crate::script(context, args.rest()?)?;
            go(context, &root, &note, &steps, &How { beside, again })
        }
    }
}

/// What is not done, or with `--all` every one.
fn list(context: &mut Context, root: &Path) -> Result<()> {
    let notes = all(root);
    let everything = context.most == usize::MAX;
    // What is done is no work any more, but what the player says about it has to be read once.
    let is_shown =
        |note: &Note| everything || note.done.is_none() || note.verdicts.iter().any(|verdict| verdict.is_news("told"));
    let (shown, hidden): (Vec<&Note>, Vec<&Note>) = notes.iter().partition(|note| is_shown(note));
    let (open, done): (Vec<&Note>, Vec<&Note>) = shown.into_iter().partition(|note| note.done.is_none());
    let mut lines = Vec::new();
    if open.is_empty() {
        lines.push("the player has said nothing that is open; `notes --wait` waits for it".into());
    }
    lines.extend(open.iter().chain(&done).map(|note| note.line()));
    for sign in ["read", "told"] {
        known(context, &done, lines.len() - done.len(), sign);
    }
    if !hidden.is_empty() {
        lines.push(format!("{} done: `agentengine notes --all`", hidden.len()));
    }
    let spoiled = spoiled(root);
    let mut shown: Vec<Value> = open.iter().chain(&done).map(|note| note.to_value()).collect();
    shown.extend(spoiled.iter().map(|fault| json!({"fault": fault})));
    lines.extend(spoiled);
    context.answer(lines, &shown.into(), "`--all`");
    Ok(())
}

/// Somebody knows now what the player thinks of these, which stand in an answer from its line `first` on. Those of a long
/// one that are cut off come again.
fn known(context: &Context, notes: &[&Note], first: usize, sign: &str) {
    let most = if context.json { usize::MAX } else { context.most.saturating_sub(first) };
    let verdicts = notes.iter().take(most).flat_map(|note| &note.verdicts);
    verdicts.filter(|verdict| verdict.is_better()).for_each(|verdict| verdict.mark(sign));
}

/// Until there is one that nobody has read. Those that are there already count, so none is missed between two calls.
fn wait(context: &mut Context, root: &Path) -> Result<()> {
    let has_window = || games::all(root).0.iter().any(|game| game.record.as_ref().is_some_and(|record| record.window));
    let (mut seen, mut looked) = (has_window(), Instant::now());
    let mut last = Instant::now();
    loop {
        // Whoever has given up does not hear of it, so it stays new for the next one.
        context.go_on()?;
        let (new, tried) = (unread(root), better(root, "read"));
        let all: Vec<Value> = new.iter().chain(&tried).map(Note::to_value).collect();
        if !all.is_empty() {
            let mut lines: Vec<String> = new.iter().map(Note::line).collect();
            lines.extend(new.first().map(|note| format!("go there: agentengine notes {}", note.number)));
            let first = lines.len();
            lines.extend(tried.iter().map(Note::line));
            context.answer(lines, &all.into(), "`--all`");
            known(context, &tried.iter().collect::<Vec<_>>(), first, "read");
            return Ok(());
        }
        if context.left().is_zero() {
            let fix = if seen {
                "call it again, or with `--timeout 2h`. Every other command tells of a new note too"
            } else {
                "no window runs here: `agentengine run --window` opens one for the player"
            };
            return Err(Problem::new(Kind::Late, "the player has said nothing new").fix(fix));
        }
        if looked.elapsed() > Duration::from_secs(2) {
            looked = Instant::now();
            if has_window() {
                (seen, last) = (true, Instant::now());
            } else if seen && last.elapsed() > AWAY {
                return Err(Problem::new(Kind::NoGame, "the window has ended, and the player has said nothing new")
                    .fix("`agentengine run --window` opens it again"));
            }
        }
        std::thread::sleep(OFTEN.min(context.left()));
    }
}

fn add(context: &mut Context, text: &str, at: Option<&str>) -> Result<()> {
    let mut args = json!({"text": text});
    if let Some(at) = at {
        let pixels: Vec<f64> = at.split([',', 'x']).filter_map(|one| one.trim().parse().ok()).collect();
        if pixels.len() != 2 {
            return Err(Problem::usage(format!("`--at {at}` is no pixel")).fix("such as `--at 640,360`"));
        }
        args["at"] = pixels.into();
    }
    let mut game = play::find(context)?;
    let value = game.call(context, "note", args)?.value;
    // The player goes on while the game writes it.
    while game.call(context, "note", json!({"ready": value["note"]}))?.value["ready"] == false {
        context.go_on()?;
        if context.left().is_zero() {
            return Err(Problem::new(Kind::Late, format!("note {} is not finished yet", value["note"]))
                .fix("it goes on by itself: `agentengine notes` has it then"));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    context.answer(vec![format!("note {} is kept", value["note"])], &value, "");
    Ok(())
}

/// The player tries an answer in their window, so what runs there has to be built. Returns the windows that run a program
/// from before.
fn outdated(context: &mut Context, root: &Path, games: &[Game]) -> Result<Vec<u32>> {
    let windows = games.iter().filter_map(|game| game.record.as_ref()).filter(|record| record.window);
    let (mut old, mut built): (Vec<u32>, Vec<(Vec<String>, Option<SystemTime>)>) = (Vec::new(), Vec::new());
    let time = |file: &Path| file.metadata().and_then(|data| data.modified()).ok();
    for record in windows {
        if !built.iter().any(|(build, _)| *build == record.build) {
            context.folder = root.to_owned();
            let program = compile::build(context, &record.build).map_err(|mut problem| {
                problem.cause += "\n  the note is not answered, because the player could not try it";
                problem
            })?;
            context.is_built();
            built.push((record.build.clone(), time(&program.exe)));
        }
        let program = built.iter().find(|(build, _)| *build == record.build).and_then(|(_, time)| *time);
        if program > time(&Record::file(root, record.pid)) {
            old.push(record.pid);
        }
    }
    Ok(old)
}

/// Say what was changed. The note is no news any more, and whoever plays can read it and try.
fn answer(context: &mut Context, root: &Path, note: &Note, text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(Problem::usage("`--done` needs what was changed").fix("such as `--done \"run speed 9 to 6\"`"));
    }
    let text = text.strip_suffix('.').unwrap_or(text);
    let when = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let games = games::all(root).0;
    let old = outdated(context, root, &games)?;
    let tool = std::env::current_exe().map(|file| file.to_string_lossy().into_owned()).unwrap_or_default();
    let value = json!({"text": text, "when": when, "old": old, "tool": tool});
    let has_window = games.iter().any(|game| game.record.as_ref().is_some_and(|record| record.window));
    for number in 1.. {
        // Two agents can answer at once, and both answers stay.
        let file = note.folder.join(format!("done-{number}.json"));
        match File::create_new(&file) {
            Ok(mut new) => {
                new.write_all(value.to_string().as_bytes()).map_err(|e| Problem::file(&file, &e))?;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Problem::file(&file, &e)),
        }
    }
    // It has shown that moment, and is in the way of the next one.
    let mut stays = Vec::new();
    for game in games.into_iter().filter(|game| is_note_of(game, context)) {
        if game.record.as_ref().is_some_and(|record| record.note == note.number) {
            stays.extend(end(context, game)?);
        }
    }
    let open = all(root).iter().filter(|note| note.done.is_none()).count();
    let left = if open == 0 { "no other is open".into() } else { format!("{open} still open") };
    stays.insert(0, format!("note {} is done: {text}; {left}", note.number));
    if has_window {
        let new = if old.is_empty() { "" } else { ", which starts the new build first" };
        stays.push(format!(
            "  the window offers the player to try that moment again{new}. `agentengine notes --wait` has what they say"
        ));
    }
    context.answer(stays, &value, "");
    Ok(())
}

/// End a game that was at a note, unless that would lose something. Then it says so.
fn end(context: &Context, mut game: Game) -> Result<Option<String>> {
    let pid = game.entry.pid;
    let recording = game.call(context, "record", json!({"action": "ask"}));
    if recording.is_ok_and(|answer| answer.value["running"] == true) {
        return Ok(Some(format!(
            "  process {pid} stays, because it records: `agentengine record stop --game {pid}`, then `quit --game {pid}`"
        )));
    }
    launch::end(game).map(|_| None)
}

fn is_note_of(game: &Game, context: &Context) -> bool {
    game.record.as_ref().is_some_and(|record| record.is_note_of(&context.by))
}

/// How to go to a note.
struct How {
    /// Next to the game of the note before, and not in its place.
    beside: bool,
    /// Play the last seconds once more, with what was repaired.
    again: bool,
}

/// Tell what an agent needs first, and bring a game to that moment. It takes the place of the one that was at another
/// note before, if `beside` does not keep that.
fn go(context: &mut Context, root: &Path, note: &Note, steps: &[Step], how: &How) -> Result<()> {
    if !context.json {
        // Whoever comes back with a script knows it.
        let lines = if note.is_read && (!steps.is_empty() || how.again) { vec![note.line()] } else { page(root, note) };
        context.answer(lines, &Value::Null, "");
    }
    let _ = File::create(note.folder.join("read"));
    let running = games::all(root).0;
    let player = running.iter().find(|game| game.record.as_ref().is_some_and(|record| record.window));
    let player = player.map(|game| game.entry.pid);
    let (old, others): (Vec<Game>, Vec<Game>) =
        running.into_iter().partition(|game| !how.beside && is_note_of(game, context));
    let mut start = Start {
        build: build_of(note, &others),
        args: vec!["--headless".into()],
        note: note.number,
        keep: launch::KEEP.as_secs(),
        // The player goes on in theirs, and a client does not lose its own when somebody else runs the game.
        beside: !others.is_empty() || !context.by.is_empty(),
        ..Start::default()
    };
    if start.build.is_empty() {
        start.build = compile::target(&mut Args::new("run", Vec::new()))?;
    }
    context.folder = root.to_owned();
    let gone = launch::quietly(context, &start).and_then(|mut game| {
        match game.call(context, "note", json!({"go": note.number, "again": how.again})) {
            Ok(way) => Ok((game, way.value)),
            Err(problem) => {
                launch::end(game)?;
                Err(lost(problem, note))
            }
        }
    });
    let (mut game, way) = match gone {
        Ok(gone) => gone,
        Err(problem) => {
            if context.json {
                // What is known needs no game.
                context.say(&json!({"note": note.to_value(), "problem": problem.to_value()}).to_string());
            }
            return Err(problem);
        }
    };
    let (mut ended, mut stays) = (Vec::new(), Vec::new());
    for game in old {
        let pid = game.entry.pid;
        match end(context, game)? {
            Some(line) => stays.push(line),
            None => ended.push(pid),
        }
    }
    let pid = game.entry.pid;
    let name = if others.is_empty() && stays.is_empty() { String::new() } else { format!(" --game {pid}") };
    if context.json {
        let value = json!({"note": note.to_value(), "pid": pid, "way": way, "window": player, "ended": ended});
        context.say(&value.to_string());
    } else {
        let mut lines = reached(note, &way, pid, player, &name, how.again);
        if note.is_read && (!steps.is_empty() || how.again) {
            lines.retain(|line| !line.starts_with("when it is repaired"));
        }
        lines.extend(ended.iter().map(|pid| format!("  it replaces process {pid}, which `--beside` would keep")));
        lines.extend(stays);
        context.say(&lines.join("\n"));
    }
    if !steps.is_empty() {
        play::run(&mut game, context, steps)?;
    }
    crate::last(context, steps, game)
}

/// What `cargo build` was told to make the program in which somebody has said this, or else one that runs here.
fn build_of(note: &Note, games: &[Game]) -> Vec<String> {
    let kept = || {
        let words = note.facts["built"].as_array()?;
        words.iter().map(|word| word.as_str().map(str::to_owned)).collect::<Option<Vec<String>>>()
    };
    let any =
        || games.iter().filter_map(|game| game.record.clone()).find(|record| record.window).map(|record| record.build);
    kept().or_else(any).unwrap_or_default()
}

/// The moment cannot be reached, and the page above is still worth something.
fn lost(problem: Problem, note: &Note) -> Problem {
    let cause = format!("the game cannot go to the moment of note {} any more: {}", note.number, problem.cause);
    Problem::no(cause)
        .fix("its picture and hands.txt still tell what was wrong. To see it, bring about the same in a new game")
}

fn reached(note: &Note, way: &Value, pid: u32, player: Option<u32>, name: &str, again: bool) -> Vec<String> {
    let (tick, now) = (&note.facts["tick"], &way["tick"]);
    let list = |key: &str| way[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
    let (taken, left) = (list("taken"), list("left"));
    let at =
        if again { format!("at tick {now}, after the same input") } else { format!("at that moment, tick {tick}") };
    let mut lines = vec![format!("a game stands {at} (process {pid}, without a window, held)")];
    if let Some(player) = player {
        lines[0] += &format!("; the window of the player goes on (process {player})");
    }
    if way["played"] == true {
        lines.push(format!(
            "  it has played the last seconds: agentengine{name} film --last 5s; agentengine{name} back 5s"
        ));
    } else if !again {
        let why = match (way["astray"].as_u64(), note.facts["tick"].as_u64()) {
            (Some(astray), Some(tick)) => format!(
                "with this build the same commands lead elsewhere from {:.1} s before it on, which is normal after a \
                 repair. So it",
                tick.saturating_sub(astray) as f64 / 60.
            ),
            _ => "it".into(),
        };
        lines.push(format!("  {why} stands at the kept state. What play had changed there is as it was"));
    }
    for (all, what) in [(&taken, "with what was repaired since"), (&left, "not as in a new game")] {
        if !all.is_empty() {
            lines.push(format!("  {what}:"));
            lines.extend(all.iter().take(REPAIRED).map(|one| format!("    {one}")));
            if all.len() > REPAIRED {
                lines.push(format!("    and {} more, which `--json` has in `way`", all.len() - REPAIRED));
            }
        }
    }
    if !again && note.folder.join("before.state").exists() {
        lines.push(format!(
            "  the same input once more, with what is repaired: agentengine notes {} --again",
            note.number
        ));
    }
    for said in way["said"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(format!("  {said}"));
    }
    lines.push(format!("when it is repaired: agentengine notes {} --done \"WHAT YOU CHANGED\"", note.number));
    lines
}

/// All that is known without a game.
fn page(root: &Path, note: &Note) -> Vec<String> {
    let facts = &note.facts;
    let mut lines = vec![format!("note {} from {}, {} ago: \"{}\"", note.number, note.who(), note.age(), note.said())];
    let point = &facts["point"];
    let sure = if point["chosen"] == true { "" } else { " (the pointer was there, nobody has clicked it)" };
    if let Some(widget) = point["widget"].as_str() {
        let text = point["widget_text"].as_str().filter(|text| !text.is_empty());
        let text = text.map(|text| format!(" \"{text}\"")).unwrap_or_default();
        lines.push(format!("points at the widget {widget}{text}{sure}"));
    }
    let entity = &point["entity"];
    match entity["name"].as_str() {
        Some(name) => {
            let title = if point["widget"].is_null() { "points at" } else { "behind it is" };
            lines.push(format!("{title} {name}{sure}"));
            lines.extend(values(root, note, entity, false));
            if entity["passed"] == true {
                lines.push("  it has no collider, so nothing stops at it".into());
            }
        }
        None if point["widget"].is_null() => lines.push(format!("points at nothing that has a name{sure}")),
        None => {}
    }
    if let Some(fault) = point["fault"].as_str() {
        lines.push(format!("  what is there cannot be told: {fault}"));
    }
    if let Some(behind) = point["behind"].as_array() {
        let names: Vec<&str> = behind.iter().filter_map(Value::as_str).collect();
        lines.push(format!("  behind it: {}", names.join(", ")));
    }
    if let Some(name) = facts["self"]["name"].as_str().filter(|name| entity["name"] != *name) {
        lines.push(format!("they play {name}"));
        lines.extend(values(root, note, &facts["self"], true));
    }
    if let Some(state) = facts["state"].as_object().filter(|state| !state.is_empty()) {
        lines.push(format!("the game counts {}", cut(show::brief(&Value::Object(state.clone())), WIDE)));
    }
    let scene = facts["scene"].as_str().map(|scene| format!("scene {scene}, ")).unwrap_or_default();
    lines.push(format!("{scene}tick {}, seed {}", facts["tick"], facts["seed"]));
    if let Some(player) = point["player"].as_u64().filter(|player| *player > 0) {
        lines.push(format!("in the view of player {player}"));
    }
    if facts["room"] == true {
        lines.push("in an online room, which went on while they wrote".into());
    }
    for (key, before) in [("broken", "the game had stopped: "), ("tuned", "not saved in any file: ")] {
        if let Some(text) = facts[key].as_str() {
            lines.push(format!("{before}{text}"));
        }
    }
    if let Ok(hands) = fs::read_to_string(note.folder.join("hands.txt")) {
        let all: Vec<&str> = hands.lines().filter(|line| !line.starts_with('#')).collect();
        let last = &all[all.len().saturating_sub(HANDS)..];
        if !last.is_empty() {
            lines.push(format!("keys, by seconds before it: {}", last.join("; ")));
        }
    }
    for told in facts["log"].as_array().into_iter().flatten() {
        if let (Some(ago), Some(text)) = (told[0].as_f64(), told[1].as_str()) {
            lines.push(format!("told {ago:.1} s before it: {}", cut(text.replace('\n', " "), WIDE)));
        }
    }
    let files = [("picture.png", "the ring is where they point"), ("hands.txt", "all keys and sticks")];
    for (name, what) in files {
        if let Some(file) = note.file(root, name) {
            lines.push(format!("{file}  ({what})"));
        }
    }
    for missing in facts["missing"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(format!("missing: {missing}"));
    }
    if let Some(before) = facts["after"].as_u64() {
        // They have tried an answer, and this is what they said about it.
        let folder = root.join(FOLDER).join(before.to_string());
        // Others can have answered since.
        let of = facts["answer"].as_u64().unwrap_or(1);
        let done = read(&folder.join(format!("done-{of}.json"))).unwrap_or_default();
        let done = done["text"].as_str().unwrap_or("nobody knows what");
        lines.push(format!("they tried the answer to note {before} here, which was: {done}"));
    }
    if let Some(done) = &note.done {
        let verdicts: String = note.verdicts.iter().map(|verdict| format!("; {}", verdict.words())).collect();
        lines.push(format!("done already: {}{verdicts}", done["text"].as_str().unwrap_or_default()));
    }
    lines
}

fn cut(mut text: String, most: usize) -> String {
    if let Some((end, _)) = text.char_indices().nth(most) {
        text.truncate(end);
        text += "..";
    }
    text
}

/// The components of an entity, each with the line of the file that it comes from. With `own` only its place and those
/// that the game has made itself.
fn values(root: &Path, note: &Note, entity: &Value, own: bool) -> Vec<String> {
    let when = note.facts["when"].as_f64().unwrap_or(f64::MAX);
    // `assets/prefabs/wolf.toml:6`
    let is_newer = |place: &str| {
        let file = root.join(place.rsplit_once(':').map_or(place, |(file, _)| file));
        let time = file.metadata().and_then(|data| data.modified()).ok();
        let time = time.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
        time.is_some_and(|time| time.as_secs_f64() > when + 1.)
    };
    let is_own = |name: &str| {
        let mut all = entity["own"].as_array().into_iter().flatten();
        !own || name.starts_with("transform") || all.any(|own| own == name)
    };
    let all = entity["values"].as_object().into_iter().flatten();
    let (shown, left): (Vec<_>, Vec<_>) =
        all.filter(|(name, _)| *name != "id" && *name != "origin").partition(|(name, _)| is_own(name));
    let line = |(name, value): (&String, &Value)| {
        let from = match entity["from"][name].as_str() {
            Some(place) if is_newer(place) => format!("{place} (that file has changed since)"),
            Some(place) => place.to_owned(),
            None => "from the code".into(),
        };
        format!("  {name} {}  {from}", cut(show::brief(value), WIDE))
    };
    let mut lines: Vec<String> = shown.into_iter().map(line).collect();
    if !left.is_empty() {
        let names: Vec<&str> = left.iter().map(|(name, _)| name.as_str()).collect();
        lines.push(format!("  and {}: note.json has them", names.join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(root: &Path, number: u32, file: &str, facts: Value) -> PathBuf {
        let folder = root.join(FOLDER).join(number.to_string());
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(file), facts.to_string()).unwrap();
        folder
    }
    fn context(root: &Path) -> Context {
        let mut context = Context::new(root.to_owned(), None, Duration::from_millis(300));
        context.collect();
        context
    }
    fn said(root: &Path, words: &[&str]) -> Result<String> {
        let mut context = context(root);
        let words = words.iter().map(|word| (*word).into()).collect();
        run(&mut context, &mut Args::new("notes", words)).map(|()| context.take())
    }

    #[test]
    fn a_new_note_is_news_until_somebody_has_read_or_answered_it() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert_eq!(news(root), None);
        assert!(said(root, &[]).unwrap().contains("nothing that is open"));
        assert_eq!(said(root, &["--wait"]).unwrap_err().kind, Kind::Late);
        let point = json!({"chosen": true, "entity": {"name": "wolf", "values": {"beast": {"speed": 9}},
            "from": {"beast": "assets/prefabs/wolf.toml:6"}}});
        note(root, 2, "note.json", json!({"text": "too fast", "by": "player", "tick": 52, "seed": 1, "point": point}));
        let ten = note(root, 10, "note.json", json!({"text": "dark", "by": "player"}));
        // Also from a folder below.
        fs::create_dir(root.join("src")).unwrap();
        let told = news(&root.join("src")).unwrap();
        assert!(told.contains("note 2 from the player: \"too fast\" at wolf and 1 more"), "{told}");
        assert!(said(root, &["--wait"]).unwrap().contains("go there: agentengine notes 2"));
        let list = said(root, &[]).unwrap();
        assert!(list.find("too fast").unwrap() < list.find("dark").unwrap(), "{list}");

        let whole = page(root, &all(root)[0]).join("\n");
        assert!(whole.contains("points at wolf\n  beast {speed: 9}  assets/prefabs/wolf.toml:6"), "{whole}");

        File::create(ten.join("read")).unwrap();
        said(root, &["2", "--done", "speed 9 to 6"]).unwrap();
        assert_eq!(news(root), None);
        let open = said(root, &[]).unwrap();
        assert!(open.contains("dark") && !open.contains("too fast") && open.contains("1 done"), "{open}");
        // A second answer takes nothing away from the first.
        said(root, &["2", "--done", "and 6 to 5"]).unwrap();
        assert_eq!(answers(&root.join(FOLDER).join("2")).len(), 2);
        assert!(said(root, &["3"]).unwrap_err().to_string().contains("there is 2, 10"));
        for wrong in [&["--done", "x"][..], &["2", "--wait"], &["2", "--done", " "], &["add", "x", "--at", "left"]] {
            assert_eq!(said(root, wrong).unwrap_err().kind, Kind::Usage, "{wrong:?}");
        }
    }

    #[test]
    fn what_the_player_thinks_of_an_answer_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let everything = || {
            let mut context = context(root);
            context.most = usize::MAX;
            list(&mut context, root).unwrap();
            context.take()
        };
        let one = note(root, 1, "note.json", json!({"text": "too fast", "by": "player"}));
        said(root, &["1", "--done", "speed 9 to 6"]).unwrap();
        assert!(!everything().contains("says the player"));
        assert_eq!(said(root, &["--wait"]).unwrap_err().kind, Kind::Late);
        fs::write(one.join("verdict-1.json"), json!({"better": true, "text": "yes", "note": null}).to_string())
            .unwrap();
        // The line comes once. Whoever waits hears of it all the same.
        assert_eq!(news(root).unwrap(), "note 1, \"too fast\": better, says the player: \"yes\"");
        assert_eq!(news(root), None);
        assert!(said(root, &["--wait"]).unwrap().contains("done: speed 9 to 6  better, says the player: \"yes\""));
        assert_eq!(said(root, &["--wait"]).unwrap_err().kind, Kind::Late);

        // A second answer is a new question, and what is still wrong is a note that says what it is about.
        said(root, &["1", "--done", "9 to 8"]).unwrap();
        assert!(everything().contains("done: 9 to 8  better, says the player: \"yes\" (about \"speed 9 to 6\")"));
        fs::write(one.join("verdict-2.json"), json!({"better": false, "text": "slow", "note": 2}).to_string()).unwrap();
        note(root, 2, "note.json", json!({"text": "slow", "by": "player", "after": 1, "answer": 2}));
        // Whoever has answered again meanwhile has not answered what they tried.
        said(root, &["1", "--done", "8 to 7"]).unwrap();
        let told = said(root, &["--wait"]).unwrap();
        assert!(told.contains("2  \"slow\"") && !told.contains("better"), "{told}");
        assert!(everything().contains("still wrong, see note 2 (about \"9 to 8\")"), "{}", everything());
        let page = page(root, &all(root)[1]).join("\n");
        assert!(page.contains("they tried the answer to note 1 here, which was: 9 to 8"), "{page}");
        // Both windows are heard, also when the next answer is there already, and a list says it before it counts as told.
        let yes = |text: &str| json!({"better": true, "text": text, "note": null}).to_string();
        fs::write(one.join("verdict-3.json"), yes("fine")).unwrap();
        fs::write(one.join("verdict-3-2.json"), yes("good")).unwrap();
        said(root, &["1", "--done", "7 to 6"]).unwrap();
        fs::write(root.join(FOLDER).join("2/read"), "").unwrap();
        let list = said(root, &[]).unwrap();
        assert!(list.contains("\"fine\" (about \"8 to 7\")") && list.contains("\"good\""), "{list}");
        assert!(news(root).is_none() && !said(root, &[]).unwrap().contains("fine"));
        for wrong in [&["--again"][..], &["1", "--again", "--done", "x"]] {
            assert_eq!(said(root, wrong).unwrap_err().kind, Kind::Usage, "{wrong:?}");
        }
    }

    #[test]
    fn what_a_long_answer_cuts_off_is_not_known() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for number in 1..=6 {
            let one = note(root, number, "note.json", json!({"text": format!("thing {number}"), "by": "player"}));
            fs::write(one.join("done-1.json"), json!({"text": "gone"}).to_string()).unwrap();
            fs::write(one.join("verdict-1.json"), json!({"better": true, "text": "yes"}).to_string()).unwrap();
        }
        let wait = || {
            let mut context = context(root);
            context.most = 4;
            wait(&mut context, root).map(|()| context.take())
        };
        let mut given_up = context(root);
        given_up.cancelled.store(true, std::sync::atomic::Ordering::Release);
        assert!(super::wait(&mut given_up, root).is_err());
        assert!(wait().unwrap().contains("thing 4"));
        let rest = wait().unwrap();
        assert!(rest.contains("thing 5") && rest.contains("thing 6") && !rest.contains("thing 4"), "{rest}");
        assert_eq!(wait().unwrap_err().kind, Kind::Late);
    }

    #[test]
    fn words_that_nobody_can_finish_are_a_note() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let lock = |folder: &Path| {
            let file = File::create(folder.join("writing")).unwrap();
            file.try_lock().unwrap();
            file
        };
        let first = lock(&note(root, 1, "draft.json", json!({"text": "still writing"})));
        // The program is gone, and the file stays.
        drop(lock(&note(root, 2, "draft.json", json!({"text": "it cras"}))));
        // A folder that was only reserved.
        fs::create_dir_all(root.join(FOLDER).join("3")).unwrap();
        let numbers = || all(root).iter().map(|note| note.number).collect::<Vec<_>>();
        assert_eq!(numbers(), [2]);
        drop(first);
        assert_eq!(numbers(), [1, 2]);
    }

    #[test]
    fn a_file_that_nobody_can_read_is_told_and_takes_nothing_away() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        note(root, 1, "note.json", json!([]));
        note(root, 0, "note.json", json!({"text": "zero"}));
        note(root, 2, "note.json", json!({"text": "dark", "point": 3, "when": "never", "log": {"a": 1}}));
        fs::write(note(root, 3, "note.json", json!({})).join("note.json"), "{\"text\": ").unwrap();
        let list = said(root, &[]).unwrap();
        for part in ["2  \"dark\"", "note 1 cannot be read: ", "no object", "note 3 cannot be read: "] {
            assert!(list.contains(part), "{part}: {list}");
        }
        assert!(!list.contains("zero"), "{list}");
        assert!(news(root).unwrap().starts_with("note 2"));
        assert!(said(root, &["1"]).unwrap_err().to_string().contains("no object"));
        let mut context = context(root);
        context.json = true;
        super::list(&mut context, root).unwrap();
        assert!(context.take().contains("\"fault\":\"note 1 cannot be read: "));
        // Whoever was ended while they answered has not answered, and the next one can.
        fs::write(root.join(FOLDER).join("2/done-1.json"), "").unwrap();
        assert!(news(root).unwrap().starts_with("note 2") && all(root)[0].done.is_none());
        said(root, &["2", "--done", "brighter"]).unwrap();
        assert!(all(root)[0].line().contains("done: brighter"));
    }

    #[test]
    fn the_page_has_what_matters_and_says_what_is_old() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        fs::create_dir(root.join("assets")).unwrap();
        fs::write(root.join("assets/new.toml"), "").unwrap();
        fs::write(root.join("assets/old.toml"), "").unwrap();
        let now = std::time::SystemTime::now();
        let hour = Duration::from_secs(3600);
        File::options().write(true).open(root.join("assets/old.toml")).unwrap().set_modified(now - hour).unwrap();
        let when = (now - hour / 2).duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        let hero = json!({"name": "hero", "own": ["legs"], "from": {"legs": "assets/old.toml:3"},
            "values": {"legs": {"speed": 9}, "animator": {"clip": "run"}, "transform": {"position": [1, 2, 3]}}});
        let hedge = json!({"name": "hedge", "passed": true, "values": {"mesh": {"box": {}}},
            "from": {"mesh": "assets/new.toml:1"}});
        let point = json!({"chosen": true, "entity": hedge, "widget": "hud/hearts", "widget_text": "Hearts: 0"});
        let facts = json!({"text": "why", "by": "player", "when": when, "self": hero, "point": point,
            "state": {"hearts": 3, "taken": 0}, "log": [[1.25, "the lamp\nis on"]]});
        note(root, 1, "note.json", facts);
        let page = page(root, &all(root)[0]).join("\n");
        for part in [
            "points at the widget hud/hearts \"Hearts: 0\"\nbehind it is hedge\n",
            "assets/new.toml:1 (that file has changed since)\n  it has no collider, so nothing stops at it",
            "they play hero\n  legs {speed: 9}  assets/old.toml:3\n",
            "  and animator: note.json has them",
            "the game counts {hearts: 3, taken: 0}",
            "told 1.2 s before it: the lamp is on",
        ] {
            assert!(page.contains(part), "{part}\n\n{page}");
        }
    }
}
