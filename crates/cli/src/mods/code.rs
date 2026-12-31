//! The code of a mod: its crate, what the game lets it do, its tests, and the module that players get.
//!
//! Cargo runs what a crate brings for its build outside of any sandbox. So only `check`, `test` and `pack` build one,
//! and only the mod that somebody names.
use super::{Game, Runs, Which, all, folder_of, named, notes, plain, text};
use crate::args::Args;
use crate::compile::{self, Built, many};
use crate::new::{self, Engine, relative};
use crate::out::Context;
use crate::problem::{Kind, Problem, Result};
use crate::step::{Action, Step};
use crate::{bindings, doctor, engine, games, kept, launch, play, suite};
use agentengine_core::portable;
use serde_json::{Value, json};
use std::fs;
use std::path::{Component, Path, PathBuf};

const PACKAGE: &str = include_str!("../../templates/mod/Cargo.toml.template");
const CODE: &str = include_str!("../../templates/mod/src/lib.rs.template");
/// In the folder of the mod, so that everybody finds there what cargo makes, whatever the environment says.
const TARGET: [&str; 2] = ["--target-dir", "target"];

/// The end of the mod.toml of a new mod.
pub fn rights(name: &str, says: &Value) -> String {
    format!(
        "\n# What the code asks for. The player has to allow it. `agentengine mod api` lists what there is.\n[code]\n\
         file = \"{name}.wasm\"\nreads = []\nsends = []\ndoes = [{}]\nanswers = []\n",
        if may_tell(says) { "\"tell\"" } else { "" }
    )
}

fn may_tell(says: &Value) -> bool {
    all(says, "does").any(|right| right == "tell")
}

/// The files of a new crate, and where its only dependency comes from, in words.
pub fn begun(context: &Context, game: &Game, name: &str, says: &Value) -> Result<(Vec<(String, String)>, String)> {
    let engine = match &game.runs {
        Runs::Built(_) => engine::address(context)?,
        Runs::Installed(_) => new::public(),
    };
    let (guest, from) = guest(&engine, &game.root, std::env::home_dir().as_deref());
    // It does only what this game allows.
    let [act, tell, proof] = if may_tell(says) {
        let tell = format!(
            "\n        if self.ticks == 60 {{\n            act.tell(\"{name} has run for 60 ticks\");\n        }}"
        );
        ["act".to_owned(), tell, "assert_eq!(test.tick().all().len(), 1);".into()]
    } else {
        ["_act".into(), String::new(), "test.tick();\n        assert_eq!(test.kept().unwrap()[\"ticks\"], 60);".into()]
    };
    let values = [("name", name.to_owned()), ("guest", guest), ("act", act), ("tell", tell), ("proof", proof)];
    let files = [
        ("Cargo.toml", new::fill(PACKAGE, &values)),
        (".gitignore", "/target\n".into()),
        ("src/lib.rs", new::fill(CODE, &values)),
        ("src/api.rs", bindings::code(says)),
    ];
    Ok((files.map(|(path, text)| (path.to_owned(), text)).into(), from))
}

/// How `Cargo.toml` of the mod names its only dependency, and the same in words. A mod goes to other people, so the path
/// of a folder is there only if it stays in a folder around the game and the engine that says nothing of this computer.
fn guest(engine: &Engine, game: &Path, home: Option<&Path>) -> (String, String) {
    const INSIDE: &str = "crates/mod-guest";
    match engine {
        Engine::Path(path) => {
            let real = |path: &Path| kept::real(path).unwrap_or_else(|| path.to_owned());
            let (from, to, home) = (real(game), real(path), home.map(real));
            let both = from.ancestors().find(|folder| to.starts_with(folder));
            // Neither the root, nor what holds the folders of people, nor one of those.
            let is_own = |folder: &Path| {
                folder.parent().is_some() && !home.as_ref().is_some_and(|home| home.starts_with(folder))
            };
            let way = relative(&from, &to);
            if !both.is_some_and(is_own) || Path::new(&way).is_absolute() {
                return guest(&new::public(), game, None);
            }
            // The mod lies two folders below the game.
            (format!("path = {:?}", format!("../../{way}/{INSIDE}")), format!("the engine in ../../{way}"))
        }
        Engine::Git { url, rev } => (new::source(engine, game, INSIDE), format!("{url} {rev}").trim_end().to_owned()),
    }
}

