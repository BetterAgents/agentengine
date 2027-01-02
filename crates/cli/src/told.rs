//! `describe` without a game that runs: what the engine, the pieces and the game say about themselves in their source.
//! The first build of a game takes minutes, and that is when somebody has the time to read.
use crate::closest::closest;
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::{brief, engine, kit};
use serde_json::json;
use source::{inside, names, types};
use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub mod ask;
mod names;
mod pages;
#[path = "../../game/src/api/source.rs"]
mod source;
mod source_types;

/// A file, and the path that a game writes before what is in it.
struct File {
    path: String,
    /// As somebody finds it.
    shown: String,
    text: String,
    /// The names that others see, unless it is a file of the game itself.
    seen: Option<String>,
}

/// Something with the name that was asked for.
struct Found<'a> {
    file: &'a File,
    name: &'a str,
    component: Option<String>,
}

/// What `describe` knows by itself, and where that is written: in a file of its own, or as a constant with the type that
/// such a file is, and its module where others have the same name.
const PAGES: [(&str, &str); 7] = [
    ("code", "docs/Interface.md"),
    ("map", "crates/game/src/describe/map.md"),
    ("playtest", "docs/Playtest.md"),
    ("dials", "docs/Tuning.md"),
    ("surfaces", "crates/game/Surfaces.md"),
    ("motion", "crates/game/src/describe/motion.md"),
    ("math", "crates/game/src/describe/math.md"),
];
const TOPICS: [(&str, &str, &str); 11] = [
    ("scenes", "GRAMMAR", ""),
    ("sheets", "SHEETS", "sprite::Sheet"),
    ("effects", "EFFECTS", "Effect"),
    ("graphs", "GRAPHS", "Graph"),
    ("music", "MUSIC", "Piece"),
    ("profile", "PROFILE", "Preferences"),
    ("probes", "PROBES", "Probes"),
    ("decals", "DECALS", "Decal"),
    ("materials", "MATERIALS", "Material"),
    ("land", "LAND", ""),
    ("lookdev", "EXAMPLE", "critic::Limits"),
];
/// Another word for a page.
const ALSO: [(&str, &str); 2] = [("real", "math"), ("landscape", "land")];
/// Only the program knows these.
const RUNNING: [&str; 2] = ["commands", "keys"];
/// Everybody knows them, so nothing refers to them.
const PLAIN: [&str; 12] = [
    "Vec2",
    "Vec3",
    "Quat",
    "Color",
    "Entity",
    "Rect2",
    "Transform",
    "Transform2",
    "Transform3D",
    "Value",
    "Option",
    "Tick",
];

pub fn run(context: &mut Context, about: &str) -> Result<()> {
    tell(context, about, "No game runs: this is from the source. A running game also knows its commands and its state.")
}

/// What the running game does not know.
pub fn beside(context: &mut Context, about: &str) -> Result<()> {
    tell(context, about, "The running game does not know it, this is from the source.")
}

fn tell(context: &mut Context, about: &str, head: &str) -> Result<()> {
    let (about, part) = brief::split(about);
    let (about, part) = match (about, part) {
        ("math" | "real", Some(name)) => (name, None),
        _ => (about, part),
    };
    let about = ALSO.iter().find(|(other, _)| *other == about).map_or(about, |(_, page)| page);
    let (engine, game) = engine::find(context)?;
    let root = game.ok().map(|game| game.root);
    let folder = &engine.folder;
    let page = PAGES.iter().find(|(name, _)| *name == about);
    let text = match page {
        Some((_, file)) => read(&folder.join(file))?,
        None if about == "assets" => names::assets(folder, root.as_deref()).ok_or_else(|| {
            Problem::no("the engine does not say what it has").fix("`agentengine run`, then ask again")
        })?,
        None if about == "fonts" => fonts(&read(&folder.join("crates/game/src/frame.rs"))?),
        None => {
            let files = files(folder, root.as_deref());
            let own = root.as_deref().and_then(|root| own_files(&files, root, about));
            match own.or_else(|| answer(folder, &files, about)) {
                Some(text) => text,
                None => return Err(unknown(folder, &files, about)),
            }
        }
    };
    let lines = text.trim_end().lines().map(str::to_owned).collect();
    let lines = linked(folder, about, brief::told(context, lines, about, part)?);
    if part.is_some()
        && !context.json
        && lines.len() < context.most
        && let Some(game) = root
    {
        ask::remember(&game, &lines.join("\n"));
    }
    let lines = [format!("// {head}")].into_iter().chain(lines).collect();
    context.answer(lines, &json!({"about": about, "text": text}), "`--all` shows all");
    Ok(())
}

