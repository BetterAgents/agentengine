//! The first walk decides the complete set of names we may remove. Later
//! reads can only veto a deletion. In particular, never remove a tree recursively.
use super::guard::{Guard, Interrupt};
use super::{Build, LOCKS, Problem, Result, cargo_lock, linked, same_entry};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) struct Inventory {
    pub(super) interrupt: Interrupt,
    target: PathBuf,
    /// The build and what games have made, each with the open folder in which it lies.
    roots: BTreeMap<PathBuf, File>,
    entries: BTreeMap<PathBuf, Entry>,
    profiles: BTreeSet<PathBuf>,
}

pub(super) type Reservations = BTreeMap<PathBuf, Vec<Guard>>;

type FileId = (u64, u128);

/// Change times catch same-length rewrites even if the writer restores mtime.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    id: FileId,
    changed: i128,
    links: u64,
}

type Unlinked = BTreeMap<FileId, Version>;

pub(super) struct Entry {
    data: Metadata,
    version: Version,
}

struct Directory<'a> {
    path: &'a Path,
    open: File,
    locks: Vec<(&'a Path, &'a Entry)>,
}

fn changed(path: &Path) -> Problem {
    Problem::no(format!("{} changed during cleanup", path.display())).fix("try again when the build is idle")
}

fn matched(path: &Path, before: &Metadata, now: &Metadata) -> Result<()> {
    if linked(now) != linked(before) || !same_entry(before, now) || before.len() != now.len() {
        return Err(changed(path));
    }
    Ok(())
}

pub(super) fn directory(path: &Path) -> Result<File> {
    let fail = |e| Problem::file(path, &e);
    let data = super::checked(path)?;
    if !data.is_dir() {
        return Err(changed(path));
    }
    let dir = platform::open(None, path).map_err(fail)?;
    matched(path, &data, &dir.metadata().map_err(fail)?)?;
    Ok(dir)
}

#[cfg(unix)]
pub(super) fn release(parent: &File, path: &Path, file: &File) -> io::Result<()> {
    platform::remove(parent, path, file, false)
}

#[cfg(windows)]
pub(super) fn release(file: &File) -> io::Result<()> {
    platform::delete(file)
}

impl Entry {
    pub(super) fn new(path: &Path, data: Metadata) -> Result<Self> {
        let version = platform::identity(path, &data)?;
        Ok(Self { data, version })
    }

    pub(super) fn verify(&self, path: &Path, data: &Metadata) -> Result<()> {
        matched(path, &self.data, data)?;
        if platform::identity(path, data)? != self.version {
            return Err(changed(path));
        }
        Ok(())
    }

    fn open(&self, parent: &File, path: &Path, _build: &Build, expected: Version) -> Result<File> {
        let fail = |e| Problem::file(path, &e).fix("check permissions and whether the build is still idle");
        let file = platform::open(Some(parent), path).map_err(fail)?;
        let data = file.metadata().map_err(fail)?;
        matched(path, &self.data, &data)?;
        if platform::version(&file, &data).map_err(fail)? != expected {
            return Err(changed(path));
        }
        #[cfg(target_os = "linux")]
        if super::file_mount(path, &file)? != _build.mount {
            return Err(changed(path));
        }
        Ok(file)
    }

    fn remove_file(&self, parent: &File, path: &Path, build: &Build, unlinked: &mut Unlinked) -> Result<()> {
        let fail = |e| Problem::file(path, &e).fix("check permissions and whether the build is still idle");
        let before = unlinked.get(&self.version.id).copied().unwrap_or(self.version);
        let file = self.open(parent, path, build, before)?;
        platform::remove(parent, path, &file, false).map_err(fail)?;
        if before.links > 1 {
            // Removing this name changed the inode. Accept exactly the result
            // we observed ourselves, never a blanket exception for fewer links.
            let data = file.metadata().map_err(fail)?;
            matched(path, &self.data, &data)?;
            let after = platform::version(&file, &data).map_err(fail)?;
            if after.id != before.id || after.links != before.links - 1 {
                return Err(changed(path));
            }
            unlinked.insert(after.id, after);
        }
        Ok(())
    }
}

