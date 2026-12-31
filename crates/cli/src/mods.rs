//! `mod`: begin a mod for the game here, tell what the mods do to it, check one, and make the file that players get.
//! The game itself knows all of that, and says it when it is started with `--mod`: see `crates/game/src/mods/tool.rs`.
use crate::args::Args;
use crate::compile::{self, Built, many};
use crate::critic::{self, How};
use crate::new::relative;
use crate::out::{Context, LONG};
use crate::problem::{Kind, Problem, Result, closest};
use crate::{again, doctor, games, kept, suite};
use agentengine_core::portable;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod code;

const COMMANDS: &[&str] = &["new", "api", "list", "check", "test", "pack"];
/// Of what the game says. Another one is of another version.
const FORMAT: u32 = 1;
/// So long a program may take that is only said to be a game, and so many bytes it may print.
const PATIENCE: Duration = Duration::from_secs(60);
const MOST: u64 = 8 << 20;
/// Letters of what it says when it fails.
const REASON: usize = 2000;
/// Ticks that `check` plays.
const TICKS: u64 = 600;
/// Those of `test`, after the tests of the crate.
const FEWER: u64 = 200;
/// So many files of a pack are named.
const NAMED: usize = 20;

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let what = args.next().map(|word| word.text).unwrap_or_default();
    match what.as_str() {
        "new" => new(context, args),
        "api" => code::api(context, args),
        "list" => list(context, args),
        "check" => check(context, args, false),
        "test" => check(context, args, true),
        "pack" => pack(context, args),
        "" => Err(Problem::usage("`mod` needs to know what to do").fix(closest("", COMMANDS))),
        _ => Err(Problem::usage(format!("`mod` has no `{what}`")).fix(closest(&what, COMMANDS))),
    }
}

/// The game that the mod is for.
struct Game {
    /// Mods lie in the folder `mods` in it.
    root: PathBuf,
    runs: Runs,
}

enum Runs {
    Built(Built),
    /// One for players, of which there is nothing but the program.
    Installed(PathBuf),
}

/// What says which game is meant.
struct Which {
    program: Option<String>,
    target: Vec<String>,
}

impl Which {
    fn read(args: &mut Args) -> Result<Self> {
        Ok(Self { program: args.text("--program")?, target: compile::target(args)? })
    }

    fn find(self, context: &mut Context) -> Result<Game> {
        if let Some(program) = self.program {
            let program = installed(&context.folder.join(program))?;
            return Ok(Game { root: context.folder.clone(), runs: Runs::Installed(program) });
        }
        if !context.folder.ancestors().any(|folder| folder.join("Cargo.toml").is_file()) {
            return Err(Problem::usage("there is no game here")
                .fix("go to the folder of a game, or name the program of an installed one with `--program FILE`"));
        }
        let built = compile::build(context, &self.target)?;
        context.is_built();
        Ok(Game { root: built.root.clone(), runs: Runs::Built(built) })
    }
}

/// An application for the Mac is a folder with the program in it.
fn installed(path: &Path) -> Result<PathBuf> {
    let inside = fs::read_dir(path.join("Contents").join("MacOS")).ok();
    let inside = inside.and_then(|files| {
        files.flatten().find(|file| !file.file_name().to_string_lossy().starts_with('.')).map(|file| file.path())
    });
    let program = inside.unwrap_or_else(|| path.to_owned());
    if program.is_file() {
        return Ok(program);
    }
    Err(Problem::usage(format!("{} is no program", path.display())).fix("name the program that starts the game"))
}

impl Game {
    fn ask(&self, context: &Context, asked: &Value) -> Result<Value> {
        let (args, what) = (["--mod".to_owned(), asked.to_string()], "the game");
        let program = match &self.runs {
            Runs::Installed(program) => program,
            Runs::Built(built) => {
                let (status, out, errors) = suite::program(context, built, &args, what)?;
                let reason = said(errors.trim());
                return heard(status.code(), &out, &reason)?.ok_or_else(|| suite::ended(status, &reason));
            }
        };
        // This can be any program at all.
        let folder = program.parent().unwrap_or(&self.root);
        // Large pictures take their time.
        let limits = (context.one(if asked["do"] == "pack" { LONG } else { PATIENCE }), MOST);
        let fix = "name the program that starts the game";
        let none = |why: &str| Problem::no(format!("{} is no game of this engine{why}", program.display())).fix(fix);
        let (status, out, errors) = match suite::alone(context, program, folder, &args, what, None, limits) {
            Err(problem) if problem.kind == Kind::Late => {
                let why = format!(", or it needs more than {} s to begin", limits.0.as_secs());
                return Err(none(&why).fix(format!("{fix}. `--timeout 600` waits longer for it")));
            }
            other => other?,
        };
        let reason: String = said(errors.trim()).chars().take(REASON).collect();
        match heard(status.code(), &out, &reason) {
            Ok(answer) => answer.ok_or_else(|| none("")),
            Err(problem) if problem.fix.is_empty() => {
                Err(problem.fix(format!("if {} is no game of this engine, {fix}", program.display())))
            }
            Err(problem) => Err(problem),
        }
    }
}

