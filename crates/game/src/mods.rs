//! Files that mods put over those of a game. Installing one does nothing: the game has to allow it with
//! `settings.mods.files`, and the player has to choose it in a [Selection]. `docs/Mods.md` has the guide.
//! Their code needs `settings.mods.code` and a [Consent] of its own, and runs in a sandbox.
//!
//! ```no_run
//! # use agentengine_game::mods::{Choice, Selection};
//! # fn enable(player: &std::path::Path) -> agentengine_core::Result<()> {
//! let selection = Selection { active: vec![Choice::files("lights")] };
//! selection.save(player, "sample")?;
//! # Ok(()) }
//! ```
//! A session and its copies have one accepted set of files and tables, which nothing changes. An edit of a file makes
//! another set, and only one that is right as a whole takes its place. A reference to a value of a table that somebody
//! still has keeps its value. Rules between several tables belong in `Table::checked`, which sees all of them.
mod api;
mod author;
mod bodies;
mod cells;
#[cfg(not(feature = "packaged"))]
mod check;
mod choose;
pub(crate) mod code;
#[cfg(feature = "physics")]
mod inside;
mod list;
mod log;
mod manifest;
mod package;
mod paid;
mod reads;
pub(crate) mod record;
mod rights;
mod runner;
mod saves;
mod shapes;
mod share;
mod surfaces;
mod table;
mod tables;
mod tool;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

#[cfg(not(feature = "packaged"))]
pub(crate) use author::Watch;
pub use choose::Listed;
pub(crate) use choose::{Choosing, Trial};
#[cfg(feature = "physics")]
pub(crate) use inside::{Meshes, Solid};
pub use manifest::{Choice, Code, Consent, Identity, Manifest, Selection};
pub(crate) use package::any_installed;
pub use package::pack;
#[cfg(not(feature = "packaged"))]
pub(crate) use rights::check_question;
#[cfg(any(feature = "physics", feature = "physics-flat"))]
pub(crate) use saves::start_physics_over;
pub(crate) use saves::{omit_models, omit_unknown, requirements};
#[doc(hidden)]
pub use tool::run as told;

use crate::library::{Library, Origin};
use crate::{Game, Mods, Play};
use agentengine_assets::{Assets, Kind, Text, names_of};
use agentengine_core::{Fault, Reload, Result};
use agentengine_render::Function;
use agentengine_scene::{Finished, Overlay, Scenes, target};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn bad(cause: impl Into<String>) -> Fault {
    Fault::new(cause).fix("correct the mod or disable it in the player's selection")
}

fn named(mut fault: Fault, path: &Path) -> Fault {
    if fault.file.is_empty() {
        fault.file = path.display().to_string();
    } else if Path::new(&fault.file).is_relative() && !fault.file.starts_with("mods/") {
        // The same path as in a fault about what stands in the file.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        fault.file = format!("mods/{}/{}", name.trim_end_matches(".mod"), fault.file);
    }
    if fault.fix.is_empty() {
        fault.fix = "repair the mod installation or disable it".into();
    }
    // It can repeat words of a file that a stranger wrote.
    for text in [&mut fault.file, &mut fault.cause, &mut fault.fix] {
        *text = agentengine_assets::shown(text);
    }
    fault
}

/// What the code of mods can bring into the world while a game runs, so that a picture has it ready before.
pub(crate) struct Brings {
    known: table::Known,
    does: &'static [&'static str],
}

impl Brings {
    pub fn new(kind: crate::any::GameKind, permissions: &Mods) -> Self {
        Self { known: table::Known::of(kind), does: permissions.does }
    }
    /// Whether it can have this component of the engine. One of a prefab of the game is not meant.
    pub fn has(&self, component: &str) -> bool {
        self.known.brings(self.does, component)
    }
    /// Whether it can take away something of the game.
    pub fn removes(&self) -> bool {
        self.does.iter().any(|right| right.starts_with("remove:"))
    }
    /// The prefabs that it may spawn, also those that nobody else does.
    pub fn prefabs(&self, scenes: &Scenes) -> Vec<String> {
        let may = |name: &&str| self.does.iter().any(|right| rights::covers(right, &format!("spawn:{name}")));
        scenes.prefabs().filter(may).map(str::to_owned).collect()
    }
}

