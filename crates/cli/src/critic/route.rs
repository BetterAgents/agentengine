//! `critic --route` takes the same views after the same inputs, in a single held
//! game of its own. See docs/Routes.md for the checks and map measurements.
mod check;
mod map;
mod measure;
mod read;
pub(crate) use read::forbidden;
mod report;
mod revision;
#[cfg(test)]
mod tests;

use self::check::{check, judge};
use crate::args::Args;
use crate::compile;
use crate::launch;
use crate::out::Context;
use crate::pictures::{self, Picture};
use crate::problem::{Kind, Problem, Result};
use crate::step::{Action, Step};
use crate::{calls, engine, games, play, step};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

type Rect = [u32; 4];

struct Review {
    against: Option<PathBuf>,
    compare_art: bool,
    strict: bool,
}

impl Review {
    fn read(context: &Context, args: &mut Args) -> Result<Self> {
        let against = args.text("--against")?.map(|path| context.folder.join(path));
        let compare_art = args.flag("--compare-art");
        if compare_art && against.is_none() {
            return Err(Problem::usage("`--compare-art` needs a baseline")
                .fix("use `--against DIR` with an earlier capture of the same route"));
        }
        Ok(Self { against, compare_art, strict: args.flag("--check") })
    }
}

struct Route {
    seed: u64,
    scene: Option<String>,
    size: [u32; 2],
    setting: String,
    variant: String,
    passes: Vec<String>,
    owners: bool,
    views: Vec<View>,
}

struct View {
    name: String,
    steps: Vec<Step>,
    expect: Vec<Step>,
    subjects: Vec<String>,
    visible: Vec<String>,
    support: Vec<String>,
    free: Option<([f64; 3], [f64; 3], f64)>,
    pan: Option<[f64; 3]>,
    every: u64,
    frames: u32,
    fine: u32,
    crop: Rect,
    mask: Vec<Rect>,
    min_contrast: Option<f64>,
    max_crawl: Option<f64>,
}

impl View {
    fn sight(&self, frame: u32) -> Value {
        let Some((eye, target, fov)) = self.free else {
            return json!("game");
        };
        let pan = self.pan.unwrap_or_default();
        let by = f64::from(frame) / f64::from((self.frames - 1).max(1));
        let moved = |point: [f64; 3]| [0, 1, 2].map(|axis| point[axis] + pan[axis] * by);
        json!({"eye":moved(eye),"target":moved(target),"fov":fov})
    }
}

fn picture(index: usize) -> String {
    format!("{:04}.png", index + 1)
}

fn output(root: &Path, choice: Option<PathBuf>) -> Result<PathBuf> {
    let folder = match choice {
        Some(folder) => folder,
        None => games::folder(root, "critic")?.join(launch::stamp().to_string()),
    };
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent).map_err(|e| Problem::file(parent, &e))?;
    }
    fs::create_dir(&folder)
        .map_err(|e| Problem::file(&folder, &e).fix("give --out a new folder so previous captures stay intact"))?;
    Ok(folder)
}

fn read_png(file: &Path, size: [u32; 2]) -> Result<Picture> {
    if pictures::size(file) != Some(size) {
        return Err(Problem::no(format!("{} is missing or the wrong size", file.display()))
            .fix("keep all the PNG files beside their manifest"));
    }
    let image = Picture::read(file)?;
    if [image.width, image.height] != size.map(|n| n as usize) {
        return Err(Problem::no("the decoded image size changed").fix("use the original route PNGs"));
    }
    Ok(image)
}

/// Record the inputs up to this picture, including the contents of any .play file.
/// Keep names, settings and variant labels independent of the input sequence.
fn inputs(mut fingerprint: u64, steps: &[Step]) -> u64 {
    for step in steps {
        fingerprint = revision::add(revision::add(fingerprint, step.text.as_bytes()), &[0]);
    }
    fingerprint
}

