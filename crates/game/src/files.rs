//! Files that are read again when they change.
use crate::library::walk;
use agentengine_assets::Touched;
use agentengine_core::{Fault, Reload};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

struct Watched {
    file: PathBuf,
    changed: Option<SystemTime>,
    table: Option<&'static dyn Reload>,
}

/// The tuning tables, `input.toml`, the scenes, the effects, the music and the graphs of animations. Looking costs a few
/// microseconds for each file, so it needs no thread, and a change is there before the next tick that somebody asks for.
/// With [`Made`] it can come a few seconds later, and `reload` does not wait for it.
pub struct Files {
    watched: Vec<Watched>,
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) mods: Option<crate::mods::Watch>,
    /// A rejected addition may need a stock file that has not been created yet.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) retry: Option<crate::mods::Watch>,
    /// The code of a mod is another one.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) code_changed: bool,
    looked: Instant,
    /// The end of the last look or tick.
    seen: Instant,
    /// When all files were last made and looked at.
    sure: Instant,
    bindings: bool,
    /// The folder with the scene files, and all of them with their time and length.
    assets: Option<PathBuf>,
    /// Those of the game's own kinds of files, see `Types::files`.
    folders: Vec<(&'static str, &'static str)>,
    scenes: Vec<Stamp>,
    texts: Vec<Stamp>,
    /// Whoever takes them over sets these back.
    pub scenes_changed: bool,
    pub texts_changed: bool,
    /// How long nothing has to happen until every step looks again: longer than between two ticks that are
    /// computed one after the other.
    pub pause: Duration,
    /// Runs before the files are read, see [`run_in`](crate::run_in).
    pub prepare: fn(),
    /// Of a game whose files are made of others, see [`run_from`](crate::run_from).
    pub made: Option<Arc<Made>>,
}

/// Tells when `prepare` and a look at all files are needed.
pub struct Made {
    /// Whether something was touched since the last call below the folders that the files are made of, and below `assets`,
    /// where `prepare` writes and somebody else can too.
    touched: Box<dyn Fn() -> [bool; 2] + Send + Sync>,
}

impl Made {
    /// Until somebody watches, everything counts as changed, so that no change is lost.
    pub fn new(from: &[PathBuf], root: &Path, prepare: fn()) -> Self {
        let from = Touched::watch(from);
        prepare();
        let assets = Touched::watch(&[root.join("assets")]);
        Self { touched: Box::new(move || [from.take(), assets.take()]) }
    }
}

type Stamp = (PathBuf, Option<SystemTime>, u64);

const OFTEN: Duration = Duration::from_millis(100);
/// After so long all files are made and looked at again, whatever was told of them. A busy system tells of a change half a
/// minute later, and some lose one.
const SURE: Duration = Duration::from_secs(5);

fn changed(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|data| data.modified()).ok()
}

/// Folders, each with the ending of the files in it that count.
type Folders = [(&'static str, &'static str)];

fn stamps(assets: &Path, folders: &Folders) -> Vec<Stamp> {
    let mut found = Vec::new();
    for (folder, ending) in folders {
        let mut visit = |path: &Path, data: &std::fs::Metadata| {
            found.push((path.into(), data.modified().ok(), data.len()));
        };
        walk(&assets.join(folder), 8, ending, &mut visit);
    }
    found.sort();
    found
}
/// The scene files as `agentengine_scene` finds them.
fn scenes(assets: &Path) -> Vec<Stamp> {
    let mut found = stamps(assets, &[("scenes", "toml"), ("prefabs", "toml"), ("maps", "toml")]);
    if let Ok(data) = std::fs::metadata(assets.join("values.toml")) {
        found.push((assets.join("values.toml"), data.modified().ok(), data.len()));
    }
    found
}
pub(crate) const GAMEPLAY: [&str; 5] = [
    crate::effects::FOLDER,
    crate::figures::FOLDER,
    crate::sound::MUSIC,
    crate::ground::FOLDER,
    crate::materials::FOLDER,
];