/// The links of a page lead from where it lies in the engine, which is another place than the game of who reads it. So
/// each says how to read on from there: with a command, or by the whole path of the file.
fn linked(engine: &Path, about: &str, lines: Vec<String>) -> Vec<String> {
    let Some((_, page)) = PAGES.iter().find(|(name, _)| *name == about) else { return lines };
    let from = Path::new(page).parent().unwrap_or(Path::new(""));
    lines.into_iter().map(|line| follow(engine, from, &line)).collect()
}

/// The same for a running game, which has the page and not its place.
pub fn linked_for(context: &Context, about: &str, lines: Vec<String>) -> Vec<String> {
    let has_link = |line: &String| line.contains("](") && line.contains(".md");
    if !PAGES.iter().any(|(name, _)| *name == about) || !lines.iter().any(has_link) {
        return lines;
    }
    match engine::find(context) {
        Ok((engine, _)) => linked(&engine.folder, about, lines),
        Err(_) => lines,
    }
}

/// A line of a file in the folder `from` of the engine, with its links to other files of it as somebody can follow them.
pub fn follow(engine: &Path, from: &Path, line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some((before, after)) = rest.split_once("](") {
        let Some((address, behind)) = after.split_once(')') else { break };
        rest = behind;
        let (file, part) = address.split_once('#').unwrap_or((address, ""));
        let mut path = PathBuf::new();
        for step in from.join(file).components() {
            match step {
                Component::ParentDir => drop(path.pop()),
                Component::CurDir => {}
                step => path.push(step),
            }
        }
        if file.is_empty() || file.contains("://") || !engine.join(&path).exists() {
            let _ = write!(out, "{before}]({address})");
            continue;
        }
        let name = path.to_string_lossy().replace('\\', "/");
        let recipe = name.strip_prefix("docs/recipes/").and_then(|name| name.strip_suffix(".md"));
        let page = PAGES.iter().find(|(_, file)| *file == name);
        let part = if part.is_empty() { String::new() } else { format!("#{part}") };
        let (start, words) = before.rsplit_once('[').unwrap_or((before, ""));
        let _ = match (recipe, page) {
            (Some(recipe), _) => write!(out, "{start}{words} (`agentengine recipes {recipe}`)"),
            (_, Some((page, _))) => write!(out, "{start}{words} (`agentengine describe {page}`)"),
            _ if name.ends_with(".md") && path.is_relative() => {
                write!(out, "{start}{words} (`agentengine ask --page {name}{part}`)")
            }
            _ => write!(out, "{start}{words} ({}{part})", engine.join(&path).display()),
        };
    }
    out + rest
}

/// How the files of a folder are written that the game or one of its pieces has made up: `types.files::<Quest>("quests")`
/// for tables with the fields of a type, `types.texts::<Talk>("dialogues", "txt", ABOUT, ..)` for texts with a page.
fn own_files(files: &[File], root: &Path, about: &str) -> Option<String> {
    let (file, kind, after) = files.iter().filter(|file| !file.shown.is_empty()).find_map(|file| {
        file.text.match_indices(&format!("\"{about}\"")).find_map(|(at, name)| {
            let (before, kind) = file.text[..at].trim_end().strip_suffix('(')?.strip_suffix('>')?.rsplit_once("::<")?;
            let is_one = before.ends_with(".files") || before.ends_with(".texts");
            is_one.then(|| (file, kind, &file.text[at + name.len()..]))
        })
    })?;
    // Only what this call is given, and not the next one behind it.
    let mut open = 1;
    let end = after.find(|c: char| {
        open += i32::from(c == '(') - i32::from(c == ')');
        open == 0
    });
    let mut given = after[..end.unwrap_or(after.len())].split(',').map(str::trim);
    let ending = given.nth(1).and_then(|ending| ending.strip_prefix('"')?.strip_suffix('"')).unwrap_or("toml");
    let all = all(files);
    let (module, name) = module(kind);
    let near = |one: &&Found<'_>| one.name == name && one.file.path.ends_with(module);
    let of_type = all.iter().filter(near).min_by_key(|one| (!std::ptr::eq(one.file, file), one.file.shown.is_empty()));
    let page = given.next().and_then(|page| constant(&file.text, page));
    let how = page.or_else(|| of_type.map(|one| with_what_it_names(files, &all, one)))?;
    let mut out = format!("Each `assets/{about}/*.{ending}` is one of these.\n\n{how}\n");
    let mut own = Vec::new();
    under(&root.join("assets").join(about), ending, &mut own);
    let texts = own.iter().filter_map(|path| Some((path, fs::read_to_string(path).ok()?)));
    if let Some((path, text)) = texts.min_by_key(|(_, text)| text.len()) {
        let shown = path.strip_prefix(root).unwrap_or(path).display().to_string().replace('\\', "/");
        let _ = write!(out, "\n# {shown}\n\n{}\n", text.trim_end());
    }
    Some(out)
}

fn under(folder: &Path, ending: &str, out: &mut Vec<PathBuf>) {
    let mut paths: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|one| one.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            under(&path, ending, out);
        } else if path.extension().is_some_and(|own| own == ending) {
            out.push(path);
        }
    }
}

