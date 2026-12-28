//! Native notifications wake the watcher. They can arrive late, so the caller checks the files too.
use crate::kept;
use notify::{Config, Event, EventKind, PathOp, RecommendedWatcher, Watcher};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::time::SystemTime;
use std::{fs, io};

/// A version of all the inputs, including the names of files that could be added, removed or replaced.
pub struct Sources {
    pub version: u64,
    pub newest: SystemTime,
    folders: BTreeSet<PathBuf>,
}

fn source(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "Cargo.toml")
        || path.extension().is_some_and(|ext| matches!(ext.to_str(), Some("rs" | "wgsl" | "c" | "h")))
}

fn ignored(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "target" || name == ".x" || name == ".git" || name == "node_modules")
}

fn files(dir: &Path, all: bool, folders: &mut BTreeSet<PathBuf>, inputs: &mut Vec<PathBuf>) -> io::Result<()> {
    let all = all || dir.ends_with("src");
    folders.insert(dir.to_owned());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if ignored(&path) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            files(&path, all, folders, inputs)?;
        } else if all || source(&path) {
            inputs.push(path);
        }
    }
    Ok(())
}

fn stamp(path: &Path, hash: &mut DefaultHasher) -> io::Result<SystemTime> {
    let data = path.metadata()?;
    let time = data.modified()?;
    (path, data.len(), time, data.created().ok()).hash(hash);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (data.ino(), data.ctime(), data.ctime_nsec()).hash(hash);
    }
    Ok(time)
}

pub fn executable(path: &Path) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    stamp(path, &mut hash).ok()?;
    Some(hash.finish())
}

impl Sources {
    pub fn read(game: &Path) -> io::Result<Self> {
        // A caller can reach the watcher's folder via a link or `-C ../game`.
        let real = kept::real(game).ok_or(io::ErrorKind::NotFound)?;
        let game = real.as_path();
        let mut folders = BTreeSet::new();
        let mut inputs = Vec::new();
        let mut collect = |root: &Path, children: &[&str]| -> io::Result<()> {
            folders.insert(root.to_owned());
            for item in fs::read_dir(root)? {
                let path = item?.path();
                if source(&path) {
                    inputs.push(path);
                }
            }
            for child in children {
                let dir = root.join(child);
                if dir.is_dir() {
                    files(&dir, false, &mut folders, &mut inputs)?;
                }
            }
            Ok(())
        };
        collect(game, &["src", "examples", "tests", "benches"])?;
        if let Some(top) = kept::root(game).filter(|top| top != game) {
            collect(&top, &[])?;
        }
        if let Some(engine) = kept::local_engine(game) {
            collect(&engine, &["crates", "vendor"])?;
        }
        inputs.sort_unstable();
        let mut hash = DefaultHasher::new();
        let mut newest = SystemTime::UNIX_EPOCH;
        for path in inputs {
            newest = newest.max(stamp(&path, &mut hash)?);
        }
        Ok(Self { version: hash.finish(), newest, folders })
    }

    /// Watch just the source folders. In particular, an inotify watch on every directory of target can
    /// exhaust the watches of the whole account. Editors replace files as often as they write them.
    pub fn watch(&self, send: SyncSender<()>) -> Option<RecommendedWatcher> {
        let changed = move |event: notify::Result<Event>| {
            if event.is_ok_and(|event| {
                !event.need_rescan()
                    && (matches!(event.kind, EventKind::Access(_)) || event.paths.iter().all(|path| ignored(path)))
            }) {
                return;
            }
            let _ = send.try_send(());
        };
        let mut watcher = RecommendedWatcher::new(changed, Config::default().with_follow_symlinks(false)).ok()?;
        let paths = self.folders.iter().map(PathOp::watch_non_recursive).collect();
        watcher.update_paths(paths).ok()?;
        Some(watcher)
    }

    pub fn same_folders(&self, other: &Self) -> bool {
        self.folders == other.folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_sees_replacement_removal_and_the_engine_but_skips_builds_and_games() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let game = root.join("test");
        for dir in ["test/src", "engine/crates/game/src", "engine/crates/game/target", "test/src/.x"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(game.join("Cargo.toml"), "[dependencies]\nagentengine-game = { path='../engine/crates/game' }")
            .unwrap();
        let version = || Sources::read(&game).unwrap().version;
        let mut seen = version();
        assert_eq!(seen, Sources::read(&game.join("../test")).unwrap().version);
        for file in ["test/src/main.rs", "test/build.rs", "engine/Cargo.toml", "engine/crates/game/src/lib.rs"] {
            fs::write(root.join(file), "one").unwrap();
            let now = version();
            assert_ne!(seen, now, "{file}");
            seen = now;
        }
        fs::write(root.join("engine/crates/game/target/lib.rs"), "two").unwrap();
        fs::write(game.join("src/.x/main.rs"), "three").unwrap();
        assert_eq!(seen, version());
        fs::write(game.join("next"), "two").unwrap();
        fs::rename(game.join("next"), game.join("src/main.rs")).unwrap();
        assert_ne!(seen, version());
        let seen = version();
        fs::remove_file(game.join("build.rs")).unwrap();
        assert_ne!(seen, version());
    }
}