/// The answer in what a game has printed, or its own words when it refuses. None if there is neither.
fn heard(code: Option<i32>, out: &str, reason: &str) -> Result<Option<Value>> {
    if reason.contains("there is no argument `--mod`") {
        return Err(Problem::no("this game does not know `--mod`").fix("take a newer version of agentengine-game"));
    }
    match code {
        Some(1 | 2) if !reason.is_empty() => return Err(Problem::no(reason)),
        Some(0) => {}
        _ => return Ok(None),
    }
    match suite::said(out).filter(|answer| answer["format"].is_number()) {
        Some(answer) if answer["format"] != FORMAT => {
            Err(Problem::no("the game tells about its mods in a form that this program does not know")
                .fix("use the `agentengine` of the same version as the game"))
        }
        answer => Ok(answer),
    }
}

/// A text of somebody else in one line, without characters that nobody sees or that turn the others round.
pub fn plain(text: &str) -> String {
    text.replace(portable::hidden, " ")
}

fn said(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}

fn text(value: &Value) -> String {
    plain(value.as_str().unwrap_or_default())
}

fn all<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

/// The name of a mod, and nothing else.
fn name(args: &mut Args) -> Result<String> {
    let name = args.need("the name of a mod")?.text;
    args.end()?;
    named(name)
}

/// The game refuses the same names.
fn named(name: String) -> Result<String> {
    portable::mod_name(&name).map_err(|fault| Problem::usage(fault.cause).fix(fault.fix))?;
    Ok(name)
}

/// The folder of the mod with this name.
fn folder_of(game: &Game, name: &str) -> Result<PathBuf> {
    let mods = game.root.join("mods");
    let folder = mods.join(name);
    if folder.join("mod.toml").is_file() {
        return Ok(folder);
    }
    if folder.is_dir() {
        let problem = Problem::no(format!("{} has no mod.toml", folder.display()));
        return Err(problem.fix("`agentengine mod new` makes a mod with one, under another name"));
    }
    let known: Vec<_> = kept::names(&mods).filter(|one| mods.join(one).join("mod.toml").is_file()).collect();
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    let near = if known.is_empty() { format!("`agentengine mod new {name}` makes it") } else { closest(name, &known) };
    Err(Problem::no(format!("there is no mod `{name}` in {}", mods.display())).fix(near))
}

/// What a game says beside its answer, with the place and the fix of each.
fn notes(says: &Value, folder: &str, lines: &mut Vec<String>) {
    for (key, word) in [("faults", "fault"), ("notes", "note")] {
        for one in all(says, key) {
            let place = text(&one["place"]);
            let place = if place.is_empty() { place } else { format!("{folder}{place}: ") };
            lines.push(format!("{word}: {place}{}", text(&one["cause"])));
            lines.extend(Some(text(&one["fix"])).filter(|fix| !fix.is_empty()).map(|fix| format!("  fix: {fix}")));
        }
    }
}

/// What a file of a mod does, and which entities it makes.
fn changed(one: &Value, before: &str) -> Vec<String> {
    let mut lines = vec![format!("{before}{} {}", text(&one["file"]), text(&one["how"]))];
    lines.extend(one["new"].as_str().map(|new| format!("{before}  new in it: {}", plain(new))));
    lines
}

