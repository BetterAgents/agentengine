//! Optional file layers for a game. Discovery only reads declarations. A layer needs both
//! `settings.mods.files` and an explicit choice in the player's [Selection].
//!
//! Enable the crate feature `mods` and set `settings.mods.files = true` in the game. Set
//! `settings.mods.version = env!("CARGO_PKG_VERSION")` there to support `needs`. Install a
//! `mods/lights.mod` below the game or the player folder. An author can instead use a folder
//! `mods/lights` containing this `mod.toml` and files such as `scenes/main.add.toml`.
//!
//! ```toml
//! name = "lights"
//! version = "1.0.0"
//! game = "sample"
//! needs = "1.4"
//! after = []
//! ```
//!
//! Files have the paths they would have under the game's `assets`. You may put all of them
//! under `assets/` inside the mod instead. A file replaces the one below it. An `.add.toml`
//! changes just the named fields, for instance `entities.lamp.light.energy = 2.0`. A scene
//! can use `remove = ["spare"]`. An addition needs an existing document. Later layers win,
//! with a warning if two mods write the same field. List required earlier mods in `after`.
//!
//! ```no_run
//! # use agentengine_game::mods::{Choice, Selection};
//! # fn enable(player: &std::path::Path) -> agentengine_core::Result<()> {
//! let selection = Selection { active: vec![Choice::files("lights")] };
//! selection.save(player, "sample")?;
//! # Ok(()) }
//! ```
//! Pass the folder containing the player's profile to [Selection::save]. Choices apply
//! on the next start. Use [Play::with_mods] for an isolated run. In a development build
//! use `pack` with an output path outside discovery. The player build reads only packs.
//! The session and its copies select the same snapshot of registered tables for game
//! callbacks. Parsing and defaults must use only the file being parsed. Cross-table
//! rules belong in `Table::checked`, which sees the complete set. Static references
//! already returned keep their values. Identical inputs reuse those versions.
//! While file mods are active, edit their source files directly. Editor inspection shows
//! the combined values and file saves are disabled to protect the game's originals.
//! Installing files never starts code. A code request and a player's grant are distinct.
//!
//! [Play::file_mods] lists the ordered requirements of a save. An explicit player choice
//! can use [Play::load_without_missing_mods] for bytes or [crate::Step::load_without_missing_mods]
//! for a slot. Changes of version, digest and order still fail. Each omission is logged.
//! Saves record the definitions added by the accepted files. Recovery keeps runtime
//! additions and, for older saves without those definitions, keeps uncertain entities.
//!
//! Run `cargo test -p agentengine-game --features mods --lib -- library:: mods::` for the
//! authoring checks and `cargo test -p agentengine-game --no-default-features --features mods,packaged --test mods`
//! for the installed reader.
#[cfg(not(feature = "packaged"))]
mod author;
mod manifest;
mod package;
mod saves;
mod tables;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

#[cfg(not(feature = "packaged"))]
pub(crate) use author::Watch;
pub use manifest::{Choice, Code, Grants, Identity, Manifest, Selection};
#[cfg(not(feature = "packaged"))]
pub use package::pack;
pub use package::{Installed, discover};
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub(crate) use saves::start_physics_over;
#[cfg(feature = "physics")]
pub(crate) use saves::{FileModels, omit_models};
pub(crate) use saves::{omit_unknown, requirements};

use crate::library::{Library, Origin};
use crate::{Game, Mods, Play};
use agentengine_assets::{Assets, Kind, Text};
use agentengine_core::{Fault, Reload, Result};
use agentengine_scene::{Overlay, Scenes, target};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn bad(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("correct the mod or disable it in the player's selection")
}

fn named(mut fault: Fault, path: &Path) -> Fault {
    if fault.file.is_empty() {
        fault.file = path.display().to_string();
    } else {
        fault.file = format!("{} / {}", path.display(), fault.file);
    }
    if fault.fix.is_empty() {
        fault.fix = "repair the mod installation or disable it".into();
    }
    fault
}

/// A selected layer, independent of any code that may share its pack.
#[derive(Clone, Debug, PartialEq)]
pub struct Active {
    /// What the mod declares.
    pub manifest: Manifest,
    /// Defaults with the player's overrides applied.
    pub settings: Map<String, Value>,
    /// The files that were validated.
    pub identity: Identity,
}

struct Layer {
    active: Active,
    assets: Assets,
    path: PathBuf,
    #[cfg(not(feature = "packaged"))]
    bytes: usize,
    #[cfg(not(feature = "packaged"))]
    stamps: Option<author::Stamps>,
}

