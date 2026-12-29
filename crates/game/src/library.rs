//! The files below `assets`, and what the engine makes by itself. The state and the pictures share it.
use crate::figures::Figures;
use crate::materials::Materials;
use crate::textures::{convert, own};
use agentengine_animation as animation;
use agentengine_assets::{
    Asset, Assets, Kind, Model, Numbers, Pieces, Root, Sound, Text, Texture as Stored, Watcher, cook_for_edit as cook,
};
use agentengine_core::{Color, Fault, Result};
use agentengine_reflect::closest;
use agentengine_render::Texture;
use agentengine_sprite::{Art, Image, Source, Text2};
use agentengine_world::World;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// A separate manifest for the common desktop cook. The editor can replace its own at any time.
#[cfg(any(not(feature = "packaged"), feature = "p2p"))]
pub(crate) const PEER_ASSETS: &str = ".x/peer-assets";

/// A handle: all copies are the same shelf.
#[derive(Clone)]
pub struct Library(Rc<Shelf>, #[cfg(feature = "physics")] Given);

/// The file revision delivered to this game's physics. None means the
/// model is still installed but an accepted edit needs a fresh delivery.
#[cfg(feature = "physics")]
type Given = Rc<RefCell<BTreeMap<String, Option<u32>>>>;

struct Shelf {
    stock: Arc<Stock>,
    textures: RefCell<HashMap<String, Option<Texture>>>,
    means: RefCell<HashMap<String, Color>>,
    /// To tell once.
    faults: RefCell<Vec<Fault>>,
    /// Goes up when a file has changed.
    version: Cell<u32>,
    /// Worker libraries share the source, but each has its own texture, sound and figure caches.
    #[cfg(feature = "mods")]
    mounted: Cell<u32>,
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    observed_geometry: Cell<Option<u64>>,
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pending_geometry: Cell<bool>,
    art: RefCell<Option<Arc<Art>>>,
    fonts: RefCell<BTreeSet<String>>,
    /// The pictures of saved games, which are no assets.
    saved: RefCell<BTreeMap<String, crate::saves::Shown>>,
    /// What a name of a sound stands for, as long as no file changes.
    takes: RefCell<HashMap<String, Rc<[String]>>>,
    #[cfg(test)]
    sound_reads: Cell<usize>,
    // A renderer can draw other selections between two pictures of this
    // library. Keep fallback definitions here across broken stock edits.
    #[cfg(feature = "mods")]
    effects: RefCell<BTreeMap<String, agentengine_particles::Effect>>,
    figures: RefCell<Option<Figures>>,
    looked: Cell<Instant>,
    /// How many states were begun with it.
    began: Cell<u32>,
    /// Land that was made, and the pictures of heights behind it.
    land: RefCell<agentengine_land::Store>,
    heights: RefCell<BTreeMap<String, crate::ground::Heights>>,
    luts: RefCell<BTreeMap<String, Lut>>,
    /// The materials with a name, and the version of the files that they were read from.
    materials: RefCell<(Option<u32>, Rc<Materials>)>,
}

/// A table of colors and how many it has along a side. Nothing after a fault.
pub type Lut = Option<(Texture, f32)>;

const OFTEN: Duration = Duration::from_millis(100);

/// Resolve the owner once so a model and its pages stay on the same layer.
struct Found {
    assets: Assets,
    paths: Vec<String>,
    stock: bool,
}

/// The files themselves. Sheets are read from any thread.
struct Stock {
    root: PathBuf,
    #[cfg(feature = "physics")]
    shapes: crate::physics::ModelShapes,
    origin: Origin,
    /// A session shares one snapshot with its worker libraries. Packed layers never change.
    #[cfg(feature = "mods")]
    mods: OnceLock<Mutex<Arc<crate::mods::Layers>>>,
    #[cfg(feature = "mods")]
    edition: std::sync::atomic::AtomicU32,
    open: Mutex<(State, Option<Watcher>)>,
    /// The watcher itself only knows what is held, and nothing here holds the file once it is converted.
    used: Mutex<Used>,
    faults: Mutex<Vec<Fault>>,
    /// Texts that somebody tries out, in place of the files at these paths.
    drafts: Mutex<BTreeMap<String, String>>,
}

/// An image can come from the same layers and a different snapshot of
/// the stock files. Keep only weak identities between pictures.
#[cfg(feature = "mods")]
#[derive(Default)]
pub(crate) struct PictureSource {
    layers: Option<std::sync::Weak<crate::mods::Layers>>,
    stock: std::sync::Weak<Stock>,
}

/// An ordinary game can see file edits. A live room keeps the same index it compared with the other peers.
#[derive(Clone)]
pub(crate) enum Origin {
    Folder,
    Cooked(Option<Assets>),
}

/// Opened when somebody asks for the first file, so a game without files does not wait for it.
enum State {
    Closed,
    Open(Assets),
    Absent,
    Failed,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Stock {
    fn origin(&self) -> Result<Origin> {
        match &self.origin {
            Origin::Folder if cfg!(feature = "packaged") => pack().map(Origin::Cooked),
            origin => Ok(origin.clone()),
        }
    }
    /// Files are cooked into `.x/assets`, or come from `assets.pack` beside a program for players.
    fn assets(&self) -> Option<Assets> {
        let mut open = lock(&self.open);
        if let State::Closed = open.0 {
            open.0 = match self.open(&mut open.1) {
                Ok(Some(assets)) => State::Open(assets),
                Ok(None) => State::Absent,
                Err(fault) => {
                    lock(&self.faults).push(fault);
                    State::Failed
                }
            };
        }
        match &open.0 {
            State::Open(assets) => Some(assets.clone()),
            _ => None,
        }
    }
    fn open(&self, watcher: &mut Option<Watcher>) -> Result<Option<Assets>> {
        if let Origin::Cooked(assets) = self.origin()? {
            return Ok(assets);
        }
        let folder = self.root.join("assets");
        if !folder.is_dir() {
            return Ok(None);
        }
        let (out, roots) = (self.root.join(".x/assets"), vec![Root::new("", folder)]);
        std::fs::create_dir_all(&out)?;
        let assets = match cook(&roots, &out) {
            Ok(report) => {
                lock(&self.faults).extend(report.faults);
                Assets::open(&out)?
            }
            // A mistake in `assets.toml`: what was made before it is still good, and the watcher goes on from there.
            Err(fault) => match Assets::open(&out) {
                Ok(assets) => {
                    lock(&self.faults).push(fault);
                    assets
                }
                Err(_) => return Err(fault),
            },
        };
        match Watcher::start(assets.clone(), roots, out, &self.root, Vec::new()) {
            Ok(started) => *watcher = Some(started),
            Err(fault) => lock(&self.faults).push(fault),
        }
        Ok(Some(assets))
    }
    fn missing(&self, file: &str) -> Fault {
        Fault::new("there is no such file")
            .at(format!("assets/{file}"), 0)
            .fix(format!("put it into {}", self.root.join("assets").display()))
    }

    #[cfg(feature = "mods")]
    fn mods(&self) -> Option<Arc<crate::mods::Layers>> {
        self.mods.get().map(|layers| lock(layers).clone())
    }

    /// A watcher can publish while the game is reading a save. Keep models,
    /// pages and heights on the accepted edit until its replacement is valid.
    fn assets_for(&self, _kind: Kind) -> Option<Assets> {
        #[cfg(feature = "mods")]
        if matches!(_kind, Kind::Model | Kind::Numbers | Kind::Pieces)
            && let Some(layers) = self.mods()
            && let Some(geometry) = layers.geometry.get()
        {
            return geometry.stock.clone();
        }
        self.assets()
    }

    /// The highest layer with any match wins, even over an exact path further down.
    fn lookup(&self, kind: Kind, name: &str, watch: bool) -> Option<Found> {
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            for assets in layers.assets() {
                let paths = assets.named(kind, name);
                if !paths.is_empty() {
                    return Some(Found { assets: assets.clone(), paths, stock: false });
                }
            }
        }
        let assets = self.assets_for(kind)?;
        let paths = if watch { self.named(&assets, kind, name) } else { assets.named(kind, name) };
        Some(Found { assets, paths, stock: true })
    }

    /// An asset by its path below `assets`, by the name of its file, or by that without the ending.
    fn find<T: Asset>(&self, name: &str) -> Result<(String, Arc<T>)> {
        let Found { assets, paths: alike, .. } = self.lookup(T::KIND, name, true).ok_or_else(|| self.missing(name))?;
        match &alike[..] {
            [path] => Ok((path.clone(), assets.get(path)?)),
            [] => {
                let all = assets.list(T::KIND, "");
                let advice = closest(name, all.iter().map(String::as_str));
                let fault = self.missing(name);
                Err(if advice.is_empty() { fault } else { fault.fix(advice) })
            }
            [..] => {
                let fix = format!("write the whole path of one of them: {}", alike.join(", "));
                Err(Fault::new(format!("`{name}` is the name of several files")).fix(fix))
            }
        }
    }
    /// The paths that a name can stand for, and remember that somebody uses it.
    fn named(&self, assets: &Assets, kind: Kind, name: &str) -> Vec<String> {
        let edition = assets.edition();
        let paths = assets.named(kind, name);
        // A whole geometry revision is staged together, even if no cell
        // has asked this shelf for its models yet.
        #[cfg(feature = "mods")]
        if self.mods.get().is_some() && matches!(kind, Kind::Model | Kind::Numbers | Kind::Pieces) {
            return paths;
        }
        self.note(edition, kind, name, content(assets, &paths));
        paths
    }
    /// `edition` is that of the assets before anybody looked at them, for they can change meanwhile.
    fn note(&self, edition: u64, kind: Kind, name: &str, content: Option<String>) {
        let mut used = lock(&self.used);
        used.names.insert((kind, name.to_owned()), content);
        used.checked = used.checked.filter(|checked| *checked == edition);
    }
    /// Whether something that was asked for is another file now, or is there at last.
    fn has_changed(&self) -> bool {
        let State::Open(assets) = &lock(&self.open).0 else { return false };
        let (mut used, edition) = (lock(&self.used), assets.edition());
        if used.checked == Some(edition) {
            return false;
        }
        used.checked = Some(edition);
        used.names.iter().any(|((kind, name), old)| content(assets, &assets.named(*kind, name)) != *old)
    }
}

/// What a game has asked for, by kind and name, with the content that it got.
#[derive(Default)]
struct Used {
    names: BTreeMap<(Kind, String), Option<String>>,
    /// The edition of the assets in which all of them are as they were given out.
    checked: Option<u64>,
}

/// The content behind a name, if it stands for one file.
fn content(assets: &Assets, paths: &[String]) -> Option<String> {
    if let [path] = paths { assets.blob(path) } else { None }
}

/// Images for sprites, with the sheets beside them.
struct Sheets(Arc<Stock>);
impl Source for Sheets {
    fn image(&self, path: &str) -> Result<Image> {
        match self.0.find::<Stored>(path) {
            Err(_) if path == "blocks" => Ok(crate::textures::blocks()),
            found => found.and_then(|(path, stored)| crate::textures::image(&path, &stored)),
        }
    }
    fn text(&self, path: &str) -> Result<Option<String>> {
        let own = || (path == "blocks.toml").then(|| crate::textures::BLOCKS.to_owned());
        if let Some(draft) = lock(&self.0.drafts).get(path) {
            return Ok(Some(draft.clone()));
        }
        #[cfg(feature = "mods")]
        if let Some(layers) = self.0.mods() {
            if let Some(text) = layers.text(path) {
                return Ok(Some(text.clone()));
            }
            if layers.watched(path) {
                return Ok(None);
            }
        }
        let Some(assets) = self.0.assets() else { return Ok(own()) };
        let (edition, content) = (assets.edition(), assets.blob(path));
        let is_there = content.is_some();
        self.0.note(edition, Kind::Text, path, content);
        if is_there { assets.get::<Text>(path).map(|text| Some(text.0.clone())) } else { Ok(own()) }
    }
}

/// What a library on another thread can have in common with this one.
#[derive(Clone)]
pub struct Common {
    stock: Arc<Stock>,
    land: agentengine_land::Store,
}

impl Common {
    /// Workers inspecting models need the same winning path as the running
    /// game, without registering a dependency for every file they inspect.
    pub(crate) fn resolved<T: Asset>(&self, name: &str) -> Option<(String, Arc<T>)> {
        let Found { assets, mut paths, .. } = self.stock.lookup(T::KIND, name, false)?;
        if paths.len() != 1 {
            return None;
        }
        let path = paths.pop()?;
        let asset = assets.get(&path).ok()?;
        Some((path, asset))
    }
}

impl Library {
    pub fn new(root: PathBuf) -> Self {
        Self::from_origin(root, Origin::Folder)
    }
    pub(crate) fn from_origin(root: PathBuf, origin: Origin) -> Self {
        let stock = Stock {
            root,
            #[cfg(feature = "physics")]
            shapes: Default::default(),
            origin,
            #[cfg(feature = "mods")]
            mods: OnceLock::new(),
            #[cfg(feature = "mods")]
            edition: Default::default(),
            open: Mutex::new((State::Closed, None)),
            used: Mutex::default(),
            faults: Mutex::default(),
            drafts: Mutex::default(),
        };
        Self::with(Common { stock: Arc::new(stock), land: Default::default() })
    }
    #[cfg(feature = "mods")]
    pub(crate) fn mods(&self) -> Option<Arc<crate::mods::Layers>> {
        self.0.stock.mods()
    }

    /// A selection validates all its effects before publication. Only plain
    /// stock reads can see a broken file between two successful reads.
    #[cfg(feature = "mods")]
    pub(crate) fn stock_effects(
        &self,
    ) -> Option<std::cell::RefMut<'_, BTreeMap<String, agentengine_particles::Effect>>> {
        self.0.stock.mods.get().is_none().then(|| self.0.effects.borrow_mut())
    }

    /// Equal version numbers in independent libraries need not identify the
    /// same files. Each consumer remembers the last selection it used.
    #[cfg(feature = "mods")]
    pub(crate) fn selection_changed(&self, previous: &mut Option<std::sync::Weak<crate::mods::Layers>>) -> bool {
        let current = self.mods();
        if previous.as_ref().map(std::sync::Weak::as_ptr) == current.as_ref().map(Arc::as_ptr) {
            return false;
        }
        *previous = current.as_ref().map(Arc::downgrade);
        true
    }

    #[cfg(feature = "mods")]
    pub(crate) fn same_picture_files(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.stock, &other.0.stock)
            || (self.0.stock.mods.get().is_none() && other.0.stock.mods.get().is_none())
    }

    #[cfg(feature = "mods")]
    pub(crate) fn picture_changed(&self, previous: &mut PictureSource) -> bool {
        let selected = self.selection_changed(&mut previous.layers);
        if previous.layers.is_some() && previous.stock.as_ptr() != Arc::as_ptr(&self.0.stock) {
            previous.stock = Arc::downgrade(&self.0.stock);
            return true;
        }
        selected
    }

    /// The resolved text can combine many authors' files. It has no single writable home.
    #[cfg(feature = "mods")]
    pub(crate) fn allow_stock_edit(&self) -> Result<()> {
        if self.has_file_mods() {
            return Err(Fault::new("file mods are active")
                .fix("edit the files of the mod directly, or disable mods before editing the game's files"));
        }
        Ok(())
    }

    #[cfg(feature = "mods")]
    pub(crate) fn mount(&self, layers: Arc<crate::mods::Layers>) {
        // A query may have cached an absence before the very first mount.
        let mut first = false;
        let current = self.0.stock.mods.get_or_init(|| {
            first = true;
            Mutex::new(layers.clone())
        });
        let mut mounted = lock(current);
        if first || !Arc::ptr_eq(&mounted, &layers) {
            *mounted = layers;
            self.0.stock.edition.fetch_add(1, std::sync::atomic::Ordering::Release);
            drop(mounted);
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            self.0.pending_geometry.set(false);
            lock(&self.0.stock.used).names.clear();
            self.sync_layers();
        }
    }

    /// Publish the same stock edition that supplied the staged map. Its
    /// worker already has a private snapshot. Retire the old watcher outside
    /// the lock so it can finish an in-flight publication.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn accept_stock(&self, candidate: &Library) {
        let opened = std::mem::replace(&mut *lock(&candidate.0.stock.open), (State::Closed, None));
        let old = std::mem::replace(&mut *lock(&self.0.stock.open), opened);
        drop(old);
        let used = std::mem::take(&mut *lock(&candidate.0.stock.used));
        *lock(&self.0.stock.used) = used;
    }

    /// The exact order of the file layers used by this session's saves.
    #[cfg(feature = "mods")]
    pub fn file_mods(&self) -> Vec<crate::mods::Identity> {
        self.mods().map_or_else(Vec::new, |layers| layers.active().map(|a| a.identity.clone()).collect())
    }

    pub fn common(&self) -> Common {
        Common { stock: self.0.stock.clone(), land: self.0.land.borrow().clone() }
    }
    /// The files are only opened once, and land is only made once.
    pub fn with(Common { stock, land }: Common) -> Self {
        let shelf = Shelf {
            #[cfg(feature = "mods")]
            mounted: Cell::new(stock.edition.load(std::sync::atomic::Ordering::Acquire)),
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            observed_geometry: Cell::default(),
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            pending_geometry: Cell::default(),
            stock,
            textures: RefCell::default(),
            means: RefCell::default(),
            faults: RefCell::default(),
            version: Cell::new(0),
            art: RefCell::default(),
            fonts: RefCell::default(),
            saved: RefCell::default(),
            takes: RefCell::default(),
            #[cfg(test)]
            sound_reads: Cell::default(),
            #[cfg(feature = "mods")]
            effects: RefCell::default(),
            figures: RefCell::default(),
            looked: Cell::new(Instant::now()),
            began: Cell::new(0),
            land: RefCell::new(land),
            heights: RefCell::default(),
            luts: RefCell::default(),
            materials: RefCell::default(),
        };
        Self(
            Rc::new(shelf),
            #[cfg(feature = "physics")]
            Given::default(),
        )
    }
    /// The same shelf for a copy of the game. The copy has a physics of its own, so what that one gets is not what the
    /// game has got.
    pub(crate) fn for_copy(&self) -> Self {
        Self(
            self.0.clone(),
            #[cfg(feature = "physics")]
            Rc::new(RefCell::clone(&self.1)),
        )
    }
    /// A game that starts, or that begins again in another level. The playtest asks how many there were, for everybody
    /// waits a little for a level.
    pub(crate) fn begin(&self) {
        self.0.began.set(self.began() + 1);
    }
    pub(crate) fn began(&self) -> u32 {
        self.0.began.get()
    }
    pub fn version(&self) -> u32 {
        self.sync_layers();
        self.0.version.get()
    }
    #[cfg(feature = "physics")]
    pub(crate) fn shapes(&self) -> &crate::physics::ModelShapes {
        &self.0.stock.shapes
    }
    /// Layered geometry changes only when the session accepts a snapshot.
    /// An unrelated texture or shader can clear caches between two ticks.
    #[cfg(feature = "physics")]
    fn model_revision(&self) -> u32 {
        #[cfg(feature = "mods")]
        if self.0.stock.mods.get().is_some() {
            return self.0.stock.edition.load(std::sync::atomic::Ordering::Acquire);
        }
        self.version()
    }

    /// Whether the physics has got a model as it is now.
    #[cfg(feature = "physics")]
    pub fn gave(&self, model: &str) -> bool {
        let revision = self.model_revision();
        self.1.borrow().get(model) == Some(&Some(revision))
    }
    #[cfg(feature = "physics")]
    pub fn give(&self, model: &str) {
        let revision = self.model_revision();
        self.1.borrow_mut().insert(model.into(), Some(revision));
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn file_models(&self, world: Option<&World>) -> Option<crate::mods::FileModels> {
        self.capture_models(world, false)
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn recording_models(&self, world: Option<&World>) -> Option<crate::mods::FileModels> {
        self.capture_models(world, true)
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    fn capture_models(&self, world: Option<&World>, recording: bool) -> Option<crate::mods::FileModels> {
        use crate::physics::{Collider, Shape};
        use crate::{Mesh, Solid};

        let layers = self.mods()?;
        let revision = Some(self.model_revision());
        let given = self.1.borrow();
        let active = layers.active().next().is_some();
        let pending = given.values().any(|when| *when != revision);
        if !active && !pending {
            return None; // The ordinary stock format, including an unchanged empty selection.
        }
        // Pending models still identify explicit colliders supplied by a
        // missing layer. A recording can also replace warm physics before
        // the first fit has delivered any model.
        if given.is_empty()
            && (!recording
                || !world.is_some_and(|world| {
                    world.all::<Collider>().any(|(_, c)| matches!(c.shape, Shape::Model { .. }))
                        || world.all::<Solid>().any(|(id, _)| matches!(world.get::<Mesh>(id), Some(Mesh::Model { .. })))
                }))
        {
            return None;
        }
        if given.is_empty() {
            return crate::mods::FileModels::capture(|_| [0; 32], std::iter::empty());
        }
        drop(given);
        self.model_snapshot(world)
    }

    /// A rewind replaces the physics even for a stock game. Keep its
    /// deliveries in memory independently of the save and recording format.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn model_snapshot(&self, world: Option<&World>) -> Option<crate::mods::FileModels> {
        let revision = Some(self.model_revision());
        let given = self.1.borrow();
        if given.is_empty() {
            return None;
        }
        crate::mods::FileModels::capture(
            self.model_sources(world),
            given.iter().map(|(name, when)| (name, *when == revision)),
        )
    }

    /// A terrain name includes the effective height field. A scatter also
    /// depends on the model files it uses. Ordinary models depend only on
    /// the winning blob for the file (the part is in the model name).
    #[cfg(all(feature = "mods", feature = "physics"))]
    fn model_sources<'a>(&'a self, world: Option<&'a World>) -> impl Fn(&str) -> [u8; 32] + 'a {
        use crate::physics::{Collider, Shape};

        let mut scatters = BTreeMap::new();
        if let Some(world) = world {
            for (id, scatter) in world.all::<agentengine_land::Scatter>() {
                if let Some(Collider { shape: Shape::Model { name, .. }, .. }) = world.get::<Collider>(id) {
                    scatters.insert(name.as_str(), &scatter.models);
                }
            }
        }
        move |name| {
            let mut hash = blake3::Hasher::new();
            let mut add = |model: &str| {
                let file = model.split_once('#').map_or(model, |(file, _)| file);
                if let Some(found) = self.0.stock.lookup(Kind::Model, file, false)
                    && let Some(blob) = content(&found.assets, &found.paths)
                {
                    hash.update(blob.as_bytes());
                } else {
                    hash.update(&[0]);
                }
            };
            if !crate::ground::is_land(name) {
                add(name);
            } else if let Some(files) = scatters.get(name) {
                for file in files.iter() {
                    add(file);
                }
            }
            *hash.finalize().as_bytes()
        }
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn delivered(&self) -> Vec<String> {
        let revision = Some(self.model_revision());
        self.1.borrow().iter().filter(|(_, when)| **when == revision).map(|(name, _)| name.clone()).collect()
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn inherit_models(&self, game: &mut dyn crate::any::AnyGame, old: &Library) {
        if self.mods().is_none() || old.mods().is_none() {
            return;
        }
        if old.1.borrow().is_empty() {
            self.forget_models();
            return;
        }
        let entries = {
            let before = old.model_sources(game.world());
            let after = self.model_sources(game.world());
            let revision = Some(old.model_revision());
            old.1
                .borrow()
                .iter()
                .map(|(name, when)| (name.clone(), *when == revision && before(name) == after(name)))
                .collect()
        };
        self.retain_models(game, entries);
    }

    /// A stock receiver can also be warm when another installation supplies
    /// the state. Its old records describe the replaced physics.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn forget_models(&self) {
        self.1.borrow_mut().clear();
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn restore_models(&self, game: &mut dyn crate::any::AnyGame, saved: Option<&crate::mods::FileModels>) {
        if saved.is_none() && !self.has_file_mods() {
            return;
        }
        self.restore_snapshot(game, saved.filter(|models| self.mods().is_some() && models.intact()));
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn restore_snapshot(&self, game: &mut dyn crate::any::AnyGame, saved: Option<&crate::mods::FileModels>) {
        let Some(saved) = saved else {
            self.forget_models();
            return;
        };
        let entries = {
            let source = self.model_sources(game.world());
            saved
                .names
                .iter()
                .enumerate()
                .map(|(index, name)| (name.clone(), saved.matches(index, source(name))))
                .chain(saved.pending.iter().map(|name| (name.clone(), false)))
                .collect()
        };
        self.retain_models(game, entries);
    }

    #[cfg(all(feature = "mods", feature = "physics"))]
    fn retain_models(&self, game: &mut dyn crate::any::AnyGame, entries: Vec<(String, bool)>) {
        self.forget_models();
        if entries.is_empty() {
            return;
        }
        let revision = self.model_revision();
        let mut given = self.1.borrow_mut();
        game.visit_mut(&mut |item| {
            if let Some(physics) = item.downcast_ref::<crate::physics::Physics>() {
                for (name, delivered) in &entries {
                    if physics.has_model(name) {
                        given.insert(name.clone(), delivered.then_some(revision));
                    }
                }
            }
        });
    }

    pub fn fault(&self, fault: Fault) {
        self.0.faults.borrow_mut().push(fault);
    }
    pub fn take_faults(&self) -> Vec<Fault> {
        let mut faults = std::mem::take(&mut *self.0.faults.borrow_mut());
        faults.append(&mut lock(&self.0.stock.faults));
        faults
    }

    /// Take over changed files. Not while a recording runs: a clip can decide what comes next.
    pub fn poll(&self) {
        if self.0.looked.get().elapsed() < OFTEN {
            return;
        }
        self.0.looked.set(Instant::now());
        // A game supplied entirely by layers need not have an assets
        // folder when it starts. There is no stock watcher until it exists.
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.0.stock.mods.get().is_some() && matches!(self.0.stock.origin, Origin::Folder) {
            let mut open = lock(&self.0.stock.open);
            if matches!(open.0, State::Absent) && self.0.stock.root.join("assets").is_dir() {
                open.0 = State::Closed;
            }
        }
        let changes = lock(&self.0.stock.open).1.as_ref().map(Watcher::poll).unwrap_or_default();
        changes.into_iter().for_each(|change| self.0.faults.borrow_mut().extend(change.faults));
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if self.0.stock.mods.get().is_some()
            && let Some(live) = self.assets()
        {
            let edition = live.edition();
            if self.0.observed_geometry.replace(Some(edition)) != Some(edition) {
                // Only the owning session can validate and install new cells.
                self.0.pending_geometry.set(true);
            }
        }
        if self.0.stock.has_changed() {
            self.forget();
        }
    }
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn take_geometry_change(&self, retry: bool) -> bool {
        // A rejected edit can have removed the layer masking a stock model.
        // Give that candidate another chance on the next stock publication.
        self.0.pending_geometry.replace(false)
            && (retry
                || self.mods().zip(self.assets()).is_some_and(|(layers, live)| layers.needs_refresh(&live.snapshot())))
    }

    /// A rewind is deliberate. Observe the next publication, without
    /// immediately replacing the restored files with the edition we left.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn resume_watching(&self) {
        self.0.observed_geometry.set(self.assets().map(|live| live.edition()));
    }

    /// The effects or graphs have changed, which are not cooked.
    pub fn refresh(&self) {
        self.forget();
    }
    /// What the watcher does when somebody has saved a file, at once. Whoever polls next takes the change over.
    #[cfg(test)]
    pub(crate) fn cook_now(&self) {
        let stock = &self.0.stock;
        cook(&[Root::new("", stock.root.join("assets"))], &stock.root.join(".x/assets")).unwrap();
        let State::Open(assets) = &lock(&stock.open).0 else { panic!("nobody has asked for a file") };
        assets.refresh().unwrap();
        self.poll_next();
    }

    /// Make the next picture check for changes without a real-time wait.
    #[cfg(test)]
    pub(crate) fn poll_next(&self) {
        self.0.looked.set(Instant::now() - OFTEN);
    }
    /// Look at everything again.
    pub fn reload(&self) {
        let old = std::mem::replace(&mut *lock(&self.0.stock.open), (State::Closed, None));
        drop(old);
        self.forget();
        #[cfg(feature = "mods")]
        if self.mods().is_some() {
            let _ = self.assets();
        }
    }
    fn forget(&self) {
        lock(&self.0.stock.used).names.clear();
        #[cfg(feature = "mods")]
        self.0.mounted.set(self.0.stock.edition.load(std::sync::atomic::Ordering::Acquire));
        self.clear_local();
    }

    /// A second shelf may have cached data from before an authoring reload. In a nested
    /// read, keep the current figure or height map borrowed until the caller returns it.
    fn sync_layers(&self) {
        #[cfg(feature = "mods")]
        if self.0.stock.mods.get().is_some() {
            let edition = self.0.stock.edition.load(std::sync::atomic::Ordering::Acquire);
            if self.0.mounted.get() != edition
                && self.0.figures.try_borrow_mut().is_ok()
                && self.0.heights.try_borrow_mut().is_ok()
            {
                self.0.mounted.set(edition);
                self.clear_local();
            }
        }
    }

    fn clear_local(&self) {
        self.0.textures.borrow_mut().clear();
        self.0.means.borrow_mut().clear();
        *self.0.art.borrow_mut() = None;
        self.0.fonts.borrow_mut().clear();
        self.0.takes.borrow_mut().clear();
        *self.0.figures.borrow_mut() = None;
        self.0.heights.borrow_mut().clear();
        self.0.luts.borrow_mut().clear();
        self.0.version.set(self.0.version.get().wrapping_add(1));
    }

    pub fn model(&self, file: &str) -> Option<Arc<Model>> {
        if file == "mannequin" {
            static OWN: OnceLock<Arc<Model>> = OnceLock::new();
            return Some(OWN.get_or_init(|| Arc::new(animation::mannequin().clone())).clone());
        }
        self.0.stock.find::<Model>(file).map_err(|fault| self.fault(fault)).ok().map(|(_, model)| model)
    }
    pub fn sound(&self, file: &str) -> Result<Arc<Sound>> {
        #[cfg(test)]
        self.0.sound_reads.set(self.0.sound_reads.get() + 1);
        self.0.stock.find::<Sound>(file).map(|(_, sound)| sound)
    }

    #[cfg(test)]
    pub(crate) fn sound_reads(&self) -> usize {
        self.0.sound_reads.get()
    }

    #[cfg(feature = "mods")]
    pub(crate) fn has_file_mods(&self) -> bool {
        self.mods().is_some_and(|layers| layers.active().next().is_some())
    }

    /// Manifest identity and whether a layer supplied the recording. An
    /// alias can reuse live samples without opening the stock file. Keep
    /// watching that name so a later stock edit still invalidates the hit.
    #[cfg(feature = "mods")]
    pub(crate) fn sound_source(&self, name: &str) -> Option<(String, bool)> {
        let Found { assets, paths, stock } = self.0.stock.lookup(Kind::Sound, name, true)?;
        Some((content(&assets, &paths)?, !stock))
    }

    #[cfg(feature = "mods")]
    pub(crate) fn sound_blob(&self, name: &str) -> Option<String> {
        self.sound_source(name).map(|(blob, _)| blob)
    }

    /// Whether a name stands for a file with a sound, or for several.
    pub fn is_sound(&self, name: &str) -> bool {
        self.0.stock.lookup(Kind::Sound, name, true).is_some_and(|found| !found.paths.is_empty())
    }
    fn take_number(name: &str, path: &str) -> Option<u32> {
        let (stem, _) = path.rsplit_once('.')?;
        let (own, number) = stem.rsplit_once('-')?;
        let fits = own.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'));
        number.parse::<u32>().ok().filter(|_| fits)
    }

    /// Within a score, prefer its own folder on the first layer supplying
    /// either name. A neighbour in a lower layer cannot qualify a higher hit.
    pub(crate) fn sound_beside(&self, beside: &str, _name: &str, _direct: impl FnOnce() -> bool) -> bool {
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            for assets in layers.assets() {
                if !assets.named(Kind::Sound, beside).is_empty() {
                    return true;
                }
                let mut found = !assets.named(Kind::Sound, _name).is_empty();
                if !_name.contains('.') {
                    for path in assets.list(Kind::Sound, "") {
                        if Self::take_number(beside, &path).is_some() {
                            return true;
                        }
                        found |= Self::take_number(_name, &path).is_some();
                    }
                }
                if found {
                    return false;
                }
            }
            if layers.active().next().is_some() && !_direct() && !self.takes(beside).is_empty() {
                return true;
            }
        }
        self.is_sound(beside)
    }

    /// The files `hit-1.ogg`, `hit-2.ogg` and so on for `hit`, by their numbers. A folder in the name has to fit.
    pub fn takes(&self, name: &str) -> Rc<[String]> {
        self.sync_layers();
        if let Some(known) = self.0.takes.borrow().get(name) {
            return known.clone();
        }
        let mut found = Vec::new();
        if !name.is_empty() && !name.contains('.') {
            let variants = |assets: &Assets| {
                let mut list: Vec<_> = assets
                    .list(Kind::Sound, "")
                    .into_iter()
                    .filter_map(|path| Some((Self::take_number(name, &path)?, path)))
                    .collect();
                list.sort();
                list
            };
            // Stop on the first layer with either form. A direct recording
            // leaves the list empty so the caller uses the name itself.
            #[cfg(feature = "mods")]
            let supplied = self.mods().and_then(|layers| {
                layers.assets().find_map(|assets| {
                    let list = variants(assets);
                    (!list.is_empty() || !assets.named(Kind::Sound, name).is_empty()).then_some(list)
                })
            });
            #[cfg(not(feature = "mods"))]
            let supplied = None;
            if let Some(list) = supplied {
                found = list;
            } else if let Some(assets) = self.0.stock.assets() {
                let edition = assets.edition();
                found = variants(&assets);
                // The files themselves are watched once somebody plays them. This one is not there yet.
                let next = format!("{name}-{}", found.last().map_or(1, |(number, _)| number.saturating_add(1)));
                self.0.stock.note(edition, Kind::Sound, &next, None);
            }
        }
        let found: Rc<[String]> = found.into_iter().map(|(_, path)| path).collect();
        self.0.takes.borrow_mut().insert(name.into(), found.clone());
        found
    }

    /// `checker`, `grid`, `dots` or a file. A missing one is white.
    pub fn texture(&self, file: &str) -> Texture {
        self.sync_layers();
        if file.starts_with(crate::saves::PREFIX) {
            let saved = self.0.saved.borrow().get(file).cloned();
            return saved
                .and_then(|shown| shown.texture().map_err(|fault| self.fault(fault)).ok())
                .unwrap_or(Texture::White);
        }
        if let Some(known) = self.0.textures.borrow().get(file) {
            return known.clone().unwrap_or(Texture::White);
        }
        let (name, dyes) = crate::dye::read(file).unwrap_or((file, Vec::new()));
        let find = || self.0.stock.find::<Stored>(name).and_then(|(path, stored)| convert(&path, &stored, &dyes));
        let made = own(name).unwrap_or_else(find);
        let made = made.map_err(|fault| self.fault(fault)).ok();
        self.0.textures.borrow_mut().insert(file.into(), made.clone());
        made.unwrap_or(Texture::White)
    }

    /// The ground tints the grass every frame. Fetch and decode its last mip only once per file version.
    pub(crate) fn mean(&self, file: &str) -> Color {
        self.sync_layers();
        if let Some(&known) = self.0.means.borrow().get(file) {
            return known;
        }
        let color = crate::materials::mean(file, self);
        self.0.means.borrow_mut().insert(file.into(), color);
        color
    }

    /// A table of colors, from a `.cube` file.
    pub fn lut(&self, file: &str) -> Lut {
        self.sync_layers();
        if let Some(known) = self.0.luts.borrow().get(file) {
            return known.clone();
        }
        let made = self.0.stock.find::<Numbers>(file).and_then(|(path, table)| crate::textures::lut(&path, &table));
        let made = made.map_err(|fault| self.fault(fault)).ok();
        self.0.luts.borrow_mut().insert(file.into(), made.clone());
        made
    }

    /// Why there is no such texture, if there is none. It is not remembered, for a look at files that nobody shows.
    pub(crate) fn lacks_texture(&self, file: &str) -> Option<Fault> {
        let name = crate::dye::read(file).map_or(file, |(name, _)| name);
        match own(name) {
            Some(own) => own.err(),
            None => self.0.stock.find::<Stored>(name).err(),
        }
    }

    /// The pictures of saved games that a page can show now.
    pub(crate) fn show_saved(&self, pictures: BTreeMap<String, crate::saves::Shown>) {
        *self.0.saved.borrow_mut() = pictures;
    }

    /// Those of `assets/materials`.
    pub(crate) fn materials(&self) -> Rc<Materials> {
        let version = self.version();
        let (when, previous) = self.0.materials.borrow().clone();
        if when == Some(version) {
            return previous;
        }
        let texts = self.texts(crate::materials::FOLDER).map_err(|fault| self.fault(fault)).unwrap_or_default();
        let materials = Rc::new(Materials::read(texts, &previous));
        *self.0.materials.borrow_mut() = (Some(version), materials.clone());
        materials
    }

    /// What remembers the land of all worlds that use these files.
    pub(crate) fn land(&self) -> std::cell::RefMut<'_, agentengine_land::Store> {
        self.0.land.borrow_mut()
    }
    pub(crate) fn heights(&self) -> std::cell::RefMut<'_, BTreeMap<String, crate::ground::Heights>> {
        self.sync_layers();
        self.0.heights.borrow_mut()
    }

    /// The images of sprites with their sheets.
    pub fn art(&self) -> Arc<Art> {
        self.sync_layers();
        let mut art = self.0.art.borrow_mut();
        art.get_or_insert_with(|| Arc::new(Art::new(Sheets(self.0.stock.clone())))).clone()
    }
    /// Around the head of a model as it rests, if it has such a bone.
    pub fn head(&self, model: &str) -> Option<agentengine_core::Aabb> {
        self.sync_layers();
        self.0.figures.borrow().as_ref()?.head(model, self)
    }
    /// The models and graphs of animators. See [`prepare`](Self::prepare).
    pub fn figures(&self) -> Ref<'_, animation::Library> {
        self.sync_layers();
        if self.0.figures.borrow().is_none() {
            *self.0.figures.borrow_mut() = Some(Figures::default());
        }
        Ref::map(self.0.figures.borrow(), |figures| {
            static NONE: OnceLock<animation::Library> = OnceLock::new();
            figures.as_ref().map_or_else(|| NONE.get_or_init(animation::Library::new), |figures| &figures.library)
        })
    }

    /// The same with whatever has come into the world since the last tick, so that an answer about a figure does not
    /// depend on whether its model was seen before.
    pub fn figures_of(&self, world: &World) -> Ref<'_, animation::Library> {
        self.sync_layers();
        self.0.figures.borrow_mut().get_or_insert_with(Figures::default).prepare(world, self);
        self.figures()
    }

    /// Load the models, graphs and fonts that the world names.
    pub fn prepare(&self, world: &World) {
        self.sync_layers();
        if world.first::<animation::Animator>().is_some() {
            let mut figures = self.0.figures.borrow_mut();
            figures.get_or_insert_with(Figures::default).prepare(world, self);
        }
        for (_, text) in world.all::<Text2>().filter(|(_, text)| !text.font.is_empty()) {
            if self.0.fonts.borrow_mut().insert(text.font.clone()) {
                let found = self.0.stock.find::<agentengine_assets::Font>(&text.font);
                let added = found.and_then(|(_, font)| self.art().add_font(&text.font, font.data.clone()));
                added.unwrap_or_else(|fault| self.fault(fault));
            }
        }
    }

    pub(crate) fn find<T: Asset>(&self, name: &str) -> Result<(String, Arc<T>)> {
        self.0.stock.find(name)
    }
    /// The path that a name stands for, if it is that of one file.
    pub(crate) fn path(&self, kind: Kind, name: &str) -> Option<String> {
        let mut paths = self.0.stock.lookup(kind, name, false)?.paths;
        paths.pop().filter(|_| paths.is_empty())
    }
    /// Side files stay with their owner. Watch the stock page directory even when
    /// the model bytes do not change, as when a cook enables or disables paging.
    pub(crate) fn asset_path(&self, kind: Kind, name: &str) -> Option<(Assets, String)> {
        let Found { assets, mut paths, stock } = self.0.stock.lookup(kind, name, false)?;
        let path = paths.pop().filter(|_| paths.is_empty())?;
        if stock && kind == Kind::Model {
            self.0.stock.named(&assets, Kind::Pieces, &Pieces::path(&path));
        }
        Some((assets, path))
    }
    /// Exact file identity for derived content. The visible owner wins even if a stock
    /// asset at the same path was already cooked into an exported cache.
    pub(crate) fn asset_blob(&self, kind: Kind, path: &str) -> Option<String> {
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            for assets in layers.assets() {
                if assets.contains(path) && assets.named(kind, path).iter().any(|name| name == path) {
                    return assets.blob(path);
                }
            }
        }
        self.0.stock.assets_for(kind)?.blob(path)
    }

    pub(crate) fn assets(&self) -> Option<Assets> {
        self.0.stock.assets()
    }
    pub(crate) fn list(&self, kind: Kind, prefix: &str) -> Vec<String> {
        let stock = self.0.stock.assets_for(kind).map(|assets| assets.list(kind, prefix)).unwrap_or_default();
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            let mut paths: BTreeSet<String> = stock.into_iter().collect();
            if kind == Kind::Text {
                paths.retain(|path| !layers.watched(path));
                paths.extend(layers.all_texts().filter(|(key, _)| key.starts_with(prefix)).map(|(key, _)| key.clone()));
            } else {
                paths.extend(layers.assets().flat_map(|a| a.list(kind, prefix)));
            }
            return paths.into_iter().collect();
        }
        stock
    }
    pub(crate) fn origin(&self) -> Result<Origin> {
        self.0.stock.origin()
    }
    /// All TOML files in a folder below `assets`: the name without folder and ending, the path, and the text. They
    /// are read directly during development, except in a live room where the cooked contents must agree.
    pub fn texts(&self, folder: &str) -> Result<Vec<(String, String, String)>> {
        self.texts_with(folder, "toml")
    }
    /// The same for files with another ending.
    pub fn texts_with(&self, folder: &str, ending: &str) -> Result<Vec<(String, String, String)>> {
        let ending = format!(".{ending}");
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            let mut texts = BTreeMap::new();
            if !layers.watches(folder, &ending[1..]) {
                for (name, path, text) in self.stock_texts(folder, &ending)? {
                    if !layers.watched(&path) {
                        texts.insert(path, (name, text));
                    }
                }
            }
            let prefix = format!("{folder}/");
            let drafts = lock(&self.0.stock.drafts);
            for (path, text) in layers.all_texts() {
                if let Some(name) = path.strip_prefix(&prefix).and_then(|rest| rest.strip_suffix(&ending)) {
                    texts.insert(path.clone(), (name.to_owned(), drafts.get(path).unwrap_or(text).clone()));
                }
            }
            return Ok(texts.into_iter().map(|(path, (name, text))| (name, path, text)).collect());
        }
        self.stock_texts(folder, &ending)
    }

    pub(crate) fn stock_texts(&self, folder: &str, ending: &str) -> Result<Vec<(String, String, String)>> {
        let name = |path: &str| path[folder.len() + 1..].trim_end_matches(ending).to_owned();
        if let Origin::Cooked(assets) = self.origin()? {
            let Some(assets) = assets else { return Ok(Vec::new()) };
            let all = assets.list(Kind::Text, &format!("{folder}/")).into_iter().filter(|path| path.ends_with(ending));
            return all.map(|path| Ok((name(&path), path.clone(), assets.get::<Text>(&path)?.0.clone()))).collect();
        }
        let mut found = Vec::new();
        let assets = self.0.stock.root.join("assets");
        walk(&assets.join(folder), 8, &ending[1..], &mut |file, _| {
            let Ok(path) = file.strip_prefix(&assets) else { return };
            let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
            found.push((parts.join("/"), file.to_owned()));
        });
        found.sort();
        let drafts = lock(&self.0.stock.drafts);
        let read = |(path, file): (String, PathBuf)| {
            if let Some(draft) = drafts.get(&path) {
                return Ok((name(&path), path, draft.clone()));
            }
            let text = std::fs::read_to_string(&file).map_err(|e| Fault::from(e).at(format!("assets/{path}"), 0))?;
            Ok((name(&path), path, text))
        };
        found.into_iter().map(read).collect()
    }

    /// Use another text than the file has, until the file is written or `None` comes. [`refresh`](Self::refresh) shows it.
    pub fn draft(&self, path: &str, text: Option<String>) {
        let mut drafts = lock(&self.0.stock.drafts);
        match text {
            Some(text) => drop(drafts.insert(path.to_owned(), text)),
            None => drop(drafts.remove(path)),
        }
    }
    /// The files below `assets` that [`draft`](Self::draft) can stand for: everything in TOML that is no scene.
    pub fn drafts(&self) -> Vec<String> {
        let mut found = Vec::new();
        if cfg!(feature = "packaged") || matches!(self.0.stock.origin, Origin::Cooked(_)) {
            return found;
        }
        let assets = self.0.stock.root.join("assets");
        let folders = [crate::effects::FOLDER, crate::figures::FOLDER, crate::sound::MUSIC, crate::ground::FOLDER];
        walk(&assets, 8, "toml", &mut |file, _| {
            let Ok(path) = file.strip_prefix(&assets) else { return };
            let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
            // Beside an image are its clips.
            let sheet = ["png", "jpg", "ktx2"].iter().any(|ending| file.with_extension(ending).is_file());
            if sheet || parts.len() > 1 && folders.contains(&&*parts[0]) {
                found.push(parts.join("/"));
            }
        });
        #[cfg(feature = "mods")]
        if let Some(layers) = self.mods() {
            found.retain(|path| !layers.watched(path));
            found.extend(layers.all_texts().filter(|(path, _)| path.ends_with(".toml")).map(|(path, _)| path.clone()));
        }
        found.sort();
        found.dedup();
        found
    }
}

