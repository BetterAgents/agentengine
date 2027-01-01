//! `list` and `doctor`: what runs, and whether this computer has what a game needs.
use crate::compile::{many, program_of};
use crate::games::{self, Game, age, ago};
use crate::kept::{self, Kept};
use crate::out::Context;
use crate::problem::Result;
use crate::process::ask;
use crate::{setup, shared, show, turn};
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::{graphics, tools};

/// Less free space than this ends a build of the engine.
const SPACE: f64 = 5.0;

pub fn list(context: &mut Context) -> Result<()> {
    let (mut found, shut) = games::all(&context.folder);
    let problems: Vec<_> = shut.into_iter().map(|shut| shut.problem).collect();
    let mut values: Vec<Value> = found.iter_mut().map(|game| row(context, game)).collect();
    for root in games::roots(&context.folder) {
        let starting = games::unanswered(&root, true).into_iter().map(|record| {
            let name = crate::launch::program_name(&record.exe).to_string_lossy();
            json!({"game": name, "process": record.pid, "state": "has never answered"})
        });
        values.extend(starting);
    }
    let mut text = if values.is_empty() { vec!["no game runs".into()] } else { show::anything(&values.clone().into()) };
    text.extend(problems.iter().map(ToString::to_string));
    context.answer(
        text,
        &json!({"games": values, "problems": problems.iter().map(|p| p.to_value()).collect::<Vec<_>>()}),
        "",
    );
    Ok(())
}

/// In a table a cell should have no spaces.
fn short(seconds: u64) -> String {
    ago(seconds).replace(' ', "")
}

fn row(context: &Context, game: &mut Game) -> Value {
    game.client.timeout = std::time::Duration::from_secs(1);
    // A stuck game is still worth a line.
    let alive = game.client.call("alive", Value::Null).ok();
    let state = match &alive {
        Some(answer) if answer.value["moves"] == true => {
            if game.client.held {
                "held"
            } else {
                "runs"
            }
        }
        Some(_) => "stuck",
        // One that was built before `alive` was there.
        None => "silent",
    };
    let root = game.root.strip_prefix(&context.folder).unwrap_or(&game.root).display().to_string();
    let (window, keep) = game.record.as_ref().map_or(("?", "started by somebody else".into()), |record| {
        let keep = if record.keep == 0 { "forever".into() } else { short(record.keep) };
        (if record.window { "yes" } else { "no" }, keep)
    });
    json!({
        "game": game.entry.name, "process": game.entry.pid, "tick": alive.map_or(Value::Null, |a| a.tick.into()),
        "state": state, "window": window, "age": short(age(game.entry.started)), "keep": keep,
        "folder": if root.is_empty() { "." } else { &root },
    })
}

pub fn doctor(context: &mut Context) -> Result<()> {
    // Some of these take a second, so all start at once.
    let (rust, graphics, tools, space) = std::thread::scope(|scope| {
        let folder = &context.folder;
        let rust = scope.spawn(|| rust(folder));
        let (graphics, tools) = (scope.spawn(graphics), scope.spawn(tools));
        let space = scope.spawn(|| space(folder));
        let done = |handle: std::thread::ScopedJoinHandle<'_, Vec<Check>>| handle.join().unwrap_or_default();
        (done(rust), done(graphics), done(tools), done(space))
    });
    let mut checks: Vec<Check> = [rust, tools, graphics, space].concat();
    checks.push(project(context));
    checks.extend(library(context));
    checks.extend(profiles(context));
    checks.extend(crate::worktree::told(&context.folder).map(|found| check("worktrees", found, "")));
    #[cfg(target_os = "macos")]
    {
        let shaders = games::roots(&context.folder).into_iter().filter_map(|root| crate::launch::identity::told(&root));
        checks.extend(shaders.map(|found| check("shaders", found, "")));
    }
    if let Some((found, fix)) = setup::state(&context.folder) {
        checks.push(check("mcp", found, fix));
    }
    let bad = checks.iter().filter(|check| !check.fix.is_empty()).count();
    let line = |check: &Check| {
        let fix = if check.fix.is_empty() { String::new() } else { format!("\n  fix: {}", check.fix) };
        format!("{} {}: {}{fix}", if fix.is_empty() { "ok  " } else { "BAD " }, check.what, check.found)
    };
    let text = checks.iter().map(line).collect::<Vec<_>>().join("\n");
    let values: Vec<Value> = checks.iter().map(|c| json!({"what": c.what, "found": c.found, "fix": c.fix})).collect();
    let mut text: Vec<String> = text.lines().map(str::to_owned).collect();
    text.push(format!("turns: {}", turn::jobs().join("\n  ")));
    context.answer(text, &json!({"checks": values, "turns": turn::jobs()}), "");
    if !context.json {
        list(context)?;
    }
    if bad == 0 { Ok(()) } else { Err(crate::problem::Problem::no(format!("{} to solve", many(bad, "problem")))) }
}

