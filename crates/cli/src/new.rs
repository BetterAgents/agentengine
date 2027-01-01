//! `new`: the files of a small game that already runs.
//!
//! Everything in `templates/common` goes into every game, and `templates/flat` or `templates/space` on
//! top of it. With `--start` a piece of the group `start` comes on top of that, with the pieces that it needs. A file
//! whose name ends in `.template` loses that ending: it keeps cargo and git from taking `Cargo.toml` and `.gitignore`
//! for their own. In text, `{{name}}` and the others are filled in.
use crate::engine::{self, Game};
use crate::kept::{Kept, real};
use crate::kit::{self, Kit, PHYSICS, START, World};
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::process::ask;
use crate::{add, ahead, calls, compile, kits, setup, shared};
use serde_json::json;
use std::fs;
use std::path::{Component, Path, PathBuf};

include!(concat!(env!("OUT_DIR"), "/templates.rs"));

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// The commit that this program was built from.
const COMMIT: &str = env!("AGENTENGINE_COMMIT");
/// Where it was built. The engine is still there when nobody has moved it.
const HERE: &str = env!("CARGO_MANIFEST_DIR");
/// The name of the folder for the engine as a submodule.
const SUBMODULE: &str = "engine";

/// More steps up than this lead out of the project, and then the whole path is easier to read.
const FAR: usize = 4;

/// The page of a new game, `AGENTS.md`: `templates/common` has it, and these are its parts that differ. A test builds
/// and plays the lines of the two recipes.
const PAGE: &str = "AGENTS.md";
const LINES: [&str; 2] =
    [include_str!("../../../docs/recipes/ten-things.md"), include_str!("../../../docs/recipes/ten-things-in-space.md")];

/// Where the engine of the new game comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Engine {
    Path(PathBuf),
    Git { url: String, rev: String },
}

/// How somebody wants it.
#[derive(Default)]
pub struct Wish {
    /// Two dimensions, or three. The starting point knows it without that.
    pub flat: Option<bool>,
    pub engine: Option<String>,
    /// A piece of the group `start`.
    pub start: Option<String>,
    pub style: Option<String>,
    pub quality: Option<String>,
    /// Do not begin to build it.
    pub waits: bool,
}

/// The starting point with all pieces of its engine.
struct Start {
    engine: engine::Engine,
    kits: Vec<Kit>,
    flaws: Vec<kit::Flaw>,
    name: String,
}

impl Start {
    fn kit(&self) -> &Kit {
        // It was found among them.
        self.kits.iter().find(|kit| kit.name == self.name).unwrap_or(&self.kits[0])
    }
}

pub fn run(context: &mut Context, name: &str, wish: &Wish) -> Result<()> {
    let folder = context.folder.join(name);
    let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || !name.chars().all(plain) {
        return Err(Problem::usage(format!("`{name}` cannot name a game"))
            .fix("start with a letter, then letters, digits, - and _"));
    }
    if let Some(file) = in_the_way(&folder) {
        return Err(Problem::no(format!("{} is not empty: `{file}` is there", folder.display()))
            .fix("choose another name. A repository with nothing but files such as README.md and .gitignore is fine"));
    }
    let made = !folder.exists();
    fs::create_dir_all(&folder).map_err(|e| Problem::file(&folder, &e))?;
    let done = fill_in(context, &name, &folder, wish);
    if done.is_err() && made {
        // Nothing is in it that somebody could miss, and the next try finds its place free.
        let _ = fs::remove_dir_all(&folder);
    }
    done
}

