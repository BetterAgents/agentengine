#![doc = include_str!("../README.md")]
mod add;
mod build;
mod file;
mod layers;
mod links;
mod look;
pub mod map;
mod place;
mod put;
mod reload;
mod schema;
pub mod sequence;
mod spawn;
mod text;
mod write;

pub use add::{Finished, Overlay, target};
pub use agentengine_reflect::Change;
pub use links::for_each_entity;
pub use look::{Source, summary};
pub use map::{Anchor, Cell, Map, Owners, Stays};
pub use put::{Home, Put, Reach};
pub use reload::Edits;
pub use schema::{describe, schema};
pub use spawn::{Changes, Loaded, Origin, adopt, loaded, unload, unload_one};
pub use text::{line_of_text, notes_of_text, put_text, read_text};
pub use write::Written;

use agentengine_core::{Fault, Result};
use agentengine_reflect::closest;
use agentengine_sim::StateHash;
use agentengine_world::{AnyComponent, Later, Registration, Transform, Transform2, Types};
use build::{Builder, PREFAB_WORDS, Template, WORDS};
use file::{File, Kind, VALUES, short};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// How the cause of a warning begins.
pub(crate) const WARNING: &str = "warning: ";

/// Whether a scene loads in spite of this.
pub fn is_warning(fault: &Fault) -> bool {
    fault.cause.starts_with(WARNING)
}

/// The components that scenes need: `transform`, `transform2` and `origin`.
pub fn types(types: &mut Types) {
    types.add::<Transform>().add::<Transform2>().add::<Origin>();
}

/// All scenes and prefabs of a game. It does not change: [`reload`](Self::reload) puts a new one
/// in its place.
pub struct Scenes {
    sources: Option<Arc<add::Sources>>,
    /// Only while applying a layered change. The previous definitions still identify
    /// live instances. The candidate can also clear all layers.
    next_sources: Option<Option<Arc<add::Sources>>>,
    folder: Option<PathBuf>,
    /// By path below the folder, with `/` on every computer.
    files: BTreeMap<String, Arc<File>>,
    /// In these scenes an entity name can refer to another cell of a map.
    mapped: Arc<BTreeSet<String>>,
    /// The names in all templates. Shared with the scenes after a reload, so that both can be compared.
    later: Arc<Later>,
    /// What was needed so far. It only saves time.
    built: Mutex<Cache>,
}

/// A clone inherits the charges for the templates it keeps. Later builds
/// in either copy spend only that copy's remaining allowance.
#[derive(Clone, Default)]
struct Cache {
    ready: BTreeMap<String, Ready>,
    copies: Option<Box<add::Copies>>,
    types: Option<Arc<Types>>,
    /// These are known to be the same as `types`.
    seen: Vec<Registration>,
    /// The game without its layers.
    stock: Option<Arc<Scenes>>,
    /// The names in a file that only layers have.
    added: BTreeMap<String, Arc<BTreeSet<String>>>,
}

#[derive(Clone)]
struct Ready {
    template: Arc<Template>,
    /// Nothing is wrong with it, nor with what it uses.
    clean: bool,
    /// It has its warnings.
    advised: bool,
}

impl Clone for Scenes {
    fn clone(&self) -> Self {
        self.with_cache(self.cache().clone())
    }
}

impl Scenes {
    fn with_cache(&self, cache: Cache) -> Self {
        Self {
            folder: self.folder.clone(),
            sources: self.sources.clone(),
            next_sources: self.next_sources.clone(),
            files: self.files.clone(),
            mapped: self.mapped.clone(),
            later: self.later.clone(),
            built: Mutex::new(cache),
        }
    }

    /// Read `scenes/*.toml`, `maps/*.toml`, `prefabs/*.toml` and `values.toml` below a folder, with the folders
    /// inside of them. A mistake in a file is no fault here: see [`check`](Self::check).
    pub fn open(folder: impl AsRef<Path>) -> Result<Self> {
        let folder = folder.as_ref();
        let texts = read_folder(folder)?;
        let mut scenes = Self::with_files(BTreeMap::new());
        scenes = scenes.with(texts.into_iter().map(|(path, text)| (path, Some(text))));
        scenes.folder = Some(folder.to_owned());
        Ok(scenes)
    }