fn texts(assets: &Path, own: &Folders) -> Vec<Stamp> {
    stamps(assets, &[&GAMEPLAY.map(|folder| (folder, "toml")), own].concat())
}

/// Take over the tables alone, and say whether there was one. [`Files::read`] tells of their mistakes.
pub fn read_tables(root: &Path, tables: &[&'static dyn Reload]) -> bool {
    let read = |table: &&dyn Reload| {
        let text = std::fs::read_to_string(root.join(table.path()));
        text.is_ok_and(|text| table.replace(&text).is_ok())
    };
    cfg!(not(feature = "packaged")) && tables.iter().filter(|table| read(table)).count() > 0
}

impl Files {
    pub fn new(root: &Path, tables: &[&'static dyn Reload]) -> Self {
        let watch = cfg!(not(feature = "packaged"));
        let tables = tables.iter().map(|table| (root.join(table.path()), Some(*table)));
        let all = tables.chain([(root.join("input.toml"), None)]).filter(|_| watch);
        let watched = all.map(|(file, table)| Watched { changed: None, file, table }).collect();
        // The first look reads everything: a file can be newer than the program.
        let now = Instant::now();
        let assets = watch.then(|| root.join("assets"));
        Self {
            watched,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            mods: None,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            retry: None,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            code_changed: false,
            looked: now.checked_sub(OFTEN).unwrap_or(now),
            seen: now,
            sure: now,
            bindings: true,
            scenes: assets.as_deref().map(scenes).unwrap_or_default(),
            texts: assets.as_deref().map(|assets| texts(assets, &[])).unwrap_or_default(),
            folders: Vec::new(),
            assets,
            scenes_changed: false,
            texts_changed: false,
            pause: Duration::from_millis(4),
            prepare: || (),
            made: None,
        }
    }
    /// Prime the table watcher before those inputs are read. Only the complete candidate
    /// may publish their values. Do not poll the freshly cooked layers until the first tick.
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    pub(crate) fn mount(&mut self, watch: crate::mods::Watch) {
        for one in &mut self.watched {
            one.changed = changed(&one.file);
        }
        self.mods = Some(watch);
    }

    /// For somebody who must not see changes.
    pub fn none() -> Self {
        let now = Instant::now();
        Self {
            watched: Vec::new(),
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            mods: None,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            retry: None,
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            code_changed: false,
            looked: now,
            seen: now,
            sure: now,
            bindings: false,
            assets: None,
            folders: Vec::new(),
            scenes: Vec::new(),
            texts: Vec::new(),
            scenes_changed: false,
            texts_changed: false,
            pause: OFTEN,
            prepare: || (),
            made: None,
        }
    }

    /// Whether changes shall be seen at all.
    pub fn is_watching(&self) -> bool {
        self.assets.is_some()
    }

    /// Watch the files of these folders below `assets` too, with their endings. Somebody has just read them.
    pub fn watch(&mut self, folders: Vec<(&'static str, &'static str)>) {
        self.folders = folders;
        self.texts = self.assets.as_deref().map(|assets| texts(assets, &self.folders)).unwrap_or_default();
    }

    /// Take over what has changed. A file with a mistake is told, and the old values stay.
    pub fn look(&mut self) -> Vec<Fault> {
        let now = Instant::now();
        let paused = now.duration_since(self.seen) > self.pause;
        self.seen = now;
        if !paused && now.duration_since(self.looked) < OFTEN {
            return Vec::new();
        }
        let touched = self.made.as_ref().map(|made| (made.touched)());
        let [from, assets] = touched.filter(|_| now.duration_since(self.sure) < SURE).unwrap_or([true; 2]);
        let faults = self.update(false, from, from || assets);
        // With a thousand files that takes longer than a tick, and is no pause.
        (self.seen, self.looked) = (Instant::now(), Instant::now());
        faults
    }

    /// Read all or only the changed files, whatever was seen of them.
    pub fn read(&mut self, all: bool) -> Vec<Fault> {
        self.update(all, true, true)
    }

    fn update(&mut self, all: bool, prepare: bool, walk: bool) -> Vec<Fault> {
        if prepare {
            self.sure = Instant::now();
            (self.prepare)();
        }
        let mut faults = Vec::new();
        if let Some(assets) = self.assets.as_ref().filter(|_| walk) {
            let now = scenes(assets);
            if now != self.scenes {
                (self.scenes, self.scenes_changed) = (now, true);
            }
            let now = texts(assets, &self.folders);
            if now != self.texts {
                (self.texts, self.texts_changed) = (now, true);
            }
        }
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if let Some(watch) = self.mods.as_mut() {
            // All sources go through the same transaction, including changes below an addition.
            let retry = self.retry.as_mut().is_some_and(crate::mods::Watch::changed);
            self.scenes_changed |= watch.changed() || retry || self.texts_changed;
            self.code_changed |= watch.code_changed();
            self.texts_changed = false;
        }
        for one in &mut self.watched {
            let now = changed(&one.file);
            #[cfg(all(feature = "mods", not(feature = "packaged")))]
            if self.mods.is_some() && one.table.is_some() {
                // Never publish a stock table over its patches between two ticks.
                self.scenes_changed |= now != one.changed;
                one.changed = now;
                continue;
            }
            if now.is_none() || !all && now == one.changed {
                continue;
            }
            one.changed = now;
            match one.table {
                None => self.bindings = true,
                Some(table) => match std::fs::read_to_string(&one.file) {
                    Ok(text) => faults.extend(table.replace(&text).err().unwrap_or_default()),
                    Err(e) => faults.push(Fault::from(e).at(one.file.display().to_string(), 0)),
                },
            }
        }
        faults
    }

    pub fn take_changed_bindings(&mut self) -> bool {
        std::mem::take(&mut self.bindings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    /// The folder of the test, and what happens while the files are made.
    static PLACE: Mutex<Option<PathBuf>> = Mutex::new(None);
    static MEANWHILE: Mutex<Option<fn(&Path)>> = Mutex::new(None);
    static MADE: AtomicU32 = AtomicU32::new(0);

    #[test]
    #[cfg(not(feature = "packaged"))]
    fn editing_only_the_map_requests_a_scene_reload() -> std::io::Result<()> {
        let root = tempfile::tempdir()?;
        let maps = root.path().join("assets/maps");
        std::fs::create_dir_all(&maps)?;
        let file = maps.join("coast.toml");
        std::fs::write(&file, "near = 40")?;
        let mut files = Files::new(root.path(), &[]);
        assert!(files.read(false).is_empty());
        assert!(!files.scenes_changed);
        std::fs::write(&file, "near = 400")?;
        assert!(files.read(false).is_empty());
        assert!(std::mem::take(&mut files.scenes_changed));
        std::fs::remove_file(&file)?;
        assert!(files.read(false).is_empty());
        assert!(files.scenes_changed);
        Ok(())
    }

    /// `assets/scenes` is a copy of `from`.
    fn make() {
        MADE.fetch_add(1, Ordering::Relaxed);
        let place = PLACE.lock().unwrap().clone().unwrap();
        let (from, to) = (place.join("from"), place.join("assets/scenes"));
        let names = |folder: &Path| -> Vec<_> {
            std::fs::read_dir(folder).unwrap().map(|item| item.unwrap().file_name()).collect()
        };
        for name in names(&to) {
            std::fs::remove_file(to.join(name)).unwrap();
        }
        for name in names(&from) {
            std::fs::copy(from.join(&name), to.join(name)).unwrap();
        }
        if let Some(happens) = MEANWHILE.lock().unwrap().take() {
            happens(&from);
        }
    }

    #[test]
    fn files_are_made_again_only_when_their_sources_change() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("from"), folder.path().join("assets/scenes"));
        [&from, &to].into_iter().for_each(|f| std::fs::create_dir_all(f).unwrap());
        *PLACE.lock().unwrap() = Some(folder.path().to_owned());
        // What a watcher would tell. When a real one does depends on what else the computer does.
        let flags = Arc::new([const { AtomicBool::new(false) }; 2]);
        let told = flags.clone();
        let made = Made { touched: Box::new(move || [0, 1].map(|i| told[i].swap(false, Ordering::Relaxed))) };
        let mut files = Files::new(folder.path(), &[]);
        (files.prepare, files.made) = (make, Some(Arc::new(made)));
        let count = || MADE.load(Ordering::Relaxed);
        let laid = || {
            let read = |item: std::io::Result<std::fs::DirEntry>| {
                let path = item.unwrap().path();
                format!("{}={}", path.file_stem().unwrap().display(), std::fs::read_to_string(&path).unwrap())
            };
            let mut all: Vec<_> = std::fs::read_dir(&to).unwrap().map(read).collect();
            all.sort();
            all.join(" ")
        };
        // Whether the files are made again, and whether the scenes are others then.
        let look = |files: &mut Files, sources: bool, assets: bool| {
            flags[0].fetch_or(sources, Ordering::Relaxed);
            flags[1].fetch_or(assets, Ordering::Relaxed);
            files.looked = Instant::now().checked_sub(OFTEN).unwrap();
            let before = count();
            assert!(files.look().is_empty());
            (count() - before, std::mem::take(&mut files.scenes_changed))
        };
        let write = |name: &str, text: &str| std::fs::write(from.join(name), text).unwrap();
        write("a.toml", "1");
        files.read(true);
        assert_eq!((laid().as_str(), std::mem::take(&mut files.scenes_changed)), ("a=1", true));
        assert_eq!(look(&mut files, false, false), (0, false), "nothing has changed");
        // The files that are made are below `assets` too, and that is no reason to make them again.
        assert_eq!(look(&mut files, false, true), (0, false));
        write("b.toml", "2");
        assert_eq!((look(&mut files, true, false), laid().as_str()), ((1, true), "a=1 b=2"));
        write("a.toml", "11");
        assert_eq!((look(&mut files, true, false), laid().as_str()), ((1, true), "a=11 b=2"));
        std::fs::rename(from.join("b.toml"), from.join("c.toml")).unwrap();
        assert_eq!((look(&mut files, true, true), laid().as_str()), ((1, true), "a=11 c=2"));
        std::fs::remove_file(from.join("c.toml")).unwrap();
        assert_eq!((look(&mut files, true, false), laid().as_str()), ((1, true), "a=11"));
        // Somebody writes there himself.
        std::fs::write(to.join("own.toml"), "5").unwrap();
        assert_eq!((look(&mut files, false, true), laid().as_str()), ((0, true), "a=11 own=5"));
        // Somebody writes while the files are made, after they were read.
        *MEANWHILE.lock().unwrap() = Some(|from| std::fs::write(from.join("a.toml"), "late").unwrap());
        write("a.toml", "early");
        assert_eq!((look(&mut files, true, false), laid().as_str()), ((1, true), "a=early"));
        assert_eq!((look(&mut files, true, false), laid().as_str()), ((1, true), "a=late"));
        // Nobody tells of it.
        write("a.toml", "secret");
        assert_eq!(look(&mut files, false, false), (0, false));
        files.sure = Instant::now().checked_sub(SURE).unwrap();
        assert_eq!((look(&mut files, false, false), laid().as_str()), ((1, true), "a=secret"));
        assert_eq!(look(&mut files, false, false), (0, false), "and then not in each look");
        // Whoever asks for it does not wait until somebody tells of a change.
        write("d.toml", "4");
        files.read(false);
        assert_eq!(laid(), "a=secret d=4");
    }
}