pub fn api(context: &mut Context, args: &mut Args) -> Result<()> {
    let which = Which::read(args)?;
    let name = args.maybe()?.map(|word| named(word.text)).transpose()?;
    args.end()?;
    let game = which.find(context)?;
    let Some(name) = name else {
        let says = game.ask(context, &json!({"do": "api"}))?;
        context.answer(listed(&says), &says, "`--json` has all, with the types");
        return Ok(());
    };
    let folder = folder_of(&game, &name)?;
    let here = relative(&context.folder, &folder);
    let (shown, file) = (format!("{here}/src/api.rs"), folder.join("src").join("api.rs"));
    if fs::read(&file).is_ok_and(|text| !text.starts_with(bindings::FIRST.as_bytes())) {
        let problem = Problem::no("`agentengine mod api` has not made this file, and would replace it");
        return Err(Problem { place: shown, ..problem.fix("give it another name") });
    }
    let manifest = folder.join("mod.toml");
    let manifest = fs::read_to_string(&manifest).map_err(|e| Problem::file(&manifest, &e))?;
    // The game does not look into the folder, and the mod can bring prefabs.
    let files = kept::files(&folder.join("prefabs")).unwrap_or_default();
    let whole = |file: &PathBuf| {
        let parts = file.iter().map(|part| part.to_string_lossy());
        std::iter::once("prefabs".into()).chain(parts).collect::<Vec<_>>().join("/")
    };
    let files: Vec<_> = files.iter().map(whole).collect();
    let says = game.ask(context, &json!({"do": "api", "mod": {"name": name, "text": manifest, "files": files}}))?;
    if all(&says, "faults").next().is_some() {
        let mut lines = Vec::new();
        notes(&says, &format!("{here}/"), &mut lines);
        lines.push(format!("next: repair that, and then again: agentengine mod api {name}"));
        context.answer(lines, &json!({"faults": says["faults"]}), "`--all` shows all");
        return Err(Problem::told(Kind::No));
    }
    // Whoever builds meanwhile sees the old one or the new one.
    let part = file.with_file_name(".api.rs.part");
    let written = fs::create_dir_all(folder.join("src")).and_then(|()| fs::write(&part, bindings::code(&says)));
    if let Err(e) = written.and_then(|()| fs::rename(&part, &file)) {
        let _ = fs::remove_file(&part);
        return Err(Problem::file(&file, &e));
    }
    let lines = vec![format!("wrote {shown}"), format!("next: agentengine mod test {name}")];
    context.answer(lines, &json!({"file": file, "api": says}), "");
    Ok(())
}