    /// From paths such as `scenes/level.toml` and what is in them, for packed games and tests.
    /// Only scenes, maps, prefabs and shared values are read.
    pub fn from_texts<P: Into<String>, T: Into<String>>(texts: impl IntoIterator<Item = (P, T)>) -> Self {
        let texts = texts.into_iter().map(|(path, text)| (path.into(), Some(Ok(text.into()))));
        Self::with_files(BTreeMap::new()).with(texts)
    }

    fn with_files(files: BTreeMap<String, Arc<File>>) -> Self {
        Self {
            sources: None,
            next_sources: None,
            folder: None,
            files,
            mapped: Arc::default(),
            later: Arc::default(),
            built: Mutex::default(),
        }
    }

    /// The same with other contents of some files. `None` deletes one.
    fn with(&self, texts: impl IntoIterator<Item = (String, Option<Text>)>) -> Self {
        let mut texts: BTreeMap<String, Option<Text>> =
            texts.into_iter().filter(|(path, _)| Kind::of(path).is_some()).collect();
        // Everything can use the shared values.
        if texts.contains_key(VALUES) {
            for (path, file) in self.files.iter().filter(|(_, file)| !file.is_broken) {
                texts.entry(path.clone()).or_insert_with(|| Some(Ok(file.text.clone())));
            }
        }
        let mut files = self.files.clone();
        let changed: BTreeSet<String> = texts.keys().cloned().collect();
        let values = texts.remove_entry(VALUES);
        for (path, text) in values.into_iter().chain(texts) {
            let Some(kind) = Kind::of(&path) else { continue };
            let shared = files.get(VALUES).filter(|_| kind != Kind::Values).cloned();
            let file = match text {
                Some(Ok(text)) => File::parse(&path, kind, &text, shared.as_deref()),
                Some(Err(cause)) => File::unreadable(&path, kind, cause),
                None => {
                    files.remove(&path);
                    continue;
                }
            };
            files.insert(path, Arc::new(file));
        }
        // Templates are charged to the selection that built them. A new
        // allowance must start with its own cache even for unchanged files.
        let mut built = if self.next_sources.is_some() { Cache::default() } else { self.cache().clone() };
        // Those that say `include = ["props/*"]` can mean one that has come. What goes is in their `uses`.
        let has_new = changed.iter().any(|path| {
            Kind::of(path) == Some(Kind::Scene) && files.contains_key(path) && !self.files.contains_key(path)
        });
        // A file that is new can be what another one has missed.
        built.ready.retain(|path, ready| {
            let is_same = ready.template.faults.is_empty() && ready.template.uses.is_disjoint(&changed);
            is_same && !(has_new && Kind::of(path) == Some(Kind::Scene))
        });
        let mut new = Self {
            folder: self.folder.clone(),
            sources: self.next_sources.as_ref().unwrap_or(&self.sources).clone(),
            next_sources: None,
            files,
            mapped: Arc::default(),
            later: self.later.clone(),
            built: Mutex::default(),
        };
        let mapped = new.map_members();
        for path in self.mapped.symmetric_difference(&mapped) {
            built.ready.remove(path);
        }
        new.mapped = Arc::new(mapped);
        built.seen.clear();
        built.added.clear();
        new.built = Mutex::new(built);
        new
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.built.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A different registration can change the components or generate whole
    /// subtrees. Forget the templates, but keep the allowance already spent.
    fn cache_for(&self, types: &Types) -> std::sync::MutexGuard<'_, Cache> {
        let mut cache = self.cache();
        if self.sources.is_some() && !cache.seen.contains(types.registration()) {
            add::step(1);
            let own = self.with_map_types(types);
            if let Some(known) = cache.types.clone()
                && (own.covers(&known) || known.covers(&own))
            {
                // One more type changes nothing in what has no mistake, as without layers.
                if !known.covers(&own) {
                    cache.seen.clear();
                    cache.types = Some(Arc::new(own.into_owned()));
                }
            } else {
                cache.ready.clear();
                cache.added.clear();
                cache.stock = None;
                cache.seen.clear();
                cache.types = Some(Arc::new(own.into_owned()));
            }
            // Worlds that add a type of their own must not make this grow.
            cache.seen.truncate(7);
            cache.seen.insert(0, types.registration().clone());
        }
        cache
    }