fn play_steps(context: &Context, game: &mut games::Game, steps: &[Step]) -> Result<Vec<Value>> {
    if steps.is_empty() {
        return Ok(Vec::new());
    }
    let mut silent = context.part(context.folder.clone(), None);
    silent.collect();
    play::run(game, &mut silent, steps)?;
    // A completed script has executed these tests. A test inside a branch
    // might never have run, so never infer a pass from its presence there.
    Ok(steps
        .iter()
        .filter(|step| matches!(step.action, Action::Expect { .. } | Action::Until { .. }))
        .map(|step| check(&step.text, Some(true), Value::Null))
        .collect())
}

fn capture(
    context: &Context,
    game: &mut games::Game,
    route: &Route,
    view: &View,
    frame: u32,
    file: &Path,
) -> Result<Value> {
    let sight = view.sight(frame);
    let args = json!({"route":file,"view":sight,"size":route.size,"subjects":view.subjects,
        "support":view.support,"fine":view.fine,"owners":route.owners,"passes":route.passes});
    let mut row = game.call(context, "critic", args)?.value;
    if !row["state"].is_string() || row["size"] != json!(route.size) || row["seed"] != route.seed {
        return Err(Problem::no("the game did not return the requested route frame")
            .fix("check its seed and size and update the engine used by the game"));
    }
    row["view"] = sight;
    if route.owners && !row["owners"].is_null() {
        row["owner_image"] = json!(file.with_extension("owners.png").file_name().and_then(|s| s.to_str()));
    }
    if view.fine > 1 {
        row["reference"] = json!(file.with_extension("fine.png").file_name().and_then(|s| s.to_str()));
    }
    Ok(row)
}