impl Inventory {
    pub(super) fn new(checkout: &Path, games: &[PathBuf]) -> Result<Self> {
        let target = checkout.join("target");
        let roots = [target.clone()].into_iter().chain(games.iter().cloned()).map(|root| {
            let around = directory(root.parent().unwrap_or(checkout))?;
            Ok((root, around))
        });
        Ok(Self {
            interrupt: Interrupt::default(),
            roots: roots.collect::<Result<_>>()?,
            target,
            entries: BTreeMap::new(),
            profiles: BTreeSet::new(),
        })
    }

    fn is_trial(&self, path: &Path) -> bool {
        !path.starts_with(&self.target)
            || super::scratch::trials(&self.target).iter().any(|folder| path.starts_with(folder))
    }

    pub(super) fn holds(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    /// The open folder around the build, or around what a game has made.
    fn around(&self, root: &Path) -> Result<&File> {
        self.roots.get(root).ok_or_else(|| changed(root))
    }

    pub(super) fn record(&mut self, path: PathBuf, data: Metadata) -> Result<()> {
        let item = Entry::new(&path, data)?;
        let parent = path.parent().and_then(|p| self.entries.get(p));
        if !self.roots.contains_key(&path) && parent.is_none_or(|entry| !entry.data.is_dir()) {
            return Err(changed(&path));
        }
        // A copied profile has build/ but neither lock. Custom profiles and
        // cross-compiles can have several path components before that name.
        // A trial has folders of these names that are no build.
        let is_build = item.data.is_dir() && !self.is_trial(&path);
        if let Some(parent) = path.parent()
            && parent != self.target
            && (cargo_lock(&path) && item.data.is_file()
                || is_build
                    && ["build", "deps", "incremental", ".fingerprint", "examples"]
                        .iter()
                        .any(|part| path.ends_with(part)))
        {
            self.profiles.insert(parent.to_owned());
        }
        if is_build && (path.ends_with("debug") || path.ends_with("release")) {
            self.profiles.insert(path.clone());
        }
        if self.entries.insert(path, item).is_some() {
            return Err(changed(&self.target));
        }
        Ok(())
    }

    /// Reserve every profile before the first unlink. Open the recorded
    /// parent chain again so a replacement cannot redirect a new lock.
    pub(super) fn reserve_profiles(&mut self, build: &Build) -> Result<Reservations> {
        let mut reserved = Reservations::new();
        for profile in &self.profiles {
            self.interrupt.check()?;
            let missing = LOCKS.map(|name| profile.join(name));
            let mut missing = missing.into_iter().filter(|path| !self.entries.contains_key(path)).peekable();
            if missing.peek().is_none() {
                continue;
            }
            let root = self.roots.keys().find(|root| profile.starts_with(root)).ok_or_else(|| changed(profile))?;
            let chain: Vec<_> = profile.ancestors().take_while(|p| p.starts_with(root)).collect();
            let mut parents = Vec::new();
            for path in chain.into_iter().rev() {
                let entry = self.entries.get(path).ok_or_else(|| changed(path))?;
                let parent = match parents.last() {
                    Some(dir) => dir,
                    None => self.around(path)?,
                };
                let open = entry.open(parent, path, build, entry.version)?;
                parents.push(open);
            }
            let dir = parents.last().ok_or_else(|| changed(profile))?;
            let guards = missing.map(|path| Guard::cargo(dir, path)).collect::<Result<Vec<_>>>()?;
            // Our own new names changed just this directory. Preserve its
            // original identity and use the timestamp from the held handle.
            let entry = self.entries.get_mut(profile).ok_or_else(|| changed(profile))?;
            entry.data = dir.metadata().map_err(|e| Problem::file(profile, &e))?;
            reserved.insert(profile.clone(), guards);
        }
        Ok(reserved)
    }

    pub(super) fn verify_locks(&self, reserved: &Reservations) -> Result<()> {
        for guard in reserved.values().flatten() {
            self.interrupt.check()?;
            guard.verify()?;
        }
        for profile in &self.profiles {
            self.interrupt.check()?;
            for path in LOCKS.map(|name| profile.join(name)) {
                if let Some(entry) = self.entries.get(&path) {
                    entry.verify(&path, &super::checked(&path)?)?;
                }
            }
        }
        Ok(())
    }

    /// The order of path components puts parents before children. Refuse
    /// any added name even if somebody restored the directory's timestamp.
    pub(super) fn verify(&self, build: &Build) -> Result<()> {
        let now = SystemTime::now();
        for (path, before) in &self.entries {
            self.interrupt.check()?;
            let data = build.entry(path, now)?;
            before.verify(path, &data)?;
            if data.is_dir() {
                let fail = |e| Problem::file(path, &e);
                for item in fs::read_dir(path).map_err(fail)? {
                    self.interrupt.check()?;
                    let child = item.map_err(fail)?.path();
                    if !self.entries.contains_key(&child) {
                        return Err(changed(&child));
                    }
                }
            }
        }
        Ok(())
    }

    /// Keep only the current chain of open parents. Check each entry again
    /// through its handle before removing it. A new child prevents rmdir.
    pub(super) fn remove(&self, build: &Build, mut reserved: Reservations) -> Result<()> {
        let mut parents: Vec<Directory<'_>> = Vec::new();
        let mut unlinked = Unlinked::new();
        // What games have made first, then the trials. What tells that this is a build stays until they are gone, so one
        // can go on after a stop.
        let order = |path: &Path| match path {
            path if !path.starts_with(&self.target) => 0,
            path if *path == self.target || self.is_trial(path) => 1,
            _ => 2,
        };
        let part = |number| self.entries.iter().filter(move |(path, _)| order(path) == number);
        for (path, before) in (0..3).flat_map(part) {
            while parents.last().is_some_and(|dir| Some(dir.path) != path.parent()) {
                self.finish_directory(&mut parents, build, &mut unlinked, &mut reserved)?;
            }
            self.interrupt.check()?;
            if before.data.is_file()
                && cargo_lock(path)
                && let Some(dir) = parents.last_mut()
            {
                // Keep lock names in place until their profile is otherwise empty.
                dir.locks.push((path, before));
                continue;
            }
            let parent = match parents.last() {
                Some(dir) => &dir.open,
                None => self.around(path)?,
            };
            if before.data.is_dir() {
                let open = before.open(parent, path, build, before.version)?;
                parents.push(Directory { path, open, locks: Vec::new() });
            } else {
                before.remove_file(parent, path, build, &mut unlinked)?;
            }
        }
        while !parents.is_empty() {
            self.finish_directory(&mut parents, build, &mut unlinked, &mut reserved)?;
        }
        Ok(())
    }

    fn finish_directory(
        &self,
        parents: &mut Vec<Directory<'_>>,
        build: &Build,
        unlinked: &mut Unlinked,
        reserved: &mut Reservations,
    ) -> Result<()> {
        self.interrupt.check()?;
        let Some(dir) = parents.pop() else { return Ok(()) };
        for (path, lock) in dir.locks {
            lock.remove_file(&dir.open, path, build, unlinked)?;
        }
        if let Some(guards) = reserved.remove(dir.path) {
            for guard in guards {
                guard.release()?;
            }
        }
        let parent = match parents.last() {
            Some(dir) => &dir.open,
            None => self.around(dir.path)?,
        };
        platform::remove(parent, dir.path, &dir.open, true)
            .map_err(|e| Problem::file(dir.path, &e).fix("check for new files in the build folder"))
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{AtFlags, Mode, fstat, openat, statat, unlinkat};
    use std::os::unix::fs::MetadataExt;

    fn name(path: &Path) -> io::Result<&std::ffi::OsStr> {
        path.file_name().ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    pub(super) fn open(parent: Option<&File>, path: &Path) -> io::Result<File> {
        let flags = super::super::flags(true);
        let fd = match parent {
            Some(dir) => openat(dir, name(path)?, flags, Mode::empty())?,
            None => rustix::fs::open(path, flags, Mode::empty())?,
        };
        Ok(fd.into())
    }

    fn stamp(data: &Metadata) -> Version {
        let id = (data.dev(), data.ino().into());
        // A directory changes as we remove its children. Its name and the
        // identity of its open handle are checked again before rmdir.
        let (changed, links) = if data.is_dir() {
            (0, 0)
        } else {
            (i128::from(data.ctime()) * 1_000_000_000 + i128::from(data.ctime_nsec()), data.nlink())
        };
        Version { id, changed, links }
    }

    pub(super) fn identity(_: &Path, data: &Metadata) -> Result<Version> {
        Ok(stamp(data))
    }

    pub(super) fn version(_: &File, data: &Metadata) -> io::Result<Version> {
        Ok(stamp(data))
    }

    pub(super) fn remove(parent: &File, path: &Path, file: &File, directory: bool) -> io::Result<()> {
        // Removing children changes a folder's own timestamp. Check that
        // its name still refers to the folder we opened before descending.
        let name = name(path)?;
        let held = fstat(file)?;
        let named = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if held.st_dev != named.st_dev || held.st_ino != named.st_ino {
            return Err(io::Error::other("entry was replaced during cleanup"));
        }
        let flag = if directory { AtFlags::REMOVEDIR } else { AtFlags::empty() };
        Ok(unlinkat(parent, name, flag)?)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;

    pub(super) fn open(parent: Option<&File>, path: &Path) -> io::Result<File> {
        // Holding parents without delete sharing pins the names of their
        // children. Exclude writers too while checking and deleting an entry.
        let access = FILE_READ_ATTRIBUTES | if parent.is_some() { DELETE } else { 0 };
        File::options()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ | if parent.is_some() { 0 } else { FILE_SHARE_WRITE })
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub(super) fn identity(path: &Path, data: &Metadata) -> Result<Version> {
        let fail = |e| Problem::file(path, &e);
        let file = open(None, path).map_err(fail)?;
        matched(path, data, &file.metadata().map_err(fail)?)?;
        version(&file, data).map_err(fail)
    }

    pub(super) fn version(file: &File, data: &Metadata) -> io::Result<Version> {
        let mut id = FILE_ID_INFO::default();
        // SAFETY: the handle stays open, and FileIdInfo writes one FILE_ID_INFO.
        #[allow(unsafe_code)]
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut id).cast(),
                size_of_val(&id) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if id.FileId.Identifier == [0; 16] {
            return Err(io::Error::other("the file system gave no file identity"));
        }
        let id = (id.VolumeSerialNumber, u128::from_le_bytes(id.FileId.Identifier));
        if data.is_dir() {
            return Ok(Version { id, changed: 0, links: 0 });
        }
        let mut basic = FILE_BASIC_INFO::default();
        let mut standard = FILE_STANDARD_INFO::default();
        // SAFETY: the file stays open and each writable buffer has the exact
        // type and size required by the corresponding information class.
        #[allow(unsafe_code)]
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut basic).cast(),
                size_of_val(&basic) as u32,
            ) != 0
                && GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileStandardInfo,
                    (&raw mut standard).cast(),
                    size_of_val(&standard) as u32,
                ) != 0
        };
        if !ok {
            return Err(io::Error::last_os_error());
        }
        if basic.ChangeTime == 0 || standard.NumberOfLinks == 0 {
            return Err(io::Error::other("the file system gave no change time or link count"));
        }
        Ok(Version { id, changed: basic.ChangeTime.into(), links: standard.NumberOfLinks.into() })
    }

    pub(super) fn remove(_: &File, _: &Path, file: &File, _: bool) -> io::Result<()> {
        delete(file)
    }

    pub(super) fn delete(file: &File) -> io::Result<()> {
        // Delete through the verified handle, even while the Cargo lock is open.
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        // SAFETY: this handle has DELETE access. The input matches FileDispositionInfoEx.
        #[allow(unsafe_code)]
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfoEx,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn age(path: &Path) {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::open(path).unwrap().set_modified(time).unwrap();
    }

    fn inspected() -> (tempfile::TempDir, Inventory, Build) {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let debug = target.join("debug");
        let deps = debug.join("deps");
        fs::create_dir_all(&deps).unwrap();
        let lock = debug.join(".cargo-lock");
        let file = deps.join("code.o");
        fs::write(&lock, "").unwrap();
        fs::write(&file, "code").unwrap();
        fs::hard_link(&file, debug.join("program")).unwrap();
        for path in [&lock, &file, &deps, &debug, &target] {
            age(path);
        }
        let mut entries = Inventory::new(root.path(), &[]).unwrap();
        let build = super::super::old_build(&target, &[], true, Some(&mut entries)).unwrap();
        entries.verify(&build).unwrap();
        (root, entries, build)
    }

    #[test]
    fn a_copied_profile_needs_both_locks_before_any_artifact_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let profile = target.join("triple/custom");
        let unit = profile.join("build/package/hash/fingerprint");
        fs::create_dir_all(&unit).unwrap();
        let artifact = unit.join("code.o");
        let tag = target.join("CACHEDIR.TAG");
        fs::write(&artifact, "keep").unwrap();
        fs::write(&tag, super::super::kept::TAG).unwrap();
        age(&tag);
        for path in artifact.ancestors().take_while(|p| p.starts_with(&target)) {
            age(path);
        }
        let paths = LOCKS.map(|name| profile.join(name));
        super::super::old_build(&target, &[], true, None).unwrap();
        assert!(paths.iter().all(|p| !p.exists()));
        let mut entries = Inventory::new(root.path(), &[]).unwrap();
        let build = super::super::old_build(&target, &[], true, Some(&mut entries)).unwrap();
        entries.verify(&build).unwrap();
        let guards = entries.reserve_profiles(&build).unwrap();
        entries.verify_locks(&guards).unwrap();
        for path in &paths {
            assert!(matches!(File::open(path).unwrap().try_lock(), Err(fs::TryLockError::WouldBlock)));
        }
        assert_eq!(fs::read_to_string(&artifact).unwrap(), "keep");
        entries.remove(&build, guards).unwrap();
        assert!(!target.exists());
    }

    #[test]
    fn a_new_lock_after_the_walk_stays_even_if_the_directory_time_is_restored() {
        let (root, mut entries, build) = inspected();
        let debug = root.path().join("target/debug");
        let path = debug.join(".cargo-build-lock");
        let other = File::create(&path).unwrap();
        other.lock().unwrap();
        age(&debug);
        assert!(entries.reserve_profiles(&build).is_err());
        assert!(path.is_file() && debug.join(".cargo-lock").is_file());
        assert_eq!(fs::read_to_string(debug.join("deps/code.o")).unwrap(), "code");
    }

    #[test]
    fn a_build_can_contain_hard_links() {
        let (root, mut entries, build) = inspected();
        let guards = entries.reserve_profiles(&build).unwrap();
        entries.verify_locks(&guards).unwrap();
        entries.remove(&build, guards).unwrap();
        assert!(!root.path().join("target").exists());
    }

    #[test]
    fn restoring_the_timestamp_after_an_earlier_hard_link_was_removed_does_not_hide_a_write() {
        let (root, entries, build) = inspected();
        let debug = root.path().join("target/debug");
        let deps = debug.join("deps");
        let source = deps.join("code.o");
        let other = debug.join("program");
        let mut unlinked = Unlinked::new();
        let parent = directory(&deps).unwrap();
        entries.entries[&source].remove_file(&parent, &source, &build, &mut unlinked).unwrap();
        // Cross a clock tick so the second change time is observable.
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&other, "keep").unwrap();
        age(&other);
        let parent = directory(&debug).unwrap();
        let error = entries.entries[&other].remove_file(&parent, &other, &build, &mut unlinked).unwrap_err();
        assert!(error.cause.contains("changed"));
        assert_eq!(fs::read_to_string(&other).unwrap(), "keep");
    }

    #[test]
    fn after_verification_an_edit_replacement_or_new_file_is_never_swept_up() {
        for change in ["edit", "replace", "add"] {
            let (root, mut entries, build) = inspected();
            let guards = entries.reserve_profiles(&build).unwrap();
            let debug = root.path().join("target/debug");
            let deps = debug.join("deps");
            let file = deps.join("code.o");
            let kept = match change {
                "replace" => {
                    let other = root.path().join("other");
                    fs::write(&other, "keep").unwrap();
                    age(&other);
                    fs::rename(other, &file).unwrap();
                    file
                }
                "add" => {
                    let new = deps.join("new.o");
                    fs::write(&new, "keep").unwrap();
                    age(&new);
                    new
                }
                _ => {
                    fs::write(&file, "keep").unwrap();
                    file
                }
            };
            age(&deps);
            assert!(entries.remove(&build, guards).is_err(), "{change}");
            assert_eq!(fs::read_to_string(kept).unwrap(), "keep");
            assert!(debug.join(".cargo-lock").is_file());
            assert!(!debug.join(".cargo-build-lock").exists());
        }
    }

    #[test]
    fn a_new_name_for_an_open_parent_cannot_redirect_an_unlink() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("deps");
        let saved = root.path().join("saved");
        let outside = root.path().join("other");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&outside).unwrap();
        let path = dir.join("code.o");
        fs::write(&path, "old").unwrap();
        fs::write(outside.join("code.o"), "unrelated").unwrap();
        let parent = platform::open(None, &dir).unwrap();
        let file = platform::open(Some(&parent), &path).unwrap();
        fs::rename(&dir, &saved).unwrap();
        symlink(&outside, &dir).unwrap();
        let again = platform::open(Some(&parent), &path).unwrap();
        assert_eq!(file.metadata().unwrap().ino(), again.metadata().unwrap().ino());
        fs::rename(saved.join("code.o"), saved.join("old")).unwrap();
        fs::write(saved.join("code.o"), "replacement").unwrap();
        assert!(platform::remove(&parent, &path, &file, false).is_err());
        assert_eq!(fs::read_to_string(saved.join("code.o")).unwrap(), "replacement");
        assert_eq!(fs::read_to_string(saved.join("old")).unwrap(), "old");
        assert_eq!(fs::read_to_string(outside.join("code.o")).unwrap(), "unrelated");
    }
}

