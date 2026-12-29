//! What a state is made with, beside itself: the folder of the game, the components and the scene files.
use crate::any::{AnyGame, GameKind};
#[cfg(all(feature = "mods", feature = "physics"))]
use crate::bodies::removed_solid;
use crate::game::{Game, Settings};
use crate::library::{self, Library};
use agentengine_assets::{Kind, Text};
use agentengine_core::{Fault, Result};
#[cfg(feature = "mods")]
use agentengine_core::{Reload, table::Scope};
use agentengine_reflect::Reader;
use agentengine_scene::Scenes;
use agentengine_world::{Types, World};
use std::any::TypeId;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(all(feature = "mods", not(feature = "physics")))]
fn removed_solid(
    _: &[agentengine_world::AnyComponent],
    _: &[agentengine_world::AnyComponent],
) -> Option<agentengine_world::AnyComponent> {
    None
}

#[derive(Clone)]
pub(crate) struct Base {
    pub kind: GameKind,
    pub cells: crate::cell_jobs::Jobs,
    pub folder: PathBuf,
    pub types: Arc<Types>,
    pub scenes: Arc<Scenes>,
    pub library: Library,
    /// Of the settings.
    pub title: Arc<str>,
    /// There was a folder `assets` when the scenes were read.
    assets: bool,
    #[cfg(feature = "mods")]
    pub(crate) layers: Option<Arc<crate::mods::Layers>>,
    /// Tuning an isolated stock session must not publish to a sibling.
    #[cfg(feature = "mods")]
    drafts: Option<Scope>,
}

/// What bases on several threads have in common.
#[derive(Clone)]
pub(crate) struct Common {
    kind: GameKind,
    cells: crate::cell_jobs::Jobs,
    pub folder: PathBuf,
    types: Arc<Types>,
    scenes: Arc<Scenes>,
    library: library::Common,
    title: Arc<str>,
    assets: bool,
    #[cfg(feature = "mods")]
    layers: Option<Arc<crate::mods::Layers>>,
    #[cfg(feature = "mods")]
    drafts: Option<Scope>,
}

thread_local! {
    /// Of the last session on this thread, for a recording that is checked: it has nobody else to ask.
    static KNOWN: RefCell<Vec<(TypeId, Base)>> = const { RefCell::new(Vec::new()) };
    #[cfg(feature = "mods")]
    static REPLAY: RefCell<Option<Base>> = const { RefCell::new(None) };
}

/// A nested replay can open another session of the same game on this thread.
#[cfg(feature = "mods")]
pub(crate) struct ReplayBase(Option<Base>);

#[cfg(feature = "mods")]
impl Drop for ReplayBase {
    fn drop(&mut self) {
        drop(REPLAY.replace(self.0.take()));
    }
}

/// Check the files a sleeping cell or a plain room will need on the
/// next step. Only a live room can supply models from game code.
#[cfg(feature = "mods")]
fn check_geometry(world: &World, next: &Library, _from_file: &dyn Fn(&str, &str) -> bool) {
    for (_, ground) in world.all::<agentengine_land::Terrain>() {
        if let Some(file) = &ground.picture {
            let _ = agentengine_land::Around::picture(next, file);
        }
    }
    #[cfg(feature = "physics")]
    check_models(world, next, _from_file);
}