fn fill_in(context: &mut Context, name: &str, folder: &Path, wish: &Wish) -> Result<()> {
    let top = |folder: &Path| ask("git", &["-C", &folder.to_string_lossy(), "rev-parse", "--show-toplevel"]);
    if top(folder).is_none() {
        // As cargo does. Without git the game works as well.
        ask("git", &["init", "-q", &folder.to_string_lossy()]);
    }
    let engine = match wish.engine.as_deref() {
        None => found(folder),
        Some("git") => public(),
        Some("submodule") => submodule(folder, REPOSITORY)?,
        Some(from) => match from.strip_prefix("submodule=") {
            Some(url) => submodule(folder, url)?,
            None if from.contains("://") || from.starts_with("git@") => {
                let (url, rev) = from.rsplit_once('#').unwrap_or((from, ""));
                Engine::Git { url: url.into(), rev: rev.into() }
            }
            None => Engine::Path(context.folder.join(from)),
        },
    };
    if let Engine::Path(path) = &engine
        && !is_engine(path)
    {
        let problem = Problem::usage(format!("there is no Agent Engine in {}", path.display()));
        return Err(problem.fix("name its folder, `git`, `submodule` or an address with `--engine`"));
    }
    let start =
        (wish.start.is_some() || wish.style.is_some()).then(|| find_start(context, &engine, wish)).transpose()?;
    let style = start.as_ref().and_then(|s| s.kit().style.as_ref());
    let quality = wish.quality.as_deref().unwrap_or("balanced");
    if wish.quality.is_some() && style.is_none() {
        return Err(Problem::usage("this starting point has no quality profiles")
            .fix("leave out `--quality` or choose a style with `--style`"));
    }
    let profile = kit::QUALITIES.iter().position(|&q| q == quality).ok_or_else(|| {
        Problem::usage(format!("no quality profile `{quality}`")).fix("choose economy, balanced or high")
    })?;
    let flat = match (start.as_ref().map(|start| start.kit().world), wish.flat) {
        (Some(World::Space), Some(true)) | (Some(World::Flat), Some(false)) => {
            let world = if wish.flat == Some(true) { "space" } else { "flat" };
            let name = start.as_ref().map(|start| start.name.clone()).unwrap_or_default();
            return Err(Problem::usage(format!("`{name}` is a game of the world `{world}`"))
                .fix("leave out `--flat` and `--space`"));
        }
        (Some(World::Flat), _) => true,
        (Some(World::Space), _) => false,
        (_, flat) => flat.unwrap_or(false),
    };
    let mut values = values(name, folder, &engine);
    let kind = if flat { "flat" } else { "space" };
    // All of them in every game: then what one has built fits the next one, whatever its kind, and a piece that is added
    // later makes nobody wait for the whole engine once more. Compared with one of them it costs 8 % of the first build.
    let mut features = PHYSICS.to_vec();
    if let Some(start) = &start {
        for &feature in &start.kit().features {
            if !features.contains(&feature) {
                features.push(feature);
            }
        }
    }
    values.push(("features", features.iter().map(|one| format!("{one:?}")).collect::<Vec<_>>().join(", ")));
    let begins = start.as_ref().map(|start| start.kit().game()).unwrap_or_default();
    // What is later replaces the first. A starting point with a state of its own needs no example.
    let example = !begins.iter().any(|file| file.to == "src/state.rs");
    let own = begins.iter().find(|file| file.to == PAGE);
    let own = own.map(|file| fs::read_to_string(&file.from).map_err(|e| Problem::file(&file.from, &e))).transpose()?;
    let (map, lines) = page(flat, own.as_deref());
    // First, so that the others are filled in there too.
    values.splice(0..0, [("map", map), ("lines", lines)]);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for part in ["common", kind].into_iter().take(1 + usize::from(example)) {
        for (path, content) in FILES {
            let Some(path) = path.strip_prefix(part).and_then(|path| path.strip_prefix('/')) else { continue };
            // Others are parts of the page.
            if !path.ends_with(".md") {
                put(&mut files, path.strip_suffix(".template").unwrap_or(path), content.to_vec());
            }
        }
    }
    let value = |key: &str| values.iter().find(|(own, _)| *own == key).map_or("", |(_, value)| value.as_str());
    for file in begins.into_iter().filter(|file| file.to != PAGE) {
        let mut content = fs::read(&file.from).map_err(|e| Problem::file(&file.from, &e))?;
        if file.to.ends_with(".rs") {
            let code = called(&String::from_utf8_lossy(&content), value("name"), value("title"));
            content = if file.to == "src/main.rs" { entry(code) } else { code }.into_bytes();
        } else if file.to == "assets/menus.toml" {
            content = titled(&String::from_utf8_lossy(&content), value("title")).into_bytes();
        } else if style.is_some() && file.to == "assets/scenes/main.toml" {
            content = choose_quality(&content, quality)?;
        }
        put(&mut files, &file.to, content);
    }
    let mut count = 0;
    // An older engine has no library of its own.
    let alone = match &engine {
        Engine::Path(path) => !shared::is_in(path),
        Engine::Git { rev, .. } if rev == COMMIT => false,
        Engine::Git { .. } => !engine::fetch(context, &source(&engine, folder, "crates/game"))
            .is_ok_and(|engine| shared::is_in(&engine.folder)),
    };
    for (path, content) in files {
        let file = folder.join(path);
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(|e| Problem::file(folder, &e))?;
        }
        let text = |text: &str| if alone { one_file(&fill(text, &values)) } else { fill(text, &values) };
        let mut filled = std::str::from_utf8(&content).map(|own| text(own).into_bytes()).unwrap_or(content);
        match fs::read_to_string(&file) {
            Ok(old) => filled = with(&old, &String::from_utf8_lossy(&filled), file.extension().is_some()).into_bytes(),
            Err(_) => count += 1,
        }
        fs::write(&file, filled).map_err(|e| Problem::file(&file, &e))?;
    }
    // Here and not only before the first build, which can also be a `cargo run` typed by hand.
    let ready = Kept::here().and_then(|kept| kept.plant(folder, &["build"]));
    // `new .` makes it here.
    let away = folder.strip_prefix(&context.folder).unwrap_or(folder).display().to_string();
    let read = Path::new(&away).join(PAGE).display().to_string();
    let (shown, go) = if away.is_empty() { (name.to_owned(), away) } else { (away.clone(), format!("cd {away} && ")) };
    let source = match &engine {
        Engine::Path(path) => format!("the engine in {}", relative(folder, path)),
        Engine::Git { url, rev } => format!("{url} at {}", if rev.is_empty() { "its newest commit" } else { rev }),
    };
    let from = start.as_ref().map(|start| format!(" from {}", start.name)).unwrap_or_default();
    let mut text = vec![format!(
        "made {shown}, a game in {} dimensions{from} with {} and {source}",
        if flat { "two" } else { "three" },
        compile::many(count, "file")
    )];
    let mut value = json!({"folder": folder, "files": count});
    if let Some(start) = &start {
        let game = Game {
            root: folder.to_owned(),
            features: features.into_iter().map(str::to_owned).collect(),
            crates: vec![folder.join("src").join("main.rs")],
        };
        let own = std::slice::from_ref(&start.name);
        let done = add::plan(&start.engine, &game, &start.kits, &start.flaws, own, false, false)?;
        done.apply(&game.root)?;
        let needs: Vec<&str> = done.kits.iter().filter(|name| **name != start.name).map(String::as_str).collect();
        if !needs.is_empty() {
            let many = compile::many(needs.len(), "finished piece");
            text.push(format!("it is made of {many}, which belong to the game now. kits.toml names them"));
        }
        // Each file that was copied is in the answer to `--json`, and how the game is used on its page.
        text.extend(done.notes.iter().cloned());
        text.extend(done.todo.iter().map(|todo| format!("todo: {todo}")));
        value["kits"] = json!(done.kits);
        value["copied"] = json!(done.copied);
        value["use"] = start.kit().usage.as_str().into();
        if let Some(style) = style {
            let edit = format!("assets/prefabs/quality/{quality}.toml");
            let review = format!("agentengine critic --route {} --release --check", style.route);
            text.push(format!("{} at {quality}. {}", style.name, style.profiles[profile]));
            text.push(format!("edit {edit} or choose another prefab in assets/scenes/main.toml"));
            text.push(format!("review with `{go}{review}`"));
            value["style"] = json!({"name":style.name, "quality":quality, "profile":style.profiles[profile],
                "file":edit, "route":style.route, "review":review});
        }
    }
    if start.is_none() {
        text.extend(others(&engine));
    }
    text.extend(setup::write(folder).said());
    if !wish.waits && Kept::here().is_some() {
        ahead::plan(folder);
    }
    text.push(format!(
        "read {read} first: where everything is, how a round goes, lines to copy, which command answers which question"
    ));
    text.push(format!("next: {go}agentengine run \"step 60; state\"    ({})", begun(context, folder, wish, ready)));
    text.extend(claimed(folder).map(|(manifest, member)| {
        format!("fix: add \"{member}\" to `exclude` in {}, whose `members` would take it in", manifest.display())
    }));
    kits::whole(context, text, &value);
    Ok(())
}

