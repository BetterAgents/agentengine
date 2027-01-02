//! `notes`: what the player has said in the window, and the way to that moment.
//!
//! The game writes a folder for each, `.x/notes/3`. Nothing in it is ever changed: an answer and a sign that somebody
//! has read it are files of their own. So several agents and windows can be at it at once.
use crate::args::Args;
use crate::games::{self, Game, age, ago};
use crate::launch::{self, Start};
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::show;
use crate::step::Step;
use crate::{compile, play, process};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FOLDER: &str = ".x/notes";
/// As long as this nobody notices that somebody waits for a file.
const OFTEN: Duration = Duration::from_millis(250);
/// A window that starts again is away for a moment.
const AWAY: Duration = Duration::from_secs(20);
/// So many of the last changes of the keys are told.
const HANDS: usize = 8;
/// A component can hold a whole table.
const WIDE: usize = 150;

pub struct Note {
    pub number: u32,
    folder: PathBuf,
    facts: Value,
    done: Option<Value>,
    is_read: bool,
}

fn read(file: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}

impl Note {
    fn open(folder: PathBuf) -> Option<Self> {
        let number = folder.file_name()?.to_str()?.parse().ok()?;
        // A draft is a note when nobody can finish it any more.
        let left = |draft: &Value| {
            let program = Path::new(draft["program"].as_str().unwrap_or_default());
            let is_gone = draft["pid"].as_u64().is_none_or(|pid| !process::is_program(pid as u32, program));
            is_gone && draft["text"].as_str().is_some_and(|text| !text.is_empty())
        };
        let facts = read(&folder.join("note.json")).or_else(|| read(&folder.join("draft.json")).filter(left))?;
        let done = answers(&folder).last().and_then(|file| read(file));
        Some(Self { number, is_read: folder.join("read").exists(), done, facts, folder })
    }
    fn said(&self) -> &str {
        self.facts["text"].as_str().unwrap_or_default()
    }
    fn is_new(&self) -> bool {
        !self.is_read && self.done.is_none()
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
            Some(done) => format!("  done: {}", done["text"].as_str().unwrap_or_default()),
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
        value
    }
    fn file(&self, root: &Path, name: &str) -> Option<String> {
        let file = self.folder.join(name);
        file.exists().then(|| file.strip_prefix(root).unwrap_or(&file).display().to_string())
    }
}

/// The answers to a note, the first one first.
fn answers(folder: &Path) -> Vec<PathBuf> {
    (1..).map(|n| folder.join(format!("done-{n}.json"))).take_while(|file| file.exists()).collect()
}

/// Those of one game, the oldest first.
fn all(root: &Path) -> Vec<Note> {
    let folders = fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten();
    let mut all: Vec<Note> = folders.filter_map(|folder| Note::open(folder.path())).collect();
    all.sort_by_key(|note| note.number);
    all
}

/// The folder of the game around this one. Every command asks for it, so it looks at no folder below.
fn near(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find(|above| above.join(FOLDER).is_dir()).map(Path::to_owned)
}

/// What nobody has read yet, for the end of every answer.
pub fn news(folder: &Path) -> Option<String> {
    let new: Vec<Note> = all(&near(folder)?).into_iter().filter(Note::is_new).collect();
    let first = new.first()?;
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
    let root = near(&context.folder).or_else(|| games::roots(&context.folder).into_iter().next());
    let root = root.unwrap_or_else(|| context.folder.clone());
    let first = args.maybe()?.map(|word| word.text);
    match first.as_deref() {
        Some("add") => {
            let text = args.rest()?.into_iter().map(|word| word.text).collect::<Vec<_>>().join(" ");
            return add(context, &text, at.as_deref());
        }
        _ if at.is_some() => return Err(Problem::usage("`--at` is for `notes add`")),
        None if done.is_some() => {
            return Err(Problem::usage("which note is done?").fix("such as `agentengine notes 3 --done \"TEXT\"`"));
        }
        None if waits => return wait(context, &root),
        None => return list(context, &root),
        Some(_) if waits => return Err(Problem::usage("`--wait` is for the next note, whatever its number")),
        Some(_) => {}
    }
    let number = first.unwrap_or_default();
    let note = all(&root).into_iter().find(|note| note.number.to_string() == number).ok_or_else(|| {
        let known: Vec<String> = all(&root).iter().map(|note| note.number.to_string()).collect();
        let fix = if known.is_empty() { "there is none yet".into() } else { format!("there is {}", known.join(", ")) };
        Problem::usage(format!("there is no note `{number}`")).fix(fix)
    })?;
    match done {
        Some(text) => {
            args.end()?;
            answer(context, &root, &note, text.trim())
        }
        None => {
            let steps = crate::script(context, args.rest()?)?;
            go(context, &root, &note, &steps)
        }
    }
}

