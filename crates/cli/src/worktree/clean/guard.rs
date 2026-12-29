//! Only explicit cleanup creates guards. Never adopt an existing lock, even
//! an empty one. Keep the new handle until its own name has been removed.
use super::{Problem, Result, checked, common, git, inventory, open_entry, real, same_entry};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

pub(super) struct Guard {
    path: PathBuf,
    file: Option<File>,
    #[cfg(unix)]
    parent: File,
}

fn busy(path: &Path) -> Problem {
    Problem::no(format!("cannot reserve {}", path.display()))
        .fix("check the lock and let Git and Cargo finish before trying again")
}

impl Guard {
    fn create(_parent: &File, path: PathBuf) -> Result<Self> {
        let fail = |e| Problem::file(&path, &e).fix("check the folder and let Git and Cargo finish first");
        #[cfg(unix)]
        let parent = _parent.try_clone().map_err(fail)?;
        #[cfg(unix)]
        let new = {
            use rustix::fs::{Mode, OFlags, openat};
            let name = path.file_name().ok_or_else(|| busy(&path))?;
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            openat(&parent, name, flags, Mode::RUSR | Mode::WUSR).map(File::from).map_err(io::Error::from)
        };
        #[cfg(windows)]
        let new = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            // Do not share delete access. Release through this same handle.
            File::options()
                .write(true)
                .create_new(true)
                .access_mode(FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA | DELETE)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)
        };
        let file = new.map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { busy(&path) } else { fail(e) })?;
        Ok(Self {
            path,
            file: Some(file),
            #[cfg(unix)]
            parent,
        })
    }

    pub(super) fn cargo(parent: &File, path: PathBuf) -> Result<Self> {
        let mut guard = Self::create(parent, path)?;
        let file = guard.file.as_ref().ok_or_else(|| busy(&guard.path))?;
        if file.try_lock().is_err() {
            // Cargo might have locked our new file between create and lock.
            // It now owns this name. Leave it in place.
            guard.file.take();
            return Err(busy(&guard.path));
        }
        guard.verify()?;
        Ok(guard)
    }

    pub(super) fn verify(&self) -> Result<()> {
        let file = self.file.as_ref().ok_or_else(|| busy(&self.path))?;
        let held = file.metadata().map_err(|e| Problem::file(&self.path, &e))?;
        if held.len() != 0 || !same_entry(&held, &checked(&self.path)?) {
            return Err(busy(&self.path));
        }
        Ok(())
    }

    fn unlink(&mut self) -> Result<()> {
        let Some(file) = self.file.take() else { return Ok(()) };
        let fail = |e| Problem::file(&self.path, &e).fix("check the lock left after cleanup");
        if file.metadata().map_err(fail)?.len() != 0 {
            return Err(busy(&self.path));
        }
        // On Unix, compare the name in the held parent to the still open
        // file. Windows deletes by handle and excludes replacement.
        #[cfg(unix)]
        let result = inventory::release(&self.parent, &self.path, &file);
        #[cfg(windows)]
        let result = inventory::release(&file);
        result.map_err(fail)
    }

    pub(super) fn release(mut self) -> Result<()> {
        self.unlink()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.unlink();
    }
}

/// Git updates an index by exclusively creating index.lock alongside it.
/// Restrict this protocol to the ordinary index of this linked checkout.
pub(super) struct Index {
    admin: PathBuf,
    directory: File,
    index: inventory::Entry,
    guard: Guard,
}

fn unlocked(admin: &Path) -> Result<()> {
    let path = admin.join("locked");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Problem::file(&path, &e)),
        Ok(_) => Err(Problem::no("the worktree or build changed during the check: the worktree is locked")
            .fix("choose another finished worktree")),
    }
}

fn admin(here: &Path, place: &Path) -> Result<PathBuf> {
    let unknown = || {
        Problem::no("cannot identify the linked worktree's Git index")
            .fix("check git worktree list and use the ordinary worktree index")
    };
    if std::env::var_os("GIT_INDEX_FILE").is_some() {
        return Err(unknown());
    }
    let common = common(here).ok_or_else(unknown)?;
    let dir = PathBuf::from(git(place, &["rev-parse", "--absolute-git-dir"])?);
    let index = PathBuf::from(git(place, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?);
    if dir.parent() != Some(&common.join("worktrees"))
        || real(&dir).as_ref() != Some(&dir)
        || index != dir.join("index")
        || !checked(&index)?.is_file()
    {
        return Err(unknown());
    }
    let back = dir.join("gitdir");
    let data = checked(&back)?;
    if !data.is_file() {
        return Err(unknown());
    }
    let name = io::read_to_string(open_entry(&back, &data, false)?).map_err(|e| Problem::file(&back, &e))?;
    if Path::new(name.strip_suffix('\n').unwrap_or(&name)) != place.join(".git") {
        return Err(unknown());
    }
    unlocked(&dir)?;
    Ok(dir)
}

pub(super) fn available(here: &Path, place: &Path) -> bool {
    admin(here, place).is_ok_and(|dir| {
        fs::symlink_metadata(dir.join("index.lock")).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    })
}

impl Index {
    pub(super) fn reserve(here: &Path, place: &Path) -> Result<Self> {
        let admin = admin(here, place)?;
        let directory = inventory::directory(&admin)?;
        let guard = Guard::create(&directory, admin.join("index.lock"))?;
        let path = admin.join("index");
        let index = inventory::Entry::new(&path, checked(&path)?)?;
        let held = Self { admin, directory, index, guard };
        held.verify()?;
        Ok(held)
    }

    pub(super) fn verify(&self) -> Result<()> {
        let held = self.directory.metadata().map_err(|e| Problem::file(&self.admin, &e))?;
        if !same_entry(&held, &checked(&self.admin)?) {
            return Err(busy(&self.admin));
        }
        self.guard.verify()?;
        let path = self.admin.join("index");
        self.index.verify(&path, &checked(&path)?)?;
        unlocked(&self.admin)
    }

    pub(super) fn release(self) -> Result<()> {
        self.guard.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exclusive_guard_leaves_on_unwind_and_allows_a_retry() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("index.lock");
        let parent = inventory::directory(root.path()).unwrap();
        let result = std::panic::catch_unwind(|| {
            let _guard = Guard::create(&parent, path.clone()).unwrap();
            assert!(Guard::create(&parent, path.clone()).is_err());
            panic!("interrupted check");
        });
        assert!(result.is_err() && !path.exists());
        Guard::create(&parent, path.clone()).unwrap().release().unwrap();
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_replacement_lock_belongs_to_somebody_else_even_if_empty() {
        let root = tempfile::tempdir().unwrap();
        let parent = inventory::directory(root.path()).unwrap();
        let path = root.path().join("index.lock");
        let guard = Guard::create(&parent, path.clone()).unwrap();
        fs::rename(&path, root.path().join("moved")).unwrap();
        fs::write(&path, "").unwrap();
        assert!(guard.verify().is_err());
        assert!(guard.release().is_err());
        assert!(path.is_file() && root.path().join("moved").is_file());
    }
}
