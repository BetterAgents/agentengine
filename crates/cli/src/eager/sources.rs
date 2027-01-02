//! Native notifications wake the watcher. They can arrive late, so the caller checks the files too.
use crate::kept;
use notify::{Config, Event, EventKind, PathOp, RecommendedWatcher, Watcher};
use std::collections::BTreeSet;
use std::ffi::OsString;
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

/// Keep build settings private. Compare only a hash, ignoring how processors are shared between jobs.
pub fn environment() -> u64 {
    static SETTINGS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *SETTINGS.get_or_init(|| build_settings(std::env::vars_os()))
}

fn build_settings(vars: impl Iterator<Item = (OsString, OsString)>) -> u64 {
    // env! and option_env! may name any variable, including ones defined by the game.
    let matters = |(key, _): &(OsString, OsString)| {
        // Cargo sets this for programs it runs. The system's nice strips it on macOS.
        if cfg!(target_os = "macos") && key == "DYLD_FALLBACK_LIBRARY_PATH" {
            return false;
        }
        !matches!(
            key.to_str(),
            Some(
                "_" | "AGENTENGINE_TURN"
                    | "AGENTENGINE_ROUNDS"
                    | "CARGO_MAKEFLAGS"
                    | "CARGO_BUILD_JOBS"
                    | "RUST_TEST_THREADS"
            )
        )
    };
    let mut values: Vec<_> = vars.filter(matters).collect();
    values.sort_unstable();
    let mut hash = DefaultHasher::new();
    values.hash(&mut hash);
    hash.finish()
}

fn source(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|s| s.to_str()),
        Some("Cargo.toml" | "Cargo.lock" | "rust-toolchain" | "rust-toolchain.toml")
    ) || path.extension().is_some_and(|ext| matches!(ext.to_str(), Some("rs" | "wgsl" | "c" | "h")))
}

fn ignored(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "target" || name == ".x" || name == ".git" || name == "node_modules")
}

fn relevant(folders: &BTreeSet<PathBuf>, event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.is_empty()
        || event.paths.iter().any(|path| {
            if ignored(path) || !path.parent().is_some_and(|dir| folders.contains(dir)) {
                return false;
            }
            // Watch entire source trees, including non-Rust files such as shader and include inputs.
            let under_src = path.ancestors().any(|dir| dir.ends_with("src") && folders.contains(dir));
            source(path) || under_src || folders.contains(path) || path.is_dir()
        })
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

/// A failed compilation need not produce its own dep-info. Cover the entire game as well as the
/// inputs Cargo reported for the last good build, including files outside it. Save no file contents.
/// If the list is missing or cannot be read, leave the answer to foreground Cargo.
pub fn inputs(game: &Path, dependencies: &Path) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    for path in paths(game, dependencies)? {
        stamp(&path, &mut hash).ok()?;
    }
    Some(hash.finish())
}

/// A check uses the built sources and game data. Notes, logs and editor locks outside those
/// folders are not inputs, unless Cargo named them in the dependency list.
pub(super) fn checked(game: &Path, exe: &Path) -> Option<(u64, SystemTime)> {
    let root = kept::real(game)?;
    let list = fs::read_to_string(exe.with_extension("d")).ok()?;
    let compiled: BTreeSet<_> = rule(&root, list.trim_end())?.into_iter().collect();
    let mut paths = Vec::new();
    for name in ["assets", "tests", "routes", "src", "shaders", "stills", "scenes", "mods"] {
        let dir = root.join(name);
        if dir.is_dir() {
            files(&dir, true, &mut BTreeSet::new(), &mut paths).ok()?
        }
    }
    for item in fs::read_dir(&root).ok()? {
        let path = item.ok()?.path();
        if source(&path) || path.extension().is_some_and(|ext| ext == "toml") {
            paths.push(path)
        }
    }
    paths.extend(compiled.iter().cloned());
    let mut newest = SystemTime::UNIX_EPOCH;
    paths.sort_unstable();
    paths.dedup();
    let mut hash = DefaultHasher::new();
    // Cargo can replace the binary with an identical copy on a no-op build. The copy keeps
    // the linker time and length, but its inode and creation time change.
    let program = exe.metadata().ok()?;
    (exe, program.len(), program.modified().ok()?).hash(&mut hash);
    for path in paths {
        if path.is_symlink() && !path.exists() {
            continue;
        }
        let time = stamp(&path, &mut hash).ok()?;
        // Generated sources in Cargo's output folder normally appear during the build.
        if compiled.contains(&path) && !path.starts_with(exe.parent()?) {
            newest = newest.max(time);
        }
    }
    Some((hash.finish(), newest))
}

pub(super) fn paths(game: &Path, dependencies: &Path) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    files(&kept::real(game)?, true, &mut BTreeSet::new(), &mut paths).ok()?;
    let list = fs::read_to_string(dependencies).ok()?;
    paths.extend(rule(game, list.trim_end())?);
    paths.sort_unstable();
    paths.dedup();
    Some(paths)
}