#[cfg(all(feature = "mods", feature = "physics"))]
fn check_models(world: &World, next: &Library, from_file: &dyn Fn(&str, &str) -> bool) {
    use crate::physics::{Collider, Shape};
    use crate::{Mesh, Solid};

    let mut required = std::collections::BTreeSet::new();
    for (id, _) in world.all::<Solid>() {
        if let Some(Mesh::Model { file, part }) = world.get::<Mesh>(id) {
            required.insert(if part.is_empty() { file.clone() } else { format!("{file}#{part}") });
        }
    }
    for (id, collider) in world.all::<Collider>() {
        if world.has::<Solid>(id) && world.has::<Mesh>(id) {
            continue; // fit takes the shape from the new mesh.
        }
        let Shape::Model { name, .. } = &collider.shape else { continue };
        let file = name.split_once('#').map_or(name.as_str(), |pair| pair.0);
        // A game can also build a named shape with Physics::add_model.
        if !crate::ground::is_land(name) && from_file(name, file) {
            required.insert(name.clone());
        }
    }
    for (_, scatter) in world.all::<agentengine_land::Scatter>() {
        if scatter.is_solid() {
            required.extend(scatter.models.iter().cloned());
        }
    }
    for name in required {
        // The library already reports a missing or ambiguous model.
        if crate::bodies::triangles(&name, next).is_some_and(|(_, faces)| faces.is_empty()) {
            next.fault(
                Fault::new(format!("the collider model `{name}` has no triangles"))
                    .fix("restore the model or choose a mesh part with visible faces"),
            );
        }
    }
}

#[cfg(feature = "mods")]
fn reload_room(
    scenes: &mut Scenes,
    world: &mut World,
    edits: &agentengine_scene::Edits,
) -> Result<Vec<agentengine_scene::Change>, Vec<Fault>> {
    #[cfg(feature = "physics")]
    let fitted = crate::ground::fitted(world);
    let changes = scenes.reload_with_derived(world, edits, removed_solid)?;
    #[cfg(feature = "physics")]
    fitted.retire(world, scenes).map_err(|fault| vec![fault])?;
    Ok(changes)
}

impl Base {
    pub fn open<G: Game>(folder: &Path) -> Result<Self> {
        Self::from_library::<G>(folder, Library::new(folder.to_owned()))
    }
    pub(crate) fn from_library<G: Game>(folder: &Path, library: Library) -> Result<Self> {
        Self::of_kind(GameKind::of::<G>(), folder, library)
    }
    fn of_kind(kind: GameKind, folder: &Path, library: Library) -> Result<Self> {
        #[cfg(feature = "mods")]
        let layers = library.mods();
        #[cfg(feature = "mods")]
        let _selected = agentengine_core::table::Scope::enter(layers.as_deref().map(|layer| &layer.tables));
        let scenes = read(folder, &library)?;
        let settings = Settings::by(kind);
        let base = Self {
            kind,
            cells: crate::cell_jobs::Jobs::new(&settings, &scenes),
            folder: folder.to_owned(),
            types: types(kind, &scenes),
            scenes: Arc::new(scenes),
            library,
            title: settings.title.into(),
            assets: folder.join("assets").is_dir(),
            #[cfg(feature = "mods")]
            layers,
            #[cfg(feature = "mods")]
            drafts: None,
        };
        // A broken layer must not become the known base, even if the game starts in another scene.
        #[cfg(feature = "mods")]
        if let Some(layers) = &base.layers {
            base.check_layers().map_err(|mut faults| faults.remove(0))?;
            // Running worlds share the mutable registration. Keep a separate copy
            // of the accepted files for replays that can cross a reload.
            if base.types.folders().next().is_some() {
                let fixed = types(kind, &base.scenes);
                fixed.publish_files(&base.types);
                let _ = layers.registered.set(fixed);
            }
        }
        // Whoever opens it asks for the mistakes with `check`.
        base.read_files();
        base.keep();
        Ok(base)
    }

    /// Take over the files of the game's own kinds, see [`Types::files`], and tell what is wrong in them.
    pub fn read_files(&self) -> Vec<Fault> {
        // A check on a live layered game must not republish unchecked files.
        #[cfg(feature = "mods")]
        if self.layers.is_some() {
            return Vec::new();
        }
        self.register_files()
    }

    fn register_files(&self) -> Vec<Fault> {
        let mut faults = Vec::new();
        for folder in self.types.folders() {
            match self.library.texts_with(folder, self.types.ending_of_files(folder)) {
                Ok(texts) => {
                    let texts: Vec<_> =
                        texts.into_iter().map(|(name, path, text)| [name, format!("assets/{path}"), text]).collect();
                    faults.extend(self.types.take_files(folder, &texts));
                }
                Err(fault) => faults.push(fault),
            }
        }
        faults.extend(self.types.mistakes_in_files());
        faults
    }

