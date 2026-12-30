//! `{"do": "list"}`: which mods there are, which of them the player has on, and what each does to the game. Nothing is
//! chosen here.
use super::manifest::Selection;
use super::{Choosing, Layers, is_surface, package, tables};
use crate::crash::guard;
use crate::library::Library;
use crate::session::Session;
use crate::{Game, Settings};
use agentengine_assets::{Assets, Kind, Text};
use agentengine_core::{Fault, Reload, Result};
use agentengine_reflect::{Value, json};
use agentengine_scene::Overlay;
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
        let mut known = std::collections::BTreeSet::new();
        notes.retain(|note| known.insert(note.to_string()));
    }
    let mut all = Choosing::new(folder, home, G::NAME, settings.mods, Selection::default()).list();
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
        }
        if let Some((base, layers)) = layers.filter(|_| one.on) {
            entry["files"] = told(&layers.changes(&one.name, &base.library, &settings.tables));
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
const REPLACES: &str = "replaces the one of the game";
const ADDS: &str = "adds to the one of the game";
const NAMED: &str = "is new, and another file names it";
pub(super) const SAME: &str = "changes nothing, because all of it was so before";
pub(super) const UNUSED: &str = "is named in no file, so maybe nobody uses it";

pub(super) fn told(files: &[(String, &str)]) -> Value {
    files.iter().map(|(file, how)| json!({"file": file, "how": how})).collect()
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
                    _ if source != key => ADDS,
                    Some(_) => REPLACES,
                    None => self.named(key),
                };
                all.push((source.clone(), how));
            }
        }
        let functions = library.stock_functions();
        for layer in self.layers.iter().filter(|layer| layer.active.manifest.name == name) {
            for path in layer.assets.list(Kind::Text, "").into_iter().filter(|path| is_surface(path)) {
                let is_stock = Assets::surface_name(&path).is_some_and(|name| functions.get(name).is_some());
                all.push((path.clone(), if is_stock { REPLACES } else { self.named(&path) }));
            }
            for kind in FILES {
                for file in layer.assets.list(kind, "") {
                    let is_stock = stock.as_ref().is_some_and(|stock| !stock.named(kind, &file).is_empty());
                    // The engine makes some sounds itself, until there is a file.
                    let is_made = || {
                        let made = crate::sound::SOUNDS.iter().chain(&crate::sound::LOOPS);
                        kind == Kind::Sound && made.into_iter().any(|(name, _)| *name == stem(&file))
                    };
                    let how = if is_stock || is_made() { REPLACES } else { self.named(&file) };
                    all.push((file, how));
                }
            }
        }
        all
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

    fn named(&self, file: &str) -> &'static str {
        let name = stem(file);
        let own = self.documents.iter().flat_map(|(key, texts)| texts.iter().map(move |(_, _, text)| (key, &text.0)));
        let mut others = self.all_texts().chain(own).filter(|(path, _)| *path != file);
        if others.any(|(_, text)| text.contains(name)) { NAMED } else { UNUSED }
    }
}

/// A file goes by its name without folder, ending and the number of a variant.
fn stem(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    let name = name.split_once('.').map_or(name, |(name, _)| name);
    name.rsplit_once('-').filter(|(_, take)| take.parse::<u32>().is_ok()).map_or(name, |(name, _)| name)
}