/// What the page of a game says about this one: where everything is, and the lines to write more. `own` is the page of a
/// starting point, whose code has many such lines already.
fn page(flat: bool, own: Option<&str>) -> (String, String) {
    let kind = if flat { "flat" } else { "space" };
    let part = |name: &str| {
        let own = FILES.iter().find(|(path, _)| *path == format!("{kind}/{name}.md"));
        own.map_or("", |(_, text)| std::str::from_utf8(text).unwrap_or_default()).trim()
    };
    let recipe = if flat { LINES[0] } else { LINES[1] };
    match own {
        Some(own) => {
            let (_, map) = own.split_once('\n').unwrap_or_default();
            let name = if flat { "ten things" } else { "ten things in space" };
            (map.trim().to_owned(), format!("`agentengine recipes {name}` has the lines that almost every game needs."))
        }
        None => {
            let lines = recipe.split_once("```toml").and_then(|(_, rest)| rest.split_once("\n```sh"));
            let lines = lines.map_or("", |(lines, _)| lines.trim_end());
            (
                part("map").to_owned(),
                format!(
                    "{}\n\n## Lines that almost every game needs\n\nEach stands at its place in \
             `src/state.rs`, and most other things are written like one of them.\n\n```toml{lines}",
                    part("parts")
                ),
            )
        }
    }
}

