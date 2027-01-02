//! The names of `describe assets` before a game runs: those of the engine from its source, and the files of the game. The
//! first build takes minutes, and then somebody writes the code and the scenes that need these names.
use std::fmt::Write;
use std::fs;
use std::path::Path;

/// What the running game says too, see `game/src/stock.rs`. `None` if the source is written in another way.
pub(super) fn assets(engine: &Path, game: Option<&Path>) -> Option<String> {
    let read = |path: &str| fs::read_to_string(engine.join(path)).ok();
    let stock = read("crates/game/src/stock.rs")?;
    let mut out = super::constant(&stock, "HEAD")?;
    for line in stock.lines().filter_map(|line| line.trim().strip_prefix("line(")) {
        let (what, rest) = quoted(line)?;
        let names = match rest {
            _ if rest.contains("particles::names()") => {
                stems(&engine.join("crates/particles/effects"), "toml").join(", ")
            }
            _ if rest.contains("DECALS") => texts(array(&read("crates/land/src/decal.rs")?, "NAMES")?).join(", "),
            _ if rest.contains("sound::") => {
                let all = if rest.contains("LOOPS") { "LOOPS" } else { "SOUNDS" };
                let all = texts(array(&read("crates/game/src/sound/made.rs")?, all)?);
                all.chunks_exact(2).map(|pair| format!("{} ({})", pair[0], pair[1])).collect::<Vec<_>>().join(", ")
            }
            _ => quoted(rest)?.0,
        };
        let _ = writeln!(out, "{what}: {names}");
    }
    out.push_str("\nThe files of the game, below `assets`:\n");
    let before = out.len();
    if let Some(folder) = game.map(|game| game.join("assets")) {
        for (what, names) in of_game(&folder) {
            if !names.is_empty() {
                let _ = writeln!(out, "{what}: {}", names.join(", "));
            }
        }
    }
    if out.len() == before {
        out.push_str("none yet\n");
    }
    Some(out + &super::constant(&stock, "MORE")? + &super::constant(&stock, "RULES")?)
}

/// By their endings, as the cooker tells them apart.
fn of_game(folder: &Path) -> Vec<(&'static str, Vec<String>)> {
    let mut all: Vec<(&str, Vec<String>)> =
        ["Pictures", "Models", "Sounds", "Echoes", "Fonts"].map(|what| (what, Vec::new())).into();
    let mut files = Vec::new();
    super::walk_all(folder, &mut files);
    for file in files {
        let name = slashes(&file, folder);
        let place = match name.rsplit_once('.').map_or("", |(_, ending)| ending) {
            "png" if name.starts_with("heights/") => continue,
            "png" | "webp" | "jpg" | "jpeg" | "svg" | "dds" => 0,
            "glb" | "gltf" => 1,
            "wav" | "echo" if name.starts_with("echo/") => 3,
            "wav" | "ogg" | "qoa" => 2,
            "ttf" | "otf" => 4,
            _ => continue,
        };
        all[place].1.push(name);
    }
    for (what, inside) in [
        ("Effects", "effects"),
        ("Graphs", "animations"),
        ("Decals", "decals"),
        ("Materials", "materials"),
        ("Music", "music"),
    ] {
        all.push((what, stems(&folder.join(inside), "toml")));
    }
    all
}

/// The names of the files with an ending in a folder, without it.
fn stems(folder: &Path, ending: &str) -> Vec<String> {
    let mut files = Vec::new();
    super::under(folder, ending, &mut files);
    let end = format!(".{ending}");
    files.iter().map(|file| slashes(file, folder).trim_end_matches(&end).to_owned()).collect()
}

fn slashes(file: &Path, folder: &Path) -> String {
    file.strip_prefix(folder).unwrap_or(file).to_string_lossy().replace('\\', "/")
}

/// The first text in quotes, and what comes behind it.
fn quoted(code: &str) -> Option<(String, &str)> {
    let begin = code.find('"')? + 1;
    let mut out = String::new();
    let mut signs = code[begin..].char_indices();
    while let Some((at, sign)) = signs.next() {
        match sign {
            '"' => return Some((out, &code[begin + at + 1..])),
            '\\' => out.push(signs.next()?.1),
            sign => out.push(sign),
        }
    }
    None
}

fn texts(mut code: &str) -> Vec<String> {
    std::iter::from_fn(|| {
        let (text, rest) = quoted(code)?;
        code = rest;
        Some(text)
    })
    .collect()
}

/// What stands between the brackets of a constant.
fn array<'a>(file: &'a str, name: &str) -> Option<&'a str> {
    let code = file.split_once(&format!("const {name}: ["))?.1;
    Some(code.split_once('=')?.1.split_once("];")?.0)
}