/// What a mod can do here, a line for each right.
fn listed(says: &Value) -> Vec<String> {
    let types = &says["$defs"];
    let entries = |key: &str| says[key].as_object().into_iter().flatten();
    let words = |schema: &Value| plain(&bindings::words(schema, types));
    let what = if says["files"] == true { "takes files and code of mods" } else { "takes code of mods and no files" };
    let game = format!("{} {}", text(&says["game"]), text(&says["version"]));
    let mut lines = vec![format!("{} {what}", game.trim_end())];
    let mut line = |verb: &str, rest: String| lines.push(format!("{verb:<10} {rest}"));
    for (path, one) in entries("paths") {
        let first = one["schema"]["description"].as_str().and_then(|about| about.lines().next());
        let about = first.map(|about| format!(". {}", plain(about))).unwrap_or_default();
        let about = format!("{}{about}", words(&one["schema"]));
        let [read, write] = ["read", "write"].map(|key| all(one, key).map(text).collect::<Vec<_>>());
        // A right can be for more than this, and for less.
        let place = |right: &String| {
            let is_same = right.split('/').count() == path.split('/').count();
            if is_same { right.clone() } else { format!("{} (by `{right}`)", plain(path)) }
        };
        let beyond = bindings::beyond(one);
        let more = if beyond.is_empty() { about.clone() } else { format!("{}. {beyond}", about.trim_end_matches('.')) };
        for right in &read {
            let (verb, about) = if write.contains(right) { ("read+write", &more) } else { ("read", &about) };
            line(verb, format!("{}: {about}", place(right)));
        }
        for right in write.iter().filter(|right| !read.contains(right)) {
            line("write", format!("{}: {more}", place(right)));
        }
    }
    for (name, one) in entries("commands") {
        let takes = one.get("takes").map(|takes| format!(": {}", words(takes))).unwrap_or_default();
        line("send", plain(name) + &takes);
    }
    for (name, one) in entries("prefabs") {
        let right = text(&one["right"]);
        let by = if right == format!("spawn:{name}") { String::new() } else { format!(" (by `{right}`)") };
        line("spawn", plain(name) + &by);
    }
    for (name, one) in entries("questions") {
        line("answer", format!("{}: {}", plain(name), words(one)));
    }
    for one in all(says, "others") {
        line(&text(&one["in"]), format!("{}: {}", text(&one["right"]), text(&one["why"])));
    }
    lines
}

/// The mod.toml in this folder. The game says what is wrong with it.
fn manifest(folder: &Path) -> toml::Table {
    fs::read_to_string(folder.join("mod.toml")).ok().and_then(|text| text.parse().ok()).unwrap_or_default()
}

pub fn is_in(folder: &Path) -> bool {
    manifest(folder).contains_key("code")
}

/// The file beside mod.toml that its `[code]` names. The game refuses all others, and nothing is written there.
fn module(folder: &Path) -> Option<String> {
    let manifest = manifest(folder);
    let file = manifest.get("code")?.get("file")?.as_str()?;
    (file.ends_with(".wasm") && portable::unfit(file).is_none()).then(|| file.to_owned())
}

/// Build the code of the mod in this folder, and put the module where its mod.toml has it. Nothing happens if it has no
/// crate, or a mod.toml that names no such file.
pub fn build(context: &Context, folder: &Path) -> Result<()> {
    let Some(module) = module(folder).filter(|_| folder.join("Cargo.toml").is_file()) else { return Ok(()) };
    if let Some(fix) = doctor::no_guest(folder) {
        return Err(Problem::no(format!("Rust cannot build for {} here", doctor::GUEST)).fix(fix));
    }
    let place = |problem| Problem { place: relative(&context.folder, folder), ..problem };
    let flags = own_places(folder).into_iter();
    let flags = flags.map(|own| format!("--remap-path-prefix={}={}", own.folder.display(), own.instead));
    let flags: Vec<_> = flags.collect();
    let flags = format!("target.{}.rustflags={flags:?}", doctor::GUEST);
    let args = [&["build", "--release", "--target", doctor::GUEST, "--config", &flags][..], &TARGET].concat();
    let output = compile::run(&context.part(folder.to_owned(), None), &args, None)?;
    if !output.success {
        return Err(place(compile::failed(&output, &compile::diagnostics(&output.messages))));
    }
    let files = output.messages.iter().filter_map(|message| message["filenames"].as_array()).flatten();
    // The crate itself comes last.
    let Some(built) = files.filter_map(|file| file.as_str()).rfind(|file| file.ends_with(".wasm")) else {
        let problem = Problem::no("its crate makes no module");
        return Err(place(problem.fix("put `crate-type = [\"cdylib\"]` below `[lib]`")));
    };
    let bytes = fs::read(built).map_err(|e| Problem::file(Path::new(built), &e))?;
    let file = folder.join(&module);
    // A game that runs takes a new one, and never half of it.
    if fs::read(&file).ok().as_ref() != Some(&bytes) {
        let part = folder.join(format!(".{module}.part"));
        if let Err(e) = fs::write(&part, bytes).and_then(|()| fs::rename(&part, &file)) {
            let _ = fs::remove_file(&part);
            return Err(Problem::file(&file, &e));
        }
    }
    Ok(())
}

