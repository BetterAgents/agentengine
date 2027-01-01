//! The files below `assets`, and what the engine makes by itself. The state and the pictures share it.
use crate::figures::Figures;
use crate::functions::Functions;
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

/// Its name, its path below the assets, and what it says.
type TextFile = (String, String, String);

/// The models that the physics of a game has, and the version of the files at that time.
#[cfg(feature = "physics")]
type Given = Rc<RefCell<BTreeMap<String, u32>>>;

struct Shelf {
    /// For [`Library::lacks`].
    lacks: RefCell<crate::hints::Lacks>,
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
    figures: RefCell<Option<Figures>>,
    /// The graphs that the skins were prepared for, also when a cell brings a figure after an edit.
    graphs: RefCell<Option<Rc<[TextFile]>>>,
    looked: Cell<Instant>,
    /// How many states were begun with it.
    began: Cell<u32>,
    /// Land that was made, and the pictures of heights behind it.
    land: RefCell<agentengine_land::Store>,
    heights: RefCell<BTreeMap<String, crate::ground::Heights>>,
    /// The pictures that the game paints itself.
    papers: RefCell<crate::paint::Papers>,
    /// The meshes that components describe.
    made: RefCell<crate::made::Store>,
    /// See [`Library::solid`].
    #[cfg(all(feature = "mods", feature = "physics"))]
    solids: RefCell<BTreeMap<String, Arc<crate::mods::Solid>>>,
    #[cfg(all(feature = "mods", feature = "physics"))]
    meshes: RefCell<crate::mods::Meshes>,
    luts: RefCell<BTreeMap<String, Lut>>,
    /// The materials with a name, and the version of the files that they were read from.
    materials: RefCell<(Option<u32>, Rc<Materials>)>,
    /// The renderer has compiled these, so only [`Library::reload`] makes them anew.
    functions: RefCell<Option<Arc<Functions>>>,
    /// Those of the game alone.
    stock_functions: RefCell<Option<Arc<Functions>>>,
    /// Of the triangles that the physics got from the files, as long as mods are active.
    #[cfg(all(feature = "mods", feature = "physics"))]
    handed: RefCell<BTreeMap<String, u64>>,
    /// The model files whose triangles the game has replaced with its own meanwhile.
    own_models: RefCell<BTreeSet<String>>,
}