/// A file that is more than a repository has before anything is in it: what a page of a service for Git puts there, the
/// settings of an editor or an agent, texts. `new` writes over none of them.
fn in_the_way(folder: &Path) -> Option<String> {
    let mut names = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
    let fine = |name: &str| {
        name.starts_with('.')
            || ["LICENSE", "LICENCE", "COPYING", "README"].iter().any(|word| name.to_uppercase().starts_with(word))
            || Path::new(name).extension().is_some_and(|end| end == "md")
    };
    names.find(|name| !fine(name))
}

/// A later file with the same name takes the place of the first.
fn put(files: &mut Vec<(String, Vec<u8>)>, name: &str, content: Vec<u8>) {
    match files.iter_mut().find(|(own, _)| own == name) {
        Some((_, old)) => *old = content,
        None => files.push((name.to_owned(), content)),
    }
}

/// What somebody has written, and ours below it: a whole text, or the lines that a file such as `.gitignore` lacks.
fn with(old: &str, ours: &str, text: bool) -> String {
    if old.contains(ours.trim()) {
        return old.to_owned();
    }
    let has = |line: &&str| !line.trim().is_empty() && old.lines().any(|old| old.trim() == line.trim());
    let ours: Vec<&str> = ours.lines().filter(|line| text || !has(line)).collect();
    let gap = if old.trim().is_empty() { "" } else { "\n\n" };
    format!("{}{gap}{}\n", old.trim_end(), ours.join("\n")).trim_start().to_owned()
}

/// Begin with the first build while somebody still reads, and say how long it takes. `ready` is what a game before this
/// one has left.
fn begun(context: &Context, folder: &Path, wish: &Wish, ready: Option<bool>) -> String {
    let long = match ready {
        Some(true) => "the engine is there, from a game before this one",
        Some(false) => "a part of the first build is there, from a game before this one",
        None => "it takes 1 to 3 minutes, and up to 10 when others work on this computer",
    };
    if wish.waits {
        return long.into();
    }
    match calls::begin(context, folder, "build") {
        Ok(()) => format!("its first build has begun; {long}"),
        Err(_) => long.into(),
    }
}

/// That there are whole games to begin with, for somebody who has made a small one.
fn others(engine: &Engine) -> Option<String> {
    let name = |kits: Vec<Kit>| {
        let names: Vec<&str> = kits.iter().filter(|kit| kit.is_start()).map(Kit::short).collect();
        (!names.is_empty()).then(|| names.join("|"))
    };
    let names = match engine {
        Engine::Path(folder) => name(kit::all(&folder.join("kits")).0)?,
        // To look into it would take a download.
        Engine::Git { .. } => "NAME".into(),
    };
    Some(format!("a whole game to begin with instead: --start {names}. `agentengine kits {START}` shows them"))
}