/// A validated, immutable set of file layers in precedence order, lowest first.
pub struct Layers {
    layers: Vec<Arc<Layer>>,
    /// Local installation identity only. Paths never enter a save or digest.
    root: PathBuf,
    /// One allowance for decoded assets, resolved tables and expanded scene values.
    remaining: usize,
    pub(crate) tables: agentengine_core::table::Scope,
    /// The relative file path, and each layer's matching replacement or addition.
    documents: BTreeMap<String, Vec<(String, String, Arc<Text>)>>,
    /// Non-scene texts resolved against the game's own files. Scenes keep their source locations separately.
    pub(crate) texts: BTreeMap<String, String>,
    pub(crate) hints: Vec<Fault>,
    /// The accepted game files, including the absence of a file in a watched folder.
    pub(crate) gameplay: std::sync::OnceLock<Gameplay>,
    /// Geometry belongs to the same accepted edit as the scenes. A map
    /// rewind mounts this revision again, including its stock dependencies.
    pub(crate) geometry: std::sync::OnceLock<Geometry>,
    /// Accepted game-defined files independent of the live worlds' shared registrations.
    pub(crate) registered: std::sync::OnceLock<Arc<agentengine_world::Types>>,
    /// Static for this accepted candidate, shared by player saves and crash reports.
    definitions: std::sync::OnceLock<Option<Value>>,
    selection: Selection,
    game: String,
    permissions: Mods,
}

pub(crate) struct Geometry {
    pub(crate) stock: Option<Assets>,
    pub(crate) digest: [u8; 32],
}

#[derive(PartialEq, Eq)]
pub(crate) struct Gameplay {
    folders: BTreeSet<(&'static str, &'static str)>,
    stock: BTreeMap<String, String>,
}

impl Layers {
    /// Snapshot the same folders the file watcher observes. The running game
    /// and replay copies must never open a rejected or newer version on demand.
    pub(crate) fn capture(&self, library: &Library, types: &agentengine_world::Types) -> Result<()> {
        let builtin = crate::files::GAMEPLAY.map(|folder| (folder, "toml"));
        let own = types.folders().map(|folder| (folder, types.ending_of_files(folder)));
        let folders = builtin.into_iter().chain(own).collect::<BTreeSet<_>>();
        let mut stock = BTreeMap::new();
        for &(folder, ending) in &folders {
            for (_, path, text) in library.stock_texts(folder, &format!(".{ending}"))? {
                if !self.texts.contains_key(&path) {
                    stock.insert(path, text);
                }
            }
        }
        let _ = self.gameplay.set(Gameplay { folders, stock });
        self.geometry.get_or_init(|| {
            let stock = library.assets().map(|assets| assets.snapshot());
            Geometry { digest: self.stock_geometry(stock.as_ref()), stock }
        });
        Ok(())
    }