fn new(context: &mut Context, args: &mut Args) -> Result<()> {
    let with_code = args.flag("--code");
    let which = Which::read(args)?;
    let name = name(args)?;
    let game = which.find(context)?;
    let folder = game.root.join("mods").join(&name);
    let here = relative(&context.folder, &folder);
    if folder.exists() {
        return Err(Problem::no(format!("{here} is there already")).fix("choose another name"));
    }
    let asked = if with_code { json!({"do": "api", "engine": false}) } else { json!({"do": "new"}) };
    let says = game.ask(context, &asked)?;
    let mut files = vec![("mod.toml".to_owned(), manifest(&name, &says))];
    let mut from = String::new();
    if with_code {
        files[0].1 += &code::rights(&name, &says);
        let (own, source) = code::begun(context, &game, &name, &says)?;
        files.extend(own);
        from = source;
    }
    let first = &says["first"];
    if let (Some(file), Some(text)) = (first["file"].as_str(), first["text"].as_str()) {
        let is_scene = file.starts_with("scenes/") && file.ends_with(".toml");
        if !is_scene || file.split('/').any(|part| portable::unfit(part).is_some()) {
            let cause = format!("the game gives a file for {}, outside of the scenes of the mod", plain(file));
            return Err(Problem::no(cause).fix("this answer is not from this engine: use a game that you trust"));
        }
        files.push((file.to_owned(), text.to_owned()));
    }
    for (path, text) in &files {
        let file = folder.join(path);
        let written = fs::create_dir_all(file.parent().unwrap_or(&folder)).and_then(|()| fs::write(&file, text));
        if let Err(e) = written {
            // It is new, so nobody can miss anything in it.
            let _ = fs::remove_dir_all(&folder);
            return Err(Problem::file(&file, &e));
        }
    }
    let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    let mut lines = vec![format!("made {here}: {}", names.join(", "))];
    let mut value = json!({"folder": folder, "files": names, "first": first});
    if with_code {
        lines.push(format!("its code uses agentengine-mod from {from}"));
        lines.push(format!(
            "src/api.rs has what this game lets it do. mod.toml asks for it in `[code]`, and after a change there: \
             agentengine mod api {name}"
        ));
        lines.push(match &game.runs {
            Runs::Built(_) => format!("next: agentengine mod test {name}    (builds it, and plays the game with it)"),
            Runs::Installed(_) => {
                format!("next: agentengine mod pack {name} --program FILE    (builds it, and makes one file of it)")
            }
        });
        if let Some(fix) = doctor::no_guest(&folder) {
            lines.push(format!("fix: Rust cannot build for {} here: {fix}", doctor::GUEST));
            value["fix"] = fix.into();
        }
        context.answer(lines, &value, "");
        return Ok(());
    }
    lines.push(if first["file"].is_string() {
        let [file, entity, scene] = ["file", "entity", "scene"].map(|key| text(&first[key]));
        format!("{file} gives `{entity}` in the scene `{scene}` another color, for a start")
    } else {
        format!("it changes nothing yet, because {}. Put a file of yours into it", text(&first["why"]))
    });
    lines.push("a file replaces that of the game with the same path below assets. NAME.add.toml changes a part".into());
    lines.push(match &game.runs {
        Runs::Built(_) => format!("next: agentengine mod check {name}    (plays the game with it)"),
        Runs::Installed(_) => {
            format!("next: agentengine mod pack {name} --program FILE    (makes the file that the game takes)")
        }
    });
    context.answer(lines, &value, "");
    Ok(())
}

fn manifest(name: &str, says: &Value) -> String {
    let quoted = |value: &Value| toml::Value::String(value.as_str().unwrap_or_default().to_owned()).to_string();
    let mut text = format!("name = \"{name}\"\nversion = \"0.1.0\"\ngame = {}\n", quoted(&says["game"]));
    if says["version"].as_str().is_some_and(|version| !version.is_empty()) {
        text += &format!(
            "needs = {}    # The version of the game, or a later one that fits it.\n",
            quoted(&says["version"])
        );
    }
    text + "about = \"\"    # The player reads this where mods are switched on.\n"
}