/// The starting point with this name, in the engine that the new game will have.
fn find_start(context: &Context, engine: &Engine, wish: &Wish) -> Result<Start> {
    let engine = match engine {
        Engine::Path(folder) => engine::Engine { folder: folder.clone() },
        Engine::Git { .. } => engine::fetch(context, &source(engine, Path::new(""), "crates/game"))?,
    };
    let (all, flaws) = kit::all(&engine.kits()?);
    engine.whole(&all)?;
    let (starts, others): (Vec<Kit>, Vec<Kit>) = all.into_iter().partition(Kit::is_start);
    let name = match (wish.start.as_deref(), wish.style.as_deref()) {
        (Some(name), _) => name,
        (None, Some(style)) => {
            let matching: Vec<_> =
                starts.iter().filter(|k| k.style.as_ref().is_some_and(|s| s.name == style)).collect();
            let preferred: Vec<_> =
                matching.iter().copied().filter(|k| k.style.as_ref().is_some_and(|s| s.primary)).collect();
            match (matching.as_slice(), preferred.as_slice()) {
                ([only], _) | (_, [only]) => only.name.as_str(),
                ([], _) => {
                    let mut names =
                        starts.iter().filter_map(|k| k.style.as_ref().map(|s| s.name.as_str())).collect::<Vec<_>>();
                    names.sort_unstable();
                    names.dedup();
                    let fix = if names.is_empty() {
                        "choose a start with `agentengine kits start`".to_owned()
                    } else {
                        format!("choose one of {}", names.join(", "))
                    };
                    return Err(Problem::usage(format!("no style `{style}` in this engine")).fix(fix));
                }
                _ => {
                    return Err(Problem::usage(format!("several starts offer `{style}`")).fix(format!(
                        "add `--start` with {}",
                        matching.iter().map(|k| k.short()).collect::<Vec<_>>().join(" or ")
                    )));
                }
            }
        }
        (None, None) => return Err(Problem::usage("no starting point").fix("give `--start` or `--style`")),
    };
    if starts.is_empty() {
        return Err(Problem::no(format!("there is no starting point `{name}`, and no other"))
            .fix("leave out `--start`, and add pieces: `agentengine kits` lists them"));
    }
    let name = match kits::one(&starts, name) {
        Ok(kit) => {
            if let Some(style) = &wish.style
                && kit.style.as_ref().is_none_or(|s| &s.name != style)
            {
                return Err(Problem::usage(format!("`{}` does not offer the `{style}` style", kit.name))
                    .fix("leave out `--style` to keep this start, or use `--style` on its own"));
            }
            kit.name.clone()
        }
        Err(problem) if problem.fix.starts_with("did you mean") => return Err(problem),
        Err(problem) => {
            let known: Vec<&str> = starts.iter().map(Kit::short).collect();
            return Err(problem.fix(format!("use one of: {}. `agentengine kits {START}` tells more", known.join(", "))));
        }
    };
    Ok(Start { engine, kits: starts.into_iter().chain(others).collect(), flaws, name })
}

/// Replace only the quality prefab on a new start. Keep the scene's comments and formatting.
fn choose_quality(scene: &[u8], quality: &str) -> Result<Vec<u8>> {
    let scene = String::from_utf8_lossy(scene);
    let mut found = false;
    let result = scene
        .split_inclusive('\n')
        .map(|line| {
            if line.split_once('=').is_some_and(|(key, value)| {
                key.trim() == "prefab" && value.trim_start().starts_with("\"quality/balanced\"")
            }) {
                found = true;
                line.replacen("\"quality/balanced\"", &format!("\"quality/{quality}\""), 1)
            } else {
                line.to_owned()
            }
        })
        .collect::<String>();
    if !found {
        return Err(Problem::no("the start has no quality prefab in assets/scenes/main.toml")
            .fix("give its environment entity `prefab = \"quality/balanced\"`"));
    }
    Ok(result.into_bytes())
}

fn is_engine(folder: &Path) -> bool {
    folder.join("crates").join("agentengine").join("Cargo.toml").is_file()
}

/// The engine that is already there: in the repository of the new game, or where this program was built.
pub fn found(folder: &Path) -> Engine {
    for above in folder.ancestors().skip(1) {
        if is_engine(above) {
            return Engine::Path(above.to_owned());
        }
        let modules = fs::read_to_string(above.join(".gitmodules")).unwrap_or_default();
        let paths = modules.lines().filter_map(|line| line.trim().strip_prefix("path = "));
        if let Some(path) = paths.map(|path| above.join(path)).find(|path| is_engine(path)) {
            return Engine::Path(path);
        }
    }
    let built = Path::new(HERE).join("..").join("..");
    // `cargo install --git` builds in a folder that cargo can remove at any time.
    let passing = HERE.replace('\\', "/").contains("/git/checkouts/");
    match real(&built) {
        Some(built) if is_engine(&built) && !passing => Engine::Path(built),
        _ => public(),
    }
}

/// The public repository at the commit of this program.
pub fn public() -> Engine {
    Engine::Git { url: REPOSITORY.into(), rev: COMMIT.into() }
}

fn submodule(folder: &Path, url: &str) -> Result<Engine> {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(folder).args(args).output();
        let out = out.map_err(|e| Problem::no(format!("git does not start: {e}")))?;
        let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if out.status.success() { Ok(()) } else { Err(Problem::no(format!("git submodule: {said}"))) }
    };
    git(&["submodule", "add", "--", url, SUBMODULE])?;
    Ok(Engine::Path(folder.join(SUBMODULE)))
}

