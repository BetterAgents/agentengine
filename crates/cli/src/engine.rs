//! Finds the engine that a game uses, whether that is a folder, a submodule or an address of Git, because its pieces
//! lie beside its crates. A crate of crates.io has none beside it, so there they come from the commit that it was made of.
use crate::kit::{self, Kit};
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::process::ask;
use crate::{calls, compile, new};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The crate that every game depends on.
const CRATE: &str = "agentengine-game";

/// Ask for the dependencies a native build could have fetched. A preview must also work
/// offline when the registry cache has no packages for other platforms.
const METADATA: &[&str] = &["metadata", "--format-version", "1", "--filter-platform", env!("AGENTENGINE_TARGET")];

pub struct Engine {
    pub folder: PathBuf,
}

/// The game in whose folder somebody calls.
pub struct Game {
    pub root: PathBuf,
    /// What of the engine it has switched on.
    pub features: BTreeSet<String>,
    /// The files in `src` with which its crates begin, such as `src/main.rs`.
    pub crates: Vec<PathBuf>,
}

impl Engine {
    pub fn kits(&self) -> Result<PathBuf> {
        let kits = self.folder.join("kits");
        if kits.join("README.md").is_file() {
            return Ok(kits);
        }
        Err(Problem::no(format!("the engine in {} has no folder `kits`", self.folder.display()))
            .fix("it is older than the pieces: take a newer engine in Cargo.toml"))
    }

    /// Before pieces are copied or shown: whether all their files are here.
    pub fn whole(&self, kits: &[Kit]) -> Result<()> {
        kit::left_out(&self.kits()?, kits).map_or(Ok(()), |flaw| Err(Problem::no(flaw.cause).fix(flaw.fix)))
    }

    pub fn recipes(&self) -> Result<PathBuf> {
        let recipes = self.folder.join("docs").join("recipes");
        if recipes.join("README.md").is_file() {
            return Ok(recipes);
        }
        Err(Problem::no(format!("the engine in {} has no folder `docs/recipes`", self.folder.display()))
            .fix("it is older than the recipes: take a newer engine in Cargo.toml"))
    }

    /// `0.1.0 a10f93612345`: the version, and the commit if Git knows it.
    pub fn version(&self) -> String {
        let manifest = fs::read_to_string(self.folder.join("Cargo.toml")).unwrap_or_default();
        let number = manifest.parse::<toml::Table>().ok().and_then(|table| {
            let number = table.get("workspace")?.get("package")?.get("version")?.as_str()?;
            Some(number.to_owned())
        });
        let git = |what: &str| ask("git", &["-C", &self.folder.to_string_lossy(), "rev-parse", what]);
        // In a copy without Git, the commit of the repository around it says nothing about the engine.
        let commit = git("--show-prefix").filter(|inside| inside.trim().is_empty()).and_then(|_| git("HEAD"));
        let commit = commit.map(|commit| commit.trim().chars().take(12).collect());
        number.into_iter().chain(commit).collect::<Vec<String>>().join(" ")
    }
}

/// The engine of the game here, or else the one that this program was built from. The game is a problem if there is
/// none, which only matters to who needs one.
pub fn find(context: &Context) -> Result<(Engine, Result<Game>)> {
    let near = context.folder.ancestors().find(|folder| folder.join("Cargo.toml").is_file());
    let mut why = "there is no game here";
    if near.is_some() {
        let all = metadata(context)?;
        if let Some(engine) = of(context, &all) {
            return Ok((engine?, game(context, &all)));
        }
        why = "the program here does not use Agent Engine";
    }
    let none = Err(Problem::usage(why)
        .fix("go to the folder of a game, name it with `-C FOLDER`, or make one with `agentengine new NAME`"));
    match new::found(&context.folder.join("game")) {
        new::Engine::Path(folder) => Ok((Engine { folder }, none)),
        // The one that `new` would take.
        engine @ new::Engine::Git { .. } => {
            calls::tell(|| "cargo is fetching the engine, for its pieces and recipes. Only the first time".into());
            Ok((fetch(context, &new::source(&engine, Path::new(""), "crates/game"))?, none))
        }
    }
}