/// What a file of these folders says, or all that is wrong in it.
pub use agentengine_world::read_file as read;

/// Every file with this ending in a folder and those below.
pub fn walk(folder: &Path, depth: usize, ending: &str, visit: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    for item in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, Ok(data)) = (item.path(), item.metadata()) else { continue };
        if data.is_dir() && depth > 0 {
            walk(&path, depth - 1, ending, visit);
        } else if path.extension().is_some_and(|own| own == ending) {
            visit(&path, &data);
        }
    }
}

/// `assets.pack` of a program for players. It is opened once, for the scenes and for everything else.
pub fn pack() -> Result<Option<Assets>> {
    static PACK: OnceLock<Result<Option<Assets>>> = OnceLock::new();
    let open = || {
        let pack = crate::args::beside().map(|folder| folder.join("assets.pack")).filter(|pack| pack.is_file());
        pack.map(Assets::open).transpose()
    };
    PACK.get_or_init(open).clone()
}

#[test]
fn a_missing_file_is_told_and_the_patterns_need_none() {
    let folder = tempfile::tempdir().unwrap();
    let library = Library::new(folder.path().to_owned());
    for name in ["checker", "grid", "dots"] {
        assert_eq!(library.texture(name).size(), [256, 256]);
    }
    assert!(library.take_faults().is_empty());
    assert!(matches!(library.texture("wood.png"), Texture::White));
    library.texture("wood.png");
    let faults = library.take_faults();
    assert_eq!((faults.len(), faults[0].file.as_str()), (1, "assets/wood.png"));
}