    /// The ordered layer digest already covers replacements. Only include
    /// stock entries still reachable by name, even for a cell not yet loaded.
    fn stock_geometry(&self, stock: Option<&Assets>) -> [u8; 32] {
        let mut hash = blake3::Hasher::new();
        if let Some(stock) = stock {
            for (tag, kind) in [(0, Kind::Model), (1, Kind::Numbers)] {
                for path in stock.list(kind, "") {
                    // Names also accepts each path suffix with or without
                    // the last extension. A match for either full spelling
                    // covers all its suffixes, but a doubled extension can
                    // hide the path while leaving its stem reachable.
                    let covered = |name: &str| self.assets().any(|layer| !layer.named(kind, name).is_empty());
                    let stem = path.rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && !ext.contains('/'));
                    if covered(&path) && stem.is_none_or(|(name, _)| covered(name)) {
                        continue;
                    }
                    if let Some(blob) = stock.blob(&path) {
                        hash.update(&[tag]);
                        hash.update(&(path.len() as u64).to_le_bytes());
                        hash.update(path.as_bytes());
                        hash.update(blob.as_bytes());
                    }
                }
            }
        }
        *hash.finalize().as_bytes()
    }

    pub(crate) fn geometry_digest(&self) -> Option<[u8; 32]> {
        self.geometry.get().map(|geometry| geometry.digest)
    }

    /// A page-only change needs a fresh snapshot for drawing but leaves
    /// the gameplay digest unchanged.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn needs_refresh(&self, live: &Assets) -> bool {
        let Some(accepted) = self.geometry.get() else { return false };
        if let Some(old) = &accepted.stock {
            if !old.same_contents(live, &[Kind::Pieces]) {
                return true;
            }
            if old.same_contents(live, &[Kind::Model, Kind::Numbers]) {
                return false;
            }
        }
        self.stock_geometry(Some(live)) != accepted.digest
    }

    pub(crate) fn watches(&self, folder: &str, ending: &str) -> bool {
        self.gameplay.get().is_some_and(|files| {
            files.folders.iter().any(|&(root, ext)| {
                ending == ext && folder.strip_prefix(root).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        })
    }

    pub(crate) fn watched(&self, path: &str) -> bool {
        path.rsplit_once('/')
            .is_some_and(|(folder, name)| name.rsplit_once('.').is_some_and(|(_, ending)| self.watches(folder, ending)))
    }

    pub(crate) fn text(&self, path: &str) -> Option<&String> {
        self.texts.get(path).or_else(|| self.gameplay.get()?.stock.get(path))
    }

    pub(crate) fn all_texts(&self) -> impl Iterator<Item = (&String, &String)> {
        self.texts.iter().chain(self.gameplay.get().into_iter().flat_map(|files| &files.stock))
    }
}

/// A small patch can target a much larger original. Bound the copy before reading it.
fn stock_text(path: &Path, left: usize) -> Result<String> {
    let bytes = package::read_file(path, left.min(16 << 20))?;
    String::from_utf8(bytes).map_err(|_| named(bad("expected UTF-8 in the original text"), path))
}

fn copy_text(path: &str, text: &str, left: usize) -> Result<String> {
    if text.len() > left.min(16 << 20) {
        return Err(bad("the original text exceeds the remaining mod budget").at(path, 0));
    }
    Ok(text.into())
}

impl Selection {
    /// Check the game and player choices, installed names, manifest requirements, dependency
    /// order and assets. A disabled or unrelated installation is never opened.
    pub fn resolve(&self, root: &Path, player: Option<&Path>, game: &str, permissions: Mods) -> Result<Layers> {
        self.check()?;
        if !permissions.files && self.active.iter().any(|c| c.files) {
            return Err(bad("this game has not enabled mod files"));
        }
        if let Some(c) = self.active.iter().find(|c| c.code.is_some()) {
            let why =
                if permissions.code { "this loader supports files only" } else { "this game has not enabled mod code" };
            return Err(Fault::new(format!("mod `{}` requested code but {why}", c.name))
                .fix("select its files alone or disable it"));
        }
        let paths =
            if self.active.is_empty() { BTreeMap::new() } else { package::candidates(root, player, Some(self))? };
        let mut left = package::LIMIT;
        let mut layers = Vec::new();
        for choice in &self.active {
            let path = paths.get(&choice.name).ok_or_else(|| {
                let help = agentengine_core::closest(&choice.name, paths.keys().map(String::as_str));
                Fault::new(format!("enabled mod `{}` is not installed", choice.name))
                    .fix(format!("install it in mods/ or disable it. {help}"))
            })?;
            layers.push(Layer::open(choice, path, game, permissions, &mut left)?);
        }
        Layers::new(layers, self.clone(), game, permissions, left, root)
    }
}

impl Layer {
    fn open(choice: &Choice, path: &Path, game: &str, permissions: Mods, left: &mut usize) -> Result<Arc<Self>> {
        #[cfg(not(feature = "packaged"))]
        let before = *left;
        let opened = package::open(path, left).map_err(|fault| named(fault, path))?;
        let manifest = opened.manifest;
        if manifest.name != choice.name {
            return Err(named(bad(format!("expected mod `{}`, found `{}`", choice.name, manifest.name)), path));
        }
        manifest.accepts(game, permissions.version).map_err(|f| named(f, path))?;
        let settings = manifest.settings_for(choice).map_err(|f| named(f, path))?;
        let active = Active { manifest, settings, identity: opened.identity };
        Ok(Arc::new(Self {
            active,
            assets: opened.assets,
            path: path.into(),
            #[cfg(not(feature = "packaged"))]
            bytes: before - *left,
            #[cfg(not(feature = "packaged"))]
            stamps: opened.stamps,
        }))
    }
}

impl Layers {
    fn new(
        mut pending: Vec<Arc<Layer>>,
        selection: Selection,
        game: &str,
        permissions: Mods,
        remaining: usize,
        root: &Path,
    ) -> Result<Self> {
        // Removing the first ready entry preserves the player's order among ties.
        let mut layers = Vec::with_capacity(pending.len());
        let mut done = BTreeSet::new();
        for layer in &pending {
            let m = &layer.active.manifest;
            if let Some(missing) = m.after.iter().find(|name| !pending.iter().any(|l| l.active.manifest.name == **name))
            {
                let help = agentengine_core::closest(missing, pending.iter().map(|l| l.active.manifest.name.as_str()));
                return Err(Fault::new(format!("mod `{}` needs `{missing}` first", m.name))
                    .fix(format!("enable `{missing}` or disable `{}`. {help}", m.name)));
            }
        }
        while !pending.is_empty() {
            let ready = pending.iter().position(|l| l.active.manifest.after.iter().all(|name| done.contains(name)));
            let Some(index) = ready else {
                let names = pending.iter().map(|l| l.active.manifest.name.as_str()).collect::<Vec<_>>();
                return Err(bad(format!("a cycle in `after` prevents loading {}", names.join(", "))));
            };
            let layer = pending.remove(index);
            done.insert(layer.active.manifest.name.clone());
            layers.push(layer);
        }
        let mut documents = BTreeMap::<String, Vec<_>>::new();
        let mut hints = Vec::new();
        let mut owners = BTreeMap::<String, String>::new();
        for layer in &layers {
            let name = &layer.active.manifest.name;
            let mut has_files = false;
            for kind in [Kind::Model, Kind::Numbers, Kind::Sound, Kind::Texture, Kind::Text] {
                let mut paths = layer.assets.list(kind, "");
                has_files |= !paths.is_empty();
                // A layer can supply both the file and a patch of it.
                if kind == Kind::Text {
                    paths.sort_by_key(|path| target(path) != *path);
                }
                for path in paths {
                    if kind == Kind::Text {
                        let text = layer.assets.get::<Text>(&path)?;
                        documents.entry(target(&path)).or_default().push((name.clone(), path, text));
                    } else if let Some(previous) = owners.insert(path.clone(), name.clone()) {
                        hints.push(
                            Fault::new(format!("warning: `{name}` overrides `{previous}`"))
                                .at(path, 0)
                                .fix("change the mod order to choose the other file"),
                        );
                    }
                }
            }
            if !has_files && layer.active.manifest.code.is_some() {
                return Err(bad(format!("mod `{name}` has no files to enable independently of its code")));
            }
        }
        Ok(Self {
            layers,
            remaining,
            tables: Default::default(),
            documents,
            texts: BTreeMap::new(),
            hints,
            selection,
            game: game.into(),
            root: root.into(),
            permissions,
            gameplay: std::sync::OnceLock::new(),
            geometry: std::sync::OnceLock::new(),
            registered: std::sync::OnceLock::new(),
            definitions: std::sync::OnceLock::new(),
        })
    }

    /// The declarations, effective settings and file identities in the order in which they apply.
    pub fn active(&self) -> impl Iterator<Item = &Active> {
        self.layers.iter().map(|layer| &layer.active)
    }

    pub(crate) fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Whether both have the same choices and the same mods of the same installation. An edited
    /// file, setting or order in a manifest does not make another set.
    pub(crate) fn same_selection(&self, other: &Self) -> bool {
        let has = |set: &Self, layer: &Layer| {
            let name = &layer.active.manifest.name;
            set.layers.iter().any(|own| own.active.manifest.name == *name && own.path == layer.path)
        };
        std::ptr::eq(self, other)
            || (self.root == other.root
                && self.selection == other.selection
                && self.layers.len() == other.layers.len()
                && self.layers.iter().all(|layer| has(other, layer)))
    }

    /// Whether a file of this name was here when these layers were accepted.
    pub(crate) fn has_model(&self, file: &str) -> bool {
        let stock = self.geometry.get().and_then(|geometry| geometry.stock.as_ref());
        self.assets().chain(stock).any(|assets| !assets.named(Kind::Model, file).is_empty())
    }

    /// The digest of the ordered file requirements. No active layers have no digest.
    pub fn digest(&self) -> Option<[u8; 32]> {
        if self.layers.is_empty() {
            return None;
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"AMOD1-order");
        for layer in self.active() {
            // Fixed length, and already covers name and version.
            hash.update(layer.identity.digest.as_bytes());
        }
        Some(*hash.finalize().as_bytes())
    }

    /// Individual asset layers, last first. The first one with any answers decides the name.
    pub(crate) fn assets(&self) -> impl Iterator<Item = &Assets> {
        self.layers.iter().rev().map(|layer| &layer.assets)
    }

    fn document(&self, path: &str, base: Option<String>, left: &mut usize) -> Result<(Option<String>, Vec<Fault>)> {
        let mut doc = Overlay::new(path, base);
        for (name, source, text) in self.documents.get(path).into_iter().flatten() {
            doc.put_bounded(name, source, &text.0, left)?;
        }
        Ok(doc.finish())
    }

    pub(crate) fn scenes(&self, stock: &Scenes) -> Result<Scenes> {
        let entries = self.documents.iter().filter(|(path, _)| Scenes::owns(path));
        let texts = entries.flat_map(|(_, entries)| {
            entries.iter().map(|(name, path, text)| (name.as_str(), path.as_str(), text.0.as_str()))
        });
        let mut left = self.remaining;
        stock.layered_bounded(texts, &mut left)
    }

    pub(crate) fn resolve_texts(
        &mut self,
        root: &Path,
        library: &Library,
        tables: &[&'static dyn Reload],
    ) -> Result<()> {
        let origin = library.origin()?;
        let mut left = self.remaining;
        for (key, changes) in &self.documents {
            if Scenes::owns(key) || tables.iter().any(|t| tables::relative(t.path()) == key) {
                continue;
            }
            let base = if changes.first().is_some_and(|(_, path, _)| path == key) {
                None
            } else {
                match &origin {
                    Origin::Folder => {
                        let file = root.join("assets").join(key);
                        if file.try_exists()? { Some(stock_text(&file, left)?) } else { None }
                    }
                    Origin::Cooked(pack) => pack
                        .as_ref()
                        .filter(|a| a.contains(key))
                        .map(|a| a.get::<Text>(key).and_then(|text| copy_text(key, &text.0, left)))
                        .transpose()?,
                }
            };
            let (text, hints) = self.document(key, base, &mut left)?;
            self.hints.extend(hints);
            if let Some(text) = text {
                self.texts.insert(key.clone(), text);
            }
        }
        self.remaining = left;
        Ok(())
    }

    #[cfg(not(feature = "packaged"))]
    pub(crate) fn watch(&self, root: &Path) -> Watch {
        let folders = self.layers.iter().filter_map(|l| Some((&l.path, l.stamps.as_ref()?)));
        // A patch can be the only reason a game reads a particular table or text.
        let bases = self
            .documents
            .iter()
            .filter_map(|(key, files)| {
                let (_, first, _) = files.first()?;
                (key != first && !Scenes::owns(key)).then(|| root.join("assets").join(key))
            })
            .collect();
        Watch::new(folders, bases)
    }

    /// Keep both the original selection and the original packed bytes during an authoring reload.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn reread(&self) -> Result<Self> {
        let mut left = package::LIMIT;
        let mut layers = Vec::new();
        for choice in &self.selection.active {
            let layer = self
                .layers
                .iter()
                .find(|l| l.active.manifest.name == choice.name)
                .ok_or_else(|| bad("the active mod list changed"))?;
            if layer.stamps.is_some() {
                layers.push(Layer::open(choice, &layer.path, &self.game, self.permissions, &mut left)?);
            } else {
                left = left.checked_sub(layer.bytes).ok_or_else(|| bad("the mod set exceeds 512 MiB"))?;
                layers.push(layer.clone());
            }
        }
        Self::new(layers, self.selection.clone(), &self.game, self.permissions, left, &self.root)
    }
}

impl<G: Game> Play<G> {
    /// Start with isolated choices and no access to the local player's settings.
    /// In a packaged build only installed packs can be selected.
    /// [`another`](Self::another) opens a second run with the same choices.
    pub fn with_mods(root: impl AsRef<Path>, seed: u64, scene: Option<&str>, choices: &Selection) -> Result<Self> {
        crate::tuning::keep_apart();
        let session =
            crate::session::Session::<G>::selected(seed, scene, root.as_ref().to_owned(), Default::default(), choices)?;
        Ok(Self::from_session(session))
    }

    /// Name, version and digest for each file layer in the save, in precedence order.
    pub fn file_mods(&self) -> Vec<Identity> {
        self.host.session.base().library.file_mods()
    }

    /// The active declarations and their effective settings. The list is empty by default.
    pub fn active_mods(&self) -> Vec<Active> {
        self.host.session.base().layers.as_ref().map_or_else(Vec::new, |m| m.active().cloned().collect())
    }
}