#[derive(Clone)]
struct Check {
    what: &'static str,
    found: String,
    /// Empty when all is well.
    fix: String,
}

fn check(what: &'static str, found: impl Into<String>, fix: &str) -> Check {
    Check { what, found: found.into(), fix: fix.into() }
}

fn rust(folder: &Path) -> Vec<Check> {
    let version = |name: &str| {
        // In the folder of the game, since it can ask for a version of its own.
        let out = Command::new(program_of(name)).arg("--version").current_dir(folder).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let get = |name: &'static str| match version(name) {
        Some(found) => check(name, found, ""),
        None => check(name, "not there, or it does not start", "install Rust from https://rustup.rs"),
    };
    vec![get("rustc"), get("cargo"), guest(folder)]
}

/// What the code of a mod is built for.
pub const GUEST: &str = "wasm32-unknown-unknown";

/// The line that makes the Rust of this folder able to build the code of mods. None if it can already, or if there is no
/// Rust at all.
pub fn no_guest(folder: &Path) -> Option<String> {
    let out = Command::new(program_of("rustc")).args(["--print", "sysroot"]).current_dir(folder).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    out.status.success().then(|| lacks_guest(Path::new(text.trim())))?
}

fn lacks_guest(root: &Path) -> Option<String> {
    if root.join("lib").join("rustlib").join(GUEST).is_dir() {
        return None;
    }
    // rustup calls the folder like the version that is in it.
    let version = root.file_name().filter(|_| root.parent().is_some_and(|all| all.ends_with("toolchains")));
    Some(version.map_or_else(
        || format!("install Rust from https://rustup.rs, and then `rustup target add {GUEST}`"),
        |version| format!("rustup target add --toolchain {} {GUEST}", version.to_string_lossy()),
    ))
}

/// Only who writes the code of a mod needs it, so for all others it is no problem.
fn guest(folder: &Path) -> Check {
    let game = folder.ancestors().find(|folder| folder.join("mods").is_dir()).unwrap_or(folder);
    let mut mods = std::fs::read_dir(game.join("mods")).into_iter().flatten().flatten();
    match no_guest(folder) {
        None => check("code of mods", format!("Rust can build for {GUEST}"), ""),
        Some(fix) if mods.any(|one| one.path().join("Cargo.toml").is_file()) => {
            check("code of mods", format!("Rust cannot build for {GUEST}"), &fix)
        }
        Some(fix) => check("code of mods", format!("to write some, first {fix}"), ""),
    }
}

#[cfg(not(target_os = "linux"))]
fn tools() -> Vec<Check> {
    if !cfg!(target_os = "macos") {
        // The build itself says when the linker is missing.
        return Vec::new();
    }
    vec![match ask("xcode-select", &["-p"]) {
        Some(path) => check("linker", path.trim(), ""),
        None => check("linker", "no command line tools", "xcode-select --install"),
    }]
}

#[cfg(not(target_os = "linux"))]
fn graphics() -> Vec<Check> {
    let (found, api) = if cfg!(target_os = "macos") {
        let text = ask("system_profiler", &["SPDisplaysDataType", "-detailLevel", "mini"]).unwrap_or_default();
        let names = text.lines().filter_map(|line| line.trim().strip_prefix("Chipset Model: ")).map(str::to_owned);
        (names.collect::<Vec<_>>(), "Metal")
    } else if cfg!(windows) {
        let query = "Get-CimInstance Win32_VideoController | ForEach-Object Name";
        let text = ask("powershell", &["-NoProfile", "-Command", query]).unwrap_or_default();
        (text.lines().map(|line| line.trim().to_owned()).filter(|line| !line.is_empty()).collect(), "Direct3D 12")
    } else {
        return vec![check("graphics", "this system is not supported", "use Linux, macOS or Windows")];
    };
    if found.is_empty() {
        let fix = "pictures need a card; on Windows `AGENTENGINE_GPU=software` draws without one";
        return vec![check("graphics", "no card found", fix)];
    }
    vec![check("graphics", format!("{} with {api}", found.join(", ")), "")]
}