fn list(context: &mut Context, args: &mut Args) -> Result<()> {
    let which = Which::read(args)?;
    args.end()?;
    let game = which.find(context)?;
    let says = game.ask(context, &json!({"do": "list"}))?;
    let (mut lines, mut place) = (Vec::new(), 0);
    for one in all(&says, "mods") {
        let is_on = one["on"] == true;
        place += usize::from(is_on);
        let state = if is_on { format!("{place}. ") } else { "off ".into() };
        let about = text(&one["about"]);
        let about = if about.is_empty() { about } else { format!(": {about}") };
        let line = format!("{state}{} {}{about}", text(&one["name"]), text(&one["version"]));
        lines.push(line.trim_end().to_owned());
        if one["fault"].is_string() {
            lines.push(format!("   fault: {}", text(&one["fault"])));
        }
        if one["code"].is_string() {
            lines.push(format!("   its code {}", text(&one["code"])));
        }
        lines.extend(all(one, "files").flat_map(|file| changed(file, "   ")));
    }
    if lines.is_empty() {
        lines.push("there are no mods here. `agentengine mod new NAME` begins one".into());
    } else if place == 0 {
        lines.push("none is on. The player switches them on where the game shows its mods, and starts it again".into());
    }
    notes(&says, "", &mut lines);
    // One that is off does nothing to the game.
    let is_broken = |one: &Value| one["on"] == true && !one["fault"].is_null();
    let is_good = all(&says, "faults").next().is_none() && !all(&says, "mods").any(is_broken);
    if !is_good {
        // A mod whose code alone is broken says so in its own lines.
        let of_code = |one: &Value| !is_broken(one) || one["code"].is_string();
        if all(&says, "faults").next().is_some() || !all(&says, "mods").all(of_code) {
            lines.push("the game starts without any mod until this is repaired".into());
        }
        lines.push("next: repair that or switch the mod off in the game, and then again: agentengine mod list".into());
    }
    context.answer(lines, &says, "`--all` shows all");
    if is_good { Ok(()) } else { Err(Problem::told(Kind::No)) }
}

/// Whoever makes a game runs the code of a mod here without a yes, but only of one whose folder lies in `mods` of the
/// game. The game itself looks at that once more, see `crates/game/src/mods/check.rs`.
fn check(context: &mut Context, args: &mut Args, with_tests: bool) -> Result<()> {
    let what = if with_tests { "test" } else { "check" };
    if args.text("--program")?.is_some() {
        let cause = format!("`mod {what}` plays the game as whoever makes it does, and not the one for players");
        return Err(Problem::usage(cause)
            .fix("go to the folder of the game and leave out `--program`. `mod pack` needs only the program"));
    }
    let ticks = args.number("--ticks")?.unwrap_or(if with_tests { FEWER } else { TICKS });
    let scene = args.text("--scene")?;
    let which = Which::read(args)?;
    let name = named(args.need("the name of a mod")?.text)?;
    let words = args.rest()?;
    let mut start = vec!["--headless".to_owned()];
    start.extend(scene.iter().flat_map(|scene| ["--scene".to_owned(), scene.clone()]));
    let how = if words.is_empty() { None } else { Some(critic::played(context, words, &mut start)?) };
    if scene.is_some() && matches!(how, Some(How::Recording(_))) {
        let problem = Problem::usage("a recording brings its own start, so `--scene` does not go with it");
        return Err(problem.fix("leave out `--scene`, or play a script"));
    }
    let game = which.find(context)?;
    let folder = folder_of(&game, &name)?;
    if how.is_some() && !code::is_in(&folder) {
        let problem = Problem::usage(format!("a script is for the code of a mod, and `{name}` has none"));
        return Err(problem.fix("leave it out. `--scene NAME` and `--ticks` show more of the files"));
    }
    context.be_patient();
    let tests = if with_tests { Some(code::tests(context, &folder, &name)?) } else { None };
    code::build(context, &folder)?;
    let (play, failed) = match (how, &game.runs) {
        (Some(How::Script(steps)), Runs::Built(built)) => {
            let (file, failed) = code::record(context, &game, built, &name, &start, &critic::silent(steps))?;
            (Some(file), failed)
        }
        (Some(How::Recording(file)), _) => (Some(file), None),
        _ => (None, None),
    };
    let mut asked = json!({"do": "check", "name": name, "ticks": ticks, "scene": scene});
    if let Some(file) = &play {
        again::unedited(file)?;
        asked["play"] = json!(std::path::absolute(file).map_err(|e| Problem::file(file, &e))?);
        // It has its own.
        asked["scene"] = Value::Null;
    }
    let mut says = game.ask(context, &asked)?;
    let mut lines: Vec<_> = tests.iter().cloned().collect();
    if let Some(tests) = tests {
        says["tests"] = tests.into();
    }
    if let Some(problem) = &failed {
        says["failed"] = problem.to_value();
        says["good"] = false.into();
        lines.push("the script failed, and only what was played until then is checked".into());
    }
    let played = says["ticks"].as_u64().unwrap_or(0);
    let place = says["scene"].as_str().map_or_else(String::new, |scene| format!(" in the scene `{}`", plain(scene)));
    lines.push(if played > 0 {
        format!("the game was played with {name} for {}{place}", many(played as usize, "tick"))
    } else {
        format!("the game was not played with {name}")
    });
    for (key, word) in [("faults", "fault"), ("notes", "note")] {
        for one in all(&says, key) {
            let tick = one["tick"].as_u64().filter(|tick| *tick > 0);
            let tick = tick.map_or_else(String::new, |tick| format!(" in tick {tick}"));
            lines.push(format!("{word}{tick}: {}", text(&one["text"])));
        }
    }
    lines.extend(all(&says, "files").flat_map(|file| changed(file, "")));
    lines.extend(code::did(&says));
    for one in all(&says, "unsure") {
        lines.push(format!("not known: {}", text(&one["cause"])));
        lines.push(format!("  fix: {}", text(&one["fix"])));
    }
    let is_good = says["good"] == true;
    lines.push(if is_good {
        format!("next: switch {name} on in the game to see it, or: agentengine mod pack {name}    (for players)")
    } else if all(&says, "faults").next().is_some() {
        format!("next: repair that, and then again: agentengine mod {what} {name}")
    } else {
        format!(
            "next: nobody knows yet whether {name} is good. Do what stands there, and then again: agentengine mod \
             {what} {name}"
        )
    });
    context.answer(lines, &says, "`--all` shows all");
    match failed {
        Some(problem) => {
            Err(Problem { cause: format!("the script did not come to its end: {}", problem.cause), ..problem })
        }
        None if is_good => Ok(()),
        None => Err(Problem::told(Kind::No)),
    }
}