#[test]
fn a_name_stands_for_all_its_numbers() {
    let folder = tempfile::tempdir().unwrap();
    let wav = |file: &str| {
        let path = folder.path().join("assets").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, crate::sound::wav(8000, &[0; 80])).unwrap();
    };
    ["a/hit-1.wav", "a/hit-10.wav", "a/hit-2.wav", "a/hit.wav", "a/white-1.wav", "hit-x.wav"].into_iter().for_each(wav);
    wav("deep/b/hop-1.wav");
    let library = Library::new(folder.path().to_owned());
    assert_eq!(*library.takes("b/hop"), ["deep/b/hop-1.wav"]);
    library.0.looked.set(Instant::now() - OFTEN);
    library.poll();
    assert_eq!(library.version(), 0, "nothing has changed");
    assert_eq!(*library.takes("hit"), ["a/hit-1.wav", "a/hit-2.wav", "a/hit-10.wav"]);
    assert_eq!(library.takes("a/hit").len(), 3);
    assert!(library.takes("b/hit").is_empty() && library.takes("hit.wav").is_empty() && library.takes("it").is_empty());
}

/// Texts, because they cook fast. `poll` answers as it does ten times a second.
#[test]
fn a_change_counts_only_for_a_name_that_means_something_else_now() {
    let folder = tempfile::tempdir().unwrap();
    let place = |file: &str| folder.path().join("assets").join(file);
    let write = |file: &str, text: &str| {
        std::fs::create_dir_all(place(file).parent().unwrap()).unwrap();
        std::fs::write(place(file), text).unwrap();
    };
    write("a/fox.json", "1");
    write("a/other.json", "1");
    // Without the watcher, which on a busy computer takes its time.
    let (roots, out) = (vec![Root::new("", folder.path().join("assets"))], folder.path().join("cooked"));
    let make = || cook(&roots, &out).unwrap();
    make();
    let (library, assets) = (Library::new(folder.path().to_owned()), Assets::open(&out).unwrap());
    lock(&library.0.stock.open).0 = State::Open(assets.clone());
    let find = |name: &str| library.find::<Text>(name).map(|(path, text)| (path, text.0.clone()));
    let poll = || {
        library.0.looked.set(Instant::now() - OFTEN);
        library.poll();
        library.version()
    };
    let after = |change: &dyn Fn()| {
        change();
        make();
        assets.refresh().unwrap();
        poll()
    };
    assert_eq!(find("fox").unwrap(), ("a/fox.json".into(), "1".into()));
    assert!(find("wolf").is_err());
    assert_eq!(poll(), 0);
    assert_eq!(lock(&library.0.stock.used).checked, Some(assets.edition()), "nobody looks at the names again");
    // Nobody has asked for that one.
    assert_eq!(after(&|| write("a/other.json", "22")), 0);
    assert_eq!(after(&|| write("a/fox.json", "22")), 1);
    assert_eq!((find("fox").unwrap().1, find("wolf").is_err()), ("22".into(), true));
    // Missing, and then there.
    assert_eq!(after(&|| write("b/wolf.json", "3")), 2);
    assert_eq!((find("wolf").unwrap().0, find("fox").is_ok()), ("b/wolf.json".into(), true));
    // One, and then two.
    assert_eq!(after(&|| write("b/fox.json", "4")), 3);
    let fault = find("fox").unwrap_err();
    assert_eq!(fault.cause, "`fox` is the name of several files");
    assert_eq!(fault.fix, "write the whole path of one of them: a/fox.json, b/fox.json");
    assert_eq!(find("b/fox").unwrap().1, "4");
    assert_eq!(after(&|| std::fs::remove_file(place("a/fox.json")).unwrap()), 4);
    assert_eq!(find("fox").unwrap().0, "b/fox.json");
    assert_eq!(after(&|| std::fs::remove_file(place("b/fox.json")).unwrap()), 5);
    assert!(find("fox").is_err());
    // A name that was asked for after the last look, with files that have changed since.
    assert_eq!(after(&|| write("a/other.json", "333")), 5);
    library.0.stock.note(assets.edition() - 1, Kind::Text, "other", None);
    assert_eq!(poll(), 6);
}