    /// The names of all scenes, such as `level` or `cave/entry`.
    pub fn scenes(&self) -> impl Iterator<Item = &str> {
        self.names_of(Kind::Scene)
    }
    pub fn prefabs(&self) -> impl Iterator<Item = &str> {
        self.names_of(Kind::Prefab)
    }
    /// The prefabs that say `spawned = true`, themselves or by what they extend: the program brings them.
    pub fn spawned(&self) -> impl Iterator<Item = &str> {
        let all = self.files.values().filter(|file| file.kind == Kind::Prefab && self.is_spawned(file));
        all.map(|file| short(&file.path))
    }
    /// The names below `maps/`, without `.toml`.
    pub fn maps(&self) -> impl Iterator<Item = &str> {
        self.names_of(Kind::Map)
    }
    /// The names of the scenes that others include.
    pub fn included(&self) -> std::collections::BTreeSet<&str> {
        let scenes = self.files.values().filter(|file| file.kind == Kind::Scene);
        let all = scenes.flat_map(|file| layers::scene_files(self, &file.path).into_iter().map(move |own| (file, own)));
        all.filter(|(file, own)| file.path != own.path).map(|(_, own)| short(&own.path)).collect()
    }
    fn names_of(&self, kind: Kind) -> impl Iterator<Item = &str> {
        self.files.values().filter(move |file| file.kind == kind).map(|file| short(&file.path))
    }
    /// The text of a file, by a path such as `scenes/level.toml`.
    pub fn text(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(|file| file.text.as_str())
    }

    /// Visit the components of a scene or prefab after includes, parts and overrides, without
    /// making a world. Entity references still stand for names, including links to other cells.
    /// Give the full path below the assets folder, such as `scenes/hill.toml` or `prefabs/tree.toml`.
    pub fn visit_components(&self, types: &Types, path: &str, visit: impl FnMut(&AnyComponent)) -> Result<()> {
        if !matches!(Kind::of(path), Some(Kind::Scene | Kind::Prefab)) {
            return Err(Fault::new(format!("`{path}` is no scene or prefab"))
                .fix("give a path such as scenes/hill.toml or prefabs/tree.toml"));
        }
        let template = self.template(types, path)?;
        template.pieces.iter().flat_map(|piece| &piece.components).for_each(visit);
        Ok(())
    }

    /// A number for what all files say. A recording can keep it, because it can only be played
    /// with files that mean the same. Comments and spacing do not count.
    pub fn hash(&self) -> u64 {
        let mut hash = StateHash::new();
        for (path, file) in self.files.iter().filter(|(path, _)| *path != VALUES) {
            hash.bytes(path.as_bytes());
            self.hash_file(file, &mut hash);
        }
        hash.finish()
    }

    /// Everything that is wrong, in all files, sorted by file and line. It needs no world, so it
    /// is what to run after every edit. [`is_warning`] tells what is only advice.
    pub fn check(&self, types: &Types) -> Vec<Fault> {
        let extended = self.with_map_types(types);
        let types = extended.as_ref();
        let mut faults = self.check_files(types, true);
        if let Some(sources) = &self.sources {
            faults.extend(sources.warnings.iter().cloned());
        }
        faults.extend(self.check_maps(types));
        faults.sort_by(|a, b| (&a.file, a.line, &a.cause).cmp(&(&b.file, b.line, &b.cause)));
        faults.dedup_by(|a, b| (&a.file, a.line, &a.cause) == (&b.file, b.line, &b.cause));
        faults
    }

