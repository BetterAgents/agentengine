//! `{"do": "list"}`: which mods there are, which of them the player has on, and what each does to the game. Nothing is
//! chosen here.
use super::manifest::Selection;
use super::{Choosing, Layers, is_surface, package, tables};
use crate::any::GameKind;
use crate::crash::guard;
use crate::library::Library;
use crate::session::Session;
use crate::{Game, Settings};
use agentengine_assets::{Assets, Kind, Text, names_of};
use agentengine_core::{Fault, Reload, Result, closest};
use agentengine_reflect::{Value, json};
use agentengine_scene::Overlay;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The files of a mod that hide others of the same name.
const FILES: [Kind; 6] = [Kind::Model, Kind::Numbers, Kind::Sound, Kind::Echo, Kind::Texture, Kind::Font];

/// `home` is the folder of the player.
pub(super) fn list<G: Game>(folder: &Path, home: Option<&Path>) -> Result<Value> {
    let _stock = agentengine_core::table::Scope::enter(None);
    let settings = Settings::of::<G>();
    let mut faults = Vec::new();
    let chosen = home.map_or_else(|| Ok(Selection::default()), |home| Selection::load(home, G::NAME));
    let chosen = chosen.map_err(|fault| faults.push(fault)).unwrap_or_default();
    let base = if chosen.active.is_empty() {
        None
    } else {
        let files = guard(|| Session::<G>::selected_files(folder, home, &chosen, &settings));
        files.and_then(|files| files).map_err(|fault| faults.push(fault)).ok()
    };
    let (base, mut notes) = base.map_or((None, Vec::new()), |(base, _, notes)| (Some(base), notes));
    let layers = base.as_ref().and_then(|base| Some((base, base.layers.as_ref()?)));
    let mut order = Vec::new();
    if let Some((base, layers)) = &layers {
        order.extend(layers.active().map(|one| one.manifest.name.clone()));
        let names_two = |fault: &Fault| {
            let text = fault.to_string();
            order.iter().filter(|name| text.contains(&format!("`{name}`"))).count() > 1
        };
        notes.extend(base.check().into_iter().filter(names_two));
        let mut known = BTreeSet::new();
        notes.retain(|note| known.insert(note.to_string()));
    }
    let mut all = Choosing::new(folder, home, GameKind::of::<G>(), settings.mods, Selection::default()).list();
    // The order in which they apply: one that another needs comes before that.
    all.sort_by_key(|one| order.iter().position(|name| one.on && *name == one.name).unwrap_or(order.len()));
    let mods = all.into_iter().map(|one| {
        let mut entry = json!({"name": one.name, "on": one.on});
        if let Some(own) = &one.manifest {
            entry["version"] = own.version.clone().into();
            entry["about"] = own.about.clone().into();
            entry["after"] = json!(own.after);
        }
        if !one.fault.is_empty() {
            entry["fault"] = one.fault.into();
            // The files of all are in, so it can only be the code.
            if one.on && layers.is_some() {
                entry["code"] = "does not run until that is repaired, and its files work without it".into();
            }
        } else if one.manifest.as_ref().is_some_and(|own| own.code.is_some()) {
            entry["code"] = match (settings.mods.code, one.allowed) {
                (false, _) => "does not run, because this game runs no code of mods",
                (_, true) if one.on => "runs, because the player has allowed it. Nobody has looked here what it does",
                _ => "waits until the player allows it in the game. Nobody has looked here what it does",
            }
            .into();
        }
        if let Some((base, layers)) = layers.filter(|_| one.on) {
            let added = layers.added(&one.name, &base.library);
            entry["files"] = told(&layers.changes(&one.name, &base.library, &settings.tables), &added);
        }
        entry
    });
    Ok(json!({
        "game": G::NAME, "mods": mods.collect::<Vec<_>>(),
        "notes": notes.iter().map(note).collect::<Vec<_>>(), "faults": faults.iter().map(note).collect::<Vec<_>>(),
    }))
}

/// Something to tell that lies in a file.
pub(super) fn note(fault: &Fault) -> Value {
    let cause = fault.cause.strip_prefix("warning: ").unwrap_or(&fault.cause);
    let place = if fault.line > 0 { format!("{}:{}", fault.file, fault.line) } else { fault.file.clone() };
    json!({"cause": cause, "fix": fault.fix, "place": place})
}

/// What a file of a mod does to the game, in the words that go behind its name.
pub(super) const REPLACES: &str = "replaces the one of the game";
pub(super) const ADDS: &str = "adds to the one of the game";
const NAMED: &str = "is new, and another file names it";
pub(super) const SAME: &str = "changes nothing, because all of it was so before";
const UNUSED: &str = "is named in no file, so maybe nobody uses it";

/// So many names of new entities are told for each file.
const NAMES: usize = 5;