/// Even the first preview of a new game must leave Cargo.lock untouched. Read path dependencies
/// separately so that a local game needs neither a lock file nor a download. At a Git address
/// only the revision Cargo has already selected can tell us which pieces belong to the game.
pub fn for_add(context: &Context, preview: bool) -> Result<(Engine, Game)> {
    let locked = |simple: bool| -> Result<Value> {
        let mut args = METADATA.to_vec();
        args.extend(["--locked", "--offline"]);
        if simple {
            args.push("--no-deps");
        }
        let output = compile::cargo(context, &args)?;
        if !output.success {
            return Err(compile::failed(&output, &[])
                .fix("check the game and engine with `agentengine check` before previewing their kits"));
        }
        serde_json::from_str(output.text.trim()).map_err(|e| Problem::no(format!("cargo metadata: {e}")))
    };
    let all = locked(true)?;
    let (package, need) = select(context, &all)?;
    if let Some(path) = need["path"].as_str() {
        // A submodule may lack other workspace members. Cargo can use this dependency without
        // loading them. Only the features of the one crate matter to a kit.
        let path = Path::new(path);
        let file = path.join("Cargo.toml");
        let problem = |why: &str| {
            Problem::no(format!("{}: {why}", file.display()))
                .fix("check the path to agentengine-game in the game's Cargo.toml")
        };
        let text = fs::read_to_string(&file).map_err(|e| problem(&e.to_string()))?;
        let manifest: Value = toml::from_str(&text).map_err(|e| problem(&e.to_string()))?;
        let folder = path
            .parent()
            .and_then(Path::parent)
            .filter(|_| manifest["package"]["name"] == CRATE)
            .ok_or_else(|| problem("expected the engine crate at crates/game"))?;
        return Ok((Engine { folder: folder.to_owned() }, files(package, &need, &manifest["features"])));
    }
    let source = if preview { locked(false)? } else { metadata(context)? };
    let engine = of(context, &source).ok_or_else(|| {
        Problem::no("no folder for the engine dependency").fix("check the dependency on agentengine-game in Cargo.toml")
    })?;
    Ok((engine?, files(package, &need, engine_features(&source))))
}

/// The folder of an engine at an address: cargo fetches it, and keeps the whole repository.
pub fn fetch(context: &Context, dependency: &str) -> Result<Engine> {
    let folder = std::env::temp_dir().join("agentengine").join(format!("engine-{}", std::process::id()));
    let write = |path: PathBuf, text: String| {
        let folder = path.parent().unwrap_or(&path).to_owned();
        fs::create_dir_all(folder).and_then(|()| fs::write(&path, text)).map_err(|e| Problem::file(&path, &e))
    };
    let manifest = format!(
        "[package]\nname = \"engine\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n[dependencies]\n\
         {CRATE} = {{ {dependency}, default-features = false }}\n"
    );
    write(folder.join("src").join("lib.rs"), String::new())?;
    write(folder.join("Cargo.toml"), manifest)?;
    let found = metadata(&context.part(folder.clone(), context.timeout));
    let _ = fs::remove_dir_all(&folder);
    folder_of(&found?).map(|folder| Engine { folder }).ok_or_else(|| Problem::no("cargo does not say where it is"))
}

/// Where the game here has its engine from, for the manifest of something that goes to other people. With an address it
/// is the commit that cargo has chosen.
pub fn address(context: &Context) -> Result<new::Engine> {
    let all = metadata(context)?;
    let source = packages(&all).find(|package| package["name"] == CRATE).and_then(|own| own["source"].as_str());
    let git = source.and_then(|source| source.strip_prefix("git+")?.split_once('#'));
    Ok(match (git, folder_of(&all)) {
        (Some((address, rev)), _) => {
            let url = address.split('?').next().unwrap_or(address);
            new::Engine::Git { url: url.into(), rev: rev.into() }
        }
        (None, Some(folder)) if source.is_none() => new::Engine::Path(folder),
        (None, _) => published(&all).unwrap_or_else(new::public),
    })
}