/// What is not done, or with `--all` every one.
fn list(context: &mut Context, root: &Path) -> Result<()> {
    let notes = all(root);
    let everything = context.most == usize::MAX;
    let (open, done): (Vec<&Note>, Vec<&Note>) = notes.iter().partition(|note| note.done.is_none());
    let mut lines: Vec<String> = open.iter().map(|note| note.line()).collect();
    if everything {
        lines.extend(done.iter().map(|note| note.line()));
    } else if !done.is_empty() {
        lines.push(format!("{} done: `agentengine notes --all`", done.len()));
    }
    if open.is_empty() {
        lines.insert(0, "the player has said nothing that is open; `notes --wait` waits for it".into());
    }
    let shown: Vec<Value> = notes.iter().filter(|n| everything || n.done.is_none()).map(Note::to_value).collect();
    context.answer(lines, &shown.into(), "`--all`");
    Ok(())
}

/// Until there is one that nobody has read. Those that are there already count, so none is missed between two calls.
fn wait(context: &mut Context, root: &Path) -> Result<()> {
    let has_window = || games::all(root).0.iter().any(|game| game.record.as_ref().is_some_and(|record| record.window));
    let (mut seen, mut looked) = (has_window(), Instant::now());
    let mut last = Instant::now();
    loop {
        let new: Vec<Note> = all(root).into_iter().filter(Note::is_new).collect();
        if !new.is_empty() {
            let mut lines: Vec<String> = new.iter().map(Note::line).collect();
            lines.push(format!("go there: agentengine notes {}", new[0].number));
            context.answer(lines, &new.iter().map(Note::to_value).collect::<Vec<_>>().into(), "`--all`");
            return Ok(());
        }
        context.go_on()?;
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
    context.answer(vec![format!("note {} is kept", value["note"])], &value, "");
    Ok(())
}

/// Say what was changed. The note is no news any more, and whoever plays can read it.
fn answer(context: &mut Context, root: &Path, note: &Note, text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(Problem::usage("`--done` needs what was changed").fix("such as `--done \"run speed 9 to 6\"`"));
    }
    let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let value = json!({"text": text, "when": when});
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
    end_those_of(games::all(root).0, note)?;
    let open = all(root).iter().filter(|note| note.done.is_none()).count();
    let left = if open == 0 { "no other is open".into() } else { format!("{open} still open") };
    context.answer(vec![format!("note {} is done: {text}; {left}", note.number)], &value, "");
    Ok(())
}

/// Tell what an agent needs first, and bring a game to that moment.
fn go(context: &mut Context, root: &Path, note: &Note, steps: &[Step]) -> Result<()> {
    if !context.json {
        let lines = page(root, note);
        context.answer(lines, &Value::Null, "");
    }
    let _ = File::create(note.folder.join("read"));
    let running = games::all(root).0;
    let window = running.iter().find(|game| game.record.as_ref().is_some_and(|record| record.window));
    let (player, build) = (window.map(|game| game.entry.pid), window.and_then(|game| game.record.clone()));
    let mut start = Start {
        build: build.map(|record| record.build).unwrap_or_default(),
        args: vec!["--headless".into()],
        note: note.number,
        keep: launch::KEEP.as_secs(),
        // The player goes on in theirs.
        beside: player.is_some(),
        ..Start::default()
    };
    if start.build.is_empty() {
        start.build = compile::target(&mut Args::new("run", Vec::new()))?;
    }
    let others = end_those_of(running, note)?;
    context.folder = root.to_owned();
    let mut game = launch::quietly(context, &start)?;
    let way = match game.call(context, "note", json!({"go": note.number})) {
        Ok(way) => way.value,
        Err(problem) => {
            launch::end(game)?;
            return Err(lost(problem, note));
        }
    };
    let pid = game.entry.pid;
    let name = if others > 0 { format!(" --game {pid}") } else { String::new() };
    if context.json {
        let value = json!({"note": note.to_value(), "pid": pid, "way": way, "window": player});
        context.say(&value.to_string());
    } else {
        context.say(&reached(note, &way, pid, player, &name).join("\n"));
    }
    if !steps.is_empty() {
        play::run(&mut game, context, steps)?;
    }
    crate::last(context, steps, game)
}

