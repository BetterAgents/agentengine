//! Play a script once for each value, from a single save. Even two values of the same table need separate processes.
mod find;

use crate::args::Args;
use crate::compile::Built;
use crate::games::{self, Game};
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::step::{Action, Step};
use crate::{launch, pictures, play, process, show, suite, wish, words};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const USUAL: usize = 64;

struct Series {
    key: String,
    values: Vec<Value>,
}

fn too_many() -> Problem {
    Problem::usage(format!("more than {USUAL} runs in one sweep")).fix("use --many or give fewer values")
}

impl Series {
    fn parts(text: &str) -> Option<(&str, &str)> {
        let (key, values) = text.split_once('=')?;
        let (key, values) = (key.trim(), values.trim());
        if key.is_empty() || key.contains(['*', '\n', '\r']) || values.is_empty() || values.ends_with(',') {
            return None;
        }
        Some((key, values))
    }

    fn read(text: &str, many: bool) -> Result<Self> {
        let wrong = || {
            Problem::usage(format!("`{text}` needs a path and its values"))
                .fix("such as `player/jump=2..4/0.25` or `wind=low,high`")
        };
        let (key, values) = Self::parts(text).ok_or_else(wrong)?;
        let values = if values.contains("..") && !values.starts_with(['"', '\'', '[', '{']) {
            range(values, many)?
        } else {
            // Like `set`, including strings, arrays and objects containing commas.
            let list = format!("[{values}]");
            let Value::Array(values) = words::json(&list.as_str().into())? else { return Err(wrong()) };
            values
        };
        if values.is_empty() {
            return Err(wrong());
        }
        Ok(Self { key: key.to_owned(), values })
    }
}

fn bounds(text: &str) -> Option<(f64, f64, Option<f64>)> {
    let number = |s: &str| s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let (from, rest) = text.split_once("..")?;
    let (to, step) = match rest.split_once('/') {
        Some((to, step)) => (to, Some(number(step)?)),
        None => (rest, None),
    };
    Some((number(from)?, number(to)?, step))
}

/// Include the far end when a step lands on it. Calculate from the start each time so errors do not add up.
fn range(text: &str, many: bool) -> Result<Vec<Value>> {
    let wrong = || {
        Problem::usage(format!("`{text}` is no range with a step towards its end"))
            .fix("give finite numbers, such as `2..4/0.25` or `4..2/-0.5`")
    };
    let Some((from, to, Some(step))) = bounds(text) else { return Err(wrong()) };
    let steps = (to - from) / step;
    if !steps.is_finite() || steps < 0. || (from != to && from + step == from) {
        return Err(wrong());
    }
    let last = (steps + 4. * f64::EPSILON * steps).floor() as usize;
    if !many && last >= USUAL {
        return Err(too_many());
    }
    let mut values = Vec::new();
    values.try_reserve_exact(last.saturating_add(1)).map_err(|_| wrong())?;
    // `0.1` is one decimal place, also at the third step. Keep integer values usable with integer fields.
    let places = |n: f64| n.to_string().split_once('.').map_or(0, |(_, fraction)| fraction.len());
    let digits = places(from).max(places(step));
    for i in 0..=last {
        let n = step.mul_add(i as f64, from);
        let text = format!("{n:.digits$}");
        values.push(serde_json::from_str(&text).map_err(|_| wrong())?);
    }
    Ok(values)
}

struct Sweep {
    series: Vec<Series>,
    steps: Vec<Step>,
    measure: Vec<String>,
    jobs: Option<usize>,
    find: Option<find::Find>,
}

