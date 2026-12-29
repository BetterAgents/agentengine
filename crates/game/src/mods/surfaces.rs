//! The surface functions of a mod, `shaders/NAME.wgsl`. Whoever only plays compiles what a stranger wrote, so each has
//! passed every check of [`Function::read`] before a game sees the mod, and these are for mods alone.
use agentengine_assets::{Assets, Kind, Text};
use agentengine_core::{Fault, Result};
use agentengine_render::Function;

/// The bytes of one. A game may have longer ones.
const LENGTH: usize = 16 << 10;
/// The files of one mod, half of what a game has room for.
const MOST: usize = 8;

pub(super) fn read(assets: &Assets) -> Result<Vec<Function>> {
    let mut paths = assets.list(Kind::Text, "shaders/");
    paths.retain(|path| Assets::surface_name(path).is_some());
    if let Some(late) = paths.get(MOST) {
        return Err(Fault::new(format!("{} surface functions, a mod has at most {MOST}", paths.len()))
            .at(late, 0)
            .fix("use numbers instead of a second file"));
    }
    paths.iter().map(|path| one(path, &assets.get::<Text>(path)?.0)).collect()
}

/// Cheap checks come first.
pub(super) fn one(path: &str, text: &str) -> Result<Function> {
    let name = Assets::surface_name(path).unwrap_or_default();
    // `Lava` beside `lava` is one file on some computers and two on others.
    let is_name = (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !is_name {
        let cause =
            "the name of a surface function has 1 to 64 small letters, digits and `_`, and begins with a letter";
        return Err(Fault::new(cause).at(path, 0).fix("rename the file and what names it"));
    }
    if text.len() > LENGTH {
        let cause = format!("{} bytes, a surface function of a mod has at most {LENGTH}", text.len());
        return Err(Fault::new(cause).at(path, 0).fix("shorten it"));
    }
    Function::read(name, path, text, &|_| Ok(()))
}