fn metadata(context: &Context) -> Result<Value> {
    let ask = |more: &[&str]| compile::cargo(context, &[METADATA, more].concat());
    // Without a question to the network it takes a third of a second.
    let mut output = ask(&["--offline"])?;
    if !output.success {
        output = ask(&[])?;
    }
    if !output.success {
        return Err(compile::failed(&output, &[]));
    }
    serde_json::from_str(output.text.trim()).map_err(|e| Problem::no(format!("cargo metadata: {e}")))
}

fn packages(all: &Value) -> impl Iterator<Item = &Value> {
    all["packages"].as_array().into_iter().flatten()
}

/// The engine with its pieces that belongs to these packages, if they have one.
fn of(context: &Context, all: &Value) -> Option<Result<Engine>> {
    match published(all) {
        Some(engine) => Some(fetch(context, &new::source(&engine, Path::new(""), "crates/game"))),
        None => folder_of(all).map(|folder| Ok(Engine { folder })),
    }
}

/// The commit from which the crate in these packages was published, if it is one of crates.io.
fn published(all: &Value) -> Option<new::Engine> {
    let package = packages(all).find(|package| package["name"] == CRATE)?;
    package["source"].as_str().filter(|source| source.starts_with("registry+") || source.starts_with("sparse+"))?;
    let file = Path::new(package["manifest_path"].as_str()?).with_file_name(".cargo_vcs_info.json");
    let origin: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    let rev = origin["git"]["sha1"].as_str()?.to_owned();
    Some(new::Engine::Git { url: new::REPOSITORY.into(), rev })
}

/// `crates/game/Cargo.toml` lies two folders below the engine.
fn folder_of(all: &Value) -> Option<PathBuf> {
    let manifest = packages(all).find(|package| package["name"] == CRATE)?["manifest_path"].as_str()?;
    Some(Path::new(manifest).parent()?.parent()?.parent()?.to_owned())
}

fn game(context: &Context, all: &Value) -> Result<Game> {
    let (package, need) = select(context, all)?;
    Ok(files(package, &need, engine_features(all)))
}

fn engine_features(all: &Value) -> &Value {
    packages(all).find(|p| p["name"] == CRATE).map_or(&Value::Null, |p| &p["features"])
}

fn select<'a>(context: &Context, all: &'a Value) -> Result<(&'a Value, Value)> {
    let root = |package: &Value| Path::new(package["manifest_path"].as_str().unwrap_or_default()).parent().map(real);
    let engine = |package: &Value| {
        let needs = package["dependencies"].as_array().into_iter().flatten();
        needs.filter(|need| need["kind"].is_null()).find(|need| need["name"] == CRATE).cloned()
    };
    let near = context.folder.ancestors().find(|folder| folder.join("Cargo.toml").is_file()).map(real);
    let here = packages(all).find(|package| root(package) == near);
    let package = if let Some(package) = here {
        package
    } else {
        // The top of a workspace, which may have one game or many.
        let members = all["workspace_members"].as_array().into_iter().flatten();
        let members: Vec<&Value> = members.collect();
        let games: Vec<&Value> =
            packages(all).filter(|package| members.contains(&&package["id"]) && engine(package).is_some()).collect();
        match &games[..] {
            [one] => *one,
            [] => return Err(Problem::usage("there is no game here").fix("make one with `agentengine new NAME`")),
            _ => {
                let top = near.unwrap_or_default();
                let names: Vec<String> = games
                    .iter()
                    .filter_map(|game| Some(root(game)?.strip_prefix(&top).ok()?.display().to_string()))
                    .collect();
                return Err(Problem::usage(format!("there are {} games here", games.len())).fix(format!(
                    "name one, such as `-C {}`: {}",
                    names[0],
                    names.join(", ")
                )));
            }
        }
    };
    let Some(need) = engine(package) else {
        let name = package["name"].as_str().unwrap_or_default();
        return Err(Problem::usage(format!("`{name}` does not use {CRATE}")).fix("go to the folder of a game"));
    };
    Ok((package, need))
}