impl Sweep {
    fn read(context: &Context, args: &mut Args) -> Result<Self> {
        let (many, jobs, measure) = (args.flag("--many"), args.number("--jobs")?, args.list("--measure")?);
        let (find, within) = (args.text("--find")?, args.number("--within")?);
        if jobs == Some(0) {
            return Err(args.wrong("`--jobs` needs at least one game".into()));
        }
        let mut words = args.rest()?;
        let script = words.pop().ok_or_else(|| args.wrong("`sweep` needs a key and a script".into()))?;
        if !(1..=2).contains(&words.len()) {
            return Err(args.wrong("`sweep` needs one or two keys followed by a script in quotes".into()));
        }
        let (series, find) = if let Some(condition) = find {
            let [one] = words.as_slice() else {
                return Err(args.wrong("`--find` needs one numeric range".into()));
            };
            let (series, find) = find::Find::read(&one.text, &condition, within, many)?;
            (vec![series], Some(find))
        } else {
            if within.is_some() {
                return Err(args.wrong("`--within` needs `--find`".into()));
            }
            (words.iter().map(|word| Series::read(&word.text, many)).collect::<Result<Vec<_>>>()?, None)
        };
        if series.len() == 2 && series[0].key == series[1].key {
            return Err(args.wrong(format!("`{}` is given twice", series[0].key)));
        }
        let count = series.iter().try_fold(1usize, |n, key| n.checked_mul(key.values.len()));
        if !many && count.is_none_or(|n| n > USUAL) {
            return Err(too_many());
        }
        let steps = crate::script(context, vec![script])?;
        if steps.is_empty() {
            return Err(args.wrong("`sweep` needs steps to play".into()));
        }
        if wish::is_in(&steps, &outside) {
            return Err(Problem::usage("a step can write outside its copy of the game").fix(
                "use relative filenames without `..` and built-in steps instead of raw file calls or `tune --save`",
            ));
        }
        Ok(Self { series, steps, measure, jobs, find })
    }

    fn grid(&self) -> Result<Vec<Vec<Value>>> {
        let first = &self.series[0].values;
        let second = self.series.get(1).map(|key| &key.values);
        let mut grid = Vec::new();
        let count = first.len().saturating_mul(second.map_or(1, Vec::len));
        grid.try_reserve_exact(count).map_err(|_| Problem::usage("the grid is too large").fix("give fewer values"))?;
        for a in first {
            match second {
                Some(values) => grid.extend(values.iter().map(|b| vec![a.clone(), b.clone()])),
                None => grid.push(vec![a.clone()]),
            }
        }
        Ok(grid)
    }
}