/// How `Cargo.toml` of a game names a crate of the engine.
pub fn source(engine: &Engine, folder: &Path, inside: &str) -> String {
    match engine {
        Engine::Path(path) => format!("path = {:?}", format!("{}/{inside}", relative(folder, path))),
        Engine::Git { url, rev } if rev.is_empty() => format!("git = {url:?}"),
        Engine::Git { url, rev } => format!("git = {url:?}, rev = {rev:?}"),
    }
}

fn values(name: &str, folder: &Path, engine: &Engine) -> Vec<(&'static str, String)> {
    let inside = match engine {
        Engine::Path(path) => {
            path.strip_prefix(folder).ok().map(|path| format!("exclude = [{:?}]\n", path.to_string_lossy()))
        }
        Engine::Git { .. } => None,
    };
    let title: String = name
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| part[..1].to_uppercase() + &part[1..] + " ")
        .collect();
    vec![
        ("name", name.to_owned()),
        ("title", title.trim_end().to_owned()),
        ("crate", name.replace('-', "_")),
        ("engine", source(engine, folder, "crates/game")),
        ("shared", source(engine, folder, "crates/shared")),
        ("exclude", inside.unwrap_or_default()),
        ("rust", env!("AGENTENGINE_RUST").to_owned()),
    ]
}

pub fn fill(text: &str, values: &[(&str, String)]) -> String {
    values.iter().fold(text.to_owned(), |text, (key, value)| text.replace(&format!("{{{{{key}}}}}"), value))
}