/// The number of a file that is one of several for the same sound.
fn take(name: &str, path: &str) -> Option<u32> {
    let (own, number) = path.rsplit_once('.')?.0.rsplit_once('-')?;
    let fits = own.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'));
    number.parse().ok().filter(|_| fits)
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

/// The files that somebody knows, for [`Library::changed_since`]. Two libraries can have the same version.
#[derive(Default)]
pub(crate) struct SeenFiles {
    stock: std::sync::Weak<Stock>,
    version: u32,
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
        self.find_from(name).map(|(path, asset, _)| (path, asset))
    }
    /// The same, and whether it is a file of the game and not of a mod.
    fn find_from<T: Asset>(&self, name: &str) -> Result<(String, Arc<T>, bool)> {
        let Found { assets, paths: alike, stock } =
            self.lookup(T::KIND, name, true).ok_or_else(|| self.missing(name))?;
        match &alike[..] {
            [path] => Ok((path.clone(), assets.get(path)?, stock)),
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
            Err(_) if path.starts_with(crate::paint::PREFIX) => Err(Fault::new(format!(
                "`{path}` is painted for the things of a scene in space, and no sprite can show it"
            ))
            .fix("draw it at its place with `frame.over()` in `draw`")),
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

    /// The game shows what the files of the game and of its mods give together, which nobody can write back. `file` is
    /// empty for all of them.
    #[cfg(feature = "mods")]
    pub(crate) fn allow_stock_edit(&self, file: &str) -> Result<()> {
        let Some(layers) = self.mods() else { return Ok(()) };
        let own = layers.setters(file);
        let cause = if own.is_empty() {
            let all: Vec<_> = layers.active().map(|one| one.manifest.name.as_str()).collect();
            format!("the mods `{}` are on", all.join("`, `"))
        } else {
            format!("`{file}` has values of the mods `{}`", own.join("`, `"))
        };
        Err(Fault::new(cause).fix("edit the files of the mod, or switch it off before you edit those of the game"))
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
            figures: RefCell::default(),
            graphs: RefCell::default(),
            looked: Cell::new(Instant::now()),
            began: Cell::new(0),
            land: RefCell::new(land),
            heights: RefCell::default(),
            papers: RefCell::default(),
            made: RefCell::default(),
            #[cfg(all(feature = "mods", feature = "physics"))]
            solids: RefCell::default(),
            #[cfg(all(feature = "mods", feature = "physics"))]
            meshes: RefCell::default(),
            luts: RefCell::default(),
            materials: RefCell::default(),
            functions: RefCell::default(),
            stock_functions: RefCell::default(),
            #[cfg(all(feature = "mods", feature = "physics"))]
            handed: RefCell::default(),
            own_models: RefCell::default(),
            lacks: RefCell::default(),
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
    /// Whether other files count than when this was last asked with the same memory.
    pub(crate) fn changed_since(&self, seen: &mut SeenFiles) -> bool {
        let version = self.version();
        if seen.version == version && seen.stock.as_ptr() == Arc::as_ptr(&self.0.stock) {
            return false;
        }
        *seen = SeenFiles { stock: Arc::downgrade(&self.0.stock), version };
        true
    }
    pub fn version(&self) -> u32 {
        self.sync_layers();
        self.0.version.get()
    }
    #[cfg(feature = "physics")]
    pub(crate) fn shapes(&self) -> &crate::physics::ModelShapes {
        &self.0.stock.shapes
    }
    /// Whether the physics has got a model as it is now.
    #[cfg(feature = "physics")]
    pub fn gave(&self, model: &str) -> bool {
        self.1.borrow().get(model) == Some(&self.version())
    }
    #[cfg(feature = "physics")]
    pub fn give(&self, model: &str) {
        self.1.borrow_mut().insert(model.into(), self.version());
    }
    /// The physics has these no more.
    #[cfg(feature = "physics")]
    pub(crate) fn take_back(&self, is_old: impl Fn(&str) -> bool) {
        self.1.borrow_mut().retain(|name, _| !is_old(name));
    }
    /// The same for the triangles of a file. Their hash tells later whether the game has put its own there.
    #[cfg(feature = "physics")]
    pub(crate) fn hand(&self, model: &str, _hash: Option<u64>) {
        #[cfg(feature = "mods")]
        if self.0.stock.mods.get().is_some()
            && let Some(hash) = _hash
        {
            self.0.handed.borrow_mut().insert(model.into(), hash);
        }
        self.give(model);
    }
    /// The next step gives the physics all models anew.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn forget_models(&self) {
        self.1.borrow_mut().clear();
    }
    /// A game can put its own triangles under the name of a model file. With mods they are gone after a load or a
    /// replay, so tell it once.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn notice_own(&self, model: &str, physics: &crate::physics::Physics) {
        if self.0.stock.mods.get().is_none() {
            return;
        }
        let handed = self.0.handed.borrow().get(model).copied();
        if handed.is_some()
            && handed != physics.model_hash(model)
            && self.0.own_models.borrow_mut().insert(model.into())
        {
            self.fault(crate::recording::own_triangles(model));
        }
    }
    /// The names that [`notice_own`](Self::notice_own) has told of. None without mods.
    pub(crate) fn own_models(&self) -> Vec<String> {
        self.0.own_models.borrow().iter().cloned().collect()
    }

    /// What the hints know of figures with recordings.
    pub(crate) fn lacks(&self) -> std::cell::RefMut<'_, crate::hints::Lacks> {
        self.0.lacks.borrow_mut()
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
        *self.0.functions.borrow_mut() = None;
        let before = self.0.stock_functions.borrow_mut().take();
        if let Some(before) = before {
            let read = Functions::read(&self.0.stock.root, Some(&before));
            *self.0.stock_functions.borrow_mut() = Some(read.into());
        }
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
        self.0.papers.borrow_mut().clear();
        self.0.means.borrow_mut().clear();
        *self.0.art.borrow_mut() = None;
        self.0.fonts.borrow_mut().clear();
        self.0.takes.borrow_mut().clear();
        *self.0.figures.borrow_mut() = None;
        *self.0.graphs.borrow_mut() = None;
        self.0.heights.borrow_mut().clear();
        #[cfg(all(feature = "mods", feature = "physics"))]
        self.0.solids.borrow_mut().clear();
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
        self.0.stock.find::<Sound>(file).map(|(_, sound)| sound)
    }

    /// What tells the content of a sound from that of any other. It is watched like the file itself.
    pub(crate) fn sound_blob(&self, name: &str) -> Option<String> {
        let found = self.0.stock.lookup(Kind::Sound, name, true)?;
        content(&found.assets, &found.paths)
    }

    /// The same asset names at the same revision can mean different files after a change of library.
    pub(crate) fn same_shelf(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// A recorded or baked response, with the same name resolution and edit tracking as a sound.
    pub(crate) fn echo(&self, name: &str) -> Result<Arc<agentengine_assets::Echo>> {
        self.find::<agentengine_assets::Echo>(name).map(|(_, echo)| echo).map_err(|mut fault| {
            if fault.file == format!("assets/{name}") {
                let known = self.list(Kind::Echo, "echo/");
                let names = known.iter().filter_map(|path| path.strip_prefix("echo/")?.rsplit_once('.').map(|p| p.0));
                let near = closest(name, names);
                let other = self.path(Kind::Sound, name).filter(|path| path.starts_with("echo/"));
                fault.fix = if let Some(path) = other {
                    fault.cause = format!("assets/{path} is no WAV");
                    let stem = path.rsplit_once('.').map_or(&*path, |parts| parts.0);
                    format!("the echo of a room has to be one: save the recording as assets/{stem}.wav")
                } else if near.is_empty() {
                    "put the recording of a place into assets/echo, such as assets/echo/church.wav for `church`".into()
                } else {
                    near
                };
            }
            Fault { cause: format!("room response `{name}`: {}", fault.cause), ..fault }
        })
    }

    /// Whether a name stands for a file with a sound, or for several.
    pub fn is_sound(&self, name: &str) -> bool {
        self.0.stock.lookup(Kind::Sound, name, true).is_some_and(|found| !found.paths.is_empty())
    }
    /// Whether somebody can play this, for a name that a mod has made up. Only one that is known is remembered.
    #[cfg(feature = "mods")]
    pub(crate) fn plays(&self, name: &str) -> bool {
        if self.0.takes.borrow().get(name).is_some_and(|takes| !takes.is_empty()) {
            return true;
        }
        let made = crate::sound::SOUNDS.iter().chain(&crate::sound::LOOPS).any(|(own, _)| *own == name);
        let known = made || self.0.stock.lookup(Kind::Sound, name, false).is_some_and(|found| !found.paths.is_empty());
        if known || name.is_empty() || name.contains('.') {
            return known;
        }
        let has_takes = |assets: &Assets| assets.list(Kind::Sound, "").iter().any(|path| take(name, path).is_some());
        let layers = self.mods();
        let known = layers.iter().flat_map(|layers| layers.assets()).any(has_takes)
            || self.0.stock.assets().is_some_and(|assets| has_takes(&assets));
        known && !self.takes(name).is_empty()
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
                let all = assets.list(Kind::Sound, "").into_iter();
                let mut list: Vec<_> = all.filter_map(|path| Some((take(name, &path)?, path))).collect();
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
        if let Some(name) = file.strip_prefix(crate::paint::PREFIX) {
            return self.papers().texture(name);
        }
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
        // Another one in a moment, and this is for what lasts.
        if file.starts_with(crate::paint::PREFIX) {
            return Color::rgb(0.5, 0.5, 0.5);
        }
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

    pub(crate) fn papers(&self) -> std::cell::RefMut<'_, crate::paint::Papers> {
        self.0.papers.borrow_mut()
    }

    /// Why there is no such texture, if there is none. It is not remembered, for a look at files that nobody shows.
    pub(crate) fn lacks_texture(&self, file: &str) -> Option<Fault> {
        // Only a picture of the game tells whether it paints this one.
        if file.starts_with(crate::paint::PREFIX) {
            return None;
        }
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

    /// Those of `shaders`, and over them those of the mods that were there when somebody first asked.
    pub(crate) fn functions(&self) -> Arc<Functions> {
        let all = || -> Arc<Functions> {
            #[cfg(feature = "mods")]
            if let Some(layers) = self.mods() {
                return self.stock_functions().with(&self.0.stock.root, layers.functions()).into();
            }
            self.stock_functions()
        };
        self.0.functions.borrow_mut().get_or_insert_with(all).clone()
    }
    /// A copy of the game draws with the programs that the renderer has already, whatever the files say by now.
    #[cfg(feature = "mods")]
    pub(crate) fn share_functions(&self, other: &Self) {
        self.0.functions.borrow_mut().clone_from(&other.0.functions.borrow());
        self.0.stock_functions.borrow_mut().clone_from(&other.0.stock_functions.borrow());
    }
    pub(crate) fn stock_functions(&self) -> Arc<Functions> {
        let read = || Functions::read(&self.0.stock.root, None).into();
        self.0.stock_functions.borrow_mut().get_or_insert_with(read).clone()
    }

    /// What remembers the land of all worlds that use these files.
    pub(crate) fn land(&self) -> std::cell::RefMut<'_, agentengine_land::Store> {
        self.0.land.borrow_mut()
    }
    /// The meshes that components describe. See [`crate::made`].
    pub(crate) fn made(&self) -> std::cell::RefMut<'_, crate::made::Store> {
        self.0.made.borrow_mut()
    }
    /// What bodies touch of a model.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn solid(&self, model: &str) -> Arc<crate::mods::Solid> {
        self.sync_layers();
        if let Some(known) = self.0.solids.borrow().get(model) {
            return known.clone();
        }
        let made = Arc::new(crate::mods::Solid::of(crate::bodies::triangles(model, self)));
        self.0.solids.borrow_mut().insert(model.to_owned(), made.clone());
        made
    }
    /// The same of a mesh that is in no file.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn mesh(&self, points: &[agentengine_core::Vec3], triangles: &[[u32; 3]]) -> Arc<crate::mods::Solid> {
        self.0.meshes.borrow_mut().get(points, triangles)
    }
    /// Forget meshes that nobody has asked for in a while.
    #[cfg(all(feature = "mods", feature = "physics"))]
    pub(crate) fn turn_meshes(&self) {
        self.0.meshes.borrow_mut().turn();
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

    /// A recording and its keys share the visible edition of the models and graphs.
    pub(crate) fn prepare_mouth(&self, line: &str) -> Option<u64> {
        self.sync_layers();
        let mut figures = self.0.figures.borrow_mut();
        crate::speak::load(self, figures.get_or_insert_with(Figures::default), line)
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
                let found = self.0.stock.find_from::<agentengine_assets::Font>(&text.font);
                let added = found.and_then(|(_, font, stock)| match stock {
                    true => self.art().add_font(&text.font, font.data.clone()),
                    // C code never reads a file of a stranger.
                    false => self.art().add_untrusted_font(&text.font, &font.data),
                });
                added.unwrap_or_else(|fault| self.fault(fault));
            }
        }
    }

    pub(crate) fn find<T: Asset>(&self, name: &str) -> Result<(String, Arc<T>)> {
        self.0.stock.find(name)
    }
    pub(crate) fn folder(&self) -> &Path {
        &self.0.stock.root
    }
    /// A font, and whether it came with the game. C code must never read one of a stranger.
    pub(crate) fn font(&self, name: &str) -> Result<(Arc<agentengine_assets::Font>, bool)> {
        self.0.stock.find_from(name).map(|(_, font, stock)| (font, stock))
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
    /// Read a text from the same edition and drafts that supply the pictures.
    pub(crate) fn text(&self, path: &str) -> Result<Option<String>> {
        Sheets(self.0.stock.clone()).text(path)
    }
    /// The file that an asset was cooked from, as a fault names it, and what tells its content. Only the author has the
    /// original bytes. Never compare a recording with its cooked or packed form.
    pub(crate) fn source_hash(&self, kind: Kind, path: &str) -> Result<Option<(String, String)>> {
        if !matches!(self.origin()?, Origin::Folder)
            || self.path(kind, path).as_deref() != Some(path)
            || Path::new(path).components().any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Ok(None);
        }
        let (root, name) = (&self.0.stock.root, format!("assets/{path}"));
        #[cfg(feature = "mods")]
        let name = match self.mods().and_then(|layers| layers.source(kind, path)) {
            Some(Some(file)) => file.strip_prefix(root).unwrap_or(&file).display().to_string().replace('\\', "/"),
            Some(None) => return Ok(None),
            None => name,
        };
        let hash = std::fs::File::open(root.join(&name)).and_then(agentengine_assets::source_hash);
        let hash = hash.map_err(|e| Fault::from(e).at(&*name, 0).fix("restore the file or check its permissions"))?;
        Ok(Some((name, hash)))
    }
    pub(crate) fn origin(&self) -> Result<Origin> {
        self.0.stock.origin()
    }
    /// All TOML files in a folder below `assets`: the name without folder and ending, the path, and the text. They
    /// are read directly during development, except in a live room where the cooked contents must agree.
    pub fn texts(&self, folder: &str) -> Result<Vec<(String, String, String)>> {
        self.texts_with(folder, "toml")
    }
    /// The graphs of the game. They stay as they were read until the library takes over changes.
    pub(crate) fn graphs(&self) -> Result<Rc<[TextFile]>> {
        if let Some(graphs) = &*self.0.graphs.borrow() {
            return Ok(graphs.clone());
        }
        let graphs: Rc<[TextFile]> = self.texts(crate::figures::FOLDER)?.into();
        *self.0.graphs.borrow_mut() = Some(graphs.clone());
        Ok(graphs)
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