    /// A reload keeps the types and needs only errors. The cache already excludes changed inputs.
    fn check_files(&self, types: &Types, advise: bool) -> Vec<Fault> {
        let mut faults = Vec::new();
        for word in WORDS.iter().chain(&PREFAB_WORDS).filter(|word| types.contains(word)) {
            let cause = format!("the component `{word}` has the name of a word in scene files");
            faults.push(Fault::new(cause).fix("give it another one with `#[component(name = \"...\")]`"));
        }
        // Those with faults are made again: the types can be others now.
        self.cache_for(types).ready.retain(|_, ready| ready.template.faults.is_empty());
        let mut templates = Vec::new();
        for file in self.files.values() {
            faults.extend(self.mistakes(file));
            // A circle is only noticed in the first round through it.
            faults.extend(
                self.cache_for(types).ready.get(&file.path).into_iter().flat_map(|ready| ready.template.faults.clone()),
            );
            if !file.is_broken && matches!(file.kind, Kind::Scene | Kind::Prefab) {
                if !advise && let Some(template) = self.template_in(types, &file.path, &[]) {
                    templates.push(template);
                    continue;
                }
                templates.push(self.build(types, file, &[], true));
            }
        }
        // What a prefab names can be in the scene that uses it.
        let everywhere: BTreeSet<&str> =
            templates.iter().filter(|t| t.file.starts_with("scenes/")).flat_map(|t| t.names()).collect();
        for template in &templates {
            faults.extend(template.faults.iter().chain(&template.warnings).cloned());
            if let Some(file) = self.files.get(&template.file).filter(|file| file.kind == Kind::Prefab) {
                faults.extend(self.lost_names(types, file, template, &everywhere));
            }
        }
        if advise {
            faults.extend(self.unused(&templates));
        }
        faults
    }

    /// References of a prefab that no scene can satisfy.
    fn lost_names(&self, types: &Types, file: &File, template: &Template, known: &BTreeSet<&str>) -> Vec<Fault> {
        let mut builder = Builder::new(self, types, &file.path, &[], false);
        if self.sources.is_some() {
            builder.limit(None);
        }
        for piece in &template.pieces {
            for link in &piece.links {
                for (_, target) in &link.targets {
                    let links::Target::Outside(name) = target else { continue };
                    if !known.contains(name.as_str()) && !template.needs.contains(name) {
                        let path = build::join_path(&[link.component, &link.path.join("/")]);
                        builder.unknown_entity(file, &piece.name, &path, name);
                    }
                }
            }
        }
        builder.out.faults
    }

    /// Whether a prefab, or one that it extends, says that the program uses it.
    fn is_spawned(&self, file: &File) -> bool {
        let mut file = Some(file);
        // As many as there are, because they can extend each other by mistake.
        for _ in 0..self.files.len() {
            let Some(own) = file else { return false };
            if let Some(spawned) = own.root.get("spawned") {
                return spawned.value() == true;
            }
            let base = own.root.get("extends").and_then(|node| node.text());
            file = base.and_then(|name| self.files.get(&format!("prefabs/{name}.toml"))).map(Arc::as_ref);
        }
        false
    }

    /// Prefabs and shared values that nothing uses.
    fn unused(&self, templates: &[Arc<Template>]) -> Vec<Fault> {
        let mut faults = Vec::new();
        // Nobody knows what a file with a mistake uses.
        if self.files.values().any(|file| file.is_broken) {
            return faults;
        }
        // Neither is it a mistake of the game if a layer has no use for one of its files.
        let files = || self.files.values().chain(self.game_files());
        let mut used: BTreeSet<&str> = files().flat_map(|file| file.prefabs()).collect();
        // Those that a component has asked for stand in no file.
        for template in templates {
            used.extend(template.uses.iter().filter(|path| **path != template.file).map(|path| short(path)));
        }
        for file in self.files.values().filter(|file| file.kind == Kind::Prefab) {
            if !self.is_spawned(file) && !used.contains(short(&file.path)) {
                let cause = format!("{WARNING}no scene or prefab uses this one");
                faults.push(self.fault(
                    file,
                    0,
                    cause,
                    "delete it, or write `spawned = true` if the program spawns it",
                ));
            }
        }
        if let Some(values) = self.files.get(VALUES) {
            for (name, node) in values.root.table().into_iter().flatten() {
                if !files().any(|file| file.used.contains(name)) {
                    if self.sources.is_some() && faults.len() >= build::FAULTS {
                        break;
                    }
                    let cause = format!("{WARNING}the value `{name}` is not used");
                    faults.push(self.fault(values, node.key, cause, format!("write `\"${name}\"`, or delete it")));
                }
            }
        }
        faults
    }