/// A file of a new game without the lines for the library of the engine, and what is said above them.
fn one_file(text: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if ["agentengine-shared", "agentengine_shared", shared::LINES[0]].iter().any(|part| line.contains(part)) {
            let is_said = |line: &&str| line.starts_with("# ") || line.trim_start().starts_with("// ");
            while lines.last().is_some_and(is_said) {
                lines.pop();
            }
        } else {
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

/// A starting point can replace the modules of the template but use its ordinary entry point.
/// Only when creating that game, give it the current entry point. Leave custom programs alone.
pub const MAIN: &str = include_str!("../templates/common/src/main.rs");

fn entry(code: String) -> String {
    const USUAL: &str = "agentengine_game::run::<state::State>();";
    // A room for several players has `net::lobby` in its place. Nothing else may be there.
    let parts = code.split_once("fn main() {\n    ").and_then(|(modules, rest)| {
        let call = rest.strip_suffix("\n}\n").filter(|call| !call.contains('\n') && call.ends_with(';'))?;
        let ours = [USUAL, "agentengine_game::net::"].iter().any(|start| call.starts_with(start));
        (ours && (modules.is_empty() || modules.ends_with('\n'))).then_some((modules, call))
    });
    match (parts, MAIN.split_once("\n\n")) {
        (Some((modules, call)), Some((_, main))) => format!("{modules}{}", main.replace(USUAL, call)),
        _ => code,
    }
}

/// The code of a starting point is a game with a name of its own, where the new game puts its name.
fn called(code: &str, name: &str, title: &str) -> String {
    let line = |line: &str| {
        for (key, value) in [("const NAME: &str = \"", name), ("settings.title = \"", title)] {
            if let Some((before, rest)) = line.split_once(key)
                && let Some((_, after)) = rest.split_once('"')
            {
                return format!("{before}{key}{value}\"{after}\n");
            }
        }
        format!("{line}\n")
    };
    code.lines().map(line).collect()
}

/// The same for the pages of `system/menus`, whose title is the first line with this key. Left empty, they ask the
/// settings.
fn titled(table: &str, title: &str) -> String {
    let own = |line: &&str| line.starts_with("title = \"") && !line.starts_with("title = \"\"");
    match table.lines().take_while(|line| !line.starts_with('[')).find(own) {
        Some(line) => table.replacen(line, &format!("title = \"{title}\""), 1),
        None => table.to_owned(),
    }
}

/// The way from one folder to another, as every system reads it.
pub fn relative(from: &Path, to: &Path) -> String {
    let real = |path: &Path| real(path).unwrap_or_else(|| path.to_owned());
    let (from, to) = (real(from), real(to));
    let (a, b): (Vec<Component>, Vec<Component>) = (from.components().collect(), to.components().collect());
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    if same == 0 || a.len() - same > FAR {
        // Another drive of Windows, or a place that has nothing to do with this one.
        return to.to_string_lossy().replace('\\', "/");
    }
    let up = std::iter::repeat_n("..".to_owned(), a.len() - same);
    let down = b[same..].iter().map(|part| part.as_os_str().to_string_lossy().into_owned());
    up.chain(down).collect::<Vec<_>>().join("/")
}

/// The workspace above that would take the new game for one of its members, and how it would call it.
fn claimed(folder: &Path) -> Option<(PathBuf, String)> {
    for above in folder.ancestors().skip(1) {
        let manifest = above.join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest) else { continue };
        let Some(workspace) = text.parse::<toml::Table>().ok().and_then(|mut table| table.remove("workspace")) else {
            continue;
        };
        let own = folder.strip_prefix(above).ok()?.to_string_lossy().replace('\\', "/");
        let fits = |pattern: &str| {
            let (pattern, own): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), own.split('/').collect());
            pattern.len() == own.len() && pattern.iter().zip(&own).all(|(p, o)| *p == "*" || p == o)
        };
        let lists = |key: &str| {
            let items = workspace.get(key).and_then(|list| list.as_array()).cloned().unwrap_or_default();
            items.iter().filter_map(|item| item.as_str()).any(|item| fits(item) || own == item)
        };
        return (lists("members") && !lists("exclude")).then_some((manifest, own));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_selects_a_prefab_and_leaves_other_text_alone() {
        let scene = "[entities.sky]\n  prefab = \"quality/balanced\" # profile\n# prefab = \"quality/balanced\"\n";
        assert_eq!(choose_quality(scene.as_bytes(), "balanced").unwrap(), scene.as_bytes());
        let high = choose_quality(scene.as_bytes(), "high").unwrap();
        assert_eq!(high, scene.replacen("quality/balanced", "quality/high", 1).as_bytes());
        assert!(choose_quality(b"[entities.sky]\nsky = {}", "high").is_err());
    }

    /// An agent copies the calls of the guide as they stand. `guide.rs` has them all, with the prelude alone.
    #[test]
    fn what_the_guide_names_compiles_as_it_stands() {
        let read = |file: &str| fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
        let (guide, code) = (read("templates/common/AGENTS.md.template"), read("../game/src/guide.rs"));
        let all = guide.split_once("## How it is written").unwrap().1.split_once("## Before you call").unwrap().0;
        let tight = |text: &str| text.split_whitespace().collect::<String>();
        let here = tight(code.split_once("#[test]").unwrap().0);
        let mut seen = 0;
        for code in all.split('`').skip(1).step_by(2) {
            // Names, files and settings of a scene are no calls, and `f64::sin` is what nobody should use.
            let is_call = code.contains(['(', ')']) || code.contains("::");
            if !is_call || code.contains("f64::sin") {
                continue;
            }
            seen += 1;
            let code = tight(code).replace("panel(|ui|..)", "panel(|ui|{");
            assert!(here.contains(&code), "the guide says `{code}`, and crates/game/src/guide.rs does not show it");
        }
        assert!(seen > 15, "only {seen} calls were found in the guide");
    }

    #[test]
    fn ways_between_folders() {
        let way = |a: &str, b: &str| relative(Path::new(a), Path::new(b));
        assert_eq!(way("/no/games/ball", "/no/engine"), "../../engine");
        assert_eq!(way("/no/ball", "/no/ball/engine"), "engine");
        assert_eq!(way("/no/a/b/c/d/ball", "/no/engine"), "/no/engine");
    }

    #[test]
    fn a_repository_keeps_what_is_in_it() {
        let folder = tempfile::tempdir().unwrap();
        for name in [".gitignore", "README.md", "LICENSE", "CLAUDE.md"] {
            fs::write(folder.path().join(name), "").unwrap();
        }
        assert_eq!(in_the_way(folder.path()), None);
        fs::write(folder.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(in_the_way(folder.path()).as_deref(), Some("Cargo.toml"));
        assert_eq!(with("*.log\n/target/\n", "/target/\n/.x/\n", false), "*.log\n/target/\n\n/.x/\n");
        assert_eq!(with("# Mine\n", "# Game\n\nText\n", true), "# Mine\n\n# Game\n\nText\n");
        assert_eq!(with("", "/.x/\n", false), "/.x/\n");
    }

    #[test]
    fn one_page_is_enough_to_begin_with() {
        let common = FILES.iter().find(|(path, _)| *path == "common/AGENTS.md.template").unwrap().1;
        let whole = |flat: bool, own: Option<&str>| {
            let (map, lines) = page(flat, own);
            fill(std::str::from_utf8(common).unwrap(), &[("map", map), ("lines", lines), ("title", "Ball".into())])
        };
        let starts = Path::new(HERE).join("../../kits/start");
        let mut pages = vec![("flat".to_owned(), whole(true, None)), ("space".into(), whole(false, None))];
        for (_, page) in &pages {
            // The lines are those of the recipes, which a test builds and plays.
            assert!(
                page.contains("// In `struct State`:\npub lives: u32,") && page.contains("| `src/state.rs` | "),
                "{page}"
            );
        }
        for start in fs::read_dir(starts).unwrap().flatten() {
            let own = fs::read_to_string(start.path().join("game").join(PAGE)).unwrap();
            pages.push((start.file_name().to_string_lossy().into_owned(), whole(false, Some(&own))));
        }
        for (name, page) in pages {
            let long = page.chars().count();
            assert!(long <= 12_000, "{name}: {long} characters. Somebody has to read all of it before he begins");
            assert!(page.starts_with("# Ball\n\n") && !page.contains("{{"), "{name}");
            let twice = page.lines().filter(|line| line.starts_with("## One round")).count();
            assert_eq!(twice, 1, "{name}: the map says only what is special about this game");
        }
    }

    #[test]
    fn only_a_standard_start_gets_the_current_entry_point() {
        let modules = "mod extra;\nmod state;\n\n";
        let simple = format!("{modules}fn main() {{\n    agentengine_game::run::<state::State>();\n}}\n");
        let game = entry(simple.clone());
        assert!(game.starts_with(modules));
        assert!(game.contains("--agentengine-warm"));
        assert_eq!(entry(game.clone()), game);
        let custom = simple.replace("agentengine_game::", "custom();\n    agentengine_game::");
        assert_eq!(entry(custom.clone()), custom);
        // The rooms for several players.
        for start in ["beacons", "beacons-flat"] {
            let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kits/start").join(start);
            let room = entry(fs::read_to_string(file.join("game/src/main.rs")).unwrap());
            assert!(
                room.contains(shared::LINES[1]) && room.contains("\n    agentengine_game::net::lobby::<"),
                "{room}"
            );
            assert!(!room.contains("agentengine_game::run::<"), "{room}");
        }
    }

    #[test]
    fn an_older_engine_has_no_library() {
        let file = |name: &str| std::str::from_utf8(FILES.iter().find(|(path, _)| *path == name).unwrap().1).unwrap();
        for name in ["common/Cargo.toml.template", "common/src/main.rs"] {
            let whole = file(name);
            let one = one_file(whole);
            assert!(whole.contains("shared") && !one.contains("shared") && !one.contains("library"), "{one}");
            let kept = one.lines().filter(|line| !whole.lines().any(|own| own == *line)).count();
            assert_eq!((kept, whole.lines().count() - one.lines().count()), (0, 3), "{one}");
        }
        assert!(one_file(MAIN).contains("return;\n    }\n    agentengine_game::run::<state::State>();\n}\n"));
    }

    #[test]
    fn a_start_gets_the_name_of_the_game() {
        let code = "    const NAME: &str = \"old\";\n    settings.title = \"Old\".into();\n";
        let new = "    const NAME: &str = \"ball\";\n    settings.title = \"Ball\".into();\n";
        assert_eq!(called(code, "ball", "Ball"), new);
        let table =
            |title: &str| format!("style = \"calm\"\ntitle = \"{title}\" # large\n[[levels]]\ntitle = \"One\"\n");
        assert_eq!(titled(&table("Old"), "Ball"), table("Ball").replace(" # large", ""));
        assert_eq!(titled(&table(""), "Ball"), table(""), "the settings have it");
        assert_eq!(titled("[words]\ntitle = \"One\"\n", "Ball"), "[words]\ntitle = \"One\"\n");
    }

    #[test]
    fn dependencies_of_every_kind() {
        let get = |engine: Engine| {
            let values = values("big-ball", Path::new("/no/big-ball"), &engine);
            fill("{{name}} {{title}} {{crate}} {{engine}} [{{exclude}}]", &values)
        };
        assert_eq!(
            get(Engine::Path("/no/big-ball/engine".into())),
            "big-ball Big Ball big_ball path = \"engine/crates/game\" [exclude = [\"engine\"]\n]"
        );
        assert_eq!(
            get(Engine::Git { url: "https://a/b".into(), rev: "12".into() }),
            "big-ball Big Ball big_ball git = \"https://a/b\", rev = \"12\" []"
        );
    }
}