/// `added` is what a file brings, for those that bring something.
pub(super) fn told(files: &[(String, &str)], added: &BTreeMap<String, String>) -> Value {
    let all = files.iter().map(|(file, how)| match added.get(file) {
        Some(new) => json!({"file": file, "how": how, "new": new}),
        None => json!({"file": file, "how": how}),
    });
    all.collect()
}

impl Layers {
    /// What the files of this mod do to the game with the mods before it.
    pub(super) fn changes(
        &self,
        name: &str,
        library: &Library,
        tables: &[&'static dyn Reload],
    ) -> Vec<(String, &'static str)> {
        let stock = library.assets();
        let mut all = Vec::new();
        for (key, texts) in &self.documents {
            let base = self.original(key, stock.as_ref(), tables);
            let merged = |count| self.merged(key, base.clone(), count);
            for (at, (_, source, _)) in texts.iter().enumerate().filter(|(_, (own, ..))| own == name) {
                let how = match base {
                    _ if merged(at) == merged(at + 1) => SAME,
                    // Only mods have it, so nobody knows whether it is used.
                    None => self.named(key),
                    _ if source != key => ADDS,
                    Some(_) => REPLACES,
                };
                all.push((source.clone(), how));
            }
        }
        let functions = library.stock_functions();
        for (at, layer) in self.layers.iter().enumerate().filter(|(_, layer)| layer.active.manifest.name == name) {
            for path in layer.assets.list(Kind::Text, "").into_iter().filter(|path| is_surface(path)) {
                let function = Assets::surface_name(&path);
                let own = layer.functions.iter().find(|own| Some(own.name()) == function);
                let how = match function.and_then(|name| functions.get(name)) {
                    Some(old) if own.is_some_and(|own| own.text() == old.text()) => SAME,
                    Some(_) => REPLACES,
                    None => self.named(&path),
                };
                all.push((path, how));
            }
            for kind in FILES {
                for file in layer.assets.list(kind, "") {
                    let mods = self.layers[..at].iter().rev().map(|layer| (&*layer.path, &layer.assets));
                    let mut below = mods.chain(stock.as_ref().map(|stock| (&*self.root, stock)));
                    let own = (&*layer.path, &layer.assets);
                    // The engine makes some sounds itself, until there is a file.
                    let is_made = || {
                        let mut made = crate::sound::SOUNDS.iter().chain(&crate::sound::LOOPS);
                        kind == Kind::Sound
                            && made.any(|(name, _)| names_of(&without_take(&file)).any(|own| own == *name))
                    };
                    let how = match below.find_map(|below| is_same(below, own, kind, &file)) {
                        Some(true) => SAME,
                        Some(false) => REPLACES,
                        None if is_made() => REPLACES,
                        None => self.named(&file),
                    };
                    all.push((file, how));
                }
            }
        }
        all
    }

    /// The entities that each `.add.toml` of a scene makes, because nothing before it has the name. That can be what the
    /// mod wants, or a name with a mistake in it.
    pub(super) fn added(&self, name: &str, library: &Library) -> BTreeMap<String, String> {
        let stock = library.assets();
        let mut all = BTreeMap::new();
        for (key, texts) in self.documents.iter().filter(|(key, _)| key.starts_with("scenes/")) {
            for (at, (_, source, text)) in texts.iter().enumerate().filter(|(_, (own, ..))| own == name) {
                let Ok(own) = text.0.parse::<toml::Table>() else { continue };
                if source == key {
                    continue;
                }
                let mut known = BTreeSet::new();
                self.entities(key, at, stock.as_ref(), &mut known, &mut BTreeSet::new());
                let new: Vec<_> = names_in(&own).filter(|name| !known.contains(*name)).collect();
                let mut told: Vec<_> = new.iter().take(NAMES).map(|name| with_near(name, &known)).collect();
                told.extend((new.len() > NAMES).then(|| format!("and {} more", new.len() - NAMES)));
                if !told.is_empty() {
                    all.insert(source.clone(), told.join(", "));
                }
            }
        }
        all
    }

    /// The names in a scene with the first `count` changes of mods in it, and in all that it includes.
    fn entities(
        &self,
        key: &str,
        count: usize,
        stock: Option<&Assets>,
        found: &mut BTreeSet<String>,
        seen: &mut BTreeSet<String>,
    ) {
        if !seen.insert(key.to_owned()) {
            return;
        }
        let base = self.original(key, stock, &[]);
        let text = match self.documents.contains_key(key) {
            true => self.merged(key, base, count).and_then(Result::ok),
            false => base.and_then(|text| text.parse().ok()),
        };
        let Some(text) = text else { return };
        found.extend(names_in(&text).cloned());
        let include = text.get("include");
        let include = include.map(|one| one.as_array().map_or(std::slice::from_ref(one), Vec::as_slice));
        for name in include.into_iter().flatten().filter_map(toml::Value::as_str) {
            let path = format!("scenes/{name}.toml");
            let Some((begin, _)) = path.split_once('*') else {
                self.entities(&path, usize::MAX, stock, found, seen);
                continue;
            };
            let all = stock.map(|stock| stock.list(Kind::Text, "")).unwrap_or_default();
            let all = all.iter().chain(self.documents.keys()).filter(|path| path.starts_with(begin));
            all.for_each(|path| self.entities(path, usize::MAX, stock, found, seen));
        }
    }

    /// The text that the game itself has there.
    fn original(&self, key: &str, stock: Option<&Assets>, tables: &[&'static dyn Reload]) -> Option<String> {
        if let Some(table) = tables.iter().find(|table| tables::relative(table.path()) == key) {
            let file = self.root.join(table.path());
            let file = (!cfg!(feature = "packaged")).then(|| std::fs::read_to_string(file).ok()).flatten();
            return file.or_else(|| table.source().map(str::to_owned));
        }
        stock.filter(|stock| stock.contains(key))?.get::<Text>(key).ok().map(|text| text.0.clone())
    }

    /// The same with the first `count` changes of mods in it. A table is the same in another order of its lines.
    fn merged(&self, key: &str, base: Option<String>, count: usize) -> Option<Result<toml::Table, String>> {
        let (mut text, mut left) = (Overlay::new(key, base), package::LIMIT);
        for (name, source, change) in self.documents.get(key)?.iter().take(count) {
            text.put_bounded(name, source, &change.0, &mut left).ok()?;
        }
        let text = text.finish(&mut left).ok()?.text?;
        Some(if key.ends_with(".toml") { text.parse().map_err(|_| text) } else { Err(text) })
    }

    /// Whether a value in another text is the name of this file, as scenes and materials name one.
    fn named(&self, file: &str) -> &'static str {
        let path = without_take(file);
        let own = self.documents.iter().flat_map(|(key, texts)| texts.iter().map(move |(_, _, text)| (key, &text.0)));
        let mut others = self.all_texts().chain(own).filter(|(other, _)| *other != file);
        let is_name = |value: &str| names_of(&path).any(|name| name == value);
        let names_it =
            |text: &str| text.parse::<toml::Table>().is_ok_and(|text| text.values().any(|one| any(one, &is_name)));
        if others.any(|(_, text)| names_it(text)) { NAMED } else { UNUSED }
    }
}

fn names_in(scene: &toml::Table) -> impl Iterator<Item = &String> {
    scene.get("entities").and_then(toml::Value::as_table).into_iter().flat_map(|all| all.keys())
}

/// `moon`, or with the one that was probably meant. Of several like `coin-6` a further one is no mistake.
fn with_near(name: &str, known: &BTreeSet<String>) -> String {
    let word = |name: &str| name.trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
    let others = known.iter().map(String::as_str).filter(|other| word(other) != word(name));
    let near = closest(name, others);
    if near.starts_with("did you mean") { format!("`{name}` ({near})") } else { format!("`{name}`") }
}

/// Whether one of the texts in it is so. A part behind `#` is no part of a name.
fn any(value: &toml::Value, is_so: &dyn Fn(&str) -> bool) -> bool {
    match value {
        toml::Value::String(text) => is_so(text.split('#').next().unwrap_or_default()),
        toml::Value::Array(all) => all.iter().any(|one| any(one, is_so)),
        toml::Value::Table(all) => all.values().any(|one| any(one, is_so)),
        _ => false,
    }
}

/// Whether the file of a mod is the same as the one that it hides, if there is one: its path is the end of the new path,
/// so that nobody can ask for it any more. Of a sound all takes go together. Each comes with the folder of its sources,
/// because a mod is cooked in another way than the game.
fn is_same(below: (&Path, &Assets), own: (&Path, &Assets), kind: Kind, file: &str) -> Option<bool> {
    let group = |path: &str| if kind == Kind::Sound { without_take(path) } else { path.to_owned() };
    let all = |(folder, assets): (&Path, &Assets), name: &str| -> Vec<_> {
        let paths = assets.list(kind, "").into_iter().filter(|path| group(path) == name);
        let source = |path: &str| {
            let files = [folder.join("assets").join(path), folder.join(path)];
            files.iter().find_map(|file| std::fs::read(file).ok())
        };
        paths.map(|path| source(&path).or_else(|| assets.blob(&path).map(String::into_bytes))).collect()
    };
    let name = group(file);
    let old = names_of(&name).map(|name| all(below, name)).find(|old| !old.is_empty())?;
    Some(old == all(own, &name))
}

/// `sounds/tap.wav` for `sounds/tap-2.wav`, and any other path as it is.
fn without_take(path: &str) -> String {
    let short = || {
        let (stem, ending) = path.rsplit_once('.')?;
        let (name, take) = stem.rsplit_once('-')?;
        take.parse::<u32>().ok().map(|_| format!("{name}.{ending}"))
    };
    short().unwrap_or_else(|| path.to_owned())
}