    /// A copy or a cell job can outlive the next authoring reload. Its
    /// asset lookups must stay on the same layers as its tables and scenes.
    #[cfg(feature = "mods")]
    fn pinned(&self) -> Option<Library> {
        let layers = self.layers.as_ref()?;
        let stock = self.library.assets().map(|assets| assets.snapshot());
        let library = Library::from_origin(self.folder.clone(), library::Origin::Cooked(stock));
        library.mount(layers.clone());
        Some(library)
    }

    pub(crate) fn for_copy(&self) -> Self {
        #[cfg(feature = "mods")]
        if let Some(library) = self.pinned() {
            let fixed = self.layers.as_ref().and_then(|layers| layers.registered.get());
            return Self { library, types: fixed.unwrap_or(&self.types).clone(), ..self.clone() };
        }
        Self { library: self.library.for_copy(), ..self.clone() }
    }

    pub(crate) fn cell_library(&self) -> library::Common {
        #[cfg(feature = "mods")]
        if let Some(library) = self.pinned() {
            return library.common();
        }
        self.library.common()
    }

    #[cfg(feature = "mods")]
    pub(crate) fn connect_files(&self, game: &mut dyn AnyGame) {
        if self.layers.is_some() || game.map().is_some() {
            self.follow_files(game);
        }
    }

    #[cfg(feature = "mods")]
    fn follow_files(&self, game: &mut dyn AnyGame) {
        if self.types.folders().next().is_none() {
            return;
        }
        // Also support a hand-written game that exposes its world directly.
        if let Some(world) = game.world_mut() {
            world.follow_files(&self.types);
        }
        game.visit_mut(&mut |item| {
            if let Some(world) = item.downcast_mut::<World>() {
                world.follow_files(&self.types);
            }
        });
    }

    /// Stock and explicitly selected games keep their own file policy. When
    /// crossing between them, stage the donor's state against the receiver's
    /// scenes, workers and files before changing the running game.
    #[cfg(feature = "mods")]
    pub(crate) fn rebind(
        &self,
        game: &mut dyn AnyGame,
        donor: &Scenes,
        from_donor: &dyn Fn(&str, &str) -> bool,
    ) -> Result<()> {
        let _tables = self.tables();
        self.follow_files(game);
        let (mut scenes, edits) = donor.towards(&self.scenes);
        let Some(map) = game.map() else {
            // The caller owns a private copy. Validate it before replacing
            // the receiver, even when only assets differ between the runs.
            let Some(world) = game.world() else { return Ok(()) };
            #[cfg(any(feature = "physics", feature = "physics-flat"))]
            let before = crate::mods::PreviousColliders::of(Some(world));
            let world = if edits.is_empty() {
                world
            } else {
                let world = game.world_mut().ok_or_else(|| {
                    Fault::new("the copied room cannot apply the receiving scene files")
                        .fix("use the same files or implement Game::world_mut")
                })?;
                reload_room(&mut scenes, world, &edits).map_err(|faults| {
                    faults.into_iter().next().unwrap_or_else(|| {
                        Fault::new("the copied room cannot use these files").fix("restore the original file selection")
                    })
                })?;
                &*world
            };
            let scratch = Library::with(self.library.common());
            // A scene can disappear while its instances survive. Remember
            // which shapes depended on the donor's files in that case.
            check_geometry(world, &scratch, &|name, file| {
                from_donor(name, file) || self.library.path(Kind::Model, file).is_some()
            });
            if world.first::<agentengine_animation::Animator>().is_some() {
                crate::figures::Figures::default().prepare(world, &scratch);
            }
            if let Some(fault) = scratch.take_faults().into_iter().next() {
                return Err(fault);
            }
            #[cfg(any(feature = "physics", feature = "physics-flat"))]
            before.retire(game);
            return Ok(());
        };
        let mut staged = map.clone();
        if !edits.is_empty() {
            scenes.reload_map_with_derived(&mut staged, &edits, removed_solid).map_err(|faults| {
                faults.into_iter().next().unwrap_or_else(|| {
                    Fault::new("the copied map cannot use these files").fix("restore the original file selection")
                })
            })?;
        }
        // The cloned map may still have the donor's worker even when both
        // maps have identical scene text and different assets.
        self.cells.prepare(self, &mut staged)?;
        #[cfg(feature = "physics")]
        {
            let old = crate::cell_jobs::Active::new(map, &[], false);
            crate::cell_jobs::Active::replace(game, old, staged, self)?;
        }
        #[cfg(not(feature = "physics"))]
        if let Some(map) = game.map_mut() {
            *map = staged;
        }
        Ok(())
    }