    /// Make the template of a file and keep it.
    fn build(&self, types: &Types, file: &Arc<File>, stack: &[String], advise: bool) -> Arc<Template> {
        let own = self.own_template(types, &file.path, advise);
        let template = match &own {
            // Most files of a game have nothing to do with its layers.
            Some(own) if self.is_unchanged(own) => own.clone(),
            _ => {
                let types = self.with_map_types(types);
                let mut builder = Builder::new(self, &types, &file.path, stack, advise);
                if self.stock(&types).is_some() {
                    builder.limit(own);
                }
                Arc::new(if file.kind == Kind::Scene { builder.scene(file) } else { builder.prefab(file) })
            }
        };
        if stack.is_empty() || template.depth <= 64 {
            let ready = Ready { template: template.clone(), clean: false, advised: advise };
            self.cache_for(types).ready.insert(file.path.clone(), ready);
        }
        template
    }

    /// What the game itself has in this file, if there are layers.
    fn own_template(&self, types: &Types, path: &str, advise: bool) -> Option<Arc<Template>> {
        let stock = self.stock(types)?;
        if advise && !stock.cache_for(types).ready.get(path).is_some_and(|ready| ready.advised) {
            return Some(stock.build(types, stock.files.get(path).filter(|file| !file.is_broken)?, &[], true));
        }
        stock.template_in(types, path, &[])
    }

    /// The template of a file, which is made on the first use. `None` for a file with mistakes in
    /// its TOML, or none at all.
    fn template_in(&self, types: &Types, path: &str, stack: &[String]) -> Option<Arc<Template>> {
        let known = self.cache_for(types).ready.get(path).map(|ready| ready.template.clone());
        if let Some(known) = known.filter(|t| t.faults.is_empty() || t.types == types.names().count()) {
            return Some(known);
        }
        let file = self.files.get(path).filter(|file| !file.is_broken)?;
        Some(self.build(types, file, stack, false))
    }

    /// The template of a file without any mistake, also in what it uses.
    fn template(&self, types: &Types, path: &str) -> Result<Arc<Template>> {
        if let Some(ready) = self.cache_for(types).ready.get(path).filter(|ready| ready.clean) {
            return Ok(ready.template.clone());
        }
        let Some(file) = self.files.get(path) else {
            let kind = if path.starts_with("scenes/") { Kind::Scene } else { Kind::Prefab };
            let what = if kind == Kind::Scene { "scene" } else { "prefab" };
            let name = short(path);
            let fix = match closest(name, self.names_of(kind)) {
                advice if advice.is_empty() => format!("write {path}"),
                advice => advice,
            };
            return Err(Fault::new(format!("there is no {what} `{name}`")).fix(fix));
        };
        let mut faults = self.mistakes(file);
        let template = self.template_in(types, path, &[]);
        for used in template.iter().flat_map(|template| &template.uses) {
            if used != path {
                faults.extend(self.files.get(used).into_iter().flat_map(|file| self.mistakes(file)));
            }
            faults.extend(self.template_in(types, used, &[]).into_iter().flat_map(|t| t.faults.clone()));
        }
        match template {
            Some(template) if faults.is_empty() => {
                if let Some(ready) = self.cache_for(types).ready.get_mut(path) {
                    ready.clean = true;
                }
                Ok(template)
            }
            _ => Err(one(faults)),
        }
    }

    /// Whether a changed file belongs to these.
    pub fn owns(path: &str) -> bool {
        Kind::of(path).is_some()
    }