/// Somebody else can be at another note. Returns how many games go on.
fn end_those_of(games: Vec<Game>, note: &Note) -> Result<usize> {
    let of_it = |game: &Game| game.record.as_ref().is_some_and(|record| record.note == note.number);
    let (old, others): (Vec<Game>, Vec<Game>) = games.into_iter().partition(of_it);
    for game in old {
        launch::end(game)?;
    }
    Ok(others.len())
}

/// The moment cannot be reached, and the page above is still worth something.
fn lost(problem: Problem, note: &Note) -> Problem {
    let cause = format!("the game cannot go to the moment of note {} any more: {}", note.number, problem.cause);
    Problem::no(cause)
        .fix("its picture and hands.txt still tell what was wrong. To see it, bring about the same in a new game")
}

fn reached(note: &Note, way: &Value, pid: u32, player: Option<u32>, name: &str) -> Vec<String> {
    let tick = &note.facts["tick"];
    let mut lines = vec![format!("a game stands at that moment, tick {tick} (process {pid}, without a window, held)")];
    if let Some(player) = player {
        lines[0] += &format!("; the window of the player goes on (process {player})");
    }
    if way["played"] == true {
        lines.push(format!(
            "  it has played the last seconds: agentengine{name} film --last 5s then.png; agentengine{name} back 5s"
        ));
    } else if note.folder.join("before.state").exists() {
        let file = note.folder.join("before.state");
        lines.push(format!("  before it: agentengine{name} load {}", file.display()));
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
        lines.push(format!("points at the widget {widget}{sure}"));
    }
    let entity = &point["entity"];
    match entity["name"].as_str() {
        Some(name) => {
            let title = if point["widget"].is_null() { "points at" } else { "behind it is" };
            lines.push(format!("{title} {name}{sure}"));
            lines.extend(values(entity));
        }
        None if point["widget"].is_null() => lines.push(format!("points at nothing that has a name{sure}")),
        None => {}
    }
    if let Some(behind) = point["behind"].as_array() {
        let names: Vec<&str> = behind.iter().filter_map(Value::as_str).collect();
        lines.push(format!("  behind it: {}", names.join(", ")));
    }
    if let Some(name) = facts["self"]["name"].as_str().filter(|name| entity["name"] != *name) {
        lines.push(format!("they play {name}"));
        lines.extend(values(&facts["self"]));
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
    let files = [("picture.png", "the ring is where they point"), ("hands.txt", "all keys and sticks")];
    for (name, what) in files {
        if let Some(file) = note.file(root, name) {
            lines.push(format!("{file}  ({what})"));
        }
    }
    for missing in facts["missing"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(format!("missing: {missing}"));
    }
    if let Some(done) = &note.done {
        lines.push(format!("done already: {}", done["text"].as_str().unwrap_or_default()));
    }
    lines
}

/// The components of an entity, each with the line of the file that it comes from.
fn values(entity: &Value) -> Vec<String> {
    let parts = entity["values"].as_object().into_iter().flatten();
    parts
        .filter(|(name, _)| *name != "id" && *name != "origin")
        .map(|(name, value)| {
            let mut text = show::brief(value);
            if let Some((end, _)) = text.char_indices().nth(WIDE) {
                text.truncate(end);
                text += "..";
            }
            let from = entity["from"][name].as_str().map_or_else(|| "from the code".to_owned(), str::to_owned);
            format!("  {name} {text}  {from}")
        })
        .collect()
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
    fn words_that_nobody_can_finish_are_a_note() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let mine = std::env::current_exe().unwrap();
        let draft = |pid: u32, text: &str| json!({"text": text, "pid": pid, "program": mine.to_string_lossy()});
        note(root, 1, "draft.json", draft(std::process::id(), "still writing"));
        note(root, 2, "draft.json", draft(u32::MAX - 1, ""));
        note(root, 3, "draft.json", draft(u32::MAX - 1, "it cras"));
        // A folder that was only reserved.
        fs::create_dir_all(root.join(FOLDER).join("4")).unwrap();
        assert_eq!(all(root).iter().map(|note| note.number).collect::<Vec<_>>(), [3]);
    }
}