/// A folder of this computer.
struct Own {
    folder: PathBuf,
    /// This stands in a module for it.
    instead: &'static str,
    what: &'static str,
}

/// A module holds the paths of what it is made from, for its panics. Nobody else needs these, of which the mod in this
/// folder can be made. Each is there as it is given and as it really is.
fn own_places(folder: &Path) -> Vec<Own> {
    let cargo = std::env::var_os("CARGO_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute());
    let game = folder.ancestors().nth(2).map(Path::to_owned);
    // `crates/mod-guest` below the engine. Cargo takes `..` away and follows no links on that way.
    let guest = kept::real(folder).and_then(|folder| kept::engine_crate(&folder));
    let engine = guest.and_then(|guest| without_dots(&guest).ancestors().nth(2).map(Path::to_owned));
    let mut all = Vec::new();
    for (folder, instead, what) in [
        (std::env::home_dir(), "~", "your home folder"),
        (cargo, "~", "the folder of cargo"),
        (game, "game", "the folder of the game"),
        (engine, "engine", "the folder of the engine"),
    ] {
        let Some(folder) = folder.filter(|folder| folder.parent().is_some()) else { continue };
        let real = kept::real(&folder).filter(|real| *real != folder);
        all.extend(real.into_iter().chain([folder]).map(|folder| Own { folder, instead, what }));
    }
    // Of several that fit rustc takes the last one, and that has to be the innermost.
    all.sort_by_key(|own| own.folder.components().count());
    all
}

fn without_dots(path: &Path) -> PathBuf {
    let mut all = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            all.pop();
        } else {
            all.push(part);
        }
    }
    all
}

/// A module that names a folder of whoever has built it goes to nobody. Flags of the environment replace those of
/// [`build`], and a path can stand in the code.
pub fn names_nobody(context: &Context, folder: &Path) -> Result<()> {
    let Some(file) = module(folder).map(|module| folder.join(module)) else { return Ok(()) };
    // The game says it if there is none.
    let bytes = fs::read(&file).unwrap_or_default();
    // One right below the root says nothing of anybody, and `/app/` is also in `src/app/mod.rs`.
    for own in own_places(folder).iter().filter(|own| own.folder.components().count() > 2) {
        let path = format!("{}{}", own.folder.display(), std::path::MAIN_SEPARATOR);
        if bytes.windows(path.len()).any(|part| part == path.as_bytes()) {
            let problem = Problem::no(format!("the module names {} {}", own.what, own.folder.display())).fix(
                "build it without RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS in the environment, and take such a path out of \
                 its code",
            );
            return Err(Problem { place: relative(&context.folder, &file), ..problem });
        }
    }
    Ok(())
}

/// Run the tests in the crate of the mod. A failed one is the answer.
pub fn tests(context: &mut Context, folder: &Path, name: &str) -> Result<String> {
    if !folder.join("Cargo.toml").is_file() {
        return Err(Problem::usage(format!("`{name}` has no crate, so there is nothing to test"))
            .fix(format!("`agentengine mod check {name}` plays the game with it")));
    }
    let here = relative(&context.folder, folder);
    let unit = suite::unit_tests(&context.part(folder.to_owned(), None), &TARGET.map(str::to_owned), None);
    let unit = unit.map_err(|problem| Problem { place: here.clone(), ..problem })?;
    if unit.failures.is_empty() {
        return Ok(format!("{} passed in {here}", many(unit.passed, "test")));
    }
    // A test of a mod has no game around it, so only cargo knows it.
    let failures: Vec<_> = unit.failures.iter().map(|one| one.replace("`agentengine test ", "`cargo test ")).collect();
    let lines = failures.iter().flat_map(|one| one.lines()).map(str::to_owned).collect();
    context.answer(lines, &json!({"good": false, "failures": failures}), "`--all` shows all");
    Err(Problem::no(format!("{} of {here} failed, so it was not played", many(failures.len(), "test"))))
}