    /// What has changed in the folder since it was read, for [`reload`](Self::reload).
    pub fn edits(&self) -> Result<Edits> {
        let Some(folder) = &self.folder else { return Ok(Edits::default()) };
        let mut edits = Edits::default();
        let texts = read_folder(folder)?;
        for path in self.files.keys().filter(|path| !texts.iter().any(|(known, _)| known == *path)) {
            edits.0.insert(path.clone(), None);
        }
        for (path, text) in texts {
            let same = match (&text, self.files.get(&path)) {
                (Ok(text), Some(file)) => file.text == *text && !(file.is_broken && text.is_empty()),
                _ => false,
            };
            if !same {
                edits.0.insert(path, Some(text));
            }
        }
        Ok(edits)
    }
}

/// The contents of a file, or why it could not be read.
type Text = std::result::Result<String, String>;

fn read_folder(folder: &Path) -> Result<Vec<(String, Text)>> {
    let place = folder.display().to_string();
    if !folder.is_dir() {
        return Err(
            Fault::new(format!("there is no folder {place}")).fix("create it with `scenes` and `prefabs` inside")
        );
    }
    let mut found = Vec::new();
    let mut read = |path: String, file: &Path| {
        let bytes = agentengine_core::fault::retry_io(|| std::fs::read(file));
        let text = bytes.map_err(|e| e.to_string()).and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()));
        found.push((path, text));
    };
    let values = folder.join(VALUES);
    if values.is_file() {
        read(VALUES.into(), &values);
    }
    let mut folders = vec!["prefabs".to_owned(), "scenes".to_owned(), "maps".to_owned()];
    while let Some(inner) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder.join(&inner)) else { continue };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else { continue };
            let path = format!("{inner}/{name}");
            // A link to a folder could lead back to it.
            if entry.file_type()?.is_dir() {
                folders.push(path);
            } else if Kind::of(&path).is_some() && entry.path().is_file() {
                read(path, &entry.path());
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// All faults as one, for a function that can only give one.
pub(crate) fn one(mut faults: Vec<Fault>) -> Fault {
    let mut seen = BTreeSet::new();
    faults.retain(|fault| seen.insert(fault.to_string()));
    let mut lines = faults.iter().map(Fault::to_string);
    let Some(first) = faults.first().filter(|_| faults.len() > 1) else {
        return faults.pop().unwrap_or_else(|| Fault::new("a file has mistakes"));
    };
    lines.next();
    // The advice for the first would stand behind all of them.
    let mut cause = first.cause.clone();
    if !first.fix.is_empty() {
        cause += &format!(" (fix: {})", first.fix);
    }
    for line in lines.by_ref().take(19) {
        cause += &format!("\n{line}");
    }
    match lines.count() {
        0 => {}
        more => cause += &format!("\nand {more} more: see `check`"),
    }
    Fault::new(cause).at(&first.file, first.line)
}

#[test]
fn visit_components_sees_the_finished_parts_without_their_outside_parent() -> Result<()> {
    let scenes = Scenes::from_texts([
        ("prefabs/pair.toml", "[parts.a]\nat = [1, 0, 0]\n[parts.b]\nat = [2, 0, 0]"),
        ("scenes/base.toml", "[entities.p]\nprefab = 'pair'"),
        (
            "scenes/one.toml",
            "include = ['base']\nneeds = ['other']\n[entities.p]\nparent = 'other'\nremove = ['parts.a']\nparts.b.at = [3, 0, 0]",
        ),
    ]);
    let mut known = Types::new();
    types(&mut known);
    let positions = |file| {
        let mut xs = vec![];
        scenes.visit_components(&known, file, |component| {
            if let Some(at) = component.get::<Transform>() {
                xs.push(at.position.x);
            }
        })?;
        Ok::<_, Fault>(xs)
    };
    // The pair itself stands at 0, because its parts are somewhere.
    assert_eq!(positions("prefabs/pair.toml")?, [0., 1., 2.]);
    assert_eq!(positions("scenes/one.toml")?, [0., 3.]);
    assert!(positions("maps/one.toml").is_err());
    assert!(positions("scenes/none.toml").unwrap_err().fix.contains("one"));
    Ok(())
}