fn files(package: &Value, need: &Value, known: &Value) -> Game {
    let root = Path::new(package["manifest_path"].as_str().unwrap_or_default()).parent().map(real).unwrap_or_default();
    let src = root.join("src");
    let starts = |target: &Value| {
        let kinds = target["kind"].as_array().into_iter().flatten();
        kinds.into_iter().any(|kind| kind == "bin" || kind == "lib")
    };
    let targets = package["targets"].as_array().into_iter().flatten().filter(|target| starts(target));
    let files = targets.filter_map(|target| target["src_path"].as_str()).map(PathBuf::from);
    let crates = files.filter(|file| file.parent().map(real) == Some(src.clone())).collect();
    Game { root, features: features(known, package, need), crates }
}

/// Cargo and this program can name the same folder differently, as with a link in between.
fn real(path: &Path) -> PathBuf {
    crate::kept::real(path).unwrap_or_else(|| path.to_owned())
}

/// All that the game switches on in the engine, by itself or by one of its own features.
fn features(known: &Value, package: &Value, need: &Value) -> BTreeSet<String> {
    let texts = |value: &Value| {
        let items = value.as_array().into_iter().flatten();
        items.filter_map(|item| item.as_str().map(str::to_owned)).collect::<Vec<_>>()
    };
    let mut open = texts(&need["features"]);
    open.extend((need["uses_default_features"] == true).then(|| "default".to_owned()));
    for feature in package["features"].as_object().into_iter().flat_map(|own| own.values()) {
        open.extend(
            texts(feature).iter().filter_map(|one| Some(one.strip_prefix(CRATE)?.strip_prefix('/')?.to_owned())),
        );
    }
    let mut found = BTreeSet::new();
    while let Some(feature) = open.pop() {
        if let Some(more) = known.get(&feature) {
            open.extend(texts(more).into_iter().filter(|one| !found.contains(one)));
        }
        found.insert(feature);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_crate_of_crates_io_knows_the_commit_with_its_pieces() {
        let folder = tempfile::tempdir().unwrap();
        let origin = "{\n  \"git\": {\n    \"sha1\": \"0123abcd\"\n  },\n  \"path_in_vcs\": \"crates/game\"\n}";
        fs::write(folder.path().join(".cargo_vcs_info.json"), origin).unwrap();
        let from = |source: Value| {
            let manifest = folder.path().join("Cargo.toml");
            published(&json!({"packages": [{"name": CRATE, "source": source, "manifest_path": manifest}]}))
        };
        let engine = from(json!("registry+https://github.com/rust-lang/crates.io-index"));
        assert_eq!(engine, Some(new::Engine::Git { url: new::REPOSITORY.into(), rev: "0123abcd".into() }));
        assert_eq!(from(json!("git+https://example.com/engine?rev=1#1")), None);
        assert_eq!(from(Value::Null), None);
    }

    #[test]
    fn looking_for_kits_leaves_out_dependencies_for_other_platforms() {
        let folder = tempfile::tempdir().unwrap();
        let project = |name: &str, more: &str| {
            let root = folder.path().join(name);
            fs::create_dir(&root).unwrap();
            fs::write(root.join("lib.rs"), "").unwrap();
            let text = format!(
                "[package]\nname = {name:?}\nversion = '0.1.0'\nedition = '2024'\n[lib]\npath = 'lib.rs'\n{more}"
            );
            fs::write(root.join("Cargo.toml"), text).unwrap();
            root
        };
        project("other", "");
        let root = project("here", "[target.'cfg(any())'.dependencies]\nother = { path = '../other' }\n");
        let all = metadata(&Context::new(root, None, crate::out::PATIENCE)).unwrap();
        assert_eq!(packages(&all).map(|p| p["name"].as_str().unwrap()).collect::<Vec<_>>(), ["here"]);
    }
}