/// The mods that have to be on for this one: those in its `after`, and in theirs. A script runs the code of all of
/// them, so each has to be a folder in the game of whoever makes it. A pack is from somebody else.
fn needed(game: &Game, name: &str) -> Result<Vec<String>> {
    let mods = game.root.join("mods");
    let mut on = vec![name.to_owned()];
    let mut at = 0;
    while let Some(next) = on.get(at).cloned() {
        at += 1;
        let is_there = portable::mod_name(&next).is_ok() && kept::names(&mods).any(|one| one == next);
        if !is_there || !mods.join(&next).join("mod.toml").is_file() {
            let cause = format!("`{name}` needs the mod `{}`, which is no folder in mods", plain(&next));
            return Err(Problem::no(cause).fix(
                "a script runs the code of all of them, and only that of folders there. Leave out the script, or put \
                 the folder of that mod there",
            ));
        }
        let manifest = manifest(&mods.join(&next));
        let after = manifest.get("after").and_then(toml::Value::as_array).into_iter().flatten();
        for need in after.filter_map(toml::Value::as_str) {
            if !on.iter().any(|known| known == need) {
                on.push(need.to_owned());
            }
        }
    }
    on.reverse();
    Ok(on)
}

/// Play these steps in a game with the mod, and keep in a file what somebody did. If they fail, the file has what was
/// played until then.
pub fn record(
    context: &Context,
    game: &Game,
    built: &Built,
    name: &str,
    start: &[String],
    steps: &[Step],
) -> Result<(PathBuf, Option<Problem>)> {
    let file = games::folder(&game.root, "mods")?.join(format!("{name}.replay"));
    let args = [&["--with-mods".to_owned(), needed(game, name)?.join(",")][..], start].concat();
    let mut aside = launch::aside(context, built, &args, Some(steps))?;
    let mut own = context.part(context.folder.clone(), None);
    own.collect();
    aside.game.root = built.root.clone();
    let mark = |start| {
        let file = Some(file.to_string_lossy().into_owned());
        let action = Action::Record { start, file, replace: true, won: false };
        [Step { line: 0, text: "record".into(), action, most: None }]
    };
    play::run(&mut aside.game, &mut own, &mark(true))?;
    let failed = match play::run(&mut aside.game, &mut own, steps) {
        Err(problem) if problem.kind == Kind::No => Some(problem),
        done => done.map(|()| None)?,
    };
    match play::run(&mut aside.game, &mut own, &mark(false)) {
        Ok(()) => Ok((file, failed)),
        // A game that has stopped has no recording any more, and why it has stopped is what counts.
        Err(problem) => Err(failed.unwrap_or(problem)),
    }
}