/// All files below a folder, in the order of their names.
fn walk_all(folder: &Path, out: &mut Vec<PathBuf>) {
    let mut paths: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|one| one.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() { walk_all(&path, out) } else { out.push(path) }
    }
}

/// The fonts that are always there are constants, which no type leads to.
fn fonts(frame: &str) -> String {
    let own =
        frame.split_once("pub mod fonts {").and_then(|(_, rest)| rest.split_once("\n}")).map_or("", |(own, _)| own);
    format!(
        "// In code agentengine_game::fonts\npub mod fonts {{{own}\n}}\n// `frame.write(fonts::TITLE, \"Boo\", at, 60., Color::WHITE, \
         Align::Center)`, with `agentengine_game::canvas::Align`."
    )
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| Problem::file(path, &e))
}

/// The files of the crates that a game can name, by what `agentengine-game` says of them, and those of the game.
fn files(engine: &Path, game: Option<&Path>) -> Vec<File> {
    let crates = engine.join("crates");
    let root = fs::read_to_string(crates.join("game/src/lib.rs")).unwrap_or_default();
    let mut parts = vec![("game", String::new()), ("core", "math::".to_owned())];
    for line in root.lines() {
        if let Some((name, module)) = line.strip_prefix("pub use agentengine_").and_then(|rest| rest.split_once(" as "))
        {
            parts.push((name, format!("{}::", module.trim_end_matches(';'))));
        }
    }
    let mut out = Vec::new();
    for (name, module) in parts {
        let folder = crates.join(name).join("src");
        let seen = fs::read_to_string(folder.join("lib.rs")).unwrap_or_default();
        let vectors = (name == "core").then(|| fs::read_to_string(folder.join("math/vector.rs")).unwrap_or_default());
        let mut paths = Vec::new();
        walk(&folder, &mut paths);
        for path in paths {
            let Ok(mut text) = fs::read_to_string(&path) else { continue };
            if name == "physics" && path.starts_with(folder.join("shared")) {
                out.extend(source_types::flat(&text, &seen));
                text = source_types::substitute(&text, &[("Point", "Vec3"), ("Spin", "Vec3"), ("Place", "Transform")]);
            }
            if let Some(macros) = &vectors {
                let module = if path.ends_with("time.rs") || path.ends_with("fault.rs") {
                    "prelude"
                } else if path.ends_with("math/scalar.rs") {
                    let heads = source_types::declarations(&text, "        ")
                        .into_iter()
                        .map(|head| format!("pub {}", head.replace("$t", "f64")))
                        .collect::<Vec<_>>()
                        .join("\n");
                    text.push('\n');
                    text.push_str(&heads);
                    "math::scalar"
                } else if path.ends_with("math/real.rs") {
                    text.push_str(&source_types::real(&text));
                    "math::real"
                } else if path.starts_with(folder.join("math")) {
                    if path.ends_with("math/rect.rs") {
                        text.push_str(&source_types::rectangles(&text));
                    }
                    text.push_str(&source_types::vectors(&text, macros));
                    "math"
                } else {
                    continue;
                };
                out.push(File {
                    path: format!("agentengine_game::{module}::"),
                    shown: String::new(),
                    text,
                    seen: None,
                });
                continue;
            }
            // `critic.rs` and `motion.rs` are modules of their own.
            let own = path.strip_prefix(&folder).ok().and_then(|path| path.to_str()).unwrap_or_default();
            let own = own.split(['/', '\\', '.']).next().unwrap_or_default();
            let is_open = seen.contains(&format!("\npub mod {own};"));
            let (path, seen) = if is_open && (name == "game" || !seen.contains(&format!("\npub use {own}::"))) {
                // A module of another crate, such as `land::grid`, shows what its own file names.
                let first = folder.join(format!("{own}.rs"));
                let seen = (path != first).then(|| fs::read_to_string(&first).unwrap_or_default());
                (format!("{module}{own}::"), seen)
            } else if name == "game" && own != "lib" {
                // Several private modules can have a View. Only the one exported through this module is public.
                let prefix = format!("{own}::");
                let exports = seen
                    .split("pub use ")
                    .skip(1)
                    .filter(|line| line.starts_with(&prefix))
                    .filter_map(|line| line.split_once(';').map(|(items, _)| format!("pub use {items};")))
                    .collect::<Vec<_>>()
                    .join("\n");
                (module.clone(), Some(exports))
            } else {
                (module.clone(), Some(seen.clone()))
            };
            out.push(File { path: format!("agentengine_game::{path}"), shown: String::new(), text, seen });
        }
    }
    if let Some(root) = game {
        let folder = root.join("src");
        let mut paths = Vec::new();
        walk(&folder, &mut paths);
        for path in paths {
            let (Ok(text), Ok(own)) = (fs::read_to_string(&path), path.strip_prefix(&folder)) else { continue };
            let own = own.with_extension("").to_string_lossy().replace(['/', '\\'], "::");
            let own = own.trim_end_matches("::mod");
            let path = if ["main", "lib"].contains(&own) { "crate::".into() } else { format!("crate::{own}::") };
            let shown = format!("src/{}.rs", own.replace("::", "/"));
            out.push(File { path, shown, text, seen: None });
        }
    }
    out
}