#[cfg(all(test, windows))]
#[test]
fn even_matching_timestamps_and_length_cannot_override_a_different_windows_file_id() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("code.o");
    fs::write(&path, "old").unwrap();
    let version = platform::identity(&path, &super::checked(&path).unwrap()).unwrap();
    fs::rename(&path, root.path().join("saved")).unwrap();
    fs::write(&path, "new").unwrap();
    let before = Entry { data: super::checked(&path).unwrap(), version };
    let parent = platform::open(None, root.path()).unwrap();
    let build = Build { bytes: 0, scratch: 0, games: 0, trials: Vec::new(), rests: true, locks: Vec::new() };
    assert!(before.remove_file(&parent, &path, &build, &mut Unlinked::new()).unwrap_err().cause.contains("changed"));
    assert_eq!(fs::read_to_string(path).unwrap(), "new");
}

#[cfg(all(test, windows))]
#[test]
fn windows_refuses_same_file_rewrites_and_writers_and_can_remove_readonly_artifacts() {
    use std::time::Duration;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("code.o");
    let parent = directory(root.path()).unwrap();
    let build = Build { bytes: 0, scratch: 0, games: 0, trials: Vec::new(), rests: true, locks: Vec::new() };
    let write = |text| {
        fs::write(&path, text).unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
    };
    let inspect = || Entry::new(&path, super::checked(&path).unwrap()).unwrap();
    let remove = |entry: &Entry| entry.remove_file(&parent, &path, &build, &mut Unlinked::new());
    write("old");
    let before = inspect();
    std::thread::sleep(Duration::from_millis(20));
    write("new");
    let after = inspect();
    assert!(before.version.id == after.version.id && before.version.changed != after.version.changed);
    assert!(remove(&before).unwrap_err().cause.contains("changed"));
    let writer = File::options().write(true).open(&path).unwrap();
    assert!(remove(&after).is_err());
    drop(writer);
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    remove(&inspect()).unwrap();
    assert!(!path.exists());
}
