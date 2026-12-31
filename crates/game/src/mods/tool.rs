//! What `agentengine mod` asks a game, with `--mod JSON`: the game prints one line of JSON and ends. The program for
//! players answers too, because whoever makes a mod may have nothing else of the game.
use super::list::{list, note};
use super::{Manifest, author, package};
use crate::base::Base;
use crate::crash::guard;
use crate::player::Player;
use crate::session::Session;
use crate::{Game, Mods, Settings};
use agentengine_core::{Fault, Result, closest};
use agentengine_reflect::{Value, json, serde_json};
use agentengine_world::World;
use std::path::{Path, PathBuf};

/// Of the answer. It changes when a reader of the old one would misunderstand the new one.
const FORMAT: u32 = 1;
/// The program for players takes no folder, so there is nothing to check in it.
const ASKED: &[&str] =
    if cfg!(feature = "packaged") { &["list", "new", "pack"] } else { &["check", "list", "new", "pack"] };

/// `{"do": "new"}` tells what a new mod begins with: the name and the version of the game, and a first file.
/// `{"do": "list"}` tells which mods there are and what they do to the game, for the player whose folder `home` is.
/// `{"do": "check"}` plays the game with a mod, see `check.rs`.
/// `{"do": "pack", "folder": .., "file": ..}` makes one file of the mod in that folder, if this game would take it.
/// None of them runs the code of a mod.
/// Only this reads the folder of a mod in the program for players. A start of it still finds nothing but packs.
pub fn run<G: Game>(asked: &str, folder: &Path, home: impl Fn() -> Result<Option<PathBuf>>) -> Result<Value> {
    let asked: Value = serde_json::from_str(asked)
        .map_err(|e| Fault::new(format!("`--mod` needs JSON: {e}")).fix("such as --mod '{\"do\":\"list\"}'"))?;
    let what = asked["do"].as_str().unwrap_or_default();
    if !ASKED.contains(&what) {
        let fault = Fault::new(format!("a game does not know `{what}` for mods"));
        return Err(fault.fix(closest(what, ASKED.iter().copied())));
    }
    let allowed = Settings::of::<G>().mods;
    // To list or pack one that has only code no files have to be allowed.
    let fits = if ["list", "pack"].contains(&what) { allowed.any() } else { allowed.files };
    if !fits {
        return Err(Fault::new("this game takes no files of mods").fix(if cfg!(feature = "packaged") {
            "only whoever makes the game can allow them"
        } else {
            "write `settings.mods.files = true;` into `Game::settings`, as docs/Mods.md says"
        }));
    }
    let mut says = match what {
        "list" => list::<G>(folder, home()?.as_deref())?,
        #[cfg(not(feature = "packaged"))]
        "check" => super::check::check::<G>(&asked, folder)?,
        "pack" => {
            let place = agentengine_platform::GameFolders { name: G::NAME, old: None }.place();
            packed(&asked, G::NAME, allowed, place.ok().flatten())?
        }
        _ => {
            let session = guard(|| Session::<G>::begin(1, None, folder.into(), Player::default()))??;
            let first = first(session.base(), session.state.game.world());
            json!({"game": G::NAME, "version": allowed.version, "first": first})
        }
    };
    says["format"] = FORMAT.into();
    Ok(says)
}

/// `home` is the folder of a player of the game for players.
fn packed(asked: &Value, game: &str, allowed: Mods, home: Option<PathBuf>) -> Result<Value> {
    let path = |key: &str| {
        let path = asked[key].as_str().map(PathBuf::from).filter(|path| path.is_absolute());
        path.ok_or_else(|| Fault::new(format!("`pack` needs `{key}`")).fix("give the whole path"))
    };
    let (folder, file) = (path("folder")?, path("file")?);
    made(&folder, &file, game, allowed, home).or_else(|fault| {
        // One in a file of the mod has the same form as those of `check`.
        let is_inside = !fault.file.is_empty() && Path::new(&fault.file).is_relative();
        if is_inside { Ok(json!({"faults": [note(&fault)]})) } else { Err(fault) }
    })
}

fn made(folder: &Path, file: &Path, game: &str, allowed: Mods, home: Option<PathBuf>) -> Result<Value> {
    package::has_room(file)?;
    let text = package::read_file(&folder.join("mod.toml"), package::MANIFEST)?;
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let manifest = taken(&name, &String::from_utf8_lossy(&text), game, allowed)
        .map_err(|fault| Fault { file: "mod.toml".to_owned(), ..fault })?;
    let unread = author::unread(folder, author::stamps(folder)?.iter().map(|(path, _)| path));
    let code = manifest.code.map(|code| code.file);
    let files = ["mod.toml".to_owned()].into_iter().chain(code.clone()).chain(author::names(folder)?);
    let files: Vec<_> = files.collect();
    let unseen = code.map(|file| {
        Fault::new("nobody has looked at this code, neither whether it runs nor what it does")
            .at(file, 0)
            .fix(format!("play with it before you give it away: `--with-mods {name}` runs it in the game of its maker"))
    });
    let identity = package::pack(folder, file)?;
    Ok(json!({
        "name": identity.name, "version": identity.version, "digest": identity.digest, "file": file,
        "bytes": std::fs::metadata(file)?.len(), "files": files,
        "install": home.map(|home| home.join("mods").display().to_string()),
        "notes": unread.iter().chain(&unseen).map(note).collect::<Vec<_>>(),
    }))
}

/// Whether this game would take the mod in the folder `name`, as far as its mod.toml says.
fn taken(name: &str, text: &str, game: &str, allowed: Mods) -> Result<Manifest> {
    let manifest = Manifest::parse(text)?;
    if manifest.name != name {
        let fault = Fault::new(format!("the mod in the folder `{name}` calls itself `{}`", manifest.name));
        return Err(fault.fix("give both the same name"));
    }
    manifest.accepts(game, allowed.version)?;
    Ok(manifest)
}

/// What gives a thing its color, and the field with the color.
const COLORS: [(&str, &str); 2] = [("material", "color"), ("shape2", "fill")];

/// A file that changes something which everybody sees and nothing depends on: the color of the first thing in the start
/// scene that has one.
fn first(base: &Base, world: Option<&World>) -> Value {
    let loaded = world.map(agentengine_scene::loaded).unwrap_or_default();
    for (scene, _) in &loaded {
        let text = base.scenes.text(&format!("scenes/{scene}.toml")).unwrap_or_default();
        let table: toml::Table = text.parse().unwrap_or_default();
        for (name, entity) in table.get("entities").and_then(toml::Value::as_table).into_iter().flatten() {
            let color = |(part, key)| Some((part, key, entity.get(part)?.get(key)?.as_str()?));
            let Some((part, key, old)) = COLORS.into_iter().find_map(color) else { continue };
            let new = if old == "#ff3fa4" { "#3fd0ff" } else { "#ff3fa4" };
            let one = |key: &str, value: toml::Value| toml::Table::from_iter([(key.to_owned(), value)]);
            let entity = one(name, one(part, one(key, new.into()).into()).into());
            let text = format!(
                "# This goes over the scene of the game with the same name. All else there stays as it is.\n{}",
                one("entities", entity.into())
            );
            return json!({"file": format!("scenes/{scene}.add.toml"), "text": text, "entity": name, "scene": scene});
        }
    }
    let why = match &loaded[..] {
        [] => "the game does not begin in a scene that is a file".to_owned(),
        [(scene, _), ..] => format!("nothing in assets/scenes/{scene}.toml has a color of its own"),
    };
    json!({"why": why})
}