    /// A moment can belong to another run. Its registrations may still be in
    /// use there, so give the receiver a private live registration.
    #[cfg(feature = "mods")]
    pub(crate) fn restore_layers(
        &mut self,
        scenes: Arc<Scenes>,
        layers: Arc<crate::mods::Layers>,
        cells: crate::cell_jobs::Jobs,
    ) {
        let _tables = agentengine_core::table::Scope::enter(Some(&layers.tables));
        self.types = types(self.kind, &scenes);
        if let Some(fixed) = layers.registered.get() {
            self.types.publish_files(fixed);
        }
        self.scenes = scenes;
        self.cells = cells;
        self.library.mount(layers.clone());
        #[cfg(not(feature = "packaged"))]
        self.library.resume_watching();
        self.layers = Some(layers);
        self.drafts = None;
        self.keep();
    }

    pub fn common(&self) -> Common {
        Common {
            kind: self.kind,
            folder: self.folder.clone(),
            types: self.types.clone(),
            scenes: self.scenes.clone(),
            library: self.library.common(),
            title: self.title.clone(),
            assets: self.assets,
            cells: self.cells.clone(),
            #[cfg(feature = "mods")]
            layers: self.layers.clone(),
            #[cfg(feature = "mods")]
            drafts: self.drafts.clone(),
        }
    }
    pub fn with(common: Common) -> Self {
        let base = Self {
            kind: common.kind,
            folder: common.folder,
            types: common.types,
            scenes: common.scenes,
            library: Library::with(common.library),
            title: common.title,
            assets: common.assets,
            cells: common.cells,
            #[cfg(feature = "mods")]
            layers: common.layers,
            #[cfg(feature = "mods")]
            drafts: common.drafts,
        };
        base.keep();
        base
    }

    #[cfg(feature = "mods")]
    pub(crate) fn tables(&self) -> agentengine_core::table::Entered {
        Scope::enter(self.drafts.as_ref().or_else(|| self.layers.as_deref().map(|layer| &layer.tables)))
    }