/// The usual steps resolve filenames from the private root. A raw verb can instead take an absolute filename
/// anywhere in its arguments. Admit only the verbs that do not write to a path of the caller's choice.
fn outside(action: &Action) -> bool {
    let escapes = |name: &str| {
        name.contains(['\\', ':'])
            || Path::new(name).components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    };
    match action {
        Action::Shot { file, .. } | Action::Sheet { file, .. } | Action::Record { file, .. } => {
            file.as_deref().is_some_and(escapes)
        }
        Action::Film { file, wish, .. } => {
            file.as_deref().is_some_and(escapes) || wish["clip"].as_str().is_some_and(escapes)
        }
        Action::Motion { plot, .. } => plot.as_deref().is_some_and(escapes),
        Action::Save { name } | Action::Load { name } => escapes(name),
        Action::Call { verb, args } => match verb.as_str() {
            "tune" => !matches!(
                args["do"].as_str(),
                Some("set" | "list" | "changes" | "undo" | "redo" | "choose" | "compare" | "close" | "forget")
            ),
            "act" => args["path"].as_str().is_some_and(|p| p == "tune" || p.starts_with("tune/")),
            "hash" | "state" | "set" | "send" | "step" | "stats" | "log" | "pause" | "resume" | "describe" | "why"
            | "scene" | "scenes" | "scenario" | "scenarios" | "inspect" | "ui" | "player" | "controls" | "input"
            | "hold" | "release" | "axis" => false,
            _ => true,
        },
        _ => false,
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(path: PathBuf) -> Result<Self> {
        fs::create_dir(&path).map_err(|e| Problem::file(&path, &e))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A link in the path of a sweep must never redirect the save or the finished sheet.
fn output(root: &Path, name: &str) -> Result<PathBuf> {
    let x = root.join(".x");
    let out = x.join(name);
    for dir in [&x, &out] {
        if let Err(e) = fs::create_dir(dir)
            && !(e.kind() == std::io::ErrorKind::AlreadyExists && dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
        {
            return Err(Problem::file(dir, &e).fix("use a writable folder here without links"));
        }
    }
    Ok(out)
}

/// Inputs the engine looks up in the game folder. Never follow links, enter a submodule or copy our own work.
fn inputs(root: &Path) -> Result<Vec<PathBuf>> {
    let (mut files, mut open) = (Vec::new(), vec![PathBuf::new()]);
    while let Some(dir) = open.pop() {
        let here = root.join(&dir);
        for entry in fs::read_dir(&here).map_err(|e| Problem::file(&here, &e))? {
            let entry = entry.map_err(|e| Problem::file(&here, &e))?;
            let path = dir.join(entry.file_name());
            let kind = entry.file_type().map_err(|e| Problem::file(&entry.path(), &e))?;
            if kind.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !name.starts_with('.')
                    && !matches!(&*name, "target" | "engine" | "node_modules")
                    && !entry.path().join(".git").exists()
                {
                    open.push(path);
                }
            } else if kind.is_file() && (path.starts_with("assets") || path.extension().is_some_and(|e| e == "toml")) {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// The running build and the only state all trials read. No launch arguments (in particular `--player`) are inherited.
struct Snapshot {
    root: PathBuf,
    exe: PathBuf,
    scratch: Scratch,
    args: Vec<String>,
    files: Vec<PathBuf>,
    next: AtomicUsize,
}

impl Snapshot {
    fn take(context: &Context) -> Result<Self> {
        // `play::find` can undo an interrupted `try`. A sweep only asks the game for a save.
        let mut game = games::find(context)?;
        let record = game.record.as_ref().filter(|r| process::is_program(game.entry.pid, &r.exe));
        let Some(record) = record else {
            return Err(Problem::no("the program of this game is unknown").fix("use `agentengine run` to start it"));
        };
        let exe = record.exe.clone();
        let name = format!("sweep-{}-{}", launch::stamp(), std::process::id());
        let scratch = Scratch::new(output(&game.root, "aside")?.join(name))?;
        let file = scratch.0.join("start.state");
        game.call(context, "save", json!({"file": file}))?;
        let args = vec!["--headless".into(), "--state".into(), file.to_string_lossy().into_owned()];
        let files = inputs(&game.root)?;
        Ok(Self { root: game.root, exe, scratch, args, files, next: AtomicUsize::new(0) })
    }

    /// `--root` gives saves, recordings and the player a private home. The game can also prepare assets or
    /// save tuning from its UI in the working directory itself, so that has to be private too.
    fn prepare(&self, copy: &Path) -> Result<Built> {
        for path in &self.files {
            let to = copy.join(path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| Problem::file(parent, &e))?;
            }
            let from = self.root.join(path);
            fs::copy(&from, &to).map_err(|e| Problem::file(&from, &e))?;
        }
        let name = launch::program_name(&self.exe).to_string_lossy().into_owned();
        Ok(Built { root: copy.into(), exe: self.exe.clone(), name, warnings: 0, voice: false })
    }

    fn rows(&self, context: &Context, sweep: &Sweep, grid: &[Vec<Value>]) -> Vec<Row> {
        suite::each(grid, sweep.jobs, |values| {
            let id = self.next.fetch_add(1, Ordering::Relaxed);
            let mut row = Row { values: values.clone(), ..Row::default() };
            let path = self.scratch.0.join(id.to_string());
            if let Err(mut problem) = self.trial(context, sweep, &mut row, &path, id) {
                // Do not point the reader to a file that has already gone, or include a process number in the table.
                for text in [&mut problem.place, &mut problem.cause, &mut problem.fix] {
                    *text = text
                        .replace(&*path.to_string_lossy(), "<copy>")
                        .replace(&*self.scratch.0.to_string_lossy(), "<sweep>");
                }
                row.failure = Some(problem);
            }
            row
        })
    }

    fn trial(&self, context: &Context, sweep: &Sweep, row: &mut Row, path: &Path, id: usize) -> Result<()> {
        context.go_on()?;
        let _copy = Scratch::new(path.to_owned())?;
        let built = self.prepare(path)?;
        let mut aside = launch::aside(context, &built, &self.args, Some(&sweep.steps))?;
        let game = &mut aside.game;
        // A script may name any relative file. Keep it away from the game's socket, own log and inputs.
        game.root = games::folder(path, "outputs")?;
        let mut own = context.part(game.root.clone(), None);
        own.collect();
        let played = row.play(game, &mut own, sweep);
        // A shot taken before a failed expectation is often the most useful one.
        for (i, file) in own.pictures.iter().enumerate() {
            let name = own.shots.iter().find(|shot| shot.file == *file).map_or_else(
                || file.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                |shot| shot.name.clone(),
            );
            let kept = self.scratch.0.join(format!("{id}-{i}.png"));
            if pictures::size(file).is_none() {
                return Err(Problem::no(format!("the picture `{name}` is missing or was replaced"))
                    .fix("give pictures and saves different filenames"));
            }
            fs::rename(file, &kept).map_err(|e| Problem::file(file, &e))?;
            row.pictures.push((name, kept));
        }
        played.map_err(|mut problem| {
            problem.cause = problem.cause.replace(&format!(" (process {})", game.entry.pid), "");
            problem
        })
    }
}

#[derive(Default)]
struct Row {
    values: Vec<Value>,
    tick: Option<u64>,
    measured: Vec<Value>,
    passes: Option<bool>,
    failure: Option<Problem>,
    pictures: Vec<(String, PathBuf)>,
}

fn change(game: &mut Game, context: &Context, path: &str, value: &Value) -> Result<()> {
    // Prefer the state when both know the name. A wrong value for a real field must keep that field's advice.
    let state = match game.call(context, "state", json!({"paths": [path], "depth": 0})) {
        Ok(_) => return game.call(context, "set", json!({"path": path, "text": value.to_string()})).map(drop),
        Err(problem) if problem.kind == Kind::No => problem,
        Err(problem) => return Err(problem),
    };
    let tune = game.call(context, "tune", json!({"do": "set", "path": path, "value": value}));
    match tune {
        Ok(_) => Ok(()),
        Err(problem)
            if problem.kind == Kind::No
                && (problem.cause.contains("unknown verb")
                    || (!path.contains(".toml") && state.fix.contains("did you mean"))) =>
        {
            Err(state)
        }
        Err(problem) => Err(problem),
    }
}

impl Row {
    fn play(&mut self, game: &mut Game, own: &mut Context, sweep: &Sweep) -> Result<()> {
        for (key, value) in sweep.series.iter().zip(&self.values) {
            change(game, own, &key.key, value)?;
        }
        let mut player = play::Player::new(game, own);
        player.script(&sweep.steps)?;
        if let Some(find) = &sweep.find {
            let (tick, passes) = player.matches(&find.condition)?;
            self.tick = Some(tick);
            self.passes = Some(passes);
        } else if sweep.measure.is_empty() {
            self.tick = Some(game.call(own, "hash", Value::Null)?.tick);
        }
        for path in &sweep.measure {
            let answer = game.call(own, "state", json!({"paths": [path]}))?;
            self.tick = Some(answer.tick);
            let value = match answer.value {
                Value::Object(parts) if parts.len() == 1 => {
                    parts.into_iter().next().map(|(_, v)| v).unwrap_or_default()
                }
                other => other,
            };
            self.measured.push(value);
        }
        Ok(())
    }

    fn labels(&self) -> Vec<String> {
        // Two sides of a narrow threshold can agree to all seven digits of the usual table.
        self.values.iter().map(|v| if self.passes.is_some() { v.to_string() } else { show::brief(v) }).collect()
    }

    fn cells(&self, count: usize) -> Vec<String> {
        let mut cells = self.labels();
        cells.push(self.tick.map_or_else(|| "-".into(), |tick| tick.to_string()));
        cells.extend(self.measured.iter().map(show::brief));
        cells.resize(self.values.len() + 1 + count, "-".into());
        let result = match &self.failure {
            Some(problem) => {
                let mut problem = problem.clone();
                problem.cause = problem.cause.lines().next().unwrap_or_default().to_owned();
                problem.to_string().split_whitespace().collect::<Vec<_>>().join(" ")
            }
            None => match self.passes {
                Some(true) => "pass",
                Some(false) => "fail",
                None => "ok",
            }
            .into(),
        };
        cells.push(result);
        cells
    }

    fn data(&self, finding: bool) -> Value {
        let mut data = json!({"values": self.values, "tick": self.tick, "measured": self.measured,
            "error": self.failure.as_ref().map(Problem::to_value)});
        if finding {
            data["passes"] = self.passes.filter(|_| self.failure.is_none()).into();
        }
        data
    }
}

fn sheet(context: &mut Context, root: &Path, rows: &[Row]) -> Result<Option<PathBuf>> {
    let mut all = Vec::new();
    for row in rows {
        let values = row.labels().join(", ");
        for (label, file) in &row.pictures {
            all.push((format!("{values}  {label}"), file.clone()));
        }
    }
    if all.is_empty() {
        return Ok(None);
    }
    let named = all.iter().map(|(name, file)| (name.as_str(), file.clone())).collect::<Vec<_>>();
    let bytes = pictures::sheet(&named, true)?.bytes(usize::MAX)?;
    let file = output(root, "shots")?.join(format!("sweep-{}-{}.png", launch::stamp(), std::process::id()));
    let mut out = fs::File::create_new(&file).map_err(|e| Problem::file(&file, &e))?;
    if let Err(e) = out.write_all(&bytes) {
        drop(out);
        let _ = fs::remove_file(&file);
        return Err(Problem::file(&file, &e));
    }
    // One finished sheet, never a set of shots for MCP to crop, compare or combine again.
    context.pictures.push(file.clone());
    Ok(Some(file))
}

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let sweep = Sweep::read(context, args)?;
    let grid = sweep.grid()?;
    let snapshot = Snapshot::take(context)?;
    let mut rows = snapshot.rows(context, &sweep, &grid);
    let result = sweep
        .find
        .as_ref()
        .map(|find| find.narrow(&mut rows, |value| snapshot.rows(context, &sweep, &[vec![value]]).remove(0)));
    context.go_on()?;
    let keys = sweep.series.iter().map(|key| key.key.as_str()).collect::<Vec<_>>();
    let mut head = keys.clone();
    head.push("tick");
    head.extend(sweep.measure.iter().map(String::as_str));
    head.push("result");
    let cells = rows.iter().map(|row| row.cells(sweep.measure.len())).collect::<Vec<_>>();
    let table = show::table(&head, &cells);
    let picture = sheet(context, &snapshot.root, &rows);
    let mut data = json!({"keys": keys, "measure": sweep.measure,
        "rows": rows.iter().map(|row| row.data(result.is_some())).collect::<Vec<_>>(),
        "sheet": picture.as_ref().ok().and_then(Option::as_ref)});
    match &result {
        Some(Ok(found)) => data["find"] = found.data.clone(),
        Some(Err(problem)) => data["error"] = problem.to_value(),
        None => {}
    }
    context.answer(table, &data, "use --all for every run");
    if let Some(result) = &result
        && !context.json
    {
        match result {
            Ok(found) => context.say(&found.text),
            Err(problem) => context.say(&problem.to_string()),
        }
    }
    if let Some(file) = picture?
        && !context.json
    {
        context.say(&format!("sheet {}", pictures::named(&file)));
    }
    if let Some(Err(problem)) = result {
        return Err(Problem::told(problem.kind));
    }
    if rows.iter().any(|row| row.failure.is_some()) {
        return Err(Problem::told(Kind::No));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::out::PATIENCE;
    use crate::words::Word;

    fn read(args: &[&str]) -> Result<Sweep> {
        let context = Context::new(PathBuf::new(), None, PATIENCE);
        let mut args = Args::new("sweep", args.iter().copied().map(Word::from).collect());
        Sweep::read(&context, &mut args)
    }

    #[test]
    fn a_grid_keeps_the_first_key_outermost() {
        let sweep = read(&["x=red,blue", "y=2..0/-1", "step", "--measure", "distance(a, b),c", "--jobs", "8"]).unwrap();
        assert_eq!(sweep.measure, ["distance(a, b)", "c"]);
        assert_eq!(sweep.jobs, Some(8));
        assert_eq!(
            json!(sweep.grid().unwrap()),
            json!([["red", 2], ["red", 1], ["red", 0], ["blue", 2], ["blue", 1], ["blue", 0]])
        );
        let list = Series::read(r#"x=[1,2],[3,4],"big, red",{name: yellow}"#, false).unwrap();
        assert_eq!(json!(list.values), json!([[1,2],[3,4],"big, red",{"name": "yellow"}]));
    }

    #[test]
    fn a_range_stops_at_the_last_whole_step() {
        assert_eq!(json!(range("0..0.3/0.1", false).unwrap()), json!([0.0, 0.1, 0.2, 0.3]));
        assert_eq!(json!(range("2..7/2", false).unwrap()), json!([2, 4, 6]));
        assert_eq!(range("2..4/0.25", false).unwrap().len(), 9);
        for text in ["1..2", "1..2/0", "1..2/-1", "1..0/1", "1..1/NaN", "0..inf/1", "0..1/inf", "1..2/1e-90"] {
            assert!(range(text, false).is_err(), "{text}");
        }
    }

    #[test]
    fn find_needs_one_range_one_condition_and_positive_precision() {
        for args in [
            &["x=1", "step", "--within", "1"][..],
            &["x=1,2", "step", "--find", "ok", "--within", "1"],
            &["x=0..1", "y=1", "step", "--find", "ok", "--within", "1"],
            &["x=0..1", "step", "--find", "ok"],
            &["x=0..1/1", "step", "--find", ""],
            &["x=0..1/1", "step", "--find", "ok; step"],
            &["x=0..1/1", "step", "--find", "ok === yes"],
            &["x=0..1/1", "step", "--find", "ok", "--within", "0"],
            &["x=0..1/1", "step", "--find", "ok", "--within", "-1"],
            &["x=0..1/1", "step", "--find", "ok", "--within", "NaN"],
            &["x=0..1/1", "step", "--find", "ok", "--within", "inf"],
            &["x=0..1/1", "step", "--find", "ok", "--jobs", "1", "--jobs", "8"],
        ] {
            assert!(read(args).is_err_and(|e| e.kind == Kind::Usage), "{args:?}");
        }
        for range in ["x=2..2", "x=1..inf", "x=NaN..5", "x=1..2/-1", "x=0..1/0", "x=1..1.0000000000000002"] {
            assert!(read(&[range, "step", "--find", "ok", "--within", "1"]).is_err(), "{range}");
        }
        let sample = |range| read(&[range, "step", "--find", "ok"]).unwrap().grid().unwrap();
        assert_eq!(json!(sample("x=4..-4/-0.01")), json!([[-4], [-2], [0], [2], [4]]));
        assert_eq!(sample("x=-1e308..1e308/1")[2], [json!(0)]);
    }

    #[test]
    fn the_limit_counts_pairs_before_starting_any_games() {
        assert_eq!(read(&["x=1..8/1", "y=1..8/1", "step"]).unwrap().grid().unwrap().len(), 64);
        let large = ["x=1..8/1", "y=1..9/1", "step"];
        assert!(read(&large).is_err_and(|p| p.fix.contains("--many")));
        assert_eq!(read(&[&["--many"][..], &large].concat()).unwrap().grid().unwrap().len(), 72);
        assert!(read(&["x=1..1e300/1", "step"]).is_err_and(|p| p.fix.contains("--many")));
        for args in [
            &["x=", "step"][..],
            &["x=1,,2", "step"],
            &["x=1", "x=2", "step"],
            &["x=1", "y=2", "z=3", "step"],
            &["x=1", "--jobs", "0", "step"],
            &["x=1", "start --player a\nstep"],
            &["x=1", "tune --write"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn only_inputs_come_along_and_links_cannot_redirect_outputs() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for name in ["assets/meshes", ".x/aside", "engine", "target", "other/.git"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in [
            "assets/meshes/part",
            "tune.toml",
            "save.state",
            ".x/aside/old.toml",
            "engine/game.toml",
            "target/old.toml",
            "other/Cargo.toml",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root, root.join("assets/link")).unwrap();
            std::os::unix::fs::symlink(root, root.join(".x/shots")).unwrap();
            assert!(output(root, "shots").is_err());
        }
        let mut files = inputs(root).unwrap();
        files.sort();
        assert_eq!(files, ["assets/meshes/part", "tune.toml"].map(PathBuf::from));
    }

    #[test]
    fn no_filename_can_escape_even_in_a_branch_that_does_not_run() {
        for step in [
            "shot /tmp/out.png",
            "shot ../../out.png",
            r"shot C:\out.png",
            r"save ..\outside",
            "sheet top,side --out /out.png",
            "load ../live",
            "record stop ../new.replay",
            "film { step } ../clip.mp4",
            "motion --plot ../plot.png { step }",
            "call record action=stop",
            "call tune do=save",
            "call tune do=write",
            "call film file=/out",
            "call custom path=/out",
            "tune --save",
            "act tune/save click",
            "call save file=/out",
            "call load file=/in",
        ] {
            let script = format!("if ready {{ step }} else {{ repeat 1 {{ {step} }} }}");
            assert!(read(&["a=0", &script]).is_err_and(|problem| problem.cause.contains("outside")), "{step}");
        }
        assert!(read(&["a=0", "save here; load here; tune speed 3; call hash; shot a/b.png"]).is_ok());
    }
}
