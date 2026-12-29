//! The first walk decides the complete set of names we may remove. Later
//! reads can only veto a deletion. In particular, never remove a tree recursively.
use super::{Build, Problem, Result, cargo_lock, linked, same_entry};
use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) struct Inventory {
    checkout: File,
    target: PathBuf,
    entries: BTreeMap<PathBuf, Entry>,
}

struct Entry {
    data: Metadata,
    #[cfg(windows)]
    id: (u64, [u8; 16]),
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
    if linked(now) || !same_entry(before, now) || before.len() != now.len() {
        return Err(changed(path));
    }
    #[cfg(unix)]
    if before.is_file() {
        use std::os::unix::fs::MetadataExt;
        // A write can preserve length and mtime. Unlinking an earlier Cargo
        // hard link also changes ctime, but decreases the number of links.
        let touched = (before.ctime(), before.ctime_nsec()) != (now.ctime(), now.ctime_nsec());
        if touched && now.nlink() >= before.nlink() {
            return Err(changed(path));
        }
    }
    Ok(())
}

impl Entry {
    fn open(&self, parent: &File, path: &Path, _build: &Build) -> Result<File> {
        let fail = |e| Problem::file(path, &e).fix("check permissions and whether the build is still idle");
        let file = platform::open(Some(parent), path).map_err(fail)?;
        matched(path, &self.data, &file.metadata().map_err(fail)?)?;
        #[cfg(target_os = "linux")]
        if super::file_mount(path, &file)? != _build.mount {
            return Err(changed(path));
        }
        #[cfg(windows)]
        if platform::file_id(&file).map_err(fail)? != self.id {
            return Err(changed(path));
        }
        Ok(file)
    }

    fn remove_file(&self, parent: &File, path: &Path, build: &Build) -> Result<()> {
        let file = self.open(parent, path, build)?;
        platform::remove(parent, path, &file, false)
            .map_err(|e| Problem::file(path, &e).fix("check permissions and whether the build is still idle"))
    }
}

impl Inventory {
    pub(super) fn new(checkout: &Path) -> Result<Self> {
        let root = platform::open(None, checkout).map_err(|e| Problem::file(checkout, &e))?;
        matched(checkout, &super::checked(checkout)?, &root.metadata().map_err(|e| Problem::file(checkout, &e))?)?;
        Ok(Self { checkout: root, target: checkout.join("target"), entries: BTreeMap::new() })
    }

    pub(super) fn record(&mut self, path: PathBuf, data: Metadata) -> Result<()> {
        #[cfg(windows)]
        let id = platform::identity(&path, &data)?;
        let item = Entry {
            data,
            #[cfg(windows)]
            id,
        };
        let parent = path.parent().and_then(|p| self.entries.get(p));
        if path != self.target && parent.is_none_or(|entry| !entry.data.is_dir()) {
            return Err(changed(&path));
        }
        if self.entries.insert(path, item).is_some() {
            return Err(changed(&self.target));
        }
        Ok(())
    }