/// A selected layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Active {
    /// What the mod declares.
    pub manifest: Manifest,
    /// The files that were validated.
    pub identity: Identity,
}

struct Layer {
    active: Active,
    assets: Assets,
    /// Whether it has files. One with code alone changes nothing that a playback needs.
    files: bool,
    code: Option<Result<package::Wasm>>,
    functions: Vec<Function>,
    /// What it takes of its [`package::LIMIT`].
    bytes: usize,
    path: PathBuf,
    #[cfg(not(feature = "packaged"))]
    stamps: Option<author::Stamps>,
}

/// A validated, immutable set of file layers in precedence order, lowest first.
pub(crate) struct Layers {
    layers: Vec<Arc<Layer>>,
    /// Local installation identity only. Paths never enter a save or digest.
    root: PathBuf,
    /// One allowance for the texts that the mods change together: tables, scenes and all others.
    remaining: usize,
    pub(crate) tables: agentengine_core::table::Scope,
    /// The relative file path, and each layer's matching replacement or addition.
    documents: BTreeMap<String, Vec<(String, String, Arc<Text>)>>,
    /// Non-scene texts resolved against the game's own files. Scenes keep their source locations separately.
    pub(crate) texts: BTreeMap<String, String>,
    pub(crate) hints: Vec<Fault>,
    /// The mods with a surface function that has no room in the game, and what the player can do.
    pub(crate) full: BTreeMap<String, Fault>,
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
                    if self.owner(kind, &path).is_some() {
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

    /// The mods that change this file of the game.
    pub(crate) fn setters(&self, path: &str) -> Vec<&str> {
        let all = self.documents.get(tables::relative(path)).into_iter().flatten();
        let mut names: Vec<_> = all.map(|(name, ..)| name.as_str()).collect();
        names.dedup();
        names
    }

    /// The mod whose file such a name stands for.
    pub(crate) fn owner(&self, kind: Kind, name: &str) -> Option<&str> {
        let layer = self.layers.iter().rev().find(|layer| !layer.assets.named(kind, name).is_empty())?;
        Some(&layer.active.manifest.name)
    }

    /// The file from which an asset of a mod was cooked, and `None` inside if that mod is a pack. Nothing for an asset of
    /// the game.
    pub(crate) fn source(&self, kind: Kind, path: &str) -> Option<Option<PathBuf>> {
        let layer = self.layers.iter().rev().find(|layer| !layer.assets.named(kind, path).is_empty())?;
        Some([layer.path.join(path), layer.path.join("assets").join(path)].into_iter().find(|file| file.is_file()))
    }

    /// The mod whose asset hides all others of this name, if neither it nor a later one changes the text at `path`.
    pub(crate) fn without_text(&self, kind: Kind, name: &str, path: &str) -> Option<&str> {
        let at = self.layers.iter().rposition(|layer| !layer.assets.named(kind, name).is_empty())?;
        let names: Vec<_> = self.layers[at..].iter().map(|layer| layer.active.manifest.name.as_str()).collect();
        (!self.setters(path).iter().any(|own| names.contains(own))).then(|| names[0])
    }

    /// The file of a mod that has the last word on this text, as a fault names it.
    pub(crate) fn file_of(&self, path: &str) -> Option<String> {
        let (name, source, _) = self.documents.get(tables::relative(path))?.last()?;
        Some(format!("mods/{name}/{source}"))
    }

    /// The file and the line of the last mod that writes `value` at `key` of this text.
    pub(crate) fn line_of(&self, path: &str, key: &str, value: &str) -> Option<(String, u32)> {
        self.documents.get(tables::relative(path))?.iter().rev().find_map(|(name, source, text)| {
            let line = crate::tuning::line(&text.0, key, None);
            let is_it = text.0.contains(value) && line > 0;
            is_it.then(|| (format!("mods/{name}/{source}"), line))
        })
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
    pub(crate) fn resolve(&self, root: &Path, player: Option<&Path>, game: &str, permissions: Mods) -> Result<Layers> {
        self.check()?;
        // Code can run without its files.
        let runs = |choice: &Choice| permissions.code && choice.code.is_some();
        if !permissions.files && self.active.iter().any(|choice| choice.files && !runs(choice)) {
            return Err(bad("this game has not enabled mod files"));
        }
        let (found, faults) =
            if self.active.is_empty() { Default::default() } else { package::candidates(root, player, Some(self)) };
        let mut layers = Vec::new();
        for choice in &self.active {
            let own = found.get(&choice.name.to_ascii_lowercase());
            let own = own.filter(|one| one.name == choice.name || one.usable.is_err());
            let own = own.ok_or_else(|| {
                let help = agentengine_core::closest(&choice.name, found.values().map(|one| one.name.as_str()));
                let missing = Fault::new(format!("enabled mod `{}` is not installed", choice.name))
                    .fix(format!("put its pack `{0}.mod` into `mods`, or switch it off. {help}", choice.name).trim());
                // It may lie in a directory that cannot be read.
                faults.first().cloned().unwrap_or(missing)
            })?;
            own.usable.clone().map_err(|fault| named(fault, &own.path))?;
            layers.push(Layer::open(choice, &own.path, root, game, permissions)?);
            fit(&layers)?;
        }
        Layers::new(layers, self.clone(), game, permissions, root)
    }
}

impl Layer {
    fn open(choice: &Choice, path: &Path, root: &Path, game: &str, permissions: Mods) -> Result<Arc<Self>> {
        let opened =
            package::open(path, root, choice.files && permissions.files).map_err(|fault| named(fault, path))?;
        let manifest = opened.manifest;
        if manifest.name != choice.name {
            return Err(named(bad(format!("expected mod `{}`, found `{}`", choice.name, manifest.name)), path));
        }
        manifest.accepts(game, permissions.version).map_err(|f| named(f, path))?;
        let active = Active { manifest, identity: opened.identity };
        Ok(Arc::new(Self {
            active,
            assets: opened.assets,
            files: opened.files,
            code: opened.code,
            functions: opened.functions,
            bytes: opened.bytes,
            path: path.into(),
            #[cfg(not(feature = "packaged"))]
            stamps: opened.stamps,
        }))
    }

    /// The code as it was read with the files, or of a folder as it is now.
    fn wasm(&self, again: bool) -> Result<Arc<[u8]>> {
        #[cfg(not(feature = "packaged"))]
        if let Some(code) = self.active.manifest.code.as_ref().filter(|_| again && self.stamps.is_some()) {
            return author::code(&self.path, code).map(|wasm| wasm.0);
        }
        let _ = again;
        self.code.clone().unwrap_or_else(|| Err(bad("the mod has no code"))).map(|wasm| wasm.0)
    }

    /// Whether the player has allowed this code. Whoever runs it has got these very bytes.
    fn check(&self, consent: &Consent, digest: &str) -> Result<()> {
        if consent.is_for(digest, &self.path) {
            return Ok(());
        }
        let mut fix = "allow it again where the game lists its mods".to_owned();
        if cfg!(not(feature = "packaged")) {
            fix += &format!(", or run it once with `--with-mods {}`", self.active.manifest.name);
        }
        Err(Fault::new("its code or what it asks for is new").fix(fix))
    }

    /// A pack stays as it was, and a folder until one of its files is another one.
    #[cfg(not(feature = "packaged"))]
    fn is_current(&self) -> bool {
        self.stamps.as_ref().is_none_or(|then| author::stamps(&self.path).is_ok_and(|now| now == *then))
    }
}

/// What all mods together may take, counted as the limit of each.
const TOTAL: usize = 2 << 30;

/// Asked after each mod, so that those past the limit are not even read.
fn fit(layers: &[Arc<Layer>]) -> Result<()> {
    if layers.iter().map(|layer| layer.bytes).sum::<usize>() <= TOTAL {
        return Ok(());
    }
    let mut largest: Vec<_> = layers.iter().map(|layer| (layer.bytes >> 20, &layer.active.manifest.name)).collect();
    largest.sort_unstable_by(|a, b| b.cmp(a));
    let names: Vec<_> = largest.iter().take(3).map(|(size, name)| format!("`{name}` with {size} MiB")).collect();
    Err(Fault::new("the mods that are on need more than 2 GiB together")
        .fix(format!("switch one of the largest off: {}", names.join(", "))))
}

fn is_surface(path: &str) -> bool {
    Assets::surface_name(path).is_some()
}

/// The files of one mod that hide those of another. The game may ask for a file by a part of its path, so
/// `more/models/fox.glb` also hides `models/fox.glb`.
fn overrides(layers: &[Arc<Layer>]) -> Vec<Fault> {
    let mut hints = Vec::new();
    // Of the texts only the surface functions. The others say more, line by line.
    let kinds = [Kind::Model, Kind::Numbers, Kind::Sound, Kind::Echo, Kind::Texture, Kind::Font, Kind::Text];
    for kind in kinds {
        let mut files: Vec<_> =
            layers.iter().map(|layer| (&*layer.active.manifest.name, layer.assets.list(kind, ""))).collect();
        files.iter_mut().for_each(|(_, paths)| paths.retain(|p| kind != Kind::Text || is_surface(p)));
        let mut owners = BTreeMap::<&str, (&str, &str)>::new();
        for (own, paths) in &files {
            for path in paths {
                let Some((name, (other, old))) =
                    names_of(path).find_map(|name| owners.get(name).map(|owner| (name, *owner)))
                else {
                    continue;
                };
                let what = if old == path { String::new() } else { format!(" for `{name}`, which was {old}") };
                hints.push(
                    Fault::new(format!("warning: `{own}` overrides `{other}`{what}"))
                        .at(path, 0)
                        .fix("change the mod order to choose the other file"),
                );
            }
            owners.extend(paths.iter().flat_map(|path| names_of(path).map(move |name| (name, (*own, &**path)))));
        }
    }
    hints
}

impl Layers {
    fn new(
        mut pending: Vec<Arc<Layer>>,
        selection: Selection,
        game: &str,
        permissions: Mods,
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
        for layer in &layers {
            let mut paths = layer.assets.list(Kind::Text, "");
            paths.retain(|path| !is_surface(path));
            // A layer can supply both the file and a patch of it.
            paths.sort_by_key(|path| target(path) != *path);
            for path in paths {
                let text = layer.assets.get::<Text>(&path)?;
                documents.entry(target(&path)).or_default().push((layer.active.manifest.name.clone(), path, text));
            }
        }
        #[cfg_attr(feature = "packaged", allow(unused_mut))]
        let mut hints = overrides(&layers);
        #[cfg(not(feature = "packaged"))]
        for layer in &layers {
            // Nobody misses a file of a mod that runs without its files.
            let name = &layer.active.manifest.name;
            if !permissions.files || !selection.active.iter().any(|choice| choice.files && choice.name == *name) {
                continue;
            }
            hints.extend(author::unread(&layer.path, layer.stamps.iter().flatten().map(|(path, _)| path)));
        }
        Ok(Self {
            layers,
            remaining: package::LIMIT,
            tables: Default::default(),
            documents,
            texts: BTreeMap::new(),
            hints,
            full: BTreeMap::new(),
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

    /// The declarations and file identities in the order in which they apply.
    pub(crate) fn active(&self) -> impl Iterator<Item = &Active> {
        self.layers.iter().map(|layer| &layer.active)
    }

    /// The mods with files alone, as a recording names them. A playback needs no code.
    pub(crate) fn of_files(&self) -> impl Iterator<Item = &Identity> {
        self.layers.iter().filter(|layer| layer.files).map(|layer| &layer.active.identity)
    }

    /// Those that have a yes to their code.
    fn with_code(&self) -> impl Iterator<Item = (&Layer, &Choice)> {
        let choice =
            |name: &str| self.selection.active.iter().find(|choice| choice.name == name && choice.code.is_some());
        self.layers.iter().filter_map(move |layer| Some((&**layer, choice(&layer.active.manifest.name)?)))
    }

    /// The same mods for a room, whose files of the game are those of now. Nothing of a mod is read again.
    #[cfg(feature = "p2p")]
    pub(crate) fn again(&self) -> Result<Self> {
        Self::new(self.layers.clone(), self.selection.clone(), &self.game, self.permissions, &self.root)
    }

    /// Each mod with whether it has files, and code with a yes of the player.
    #[cfg(feature = "p2p")]
    pub(crate) fn shared(&self) -> impl Iterator<Item = (&Identity, bool, bool)> {
        self.layers.iter().map(move |layer| {
            let Active { manifest, identity } = &layer.active;
            let has_yes = self.with_code().any(|(own, _)| own.active.manifest.name == manifest.name);
            (identity, layer.files, self.permissions.code && manifest.code.is_some() && has_yes)
        })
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
    pub(crate) fn digest(&self) -> Option<[u8; 32]> {
        self.of_files().next()?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"AMOD1-order");
        for identity in self.of_files() {
            // Fixed length, and already covers name and version.
            hash.update(identity.digest.as_bytes());
        }
        Some(*hash.finalize().as_bytes())
    }

    /// Individual asset layers, last first. The first one with any answers decides the name.
    pub(crate) fn assets(&self) -> impl Iterator<Item = &Assets> {
        self.layers.iter().rev().map(|layer| &layer.assets)
    }

    /// The surface functions of each mod by its name, lowest first.
    pub(crate) fn functions(&self) -> impl Iterator<Item = (&str, &[Function])> {
        self.layers.iter().map(|layer| (&*layer.active.manifest.name, &*layer.functions))
    }

    /// Look at their surface functions beside those of the game, before anything draws.
    fn check_functions(&mut self, library: &Library) -> Result<()> {
        if self.functions().all(|(_, own)| own.is_empty()) {
            return Ok(());
        }
        let all = library.stock_functions().with(&self.root, self.functions());
        if let Some(fault) = all.refused.into_iter().next() {
            return Err(fault);
        }
        self.hints.extend(all.full.values().cloned());
        self.full = all.full;
        Ok(())
    }

    fn document(&self, path: &str, base: Option<String>, left: &mut usize) -> Result<Finished> {
        let mut doc = Overlay::new(path, base);
        for (name, source, text) in self.documents.get(path).into_iter().flatten() {
            doc.put_bounded(name, source, &text.0, left)?;
        }
        doc.finish(left)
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
        self.check_functions(library)?;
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
            let Finished { text, hints, .. } = self.document(key, base, &mut left)?;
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
        let code = self.with_code().filter(|(layer, _)| layer.stamps.is_some());
        let code = code.filter_map(|(layer, _)| Some(layer.path.join(&layer.active.manifest.code.as_ref()?.file)));
        let code = code.collect();
        Watch::new(folders, bases, code)
    }

    /// The same mods with their files of now. Those that nobody has edited are not read again: their files have the times
    /// and lengths of before, or with `exact` the same content.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn reread(&self, exact: bool) -> Result<Self> {
        let mut layers = Vec::new();
        for choice in &self.selection.active {
            let layer = self
                .layers
                .iter()
                .find(|l| l.active.manifest.name == choice.name)
                .ok_or_else(|| bad("the active mod list changed"))?;
            let current = layer.is_current();
            if current && !(exact && layer.stamps.is_some()) {
                layers.push(layer.clone());
            } else {
                let read = Layer::open(choice, &layer.path, &self.root, &self.game, self.permissions)?;
                layers.push(if current && read.active == layer.active { layer.clone() } else { read });
            }
            fit(&layers)?;
        }
        Self::new(layers, self.selection.clone(), &self.game, self.permissions, &self.root)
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
        self.host.session.base().file_mods()
    }

    /// The active declarations. The list is empty by default.
    pub fn active_mods(&self) -> Vec<Active> {
        self.host.session.base().layers.as_ref().map_or_else(Vec::new, |m| m.active().cloned().collect())
    }
}