/// Gigabytes on the disk of a folder.
pub fn free(folder: &Path) -> Option<f64> {
    let free = if cfg!(windows) {
        let drive = folder.to_string_lossy().chars().next().unwrap_or('C');
        ask("powershell", &["-NoProfile", "-Command", &format!("(Get-PSDrive {drive}).Free / 1KB")])
            .and_then(|text| text.trim().replace(',', ".").parse::<f64>().ok())
    } else {
        let table = ask("df", &["-Pk", &folder.to_string_lossy()]);
        table.and_then(|text| text.lines().nth(1)?.split_whitespace().nth(3)?.parse::<f64>().ok())
    };
    free.map(|kilobytes| kilobytes / 1_048_576.0)
}

fn space(folder: &Path) -> Vec<Check> {
    let Some(free) = free(folder) else { return Vec::new() };
    let fix = if free < SPACE {
        "see `agentengine worktree`. `cargo clean` in projects that rest gives space back, and deletes `target/scratch`"
    } else {
        ""
    };
    let mut checks = vec![check("disk", format!("{free:.0} GB free"), fix)];
    checks.extend(Kept::place().map(|place| check("kept builds", Kept::told(&place), "")));
    checks
}

fn project(context: &Context) -> Check {
    let manifest = context.folder.ancestors().map(|folder| folder.join("Cargo.toml")).find(|file| file.is_file());
    let Some(manifest) = manifest else {
        let fix = "`agentengine new NAME` makes a game, `-C FOLDER` names the folder of one";
        return check("project", format!("no Cargo.toml in {} or above", context.folder.display()), fix);
    };
    let text = std::fs::read_to_string(&manifest).unwrap_or_default();
    let place = manifest.display().to_string();
    match text.parse::<toml::Table>() {
        Err(e) => check("project", format!("{place}: {}", e.message()), "correct the file"),
        Ok(_) if !text.contains("agentengine") => check("project", format!("{place} does not name agentengine"), ""),
        Ok(table) if has_old_patch(&manifest, &table) => {
            let found = format!("{place}. The engine no longer needs its patch for freetype-sys: delete those lines");
            check("project", found, "")
        }
        Ok(_) => check("project", place, ""),
    }
}

/// How a game that was made before gets its edits built sooner. It works as well without, so this is no problem.
fn library(context: &Context) -> Option<Check> {
    let root = context.folder.ancestors().find(|folder| folder.join("Cargo.toml").is_file())?;
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).ok()?.parse().ok()?;
    let lines = shared::lacks(root, &manifest).filter(|_| cfg!(target_os = "macos"))?;
    // Only cargo knows the engine behind an address.
    let (engine, _) = crate::engine::find(context).ok()?;
    if !shared::is_in(&engine.folder) {
        return None;
    }
    let found = format!("an edit is built sooner with the engine in a library of its own. Add\n  {lines}");
    Some(check("faster edits", found, ""))
}

/// What the profiles of a game that was made before lack. It works as well without, so this is no problem either.
fn profiles(context: &Context) -> Option<Check> {
    let read = |folder: &Path| -> Option<toml::Table> {
        std::fs::read_to_string(folder.join("Cargo.toml")).ok()?.parse().ok()
    };
    context.folder.ancestors().find_map(read)?.get("dependencies")?.get("agentengine-game")?;
    // Cargo reads profiles only at the top of a workspace.
    let top = kept::root(&context.folder)?;
    let lines = settings(&read(&top)?);
    let found = format!(
        "new games have more of them, for a shorter first build and the build for players in which the engine is \
         timed. Put into {}, each into its table, which can be there already\n  {}",
        top.join("Cargo.toml").display(),
        lines.join("\n  ")
    );
    (!lines.is_empty()).then(|| check("build settings", found, ""))
}