fn walk(folder: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> =
        fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if path.is_dir() {
            walk(&path, out);
        } else if name.ends_with(".rs") && !["tests.rs", "test.rs"].contains(&name.as_str()) {
            out.push(path);
        }
    }
}

/// All types that can be named from outside, in the order of the files.
fn all(files: &[File]) -> Vec<Found<'_>> {
    let mut out = Vec::new();
    for file in files {
        for (name, attributes) in types(&file.text) {
            // A crate shows what its first file names, or all of a module.
            let is_seen = file.seen.as_ref().is_none_or(|seen| {
                names(seen, name) || seen.lines().any(|line| line.starts_with("pub use") && line.ends_with("::*;"))
            });
            if is_seen && !attributes.contains("#[cfg(not(feature = ") {
                out.push(Found { file, name, component: component(name, &attributes) });
            }
        }
    }
    out
}

/// `sprite::Sheet` as `sprite::` and `Sheet`.
fn module(path: &str) -> (&str, &str) {
    path.split_at(path.rfind("::").map_or(0, |at| at + 2))
}

fn answer(engine: &Path, files: &[File], about: &str) -> Option<String> {
    let query = about;
    let all = all(files);
    if about.is_empty() {
        return Some(overview(&all));
    }
    // Of two with the same name one is meant by its path, as the page of both writes it.
    let (module, about) = module(about);
    if let Some((_, name, kind)) = TOPICS.iter().find(|(topic, ..)| *topic == about) {
        let (module, kind) = self::module(kind);
        let file = match *name {
            "GRAMMAR" => "crates/scene/src/schema.rs",
            "EXAMPLE" => "crates/game/src/critic/lookdev.rs",
            _ => "crates/game/src/describe.rs",
        };
        let mut text = constant(&fs::read_to_string(engine.join(file)).ok()?, name)?;
        let holds =
            |file: &&File| file.path.ends_with(module) && types(&file.text).iter().any(|(name, _)| *name == kind);
        if let Some(file) = files.iter().find(holds) {
            let _ = write!(text, "\n{}", with_what_it_names(files, &all, &Found { file, name: kind, component: None }));
        } else if about == "scenes" {
            let patterns = patterns(&fs::read_to_string(engine.join("crates/scene/src/place.rs")).ok()?);
            let short: String = patterns.iter().map(|one| line_of(one)).collect();
            let all = components(&all, None);
            let _ = write!(text, "{short}\nComponents: {all}\n`describe NAME` tells of one.\n");
            // Behind what a short answer shows.
            let _ = write!(text, "\n{DETAILS}\n{}", patterns.concat());
        }
        if about == "lookdev" {
            let colors = fs::read_to_string(engine.join("crates/game/src/critic/lookdev/colors.rs")).ok()?;
            let name = |line: &str| Some(line.trim().strip_prefix("(\"")?.split_once("\", 0x")?.0.to_owned());
            let _ = writeln!(text, "\nColors: {}.", colors.lines().filter_map(name).collect::<Vec<_>>().join(", "));
        }
        return Some(text);
    }
    let same = |name: &str| name.eq_ignore_ascii_case(about) || name.replace('_', "").eq_ignore_ascii_case(about);
    let mut found: Vec<&Found<'_>> = all
        .iter()
        .filter(|one| one.file.path.ends_with(module))
        .filter(|one| same(one.name) || one.component.as_deref().is_some_and(same))
        .collect();
    if let Some(code) = source_types::function(files, query)
        && (found.is_empty()
            || code.starts_with("use agentengine_game::math::")
            || code.starts_with(&format!("use agentengine_game::{about};")))
    {
        return Some(code);
    }
    // The component, which a scene can have, before what only the code knows.
    found.sort_by_key(|one| one.component.is_none());
    // `Step` is the type, and `step` can be a field or a function too.
    let exact = found.iter().any(|one| one.name == about);
    let parts =
        all.iter().filter(|_| !exact).flat_map(|one| parts_of(files, one).into_iter().map(move |part| (one, part)));
    let inside: Vec<(String, &Found<'_>, String)> = parts
        .filter(|(_, (name, _))| same(name))
        .map(|(one, (name, lines))| (name, one, plain(&lines.join("\n"))))
        .collect();
    if found.is_empty() && inside.is_empty() {
        return None;
    }
    let mut out = String::new();
    let count = found.len() + inside.len();
    if count > 1 {
        let kinds = found.iter().map(|one| format!("{}{}", one.file.path, one.name));
        let parts = inside.iter().map(|(name, one, _)| format!("{}::{name}", one.name));
        let _ = writeln!(out, "// {count} are called so: {}\n", kinds.chain(parts).collect::<Vec<_>>().join(", "));
    }
    let blocks = found.iter().map(|one| with_what_it_names(files, &all, one));
    // Of whom only a part is called so.
    let parts = inside.iter().map(|(_, one, text)| format!("// In {}{}\n{text}\n", one.file.path, one.name));
    let few = if found.is_empty() { 12 } else { 4 };
    out.push_str(&blocks.chain(parts.take(few)).collect::<Vec<_>>().join("\n"));
    Some(out)
}

/// The files that can have functions of a type: its own first, and all others of its crate, also those without a type.
fn beside_it<'a>(files: &'a [File], one: &'a Found<'a>) -> impl Iterator<Item = &'a File> {
    let has_own = |file: &File| types(&file.text).iter().any(|(name, _)| *name == one.name);
    let others = files.iter().filter(move |file| {
        file.path == one.file.path && !std::ptr::eq(*file, one.file) && names(&file.text, one.name) && !has_own(file)
    });
    [one.file].into_iter().chain(others)
}

