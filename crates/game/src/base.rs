//! What a state is made with, beside itself: the folder of the game, the components and the scene files.
use crate::any::{AnyGame, GameKind};
use crate::game::{Game, Settings};
use crate::library::{self, Library};
use agentengine_assets::{Kind, Text};
use agentengine_core::{Fault, Result};
use agentengine_reflect::Reader;
use agentengine_scene::Scenes;
use agentengine_world::{Types, World};
use std::any::TypeId;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
}

thread_local! {
    /// Of the last session on this thread, for a recording that is checked: it has nobody else to ask.
    static KNOWN: RefCell<Vec<(TypeId, Base)>> = const { RefCell::new(Vec::new()) };
}

impl Base {
    pub fn open<G: Game>(folder: &Path) -> Result<Self> {
        Self::from_library::<G>(folder, Library::new(folder.to_owned()))
    }
    pub(crate) fn from_library<G: Game>(folder: &Path, library: Library) -> Result<Self> {
        Self::of_kind(GameKind::of::<G>(), folder, library)
    }
    fn of_kind(kind: GameKind, folder: &Path, library: Library) -> Result<Self> {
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
        };
        // Whoever opens it asks for the mistakes with `check`.
        base.read_files();
        base.keep();
        Ok(base)
    }

    /// Take over the files of the game's own kinds, see [`Types::files`], and tell what is wrong in them.
    pub fn read_files(&self) -> Vec<Fault> {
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

    pub fn common(&self) -> Common {
        let Self { kind, folder, types, scenes, library, title, assets, cells } = self.clone();
        Common { kind, folder, types, scenes, library: library.common(), title, assets, cells }
    }
    pub fn with(common: Common) -> Self {
        let Common { kind, folder, types, scenes, library, title, assets, cells } = common;
        let base = Self { kind, folder, types, scenes, library: Library::with(library), title, assets, cells };
        base.keep();
        base
    }

    pub(crate) fn keep(&self) {
        KNOWN.with_borrow_mut(|known| {
            known.retain(|(game, _)| *game != self.kind.id);
            known.push((self.kind.id, self.clone()));
        });
    }

    fn latest<G: Game, T>(read: impl FnOnce(&Self) -> T) -> Option<T> {
        KNOWN.with_borrow(|known| known.iter().find(|(game, _)| *game == TypeId::of::<G>()).map(|(_, base)| read(base)))
    }

    /// Without a session before, the files come from the present folder, where cargo starts tests.
    pub fn known<G: Game>() -> Result<Self> {
        Self::latest::<G, _>(Self::clone).map_or_else(|| Self::open::<G>(&std::env::current_dir()?), Ok)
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
        let mut scenes = Scenes::clone(&self.scenes);
        let changes = if let Some(map) = game.map_mut() {
            let mut next = map.clone();
            let changes = scenes
                .reload_map(&mut next, &edits)
                .map_err(|faults| faults.into_iter().map(shown).collect::<Vec<_>>())?;
            self.cells.attach(self, &mut next).map_err(one)?;
            *map = next;
            Ok(changes)
        } else {
            let mut empty = None;
            let world = game.world_mut().unwrap_or_else(|| empty.insert(self.world()));
            scenes.reload(world, &edits)
        };
        let changes = changes.map_err(|all| all.into_iter().map(shown).collect::<Vec<_>>())?;
        self.take_scenes(scenes);
        self.keep();
        Ok(changes)
    }

    /// All mistakes and warnings in the scene files, and in those of the game's own kinds, which it reads again.
    pub fn check(&self) -> Vec<Fault> {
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