/// The lines of the template that a manifest lacks. What a game has chosen itself stays its choice.
fn settings(manifest: &toml::Table) -> Vec<&'static str> {
    fn at<'a>(manifest: &'a toml::Table, path: &str) -> Option<&'a toml::Value> {
        path.split('.').try_fold(manifest.get("profile")?, |from, key| from.get(key))
    }
    let has = |path| at(manifest, path).is_some();
    let text = |path| at(manifest, path).and_then(toml::Value::as_str);
    let mut lines = Vec::new();
    // Without the first of them cargo takes 16 by itself.
    let one = at(manifest, "dev.package.*.codegen-units").and_then(toml::Value::as_integer) == Some(1);
    if one && !has("dev.package.agentengine-game.codegen-units") {
        lines.push("[profile.dev.package.agentengine-game]  codegen-units = 16");
    }
    if !has("release") {
        lines.push("[profile.release]  lto = \"thin\"");
        lines.push("[profile.release]  codegen-units = 8");
    }
    // It would inherit both, and an edit would take longer.
    if text("measure.inherits") == Some("release") && (!has("release") || text("release.lto") == Some("thin")) {
        if !has("measure.lto") {
            lines.push("[profile.measure]  lto = false");
        }
        if !has("measure.codegen-units") {
            lines.push("[profile.measure]  codegen-units = 16");
        }
    }
    lines
}

/// Whether a game still replaces freetype-sys, though its engine has a FreeType of its own. An older one needs that.
fn has_old_patch(manifest: &Path, table: &toml::Table) -> bool {
    let patch = |key: &str| table.get("patch")?.get("crates-io")?.get("freetype-sys")?.get(key)?.as_str();
    let near = patch("path").and_then(|path| Some(manifest.parent()?.join(path).with_file_name("freetype")));
    near.is_some_and(|own| own.join("Cargo.toml").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_lacks_the_target_for_mods_gets_the_line_to_type() {
        let top = tempfile::tempdir().unwrap();
        let rust = top.path().join("toolchains/1.100.1-x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(rust.join("lib/rustlib/x86_64-unknown-linux-gnu")).unwrap();
        let line = "rustup target add --toolchain 1.100.1-x86_64-unknown-linux-gnu wasm32-unknown-unknown";
        assert_eq!(lacks_guest(&rust).as_deref(), Some(line));
        assert!(lacks_guest(&top.path().join("usr")).unwrap().contains("https://rustup.rs"));
        std::fs::create_dir(rust.join("lib/rustlib").join(GUEST)).unwrap();
        assert_eq!(lacks_guest(&rust), None);
    }

    #[test]
    fn a_game_hears_which_build_settings_it_lacks_and_a_new_one_lacks_none() {
        let lacks = |text: &str| settings(&text.parse().unwrap());
        let new = include_str!("../templates/common/Cargo.toml.template");
        let new = &new[new.find("[profile.dev]").unwrap()..];
        assert!(lacks(new).is_empty());
        let one = "[profile.dev.package.\"*\"]\ncodegen-units = 1\n";
        let measure = "[profile.measure]\ninherits = \"release\"\n";
        assert_eq!(lacks(&format!("{one}{measure}")).len(), 5);
        assert_eq!(lacks(one).len(), 3);
        // Whoever has added only a part of it still hears about the rest.
        let release = "[profile.release]\nlto = \"thin\"\ncodegen-units = 8\n";
        let rest = ["[profile.measure]  lto = false", "[profile.measure]  codegen-units = 16"];
        assert_eq!(lacks(&format!("{release}{measure}")), rest);
        assert_eq!(lacks(&format!("{release}{measure}codegen-units = 64\n")), rest[..1]);
        assert!(lacks("[profile.release]\nopt-level = 2\n").is_empty());
    }

    #[test]
    fn a_patch_that_nothing_needs_is_told() {
        let top = tempfile::tempdir().unwrap();
        let old = |text: &str| has_old_patch(&top.path().join("game/Cargo.toml"), &text.parse().unwrap());
        let patch = "[patch.crates-io]\nfreetype-sys = { path = \"../engine/vendor/freetype-sys\" }";
        std::fs::create_dir_all(top.path().join("game")).unwrap();
        std::fs::create_dir_all(top.path().join("engine/vendor/freetype")).unwrap();
        assert!(!old(patch), "an older engine needs it");
        std::fs::write(top.path().join("engine/vendor/freetype/Cargo.toml"), "").unwrap();
        assert!(old(patch));
        assert!(!old("[workspace]"));
    }
}