/// A name in a bound such as `impl<G: Game> Host<G>` does not own the methods of Host.
fn functions(file: &str, name: &str) -> Vec<(String, Vec<String>)> {
    source::functions(file, name).into_iter().filter(|(head, _)| brief::called(head) == name).collect()
}

/// The fields, variants and functions of a type, wherever in its crate they are written.
fn parts_of(files: &[File], one: &Found<'_>) -> Vec<(String, Vec<String>)> {
    let mut parts = Vec::new();
    if let Some(data) = source_types::definition(&one.file.text, one.name) {
        let lines = data.lines().filter(|line| line.starts_with("    ")).map(str::to_owned);
        for (mut key, lines) in source::parts(lines) {
            if key == "type"
                && let Some(ty) = lines.last().and_then(|line| line.trim().strip_prefix("type "))
            {
                key = ty.split([' ', ':', '<']).next().unwrap_or(ty).to_owned();
            }
            parts.push((key, lines));
        }
    }
    for file in beside_it(files, one) {
        let found: Vec<String> = functions(&file.text, one.name).into_iter().flat_map(|(_, found)| found).collect();
        parts.extend(source::parts(found.into_iter()));
    }
    parts
}

/// A type with its functions, and then those of its file that its fields name.
fn with_what_it_names(files: &[File], all: &[Found<'_>], first: &Found<'_>) -> String {
    let mut out = String::new();
    let mut wanted = vec![first];
    let mut next = 0;
    while let Some(one) = wanted.get(next).copied() {
        next += 1;
        let Some(text) = source_types::definition(&one.file.text, one.name) else { break };
        let words: BTreeSet<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("///"))
            .flat_map(|line| line.split(|c: char| !c.is_alphanumeric() && c != '_'))
            .filter(|word| word.starts_with(char::is_uppercase) && !PLAIN.contains(word))
            .collect();
        for word in words {
            // Of two with this name the one that lies nearer is meant.
            let other = all.iter().filter(|other| other.name == word && other.file.path == one.file.path);
            let near = other.min_by_key(|other| !std::ptr::eq(other.file, one.file));
            if let Some(other) = near.filter(|other| wanted.iter().all(|known| known.name != other.name))
                && wanted.len() < 9
            {
                wanted.push(other);
            }
        }
        if next > 1 {
            out.push('\n');
        }
        let place = if one.file.shown.is_empty() { String::new() } else { format!(", in {}", one.file.shown) };
        let what = one.component.as_ref().map_or_else(String::new, |name| format!("the component `{name}`; "));
        let _ = writeln!(out, "// {what}in code {}{}{place}\n{}", one.file.path, one.name, plain(&text));
        if next == 1 {
            // One block for all that have the same head.
            let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
            for (head, found) in beside_it(files, one).flat_map(|file| functions(&file.text, one.name)) {
                match blocks.iter_mut().find(|(other, _)| *other == head) {
                    Some((_, all)) => all.extend(found),
                    None => blocks.push((head, found)),
                }
            }
            for (head, found) in blocks {
                let _ = writeln!(out, "{head}\n{}\n}}", plain(&found.join("\n")));
            }
        }
    }
    out
}