/// What the code did while `check` played, for a person. Nothing if it did not run.
pub fn did(says: &Value) -> Vec<String> {
    let number = |value: &Value| value.as_u64().unwrap_or(0);
    let (fuel, answers) = (&says["fuel"], number(&says["answers"]));
    if !fuel.is_object() {
        return Vec::new();
    }
    let acts = says["acts"].as_object().into_iter().flatten();
    let mut acts: Vec<_> = acts.map(|(kind, count)| format!("{} {}", plain(kind), number(count))).collect();
    let is_proven = !acts.is_empty() || answers > 0;
    let only_told = answers == 0 && acts.len() == 1 && says["acts"].get("tell").is_some();
    acts.push(format!("changed answers {answers}"));
    let ran = many(number(&says["called"]) as usize, "tick");
    let mut lines = vec![format!("its code ran in {ran}: {}", acts.join(", "))];
    lines.extend(only_told.then(|| "its code only told something, and changed nothing in the game".to_owned()));
    let [mean, most, tick, alone, of_many] = ["mean", "most", "tick", "alone", "of_many"].map(|key| number(&fuel[key]));
    lines.push(format!(
        "fuel: {mean} a tick, at most {most} in tick {tick}. Alone it has {alone}, and {of_many} among as many mods as \
         there can be. Memory: {} KB",
        number(&says["memory"]).div_ceil(1024)
    ));
    if says["kept"]["same"] == true {
        let saved = number(&says["kept"]["saved"]);
        lines.push(format!("saved after tick {saved} and loaded, it does the same as without that"));
    }
    // Otherwise that stands below what is not known.
    for one in all(says, "unused").filter(|_| is_proven) {
        let why = match one["in"].as_str() {
            Some("reads") => "nothing was there",
            Some("answers") => "the game never asked that",
            _ => "it never did that",
        };
        lines.push(format!("not used of `{}`: {}, {why}", text(&one["in"]), text(&one["right"])));
    }
    lines.extend(all(says, "log").map(|line| format!("log: {}", text(line))));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_inside_another_one_comes_after_it() {
        let top = tempfile::tempdir().unwrap();
        let top = kept::real(top.path()).unwrap();
        let of = |engine: &str| {
            let folder = top.join("dev/hop/mods/dim");
            fs::create_dir_all(&folder).unwrap();
            let needs =
                format!("[dependencies]\nagentengine-mod = {{ path = \"{engine}/crates/mod-guest\" }}\n[workspace]\n");
            fs::write(folder.join("Cargo.toml"), needs).unwrap();
            let all = own_places(&folder).into_iter().filter(|own| own.folder.starts_with(&top));
            all.map(|own| (own.folder.strip_prefix(&top).unwrap().to_owned(), own.instead)).collect::<Vec<_>>()
        };
        let game = (PathBuf::from("dev/hop"), "game");
        assert_eq!(of("../../engine"), [game.clone(), ("dev/hop/engine".into(), "engine")]);
        assert_eq!(of("../../.."), [("dev".into(), "engine"), game]);
    }

    #[test]
    fn a_mod_names_the_engine_as_its_game_does_and_never_a_folder_of_this_computer() {
        let top = tempfile::tempdir().unwrap();
        let folder = |path: &str| {
            let folder = top.path().join(path);
            fs::create_dir_all(&folder).unwrap();
            folder
        };
        let (game, engine, near) = (folder("a/hop"), folder("a/hop/engine"), folder("engine"));
        let home = folder("home/ada");
        let of = |engine: &Path, game: &Path| guest(&Engine::Path(engine.to_owned()), game, Some(&home)).0;
        assert_eq!(of(&engine, &game), "path = \"../../engine/crates/mod-guest\"");
        assert_eq!(
            of(&folder("home/ada/dev/engine"), &folder("home/ada/dev/hop")),
            "path = \"../../../engine/crates/mod-guest\""
        );
        // Only the folder with those of all people holds both, or that of one.
        for (engine, game) in [
            (near.clone(), folder("a/b/c/d/e/hop")),
            (near.clone(), folder("home/ada/hop")),
            (folder("home/ada/engine"), folder("home/ada/hop")),
            (folder("home/bob/engine"), folder("home/ada/hop")),
            ("/Users/ada/dev/engine".into(), "/private/no/hop".into()),
        ] {
            let far = of(&engine, &game);
            assert!(
                far.starts_with("git = ") && !far.contains("path"),
                "{} for {}: {far}",
                engine.display(),
                game.display()
            );
        }
        let git = Engine::Git { url: "https://example.com/engine".into(), rev: "abc".into() };
        assert_eq!(guest(&git, &game, Some(&home)).0, "git = \"https://example.com/engine\", rev = \"abc\"");
    }
}