fn pack(context: &mut Context, args: &mut Args) -> Result<()> {
    let out = args.text("--out")?;
    let which = Which::read(args)?;
    let name = name(args)?;
    let game = which.find(context)?;
    context.be_patient();
    let folder = folder_of(&game, &name)?;
    let place = match out {
        Some(out) => context.folder.join(out),
        None => games::folder(&game.root, "mods")?,
    };
    // Where the game of whoever makes it looks for mods, and finds this one already.
    let is_own = |own: &PathBuf| *own == place || own.is_dir() && kept::real(own) == kept::real(&place);
    let own = [game.root.join("mods"), game.root.join(".x/saves/mods")];
    if matches!(game.runs, Runs::Built(_)) && own.iter().any(is_own) {
        let place = relative(&context.folder, &place);
        return Err(Problem::usage(format!(
            "in {place} the game would find `{name}` twice, as a folder and as a pack"
        ))
        .fix("leave out `--out`, or name another folder"));
    }
    code::build(context, &folder)?;
    code::names_nobody(context, &folder)?;
    fs::create_dir_all(&place).map_err(|e| Problem::file(&place, &e))?;
    let whole = |path: &Path| std::path::absolute(path).map_err(|e| Problem::file(path, &e));
    let file = whole(&place.join(format!("{name}.mod")))?;
    let packed = if file.exists() { "packed again:" } else { "packed" };
    let mut says = game.ask(context, &json!({"do": "pack", "folder": whole(&folder)?, "file": file}))?;
    let mut lines = Vec::new();
    let is_good = all(&says, "faults").next().is_none();
    if is_good {
        let size = says["bytes"].as_u64().unwrap_or(0).div_ceil(1024);
        let shown = relative(&context.folder, &file);
        lines.push(format!("{packed} {name} {} into {shown} ({size} KB)", text(&says["version"])));
        let files: Vec<_> = all(&says, "files").map(text).collect();
        let more = files.len().saturating_sub(NAMED);
        let more = if more > 0 { format!(" and {more} more, which `--json` names") } else { String::new() };
        lines.push(format!("in it: {}{more}", files.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ")));
        says["file"] = json!(file);
    }
    notes(&says, &format!("{}/", relative(&context.folder, &folder)), &mut lines);
    lines.push(match says["install"].as_str() {
        _ if !is_good => format!("next: repair that, and then again: agentengine mod pack {name}"),
        Some(home) => format!("next: a player puts it into {}, starts the game and switches it on", plain(home)),
        None => "next: a player puts it into `mods` beside the files of the game, and switches it on".into(),
    });
    if is_good && code::is_in(&folder) {
        lines.push("its code runs only after the player has said yes to it there".into());
    }
    context.answer(lines, &says, "`--all` shows all");
    if is_good { Ok(()) } else { Err(Problem::told(Kind::No)) }
}