pub(crate) fn run(
    context: &mut Context,
    mut args: Args,
    name: String,
    began: Instant,
    ready: Option<&compile::Built>,
) -> Result<()> {
    let out = args.text("--out")?.map(|path| context.folder.join(path));
    let review = Review::read(context, &mut args)?;
    let target = compile::target(&mut args)?;
    args.end()?;
    let built = match ready {
        Some(built) => built,
        None => &compile::build(context, &target)?,
    };
    context.is_built();
    context.be_patient();
    let source = if name.ends_with(".toml") {
        context.folder.join(&name)
    } else if !name.trim().is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ')) {
        built.root.join("routes").join(format!("{name}.toml"))
    } else {
        return Err(
            Problem::usage("no route name or TOML file").fix("give a name from routes/ or a path ending in .toml")
        );
    };
    let text = fs::read_to_string(&source).map_err(|e| {
        Problem::file(&source, &e).fix("add a route in routes/NAME.toml or pass its TOML path. See docs/Routes.md")
    })?;
    let route = Route::parse(&text, &built.root).map_err(|p| Problem { place: source.display().to_string(), ..p })?;
    let mut replay = vec!["agentengine".to_owned(), "critic".into(), "--route".into(), name];
    replay.extend_from_slice(&target);
    let total = route.views.iter().map(|v| v.frames as usize).sum::<usize>();
    let before = review.against.as_ref().map(|folder| check::baseline(folder, total)).transpose()?;
    // Automated checks keep only the images. Revision data is for manual comparisons.
    let (engine, content, program) = if ready.is_some() {
        (None, Value::Null, None)
    } else {
        let root = context.part(built.root.clone(), None);
        let engine = engine::find(&root)
            .ok()
            .and_then(|(engine, game)| game.ok().map(|_| revision::revision(&engine.folder, true)));
        let content = revision::revision(&built.root, false);
        let program = revision::program(&built.exe);
        (engine, content, program)
    };
    let folder = output(&built.root, out)?;
    let manifest = folder.join("manifest.jsonl");
    let partial = folder.join("partial.jsonl");
    let mut rows = File::create_new(&partial).map_err(|e| Problem::file(&partial, &e))?;
    let mut options = vec!["--headless".to_owned(), "--seed".into(), route.seed.to_string()];
    if let Some(scene) = &route.scene {
        options.extend(["--scene".into(), scene.clone()]);
    }
    let start = Instant::now();
    let mut game = launch::aside(context, built, &options, None)?;
    let startup = start.elapsed().as_secs_f64() * 1000.;
    let mut results = Vec::new();
    let mut walk = map::Walk::default();
    let mut input = revision::START;
    let mut index = 0;
    for view in &route.views {
        calls::tell(|| format!("looking at `{}`", view.name));
        let mut previous = Vec::new();
        let more = step::script(&format!("step {}", view.every), 1)?;
        for frame in 0..view.frames {
            let steps: &[Step] = if frame == 0 {
                &view.steps[..]
            } else if view.every > 0 {
                &more
            } else {
                &[]
            };
            let mut checks = play_steps(context, &mut game.game, steps)
                .map_err(|p| Problem { cause: format!("view `{}`: {}", view.name, p.cause), ..p })?;
            input = inputs(input, steps);
            for step in &view.expect {
                let done = play_steps(context, &mut game.game, std::slice::from_ref(step));
                match done {
                    Ok(met) => checks.extend(met),
                    Err(p) if p.kind == Kind::No => checks.push(check(&step.text, Some(false), p.to_value())),
                    Err(p) => return Err(p),
                }
            }
            let image = picture(index);
            let path = folder.join(&image);
            let mut row = capture(context, &mut game.game, &route, view, frame, &path)?;
            row["version"] = json!(1);
            row["route"] = json!(source.file_stem().and_then(|s| s.to_str()));
            row["name"] = json!(view.name);
            row["replay"] = json!(replay);
            row["frame"] = json!(frame);
            row["input"] = json!(format!("{input:016x}"));
            row["steps"] = json!(steps.iter().map(|s| &s.text).collect::<Vec<_>>());
            row["image"] = json!(image);
            row["setting"] = json!(route.setting);
            row["variant"] = json!(route.variant);
            row["engine"] = json!(engine);
            row["content"] = json!(content);
            row["build"] = json!(target);
            row["program"] = json!(program);
            row["fine"] = json!(view.fine);
            row["crop"] = json!(view.crop);
            row["mask"] = json!(view.mask);
            row["compare_art"] = json!(review.compare_art);
            let now = read_png(&path, route.size)?;
            let reference =
                (view.fine > 1).then(|| read_png(&path.with_extension("fine.png"), route.size)).transpose()?;
            let mut baseline = None;
            if let (Some(dir), Some(earlier)) = (&review.against, &before) {
                let old = &earlier[index];
                if check::compare(old, &mut row, &mut checks, review.compare_art) {
                    baseline = Some(read_png(&dir.join(&image), route.size)?);
                }
            }
            row["metrics"] = measure::measure(
                view,
                &now,
                reference.as_ref(),
                baseline.as_ref(),
                walk.transition(&row),
                &mut previous,
            )?;
            if view.crop != [0, 0, route.size[0], route.size[1]] {
                let file = path.with_extension("crop.png");
                measure::crop(&now, view.crop).write(&file)?;
                row["crop_image"] = json!(file.file_name().and_then(|s| s.to_str()));
            }
            judge(view, &row, &mut checks);
            walk.record(&mut row, now, &mut checks);
            if review.compare_art
                && let Some(earlier) = &before
            {
                check::expectations(&earlier[index], &mut checks);
            }
            row["checks"] = json!(checks);
            row["review"] = json!("unknown");
            writeln!(rows, "{row}").map_err(|e| Problem::file(&partial, &e))?;
            let mut result = json!({"name":view.name,"frame":frame,"image":image,"tick":row["tick"],"checks":checks,
                "state":row["state"],"baseline":row["baseline"],
                "metrics":row["metrics"],"timing":row["timing"]});
            if let Some(map) = row.get("map") {
                result["map"] = map.clone();
            }
            results.push(result);
            index += 1;
        }
    }
    drop(game);
    drop(rows);
    fs::rename(&partial, &manifest).map_err(|e| Problem::file(&manifest, &e))?;
    report::write(context, &folder, &review, results, startup, began)
}