fn components(all: &[Found<'_>], of_game: Option<bool>) -> String {
    let own = |one: &&Found<'_>| of_game.is_none_or(|of_game| one.file.path.starts_with("crate::") == of_game);
    let names: BTreeSet<&str> = all.iter().filter(own).filter_map(|one| one.component.as_deref()).collect();
    names.into_iter().collect::<Vec<_>>().join(", ")
}

fn overview(all: &[Found<'_>]) -> String {
    let own = components(all, Some(true));
    let own = if own.is_empty() { String::new() } else { format!("Of the game and its pieces: {own}\n") };
    let topics = PAGES.iter().map(|(name, _)| *name).chain(TOPICS.iter().map(|(name, ..)| *name));
    let topics: Vec<String> = topics.map(|name| format!("`{name}`")).collect();
    format!(
        "# Components of the entities\n\n{own}Of the engine: {}\n\n`describe NAME` tells of one, or of a type of the code \
         such as `Step`, `Frame`, `World`, `Ui`.\nPages: {}.\nNames of sounds, effects and files: `assets`.\nThese need a game that runs: `commands`, `keys`.\n",
        components(all, Some(false)),
        topics.join(", ")
    )
}

fn unknown(engine: &Path, files: &[File], about: &str) -> Problem {
    if RUNNING.contains(&about) {
        return Problem::no(format!("only a game that runs can tell its `{about}`")).fix(
            "`agentengine run` starts it. Without one: `describe NAME` for a component or a type, `describe scenes`",
        );
    }
    if [".glb", ".gltf"].iter().any(|end| about.ends_with(end)) {
        return Problem::no(format!("only a game that runs can tell what is in `{about}`"))
            .fix("`agentengine run` starts it. `agentengine check --model FILE` builds the game and then asks it");
    }
    // A piece that the game does not have yet.
    let same = |kit: &&kit::Kit| kit.short().replace('-', "").eq_ignore_ascii_case(&about.replace(['_', '-'], ""));
    if let Some(kit) = kit::all(&engine.join("kits")).0.iter().find(same) {
        return Problem::no(format!("the game has no `{about}` yet"))
            .fix(format!("it comes with a piece: `agentengine kits {0}`, `agentengine add {0}`", kit.name));
    }
    let all = all(files);
    let mut known: Vec<&str> =
        all.iter().flat_map(|one| [Some(one.name), one.component.as_deref()]).flatten().collect();
    known.extend(PAGES.iter().map(|(name, _)| *name).chain(TOPICS.iter().map(|(name, ..)| *name)));
    let near = closest(about, &known);
    let near = if near.starts_with("did you mean") { near } else { "`describe` lists the components".into() };
    Problem::no(format!("no component, type, field or function is called `{about}`"))
        .fix(format!("{near} A game that runs also knows its commands and its state"))
}

/// Without the links of the documentation: "see [`Sky`](crate::Sky)" becomes "see `Sky`".
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("[`") {
        out.push_str(&rest[..start]);
        let link = &rest[start + 1..];
        let Some(end) = link.find("`]") else { break };
        out.push_str(&link[..=end]);
        rest = &link[end + 2..];
        if let Some(address) = rest.strip_prefix('(')
            && let Some(end) = address.find(')')
        {
            // The address of a function has parentheses itself.
            rest = address[end + 1..].trim_start_matches(')');
        }
    }
    out + rest
}

/// `EnemyFlat` is the component `enemy_flat`, as the derive writes it.
fn snake(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, c) in letters.iter().enumerate() {
        let after_small = i > 0 && !letters[i - 1].is_uppercase() && letters[i - 1] != '_';
        let before_small = i > 0 && letters.get(i + 1).is_some_and(|next| next.is_lowercase());
        if c.is_uppercase() && (after_small || before_small) {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// Above what only `describe scenes --all` shows.
pub const DETAILS: &str = "The patterns for `at` with all their fields:";

/// What `at` takes besides a place, from the private types that read it.
fn patterns(file: &str) -> Vec<String> {
    let open = |line: &str| match line.strip_prefix("    ") {
        Some(field) if field.starts_with(|c: char| c.is_ascii_lowercase()) => format!("    pub {field}\n"),
        None if line.starts_with("struct ") || line.starts_with("enum ") => format!("pub {line}\n"),
        _ => format!("{line}\n"),
    };
    let file: String = file.lines().map(open).collect();
    let all = ["Grid", "Ring", "Face", "Line", "Scatter", "Letter"].iter().filter_map(|name| source::data(&file, name));
    all.map(|one| one.replace("pub ", "") + "\n").collect()
}
/// `Ring { ring: u32, radius: f32 }` of a type with a comment at each field.
fn line_of(data: &str) -> String {
    let code = data.lines().filter(|line| !line.trim_start().starts_with("///"));
    let code: Vec<&str> = code.map(|line| line.split(" // ").next().unwrap_or_default().trim()).collect();
    let code = code.join(" ").replace(", }", " }");
    format!("    {}\n", code.trim_start_matches("struct ").trim_start_matches("enum "))
}

/// The name of a type as a component of a scene, if it is one, by the attributes above it.
fn component(name: &str, attributes: &str) -> Option<String> {
    if let Some((_, rest)) = attributes.split_once("#[component(name = \"") {
        return rest.split('"').next().map(str::to_owned);
    }
    let is_one = attributes.lines().any(|line| line.starts_with("#[derive(") && names(line, "Component"));
    is_one.then(|| snake(name))
}

/// The text of a constant such as `const SHEETS: &str = "..";`.
fn constant(file: &str, name: &str) -> Option<String> {
    let text = file.split_once(&format!("const {name}: &str = "))?.1;
    if let Some(text) = text.strip_prefix('r') {
        let marks = text.len() - text.trim_start_matches('#').len();
        let (open, close) = (format!("{}\"", "#".repeat(marks)), format!("\"{};", "#".repeat(marks)));
        return Some(text.strip_prefix(&open)?.split_once(&close)?.0.to_owned());
    }
    let mut out = String::new();
    let mut signs = text.strip_prefix('"')?.chars().peekable();
    while let Some(sign) = signs.next() {
        match sign {
            '"' => return Some(out),
            '\\' => match signs.next()? {
                'n' => out.push('\n'),
                // The next line begins with its first letter.
                '\n' => while signs.next_if(|c| c.is_whitespace()).is_some() {},
                other => out.push(other),
            },
            sign => out.push(sign),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r###"
const SAID: &str = "\
One \"word\".
    Two.
";
const RAW: &str = r##"a "b""##;
"###;

    #[test]
    fn a_short_page_about_scenes_names_all_patterns_and_components() {
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = answer(&engine, &files(&engine, None), "scenes").unwrap();
        let context = Context::new(PathBuf::new(), None, crate::out::PATIENCE);
        let lines = text.lines().map(str::to_owned).collect();
        let short = brief::told(&context, lines, "scenes", None).unwrap().join("\n");
        for part in ["Grid { grid", "Letter { letter", "Components: ", " wind", "scenes --all"] {
            assert!(short.contains(part), "`{part}` is not in\n{short}");
        }
        assert!(text.contains("/// Turn each one to the centre") && !short.contains("/// Turn each one"));
    }

    #[test]
    fn a_text_is_read_as_the_compiler_reads_it() {
        assert_eq!(constant(FILE, "SAID").unwrap(), "One \"word\".\n    Two.\n");
        assert_eq!(constant(FILE, "RAW").unwrap(), "a \"b\"");
        assert_eq!(constant(FILE, "NONE"), None);
    }

    /// The engine that this program lies in, without a game.
    #[test]
    fn the_source_of_the_engine_answers() {
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let files = files(engine, None);
        let tell = |about: &str| answer(engine, &files, about).unwrap_or_else(|| panic!("nothing about {about}"));
        for (about, parts) in [
            (
                "ambient2",
                &[
                    "the component `ambient2`; in code agentengine_game::sprite::Ambient2",
                    "energy: f32, // at least 0, = 0.12",
                ][..],
            ),
            ("Step", &["in code agentengine_game::Step", "pub fn spawn(&mut self, world: &mut World, prefab: &str"]),
            ("Physics", &["agentengine_game::physics::Physics", "pub fn ray(&self"]),
            ("clip", &["agentengine_game::animation::Clip", "agentengine_game::sprite::Clip", "SpriteAnimation::clip"]),
            ("quick_effects", &["In agentengine_game::Settings", "pub quick_effects: bool"]),
            ("effects", &["[emitters.puff]", "pub struct Effect"]),
            ("sheets", &["terrains.grass", "in code agentengine_game::sprite::Sheet", "47 tiles by sides and corners"]),
            ("agentengine_game::sprite::Terrain", &["in code agentengine_game::sprite::Terrain"]),
            (
                "scenes",
                &[
                    "[entities.crate]",
                    "Grid { grid: Vec<u32>, step: Value, ",
                    "Ring { ring: u32, radius: f32, center: Option<Vec<f32>>, face: Option<Face> }",
                    "Face { In, Out }",
                    "Line { line: u32, ",
                    "Scatter { scatter: u32, ",
                    "Letter { letter: String, ",
                    "    radius: f32, // at least 0",
                    "ambient2, ",
                ],
            ),
            (
                "lookdev",
                &[
                    "stills = [",
                    "in code agentengine_game::critic::Limits",
                    "pub key_to_fill: Option<[f64; 2]>",
                    "dark-grey, ",
                ],
            ),
            (
                "land::grid::Cells",
                &["in code agentengine_game::land::grid::Cells", "pub fn clear_box(&mut self, at: Cell"],
            ),
            ("fill_ball", &["// In agentengine_game::land::grid::Cells", "radius: f32, kind: &str"]),
            ("model", &["// In agentengine_game::Mesh", "        part: String,", "    },"]),
            ("", &["`playtest`", "sprite_animation"]),
            // Its functions are in a file without a type of its own.
            ("Ui", &["pub fn panel"]),
        ] {
            let text = tell(about);
            for part in parts {
                assert!(text.contains(part), "`{part}` is not in\n{text}");
            }
        }
        // Each page is there, and all topics have their text.
        for (name, file) in PAGES {
            assert!(engine.join(file).is_file(), "{name}");
        }
        TOPICS.iter().for_each(|(name, ..)| assert!(tell(name).lines().count() > 9, "{name}"));
        // A topic of a running game has its text here too, or is one that only the program knows.
        let game = fs::read_to_string(engine.join("crates/game/src/describe.rs")).unwrap();
        let arms = game.split_once("match about {").and_then(|(_, rest)| rest.split_once("_ => {}")).unwrap().0;
        let topics: Vec<&str> =
            arms.lines().filter_map(|line| line.strip_prefix("        \"")?.split('"').next()).collect();
        assert!(topics.contains(&"lookdev"), "{topics:?}");
        assert!(names::assets(engine, None).is_some_and(|text| text.contains("none yet")));
        for topic in topics.into_iter().filter(|name| *name != "assets" && !RUNNING.contains(name)) {
            let known = PAGES.iter().map(|(name, _)| name).chain(TOPICS.iter().map(|(name, ..)| name));
            assert!(known.into_iter().any(|name| *name == topic), "{topic}");
        }
        assert!(!tell("sprite::Terrain").contains("land::Terrain"));
        assert_eq!(answer(engine, &files, "ambiant2"), None);
        assert!(unknown(engine, &files, "ambiant2").to_string().contains("did you mean `ambient2`"));
        assert!(unknown(engine, &files, "models/knight.glb").to_string().contains("agentengine run"));
        assert!(unknown(engine, &files, "enemy_flat").to_string().contains("agentengine add system/enemy-flat"));
    }

    #[test]
    fn the_files_of_a_game_are_told_without_it() {
        let file = |name: &str, text: &str| File {
            path: format!("crate::kit::{name}"),
            shown: format!("src/kit/{name}.rs"),
            text: text.into(),
            seen: None,
        };
        let files = [
            file(
                "story",
                "const ABOUT: &str = \"Lines such as `ann: Hello`.\";\npub struct Talk {\n    lines: u32,\n}\n\
                 types.texts::<Talk>(\"dialogues\", \"txt\", ABOUT, Talk::read); step.kept::<u32>(\"camp\");",
            ),
            file(
                "quest",
                "/// One quest.\n#[derive(Reflect)]\npub struct Quest {\n    /// What the log shows.\n    pub title: \
                 String,\n}\ntypes.files::<Quest>(\"quests\");\ntypes.texts::<Talk>(\"poems\", \"txt\", ABOUT, \
                 Talk::read);",
            ),
        ];
        let root = Path::new("/nowhere");
        let talks = own_files(&files, root, "dialogues").unwrap();
        assert!(talks.contains("assets/dialogues/*.txt") && talks.contains("Lines such as `ann: Hello`"), "{talks}");
        let quests = own_files(&files, root, "quests").unwrap();
        assert!(quests.contains("assets/quests/*.toml") && quests.contains("title: String"), "{quests}");
        assert_eq!((own_files(&files, root, "camp"), own_files(&files, root, "cakes")), (None, None));
    }

    #[test]
    fn a_link_leads_on_from_everywhere() {
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let follow = |line: &str| follow(engine, Path::new("crates/game"), line);
        assert_eq!(
            follow("See [water](../../docs/recipes/own-surface.md), or [bots](../../docs/Playtest.md#skills)."),
            "See water (`agentengine recipes own-surface`), or bots (`agentengine describe playtest`)."
        );
        assert_eq!(
            follow("[it](../render/README.md#tone)"),
            "it (`agentengine ask --page crates/render/README.md#tone`)"
        );
        for line in ["[a](https://example.com/b.md)", "[gone](../no/such.md)", "no link", "`x](`"] {
            assert_eq!(follow(line), line);
        }
        // Each link of the pages that lead somewhere is found.
        for (name, page) in PAGES {
            let text = fs::read_to_string(engine.join(page)).unwrap();
            let lines = linked(engine, name, text.lines().map(str::to_owned).collect());
            assert!(!lines.iter().any(|line| line.contains(".md)") && line.contains("](.")), "{name}");
        }
    }

    #[test]
    fn a_component_is_called_as_the_derive_calls_it() {
        let derived = "#[derive(Clone, Reflect, Component)]";
        for (name, attributes, wanted) in [
            ("EnemyFlat", derived, Some("enemy_flat")),
            ("Transform2", derived, Some("transform2")),
            ("HTTPServer", derived, Some("http_server")),
            ("Enemy", "#[derive(Clone, Component)]\n#[component(name = \"foe\")]", Some("foe")),
            ("Enemy", "#[derive(Clone, Reflect)]", None),
        ] {
            assert_eq!(component(name, attributes).as_deref(), wanted);
        }
    }
}