    /// Validate the complete table set together. Keep an unsaved change
    /// across reloads of unrelated files, until its own disk input changes.
    #[cfg(feature = "mods")]
    fn draft_tables(
        &self,
        tables: &[&'static dyn Reload],
        accepted: &Scope,
        edit: Option<(&'static str, &str)>,
    ) -> Result<Option<Scope>, Vec<Fault>> {
        if self.drafts.is_none() && edit.is_none() {
            return Ok(None);
        }
        let inputs: Vec<_> = tables
            .iter()
            .copied()
            .filter_map(|table| {
                let disk = accepted.text(table);
                let text = match edit {
                    Some((path, text)) if path == table.path() => text,
                    _ if self.table_text(table) == disk => self.drafts.as_ref().and_then(|d| d.text(table)).or(disk)?,
                    _ => disk?,
                };
                Some((table, text))
            })
            .collect();
        let scope = Scope::build(&inputs)?;
        Ok((!scope.same(accepted)).then_some(scope))
    }

    #[cfg(feature = "mods")]
    pub(crate) fn tune_table(
        &mut self,
        tables: &[&'static dyn Reload],
        table: &'static dyn Reload,
        text: &str,
    ) -> Result<(), Vec<Fault>> {
        let Some(layers) = &self.layers else { return table.replace(text) };
        self.drafts = self.draft_tables(tables, &layers.tables, Some((table.path(), text)))?;
        self.keep();
        Ok(())
    }

    #[cfg(feature = "mods")]
    pub(crate) fn file_mods(&self) -> Vec<crate::mods::Identity> {
        self.layers.as_ref().map_or_else(Vec::new, |layers| layers.active().map(|a| a.identity.clone()).collect())
    }

    #[cfg(feature = "mods")]
    pub(crate) fn same_recording_files(&self, other: &Self) -> bool {
        match (&self.layers, &other.layers) {
            (Some(left), Some(right)) => {
                self.drafts.as_ref().unwrap_or(&left.tables).same(other.drafts.as_ref().unwrap_or(&right.tables))
                    && (Arc::ptr_eq(left, right)
                        || (left.tables.same(&right.tables)
                            && left.digest() == right.digest()
                            && left.geometry_digest() == right.geometry_digest()
                            && left.texts == right.texts
                            && left.gameplay.get() == right.gameplay.get()))
                    && (Arc::ptr_eq(&self.scenes, &other.scenes) || self.scenes.hash() == other.scenes.hash())
            }
            (None, None) => true,
            _ => false,
        }
    }

    #[cfg(feature = "mods")]
    pub(crate) fn table_text(&self, table: &dyn agentengine_core::Reload) -> Option<&str> {
        self.layers.as_ref()?.tables.text(table)
    }

    #[cfg(feature = "mods")]
    pub(crate) fn for_replay(&self) -> ReplayBase {
        ReplayBase(REPLAY.replace(Some(self.clone())))
    }

    pub(crate) fn keep(&self) {
        KNOWN.with_borrow_mut(|known| {
            known.retain(|(game, _)| *game != self.kind.id);
            known.push((self.kind.id, self.clone()));
        });
    }

    fn latest<G: Game, T>(read: impl FnOnce(&Self) -> T) -> Option<T> {
        #[cfg(feature = "mods")]
        if let Some(base) =
            REPLAY.with_borrow(|active| active.as_ref().filter(|b| b.kind.id == TypeId::of::<G>()).cloned())
        {
            return Some(read(&base));
        }
        KNOWN.with_borrow(|known| known.iter().find(|(game, _)| *game == TypeId::of::<G>()).map(|(_, base)| read(base)))
    }

    /// Without a session before, the files come from the present folder, where cargo starts tests.
    pub fn known<G: Game>() -> Result<Self> {
        // Active layers carry delivery records in the replay itself. Empty
        // selections use the stock format and the original local deliveries.
        let known = Self::latest::<G, _>(|base| {
            #[cfg(feature = "mods")]
            if base.layers.is_some() {
                let copy = base.for_copy();
                #[cfg(feature = "physics")]
                if !base.library.has_file_mods() {
                    for name in base.library.delivered() {
                        copy.library.give(&name);
                    }
                }
                return copy;
            }
            base.clone()
        });
        known.map_or_else(|| Self::open::<G>(&std::env::current_dir()?), Ok)
    }

    /// The simulation can also read a single command without opening a game first.
    pub(crate) fn command_reader<G: Game>() -> Reader {
        Self::latest::<G, _>(Self::reader).unwrap_or_else(Reader::tolerant)
    }

    /// A save can contain a world, or a map whose unchanged entities come from these files.
    pub(crate) fn reader(&self) -> Reader {
        let reader = crate::session::reader(&self.types).give(self.scenes.clone());
        #[cfg(feature = "physics")]
        let reader = self.cells.reader(self, reader);
        reader
    }

    fn take_scenes(&mut self, scenes: Scenes) {
        if self.scenes.maps().next().is_some() != scenes.maps().next().is_some() {
            self.cells = crate::cell_jobs::Jobs::new(&Settings::by(self.kind), &scenes);
            self.types = types(self.kind, &scenes);
            self.read_files();
        }
        self.scenes = Arc::new(scenes);
    }

    /// Read the scene files anew, for a state that is made anew.
    pub fn again(&self) -> Result<Self> {
        // Layered restarts already poll and validate the entire candidate.
        // A second read could combine rejected stock edits with accepted layers.
        #[cfg(feature = "mods")]
        if self.layers.is_some() {
            return Ok(self.clone());
        }
        let assets = self.folder.join("assets").is_dir();
        let mut base = Self { assets, ..self.clone() };
        base.take_scenes(read(&self.folder, &self.library)?);
        Ok(base)
    }

    /// Bring what has changed in the scene files into a world that lives. After a mistake everything is as before.
    pub fn reload(&mut self, game: &mut dyn AnyGame) -> Result<Vec<agentengine_scene::Change>, Vec<Fault>> {
        let one = |fault: Fault| vec![shown(fault)];
        if !self.assets && game.map().is_none() {
            // Nothing in the world can come from a file.
            *self = self.again().map_err(one)?;
            self.keep();
            return Ok(Vec::new());
        }
        let edits = self.scenes.edits().map_err(one)?;
        if edits.is_empty() {
            return Ok(Vec::new());
        }
        self.apply(game, Scenes::clone(&self.scenes), &edits)
    }

    fn apply(
        &mut self,
        game: &mut dyn AnyGame,
        mut scenes: Scenes,
        edits: &agentengine_scene::Edits,
    ) -> Result<Vec<agentengine_scene::Change>, Vec<Fault>> {
        let one = |fault: Fault| vec![shown(fault)];
        let changes = if let Some(map) = game.map_mut() {
            let mut next = map.clone();
            let changes = scenes
                .reload_map(&mut next, edits)
                .map_err(|faults| faults.into_iter().map(shown).collect::<Vec<_>>())?;
            self.cells.attach(self, &mut next).map_err(one)?;
            *map = next;
            Ok(changes)
        } else {
            let mut empty = None;
            let world = game.world_mut().unwrap_or_else(|| empty.insert(self.world()));
            #[cfg(all(feature = "mods", feature = "physics"))]
            if self.layers.is_some() {
                reload_room(&mut scenes, world, edits)
            } else {
                scenes.reload(world, edits)
            }
            #[cfg(not(all(feature = "mods", feature = "physics")))]
            scenes.reload(world, edits)
        };
        let changes = changes.map_err(|all| all.into_iter().map(shown).collect::<Vec<_>>())?;
        self.take_scenes(scenes);
        self.keep();
        Ok(changes)
    }

    #[cfg(feature = "mods")]
    fn check_layers(&self) -> Result<(), Vec<Fault>> {
        if let Some(layers) = &self.layers {
            layers.capture(&self.library, &self.types).map_err(|fault| vec![fault])?;
        }
        let mut faults = self.register_files();
        faults.extend(self.check());
        faults.extend(crate::effects::mistakes(&self.library));
        faults.extend(crate::sound::mistakes(&self.library));
        faults.extend(crate::ground::mistakes(&self.library));
        faults.extend(crate::materials::mistakes(&self.library));
        crate::figures::Figures::check_layers(self);
        faults.extend(self.library.take_faults());
        faults.retain(|fault| !agentengine_scene::is_warning(fault));
        if faults.is_empty() { Ok(()) } else { Err(faults) }
    }

    /// Check against a separate library and registration of game-defined files. Only the
    /// successful edit reaches the world, the live asset shelf or the tables.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn reload_layers(
        &mut self,
        game: &mut dyn AnyGame,
        layers: Arc<crate::mods::Layers>,
        settings: &Settings,
    ) -> Result<(Vec<agentengine_scene::Change>, bool), Vec<Fault>> {
        let library = Library::from_origin(self.folder.clone(), self.library.origin().map_err(|f| vec![f])?);
        let drafts = self.draft_tables(&settings.tables, &layers.tables, None)?;
        let _tables = Scope::enter(Some(drafts.as_ref().unwrap_or(&layers.tables)));
        library.mount(layers.clone());
        let scenes = read(&self.folder, &library).map_err(|f| vec![f])?;
        let next = Self {
            // Candidate libraries can have the same edition number as one
            // another. Never reuse prepared geometry from an earlier candidate.
            cells: crate::cell_jobs::Jobs::new(settings, &scenes),
            types: types(self.kind, &scenes),
            scenes: Arc::new(scenes),
            library,
            layers: Some(layers.clone()),
            drafts,
            ..self.clone()
        };
        next.check_layers()?;
        // Start with the unchanged deliveries, then add any models installed
        // while staging the map. A changed name remains pending until fitted.
        #[cfg(feature = "physics")]
        next.library.inherit_models(game, &self.library);
        let live = self.types.clone();
        let (mut scenes, edits) = self.scenes.towards(&next.scenes);
        // Code may have created new animators since the game began. Check only
        // surviving pairs, including a changed model or graph in the same edit.
        let check_live = |world: &World| {
            if world.first::<agentengine_animation::Animator>().is_some() {
                crate::figures::Figures::default().prepare(world, &next.library);
            }
            let faults = next.library.take_faults();
            if faults.is_empty() { Ok(()) } else { Err(faults) }
        };
        let geometry_changed = self.layers.as_ref().and_then(|old| old.geometry_digest()) != layers.geometry_digest();
        let changes = if let Some(map) = game.map_mut() {
            let mut staged = map.clone();
            let changes = if edits.is_empty() {
                Vec::new()
            } else {
                scenes
                    .reload_map_with_derived(&mut staged, &edits, removed_solid)
                    .map_err(|faults| faults.into_iter().map(shown).collect::<Vec<_>>())?
            };
            // Even an asset-only edit can replace an installed collider. Keep
            // scheduled ticks and replace the worker only on the staged map.
            let refresh = geometry_changed
                || !staged.has_worker()
                || self.layers.as_ref().and_then(|old| old.digest()) != layers.digest();
            if refresh {
                next.cells.prepare(&next, &mut staged).map_err(|f| vec![shown(f)])?;
                if let Some(sleeping) = crate::cell_jobs::sleeping_geometry(&staged).map_err(|f| vec![shown(f)])? {
                    check_geometry(&sleeping, &next.library, &|_, _| true);
                }
            }
            check_live(&staged.world)?;
            #[cfg(feature = "physics")]
            if refresh {
                let old = crate::cell_jobs::Active::new(map, &[], false);
                crate::cell_jobs::Active::replace(game, old, staged, &next).map_err(|fault| vec![shown(fault)])?;
            } else {
                *map = staged;
            }
            #[cfg(not(feature = "physics"))]
            {
                *map = staged;
            }
            self.take_scenes(scenes);
            if refresh {
                self.cells = next.cells.clone();
            }
            changes
        } else {
            if let Some(world) = game.world()
                && (cfg!(feature = "physics")
                    || world.first::<agentengine_land::Terrain>().is_some()
                    || world.first::<agentengine_animation::Animator>().is_some())
            {
                let check_room = |world: &World| {
                    check_geometry(world, &next.library, &|_, file| self.library.path(Kind::Model, file).is_some());
                    check_live(world)
                };
                if edits.is_empty() {
                    check_room(world)?;
                } else {
                    let mut projected = world.clone();
                    reload_room(&mut scenes.clone(), &mut projected, &edits)?;
                    check_room(&projected)?;
                }
            }
            if edits.is_empty() {
                self.scenes = Arc::new(scenes);
                Vec::new()
            } else {
                self.apply(game, scenes, &edits)?
            }
        };
        // Existing worlds hold clones of the original registration. A change between a
        // map and a plain scene can also have created another one for the next world.
        live.publish_files(&next.types);
        if !Arc::ptr_eq(&live, &self.types) {
            self.types.publish_files(&next.types);
            self.connect_files(game);
        }
        if next.types.folders().next().is_some() {
            let _ = layers.registered.set(next.types);
        }
        self.layers = next.layers;
        self.drafts = next.drafts;
        if geometry_changed {
            self.library.accept_stock(&next.library);
        }
        self.library.mount(layers);
        #[cfg(feature = "physics")]
        self.library.inherit_models(game, &next.library);
        self.keep();
        Ok((changes, geometry_changed))
    }

    /// All mistakes and warnings in the scene files, and in those of the game's own kinds, which it reads again.
    pub fn check(&self) -> Vec<Fault> {
        #[cfg(feature = "mods")]
        let _tables = self.tables();
        let mut faults = self.read_files();
        faults.extend(self.types.taken().map(|(name, [engine, own])| {
            let cause = format!("warning: the component `{name}` is `{own}`, and no longer `{engine}`: scenes and pieces that mean the one of the engine get the other");
            Fault::new(cause).fix(format!("give yours another name: `#[component(name = \"my_{name}\")]`"))
        }));
        faults.extend(self.scenes.check(&self.types).into_iter().map(shown));
        faults
    }

    /// The names that the game takes care of itself: those of its code and of its own kinds of files.
    pub fn own_names(&self) -> Vec<String> {
        let mut names = (self.kind.scenes)();
        for file in self.types.scenes() {
            if !names.contains(&file) {
                names.push(file);
            }
        }
        names
    }

    /// The names that a game can start with: its own, then the scene files and maps.
    pub fn names(&self) -> Vec<String> {
        let mut names = self.own_names();
        for file in self.scenes.scenes().chain(self.scenes.maps()) {
            if !names.iter().any(|name| name == file) {
                names.push(file.to_owned());
            }
        }
        names
    }

    /// Scenes that are a part of others.
    pub fn included(&self) -> Vec<String> {
        self.scenes.included().into_iter().map(str::to_owned).collect()
    }

    pub fn has_scene(&self, name: &str) -> bool {
        self.scenes.scenes().any(|own| own == name)
    }

    pub fn world(&self) -> World {
        World::with_types((*self.types).clone())
    }
}

fn types(kind: GameKind, scenes: &Scenes) -> Arc<Types> {
    let mut types = Types::new();
    crate::look::types(&mut types);
    if scenes.maps().next().is_some() {
        // A tool can also load one scene of a map into an ordinary world.
        agentengine_scene::map::types(&mut types);
    }
    (kind.types)(&mut types);
    Arc::new(types)
}

/// With the path from the folder of the game, and not from `assets`.
pub(crate) fn shown(mut fault: Fault) -> Fault {
    if Scenes::owns(&fault.file) {
        fault.file.insert_str(0, "assets/");
    }
    fault
}

/// No files are no mistake: a small game has none.
fn read(folder: &Path, library: &Library) -> Result<Scenes> {
    let stock = read_stock(folder, library)?;
    #[cfg(feature = "mods")]
    if let Some(layers) = library.mods()
        && layers.active().next().is_some()
    {
        return layers.scenes(&stock);
    }
    Ok(stock)
}

fn read_stock(folder: &Path, library: &Library) -> Result<Scenes> {
    if let library::Origin::Cooked(assets) = library.origin()? {
        let mut texts = Vec::new();
        if let Some(assets) = assets {
            for path in assets.list(Kind::Text, "").into_iter().filter(|path| Scenes::owns(path)) {
                let text = assets.get::<Text>(&path).map_err(shown)?;
                texts.push((path, text.0.clone()));
            }
        }
        return Ok(Scenes::from_texts(texts));
    }
    let assets = folder.join("assets");
    if assets.is_dir() { Scenes::open(assets) } else { Ok(Scenes::from_texts::<String, String>([])) }
}