/// Cargo's dep-info is one makefile rule, with spaces escaped in paths.
pub(crate) fn rule(game: &Path, line: &str) -> Option<Vec<PathBuf>> {
    let (_, inputs) = line.split_once(": ")?;
    let mut paths = Vec::new();
    let mut path = String::new();
    for word in inputs.split(' ') {
        if let Some(part) = word.strip_suffix('\\') {
            path.push_str(part);
            path.push(' ');
        } else {
            path.push_str(word);
            paths.push(game.join(std::mem::take(&mut path)));
        }
    }
    if !path.is_empty() || inputs.is_empty() {
        return None;
    }
    Some(paths)
}

impl Sources {
    pub fn read(game: &Path) -> io::Result<Self> {
        Self::for_build(game, environment())
    }

    /// A hook reads the watcher's result. Its own shell may have quite different variables.
    pub fn for_build(game: &Path, settings: u64) -> io::Result<Self> {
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
        // Cargo reads configuration above the project and in its home. Check those at handoff,
        // without watching unrelated folders such as the registry.
        let home = std::env::var_os("CARGO_HOME")
            .map(|dir| game.join(dir))
            .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")));
        for dir in game.ancestors().map(|parent| parent.join(".cargo")).chain(home) {
            for name in ["config.toml", "config"] {
                let path = dir.join(name);
                if path.try_exists()? {
                    inputs.push(path);
                }
            }
        }
        for dir in game.ancestors().skip(1) {
            for name in ["rust-toolchain.toml", "rust-toolchain"] {
                let path = dir.join(name);
                if path.try_exists()? {
                    inputs.push(path);
                }
            }
        }
        inputs.sort_unstable();
        inputs.dedup();
        let mut hash = DefaultHasher::new();
        settings.hash(&mut hash);
        let mut newest = SystemTime::UNIX_EPOCH;
        for path in inputs {
            newest = newest.max(stamp(&path, &mut hash)?);
        }
        Ok(Self { version: hash.finish(), newest, folders })
    }

    /// Watch just the source folders. In particular, an inotify watch on every directory of target can
    /// exhaust the watches of the whole account. Editors replace files as often as they write them.
    pub fn watch(&self, send: SyncSender<()>) -> Option<RecommendedWatcher> {
        // An unrelated writer in the game folder, such as a log, must not keep postponing an edit.
        let folders = self.folders.clone();
        let changed = move |event: notify::Result<Event>| {
            if event.as_ref().map_or(true, |event| relevant(&folders, event)) {
                let _ = send.try_send(());
            }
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
        fs::create_dir(game.join(".cargo")).unwrap();
        let mut seen = version();
        assert_eq!(seen, Sources::read(&game.join("../test")).unwrap().version);
        for file in [
            "test/src/main.rs",
            "test/build.rs",
            "test/Cargo.lock",
            "test/rust-toolchain.toml",
            "test/.cargo/config.toml",
            "engine/Cargo.toml",
            "engine/crates/game/src/lib.rs",
        ] {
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

    #[test]
    fn diagnostics_cover_the_game_and_its_external_dependencies() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("game");
        fs::create_dir_all(game.join("assets")).unwrap();
        let list = game.join("game.d");
        let external = folder.path().join("other text");
        let version = || inputs(&game, &list);
        assert_eq!(version(), None);
        fs::write(&list, r"game: ../other\ text").unwrap();
        assert_eq!(version(), None);
        fs::write(&external, "before").unwrap();
        let first = version().unwrap();
        fs::write(&external, "after").unwrap();
        let next = version().unwrap();
        assert_ne!(first, next);
        fs::write(game.join("assets/input.txt"), "new").unwrap();
        assert_ne!(next, version().unwrap());
    }

    #[test]
    fn a_log_in_the_game_folder_does_not_reset_the_delay_for_an_edit() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir(root.join("src")).unwrap();
        let folders = BTreeSet::from([root.to_owned(), root.join("src")]);
        let changed = |name: &str| relevant(&folders, &Event::new(EventKind::Any).add_path(root.join(name)));
        assert!(!changed("events.log"));
        assert!(!changed("messages"));
        assert!(!changed("target/generated.rs"));
        assert!(!changed(".x/temp.rs"));
        assert!(changed("Cargo.toml"));
        assert!(changed("src/code.inc"));
        assert!(changed("build.rs"));
    }

    #[test]
    fn cargo_options_change_the_build_but_a_turn_does_not() {
        let key = |name: &str| build_settings(std::iter::once((name.into(), "x".into())));
        let none = build_settings(std::iter::empty());
        for name in [
            "RUSTFLAGS",
            "CARGO_TARGET_DIR",
            "CARGO_PROFILE_DEV_DEBUG",
            "RUSTUP_TOOLCHAIN",
            "AGENTENGINE_RELAY",
            "CUSTOM",
        ] {
            assert_ne!(none, key(name));
        }
        for name in ["AGENTENGINE_TURN", "AGENTENGINE_ROUNDS", "CARGO_MAKEFLAGS", "CARGO_BUILD_JOBS"] {
            assert_eq!(none, key(name));
        }
    }
}