    /// The order of path components puts parents before children. Refuse
    /// any added name even if somebody restored the directory's timestamp.
    pub(super) fn verify(&self, build: &Build) -> Result<()> {
        let now = SystemTime::now();
        for (path, before) in &self.entries {
            let data = build.entry(path, now)?;
            matched(path, &before.data, &data)?;
            #[cfg(unix)]
            if data.is_file() {
                use std::os::unix::fs::MetadataExt;
                if before.data.nlink() != data.nlink() {
                    return Err(changed(path));
                }
            }
            #[cfg(windows)]
            if platform::identity(path, &data)? != before.id {
                return Err(changed(path));
            }
            if data.is_dir() {
                let fail = |e| Problem::file(path, &e);
                for item in fs::read_dir(path).map_err(fail)? {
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
    pub(super) fn remove(&self, build: &Build) -> Result<()> {
        let mut parents: Vec<Directory<'_>> = Vec::new();
        for (path, before) in &self.entries {
            while parents.last().is_some_and(|dir| Some(dir.path) != path.parent()) {
                self.finish_directory(&mut parents, build)?;
            }
            if parents.is_empty() && *path != self.target {
                return Err(changed(path));
            }
            if before.data.is_file()
                && cargo_lock(path)
                && let Some(dir) = parents.last_mut()
            {
                // Keep lock names in place until their profile is otherwise empty.
                dir.locks.push((path, before));
                continue;
            }
            let parent = parents.last().map_or(&self.checkout, |dir| &dir.open);
            if before.data.is_dir() {
                let open = before.open(parent, path, build)?;
                parents.push(Directory { path, open, locks: Vec::new() });
            } else {
                before.remove_file(parent, path, build)?;
            }
        }
        while !parents.is_empty() {
            self.finish_directory(&mut parents, build)?;
        }
        Ok(())
    }

    fn finish_directory(&self, parents: &mut Vec<Directory<'_>>, build: &Build) -> Result<()> {
        let Some(dir) = parents.pop() else { return Ok(()) };
        for (path, lock) in dir.locks {
            lock.remove_file(&dir.open, path, build)?;
        }
        let parent = parents.last().map_or(&self.checkout, |dir| &dir.open);
        platform::remove(parent, dir.path, &dir.open, true)
            .map_err(|e| Problem::file(dir.path, &e).fix("check for new files in the build folder"))
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use rustix::fs::{AtFlags, Mode, fstat, openat, statat, unlinkat};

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
        // Don't share delete access. Keeping the parents open prevents a
        // rename or a replacement while opening each child by its path.
        let access = FILE_READ_ATTRIBUTES | if parent.is_some() { DELETE } else { 0 };
        File::options()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub(super) fn identity(path: &Path, data: &Metadata) -> Result<(u64, [u8; 16])> {
        let fail = |e| Problem::file(path, &e);
        let file = open(None, path).map_err(fail)?;
        matched(path, data, &file.metadata().map_err(fail)?)?;
        file_id(&file).map_err(fail)
    }

    pub(super) fn file_id(file: &File) -> io::Result<(u64, [u8; 16])> {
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
        Ok((id.VolumeSerialNumber, id.FileId.Identifier))
    }

    pub(super) fn remove(_: &File, _: &Path, file: &File, _: bool) -> io::Result<()> {
        // Delete through the verified handle, even while the Cargo lock is open.
        let info =
            FILE_DISPOSITION_INFO_EX { Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS };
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
        let mut entries = Inventory::new(root.path()).unwrap();
        let build = super::super::old_build(&target, Some(&mut entries)).unwrap();
        entries.verify(&build).unwrap();
        (root, entries, build)
    }

    #[test]
    fn a_build_can_contain_hard_links() {
        let (root, entries, build) = inspected();
        entries.remove(&build).unwrap();
        assert!(!root.path().join("target").exists());
    }

    #[test]
    fn after_verification_an_edit_replacement_or_new_file_is_never_swept_up() {
        for change in ["edit", "replace", "add"] {
            let (root, entries, build) = inspected();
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
            assert!(entries.remove(&build).is_err(), "{change}");
            assert_eq!(fs::read_to_string(kept).unwrap(), "keep");
            assert!(debug.join(".cargo-lock").is_file());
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
    let id = platform::identity(&path, &super::checked(&path).unwrap()).unwrap();
    fs::rename(&path, root.path().join("saved")).unwrap();
    fs::write(&path, "new").unwrap();
    let before = Entry { data: super::checked(&path).unwrap(), id };
    let parent = platform::open(None, root.path()).unwrap();
    let build = Build { bytes: 0, locks: Vec::new() };
    assert!(before.remove_file(&parent, &path, &build).unwrap_err().cause.contains("changed"));
    assert_eq!(fs::read_to_string(path).unwrap(), "new");
}
